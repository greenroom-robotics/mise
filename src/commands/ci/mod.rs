use clap::Subcommand;

pub mod build;
pub mod bump_pixi;
mod local_deps;
pub mod publish_at_version;
pub mod recipes_pr;
pub mod recipes_upsert;
pub mod release;
pub mod siblings;
pub mod test;
pub mod verify_siblings;
mod yaml_block;

use build::Build;
use bump_pixi::BumpPixi;
use publish_at_version::PublishAtVersion;
use recipes_pr::RecipesPr;
use release::Release;
use test::Test;
use verify_siblings::VerifySiblings;

#[derive(Subcommand, Debug)]
pub enum Ci {
    /// Run tests for one or more pixi-native ROS packages.
    Test(Test),
    /// Build one or more pixi-native ROS packages to .conda artifacts.
    ///
    /// Modifies package manifests in the checkout: pins `path =` deps and
    /// prepends a local channel of their builds.
    Build(Build),
    /// Run semantic-release for one or more pixi-native ROS packages.
    Release(Release),
    /// Release packages at an externally chosen version: commit the version bump on top of the commit the release was built from, tag it, bring it into the branch, and open the recipes-repo PR.
    PublishAtVersion(PublishAtVersion),
    /// Callback invoked by semantic-release prepare hook to write the new version into every version file of each package. Not for direct use.
    BumpPixi(BumpPixi),
    /// Callback invoked by semantic-release publish hook to open the recipes-repo PR. Not for direct use.
    RecipesPr(RecipesPr),
    /// Callback invoked by semantic-release prepare hook to check sibling path deps against their release tags. Not for direct use.
    VerifySiblings(VerifySiblings),
}

impl Ci {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        match self {
            Self::Test(c) => c.run(),
            Self::Build(c) => c.run(),
            Self::Release(c) => c.run(),
            Self::PublishAtVersion(c) => c.run(),
            Self::BumpPixi(c) => c.run(),
            Self::RecipesPr(c) => c.run(),
            Self::VerifySiblings(c) => c.run(),
        }
    }
}
