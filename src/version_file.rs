//! The files that carry a package's version, and rewriting them to a new one.

mod cargo;
mod package_xml;
mod python;

use color_eyre::eyre::{Result, WrapErr, bail, ensure, eyre};
use std::collections::{BTreeMap, HashSet};
use std::fmt;
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::manifest::{Package, normalize, set_package_version};
use crate::types::{CargoVersion, Pep440Version, RosVersion, Version};
use cargo::{CargoManifest, CrateName};
use python::PyProjectVersion;
use serde::Deserialize;

/// A file's absolute, lexically normalized path: one spelling per file, however
/// it was reached.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct FilePath(PathBuf);

impl FilePath {
    fn new(path: &Path) -> Result<Self> {
        let absolute =
            std::path::absolute(path).with_context(|| format!("resolving {}", path.display()))?;
        Ok(Self(normalize(&absolute)))
    }

    fn as_path(&self) -> &Path {
        &self.0
    }

    fn dir(&self) -> &Path {
        self.0.parent().unwrap_or(&self.0)
    }

    /// The file named `name` in this file's directory or the closest
    /// directory above it that has one, searching no higher than the first
    /// directory that holds `.git`.
    fn nearest(&self, name: &str) -> Option<Self> {
        let root = repo_root(self.dir());
        self.dir()
            .ancestors()
            .take_while(|dir| dir.starts_with(root))
            .map(|dir| dir.join(name))
            .find(|path| path.is_file())
            .map(Self)
    }
}

impl std::ops::Deref for FilePath {
    type Target = Path;

    fn deref(&self) -> &Path {
        &self.0
    }
}

/// The first of `dir` and the directories above it that holds `.git`, or the
/// filesystem root when none does.
fn repo_root(dir: &Path) -> &Path {
    dir.ancestors()
        .find(|dir| dir.join(".git").exists())
        .or_else(|| dir.ancestors().last())
        .unwrap_or(dir)
}

/// One file a release writes the new version into.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
enum VersionFile {
    Pixi(FilePath),
    CargoToml(FilePath),
    /// The local `[[package]]` entry named `crate_name` in a Cargo.lock.
    CargoLock {
        path: FilePath,
        crate_name: CrateName,
    },
    PyProject(FilePath),
    SetupPy(FilePath),
    PackageXml(FilePath),
}

impl VersionFile {
    const fn path(&self) -> &FilePath {
        match self {
            Self::Pixi(path)
            | Self::CargoToml(path)
            | Self::CargoLock { path, .. }
            | Self::PyProject(path)
            | Self::SetupPy(path)
            | Self::PackageXml(path) => path,
        }
    }

    /// `body` with its version set to `version`, spelled as this file's
    /// format requires.
    fn bump(&self, body: &str, version: &Version) -> Result<Bumped> {
        match self {
            Self::Pixi(_) => Bumped::to(version, |v| set_package_version(body, v)),
            Self::CargoToml(_) => Bumped::to(&CargoVersion::from(version), |v| {
                set_package_version(body, v)
            }),
            Self::CargoLock { crate_name, .. } => Bumped::to(&CargoVersion::from(version), |v| {
                cargo::bump_lock(body, crate_name, v)
            }),
            Self::PyProject(_) => Bumped::to(&Pep440Version::try_from(version)?, |v| {
                python::bump_pyproject(body, v)
            }),
            Self::SetupPy(_) => Bumped::to(&Pep440Version::try_from(version)?, |v| {
                python::bump_setup_py(body, v)
            }),
            Self::PackageXml(_) => {
                Bumped::to(&RosVersion::from(version), |v| package_xml::bump(body, v))
            }
        }
    }
}

/// A version file's new contents and the version as written into it.
struct Bumped {
    body: String,
    spelling: String,
}

impl Bumped {
    fn to<V: fmt::Display>(spelling: &V, write: impl FnOnce(&V) -> Result<String>) -> Result<Self> {
        Ok(Self {
            body: write(spelling)?,
            spelling: spelling.to_string(),
        })
    }
}

impl fmt::Display for VersionFile {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::CargoLock { path, crate_name } => write!(f, "{} ({crate_name})", path.display()),
            Self::Pixi(path)
            | Self::CargoToml(path)
            | Self::PyProject(path)
            | Self::SetupPy(path)
            | Self::PackageXml(path) => write!(f, "{}", path.display()),
        }
    }
}

/// Every version file of one package, none listed twice.
#[derive(Debug)]
pub struct VersionFiles(Vec<VersionFile>);

impl VersionFiles {
    /// The package's pixi.toml, the crate it builds, any package.xml and
    /// statically versioned pyproject.toml beside the pixi.toml, and every
    /// file its `[tool.mise] version-files` lists.
    pub fn resolve(pkg: &Package) -> Result<Self> {
        let pixi = FilePath::new(&pkg.manifest_path)?;
        let detected = detected(pkg)?;
        let listed = listed(pkg, pixi.dir())?;
        let mut files = Self(vec![VersionFile::Pixi(pixi)]);
        files.extend(detected);
        files.extend(listed);
        Ok(files)
    }

    /// Each distinct path, in resolution order.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        let mut seen = HashSet::new();
        self.0
            .iter()
            .map(|file| file.path().as_path())
            .filter(move |path| seen.insert(*path))
    }

    fn extend(&mut self, files: Vec<VersionFile>) {
        for file in files {
            if !self.0.contains(&file) {
                self.0.push(file);
            }
        }
    }
}

/// The versioned files among [`detectable`] ones that exist.
fn detected(pkg: &Package) -> Result<Vec<VersionFile>> {
    let mut files = Vec::new();
    for (kind, path) in detectable(pkg) {
        files.extend(kind.detected_at(&path)?);
    }
    Ok(files)
}

/// The Cargo.toml of the crate `[package.build]` builds, and a package.xml
/// and pyproject.toml beside the pixi.toml.
fn detectable(pkg: &Package) -> impl Iterator<Item = (Kind, PathBuf)> {
    let crate_dir = pkg.crate_dir().map(|dir| (Kind::CargoToml, dir));
    let beside = [Kind::PackageXml, Kind::PyProject].map(|kind| (kind, pkg.dir.clone()));
    crate_dir
        .into_iter()
        .chain(beside)
        .map(|(kind, dir)| (kind, dir.join(kind.file_name())))
}

/// The files `pkg` lists, resolved against `pkg_dir`; each must hold a
/// version.
fn listed(pkg: &Package, pkg_dir: &Path) -> Result<Vec<VersionFile>> {
    let context = || {
        format!(
            "[tool.mise] version-files of {}",
            pkg.manifest_path.display()
        )
    };
    let mut files = Vec::new();
    for entry in pkg.manifest.listed_version_files() {
        files.extend(entry.files_in(pkg_dir).with_context(context)?);
    }
    Ok(files)
}

/// A file a [`VersionFiles`] can hold besides the package's own pixi.toml.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    CargoToml,
    PyProject,
    SetupPy,
    PackageXml,
}

impl Kind {
    const fn file_name(self) -> &'static str {
        match self {
            Self::CargoToml => "Cargo.toml",
            Self::PyProject => "pyproject.toml",
            Self::SetupPy => "setup.py",
            Self::PackageXml => "package.xml",
        }
    }

    fn of(path: &Path) -> Option<Self> {
        match path.file_name()?.to_str()? {
            "Cargo.toml" => Some(Self::CargoToml),
            "pyproject.toml" => Some(Self::PyProject),
            "setup.py" => Some(Self::SetupPy),
            "package.xml" => Some(Self::PackageXml),
            _ => None,
        }
    }

    /// The version files at `path`; none when it is missing or unversioned.
    fn detected_at(self, path: &Path) -> Result<Vec<VersionFile>> {
        Ok(self.files_at(FilePath::new(path)?)?.into_detected())
    }

    /// What `path` holds, read as this kind of file.
    fn files_at(self, path: FilePath) -> Result<Found> {
        if !path.is_file() {
            return Ok(Found::Missing);
        }
        let body = read(&path)?;
        let context = format!("parsing {}", path.display());
        self.found_in(path, &body).context(context)
    }

    fn found_in(self, path: FilePath, body: &str) -> Result<Found> {
        match self {
            Self::CargoToml => crate_files(path, body),
            Self::PyProject => pyproject_files(path, body),
            Self::SetupPy => setup_py_files(path, body),
            Self::PackageXml => package_xml_files(path, body),
        }
    }
}

/// What one path holds as one [`Kind`] of version file.
enum Found {
    Missing,
    /// A file of its kind that carries no version, for the reason given.
    Unversioned(&'static str),
    Versioned(Vec<VersionFile>),
}

impl Found {
    fn into_detected(self) -> Vec<VersionFile> {
        match self {
            Self::Versioned(files) => files,
            Self::Missing | Self::Unversioned(_) => Vec::new(),
        }
    }

    /// The files found at `path`, which a missing or unversioned file is an
    /// error for.
    fn into_listed(self, path: &Path) -> Result<Vec<VersionFile>> {
        match self {
            Self::Versioned(files) => Ok(files),
            Self::Missing => bail!("{} does not exist", path.display()),
            Self::Unversioned(reason) => bail!("{} {reason}", path.display()),
        }
    }
}

/// One `[tool.mise] version-files` entry: a path relative to the package
/// directory, naming a [`Kind`] of file.
#[derive(Debug, Deserialize)]
#[serde(try_from = "PathBuf")]
pub struct ListedVersionFile {
    path: PathBuf,
    kind: Kind,
}

impl TryFrom<PathBuf> for ListedVersionFile {
    type Error = color_eyre::eyre::Report;

    fn try_from(path: PathBuf) -> Result<Self> {
        ensure!(
            path.is_relative(),
            "{} is absolute; list it relative to the package directory",
            path.display()
        );
        let kind = Kind::of(&path).ok_or_else(|| {
            eyre!(
                "{} is not a version file this tool can bump; expected a Cargo.toml, \
                 pyproject.toml, setup.py or package.xml",
                path.display()
            )
        })?;
        Ok(Self { path, kind })
    }
}

impl ListedVersionFile {
    /// The version files this entry names, resolved against `pkg_dir`.
    fn files_in(&self, pkg_dir: &Path) -> Result<Vec<VersionFile>> {
        let path = self.inside_repo(pkg_dir)?;
        self.kind.files_at(path)?.into_listed(&self.path)
    }

    /// This entry's path, which must not leave the repository holding
    /// `pkg_dir`.
    fn inside_repo(&self, pkg_dir: &Path) -> Result<FilePath> {
        let path = FilePath::new(&pkg_dir.join(&self.path))?;
        let root = repo_root(pkg_dir);
        ensure!(
            path.starts_with(root),
            "{} is outside the repository at {}",
            self.path.display(),
            root.display()
        );
        Ok(path)
    }
}

fn crate_files(cargo_toml: FilePath, body: &str) -> Result<Found> {
    Ok(match CargoManifest::parse(body)? {
        CargoManifest::VirtualWorkspace => {
            Found::Unversioned("is a virtual workspace, with no version of its own")
        }
        CargoManifest::Crate { name } => Found::Versioned(crate_and_lock(cargo_toml, name)),
    })
}

/// A crate's Cargo.toml and its entry in the nearest Cargo.lock, if any.
fn crate_and_lock(cargo_toml: FilePath, crate_name: CrateName) -> Vec<VersionFile> {
    let lock = cargo_toml
        .nearest("Cargo.lock")
        .map(|path| VersionFile::CargoLock { path, crate_name });
    std::iter::once(VersionFile::CargoToml(cargo_toml))
        .chain(lock)
        .collect()
}

fn setup_py_files(setup_py: FilePath, body: &str) -> Result<Found> {
    python::only_version_literal(body)?;
    Ok(Found::Versioned(vec![VersionFile::SetupPy(setup_py)]))
}

fn package_xml_files(package_xml: FilePath, body: &str) -> Result<Found> {
    package_xml::version_text(body)?;
    Ok(Found::Versioned(vec![VersionFile::PackageXml(package_xml)]))
}

fn pyproject_files(pyproject: FilePath, body: &str) -> Result<Found> {
    Ok(match python::pyproject_version(body)? {
        PyProjectVersion::Static => Found::Versioned(vec![VersionFile::PyProject(pyproject)]),
        PyProjectVersion::Dynamic => Found::Unversioned("lists version in [project].dynamic"),
        PyProjectVersion::Absent => {
            Found::Unversioned("sets no static [project].version or [tool.poetry].version")
        }
    })
}

/// New contents for version files, all computed before any is written.
#[derive(Debug, Default)]
pub struct BumpPlan {
    bodies: BTreeMap<FilePath, String>,
    versions: BTreeMap<VersionFile, Planned>,
}

/// The version one file, or one Cargo.lock entry, is planned at.
#[derive(Debug)]
struct Planned {
    version: Version,
    spelling: String,
}

impl BumpPlan {
    /// Adds each of `files` set to `version`. A file already in the plan is
    /// bumped on top of its planned contents, so packages sharing a Cargo.lock
    /// keep each of their entries. Setting a file, or one Cargo.lock entry, to
    /// two different versions is an error; setting it twice to one version
    /// bumps it once.
    pub fn bump(mut self, files: &VersionFiles, version: &Version) -> Result<Self> {
        for file in &files.0 {
            self.bump_file(file, version)
                .with_context(|| format!("bumping {file}"))?;
        }
        Ok(self)
    }

    fn bump_file(&mut self, file: &VersionFile, version: &Version) -> Result<()> {
        if self.plans(file, version)? {
            return Ok(());
        }
        let bumped = file.bump(&self.planned_body(file.path())?, version)?;
        self.record(file, version, bumped);
        Ok(())
    }

    fn record(&mut self, file: &VersionFile, version: &Version, bumped: Bumped) {
        self.bodies.insert(file.path().clone(), bumped.body);
        let planned = Planned {
            version: version.clone(),
            spelling: bumped.spelling,
        };
        self.versions.insert(file.clone(), planned);
    }

    /// Whether `file` is already planned at `version`; planned at another
    /// version is an error.
    fn plans(&self, file: &VersionFile, version: &Version) -> Result<bool> {
        match self.versions.get(file) {
            None => Ok(false),
            Some(planned) if planned.version == *version => Ok(true),
            Some(planned) => bail!("it would be set to both {} and {version}", planned.version),
        }
    }

    fn planned_body(&self, path: &FilePath) -> Result<String> {
        self.bodies
            .get(path)
            .map_or_else(|| read(path), |body| Ok(body.clone()))
    }

    /// Each planned file, or Cargo.lock entry, and the version as written
    /// into it.
    pub fn bumps(&self) -> impl Iterator<Item = String> {
        self.versions
            .iter()
            .map(|(file, planned)| format!("{file} to version {}", planned.spelling))
    }

    /// Whether every planned file already holds its planned contents.
    pub fn is_applied(&self) -> Result<bool> {
        Ok(self.changes()?.is_empty())
    }

    /// Writes each planned file whose contents differ from its planned ones
    /// and returns their paths.
    pub fn apply(&self) -> Result<Vec<PathBuf>> {
        self.changes()?
            .into_iter()
            .map(|(path, body)| write(path, body).map(|()| path.to_path_buf()))
            .collect()
    }

    /// The planned files whose contents differ from their planned ones.
    fn changes(&self) -> Result<Vec<(&Path, &str)>> {
        let mut changes = Vec::new();
        for (path, body) in &self.bodies {
            if read(path)? != *body {
                changes.push((path.as_path(), body.as_str()));
            }
        }
        Ok(changes)
    }
}

/// `body` with the bytes in `span` replaced by `text`.
fn splice(body: &str, span: Range<usize>, text: &str) -> Result<String> {
    let (Some(head), Some(tail)) = (body.get(..span.start), body.get(span.end..)) else {
        bail!("{span:?} does not fall on character boundaries");
    };
    Ok(format!("{head}{text}{tail}"))
}

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

fn write(path: &Path, body: &str) -> Result<()> {
    std::fs::write(path, body).with_context(|| format!("writing {}", path.display()))
}

#[cfg(test)]
#[path = "version_file_tests.rs"]
mod tests;
