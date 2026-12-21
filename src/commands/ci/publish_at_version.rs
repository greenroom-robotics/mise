use clap::Args;
use color_eyre::eyre::{Result, WrapErr, bail, ensure};
use std::collections::BTreeMap;
use std::collections::btree_map::Entry;
use std::fmt;
use std::path::Path;
use std::str::FromStr;

use super::recipes_pr::{self, RecipeTarget, RecipesArgs, RecipesRelease, TargetSource};
use crate::consts::{DEFAULT_BRANCH, ORIGIN, PIXI_TOML};
use crate::gh;
use crate::git::{self, MergeTree, Tree, Worktree};
use crate::manifest::{Manifest, Package};
use crate::output::Reporter;
use crate::types::{PackageName, ReleaseTag, Sha40, Version};
use crate::version_file::{BumpPlan, VersionFiles};

const PUSH_ATTEMPTS: usize = 3;

/// Releases packages at a version chosen outside them: commits their version
/// bump on top of `--sha`, tags `<pkg>@<version>` there, brings the bump into
/// `--branch`, and pins it in the recipes repo.
#[derive(Args, Debug)]
pub struct PublishAtVersion {
    /// Version to release every package at, no leading 'v'.
    #[arg(long)]
    pub version: Version,
    /// Commit the release was built from. The version bump is committed on top
    /// of it.
    #[arg(long)]
    pub sha: Sha40,
    /// Branch the version bump is brought into.
    #[arg(long, default_value = DEFAULT_BRANCH)]
    pub branch: String,
    /// Globs over package directories, relative to the repo root (e.g.
    /// `libs/foo libs/bar*`). Each must match a directory whose pixi.toml
    /// declares a [package].
    #[arg(long, num_args = 1.., required = true)]
    pub package: Vec<PackageGlob>,
    /// Stop after the push, leaving the recipes repo untouched.
    #[arg(long, conflicts_with_all = ["recipes_repo", "lfs_packages"])]
    pub no_recipes_pr: bool,
    #[command(flatten)]
    pub recipes: RecipesArgs,
}

impl PublishAtVersion {
    pub fn run(self) -> Result<()> {
        let repo = git::toplevel(&std::env::current_dir()?)?;
        let released = self.release(&repo)?;
        println!("released {released}");
        released.set_step_outputs();
        if self.no_recipes_pr {
            return Ok(());
        }
        recipes_pr::publish(
            &mut Reporter::stderr(),
            &repo,
            &self.recipes,
            &released.into_recipes_release(),
        )
    }

    fn release(&self, repo: &Path) -> Result<Released> {
        let checkout = Worktree::detached(repo, &self.sha)?;
        let selection = Selection::resolve(checkout.path(), &self.package)?;
        let bump = Bump::compute(&checkout, &self.sha, &self.version, selection)?;
        let commit = push_release(repo, &self.branch, &bump)
            .wrap_err_with(|| format!("releasing onto {ORIGIN}/{}", self.branch))?;
        Ok(bump.released(commit))
    }
}

/// A `--package` value: a glob over package directories, relative to the repo
/// root, matched by git's `:(glob)` pathspec rules.
#[derive(Debug, Clone)]
pub struct PackageGlob(String);

impl PackageGlob {
    fn manifest_pathspec(&self) -> String {
        format!(":(glob){}/{PIXI_TOML}", self.0)
    }
}

impl FromStr for PackageGlob {
    type Err = color_eyre::eyre::Report;
    fn from_str(s: &str) -> Result<Self> {
        let glob = s.trim_end_matches('/');
        ensure!(
            !glob.is_empty() && !glob.starts_with('/'),
            "package glob must be a path relative to the repo root, got {s:?}"
        );
        ensure!(
            !glob.split('/').any(|segment| segment == ".."),
            "package glob must not leave the repo, got {s:?}"
        );
        Ok(Self(glob.to_string()))
    }
}

impl fmt::Display for PackageGlob {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

/// A package released by this command, with its directory relative to the
/// repo root (`None` = the root).
#[derive(Debug, Clone, PartialEq, Eq)]
struct ReleasedPackage {
    name: PackageName,
    subdir: Option<String>,
}

/// Packages released together: one version, tagged at one bump commit.
#[derive(Debug)]
struct Released {
    version: Version,
    commit: Sha40,
    packages: Vec<ReleasedPackage>,
}

impl Released {
    fn into_recipes_release(self) -> RecipesRelease {
        RecipesRelease {
            targets: self
                .packages
                .into_iter()
                .map(|package| RecipeTarget {
                    name: package.name,
                    source: TargetSource::Manifest {
                        subdir: package.subdir,
                    },
                })
                .collect(),
            version: self.version,
            sha: self.commit,
        }
    }
}

impl Released {
    fn tags(&self) -> Vec<String> {
        self.packages
            .iter()
            .map(|package| ReleaseTag::new(&package.name, &self.version).to_string())
            .collect()
    }

    fn set_step_outputs(&self) {
        gh::output::set("tags", &self.tags().join(" "));
        gh::output::set("commit", self.commit.as_str());
    }
}

impl fmt::Display for Released {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{} at {}", self.tags().join(", "), self.commit)
    }
}

/// The packages the `--package` globs select in a checkout, by name.
struct Selection(BTreeMap<PackageName, Selected>);

struct Selected {
    subdir: Option<String>,
    package: Package,
}

impl Selection {
    fn resolve(checkout: &Path, globs: &[PackageGlob]) -> Result<Self> {
        let mut selection = Self(BTreeMap::new());
        for glob in globs {
            for selected in Selected::matching(checkout, glob)? {
                selection.insert(selected)?;
            }
        }
        Ok(selection)
    }

    fn bump_plan(&self, version: &Version) -> Result<BumpPlan> {
        self.0
            .values()
            .try_fold(BumpPlan::default(), |plan, selected| {
                plan.bump(&VersionFiles::resolve(&selected.package)?, version)
            })
    }

    fn into_released(self) -> Vec<ReleasedPackage> {
        self.0
            .into_iter()
            .map(|(name, selected)| ReleasedPackage {
                name,
                subdir: selected.subdir,
            })
            .collect()
    }

    fn insert(&mut self, selected: Selected) -> Result<()> {
        let name = selected.package.identity().name;
        match self.0.entry(name) {
            Entry::Vacant(slot) => {
                slot.insert(selected);
            }
            Entry::Occupied(held) if held.get().subdir == selected.subdir => {}
            Entry::Occupied(held) => bail!(
                "package {} is declared in both {} and {}",
                held.key(),
                dir_label(held.get().subdir.as_deref()),
                dir_label(selected.subdir.as_deref())
            ),
        }
        Ok(())
    }
}

impl Selected {
    fn matching(checkout: &Path, glob: &PackageGlob) -> Result<Vec<Self>> {
        let found: Vec<Self> = git::ls_files(checkout, &glob.manifest_pathspec())?
            .iter()
            .map(|manifest| Self::read(checkout, manifest))
            .filter_map(Result::transpose)
            .collect::<Result<_>>()?;
        ensure!(
            !found.is_empty(),
            "--package {glob} matches no directory whose {PIXI_TOML} declares a [package]"
        );
        Ok(found)
    }

    fn read(checkout: &Path, manifest: &str) -> Result<Option<Self>> {
        let path = checkout.join(manifest);
        Ok(match Manifest::read(&path)? {
            Manifest::WorkspaceOnly => None,
            Manifest::Package(parsed) => Some(Self {
                subdir: subdir_of(manifest),
                package: Package::new(&path, parsed),
            }),
        })
    }
}

fn subdir_of(manifest: &str) -> Option<String> {
    Path::new(manifest)
        .parent()
        .and_then(Path::to_str)
        .filter(|dir| !dir.is_empty())
        .map(str::to_string)
}

fn dir_label(subdir: Option<&str>) -> &str {
    subdir.unwrap_or("the repo root")
}

/// The version bump of the release commit `base`: the tree it produces and
/// the packages it releases.
struct Bump {
    base: Sha40,
    tree: Tree,
    version: Version,
    packages: Vec<ReleasedPackage>,
}

impl Bump {
    fn compute(
        checkout: &Worktree,
        base: &Sha40,
        version: &Version,
        selection: Selection,
    ) -> Result<Self> {
        let plan = selection.bump_plan(version)?;
        let tree = git::stage_tree(checkout.path(), &plan.apply()?)?;
        Ok(Self {
            base: base.clone(),
            tree,
            version: version.clone(),
            packages: selection.into_released(),
        })
    }

    fn commit(&self, repo: &Path) -> Result<Sha40> {
        git::commit_tree(repo, &self.tree, &[&self.base], &self.message())
    }

    fn tags(&self) -> impl Iterator<Item = ReleaseTag> + '_ {
        self.packages
            .iter()
            .map(|package| ReleaseTag::new(&package.name, &self.version))
    }

    fn is_committed_as(&self, repo: &Path, commit: &Sha40) -> Result<bool> {
        let parents = git::parents(repo, commit)?;
        Ok(matches!(parents.as_slice(), [only] if *only == self.base)
            && git::tree_of(repo, commit)? == self.tree)
    }

    fn subject(&self) -> String {
        match self.packages.as_slice() {
            [one] => one.name.to_string(),
            many => format!("{} packages", many.len()),
        }
    }

    fn message(&self) -> String {
        let subject = format!(
            "chore(release): {} {} [skip ci]",
            self.subject(),
            self.version
        );
        if let [_] = self.packages.as_slice() {
            return subject;
        }
        let tags: Vec<String> = self.tags().map(|tag| tag.to_string()).collect();
        format!("{subject}\n\n{}", tags.join("\n"))
    }

    fn merge_message(&self) -> String {
        format!(
            "chore(release): merge {} {} [skip ci]",
            self.subject(),
            self.version
        )
    }

    fn released(self, commit: Sha40) -> Released {
        Released {
            version: self.version,
            commit,
            packages: self.packages,
        }
    }
}

/// What an existing `<pkg>@<version>` tag says about the release.
#[derive(Debug, Clone, PartialEq, Eq)]
enum ExistingTag {
    Absent,
    /// Names the version bump of the release commit, made by an earlier run.
    OurBump(Sha40),
    /// Names any other commit.
    Foreign(Sha40),
}

impl ExistingTag {
    fn classify(repo: &Path, tag: &ReleaseTag, bump: &Bump) -> Result<Self> {
        let Some(commit) = git::resolve_commit(repo, &tag_ref(tag))? else {
            return Ok(Self::Absent);
        };
        Ok(if bump.is_committed_as(repo, &commit)? {
            Self::OurBump(commit)
        } else {
            Self::Foreign(commit)
        })
    }
}

fn tag_ref(tag: &ReleaseTag) -> String {
    format!("refs/tags/{tag}")
}

/// The commit the release's existing tags agree on, or `None` when none
/// exists yet.
fn reusable_commit(tags: &[(ReleaseTag, ExistingTag)]) -> Result<Option<Sha40>> {
    let mut agreed: Option<&Sha40> = None;
    for (tag, existing) in tags {
        match existing {
            ExistingTag::Absent => {}
            ExistingTag::Foreign(commit) => bail!(
                "tag {tag} already exists at {commit}, which is not this release's \
                 version bump; refusing to move it"
            ),
            ExistingTag::OurBump(commit) => match agreed {
                Some(other) if other != commit => bail!(
                    "tags of this release name two different version bumps, {other} \
                     and {commit} ({tag})"
                ),
                _ => agreed = Some(commit),
            },
        }
    }
    Ok(agreed.cloned())
}

fn existing_tags(repo: &Path, bump: &Bump) -> Result<Vec<(ReleaseTag, ExistingTag)>> {
    bump.tags()
        .map(|tag| {
            let existing = ExistingTag::classify(repo, &tag, bump)?;
            Ok((tag, existing))
        })
        .collect()
}

fn absent(tags: Vec<(ReleaseTag, ExistingTag)>) -> Vec<ReleaseTag> {
    tags.into_iter()
        .filter(|(_, existing)| *existing == ExistingTag::Absent)
        .map(|(tag, _)| tag)
        .collect()
}

/// The bump commit to release, and the release tags it does not have yet.
struct Tagging {
    commit: Sha40,
    missing: Vec<ReleaseTag>,
}

impl Tagging {
    fn reconcile(repo: &Path, bump: &Bump) -> Result<Self> {
        let existing = existing_tags(repo, bump)?;
        let commit = match reusable_commit(&existing)? {
            Some(commit) => commit,
            None => bump.commit(repo)?,
        };
        Ok(Self {
            commit,
            missing: absent(existing),
        })
    }

    fn create_missing(&self, repo: &Path) -> Result<()> {
        self.missing
            .iter()
            .try_for_each(|tag| git::tag(repo, &tag.to_string(), &self.commit))
    }
}

/// How the bump commit reaches the branch, given the branch's tip on origin.
#[derive(Debug)]
enum Integration {
    /// The branch already holds the bump commit.
    AlreadyIntegrated,
    /// The branch is still at the release commit and moves to the bump commit.
    FastForward(Sha40),
    /// The branch moved past the release commit and moves to this merge of
    /// the bump commit into its tip.
    Merge(Sha40),
}

impl Integration {
    fn plan(repo: &Path, bump: &Bump, commit: &Sha40, tip: &Sha40) -> Result<Self> {
        if git::is_ancestor(repo, commit, tip)? {
            return Ok(Self::AlreadyIntegrated);
        }
        if *tip == bump.base {
            return Ok(Self::FastForward(commit.clone()));
        }
        ensure!(
            git::is_ancestor(repo, &bump.base, tip)?,
            "release commit {} is not an ancestor of the branch tip {tip}",
            bump.base
        );
        merge(repo, bump, commit, tip).map(Self::Merge)
    }

    const fn new_tip(&self) -> Option<&Sha40> {
        match self {
            Self::AlreadyIntegrated => None,
            Self::FastForward(tip) | Self::Merge(tip) => Some(tip),
        }
    }
}

impl fmt::Display for Integration {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::AlreadyIntegrated => f.write_str("already holds the version bump"),
            Self::FastForward(tip) => write!(f, "fast-forwarded to the version bump {tip}"),
            Self::Merge(tip) => write!(f, "merged the version bump as {tip}"),
        }
    }
}

fn merge(repo: &Path, bump: &Bump, commit: &Sha40, tip: &Sha40) -> Result<Sha40> {
    match git::merge_tree(repo, tip, commit)? {
        MergeTree::Clean(tree) => {
            git::commit_tree(repo, &tree, &[tip, commit], &bump.merge_message())
        }
        MergeTree::Conflicted(paths) => bail!(
            "merging the version bump {commit} into {tip} conflicts in {}",
            paths.join(", ")
        ),
    }
}

enum Attempt {
    Pushed(Sha40),
    BranchMoved,
}

/// Pushes the bump commit's tags and the branch update in one atomic push,
/// starting over when the branch moves in the meantime. Returns the bump
/// commit.
fn push_release(repo: &Path, branch: &str, bump: &Bump) -> Result<Sha40> {
    for _ in 0..PUSH_ATTEMPTS {
        match push_attempt(repo, branch, bump)? {
            Attempt::Pushed(commit) => return Ok(commit),
            Attempt::BranchMoved => {
                tracing::warn!("{ORIGIN}/{branch} moved during the push; integrating again");
            }
        }
    }
    bail!("{ORIGIN}/{branch} moved during each of {PUSH_ATTEMPTS} push attempts")
}

fn push_attempt(repo: &Path, branch: &str, bump: &Bump) -> Result<Attempt> {
    let tip = git::fetch_tip_and_tags(repo, branch)?;
    let tagging = Tagging::reconcile(repo, bump)?;
    let integration = Integration::plan(repo, bump, &tagging.commit, &tip)?;
    tagging.create_missing(repo)?;
    let Err(rejection) = git::push_atomic(repo, &refspecs(branch, &integration, bump)) else {
        println!("{ORIGIN}/{branch} {integration}");
        return Ok(Attempt::Pushed(tagging.commit));
    };
    if git::fetch_tip_and_tags(repo, branch)? == tip {
        return Err(rejection);
    }
    Ok(Attempt::BranchMoved)
}

fn refspecs(branch: &str, integration: &Integration, bump: &Bump) -> Vec<String> {
    integration
        .new_tip()
        .map(|tip| format!("{tip}:refs/heads/{branch}"))
        .into_iter()
        .chain(bump.tags().map(|tag| tag_ref(&tag)))
        .collect()
}

#[cfg(test)]
#[path = "publish_at_version_tests.rs"]
mod tests;
