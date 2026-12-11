//! Literals that more than one module has to agree on.
//!
//! A constant earns a place here only when it appears at two or more sites and
//! a divergence between them would be a bug; single-use literals stay where
//! they are used.

/// Default `owner/repo` of the conda recipes repository.
pub const RECIPES_REPO: &str = "greenroom-robotics/ros-recipes";

/// Branch every repo we automate treats as the trunk: the base of PRs we
/// open, the branch we shallow-clone, and the branch whose workflow runs the
/// publish-SHA lookup queries.
pub const DEFAULT_BRANCH: &str = "main";

/// Conventional name of the remote a checkout fetches from and pushes to.
pub const ORIGIN: &str = "origin";

/// Pixi workspace/package manifest filename.
pub const PIXI_TOML: &str = "pixi.toml";
