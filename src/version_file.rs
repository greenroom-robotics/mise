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
use crate::types::{Pep440Version, RosVersion, Version};
use cargo::CargoManifest;
use serde::Deserialize;

pub use cargo::bump_lock as bump_cargo_lock;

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

    /// The file named `name` in this file's directory or the nearest
    /// directory above it that has one, searching no higher than the
    /// repository root.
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
        crate_name: String,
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
    fn bump(&self, body: &str, version: &Version) -> Result<String> {
        match self {
            Self::Pixi(_) | Self::CargoToml(_) => set_package_version(body, version),
            Self::CargoLock { crate_name, .. } => cargo::bump_lock(body, crate_name, version),
            Self::PyProject(_) => python::bump_pyproject(body, &Pep440Version::from(version)),
            Self::SetupPy(_) => python::bump_setup_py(body, &Pep440Version::from(version)),
            Self::PackageXml(_) => package_xml::bump(body, &RosVersion::from(version)),
        }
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
    /// The package's pixi.toml, the crate it builds, a package.xml or a
    /// statically versioned pyproject.toml beside the pixi.toml, and every
    /// file its `[tool.mise] version-files` lists.
    pub fn resolve(pkg: &Package) -> Result<Self> {
        let mut files = Self(vec![VersionFile::Pixi(FilePath::new(&pkg.manifest_path)?)]);
        files.extend(detected(pkg)?);
        files.extend(listed(pkg)?);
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

fn detected(pkg: &Package) -> Result<Vec<VersionFile>> {
    let crate_manifest = pkg
        .crate_dir()
        .map(|dir| (Kind::CargoToml, dir.join(Kind::CargoToml.file_name())));
    let beside =
        [Kind::PackageXml, Kind::PyProject].map(|kind| (kind, pkg.dir.join(kind.file_name())));
    let mut files = Vec::new();
    for (kind, path) in crate_manifest.into_iter().chain(beside) {
        files.extend(kind.files_at(FilePath::new(&path)?)?);
    }
    Ok(files)
}

/// Listed paths resolve against the package directory, and each must hold a
/// version.
fn listed(pkg: &Package) -> Result<Vec<VersionFile>> {
    let pkg_dir = FilePath::new(&pkg.manifest_path)?.dir().to_owned();
    let mut files = Vec::new();
    for entry in pkg.manifest.listed_version_files() {
        let found = entry.files_in(&pkg_dir).with_context(|| {
            format!(
                "[tool.mise] version-files of {}",
                pkg.manifest_path.display()
            )
        })?;
        files.extend(found);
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

    /// The version files at `path`; none when it is missing or holds no
    /// version.
    fn files_at(self, path: FilePath) -> Result<Vec<VersionFile>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        match self {
            Self::CargoToml => crate_files(path),
            Self::PyProject => pyproject_files(path),
            Self::SetupPy => Ok(vec![VersionFile::SetupPy(path)]),
            Self::PackageXml => Ok(vec![VersionFile::PackageXml(path)]),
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
    /// The version files this entry names, resolved against `pkg_dir`. The
    /// file must be inside the repository holding `pkg_dir` and hold a
    /// version.
    fn files_in(&self, pkg_dir: &Path) -> Result<Vec<VersionFile>> {
        let path = FilePath::new(&pkg_dir.join(&self.path))?;
        let root = repo_root(pkg_dir);
        ensure!(
            path.starts_with(root),
            "{} is outside the repository at {}",
            self.path.display(),
            root.display()
        );
        let found = self.kind.files_at(path)?;
        ensure!(
            !found.is_empty(),
            "{} is missing or holds no version",
            self.path.display()
        );
        Ok(found)
    }
}

/// A crate's Cargo.toml and its entry in the nearest Cargo.lock; nothing for a
/// virtual workspace.
fn crate_files(cargo_toml: FilePath) -> Result<Vec<VersionFile>> {
    let manifest = CargoManifest::parse(&read(&cargo_toml)?)
        .with_context(|| format!("parsing {}", cargo_toml.display()))?;
    let CargoManifest::Crate { name } = manifest else {
        return Ok(Vec::new());
    };
    let lock = cargo_toml
        .nearest("Cargo.lock")
        .map(|path| VersionFile::CargoLock {
            path,
            crate_name: name,
        });
    Ok(std::iter::once(VersionFile::CargoToml(cargo_toml))
        .chain(lock)
        .collect())
}

fn pyproject_files(pyproject: FilePath) -> Result<Vec<VersionFile>> {
    let versioned = python::has_static_version(&read(&pyproject)?)
        .with_context(|| format!("parsing {}", pyproject.display()))?;
    Ok(versioned
        .then_some(VersionFile::PyProject(pyproject))
        .into_iter()
        .collect())
}

/// New contents for version files, all computed before any is written.
#[derive(Debug, Default)]
pub struct BumpPlan {
    bodies: BTreeMap<FilePath, String>,
    versions: BTreeMap<VersionFile, Version>,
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
        self.bodies.insert(file.path().clone(), bumped);
        self.versions.insert(file.clone(), version.clone());
        Ok(())
    }

    /// Whether `file` is already planned at `version`; planned at another
    /// version is an error.
    fn plans(&self, file: &VersionFile, version: &Version) -> Result<bool> {
        match self.versions.get(file) {
            None => Ok(false),
            Some(planned) if planned == version => Ok(true),
            Some(planned) => bail!("it would be set to both {planned} and {version}"),
        }
    }

    fn planned_body(&self, path: &FilePath) -> Result<String> {
        self.bodies
            .get(path)
            .map_or_else(|| read(path), |body| Ok(body.clone()))
    }

    /// Writes every planned file and returns their paths.
    pub fn apply(self) -> Result<Vec<PathBuf>> {
        self.bodies
            .into_iter()
            .map(|(FilePath(path), body)| {
                std::fs::write(&path, body)
                    .with_context(|| format!("writing {}", path.display()))?;
                Ok(path)
            })
            .collect()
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

#[cfg(test)]
#[path = "version_file_tests.rs"]
mod tests;
