//! The one place production code spawns subprocesses.
//!
//! Four shapes, by what the caller needs back:
//!
//! | want | non-zero exit is | function |
//! |---|---|---|
//! | nothing (stream output) | an error | [`run`] / [`run_in`] |
//! | stdout | an error | [`capture_in`] |
//! | stdout *or* the failure | an answer | [`capture_probe`] / [`capture_probe_in`] |
//! | just the exit code | an answer | [`status_code`] / [`status_code_in`] |
//!
//! Every command label that reaches a log or an error goes through
//! [`crate::secret::scrub`], so a token embedded in an argument (a tokenized
//! clone URL, a `git config url.https://x-access-token:…` key) is redacted.
//! A credential that was never wrapped in [`crate::secret::Secret`] is not in
//! that registry, so the value of a credential-named flag is redacted on the
//! flag name alone as well.

use std::ffi::OsStr;
use std::fmt::Display;
use std::io::stderr;
use std::os::fd::AsFd;
use std::path::Path;
use std::process::{Command, Stdio};

use color_eyre::eyre::WrapErr;

use crate::{logging, secret};

/// How much of a failed command's stderr is quoted back in the error. Long
/// enough for a git/gh/pixi diagnostic, short enough not to bury the message.
const STDERR_LIMIT: usize = 2000;

/// A flag whose value is a credential, matched on its last hyphenated word so
/// that a vendor prefix (`--sas-token`, `--api-key`) needs no enumeration.
fn flag_hides_its_value(arg: &str) -> bool {
    let Some(name) = arg.strip_prefix('-') else {
        return false;
    };
    let name = name.trim_start_matches('-').to_ascii_lowercase();
    matches!(
        name.rsplit('-').next(),
        Some("token" | "secret" | "password" | "key")
    )
}

/// Human-readable `prog arg arg`, with any registered secret and the value of
/// any credential-named flag redacted, in both the `--token v` and `--token=v`
/// spellings. Lossy: a label is diagnostic text, and a non-UTF-8 argument must
/// not turn a runnable command into an error.
fn label(prog: &str, args: &[impl AsRef<OsStr>]) -> String {
    let mut s = prog.to_string();
    let mut value_is_secret = false;
    for a in args {
        let a = a.as_ref().to_string_lossy();
        s.push(' ');
        match a.split_once('=') {
            _ if value_is_secret => {
                s.push_str(secret::REDACTED);
                value_is_secret = false;
            }
            Some((flag, _)) if flag_hides_its_value(flag) => {
                s.push_str(flag);
                s.push('=');
                s.push_str(secret::REDACTED);
            }
            _ => {
                s.push_str(&a);
                value_is_secret = flag_hides_its_value(&a);
            }
        }
    }
    secret::scrub(&s)
}

/// Whether a command's label is announced at info level or kept for debugging.
/// Lookups whose result is consumed by the program (`git rev-parse`,
/// `git config --get`) are noise to a reader of the log.
#[derive(Clone, Copy)]
enum Announce {
    Visible,
    Debug,
}

fn log_label(label: &str, announce: Announce) {
    match announce {
        Announce::Visible => tracing::info!(target: logging::PROCESS_TARGET, "{label}"),
        Announce::Debug => tracing::debug!(target: logging::PROCESS_TARGET, "{label}"),
    }
}

fn build(
    prog: &str,
    args: &[impl AsRef<OsStr>],
    cwd: Option<&Path>,
    announce: Announce,
) -> (Command, String) {
    let mut cmd = Command::new(prog);
    cmd.args(args.iter().map(AsRef::as_ref));
    if let Some(d) = cwd {
        cmd.current_dir(d);
    }
    let label = label(prog, args);
    log_label(&label, announce);
    (cmd, label)
}

/// A non-zero exit, reported with the working directory when one was set —
/// a failure inside a temp checkout is undiagnosable without it.
fn failure_message(label: &str, status: impl Display, cwd: Option<&Path>) -> String {
    cwd.map_or_else(
        || format!("`{label}` exited with {status}"),
        |d| format!("`{label}` exited with {status} (in {})", d.display()),
    )
}

/// Trim and bound a captured stderr for inclusion in an error message.
fn quote_stderr(stderr: &str) -> String {
    let mut trimmed = secret::scrub(stderr.trim());
    if let Some((cut, _)) = trimmed.char_indices().nth(STDERR_LIMIT) {
        trimmed.truncate(cut);
        trimmed.push('…');
    }
    trimmed
}

/// Point the child's stdout at this process's stderr, so everything shown to
/// the reader travels one stream and keeps its order.
fn stdout_to_stderr(cmd: &mut Command) -> color_eyre::eyre::Result<()> {
    let dup = stderr()
        .as_fd()
        .try_clone_to_owned()
        .wrap_err("duplicate stderr for the child's stdout")?;
    cmd.stdout(Stdio::from(dup));
    Ok(())
}

/// Run `prog` with `args`, streaming its output in real time to this
/// process's stderr (stdout is redirected there too). Bails on non-zero exit.
pub fn run(prog: &str, args: &[impl AsRef<OsStr>]) -> color_eyre::eyre::Result<()> {
    run_inner(prog, args, None, &[])
}

/// [`run`] with extra environment variables set for the child.
pub fn run_with_env(
    prog: &str,
    args: &[impl AsRef<OsStr>],
    env: &[(&str, &str)],
) -> color_eyre::eyre::Result<()> {
    run_inner(prog, args, None, env)
}

pub fn run_in(cwd: &Path, prog: &str, args: &[impl AsRef<OsStr>]) -> color_eyre::eyre::Result<()> {
    run_inner(prog, args, Some(cwd), &[])
}

fn run_inner(
    prog: &str,
    args: &[impl AsRef<OsStr>],
    cwd: Option<&Path>,
    env: &[(&str, &str)],
) -> color_eyre::eyre::Result<()> {
    let (mut cmd, label) = build(prog, args, cwd, Announce::Visible);
    cmd.envs(env.iter().copied());
    stdout_to_stderr(&mut cmd)?;
    let status = cmd.status().with_context(|| format!("spawn `{label}`"))?;
    if !status.success() {
        color_eyre::eyre::bail!("{}", failure_message(&label, status, cwd));
    }
    Ok(())
}

/// What a captured command produced. `Failed` carries the subprocess's own
/// explanation, so a caller that treats failure as an answer can still
/// classify *why* it failed rather than guessing.
#[derive(Debug)]
pub enum Captured {
    Output(String),
    Failed {
        /// `None` when the process was terminated by a signal.
        code: Option<i32>,
        stdout: String,
        stderr: String,
    },
}

impl Captured {
    /// The stdout, or `None` for any failure — the shape a probe wants when
    /// "it didn't work" and "there is nothing there" are the same answer.
    #[must_use]
    pub fn output(self) -> Option<String> {
        match self {
            Self::Output(s) => Some(s),
            Self::Failed { .. } => None,
        }
    }
}

/// Run `prog` and hand back stdout or the failure, whichever happened. `Err`
/// is reserved for the command not running at all.
///
/// Two decoding rules, applied to every captured command in the codebase:
///
/// - **Output is decoded lossily.** Captured output is git/gh/pixi text that
///   is ASCII in practice, but it can carry a path byte-for-byte from the
///   filesystem (`git diff --name-only`, `git tag --list`). A single
///   non-UTF-8 byte in one filename must not fail the whole command, so
///   invalid sequences become U+FFFD rather than an error.
/// - **Stdout is returned verbatim, never trimmed.** Some callers capture
///   *file contents* (`git show <rev>:<path>`), where a trailing newline is
///   part of the value. Callers wanting a single-line answer trim it.
pub fn capture_probe(prog: &str, args: &[impl AsRef<OsStr>]) -> color_eyre::eyre::Result<Captured> {
    capture_inner(prog, args, None, Announce::Debug)
}

pub fn capture_probe_in(
    cwd: &Path,
    prog: &str,
    args: &[impl AsRef<OsStr>],
) -> color_eyre::eyre::Result<Captured> {
    capture_inner(prog, args, Some(cwd), Announce::Debug)
}

fn capture_inner(
    prog: &str,
    args: &[impl AsRef<OsStr>],
    cwd: Option<&Path>,
    announce: Announce,
) -> color_eyre::eyre::Result<Captured> {
    let (mut cmd, label) = build(prog, args, cwd, announce);
    let out = cmd.output().with_context(|| format!("spawn `{label}`"))?;
    if !out.status.success() {
        let stderr = String::from_utf8_lossy(&out.stderr).into_owned();
        tracing::debug!(
            target: logging::PROCESS_FAILURE_TARGET,
            "{}: {}",
            failure_message(&label, out.status, cwd),
            quote_stderr(&stderr),
        );
        return Ok(Captured::Failed {
            code: out.status.code(),
            stdout: String::from_utf8_lossy(&out.stdout).into_owned(),
            stderr,
        });
    }
    Ok(Captured::Output(
        String::from_utf8_lossy(&out.stdout).into_owned(),
    ))
}

/// Run `prog` in `cwd` and return its stdout, bailing on a non-zero exit.
///
/// Stderr is captured rather than inherited, and the failure message quotes it
/// (trimmed and bounded) — an exit status alone says a command failed but not
/// why, and for these callers the subprocess's own words are the whole
/// diagnosis. Decoding follows the rules on [`capture_probe`].
pub fn capture_in(
    cwd: &Path,
    prog: &str,
    args: &[impl AsRef<OsStr>],
) -> color_eyre::eyre::Result<String> {
    match capture_inner(prog, args, Some(cwd), Announce::Visible)? {
        Captured::Output(stdout) => Ok(stdout),
        Captured::Failed { code, stderr, .. } => {
            let status = code.map_or_else(|| "a signal".to_string(), |c| format!("code {c}"));
            let mut msg = failure_message(&label(prog, args), status, Some(cwd));
            let stderr = quote_stderr(&stderr);
            if !stderr.is_empty() {
                msg.push_str(": ");
                msg.push_str(&stderr);
            }
            Err(color_eyre::eyre::eyre!("{msg}"))
        }
    }
}

/// Run `prog` and return its exit code, streaming its output to this
/// process's stderr as [`run`] does.
///
/// For the commands whose *code* is the answer rather than an error — `git diff
/// --quiet` reports "no difference" as 0 and "difference" as 1, and both are
/// successful outcomes. `None` means the process was terminated by a signal
/// and produced no code at all, which the type keeps distinct from every real
/// code.
pub fn status_code(
    prog: &str,
    args: &[impl AsRef<OsStr>],
) -> color_eyre::eyre::Result<Option<i32>> {
    status_code_inner(prog, args, None)
}

pub fn status_code_in(
    cwd: &Path,
    prog: &str,
    args: &[impl AsRef<OsStr>],
) -> color_eyre::eyre::Result<Option<i32>> {
    status_code_inner(prog, args, Some(cwd))
}

fn status_code_inner(
    prog: &str,
    args: &[impl AsRef<OsStr>],
    cwd: Option<&Path>,
) -> color_eyre::eyre::Result<Option<i32>> {
    let (mut cmd, label) = build(prog, args, cwd, Announce::Visible);
    stdout_to_stderr(&mut cmd)?;
    let status = cmd.status().with_context(|| format!("spawn `{label}`"))?;
    Ok(status.code())
}

pub fn git(args: &[impl AsRef<OsStr>]) -> color_eyre::eyre::Result<()> {
    run("git", args)
}

#[cfg(test)]
#[path = "process_tests.rs"]
mod tests;
