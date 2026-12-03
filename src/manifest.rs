//! `pixi.toml`: one reader, one writer.
//!
//! * **Read** — [`Manifest`] / [`PackageManifest`], a serde model. Lossy
//!   (comments, key order and spacing are gone) and cannot write.
//! * **Write** — the `toml_edit` functions ([`set_package_version`],
//!   [`resolve_path_deps`], [`prepend_channels`]).
//!
//! Rewrites edit only the values they change; never round-trip a manifest
//! through the serde model.
//!
//! [`Package`] is the two joined at the point of discovery: a manifest parsed
//! once, carrying the directory that owns it.

use color_eyre::eyre::{Result, WrapErr, bail, eyre};
use serde::Deserialize;
use std::fmt;
use std::path::{Component, Path, PathBuf};

use crate::consts::PIXI_TOML;
use crate::types::{LocalChannel, PackageName, SiblingPinStyle, Version};
use crate::version_file::ListedVersionFile;
use url::Url;

/// The dependency tables a pixi package can declare, in scan order.
///
/// One list because the readers and the writer have to agree: a table missing
/// from a reader is a sibling edge nobody sees (a release ordered wrong), and a
/// table missing from the writer leaves a `path =` dep unresolved. `[dependencies]` holds only the self-as-workspace-member idiom
/// today but is scanned for safety.
pub const DEP_TABLES: &[&[TableSeg]] = &[
    &[TableSeg::Key("dependencies")],
    &[TableSeg::Key("package"), TableSeg::Key("run-dependencies")],
    &[TableSeg::Key("package"), TableSeg::Key("host-dependencies")],
    &[
        TableSeg::Key("package"),
        TableSeg::Key("build-dependencies"),
    ],
    &[
        TableSeg::Key("package"),
        TableSeg::Key("extra-dependencies"),
        TableSeg::EachChild,
    ],
];

/// A key in a dependency table: a package, or an `if(...)` condition whose
/// value is a table of packages. Pixi does not nest conditions.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DepKey {
    Package(PackageName),
    Condition,
}

impl DepKey {
    pub fn parse(key: &str) -> Result<Self> {
        if key.starts_with("if(") && key.ends_with(')') {
            Ok(Self::Condition)
        } else {
            PackageName::new(key).map(Self::Package)
        }
    }
}

/// One step of a [`DEP_TABLES`] path.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TableSeg {
    /// The child table under this key.
    Key(&'static str),
    /// Every child table, such as each `[package.extra-dependencies.<extra>]`.
    EachChild,
}

// ---------------------------------------------------------------------------
// Read view
// ---------------------------------------------------------------------------

/// A parsed `pixi.toml`.
#[derive(Debug)]
#[allow(clippy::large_enum_variant)]
pub enum Manifest {
    /// No `[package]` table: a dev/test environment for something this repo
    /// does not publish — no version to release, nothing for `pixi build`.
    WorkspaceOnly,
    /// Declares a `[package]` table: a releasable, buildable package.
    Package(PackageManifest),
}

/// The read view of a manifest that declares a `[package]`.
#[derive(Debug)]
pub struct PackageManifest {
    package: PackageSection,
    crate_source: CrateSource,
    /// `[tool.mise].version-files`.
    listed_version_files: Vec<ListedVersionFile>,
    /// Every dependency entry across [`DEP_TABLES`], in that order.
    deps: Vec<Dep>,
}

/// A package's name and version together. Both keys are required to
/// deserialize `[package]`, so a manifest that parses into a
/// [`PackageManifest`] always has an identity.
#[derive(Debug, PartialEq, Eq)]
pub struct PackageIdentity {
    pub name: PackageName,
    pub version: Version,
}

/// Where the crate that `[package.build]` compiles lives.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CrateSource {
    /// No `source` key: the crate is the package directory itself.
    PackageDir,
    /// `source.path`: a subdirectory of the package directory.
    Subpath(PathBuf),
    /// `source` without a local `path` (git, url): nothing on disk to bump.
    NonLocal,
}

/// One entry from a dependency table: the dep *key* — which is the channel
/// artifact name, not necessarily the sibling's `package.name` — and its
/// requirement value.
#[derive(Debug)]
pub struct Dep {
    pub name: PackageName,
    value: toml::Value,
}

#[derive(Debug, Deserialize)]
struct ManifestRaw {
    /// Left as a raw value so the `[package]` table is deserialized separately
    /// and its errors can be attributed to that table by name.
    #[serde(default)]
    package: Option<toml::Value>,
}

/// `[tool.mise]`, which only this tool reads, so an unknown key in it is a
/// typo rather than another tool's setting.
#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, rename_all = "kebab-case")]
struct MiseTable {
    #[serde(default)]
    version_files: Vec<ListedVersionFile>,
}

impl MiseTable {
    fn parse(manifest: &toml::Value) -> Result<Self> {
        manifest
            .get("tool")
            .and_then(|tool| tool.get("mise"))
            .cloned()
            .map_or_else(|| Ok(Self::default()), toml::Value::try_into)
            .context("[tool.mise]")
    }
}

/// Both identity keys are required: a `[package]` table that does not name and
/// version itself is rejected here, once, rather than at every use.
#[derive(Debug, Deserialize)]
struct PackageSection {
    name: PackageName,
    version: Version,
    #[serde(default)]
    build: BuildSection,
}

#[derive(Debug, Default, Deserialize)]
struct BuildSection {
    source: Option<SourceSection>,
}

#[derive(Debug, Deserialize)]
struct SourceSection {
    path: Option<PathBuf>,
}

impl From<BuildSection> for CrateSource {
    fn from(build: BuildSection) -> Self {
        match build.source {
            None => Self::PackageDir,
            Some(SourceSection { path: Some(path) }) => Self::Subpath(path),
            Some(SourceSection { path: None }) => Self::NonLocal,
        }
    }
}

impl Manifest {
    pub fn parse(text: &str) -> Result<Self> {
        let value: toml::Value = toml::from_str(text)?;
        let deps = collect_deps(&value)?;
        let mise = MiseTable::parse(&value);
        let raw: ManifestRaw = value.try_into()?;
        Ok(match raw.package {
            None => Self::WorkspaceOnly,
            Some(package) => {
                let mut package: PackageSection = package.try_into().context("[package]")?;
                let crate_source = std::mem::take(&mut package.build).into();
                Self::Package(PackageManifest {
                    package,
                    crate_source,
                    listed_version_files: mise?.version_files,
                    deps,
                })
            }
        })
    }

    pub fn read(manifest_path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(manifest_path)
            .with_context(|| format!("reading {}", manifest_path.display()))?;
        Self::parse(&text).with_context(|| format!("parsing {}", manifest_path.display()))
    }
}

/// Every dependency entry in [`DEP_TABLES`] order.
fn collect_deps(value: &toml::Value) -> Result<Vec<Dep>> {
    let mut out = Vec::new();
    for table_path in DEP_TABLES {
        for_each_table_at(value, table_path, &mut Vec::new(), &mut |keys, table| {
            collect_table_deps(keys, table, false, &mut out)
        })?;
    }
    Ok(out)
}

/// Push the deps of one dependency table; `in_condition` is whether `table`
/// is itself the value of an `if(...)` key.
fn collect_table_deps(
    keys: &[&str],
    table: &toml::Table,
    in_condition: bool,
    out: &mut Vec<Dep>,
) -> Result<()> {
    for (key, value) in table {
        match DepKey::parse(key)
            .with_context(|| format!("dependency key in [{}]", keys.join(".")))?
        {
            DepKey::Package(name) => out.push(Dep {
                name,
                value: value.clone(),
            }),
            DepKey::Condition if in_condition => {
                bail!("nested condition {key:?} in [{}]", keys.join("."))
            }
            DepKey::Condition => {
                let inner = value.as_table().ok_or_else(|| {
                    eyre!("condition {key:?} in [{}] is not a table", keys.join("."))
                })?;
                let mut inner_keys = keys.to_vec();
                inner_keys.push(key);
                collect_table_deps(&inner_keys, inner, true, out)?;
            }
        }
    }
    Ok(())
}

/// Walk `path` from `value`, calling `f` with each table it names and the
/// concrete keys that led there.
fn for_each_table_at<'v>(
    value: &'v toml::Value,
    path: &[TableSeg],
    keys: &mut Vec<&'v str>,
    f: &mut dyn FnMut(&[&str], &toml::Table) -> Result<()>,
) -> Result<()> {
    let Some(table) = value.as_table() else {
        return Ok(());
    };
    let Some((seg, rest)) = path.split_first() else {
        return f(keys, table);
    };
    let children: Box<dyn Iterator<Item = (&String, &toml::Value)>> = match seg {
        TableSeg::Key(key) => Box::new(table.get_key_value(*key).into_iter()),
        TableSeg::EachChild => Box::new(table.iter()),
    };
    for (key, child) in children {
        keys.push(key);
        let walked = for_each_table_at(child, rest, keys, f);
        keys.pop();
        walked?;
    }
    Ok(())
}

impl Dep {
    /// The `path = "..."` of a local dep, relative to the consumer's
    /// directory. Includes the self-as-workspace-member idiom (`path = "."`);
    /// callers exclude it.
    pub fn path(&self) -> Option<&str> {
        self.value.get("path").and_then(toml::Value::as_str)
    }

    /// The `path = "..."` of a local dep on another package, relative to
    /// `dir`, the consumer's directory.
    #[must_use]
    pub fn sibling_path(&self, dir: &Path) -> Option<&str> {
        self.path().filter(|p| !is_self_path(dir, p))
    }
}

/// Whether `path`, relative to `dir`, names `dir` itself: the
/// self-as-workspace-member idiom.
#[must_use]
pub fn is_self_path(dir: &Path, path: &str) -> bool {
    let dir = std::path::absolute(Path::new(".").join(dir))
        .map_or_else(|_| normalize(dir), |abs| normalize(&abs));
    normalize(&dir.join(path)) == dir
}

/// Lexical path normalization (no fs access): resolves `.` and `..`.
pub(crate) fn normalize(p: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for c in p.components() {
        match c {
            Component::CurDir => {}
            Component::ParentDir => {
                if !out.pop() {
                    out.push("..");
                }
            }
            other => out.push(other.as_os_str()),
        }
    }
    out
}

impl PackageManifest {
    pub fn parse(text: &str) -> Result<Self> {
        match Manifest::parse(text)? {
            Manifest::Package(m) => Ok(m),
            Manifest::WorkspaceOnly => Err(color_eyre::eyre::eyre!(
                "no [package] section — workspace-only manifests are dev \
                 environments, not releasable packages"
            )),
        }
    }

    #[must_use]
    pub const fn name(&self) -> &PackageName {
        &self.package.name
    }

    #[must_use]
    pub const fn version(&self) -> &Version {
        &self.package.version
    }

    #[must_use]
    pub fn identity(&self) -> PackageIdentity {
        PackageIdentity {
            name: self.package.name.clone(),
            version: self.package.version.clone(),
        }
    }

    #[must_use]
    pub const fn crate_source(&self) -> &CrateSource {
        &self.crate_source
    }

    #[must_use]
    pub fn listed_version_files(&self) -> &[ListedVersionFile] {
        &self.listed_version_files
    }

    /// Every dependency entry, across all of [`DEP_TABLES`].
    #[must_use]
    pub fn deps(&self) -> &[Dep] {
        &self.deps
    }

    /// Relative `path =` values of every dep on another package, for a
    /// manifest in `dir`.
    pub fn path_dep_rel_paths(&self, dir: &Path) -> Vec<String> {
        self.deps
            .iter()
            .filter_map(|d| d.sibling_path(dir))
            .map(str::to_string)
            .collect()
    }
}

// ---------------------------------------------------------------------------
// Discovered package
// ---------------------------------------------------------------------------

/// A package discovered on disk: its manifest parsed once, with the directory
/// that owns it.
#[derive(Debug)]
pub struct Package {
    /// Path to the package's `pixi.toml`, as given to discovery.
    pub manifest_path: PathBuf,
    /// The directory holding the manifest.
    pub dir: PathBuf,
    pub manifest: PackageManifest,
}

impl Package {
    /// Read a manifest that must declare a `[package]`; a workspace-only
    /// manifest is an error. Use [`Manifest::read`] where the workspace-only
    /// case is a legitimate outcome (discovery, routing probes).
    pub fn read(manifest_path: &Path) -> Result<Self> {
        match Manifest::read(manifest_path)? {
            Manifest::Package(manifest) => Ok(Self::new(manifest_path, manifest)),
            Manifest::WorkspaceOnly => color_eyre::eyre::bail!(
                "{} has no [package] section — workspace-only manifests are dev \
                 environments, not releasable packages",
                manifest_path.display()
            ),
        }
    }

    pub(crate) fn new(manifest_path: &Path, manifest: PackageManifest) -> Self {
        Self {
            manifest_path: manifest_path.to_path_buf(),
            // A manifest path always has a parent; `pixi.toml` on its own has
            // the empty path, which joins and displays as the cwd-relative dir.
            dir: manifest_path
                .parent()
                .map_or_else(PathBuf::new, Path::to_path_buf),
            manifest,
        }
    }

    #[must_use]
    pub fn identity(&self) -> PackageIdentity {
        self.manifest.identity()
    }

    /// The directory of the crate this package builds, `None` when its
    /// source is not on disk.
    #[must_use]
    pub fn crate_dir(&self) -> Option<PathBuf> {
        match self.manifest.crate_source() {
            CrateSource::PackageDir => Some(self.dir.clone()),
            CrateSource::Subpath(path) => Some(self.dir.join(path)),
            CrateSource::NonLocal => None,
        }
    }
}

/// What discovery found at one candidate `pixi.toml`. Discovery sweeps a
/// directory nobody curated for it, and a manifest it cannot use usually says
/// nothing about its neighbours — each variant lets the sweep decide per kind
/// instead of aborting on all of them.
enum Candidate {
    Parsed(TestTarget),
    /// Unreadable or unparseable, in a way that says nothing about whether this
    /// was ever meant to be a releasable package.
    Unusable {
        path: PathBuf,
        error: color_eyre::eyre::Report,
    },
    /// Declares a `[package]` that does not give this tool a readable `name`
    /// and `version` — either key absent, or spelled in a way our newtypes
    /// reject. This *is* a package, so it is fatal even in a tolerant sweep.
    UnreadableIdentity {
        path: PathBuf,
        error: color_eyre::eyre::Report,
    },
    /// Declares a `[package]` whose `[tool.mise]` this tool cannot read. That
    /// table is only for this tool, so it is fatal even in a tolerant sweep.
    UnreadableMiseTable {
        path: PathBuf,
        error: color_eyre::eyre::Report,
    },
}

impl Candidate {
    fn read(manifest_path: &Path) -> Self {
        let text = match std::fs::read_to_string(manifest_path) {
            Ok(text) => text,
            Err(e) => {
                return Self::Unusable {
                    path: manifest_path.to_path_buf(),
                    error: color_eyre::eyre::Report::new(e)
                        .wrap_err(format!("reading {}", manifest_path.display())),
                };
            }
        };
        match Manifest::parse(&text).with_context(|| format!("parsing {}", manifest_path.display()))
        {
            Ok(manifest) => Self::Parsed(TestTarget::new(manifest_path, manifest)),
            Err(error) => {
                let path = manifest_path.to_path_buf();
                if declares_unreadable_identity(&text) {
                    Self::UnreadableIdentity { path, error }
                } else if declares_unreadable_mise_table(&text) {
                    Self::UnreadableMiseTable { path, error }
                } else {
                    Self::Unusable { path, error }
                }
            }
        }
    }

    /// The parsed manifest, if this candidate is one.
    ///
    /// An unusable manifest is named in a warning and dropped — silence would
    /// make a typo in one manifest look like a package that simply isn't
    /// there. A manifest whose *identity* is unreadable is an error instead:
    /// dropping it would take a package that exists, and that a release run is
    /// very likely meant to include, out of the run without failing it.
    fn into_test_target(self) -> Result<Option<TestTarget>> {
        match self {
            Self::Parsed(target) => Ok(Some(target)),
            Self::Unusable { path, error } => {
                tracing::warn!("skipping {}: {error:#}", path.display());
                Ok(None)
            }
            Self::UnreadableIdentity { path, error } => Err(error.wrap_err(format!(
                "{} declares a package this tool cannot identify; it would have been \
                 skipped and never built",
                path.display()
            ))),
            Self::UnreadableMiseTable { path, error } => Err(error.wrap_err(format!(
                "{} declares a package with an invalid [tool.mise]; it would have been \
                 skipped and never built",
                path.display()
            ))),
        }
    }
}

/// Whether `text` is valid TOML declaring a `[package]` table whose `name` or
/// `version` is missing, or is not a string our own newtypes accept.
///
/// Limited to identity: a `[package]` that fails to parse for any other
/// reason, such as an invalid dependency key, is not fatal.
/// The table check is load-bearing: a `package` key that is not a table
/// (`package = "oops"`, a stray `[[package]]`) is a malformed manifest, not a
/// package that names itself unreadably — it stays a tolerated skip so one
/// broken file cannot abort discovery for its siblings.
fn declares_unreadable_identity(text: &str) -> bool {
    let Ok(value) = toml::from_str::<toml::Value>(text) else {
        return false;
    };
    let Some(package) = value.get("package").filter(|v| v.is_table()) else {
        return false;
    };
    let unreadable = |key: &str, accepts: fn(&str) -> bool| {
        !package
            .get(key)
            .and_then(|v| v.as_str())
            .is_some_and(accepts)
    };
    unreadable("name", |s| PackageName::new(s).is_ok())
        || unreadable("version", |s| Version::parse(s).is_ok())
}

/// Whether `text` is valid TOML declaring a `[package]` table and a
/// `[tool.mise]` that does not parse.
fn declares_unreadable_mise_table(text: &str) -> bool {
    toml::from_str::<toml::Value>(text).is_ok_and(|value| {
        value.get("package").is_some_and(toml::Value::is_table) && MiseTable::parse(&value).is_err()
    })
}

/// Discover per-package pixi workspaces under `package_dir`, parsing each
/// manifest exactly once.
///
/// If `filter` is `Some(name)`, returns only that package, and any problem
/// reading it is an error: an explicit request is answered or refused, never
/// quietly turned into an empty result.
///
/// Unfiltered, this is a tolerant sweep. Manifests with no `[package]` table
/// are skipped silently (see [`Manifest::WorkspaceOnly`]); manifests that fail
/// to read or parse are logged and skipped. Failure must not be contagious —
/// one mistyped key in a monorepo would otherwise block the release of every
/// unrelated package sitting beside it.
pub fn discover(package_dir: &Path, filter: Option<&PackageName>) -> Result<Vec<Package>> {
    // Root-package layout: package_dir itself holds the package's pixi.toml.
    // A workspace-only or unusable root manifest falls through to the
    // per-subdir scan; an unreadable *identity* is fatal (silently skipping
    // would drop a real package from the release).
    let root_pixi = package_dir.join(PIXI_TOML);
    if root_pixi.exists()
        && let Some(TestTarget::Package(pkg)) = Candidate::read(&root_pixi).into_test_target()?
    {
        let id = pkg.identity();
        match filter {
            Some(name) if *name != id.name => {
                color_eyre::eyre::bail!("package {name} not found; root package is {}", id.name)
            }
            _ => return Ok(vec![*pkg]),
        }
    }

    if let Some(name) = filter {
        let pixi = package_dir.join(name.as_str()).join(PIXI_TOML);
        if !pixi.exists() {
            color_eyre::eyre::bail!("package {name} not found at {}", pixi.display());
        }
        let manifest = match Manifest::read(&pixi)? {
            Manifest::Package(m) => m,
            Manifest::WorkspaceOnly => color_eyre::eyre::bail!(
                "package {name} has no [package] section in {} — workspace-only \
                 manifests are dev environments, not releasable packages",
                pixi.display()
            ),
        };
        return Ok(vec![Package::new(&pixi, manifest)]);
    }

    Ok(sweep(package_dir)?
        .into_iter()
        .filter_map(TestTarget::into_package)
        .collect())
}

/// Every parsed manifest one directory below `package_dir`, sorted by path.
/// See [`Candidate::into_test_target`] for what is skipped and what is fatal.
fn sweep(package_dir: &Path) -> Result<Vec<TestTarget>> {
    let mut out = Vec::new();
    let entries = std::fs::read_dir(package_dir)
        .with_context(|| format!("reading {}", package_dir.display()))?;
    for entry in entries {
        let pixi = entry?.path().join(PIXI_TOML);
        if pixi.exists()
            && let Some(target) = Candidate::read(&pixi).into_test_target()?
        {
            out.push(target);
        }
    }
    out.sort_by(|a, b| a.manifest_path().cmp(b.manifest_path()));
    Ok(out)
}

/// A pixi manifest `mise ci test` can run pixi commands against.
#[derive(Debug)]
pub enum TestTarget {
    Package(Box<Package>),
    /// The path of a manifest that declares no `[package]`; see
    /// [`Manifest::WorkspaceOnly`].
    WorkspaceOnly(PathBuf),
}

impl TestTarget {
    fn new(manifest_path: &Path, manifest: Manifest) -> Self {
        match manifest {
            Manifest::Package(manifest) => {
                Self::Package(Box::new(Package::new(manifest_path, manifest)))
            }
            Manifest::WorkspaceOnly => Self::WorkspaceOnly(manifest_path.to_path_buf()),
        }
    }

    fn read(manifest_path: &Path) -> Result<Self> {
        Ok(Self::new(manifest_path, Manifest::read(manifest_path)?))
    }

    #[must_use]
    pub fn manifest_path(&self) -> &Path {
        match self {
            Self::Package(pkg) => &pkg.manifest_path,
            Self::WorkspaceOnly(manifest_path) => manifest_path,
        }
    }

    /// The directory holding the manifest, which pixi commands run in.
    #[must_use]
    pub fn dir(&self) -> &Path {
        self.manifest_path()
            .parent()
            .unwrap_or_else(|| Path::new(""))
    }

    #[must_use]
    pub fn package(&self) -> Option<&Package> {
        match self {
            Self::Package(pkg) => Some(pkg),
            Self::WorkspaceOnly(_) => None,
        }
    }

    fn into_package(self) -> Option<Package> {
        match self {
            Self::Package(pkg) => Some(*pkg),
            Self::WorkspaceOnly(_) => None,
        }
    }
}

/// Discover pixi manifests to test under `package_dir`.
///
/// Like [`discover`], but also includes workspace-only manifests alongside
/// releasable packages, since `mise ci test` runs `pixi install`/`pixi run`
/// against any pixi manifest. Same root-package-layout fallback and filter
/// semantics as [`discover`] otherwise.
pub fn discover_test_targets(
    package_dir: &Path,
    filter: Option<&PackageName>,
) -> Result<Vec<TestTarget>> {
    let root_pixi = package_dir.join(PIXI_TOML);

    if let Some(name) = filter {
        let pixi = package_dir.join(name.as_str()).join(PIXI_TOML);
        if pixi.exists() {
            return Ok(vec![TestTarget::read(&pixi)?]); // fail loudly here, not inside pixi
        }
        // Root-package layout fallback: package_dir itself is the manifest
        // (e.g. a single-package repo run with `--package-dir .`).
        if root_pixi.exists()
            && let TestTarget::Package(pkg) = TestTarget::read(&root_pixi)?
            && pkg.identity().name == *name
        {
            return Ok(vec![TestTarget::Package(pkg)]);
        }
        color_eyre::eyre::bail!("package {name} not found at {}", pixi.display());
    }

    if root_pixi.exists()
        && let Some(target) = Candidate::read(&root_pixi).into_test_target()?
    {
        return Ok(vec![target]);
    }

    sweep(package_dir)
}

// ---------------------------------------------------------------------------
// Edit view (format-preserving)
// ---------------------------------------------------------------------------

/// Set `[package].version`, preserving the rest of the document verbatim.
///
/// Not pixi-specific:
/// Cargo.toml has the same `[package] version` shape. Errors if there is no
/// `[package]` table or its `version` is missing or not a string.
pub fn set_package_version(toml_text: &str, version: &impl fmt::Display) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = toml_text.parse().context("parsing TOML")?;
    let slot = doc
        .get_mut("package")
        .ok_or_else(|| eyre!("no [package] table found"))?
        .as_table_mut()
        .ok_or_else(|| eyre!("[package] is not a table"))?
        .get_mut("version")
        .ok_or_else(|| eyre!("no version key in [package] table"))?;
    set_string_keeping_format(slot, &version.to_string()).context("[package].version")?;
    Ok(doc.to_string())
}

/// Sets the string at `slot` to `text`, keeping its quotes and the spacing and
/// comment around it.
pub fn set_string_keeping_format(slot: &mut toml_edit::Item, text: &str) -> Result<()> {
    let Some(toml_edit::Value::String(old)) = slot.as_value() else {
        bail!("not a string");
    };
    let mut new = string_quoted_like(old, text)?;
    *new.decor_mut() = old.decor().clone();
    *slot = toml_edit::Item::Value(new);
    Ok(())
}

const STRING_DELIMITERS: [&str; 4] = [r#"""""#, "'''", "\"", "'"];

fn string_quoted_like(old: &toml_edit::Formatted<String>, text: &str) -> Result<toml_edit::Value> {
    let delimiter = string_delimiter(old);
    let new: toml_edit::Value = format!("{delimiter}{text}{delimiter}")
        .parse()
        .with_context(|| format!("{text:?} cannot be quoted with {delimiter}"))?;
    if new.as_str() != Some(text) {
        bail!("{text:?} cannot be quoted with {delimiter}");
    }
    Ok(new)
}

fn string_delimiter(string: &toml_edit::Formatted<String>) -> &'static str {
    string
        .as_repr()
        .and_then(|repr| repr.as_raw().as_str())
        .and_then(|raw| {
            STRING_DELIMITERS
                .into_iter()
                .find(|delimiter| raw.starts_with(delimiter))
        })
        .unwrap_or("\"")
}

/// Front-insert channels into `[workspace].channels`, so they win over the
/// manifest's own channels during the solve. Channels already listed are
/// left where they are.
pub fn prepend_channels(manifest_path: &Path, channels: &[Url]) -> Result<()> {
    let text = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("parse {}", manifest_path.display()))?;
    let arr = workspace_channels_mut(&mut doc).ok_or_else(|| {
        color_eyre::eyre::eyre!("{}: no workspace.channels array", manifest_path.display())
    })?;
    let mut at = 0;
    for ch in channels.iter().map(Url::as_str) {
        if arr.iter().any(|v| v.as_str() == Some(ch)) {
            continue;
        }
        arr.insert(at, ch);
        at = at.saturating_add(1);
    }
    std::fs::write(manifest_path, doc.to_string())
        .with_context(|| format!("write {}", manifest_path.display()))?;
    Ok(())
}

/// Whether `[workspace].channels` of the manifest lists `channel`.
pub fn lists_channel(manifest_path: &Path, channel: &LocalChannel) -> Result<bool> {
    let text = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("parse {}", manifest_path.display()))?;
    let channel = channel.to_string();
    Ok(workspace_channels_mut(&mut doc)
        .is_some_and(|arr| arr.iter().any(|v| v.as_str() == Some(&channel))))
}

fn workspace_channels_mut(doc: &mut toml_edit::DocumentMut) -> Option<&mut toml_edit::Array> {
    doc.get_mut("workspace")
        .and_then(|w| w.get_mut("channels"))
        .and_then(toml_edit::Item::as_array_mut)
}

/// A sibling `path =` dep rewritten to a version pin; `version` is the
/// sibling's own version, the pin's lower bound.
#[derive(Debug)]
pub struct ResolvedDep {
    /// The dependency key in the consumer's manifest, which is the channel
    /// artifact name and not necessarily the sibling's `package.name`.
    pub name: PackageName,
    pub version: Version,
    /// The sibling's pixi.toml inside the same checkout.
    pub manifest: PathBuf,
}

/// Rewrites every non-self `path =` dep of the manifest, in place, to a
/// `style` pin on the sibling's `package.version`. Returns the rewritten
/// siblings.
pub fn resolve_path_deps(manifest_path: &Path, style: SiblingPinStyle) -> Result<Vec<ResolvedDep>> {
    let manifest_dir = manifest_path.parent().unwrap_or_else(|| Path::new(""));
    let text = std::fs::read_to_string(manifest_path)
        .with_context(|| format!("read {}", manifest_path.display()))?;
    let mut doc: toml_edit::DocumentMut = text
        .parse()
        .with_context(|| format!("parse {}", manifest_path.display()))?;

    let mut resolved = Vec::new();
    for_each_dep_table_mut(&mut doc, &mut |table| {
        rewrite_path_deps_in(table, false, manifest_dir, style, &mut resolved)
    })?;

    if !resolved.is_empty() {
        std::fs::write(manifest_path, doc.to_string())
            .with_context(|| format!("write {}", manifest_path.display()))?;
    }
    Ok(resolved)
}

/// Apply `f` to each dependency table present in `doc`, in [`DEP_TABLES`] order.
fn for_each_dep_table_mut(
    doc: &mut toml_edit::DocumentMut,
    f: &mut dyn FnMut(&mut dyn toml_edit::TableLike) -> Result<()>,
) -> Result<()> {
    for table_path in DEP_TABLES {
        for_each_table_at_mut(doc.as_item_mut(), table_path, f)?;
    }
    Ok(())
}

/// Walk `path` from `item`, calling `f` with each table it names.
fn for_each_table_at_mut(
    item: &mut toml_edit::Item,
    path: &[TableSeg],
    f: &mut dyn FnMut(&mut dyn toml_edit::TableLike) -> Result<()>,
) -> Result<()> {
    let Some(table) = item.as_table_like_mut() else {
        return Ok(());
    };
    let Some((seg, rest)) = path.split_first() else {
        return f(table);
    };
    let children: Box<dyn Iterator<Item = &mut toml_edit::Item>> = match seg {
        TableSeg::Key(key) => Box::new(table.get_mut(key).into_iter()),
        TableSeg::EachChild => Box::new(table.iter_mut().map(|(_, child)| child)),
    };
    for child in children {
        for_each_table_at_mut(child, rest, f)?;
    }
    Ok(())
}

/// Rewrite the sibling `path =` deps of one table, and of its `if(...)`
/// tables, to a `style` version pin. A dep with keys besides `path` keeps
/// them, with `version` set to the pin. `in_condition` is whether `table` is
/// itself the value of an `if(...)` key.
fn rewrite_path_deps_in(
    table: &mut dyn toml_edit::TableLike,
    in_condition: bool,
    manifest_dir: &Path,
    style: SiblingPinStyle,
    resolved: &mut Vec<ResolvedDep>,
) -> Result<()> {
    let keys: Vec<String> = table.iter().map(|(k, _)| k.to_string()).collect();
    for key in keys {
        let name = match DepKey::parse(&key)? {
            DepKey::Package(name) => name,
            DepKey::Condition if in_condition => bail!("nested condition {key:?}"),
            DepKey::Condition => {
                let inner = table
                    .get_mut(&key)
                    .and_then(toml_edit::Item::as_table_like_mut)
                    .ok_or_else(|| eyre!("condition {key:?} is not a table"))?;
                rewrite_path_deps_in(inner, true, manifest_dir, style, resolved)?;
                continue;
            }
        };
        let Some(spec) = table
            .get_mut(&key)
            .and_then(toml_edit::Item::as_table_like_mut)
        else {
            continue;
        };
        let Some(path) = spec.get("path").and_then(toml_edit::Item::as_str) else {
            continue;
        };
        if is_self_path(manifest_dir, path) {
            continue;
        }
        let sib_manifest = manifest_dir.join(path).join(PIXI_TOML);
        let sib_text = std::fs::read_to_string(&sib_manifest).with_context(|| {
            format!(
                "path dep {key}: no pixi.toml at {} in checkout",
                sib_manifest.display()
            )
        })?;
        let version = PackageManifest::parse(&sib_text)
            .with_context(|| {
                format!(
                    "path dep {key}: parsing sibling manifest {}",
                    sib_manifest.display()
                )
            })?
            .version()
            .clone();
        let pin = style.pin(&version);
        if spec.len() > 1 {
            spec.remove("path");
            spec.insert("version", toml_edit::value(pin));
            if let Some(inline) = table
                .get_mut(&key)
                .and_then(toml_edit::Item::as_inline_table_mut)
            {
                inline.fmt();
            }
        } else {
            table.insert(&key, toml_edit::value(pin));
        }
        resolved.push(ResolvedDep {
            name,
            version,
            manifest: sib_manifest,
        });
    }
    Ok(())
}

#[cfg(test)]
#[path = "manifest_tests.rs"]
mod tests;
