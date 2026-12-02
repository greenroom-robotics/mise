use clap::Args;
use std::path::PathBuf;

use crate::manifest::Package;
use crate::version_file::{BumpPlan, VersionFiles};

/// Writes the new version into every version file of each package.
///
/// Every file is read and bumped in memory before any is written, so one bad
/// file leaves all of them untouched.
#[derive(Args, Debug)]
pub struct BumpPixi {
    /// New version, no leading 'v' (matches `${nextRelease.version}`).
    #[arg(long)]
    pub version: crate::types::Version,
    /// Path(s) to the pixi.toml of each package to bump. Defaults to ./pixi.toml.
    #[arg(long, num_args = 1.., default_value = crate::consts::PIXI_TOML)]
    pub pixi_toml: Vec<PathBuf>,
}

impl BumpPixi {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        let plan = self.plan()?;
        plan.apply()?;
        for bump in plan.bumps() {
            println!("Bumped {bump}");
        }
        Ok(())
    }

    fn plan(&self) -> color_eyre::eyre::Result<BumpPlan> {
        self.pixi_toml
            .iter()
            .try_fold(BumpPlan::default(), |plan, pixi_toml| {
                let files = VersionFiles::resolve(&Package::read(pixi_toml)?)?;
                plan.bump(&files, &self.version)
            })
    }
}

#[cfg(test)]
#[path = "bump_pixi_tests.rs"]
mod tests;
