//! Literals that more than one module has to agree on.
//!
//! A constant earns a place here only when it appears at two or more sites and
//! a divergence between them would be a bug; single-use literals stay where
//! they are used.

/// Default `owner/repo` of the conda recipes repository.
/// (`ci release --recipes-repo`, `ci recipes-pr --recipes-repo`.)
pub const RECIPES_REPO: &str = "greenroom-robotics/ros-recipes";

/// Branch every repo we automate treats as the trunk: the base of PRs we
/// open, the branch we shallow-clone, and the branch whose workflow runs the
/// publish-SHA lookup queries.
pub const DEFAULT_BRANCH: &str = "main";

/// Conventional name of the remote a checkout fetches from and pushes to.
pub const ORIGIN: &str = "origin";

/// Pixi workspace/package manifest filename.
pub const PIXI_TOML: &str = "pixi.toml";

/// Manifest of packages built straight from their own pixi manifests. Upserted
/// into by `recipes_upsert`.
pub const PIXI_NATIVE_PACKAGES_YAML: &str = "pixi_native_packages.yaml";

/// Manifest of extra rosdistro-sourced recipes. Upserted into by
/// `recipes_upsert`.
pub const ROSDISTRO_RECIPES_YAML: &str = "rosdistro_additional_recipes.yaml";

/// Ordered glob rules sending each built artifact to its channels. Upserted
/// into by `routing`.
pub const ROUTING_YAML: &str = "routing.yaml";

/// Folder of hand-authored recipes: one subfolder per package, each holding a
/// [`RECIPE_YAML`].
pub const VENDOR_RECIPES_DIR: &str = "vendor_recipes";

/// Recipe filename inside each [`VENDOR_RECIPES_DIR`] folder.
pub const RECIPE_YAML: &str = "recipe.yaml";
