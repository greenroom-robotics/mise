use clap::Args;
use std::path::PathBuf;

use crate::manifest::Package;
use crate::output::Reporter;
use crate::types::PackageName;
use crate::version_file::{BumpPlan, VersionFiles};

/// Writes the new version into every version file of each package.
///
/// Every file is planned before any is written, so a file that cannot be
/// bumped leaves them all untouched.
#[derive(Args, Debug)]
pub struct BumpPixi {
    /// New version, no leading 'v' (matches `${nextRelease.version}`).
    #[arg(long)]
    pub version: crate::types::Version,
    /// Path(s) to the pixi.toml of each package to bump. Defaults to ./pixi.toml.
    #[arg(long, num_args = 1.., default_value = crate::consts::PIXI_TOML)]
    pub pixi_toml: Vec<PathBuf>,
}

/// A bump planned across the packages it was read from.
struct Planned {
    packages: Vec<PackageName>,
    plan: BumpPlan,
}

impl Planned {
    fn title(&self, version: &crate::types::Version) -> String {
        let names: Vec<&str> = self.packages.iter().map(PackageName::as_str).collect();
        format!("bump \u{b7} {} \u{2192} {version}", names.join(", "))
    }
}

impl BumpPixi {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        let planned = self.plan()?;
        let mut reporter = Reporter::stderr();
        let _group = reporter.group(&planned.title(&self.version));
        planned.plan.apply()?;
        for bump in planned.plan.bumps() {
            tracing::info!("Bumped {bump}");
        }
        Ok(())
    }

    fn plan(&self) -> color_eyre::eyre::Result<Planned> {
        self.pixi_toml.iter().try_fold(
            Planned {
                packages: Vec::new(),
                plan: BumpPlan::default(),
            },
            |mut planned, pixi_toml| {
                let package = Package::read(pixi_toml)?;
                let files = VersionFiles::resolve(&package)?;
                planned.plan = planned.plan.bump(&files, &self.version)?;
                planned.packages.push(package.identity().name);
                Ok(planned)
            },
        )
    }
}

#[cfg(test)]
#[path = "bump_pixi_tests.rs"]
mod tests;
