//! Git subprocess wrappers, built on [`crate::process`]. GitHub API calls
//! live in [`crate::gh`]; git reads credentials from the `insteadOf` rules
//! the caller's environment installs.

use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};

use crate::consts::ORIGIN;
use crate::process::{self, Captured};
use crate::types::Sha40;

/// `git clone --depth=1 --branch=<branch> <url> <dest>`.
pub fn shallow_clone(url: &str, branch: &str, dest: &Path) -> color_eyre::eyre::Result<()> {
    let branch_flag = format!("--branch={branch}");
    process::git(&[
        OsStr::new("clone"),
        OsStr::new("--depth=1"),
        OsStr::new(&branch_flag),
        OsStr::new(url),
        dest.as_os_str(),
    ])
}

/// `git fetch --depth=1 origin <branch>`, leaving the result in `FETCH_HEAD`
/// for a subsequent `checkout -b <branch> FETCH_HEAD`.
pub fn fetch_branch(dest: &Path, branch: &str) -> color_eyre::eyre::Result<()> {
    process::run_in(dest, "git", &["fetch", "--depth=1", ORIGIN, branch])
}

/// The exit-code trichotomy of git's yes/no commands, defined once: 0 means
/// "yes", 1 means "no", and anything else means git itself failed and neither
/// answer is true.
fn yes_no(cwd: &Path, args: &[&OsStr]) -> color_eyre::eyre::Result<bool> {
    match process::status_code_in(cwd, "git", args)? {
        Some(0) => Ok(true),
        Some(1) => Ok(false),
        other => color_eyre::eyre::bail!(
            "`git {}` failed in {} ({})",
            args.iter()
                .map(|a| a.to_string_lossy())
                .collect::<Vec<_>>()
                .join(" "),
            cwd.display(),
            other.map_or_else(
                || "terminated by a signal".to_string(),
                |code| format!("exit code {code}")
            )
        ),
    }
}

/// Files under `cwd` that differ between revs `from` and `to`, relative to
/// `cwd`. A renamed file is listed under both its old and its new path.
pub fn changed_paths(cwd: &Path, from: &str, to: &str) -> color_eyre::eyre::Result<Vec<String>> {
    let args = [
        "diff",
        "--name-only",
        "--no-renames",
        "--relative",
        "-z",
        from,
        to,
        "--",
    ];
    Ok(process::capture_in(cwd, "git", &args)?
        .split('\0')
        .filter(|path| !path.is_empty())
        .map(str::to_string)
        .collect())
}

/// Contents of `path`, relative to `cwd`, as committed at `rev`; `None` when
/// `rev` has no such file or does not resolve.
pub fn file_at(cwd: &Path, rev: &str, path: &str) -> color_eyre::eyre::Result<Option<String>> {
    let object = format!("{rev}:./{path}");
    let args = ["rev-parse", "--quiet", "--verify", &object];
    match process::capture_probe_in(cwd, "git", &args)? {
        Captured::Output(blob) => {
            process::capture_in(cwd, "git", &["cat-file", "blob", blob.trim()]).map(Some)
        }
        Captured::Failed { code: Some(1), .. } => Ok(None),
        Captured::Failed { code, stderr, .. } => Err(failure(&args, code, &stderr)),
    }
}

/// Whether nothing is staged in the index relative to HEAD — `git commit`
/// fails in that case, so callers check first. Ignores untracked files: a
/// stray file left in the checkout is not a change to commit.
pub fn nothing_staged(cwd: &Path) -> color_eyre::eyre::Result<bool> {
    yes_no(
        cwd,
        &[
            OsStr::new("diff"),
            OsStr::new("--cached"),
            OsStr::new("--quiet"),
        ],
    )
}

/// All tags of the repo containing `cwd`.
pub fn tags(cwd: &Path) -> color_eyre::eyre::Result<Vec<String>> {
    Ok(process::capture_in(cwd, "git", &["tag", "--list"])?
        .lines()
        .map(str::to_string)
        .collect())
}

/// Absolute path of the working-tree root containing `cwd`.
pub fn toplevel(cwd: &Path) -> color_eyre::eyre::Result<PathBuf> {
    Ok(PathBuf::from(
        process::capture_in(cwd, "git", &["rev-parse", "--show-toplevel"])?.trim(),
    ))
}

/// Configured URL of `remote` in the repo containing `cwd`, verbatim: it may
/// be either form git records, so callers parse it with
/// [`crate::types::GithubRepoUrl::parse_remote`].
pub fn remote_url(cwd: &Path, remote: &str) -> color_eyre::eyre::Result<String> {
    Ok(process::capture_in(
        cwd,
        "git",
        &["config", "--get", &format!("remote.{remote}.url")],
    )?
    .trim()
    .to_string())
}

/// `-c user.name=… -c user.email=…` for commits this tool makes:
/// `GIT_AUTHOR_NAME/EMAIL` when set, else the greenroom-bot label, so a
/// standalone run still has a usable identity.
#[must_use]
pub fn identity_config() -> [String; 4] {
    fn env_or(var: &str, fallback: &str) -> String {
        std::env::var(var)
            .ok()
            .filter(|s| !s.is_empty())
            .unwrap_or_else(|| fallback.to_string())
    }
    [
        "-c".to_string(),
        format!("user.name={}", env_or("GIT_AUTHOR_NAME", "greenroom-bot")),
        "-c".to_string(),
        format!(
            "user.email={}",
            env_or("GIT_AUTHOR_EMAIL", "greenroom-bot@users.noreply.github.com")
        ),
    ]
}

/// A tree object id, kept apart from commit ids so the two cannot be swapped.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Tree(Sha40);

impl fmt::Display for Tree {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.fmt(f)
    }
}

fn sha_line(out: &str) -> color_eyre::eyre::Result<Sha40> {
    Sha40::new(out.lines().next().unwrap_or_default().trim())
}

fn failure(args: &[&str], code: Option<i32>, stderr: &str) -> color_eyre::eyre::Report {
    color_eyre::eyre::eyre!(
        "`git {}` failed ({}): {}",
        args.join(" "),
        code.map_or_else(
            || "terminated by a signal".to_string(),
            |c| format!("exit code {c}")
        ),
        stderr.trim()
    )
}

/// Fetches `branch` and every tag from origin, and returns the branch's tip.
///
/// A local tag the remote holds at another commit fails the fetch instead of
/// being overwritten.
pub fn fetch_tip_and_tags(cwd: &Path, branch: &str) -> color_eyre::eyre::Result<Sha40> {
    let tracking = format!("refs/remotes/{ORIGIN}/{branch}");
    let refspec = format!("+refs/heads/{branch}:{tracking}");
    process::capture_in(
        cwd,
        "git",
        &["fetch", "--quiet", "--tags", ORIGIN, &refspec],
    )?;
    commit_of(cwd, &tracking)
}

/// The commit `rev` names, or `None` when it names none.
pub fn resolve_commit(cwd: &Path, rev: &str) -> color_eyre::eyre::Result<Option<Sha40>> {
    let peeled = format!("{rev}^{{commit}}");
    let args = ["rev-parse", "--quiet", "--verify", &peeled];
    match process::capture_probe_in(cwd, "git", &args)? {
        Captured::Output(out) => sha_line(&out).map(Some),
        Captured::Failed { code: Some(1), .. } => Ok(None),
        Captured::Failed { code, stderr, .. } => Err(failure(&args, code, &stderr)),
    }
}

/// The commit `rev` names; naming none is an error.
pub fn commit_of(cwd: &Path, rev: &str) -> color_eyre::eyre::Result<Sha40> {
    resolve_commit(cwd, rev)?.ok_or_else(|| color_eyre::eyre::eyre!("{rev} names no commit"))
}

/// The tree `commit` records.
pub fn tree_of(cwd: &Path, commit: &Sha40) -> color_eyre::eyre::Result<Tree> {
    let rev = format!("{commit}^{{tree}}");
    sha_line(&process::capture_in(cwd, "git", &["rev-parse", &rev])?).map(Tree)
}

/// The parents of `commit`, in order.
pub fn parents(cwd: &Path, commit: &Sha40) -> color_eyre::eyre::Result<Vec<Sha40>> {
    let rev = format!("{commit}^@");
    process::capture_in(cwd, "git", &["rev-parse", &rev])?
        .lines()
        .map(Sha40::new)
        .collect()
}

/// Whether `ancestor` is `descendant` or one of its ancestors.
pub fn is_ancestor(
    cwd: &Path,
    ancestor: &Sha40,
    descendant: &Sha40,
) -> color_eyre::eyre::Result<bool> {
    yes_no(
        cwd,
        &[
            OsStr::new("merge-base"),
            OsStr::new("--is-ancestor"),
            OsStr::new(ancestor.as_str()),
            OsStr::new(descendant.as_str()),
        ],
    )
}

/// Paths of the tracked files matching `pathspec`, relative to `cwd`.
pub fn ls_files(cwd: &Path, pathspec: &str) -> color_eyre::eyre::Result<Vec<String>> {
    Ok(
        process::capture_in(cwd, "git", &["ls-files", "-z", "--", pathspec])?
            .split('\0')
            .filter(|path| !path.is_empty())
            .map(str::to_string)
            .collect(),
    )
}

/// Stages `paths` and returns the tree the index then holds.
pub fn stage_tree(cwd: &Path, paths: &[PathBuf]) -> color_eyre::eyre::Result<Tree> {
    let add: Vec<&OsStr> = [OsStr::new("add"), OsStr::new("--")]
        .into_iter()
        .chain(paths.iter().map(|p| p.as_os_str()))
        .collect();
    process::capture_in(cwd, "git", &add)?;
    sha_line(&process::capture_in(cwd, "git", &["write-tree"])?).map(Tree)
}

/// A new commit of `tree` with `parents`, made as [`identity_config`].
pub fn commit_tree(
    cwd: &Path,
    tree: &Tree,
    parents: &[&Sha40],
    message: &str,
) -> color_eyre::eyre::Result<Sha40> {
    let mut args = identity_config().to_vec();
    args.extend(["commit-tree".to_string(), tree.to_string()]);
    for parent in parents {
        args.extend(["-p".to_string(), parent.to_string()]);
    }
    args.extend(["-m".to_string(), message.to_string()]);
    sha_line(&process::capture_in(cwd, "git", &args)?)
}

/// The outcome of merging two commits without a checkout.
#[derive(Debug, PartialEq, Eq)]
pub enum MergeTree {
    Clean(Tree),
    /// The paths that conflict.
    Conflicted(Vec<String>),
}

/// Merges `theirs` into `ours` in the object store alone.
pub fn merge_tree(cwd: &Path, ours: &Sha40, theirs: &Sha40) -> color_eyre::eyre::Result<MergeTree> {
    let args = [
        "merge-tree",
        "--write-tree",
        "--name-only",
        "--no-messages",
        ours.as_str(),
        theirs.as_str(),
    ];
    match process::capture_probe_in(cwd, "git", &args)? {
        Captured::Output(out) => sha_line(&out).map(Tree).map(MergeTree::Clean),
        Captured::Failed {
            code: Some(1),
            stdout,
            ..
        } => Ok(MergeTree::Conflicted(
            stdout
                .lines()
                .skip(1)
                .filter(|path| !path.is_empty())
                .map(str::to_string)
                .collect(),
        )),
        Captured::Failed { code, stderr, .. } => Err(failure(&args, code, &stderr)),
    }
}

/// Creates the lightweight tag `name` at `commit`; an existing tag is an error.
pub fn tag(cwd: &Path, name: &str, commit: &Sha40) -> color_eyre::eyre::Result<()> {
    process::capture_in(cwd, "git", &["tag", name, commit.as_str()]).map(drop)
}

/// Pushes `refspecs` to origin so that every ref updates or none does.
pub fn push_atomic(cwd: &Path, refspecs: &[String]) -> color_eyre::eyre::Result<()> {
    let mut args = vec![
        "push".to_string(),
        "--atomic".to_string(),
        ORIGIN.to_string(),
    ];
    args.extend_from_slice(refspecs);
    process::capture_in(cwd, "git", &args).map(drop)
}

/// Checks out LFS pointers as they are, without downloading their objects.
const SKIP_LFS_SMUDGE: [&str; 6] = [
    "-c",
    "filter.lfs.smudge=git-lfs smudge --skip -- %f",
    "-c",
    "filter.lfs.process=git-lfs filter-process --skip",
    "-c",
    "filter.lfs.required=false",
];

/// A detached checkout of one commit of a repo, in a temporary directory, that
/// is unregistered and deleted on drop.
pub struct Worktree {
    repo: PathBuf,
    path: PathBuf,
    _dir: tempfile::TempDir,
}

impl Worktree {
    pub fn detached(repo: &Path, commit: &Sha40) -> color_eyre::eyre::Result<Self> {
        let dir = tempfile::TempDir::new()?;
        let path = dir.path().join("checkout");
        let mut args: Vec<&OsStr> = SKIP_LFS_SMUDGE.iter().map(OsStr::new).collect();
        args.extend(["worktree", "add", "--quiet", "--detach"].map(OsStr::new));
        args.extend([path.as_os_str(), OsStr::new(commit.as_str())]);
        process::capture_in(repo, "git", &args)?;
        Ok(Self {
            repo: repo.to_path_buf(),
            path,
            _dir: dir,
        })
    }

    #[must_use]
    pub fn path(&self) -> &Path {
        &self.path
    }
}

impl Drop for Worktree {
    fn drop(&mut self) {
        let remove = [
            OsStr::new("worktree"),
            OsStr::new("remove"),
            OsStr::new("--force"),
            self.path.as_os_str(),
        ];
        if let Err(err) = process::capture_in(&self.repo, "git", &remove) {
            tracing::warn!("{err}");
        }
    }
}

#[cfg(test)]
#[path = "git_tests.rs"]
mod tests;
