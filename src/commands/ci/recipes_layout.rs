use std::path::PathBuf;

const SHARED_DIR: &str = "shared";
const PIXI_NATIVE_PACKAGES: &str = "pixi_native_packages.yaml";
const ROSDISTRO_ADDITIONAL_RECIPES: &str = "rosdistro_additional_recipes.yaml";
const VENDOR_RECIPES_DIR: &str = "vendor_recipes";
const VENDORED_RECIPE_FILE: &str = "recipe.yaml";

/// Where the recipes repo keeps the files a release writes, relative to its root.
pub struct RecipesLayout;

impl RecipesLayout {
    pub fn pixi_native_packages() -> PathBuf {
        shared(PIXI_NATIVE_PACKAGES)
    }

    pub fn rosdistro_additional_recipes() -> PathBuf {
        shared(ROSDISTRO_ADDITIONAL_RECIPES)
    }

    pub fn vendored_recipe(dir: &str) -> PathBuf {
        shared(VENDOR_RECIPES_DIR)
            .join(dir)
            .join(VENDORED_RECIPE_FILE)
    }
}

fn shared(name: &str) -> PathBuf {
    PathBuf::from(SHARED_DIR).join(name)
}
