use clap::Args;
use color_eyre::eyre::WrapErr;
use std::path::PathBuf;

use crate::version_file::bump_cargo_lock;

/// Syncs Cargo.toml and Cargo.lock to the released version with explicit paths.
#[derive(Args, Debug)]
pub struct SyncCargo {
    /// New version, no leading 'v' (matches `${nextRelease.version}`).
    #[arg(long)]
    pub version: crate::types::Version,
    /// Path to Cargo.toml.
    #[arg(long, default_value = "Cargo.toml")]
    pub cargo_toml: PathBuf,
    /// Path to Cargo.lock.
    #[arg(long, default_value = "Cargo.lock")]
    pub cargo_lock: PathBuf,
    /// Package name whose entry is bumped in Cargo.lock.
    #[arg(long, default_value = "mise")]
    pub package: String,
}

impl SyncCargo {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        let toml = std::fs::read_to_string(&self.cargo_toml)
            .with_context(|| format!("reading {}", self.cargo_toml.display()))?;
        let bumped = crate::manifest::set_package_version(&toml, &self.version)
            .with_context(|| format!("bumping {}", self.cargo_toml.display()))?;
        std::fs::write(&self.cargo_toml, bumped)
            .with_context(|| format!("writing {}", self.cargo_toml.display()))?;

        let lock = std::fs::read_to_string(&self.cargo_lock)
            .with_context(|| format!("reading {}", self.cargo_lock.display()))?;
        std::fs::write(
            &self.cargo_lock,
            bump_cargo_lock(&lock, &self.package, &self.version)?,
        )
        .with_context(|| format!("writing {}", self.cargo_lock.display()))?;

        println!("Synced Cargo.toml/Cargo.lock to version {}", self.version);
        Ok(())
    }
}
