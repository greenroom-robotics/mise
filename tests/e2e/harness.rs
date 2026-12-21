//! Shared harness for the e2e characterization tests.
//!
//! Each test gets an [`E2e`] sandbox: a temp dir holding
//! - `bin/` — PATH-shim executables (`gh`, `pixi`, `npx`) prepended to PATH.
//!   Every invocation appends its argv (as one atomic log line) to a log file
//!   and replays canned stdout/exit codes registered via [`E2e::respond`].
//!   An invocation with no registered response fails loudly (exit 127) so a
//!   subprocess the test didn't expect can never be silently absorbed. Real
//!   `git` is NOT shimmed — tests use real git against local temp repos only.
//! - `home/` — a scratch HOME so nothing of the host user's config leaks in.
//! - `gitconfig` — the file `GIT_CONFIG_GLOBAL` points at: a deterministic
//!   identity, an unroutable HTTP proxy (so any real git network use fails
//!   instantly instead of escaping the sandbox), plus any per-test
//!   `insteadOf` rewrites that redirect would-be network URLs to local
//!   `file://` remotes.
//!
//! Commands run with a cleared environment; only PATH, HOME, TMPDIR, the git
//! config overrides and per-test vars are present, so host git config
//! (including insteadOf rules) and stray GITHUB_*/GH_* tokens cannot leak in.

use std::fmt::Write as _;
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

/// Separator the shims put between argv items in the log (ASCII unit separator).
const ARG_SEP: char = '\u{1f}';
/// Stand-in for newlines inside a logged argv item (ASCII record separator),
/// so one invocation stays one log line even when an arg is multiline
/// (e.g. a PR body).
const NL_SEP: char = '\u{1e}';

/// The executables the harness shims. Registering a response via
/// [`E2e::respond`] names one of these, so a typo'd program name is
/// unrepresentable.
#[derive(Debug, Clone, Copy)]
pub enum Shim {
    Gh,
    Pixi,
    Npx,
}

impl Shim {
    const fn name(self) -> &'static str {
        match self {
            Self::Gh => "gh",
            Self::Pixi => "pixi",
            Self::Npx => "npx",
        }
    }
}

pub struct E2e {
    /// Owns the on-disk sandbox; dropped (and deleted) with the harness.
    _temp: TempDir,
    /// Canonicalized sandbox root — every derived path is symlink-free, so
    /// `strip_prefix` against process-reported paths (git toplevel, cwd)
    /// behaves the same on hosts where /tmp is a symlink.
    root: PathBuf,
    bin: PathBuf,
    log: PathBuf,
    responses: PathBuf,
    home: PathBuf,
    tmp: PathBuf,
    gitconfig: PathBuf,
}

/// Appends a shim's argv to the log as one line.
const LOG_ARGV: &str = r#"#!/bin/sh
prog=$(basename "$0")
line="$prog"
for a in "$@"; do
  line="$line$(printf '\037%s' "$a" | tr '\n' '\036')"
done
printf '%s\n' "$line" >> "${MISE_E2E_SHIM_LOG:?}"
"#;

/// Replays the response registered for a shim's argv.
const REPLAY_RESPONSE: &str = r#"dir="${MISE_E2E_SHIM_RESPONSES:?}"
san() { printf '%s' "$1" | tr -c 'A-Za-z0-9._-' '_'; }
for key in "$prog-$(san "${1:-}")-$(san "${2:-}")" "$prog-$(san "${1:-}")" "$prog"; do
  if [ -f "$dir/$key.stdout" ] || [ -f "$dir/$key.exit" ] || [ -f "$dir/$key.stderr" ]; then
    [ -f "$dir/$key.stdout" ] && cat "$dir/$key.stdout"
    [ -f "$dir/$key.stderr" ] && cat "$dir/$key.stderr" >&2
    [ -f "$dir/$key.exit" ] && exit "$(cat "$dir/$key.exit")"
    exit 0
  fi
done
echo "unshimmed call: $line" >&2
exit 127
"#;

impl E2e {
    pub fn new() -> Self {
        let tempdir = TempDir::new().expect("create e2e temp dir");
        let root = tempdir
            .path()
            .canonicalize()
            .expect("canonicalize temp dir");
        let bin = root.join("bin");
        let responses = root.join("responses");
        let home = root.join("home");
        let tmp = root.join("tmp");
        let log = root.join("shim.log");
        let gitconfig = root.join("gitconfig");
        for d in [&bin, &responses, &home, &tmp] {
            fs::create_dir_all(d).unwrap();
        }
        fs::write(&log, "").unwrap();
        // http.proxy points at an unroutable port so any git command that
        // tries to reach a real http(s) remote fails immediately; file://
        // and local-path remotes are unaffected.
        //
        // uploadpack.allowAnySHA1InWant lets a local fixture remote serve a
        // fetch-by-SHA the way GitHub does, so a `file://` redirect can be
        // fetched by SHA.
        fs::write(
            &gitconfig,
            "[user]\n\tname = e2e-test\n\temail = e2e-test@example.invalid\n\
             [init]\n\tdefaultBranch = main\n\
             [http]\n\tproxy = http://127.0.0.1:9\n\
             [uploadpack]\n\tallowAnySHA1InWant = true\n",
        )
        .unwrap();

        let e2e = Self {
            _temp: tempdir,
            root,
            bin,
            log,
            responses,
            home,
            tmp,
            gitconfig,
        };
        for prog in [Shim::Gh, Shim::Pixi, Shim::Npx] {
            e2e.write_shim(prog.name());
        }
        e2e
    }

    /// The canonicalized sandbox root; create per-test dirs under this.
    pub fn path(&self) -> &Path {
        &self.root
    }

    fn write_shim(&self, prog: &str) {
        self.write_shim_running(prog, REPLAY_RESPONSE);
    }

    fn write_shim_running(&self, prog: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let path = self.bin.join(prog);
        fs::write(&path, format!("{LOG_ARGV}{script}")).unwrap();
        fs::set_permissions(&path, fs::Permissions::from_mode(0o755)).unwrap();
    }

    /// Makes `prog`'s shim log its argv as every shim does, then run `script`
    /// in place of replaying a registered response.
    pub fn script(&self, prog: Shim, script: &str) {
        self.write_shim_running(prog.name(), script);
    }

    /// Rust mirror of the shim's `san()`: everything outside `[A-Za-z0-9._-]`
    /// becomes `_`.
    fn san(s: &str) -> String {
        s.chars()
            .map(|c| {
                if c.is_ascii_alphanumeric() || "._-".contains(c) {
                    c
                } else {
                    '_'
                }
            })
            .collect()
    }

    /// The response-file stem for `prog` invoked with `args` (only the first
    /// two args key the lookup, matching the shim script).
    fn response_stem(&self, prog: Shim, args: &[&str]) -> PathBuf {
        let mut key = prog.name().to_string();
        for a in args.iter().take(2) {
            key.push('-');
            key.push_str(&Self::san(a));
        }
        self.responses.join(key)
    }

    fn response_exists(&self, prog: Shim, args: &[&str]) -> bool {
        let stem = self.response_stem(prog, args);
        stem.with_extension("stdout").exists() || stem.with_extension("exit").exists()
    }

    /// Canned stdout (and implicit exit 0) for `prog` invoked with a first
    /// arg pair matching `args`.
    pub fn respond(&self, prog: Shim, args: &[&str], stdout: &str) {
        let stem = self.response_stem(prog, args);
        fs::write(stem.with_extension("stdout"), stdout).unwrap();
    }

    /// Like [`respond`](Self::respond), but only if no response (stdout or
    /// exit code) is already registered — lets helpers install defaults that
    /// tests can override beforehand.
    pub fn respond_if_unset(&self, prog: Shim, args: &[&str], stdout: &str) {
        if !self.response_exists(prog, args) {
            self.respond(prog, args, stdout);
        }
    }

    /// Canned exit code for `prog` invoked with a first arg pair matching
    /// `args` (stdout stays empty unless also registered).
    pub fn respond_exit(&self, prog: Shim, args: &[&str], code: i32) {
        let stem = self.response_stem(prog, args);
        fs::write(stem.with_extension("exit"), code.to_string()).unwrap();
    }

    /// All shim invocations so far, in order, as argv vectors
    /// (`["gh", "pr", "list", ...]`).
    pub fn shim_calls(&self) -> Vec<Vec<String>> {
        let text = fs::read_to_string(&self.log).unwrap_or_default();
        text.lines()
            .map(|l| l.split(ARG_SEP).map(|a| a.replace(NL_SEP, "\n")).collect())
            .collect()
    }

    /// A `mise` command with the sandbox environment applied: cleared env,
    /// shim bin dir first on PATH, isolated HOME/TMPDIR and git config.
    pub fn mise(&self) -> assert_cmd::Command {
        let mut cmd = assert_cmd::Command::cargo_bin("mise").unwrap();
        cmd.env_clear();
        for (k, v) in self.env_vars() {
            cmd.env(k, v);
        }
        cmd
    }

    fn env_vars(&self) -> Vec<(&'static str, String)> {
        let mut path = self.bin.display().to_string();
        match std::env::var("PATH") {
            Ok(host) if !host.is_empty() => {
                path.push(':');
                path.push_str(&host);
            }
            _ => {}
        }
        vec![
            ("PATH", path),
            ("HOME", self.home.display().to_string()),
            ("TMPDIR", self.tmp.display().to_string()),
            ("GIT_CONFIG_GLOBAL", self.gitconfig.display().to_string()),
            ("GIT_CONFIG_NOSYSTEM", "1".to_string()),
            ("MISE_E2E_SHIM_LOG", self.log.display().to_string()),
            (
                "MISE_E2E_SHIM_RESPONSES",
                self.responses.display().to_string(),
            ),
        ]
    }

    /// Run real `git` with the sandbox environment (deterministic identity,
    /// isolated config). Panics on failure; returns stdout.
    pub fn git(&self, dir: &Path, args: &[&str]) -> String {
        let mut cmd = std::process::Command::new("git");
        cmd.env_clear();
        for (k, v) in self.env_vars() {
            cmd.env(k, v);
        }
        let out = cmd.args(args).current_dir(dir).output().expect("run git");
        assert!(
            out.status.success(),
            "git {args:?} in {} failed: {}",
            dir.display(),
            String::from_utf8_lossy(&out.stderr)
        );
        String::from_utf8_lossy(&out.stdout).into_owned()
    }

    /// `git init` + first commit of everything currently in `dir`. Returns the
    /// commit SHA.
    pub fn git_init_commit(&self, dir: &Path, msg: &str) -> String {
        self.git(dir, &["init", "--quiet", "-b", "main"]);
        self.git_commit_all(dir, msg)
    }

    /// Stage everything and commit. Returns the commit SHA.
    pub fn git_commit_all(&self, dir: &Path, msg: &str) -> String {
        self.git(dir, &["add", "-A"]);
        self.git(dir, &["commit", "--quiet", "-m", msg]);
        self.git(dir, &["rev-parse", "HEAD"]).trim().to_string()
    }

    /// Redirect `url` (and anything under it) to a local path via a git
    /// `insteadOf` rule in the sandbox's global config, so commands that would
    /// clone/fetch/push over the network hit a local repo instead.
    pub fn git_redirect(&self, url: &str, local: &Path) {
        let mut cfg = fs::read_to_string(&self.gitconfig).unwrap();
        let _ = write!(
            cfg,
            "[url \"file://{}\"]\n\tinsteadOf = {url}\n",
            local.display()
        );
        fs::write(&self.gitconfig, cfg).unwrap();
    }
}

/// Compare `actual` against the golden file at
/// `tests/e2e/fixtures/<rel>`. Set `UPDATE_GOLDENS=1` to (re)write goldens
/// instead of asserting.
pub fn assert_golden(actual: &str, rel: &str) {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/e2e/fixtures")
        .join(rel);
    if std::env::var("UPDATE_GOLDENS").as_deref() == Ok("1") {
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(&path, actual).unwrap();
        return;
    }
    let expected = fs::read_to_string(&path).unwrap_or_else(|e| {
        panic!(
            "missing golden {} ({e}); run with UPDATE_GOLDENS=1 to create it",
            path.display()
        )
    });
    assert_eq!(
        actual, expected,
        "golden mismatch for {rel}; run with UPDATE_GOLDENS=1 to regenerate"
    );
}

/// Replace every occurrence of `path` in `text` with `<TMP>` so temp-dir
/// contents can be golden-compared.
pub fn normalize_path(text: &str, path: &Path) -> String {
    text.replace(&path.display().to_string(), "<TMP>")
}

/// Write `body` to `root/rel`, creating parent dirs.
pub fn write_file(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    fs::create_dir_all(p.parent().unwrap()).unwrap();
    fs::write(p, body).unwrap();
}

/// A pixi.toml declaring `[package] name` (plus `extra` appended verbatim) —
/// the shape `packages::discover` treats as a releasable package.
pub fn package_pixi_toml(name: &str, extra: &str) -> String {
    format!(
        "[workspace]\nname = \"{name}\"\n\n[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n{extra}"
    )
}

/// The value following `flag` in a recorded argv, if present.
pub fn flag_value<'a>(call: &'a [String], flag: &str) -> Option<&'a str> {
    call.iter()
        .skip_while(|a| *a != flag)
        .nth(1)
        .map(String::as_str)
}

/// The Actions line that opens a log group titled `title`, heading style included.
pub fn actions_group(title: &str) -> String {
    format!("::group::\x1b[1m\x1b[36m{title}\x1b[0m")
}

/// Panics unless every needle occurs in `haystack`, each after the previous.
pub fn assert_appear_in_order(haystack: &str, needles: &[&str]) {
    needles.iter().fold(haystack, |rest, needle| {
        rest.split_once(needle)
            .unwrap_or_else(|| panic!("{needle:?} missing or out of order in:\n{haystack}"))
            .1
    });
}
