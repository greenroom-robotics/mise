//! `mise ci publish-at-version` behaviour.
//!
//! The product repo's `origin` is a GitHub URL that a git `insteadOf` rule
//! redirects to a local bare repo, so fetch and push are real git with no
//! network, and the recipes hand-off reads the same URL the real run would.
//! The recipes repo and `gh` are the fixtures the recipes-pr suite uses.

use crate::harness::{E2e, write_file};
use crate::recipes_pr::{
    PIXI_NATIVE_BASE, TOKEN, make_recipes_remote, remote_file, respond_gh_defaults,
};
use std::fs;
use std::path::{Path, PathBuf};

const PRODUCT_URL: &str = "https://github.com/greenroom-robotics/product.git";
const VERSION: &str = "2.0.0";
/// A commit date no first run shares, so a rerun that made a new commit would
/// produce a different sha.
const LATER: &str = "2030-01-01T00:00:00Z";

fn package_toml(name: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n")
}

/// A product repo pushed to a bare remote and cloned into a checkout, the way
/// a CI job sees it. `base` is the commit the release is built from.
struct Product {
    e2e: E2e,
    remote: PathBuf,
    checkout: PathBuf,
    base: String,
}

impl Product {
    fn new() -> Self {
        Self::with_files(&[
            ("libs/alpha/pixi.toml", &package_toml("alpha")),
            ("libs/beta/pixi.toml", &package_toml("beta")),
            (
                "libs/dev_env/pixi.toml",
                "[workspace]\nname = \"dev_env\"\n",
            ),
            ("README.md", "product\n"),
        ])
    }

    fn with_files(files: &[(&str, &str)]) -> Self {
        let e2e = E2e::new();
        let seed = e2e.path().join("product-seed");
        for (rel, body) in files {
            write_file(&seed, rel, body);
        }
        let base = e2e.git_init_commit(&seed, "init product");
        let remote = e2e.path().join("product-remote.git");
        e2e.git(
            e2e.path(),
            &["clone", "--bare", "--quiet", path(&seed), path(&remote)],
        );
        e2e.git_redirect(PRODUCT_URL, &remote);
        let checkout = fresh_clone(&e2e, "checkout");
        Self {
            e2e,
            remote,
            checkout,
            base,
        }
    }

    fn publish(&self, packages: &[&str]) -> assert_cmd::assert::Assert {
        self.command(&self.checkout, packages).assert()
    }

    fn publish_with(&self, packages: &[&str], flags: &[&str]) -> assert_cmd::assert::Assert {
        self.command(&self.checkout, packages).args(flags).assert()
    }

    /// Publishes again from `checkout`, at a later date than any earlier run.
    fn rerun_from(&self, checkout: &Path, packages: &[&str]) -> assert_cmd::assert::Assert {
        self.command(checkout, packages)
            .env("GIT_AUTHOR_DATE", LATER)
            .env("GIT_COMMITTER_DATE", LATER)
            .assert()
    }

    fn command(&self, checkout: &Path, packages: &[&str]) -> assert_cmd::Command {
        respond_gh_defaults(&self.e2e);
        let mut cmd = self.e2e.mise();
        cmd.env("GITHUB_TOKEN", TOKEN)
            .current_dir(checkout)
            .args([
                "ci",
                "publish-at-version",
                "--version",
                VERSION,
                "--sha",
                &self.base,
                "--package",
            ])
            .args(packages);
        cmd
    }

    /// Commits `files` on top of the remote's `main`, as another developer
    /// pushing while the release was being built.
    fn push_to_main(&self, files: &[(&str, &str)]) -> String {
        let dev = fresh_clone(&self.e2e, "dev");
        for (rel, body) in files {
            write_file(&dev, rel, body);
        }
        let tip = self
            .e2e
            .git_commit_all(&dev, "work landed during the build");
        self.e2e.git(&dev, &["push", "--quiet", "origin", "main"]);
        tip
    }

    fn remote_commit(&self, rev: &str) -> String {
        self.e2e
            .git(&self.remote, &["rev-parse", &format!("{rev}^{{commit}}")])
            .trim()
            .to_string()
    }

    fn remote_parents(&self, rev: &str) -> Vec<String> {
        self.e2e
            .git(&self.remote, &["rev-parse", &format!("{rev}^@")])
            .lines()
            .map(str::to_string)
            .collect()
    }

    fn remote_refs(&self) -> String {
        self.e2e.git(&self.remote, &["for-each-ref"])
    }

    fn remote_tags(&self) -> String {
        self.e2e.git(&self.remote, &["tag", "--list"])
    }

    fn remote_message(&self, rev: &str) -> String {
        self.e2e
            .git(&self.remote, &["log", "-1", "--format=%B", rev])
    }

    fn remote_file(&self, rev: &str, rel: &str) -> String {
        self.e2e
            .git(&self.remote, &["show", &format!("{rev}:{rel}")])
    }

    fn install_hook(&self, name: &str, script: &str) {
        use std::os::unix::fs::PermissionsExt;
        let hook = self.remote.join("hooks").join(name);
        fs::write(&hook, script).unwrap();
        fs::set_permissions(&hook, fs::Permissions::from_mode(0o755)).unwrap();
    }
}

/// A new clone of the product, through the redirected GitHub URL.
fn fresh_clone(e2e: &E2e, dir: &str) -> PathBuf {
    let dest = e2e.path().join(dir);
    e2e.git(e2e.path(), &["clone", "--quiet", PRODUCT_URL, path(&dest)]);
    dest
}

fn path(p: &Path) -> &str {
    p.to_str().unwrap()
}

/// The error report a failed run ends with, without the command log before it.
fn error_report(assert: &assert_cmd::assert::Assert) -> String {
    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    let Some((_, report)) = stderr.rsplit_once("Error:") else {
        panic!("no error report in: {stderr}");
    };
    report.to_string()
}

fn pixi_entry(name: &str, rev: &str) -> String {
    format!("\n  - name: {name}\n    url: {PRODUCT_URL}\n    rev: {rev}\n    subdir: libs/{name}\n")
}

#[test]
fn fast_forwards_the_branch_to_one_bump_commit_tagged_per_package() {
    let product = Product::new();
    let recipes = make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );

    product.publish(&["libs/*"]).success();

    let bump = product.remote_commit("refs/heads/main");
    assert_eq!(
        product.remote_parents(&bump),
        std::slice::from_ref(&product.base)
    );
    assert_eq!(product.remote_commit("refs/tags/alpha@2.0.0"), bump);
    assert_eq!(product.remote_commit("refs/tags/beta@2.0.0"), bump);
    assert_eq!(product.remote_tags(), "alpha@2.0.0\nbeta@2.0.0\n");
    assert_eq!(
        product.remote_message(&bump),
        "chore(release): 2 packages 2.0.0 [skip ci]\n\nalpha@2.0.0\nbeta@2.0.0\n\n"
    );
    assert_eq!(
        product.remote_file(&bump, "libs/alpha/pixi.toml"),
        "[package]\nname = \"alpha\"\nversion = \"2.0.0\"\n"
    );
    assert_eq!(
        remote_file(
            &product.e2e,
            &recipes,
            "release/product",
            "shared/pixi_native_packages.yaml"
        ),
        format!(
            "{PIXI_NATIVE_BASE}{}{}",
            pixi_entry("alpha", &bump),
            pixi_entry("beta", &bump)
        )
    );
}

#[test]
fn merges_the_bump_into_a_branch_that_moved_during_the_build() {
    let product = Product::new();
    make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );
    let moved = product.push_to_main(&[("README.md", "changed meanwhile\n")]);

    product.publish(&["libs/alpha"]).success();

    let bump = product.remote_commit("refs/tags/alpha@2.0.0");
    assert_eq!(
        product.remote_parents(&bump),
        std::slice::from_ref(&product.base)
    );
    assert_eq!(
        product.remote_message(&bump),
        "chore(release): alpha 2.0.0 [skip ci]\n\n"
    );
    let merge = product.remote_commit("refs/heads/main");
    assert_eq!(product.remote_parents(&merge), [moved, bump]);
    assert_eq!(
        product.remote_message(&merge),
        "chore(release): merge alpha 2.0.0 [skip ci]\n\n"
    );
    assert_eq!(
        product.remote_file("main", "README.md"),
        "changed meanwhile\n"
    );
    assert!(
        product
            .remote_file("main", "libs/alpha/pixi.toml")
            .contains("version = \"2.0.0\"")
    );
}

#[test]
fn rerun_after_success_pushes_nothing() {
    let product = Product::new();
    make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );
    product.publish(&["libs/alpha", "libs/beta"]).success();
    product.push_to_main(&[("README.md", "work after the release\n")]);
    let before_reruns = product.remote_refs();

    product
        .rerun_from(&product.checkout, &["libs/alpha", "libs/beta"])
        .success();
    let fresh = fresh_clone(&product.e2e, "rerun");
    product
        .rerun_from(&fresh, &["libs/alpha", "libs/beta"])
        .success();

    assert_eq!(product.remote_refs(), before_reruns);
}

#[test]
fn rerun_after_tags_landed_without_the_branch_reuses_the_bump_commit() {
    let product = Product::new();
    make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );
    product.publish(&["libs/alpha", "libs/beta"]).success();
    let bump = product.remote_commit("refs/heads/main");
    product.e2e.git(
        &product.remote,
        &["update-ref", "refs/heads/main", &product.base],
    );
    product
        .e2e
        .git(&product.remote, &["tag", "--delete", "beta@2.0.0"]);

    let fresh = fresh_clone(&product.e2e, "rerun");
    product
        .rerun_from(&fresh, &["libs/alpha", "libs/beta"])
        .success();

    assert_eq!(product.remote_commit("refs/heads/main"), bump);
    assert_eq!(product.remote_commit("refs/tags/alpha@2.0.0"), bump);
    assert_eq!(product.remote_commit("refs/tags/beta@2.0.0"), bump);
}

#[test]
fn refuses_a_tag_that_is_not_its_own_bump() {
    let product = Product::new();
    product
        .e2e
        .git(&product.remote, &["tag", "alpha@2.0.0", &product.base]);

    let out = product.publish(&["libs/alpha"]).failure();

    let report = error_report(&out);
    assert!(report.contains("alpha@2.0.0"), "{report}");
    assert_eq!(product.remote_commit("refs/heads/main"), product.base);
    assert_eq!(product.remote_commit("refs/tags/alpha@2.0.0"), product.base);
}

#[test]
fn refuses_a_glob_that_matches_no_package() {
    let product = Product::new();
    for glob in ["libs/gamma*", "libs/dev_env"] {
        let out = product.publish(&["libs/alpha", glob]).failure();

        let report = error_report(&out);
        assert!(report.contains(glob), "{report}");
    }
    assert_eq!(product.remote_tags(), "");
}

#[test]
fn refuses_two_directories_declaring_one_package() {
    let product = Product::with_files(&[
        ("libs/alpha/pixi.toml", &package_toml("alpha")),
        ("libs/alpha_copy/pixi.toml", &package_toml("alpha")),
    ]);

    let out = product.publish(&["libs/alpha*"]).failure();

    let report = error_report(&out);
    assert!(
        report.contains("libs/alpha and libs/alpha_copy"),
        "{report}"
    );
    assert_eq!(product.remote_tags(), "");
}

#[test]
fn refuses_a_merge_that_conflicts_naming_the_file() {
    let product = Product::new();
    let moved = product.push_to_main(&[(
        "libs/alpha/pixi.toml",
        "[package]\nname = \"alpha\"\nversion = \"1.5.0\"\n",
    )]);

    let out = product.publish(&["libs/alpha"]).failure();

    let report = error_report(&out);
    assert!(report.contains("libs/alpha/pixi.toml"), "{report}");
    assert_eq!(product.remote_commit("refs/heads/main"), moved);
    assert_eq!(product.remote_tags(), "");
}

#[test]
fn a_rejected_branch_update_pushes_no_tags() {
    let product = Product::new();
    product.install_hook(
        "update",
        "#!/bin/sh\n\
         [ \"$1\" = refs/heads/main ] && { echo 'main is protected' >&2; exit 1; }\n\
         exit 0\n",
    );

    let out = product.publish(&["libs/alpha", "libs/beta"]).failure();

    let report = error_report(&out);
    assert!(report.contains("main is protected"), "{report}");
    assert_eq!(product.remote_commit("refs/heads/main"), product.base);
    assert_eq!(product.remote_tags(), "");
}

#[test]
fn integrates_again_when_the_branch_moves_during_the_push() {
    let product = Product::new();
    make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );
    let dev = fresh_clone(&product.e2e, "dev");
    write_file(&dev, "README.md", "landed mid-push\n");
    let moved = product.e2e.git_commit_all(&dev, "work landed mid-push");
    product
        .e2e
        .git(&dev, &["push", "--quiet", "origin", "HEAD:refs/heads/next"]);
    product.install_hook(
        "pre-receive",
        "#!/bin/sh\n\
         [ -f moved-once ] && exit 0\n\
         touch moved-once\n\
         env -u GIT_QUARANTINE_PATH git update-ref refs/heads/main refs/heads/next\n\
         exit 1\n",
    );

    product.publish(&["libs/alpha"]).success();

    let bump = product.remote_commit("refs/tags/alpha@2.0.0");
    assert_eq!(
        product.remote_parents(&bump),
        std::slice::from_ref(&product.base)
    );
    let merge = product.remote_commit("refs/heads/main");
    assert_eq!(product.remote_parents(&merge), [moved, bump]);
}

#[test]
fn no_recipes_pr_releases_without_touching_the_recipes_repo() {
    let product = Product::new();
    let recipes = make_recipes_remote(
        &product.e2e,
        &[("shared/pixi_native_packages.yaml", PIXI_NATIVE_BASE)],
    );
    let recipes_before = product.e2e.git(&recipes, &["for-each-ref"]);

    product
        .publish_with(&["libs/alpha"], &["--no-recipes-pr"])
        .success();

    let bump = product.remote_commit("refs/heads/main");
    assert_eq!(product.remote_commit("refs/tags/alpha@2.0.0"), bump);
    assert_eq!(product.e2e.git(&recipes, &["for-each-ref"]), recipes_before);
    assert_eq!(product.e2e.shim_calls(), Vec::<Vec<String>>::new());
}

#[test]
fn no_recipes_pr_refuses_recipes_options() {
    let product = Product::new();

    let out = product
        .publish_with(
            &["libs/alpha"],
            &["--no-recipes-pr", "--lfs-package", "alpha"],
        )
        .failure();

    let stderr = String::from_utf8_lossy(&out.get_output().stderr).into_owned();
    assert!(stderr.contains("cannot be used with"), "{stderr}");
    assert_eq!(product.remote_tags(), "");
}

#[test]
fn released_tags_and_bump_commit_are_step_outputs() {
    let product = Product::new();
    let outputs = product.e2e.path().join("github-output");
    fs::write(&outputs, "").unwrap();

    product
        .command(&product.checkout, &["libs/alpha", "libs/beta"])
        .env("GITHUB_OUTPUT", &outputs)
        .arg("--no-recipes-pr")
        .assert()
        .success();

    let bump = product.remote_commit("refs/heads/main");
    assert_eq!(
        fs::read_to_string(&outputs).unwrap(),
        format!("tags=alpha@2.0.0 beta@2.0.0\ncommit={bump}\n")
    );
}
