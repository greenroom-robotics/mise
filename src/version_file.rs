//! The files that carry a package's version, and rewriting them to a new one.

mod cargo;
mod package_xml;
mod python;

use color_eyre::eyre::{Result, WrapErr, bail};
use std::collections::{BTreeMap, HashSet};
use std::ops::Range;
use std::path::{Path, PathBuf};

use crate::manifest::{Package, normalize, set_package_version};
use crate::types::{Pep440Version, RosVersion, Version};
use cargo::CargoManifest;

pub use cargo::bump_lock as bump_cargo_lock;

/// One file a release writes the new version into.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum VersionFile {
    Pixi(PathBuf),
    CargoToml(PathBuf),
    /// The local `[[package]]` entry named `crate_name` in a Cargo.lock.
    CargoLock {
        path: PathBuf,
        crate_name: String,
    },
    PyProject(PathBuf),
    PackageXml(PathBuf),
}

impl VersionFile {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Pixi(path)
            | Self::CargoToml(path)
            | Self::CargoLock { path, .. }
            | Self::PyProject(path)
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
            Self::PackageXml(_) => package_xml::bump(body, &RosVersion::from(version)),
        }
    }
}

/// Every version file of one package, none listed twice.
#[derive(Debug)]
pub struct VersionFiles(Vec<VersionFile>);

impl VersionFiles {
    /// The package's pixi.toml, the crate it builds, and a package.xml or a
    /// statically versioned pyproject.toml beside the pixi.toml.
    pub fn resolve(pkg: &Package) -> Result<Self> {
        let mut files = Self(vec![VersionFile::Pixi(normalize(&pkg.manifest_path))]);
        files.extend(detected(pkg)?);
        Ok(files)
    }

    /// Each distinct path, in resolution order.
    pub fn paths(&self) -> impl Iterator<Item = &Path> {
        let mut seen = HashSet::new();
        self.0
            .iter()
            .map(VersionFile::path)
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
        files.extend(kind.files_at(normalize(&path))?);
    }
    Ok(files)
}

/// A manifest format, named by its file name.
#[derive(Debug, Clone, Copy)]
enum Kind {
    CargoToml,
    PyProject,
    PackageXml,
}

impl Kind {
    const fn file_name(self) -> &'static str {
        match self {
            Self::CargoToml => "Cargo.toml",
            Self::PyProject => "pyproject.toml",
            Self::PackageXml => "package.xml",
        }
    }

    /// The version files at `path`; none when it is missing or holds no
    /// version.
    fn files_at(self, path: PathBuf) -> Result<Vec<VersionFile>> {
        if !path.is_file() {
            return Ok(Vec::new());
        }
        match self {
            Self::CargoToml => crate_files(path),
            Self::PyProject => pyproject_files(path),
            Self::PackageXml => Ok(vec![VersionFile::PackageXml(path)]),
        }
    }
}

/// A crate's Cargo.toml and its entry in the nearest Cargo.lock; nothing for a
/// virtual workspace.
fn crate_files(cargo_toml: PathBuf) -> Result<Vec<VersionFile>> {
    let manifest = CargoManifest::parse(&read(&cargo_toml)?)
        .with_context(|| format!("parsing {}", cargo_toml.display()))?;
    let CargoManifest::Crate { name } = manifest else {
        return Ok(Vec::new());
    };
    let lock = cargo::nearest_lock(&cargo_toml).map(|path| VersionFile::CargoLock {
        path,
        crate_name: name,
    });
    Ok(std::iter::once(VersionFile::CargoToml(cargo_toml))
        .chain(lock)
        .collect())
}

fn pyproject_files(pyproject: PathBuf) -> Result<Vec<VersionFile>> {
    let versioned = python::has_static_version(&read(&pyproject)?)
        .with_context(|| format!("parsing {}", pyproject.display()))?;
    Ok(versioned
        .then_some(VersionFile::PyProject(pyproject))
        .into_iter()
        .collect())
}

/// New contents for version files, all computed before any is written.
#[derive(Debug, Default)]
pub struct BumpPlan(BTreeMap<PathBuf, String>);

impl BumpPlan {
    /// Adds each of `files` set to `version`. A path this plan already holds
    /// is bumped on top of its planned contents, so files shared between
    /// packages keep every bump.
    pub fn bump(mut self, files: &VersionFiles, version: &Version) -> Result<Self> {
        for file in &files.0 {
            let path = file.path();
            let body = match self.0.remove(path) {
                Some(planned) => planned,
                None => read(path)?,
            };
            let bumped = file
                .bump(&body, version)
                .with_context(|| format!("bumping {}", path.display()))?;
            self.0.insert(path.to_owned(), bumped);
        }
        Ok(self)
    }

    /// Writes every planned file and returns their paths.
    pub fn apply(self) -> Result<Vec<PathBuf>> {
        self.0
            .into_iter()
            .map(|(path, body)| {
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
