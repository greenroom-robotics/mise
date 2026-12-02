use color_eyre::eyre::{Result, WrapErr, bail, ensure, eyre};

use crate::manifest::set_string_keeping_format;
use crate::types::Version;

/// What a Cargo.toml declares.
pub enum CargoManifest {
    /// `[workspace]` without `[package]`: no version of its own.
    VirtualWorkspace,
    Crate {
        name: String,
    },
}

impl CargoManifest {
    /// Refuses a crate whose version is not a plain string, such as one
    /// inherited from its workspace, since bumping that would move every crate
    /// sharing it.
    pub fn parse(cargo_toml: &str) -> Result<Self> {
        let doc: toml::Table = cargo_toml.parse()?;
        match (doc.get("package"), doc.contains_key("workspace")) {
            (Some(package), _) => crate_name(package).map(|name| Self::Crate { name }),
            (None, true) => Ok(Self::VirtualWorkspace),
            (None, false) => bail!("neither [package] nor [workspace]"),
        }
    }
}

fn crate_name(package: &toml::Value) -> Result<String> {
    ensure!(
        package.get("version").is_some_and(toml::Value::is_str),
        "[package].version is missing or not a plain string (workspace-inherited?)"
    );
    package
        .get("name")
        .and_then(toml::Value::as_str)
        .map(str::to_owned)
        .ok_or_else(|| eyre!("no [package].name"))
}

/// Sets the version of the local `[[package]]` entry named `crate_name`.
pub fn bump_lock(cargo_lock: &str, crate_name: &str, version: &Version) -> Result<String> {
    let mut doc: toml_edit::DocumentMut = cargo_lock.parse().context("parsing Cargo.lock")?;
    let entry = doc
        .get_mut("package")
        .and_then(toml_edit::Item::as_array_of_tables_mut)
        .ok_or_else(|| eyre!("no [[package]] entries in Cargo.lock"))?
        .iter_mut()
        .find(|e| {
            e.get("name").and_then(toml_edit::Item::as_str) == Some(crate_name)
                && !e.contains_key("source")
        })
        .ok_or_else(|| eyre!("no local [[package]] named {crate_name:?} in Cargo.lock"))?;
    let slot = entry
        .get_mut("version")
        .ok_or_else(|| eyre!("the local [[package]] {crate_name:?} has no version"))?;
    set_string_keeping_format(slot, &version.to_string())?;
    Ok(doc.to_string())
}
