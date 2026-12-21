use clap::Args;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::OsStr;
use std::fmt::Write as _;
use std::io::Stderr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use super::recipes_layout::RecipesLayout;
use crate::consts::{ORIGIN, PIXI_TOML, RECIPES_REPO};
use crate::gh::{self, PrRef};
use crate::git;
use crate::output::{Outcome, Reporter};
use crate::process;
use crate::types::{GithubRepoUrl, PackageName, Sha40, Version};

/// Opens/updates a PR on the recipes repo pinning the released version.
#[derive(Args, Debug)]
pub struct RecipesPr {
    /// Release version, no leading 'v' (matches `${nextRelease.version}`).
    #[arg(long)]
    pub version: Version,
    /// Directory containing per-package pixi workspaces.
    #[arg(long, default_value = "packages")]
    pub package_dir: PathBuf,
    /// Single package, used when semantic-release ran in multi-package mode.
    #[arg(long)]
    pub package: Option<PackageName>,
    /// Tagged commit SHA (matches ${nextRelease.gitHead}). Used as source.rev for vendored recipes.
    #[arg(long)]
    pub sha: Sha40,
    /// In a sweep, a name with no monorepo pixi.toml, no vendored recipe and no rosdistro entry is
    /// a non-conda package (e.g. a launch/meta package) — skip it instead of
    /// erroring. Omit for explicit single-package releases so a typo fails loudly.
    #[arg(long)]
    pub allow_missing_recipe: bool,
    #[command(flatten)]
    pub recipes: RecipesArgs,
}

/// The recipes repository a release is pinned in, and how its entries are written.
#[derive(Args, Debug)]
pub struct RecipesArgs {
    /// owner/repo of the recipes repository.
    #[arg(long, default_value = RECIPES_REPO)]
    pub recipes_repo: String,
    /// Repeatable. Packages whose pixi-native entry gets `lfs: true`, so
    /// `recipes-ctl build-recipes pixi` pulls their LFS objects before building.
    /// Authoritative: a package released without being listed has any existing
    /// `lfs: true` removed.
    #[arg(long = "lfs-package")]
    pub lfs_packages: Vec<PackageName>,
}

/// Packages released at one version from one commit of the source repo.
#[derive(Debug)]
pub struct RecipesRelease {
    pub version: Version,
    pub sha: Sha40,
    pub targets: Vec<RecipeTarget>,
}

/// Past this many packages a group title names the count instead.
const MAX_TITLED_PACKAGES: usize = 3;

impl RecipesRelease {
    /// `a@1.2.3, b@1.2.3`.
    fn summary(&self) -> String {
        self.targets
            .iter()
            .map(|t| format!("{}@{}", t.name, self.version))
            .collect::<Vec<_>>()
            .join(", ")
    }

    fn group_title(&self) -> String {
        if self.targets.len() > MAX_TITLED_PACKAGES {
            return format!(
                "recipes PR \u{b7} {} packages@{}",
                self.targets.len(),
                self.version
            );
        }
        format!("recipes PR \u{b7} {}", self.summary())
    }
}

/// How a run of [`publish`] ended.
#[derive(Debug, PartialEq, Eq)]
enum Published {
    /// Every target was skipped or already pinned; nothing was pushed.
    NothingToPublish,
    /// The recipes were already pinned and no PR carried them to update.
    AlreadyUpToDate { title: String },
    /// A PR carries the release; `url` is `None` when it could not be read.
    PrOpened { url: Option<String> },
}

/// One package to pin in the recipes repo.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RecipeTarget {
    pub name: PackageName,
    pub source: TargetSource,
}

/// What the source repo holds for a [`RecipeTarget`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TargetSource {
    /// A pixi.toml declaring the package, in `subdir` of the source repo
    /// (`None` = the repo root).
    Manifest { subdir: Option<String> },
    /// No pixi.toml: only a vendored recipe or an existing rosdistro listing
    /// can release the package.
    NoManifest { if_missing: MissingRecipe },
}

impl TargetSource {
    fn subdir(&self) -> Option<&str> {
        match self {
            Self::Manifest { subdir } => subdir.as_deref(),
            Self::NoManifest { .. } => None,
        }
    }
}

/// What a [`TargetSource::NoManifest`] package with no vendored recipe and no
/// rosdistro listing does.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MissingRecipe {
    Skip,
    Error,
}

impl RecipesPr {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        let cwd = std::env::current_dir()?;
        let release = RecipesRelease {
            targets: self.targets(&cwd)?,
            version: self.version,
            sha: self.sha,
        };
        publish(&mut Reporter::stderr(), &cwd, &self.recipes, &release)
    }

    fn targets(&self, cwd: &Path) -> color_eyre::eyre::Result<Vec<RecipeTarget>> {
        match release_mode(&self.package_dir, self.package.as_ref())? {
            ReleaseMode::VendoredByName(name) => Ok(vec![RecipeTarget {
                name,
                source: TargetSource::NoManifest {
                    if_missing: self.missing_recipe(),
                },
            }]),
            ReleaseMode::Discovered => {
                discovered_targets(cwd, &self.package_dir, self.package.as_ref())
            }
        }
    }

    const fn missing_recipe(&self) -> MissingRecipe {
        if self.allow_missing_recipe {
            MissingRecipe::Skip
        } else {
            MissingRecipe::Error
        }
    }
}

/// Pins every target of `release` on the rolling recipes PR of the source
/// repo checked out at `cwd`.
///
/// The work is one log group; the result is announced after it closes, so it
/// stays visible when the group is collapsed.
pub fn publish(
    reporter: &mut Reporter<Stderr>,
    cwd: &Path,
    args: &RecipesArgs,
    release: &RecipesRelease,
) -> color_eyre::eyre::Result<()> {
    let started = Instant::now();
    let published = {
        let _group = reporter.group(&release.group_title());
        pin_release(cwd, args, release)?
    };
    announce(reporter, release, &published, started.elapsed());
    Ok(())
}

fn announce(
    reporter: &mut Reporter<Stderr>,
    release: &RecipesRelease,
    published: &Published,
    elapsed: Duration,
) {
    match published {
        Published::NothingToPublish => {
            tracing::info!("no recipe changes to publish; nothing to do");
        }
        Published::AlreadyUpToDate { title } => {
            tracing::info!("recipe for {title} already up to date; nothing to publish");
        }
        Published::PrOpened { url: Some(url) } => {
            let released = format!("{} \u{2192} {url}", release.summary());
            reporter.outcome(&Outcome::Pass {
                label: released.clone(),
                elapsed,
            });
            reporter.notice("released", &released);
        }
        Published::PrOpened { url: None } => {
            reporter.outcome(&Outcome::Pass {
                label: release.summary(),
                elapsed,
            });
            reporter.notice("released", &release.summary());
        }
    }
}

fn pin_release(
    cwd: &Path,
    args: &RecipesArgs,
    release: &RecipesRelease,
) -> color_eyre::eyre::Result<Published> {
    use crate::commands::ci::recipes_upsert;

    let src_url = GithubRepoUrl::parse_remote(&git::remote_url(cwd, ORIGIN)?)?;
    let src_short = src_url.repo();
    let label = format!("v{}", release.version);
    let run_id = std::env::var("GITHUB_RUN_ID").ok();

    let tmp = tempfile::TempDir::new()?;
    let recipes_root = tmp.path().join("recipes");
    git::shallow_clone(
        &gh::clone_url(&args.recipes_repo),
        crate::consts::DEFAULT_BRANCH,
        &recipes_root,
    )?;

    // The rolling PR being open is the sole signal: open → append (the
    // upsert is block-scoped per package, so sibling entries survive);
    // closed/absent → its content was rejected, reset from main.
    let branch = release_branch(src_short);
    let pr = PrRef::new(&args.recipes_repo, &branch)?;
    let existing_body = gh::pr::list_body(pr);
    let pr_open = existing_body.is_some();
    checkout_release_branch(&recipes_root, &branch, pr_open)?;

    let mut changed: BTreeSet<PathBuf> = BTreeSet::new();
    // Seeded from the open PR's body so siblings already on the rolling
    // PR keep their entries at their own versions.
    let mut released: BTreeMap<PackageName, String> =
        existing_body.as_deref().map_or_default(body_packages);
    let mut old_refs: Vec<recipes_upsert::OldRef> = Vec::new();
    for target in &release.targets {
        let name = &target.name;
        // A no-manifest target with no recipe would otherwise fall
        // through routing to a spurious pixi-native entry.
        let has_recipe = recipes_upsert::has_hand_maintained_recipe(&recipes_root, name)?;
        match recipe_action(&target.source, has_recipe) {
            RecipeAction::Skip => {
                tracing::info!(
                    "skipping {name}: no monorepo pixi.toml and no vendored recipe or rosdistro entry"
                );
                continue;
            }
            RecipeAction::Error => color_eyre::eyre::bail!(
                "package {name} has no monorepo pixi.toml, no vendored recipe \
                 ({} or its hyphenated form) and no rosdistro entry in {}",
                RecipesLayout::vendored_recipe(name.as_str()).display(),
                args.recipes_repo
            ),
            RecipeAction::Apply => {}
        }
        let route = recipes_upsert::route(
            &recipes_root,
            name,
            &src_url,
            &release.version,
            &release.sha,
            recipes_upsert::PixiEntryOpts {
                subdir: target.source.subdir(),
                lfs: args.lfs_packages.contains(name),
            },
        )?;
        changed.insert(route.rel_path());
        old_refs.extend(recipes_upsert::apply(&recipes_root, &route)?);
        released.insert(name.clone(), label.clone());
    }

    if changed.is_empty() {
        return Ok(Published::NothingToPublish);
    }

    let add_args: Vec<&OsStr> = std::iter::once(OsStr::new("add"))
        .chain(changed.iter().map(|p| p.as_os_str()))
        .collect();
    process::run_in(&recipes_root, "git", &add_args)?;
    let title = release_title(src_short, &released, &label);
    match classify_noop(git::nothing_staged(&recipes_root)?, pr_open) {
        NoopOutcome::EarlyReturn => {
            return Ok(Published::AlreadyUpToDate { title });
        }
        NoopOutcome::SkipCommitKeepPush => {
            tracing::info!("recipe for {title} already up to date; skipping commit");
        }
        NoopOutcome::Commit => commit(&recipes_root, &title, run_id.as_deref())?,
    }
    // The clone is shallow on `main` only: the rolling branch has no
    // remote-tracking ref, so --force-with-lease would reject the push.
    process::run_in(&recipes_root, "git", &["push", "--force", ORIGIN, &branch])?;

    let old = diff_ref(&old_refs, &release.sha);
    let body = pr_body(
        old.map(|o| src_url.compare_url(o, release.sha.as_str()))
            .as_deref(),
        &released,
    );

    publish_pr(pr, pr_open, &title, &body).map(|url| Published::PrOpened { url })
}

fn checkout_release_branch(
    recipes_root: &Path,
    branch: &str,
    pr_open: bool,
) -> color_eyre::eyre::Result<()> {
    if pr_open {
        git::fetch_branch(recipes_root, branch)?;
        process::run_in(
            recipes_root,
            "git",
            &["checkout", "-b", branch, "FETCH_HEAD"],
        )
    } else {
        process::run_in(recipes_root, "git", &["checkout", "-b", branch])
    }
}

fn publish_pr(
    pr: PrRef<'_>,
    pr_open: bool,
    title: &str,
    body: &str,
) -> color_eyre::eyre::Result<Option<String>> {
    if pr_open {
        gh::pr::edit(pr, title, body)?;
        tracing::info!(
            "PR already exists for {}; branch, title and body updated.",
            pr.branch()
        );
    } else {
        gh::pr::create(pr, title, body)?;
    }

    gh::pr::merge_auto(pr)?;

    // Best-effort: a missing URL or no $GITHUB_STEP_SUMMARY (local run)
    // must not fail the release.
    let url = gh::pr::view_url(pr);
    if let Some(url) = &url {
        gh::summary::append(&format!("### Recipes PR\n\n[{title}]({url})\n"));
    }

    Ok(url)
}

/// Discovered packages, each with the subdir from the source-repo root to its
/// pixi.toml (`None` = repo root). Anchored on the git toplevel: the publish
/// step's cwd is the package dir and --package-dir arrives absolute, so
/// cwd-stripping would leak an absolute subdir.
fn discovered_targets(
    cwd: &Path,
    package_dir: &Path,
    package: Option<&PackageName>,
) -> color_eyre::eyre::Result<Vec<RecipeTarget>> {
    let pkgs = crate::manifest::discover(package_dir, package)?;
    if pkgs.is_empty() {
        color_eyre::eyre::bail!("no packages found under {}", package_dir.display());
    }
    let toplevel = git::toplevel(cwd)?;
    Ok(pkgs
        .iter()
        .map(|pkg| {
            let abs = if pkg.dir.is_absolute() {
                pkg.dir.clone()
            } else {
                cwd.join(&pkg.dir)
            };
            let parent = abs
                .strip_prefix(&toplevel)
                .map(std::borrow::ToOwned::to_owned)
                .unwrap_or(abs)
                .to_string_lossy()
                .into_owned();
            let subdir = match parent.as_str() {
                "" | "." => None,
                s => Some(s.to_string()),
            };
            RecipeTarget {
                name: pkg.identity().name,
                source: TargetSource::Manifest { subdir },
            }
        })
        .collect())
}

fn commit(recipes_root: &Path, title: &str, run_id: Option<&str>) -> color_eyre::eyre::Result<()> {
    let mut commit_msg = title.to_string();
    if let Some(id) = run_id {
        let _ = write!(commit_msg, "\n\n{}", run_marker(id));
    }
    let mut args = git::identity_config().to_vec();
    args.extend(["commit".to_string(), "-m".to_string(), commit_msg]);
    process::run_in(recipes_root, "git", &args)
}

/// Version-independent rolling branch, one per source repo, so coupled
/// sibling releases land in one recipes PR and build together.
fn release_branch(src_short: &str) -> String {
    format!("release/{src_short}")
}

fn run_marker(run_id: &str) -> String {
    format!("[mise-run:{run_id}]")
}

/// PR title / commit message: `release: <repo> v1`, `release: <repo>/<pkg> v1`,
/// or `release: <repo>/{a v1, b v2}`. A list too long for the title collapses
/// to a count — the full list lives in the PR body, which is what the next
/// append reads back.
fn release_title(src_short: &str, packages: &BTreeMap<PackageName, String>, tag: &str) -> String {
    let pkgs: Vec<(&str, &str)> = packages
        .iter()
        .filter(|(name, _)| name.as_str() != src_short)
        .map(|(name, tag)| (name.as_str(), tag.as_str()))
        .collect();
    let title = match pkgs.as_slice() {
        [] => format!("release: {src_short} {tag}"),
        [(name, tag)] => format!("release: {src_short}/{name} {tag}"),
        many => {
            let list: Vec<String> = many.iter().map(|(n, t)| format!("{n} {t}")).collect();
            format!("release: {src_short}/{{{}}}", list.join(", "))
        }
    };
    if title.chars().count() > MAX_TITLE_CHARS {
        return format!("release: {src_short} ({} packages)", pkgs.len());
    }
    title
}

/// Recipes PRs are squash-merged, so the title becomes the commit subject —
/// keep it inside the conventional 72-char subject line.
const MAX_TITLE_CHARS: usize = 72;

/// Where the list of packages to release comes from — not where a release
/// lands (that is [`recipes_upsert::ReleaseTarget`]).
#[derive(Debug, PartialEq, Eq)]
enum ReleaseMode {
    /// Discover pixi packages under `--package-dir`.
    Discovered,
    /// A single package named by `--package` that has no monorepo pixi.toml;
    /// its conda artifact is built from a hand-authored vendored recipe.
    VendoredByName(PackageName),
}

/// True when a manifest exists at `path` AND declares a `[package]`. A
/// workspace-only manifest is a dev environment for a package built somewhere
/// else, so for release purposes it is the same as no manifest at all.
fn declares_package_at(path: &std::path::Path) -> color_eyre::eyre::Result<bool> {
    if !path.exists() {
        return Ok(false);
    }
    Ok(matches!(
        crate::manifest::Manifest::read(path)?,
        crate::manifest::Manifest::Package(_)
    ))
}

/// A `--package` with neither a per-package `<dir>/<pkg>/pixi.toml` nor a
/// root `<dir>/pixi.toml` declaring a package is a vendored monorepo package;
/// everything else is `Discovered`.
fn release_mode(
    package_dir: &std::path::Path,
    package: Option<&PackageName>,
) -> color_eyre::eyre::Result<ReleaseMode> {
    match package {
        Some(pkg)
            if !declares_package_at(&package_dir.join(pkg.as_str()).join(PIXI_TOML))?
                && !declares_package_at(&package_dir.join(PIXI_TOML))? =>
        {
            Ok(ReleaseMode::VendoredByName(pkg.clone()))
        }
        _ => Ok(ReleaseMode::Discovered),
    }
}

/// Only a no-manifest target with no recipe is special: it is skipped or
/// fails, as the target says.
#[derive(Debug, PartialEq, Eq)]
enum RecipeAction {
    Apply,
    Skip,
    Error,
}

const fn recipe_action(source: &TargetSource, has_recipe: bool) -> RecipeAction {
    match source {
        TargetSource::NoManifest { if_missing } if !has_recipe => match if_missing {
            MissingRecipe::Skip => RecipeAction::Skip,
            MissingRecipe::Error => RecipeAction::Error,
        },
        _ => RecipeAction::Apply,
    }
}

/// The old ref to diff against `sha`. There's one pin per package (normally a
/// single package); prefer an immutable rev over a mutable tag. `None` for a
/// brand-new package (no prior pin) or a same-rev re-pin (nothing to show).
fn diff_ref<'a>(
    old_refs: &'a [crate::commands::ci::recipes_upsert::OldRef],
    sha: &Sha40,
) -> Option<&'a str> {
    old_refs
        .iter()
        .find(|r| r.is_rev())
        .or_else(|| old_refs.first())
        .map(super::recipes_upsert::OldRef::value)
        .filter(|v| *v != sha.as_str())
}

/// Gremlin flavor text for PR bodies.
const GREMLINS: &[&str] = &[
    "🐉 A gremlin smelled a fresh release and dragged this recipe in by its tail.",
    "🐉 The recipe gremlins have been fed. They demand you click merge.",
    "🐉 *gremlin noises* — new version spotted, recipe updated, snacks expected.",
    "🐉 A wild recipe gremlin appeared and bumped the version while you weren't looking.",
    "🐉 Do not feed the gremlins after midnight. They already shipped this PR anyway.",
    "🐉 The gremlin in the build closet insists this recipe is ready. Trust the gremlin.",
];

/// The body's package list, the authoritative record of what a rolling PR
/// carries: the title is display-only and gets shortened once it has too many
/// packages to fit, so it can't be read back. Inverse of the `- <pkg> <tag>`
/// lines `pr_body` writes.
fn body_packages(body: &str) -> BTreeMap<PackageName, String> {
    // ponytail: any `- <word> <word>` bullet whose first word parses as a
    // package name reads as a package, so a hand-added bullet can still put a
    // bogus name in the title (nothing else). Use a fenced/HTML-comment block
    // if bodies ever grow other bullet lists.
    body.lines()
        .filter_map(|l| l.trim().strip_prefix("- "))
        .filter_map(|entry| entry.rsplit_once(' '))
        .filter_map(|(name, tag)| Some((PackageName::new(name).ok()?, tag.to_string())))
        .collect()
}

fn pr_body(diff: Option<&str>, packages: &BTreeMap<PackageName, String>) -> String {
    // ponytail: nanos-modulo pick, no rng dep needed for flavor text
    let idx = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .ok()
        .and_then(|d| usize::try_from(d.subsec_nanos()).ok())
        .and_then(|n| n.checked_rem(GREMLINS.len()))
        .unwrap_or(0);
    let mut body = GREMLINS.get(idx).copied().unwrap_or_default().to_string();
    body.push_str("\n\n**Releasing:**\n");
    for (name, tag) in packages {
        let _ = writeln!(body, "- {name} {tag}");
    }
    if let Some(url) = diff {
        let _ = write!(body, "\n\n**Diff since last release:** {url}");
    }
    body.push_str("\n\nAutomated by `mise ci recipes-pr`.");
    body
}

#[derive(Debug, PartialEq, Eq)]
enum NoopOutcome {
    /// Something is staged: commit it normally.
    Commit,
    /// Nothing staged, but we appended to an open PR: the branch still
    /// carries prior pending content, so skip the commit but keep pushing
    /// and refreshing the PR.
    SkipCommitKeepPush,
    /// Nothing staged and we reset from main (no open PR): there is nothing
    /// new to publish at all — return before push/PR steps.
    EarlyReturn,
}

const fn classify_noop(nothing_staged: bool, pr_open: bool) -> NoopOutcome {
    match (nothing_staged, pr_open) {
        (false, _) => NoopOutcome::Commit,
        (true, true) => NoopOutcome::SkipCommitKeepPush,
        (true, false) => NoopOutcome::EarlyReturn,
    }
}

#[cfg(test)]
#[path = "recipes_pr_tests.rs"]
mod tests;
