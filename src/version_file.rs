//! The files that carry a package's version, and rewriting them to a new one.

mod cargo;

use color_eyre::eyre::{Result, WrapErr};
use std::collections::{BTreeMap, HashSet};
use std::path::{Path, PathBuf};

use crate::manifest::{Package, normalize, set_package_version};
use crate::types::Version;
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
}

impl VersionFile {
    #[must_use]
    pub fn path(&self) -> &Path {
        match self {
            Self::Pixi(path) | Self::CargoToml(path) | Self::CargoLock { path, .. } => path,
        }
    }

    fn bump(&self, body: &str, version: &Version) -> Result<String> {
        match self {
            Self::Pixi(_) | Self::CargoToml(_) => set_package_version(body, version),
            Self::CargoLock { crate_name, .. } => cargo::bump_lock(body, crate_name, version),
        }
    }
}

/// Every version file of one package, none listed twice.
#[derive(Debug)]
pub struct VersionFiles(Vec<VersionFile>);

impl VersionFiles {
    /// The package's pixi.toml and the crate it builds, if any.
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
    let Some(crate_dir) = pkg.crate_dir() else {
        return Ok(Vec::new());
    };
    let cargo_toml = normalize(&crate_dir.join("Cargo.toml"));
    if cargo_toml.is_file() {
        crate_files(cargo_toml)
    } else {
        Ok(Vec::new())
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

fn read(path: &Path) -> Result<String> {
    std::fs::read_to_string(path).with_context(|| format!("reading {}", path.display()))
}

#[cfg(test)]
#[path = "version_file_tests.rs"]
mod tests;
