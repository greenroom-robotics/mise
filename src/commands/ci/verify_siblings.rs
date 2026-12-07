use clap::Args;
use color_eyre::eyre::{ContextCompat, Result, WrapErr};
use std::collections::BTreeSet;
use std::ffi::OsStr;
use std::fmt;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

use super::recipes_upsert::{self, RecipeRoute};
use super::siblings::{self, SiblingGraph};
use crate::consts::{DEFAULT_BRANCH, PIXI_TOML, RECIPES_REPO};
use crate::manifest::{self, Package};
use crate::types::{PackageName, Version};
use crate::{gh, git};

/// semantic-release prepare-step guard: no sibling referenced via a `path =`
/// dep may have changed what its recipe builds since its latest
/// `<pkg>@<ver>` tag.
///
/// Runs before bump-pixi; releases in the same run are already tagged by
/// the time a dependent's prepare fires (topo order), so this single check
/// covers all safe cases. Not for direct use.
#[derive(Args, Debug)]
pub struct VerifySiblings {
    /// pixi.toml of the package about to be released.
    #[arg(long)]
    pub pixi_toml: PathBuf,
    /// Directory containing per-package pixi workspaces.
    #[arg(long, default_value = "packages")]
    pub package_dir: PathBuf,
    /// owner/repo of the recipes repository.
    #[arg(long, default_value = RECIPES_REPO)]
    pub recipes_repo: String,
}

impl VerifySiblings {
    pub fn run(&self) -> Result<()> {
        self.verify_against(|| clone_recipes_repo(&self.recipes_repo))
    }

    /// Checks every sibling that changed since its tag, calling
    /// `clone_recipes` only when at least one did.
    fn verify_against(&self, clone_recipes: impl FnOnce() -> Result<TempDir>) -> Result<()> {
        let Some(drifted) = self.drifted_path_deps()? else {
            return Ok(());
        };
        let recipes = clone_recipes()?;
        drifted.verify(recipes.path())
    }

    /// `None` when the consumer has no `path =` sibling that changed since
    /// its tag.
    fn drifted_path_deps(&self) -> Result<Option<DriftedPathDeps>> {
        let graph = siblings::analyze(&manifest::discover(&self.package_dir, None)?);
        let consumer = Package::read(&self.pixi_toml)?.identity().name;
        let Some(names) = graph.path_deps.get(&consumer) else {
            return Ok(None);
        };
        let tags = git::tags(&self.package_dir)?;
        let siblings = names
            .iter()
            .map(|name| ReleasedSibling::resolve(&graph, &tags, name, &consumer)?.drifted())
            .filter_map(Result::transpose)
            .collect::<Result<Vec<_>>>()?;
        Ok((!siblings.is_empty()).then_some(DriftedPathDeps { consumer, siblings }))
    }
}

fn clone_recipes_repo(repo: &str) -> Result<TempDir> {
    let dir = TempDir::new()?;
    git::shallow_clone(&gh::clone_url(repo), DEFAULT_BRANCH, dir.path())?;
    Ok(dir)
}

/// The package about to be released and those of its `path =` siblings that
/// changed since their tags.
struct DriftedPathDeps {
    consumer: PackageName,
    siblings: Vec<DriftedSibling>,
}

impl DriftedPathDeps {
    fn verify(self, recipes_root: &Path) -> Result<()> {
        for DriftedSibling { sibling, changed } in self.siblings {
            let route = recipes_upsert::classify(recipes_root, &sibling.name)?;
            let changes = material_changes(DriftCheck::from(&route), &sibling, changed)?;
            ensure_unchanged(&self.consumer, &sibling, &route, &changes)?;
        }
        Ok(())
    }
}

/// A sibling package and the tag of its latest release.
struct ReleasedSibling {
    name: PackageName,
    dir: PathBuf,
    tag: String,
}

impl ReleasedSibling {
    fn resolve(
        graph: &SiblingGraph,
        tags: &[String],
        name: &PackageName,
        consumer: &PackageName,
    ) -> Result<Self> {
        let dir = graph
            .dirs
            .get(name)
            .with_context(|| format!("sibling {name} not found in graph"))?;
        let version = latest_tagged_version(tags, name).with_context(|| {
            format!(
                "sibling {name} (path dep of {consumer}) has never been released \
                 (no release tag {name}@*). Release it first."
            )
        })?;
        Ok(Self {
            name: name.clone(),
            dir: dir.clone(),
            tag: format!("{name}@{version}"),
        })
    }

    /// `None` when no file under the sibling changed since its tag.
    fn drifted(self) -> Result<Option<DriftedSibling>> {
        let changed = git::changed_paths(&self.dir, &self.tag, "HEAD")?;
        Ok((!changed.is_empty()).then_some(DriftedSibling {
            sibling: self,
            changed,
        }))
    }
}

/// A released sibling and the files, relative to its directory, that changed
/// since its tag.
struct DriftedSibling {
    sibling: ReleasedSibling,
    changed: Vec<String>,
}

/// Which changes since a sibling's release tag count against it.
#[derive(Debug, Clone, Copy)]
enum DriftCheck {
    /// Every changed file.
    AnyByte,
    /// Only changes to what a pixi build of the package reads.
    BuildInputs,
}

impl From<&RecipeRoute> for DriftCheck {
    fn from(route: &RecipeRoute) -> Self {
        match route {
            RecipeRoute::Vendored { .. } | RecipeRoute::Rosdistro => Self::AnyByte,
            RecipeRoute::PixiNative(_) => Self::BuildInputs,
        }
    }
}

/// A change since a sibling's release tag that alters what its recipe builds.
#[derive(Debug)]
enum MaterialChange {
    /// A file, relative to the sibling's directory.
    File(String),
    /// A dotted table of the sibling's pixi.toml whose build inputs differ.
    ManifestTable(String),
}

impl fmt::Display for MaterialChange {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::File(path) => f.write_str(path),
            Self::ManifestTable(table) => write!(f, "{PIXI_TOML} [{table}]"),
        }
    }
}

fn material_changes(
    check: DriftCheck,
    sibling: &ReleasedSibling,
    changed: Vec<String>,
) -> Result<Vec<MaterialChange>> {
    match check {
        DriftCheck::AnyByte => Ok(changed.into_iter().map(MaterialChange::File).collect()),
        DriftCheck::BuildInputs => build_input_changes(sibling, changed),
    }
}

/// What a changed file means for a pixi build of the package.
enum PathKind {
    Ignored,
    /// The package's own pixi.toml, which mixes build inputs with workspace
    /// and metadata settings.
    Manifest,
    Material,
}

impl PathKind {
    fn of(path: &Path) -> Self {
        if path == Path::new(PIXI_TOML) {
            Self::Manifest
        } else if is_outside_build(path) {
            Self::Ignored
        } else {
            Self::Material
        }
    }
}

fn is_outside_build(path: &Path) -> bool {
    path.file_name() == Some(OsStr::new("pixi.lock"))
        || path.components().any(|c| c.as_os_str() == ".pixi")
        || path
            .extension()
            .is_some_and(|ext| ext.eq_ignore_ascii_case("md"))
}

fn build_input_changes(
    sibling: &ReleasedSibling,
    changed: Vec<String>,
) -> Result<Vec<MaterialChange>> {
    let mut material = Vec::new();
    for path in changed {
        match PathKind::of(Path::new(&path)) {
            PathKind::Ignored => {}
            PathKind::Manifest => material.extend(manifest_changes(sibling)?),
            PathKind::Material => material.push(MaterialChange::File(path)),
        }
    }
    Ok(material)
}

fn manifest_changes(sibling: &ReleasedSibling) -> Result<Vec<MaterialChange>> {
    let released = build_view_at(&sibling.dir, &sibling.tag)?;
    let head = build_view_at(&sibling.dir, "HEAD")?;
    Ok(differing_tables(&released, &head)
        .into_iter()
        .map(MaterialChange::ManifestTable)
        .collect())
}

fn build_view_at(dir: &Path, rev: &str) -> Result<toml::Table> {
    let text = git::file_at(dir, rev, PIXI_TOML)?.unwrap_or_default();
    let manifest = text
        .parse::<toml::Table>()
        .with_context(|| format!("parsing {PIXI_TOML} at {rev} in {}", dir.display()))?;
    Ok(build_view(manifest))
}

/// Top-level tables that configure the workspace and never reach a package build.
const WORKSPACE_ONLY_TABLES: [&str; 7] = [
    "tasks",
    "feature",
    "environments",
    "dependencies",
    "activation",
    "pypi-dependencies",
    "target",
];

/// The `[workspace]` keys a package build reads.
const WORKSPACE_BUILD_KEYS: [&str; 5] = [
    "channels",
    "channel-priority",
    "exclude-newer",
    "build-variants",
    "build-variants-files",
];

/// `[package]` metadata keys, which affect neither how the package builds nor
/// what its consumers depend on.
const PACKAGE_NON_BUILD_KEYS: [&str; 8] = [
    "description",
    "license",
    "license-file",
    "authors",
    "homepage",
    "repository",
    "documentation",
    "readme",
];

/// `manifest` with every setting a package build ignores removed.
fn build_view(mut manifest: toml::Table) -> toml::Table {
    manifest.retain(|key, _| !WORKSPACE_ONLY_TABLES.contains(&key));
    if let Some(toml::Value::Table(workspace)) = manifest.get_mut("workspace") {
        workspace.retain(|key, _| WORKSPACE_BUILD_KEYS.contains(&key));
    }
    if let Some(toml::Value::Table(package)) = manifest.get_mut("package") {
        package.retain(|key, _| !PACKAGE_NON_BUILD_KEYS.contains(&key));
    }
    manifest
}

/// Dotted names of the innermost tables whose values differ between `old`
/// and `new`, comparing a table present on one side only with an empty one;
/// a differing top-level value is named by its own key.
fn differing_tables(old: &toml::Table, new: &toml::Table) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    collect_differing_tables(None, old, new, &mut out);
    out
}

fn collect_differing_tables(
    table: Option<&str>,
    old: &toml::Table,
    new: &toml::Table,
    out: &mut BTreeSet<String>,
) {
    let keys: BTreeSet<&String> = old.keys().chain(new.keys()).collect();
    for key in keys {
        let name = table.map_or_else(|| key.clone(), |table| format!("{table}.{key}"));
        match (old.get(key), new.get(key)) {
            (Some(toml::Value::Table(old_child)), Some(toml::Value::Table(new_child))) => {
                collect_differing_tables(Some(&name), old_child, new_child, out);
            }
            (Some(toml::Value::Table(child)), None) | (None, Some(toml::Value::Table(child))) => {
                collect_differing_tables(Some(&name), child, &toml::Table::new(), out);
            }
            (old_value, new_value) if old_value != new_value => {
                out.insert(table.map_or(name, str::to_string));
            }
            _ => {}
        }
    }
}

fn ensure_unchanged(
    consumer: &PackageName,
    sibling: &ReleasedSibling,
    route: &RecipeRoute,
    changes: &[MaterialChange],
) -> Result<()> {
    if changes.is_empty() {
        return Ok(());
    }
    let listed = changes
        .iter()
        .map(ToString::to_string)
        .collect::<Vec<_>>()
        .join(", ");
    let ReleasedSibling { name, tag, .. } = sibling;
    color_eyre::eyre::bail!(
        "sibling {name} ({route}) has changed since {tag} and is not releasing in \
         this run — {consumer}'s derived pin would not match published content. \
         Changed: {listed}. Remedy: give {name} a releasable commit (fix:/feat:) \
         so it releases in the same run, or release it manually first."
    )
}

/// Highest version among tags shaped `<pkg>@<version>`, as written in the tag.
///
/// Ordering is [`Version`]'s, i.e. semver's: release versions beat prereleases
/// at the same triple, and numeric prerelease identifiers compare numerically,
/// so `alpha.10` beats `alpha.2`.
///
/// A tag whose suffix will not parse still counts as a release — it just
/// cannot be ordered, so it ranks below every tag that will, and only wins if
/// nothing else is there. The caller reads `None` as "never released" and
/// refuses to proceed, so dropping such tags outright would turn an
/// unrecognised tag into a blocked release rather than a mis-ordered one.
pub fn latest_tagged_version<'a>(tags: &'a [String], pkg: &PackageName) -> Option<&'a str> {
    let prefix = format!("{pkg}@");
    let mut best: Option<(Version, &str)> = None;
    let mut unordered: Option<&str> = None;
    for text in tags.iter().filter_map(|t| t.strip_prefix(&prefix)) {
        match Version::parse(text) {
            Ok(v) => {
                if best.as_ref().is_none_or(|(top, _)| v >= *top) {
                    best = Some((v, text));
                }
            }
            Err(e) => {
                tracing::warn!("tag {pkg}@{text} is not orderable, ranking it last: {e:#}");
                unordered.get_or_insert(text);
            }
        }
    }
    best.map(|(_, text)| text).or(unordered)
}

#[cfg(test)]
#[path = "verify_siblings_tests.rs"]
mod tests;
