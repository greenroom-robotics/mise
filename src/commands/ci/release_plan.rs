//! The packages one multi-package release run releases: what its dry run
//! recorded, verified against their siblings, down to the bumps the run still
//! has to commit.

use color_eyre::eyre::{Result, WrapErr};
use std::path::Path;
use tempfile::TempDir;

use super::verify_siblings::verify_unreleased_siblings;
use crate::manifest::Package;
use crate::types::{PackageName, Version};
use crate::version_file::{BumpPlan, VersionFiles};

/// What the record plugin wrote for one package in the dry-run pass.
#[derive(Debug, Clone, serde::Deserialize)]
pub struct Recorded {
    pub version: Version,
    pub notes: String,
}

/// One package and the release the dry run recorded for it.
struct PlannedRelease<'p> {
    pkg: &'p Package,
    recorded: Recorded,
}

impl PlannedRelease<'_> {
    fn name(&self) -> PackageName {
        self.pkg.identity().name
    }

    /// `plan` with every version file of the package set to its recorded
    /// version.
    fn bump(&self, plan: BumpPlan) -> Result<BumpPlan> {
        plan.bump(&VersionFiles::resolve(self.pkg)?, &self.recorded.version)
    }

    /// Whether every version file already holds the recorded version.
    fn is_committed(&self) -> Result<bool> {
        self.bump(BumpPlan::default())?.is_applied()
    }
}

/// The packages the dry run recorded a next release for.
pub struct ReleasePlan<'p>(Vec<PlannedRelease<'p>>);

impl<'p> ReleasePlan<'p> {
    /// The releases the record plugin wrote to `dir`, in `pkgs` order.
    pub fn read(dir: &Path, pkgs: &'p [Package]) -> Result<Self> {
        let mut releases = Vec::new();
        for pkg in pkgs {
            let path = dir.join(format!("{}.json", pkg.identity().name));
            let Ok(text) = std::fs::read_to_string(&path) else {
                continue;
            };
            let recorded = serde_json::from_str(&text)
                .with_context(|| format!("parsing {}", path.display()))?;
            releases.push(PlannedRelease { pkg, recorded });
        }
        Ok(Self(releases))
    }

    /// This plan, once no package in it depends via `path =` on a sibling
    /// under `package_dir` that is outside the plan and changed what its
    /// recipe builds since its tag.
    pub fn verify(
        self,
        package_dir: &Path,
        clone_recipes: impl FnOnce() -> Result<TempDir>,
    ) -> Result<VerifiedPlan<'p>> {
        let releasing = self.0.iter().map(PlannedRelease::name).collect();
        verify_unreleased_siblings(package_dir, &releasing, clone_recipes)?;
        Ok(VerifiedPlan(self.0))
    }
}

/// A [`ReleasePlan`] every package of which can be tagged once its bump is
/// committed.
pub struct VerifiedPlan<'p>(Vec<PlannedRelease<'p>>);

impl<'p> VerifiedPlan<'p> {
    /// The releases whose version bump is not on disk yet.
    pub fn pending(self) -> Result<Vec<Pending<'p>>> {
        let mut pending = Vec::new();
        for release in self.0 {
            if release.is_committed()? {
                tracing::info!(
                    "{} {} is already committed; releasing it without a new commit",
                    release.name(),
                    release.recorded.version
                );
            } else {
                pending.push(Pending(release));
            }
        }
        Ok(pending)
    }
}

/// A verified release whose version bump and changelog entry are not on disk
/// yet.
pub struct Pending<'p>(PlannedRelease<'p>);

impl Pending<'_> {
    pub fn name(&self) -> PackageName {
        self.0.name()
    }

    pub const fn pkg(&self) -> &Package {
        self.0.pkg
    }

    pub const fn recorded(&self) -> &Recorded {
        &self.0.recorded
    }

    /// `plan` with every version file of the package set to its recorded
    /// version.
    pub fn bump(&self, plan: BumpPlan) -> Result<BumpPlan> {
        self.0.bump(plan)
    }
}
