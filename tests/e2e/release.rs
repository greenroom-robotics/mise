//! `mise ci release` characterization: the command's observable output is the
//! `.releaserc` / `package.json` files it synthesizes and the `npx` argv it
//! hands to (multi-)semantic-release. `npx` is a shim, so nothing actually
//! releases.

use crate::harness::{E2e, Shim, assert_golden, normalize_path, package_pixi_toml, write_file};
use std::fs;

#[test]
fn single_package_release_writes_releaserc_and_runs_semantic_release() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "pixi.toml", &package_pixi_toml("solo", ""));

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", src.to_str().unwrap()])
        .assert()
        .success();

    assert_eq!(
        e2e.shim_calls(),
        vec![vec![
            "npx".to_string(),
            "--no-install".to_string(),
            "semantic-release".to_string(),
            "--tag-format=solo@${version}".to_string(),
        ]]
    );

    let releaserc = fs::read_to_string(src.join(".releaserc")).unwrap();
    assert_golden(
        &normalize_path(&releaserc, &src),
        "release/single_package.releaserc.json",
    );
    assert!(!src.join("package.json").exists());
}

#[test]
fn single_package_release_writes_releaserc_at_cwd_not_just_the_package_dir() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "tools/solo/pixi.toml", &package_pixi_toml("solo", ""));

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", "tools"])
        .assert()
        .success();

    // semantic-release runs from cwd and reads its config from there, so the
    // package-dir copy alone is not enough.
    assert!(src.join(".releaserc").exists());
    assert!(src.join("tools/solo/.releaserc").exists());
}

#[test]
fn multi_package_release_synthesizes_workspaces_and_ordering_deps() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "pixi.toml", "[workspace]\nname = \"mono\"\n");
    write_file(
        &src,
        "packages/liba/pixi.toml",
        &package_pixi_toml("liba", ""),
    );
    write_file(
        &src,
        "packages/nodeb/pixi.toml",
        &package_pixi_toml(
            "nodeb",
            "\n[package.run-dependencies]\nliba = { path = \"../liba\" }\n",
        ),
    );
    write_file(&src, "packages/liba/CHANGELOG.md", "");
    write_file(&src, "packages/nodeb/CHANGELOG.md", "");
    let pkg_dir = src.join("packages");

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", pkg_dir.to_str().unwrap()])
        .assert()
        .success();

    // A dry-run pass records next versions first, then the real pass releases.
    let real = vec![
        "npx".to_string(),
        "--no-install".to_string(),
        "multi-semantic-release".to_string(),
        "--tag-format=${name}@${version}".to_string(),
        "--deps.release=inherit".to_string(),
    ];
    let mut dry = real.clone();
    dry.push("--dry-run".to_string());
    assert_eq!(e2e.shim_calls(), vec![dry, real]);

    let root_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(src.join("package.json")).unwrap()).unwrap();
    assert_eq!(
        root_json["workspaces"],
        serde_json::json!(["packages/liba", "packages/nodeb"])
    );

    // A path dep is encoded as "*" — it exists only for msr's release ordering.
    let nodeb: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(src.join("packages/nodeb/package.json")).unwrap())
            .unwrap();
    assert_eq!(nodeb["name"], "nodeb");
    assert_eq!(nodeb["dependencies"]["liba"], "*");
    let liba: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(src.join("packages/liba/package.json")).unwrap())
            .unwrap();
    assert_eq!(liba["dependencies"], serde_json::json!({}));

    let rc = fs::read_to_string(src.join("packages/nodeb/.releaserc")).unwrap();
    assert_golden(
        &normalize_path(&rc, &src),
        "release/multi_nodeb.releaserc.json",
    );

    // multi-semantic-release runs each package's semantic-release in that
    // package's directory, which its git assets are matched against.
    for dir in ["packages/liba", "packages/nodeb"].map(|rel| src.join(rel)) {
        for asset in git_assets(&dir).as_array().unwrap() {
            let path = dir.join(asset.as_str().unwrap());
            assert!(path.is_file(), "{} is not a file", path.display());
        }
    }
}

#[test]
fn single_package_release_commits_cargo_files_of_a_crate() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "pixi.toml", &package_pixi_toml("solo", ""));
    write_file(
        &src,
        "Cargo.toml",
        "[package]\nname = \"solo\"\nversion = \"1.0.0\"\n",
    );
    write_file(&src, "Cargo.lock", "version = 3\n");

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", src.to_str().unwrap()])
        .assert()
        .success();

    assert_eq!(
        git_assets(&src),
        serde_json::json!(["CHANGELOG.md", "pixi.toml", "Cargo.toml", "Cargo.lock"])
    );
}

#[test]
fn single_package_release_commits_cargo_files_of_source_path_crate() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(
        &src,
        "pixi.toml",
        &package_pixi_toml("tool", "\n[package.build]\nsource.path = \"tool-cli\"\n"),
    );
    write_file(
        &src,
        "Cargo.toml",
        "[workspace]\nmembers = [\"tool-cli\"]\n",
    );
    write_file(
        &src,
        "tool-cli/Cargo.toml",
        "[package]\nname = \"tool-cli\"\nversion = \"1.0.0\"\n",
    );
    write_file(&src, "Cargo.lock", "version = 3\n");

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", src.to_str().unwrap()])
        .assert()
        .success();

    assert_eq!(
        git_assets(&src),
        serde_json::json!([
            "CHANGELOG.md",
            "pixi.toml",
            "tool-cli/Cargo.toml",
            "Cargo.lock"
        ])
    );
}

#[test]
fn single_package_release_at_virtual_workspace_root_bumps_the_listed_member() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    let pixi = package_pixi_toml(
        "lighthouse",
        "\n[package.build.backend]\nname = \"pixi-build-rattler-build\"\nversion = \"*\"\n\n\
         [tool.mise]\nversion-files = [\"crates/lighthouse/Cargo.toml\"]\n",
    );
    let root_toml = "[workspace]\nmembers = [\"crates/lighthouse\"]\n\n[workspace.package]\nedition = \"2024\"\n";
    let member_toml = "[package]\nname = \"lighthouse\"\nversion = \"1.0.0\"\n";
    let lock = "version = 3\n\n[[package]]\nname = \"lighthouse\"\nversion = \"1.0.0\"\n";
    write_file(&src, "pixi.toml", &pixi);
    write_file(&src, "Cargo.toml", root_toml);
    write_file(&src, "crates/lighthouse/Cargo.toml", member_toml);
    write_file(&src, "Cargo.lock", lock);

    e2e.mise()
        .current_dir(&src)
        .args([
            "ci",
            "release",
            "--package-dir",
            ".",
            "--changelog",
            "false",
        ])
        .assert()
        .success();
    assert_eq!(
        git_assets(&src),
        serde_json::json!(["pixi.toml", "crates/lighthouse/Cargo.toml", "Cargo.lock"])
    );

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "bump-pixi", "--version=1.1.0"])
        .assert()
        .success();
    let read = |rel: &str| fs::read_to_string(src.join(rel)).unwrap();
    assert_eq!(read("pixi.toml"), pixi.replace("1.0.0", "1.1.0"));
    assert_eq!(read("Cargo.toml"), root_toml);
    assert_eq!(
        read("crates/lighthouse/Cargo.toml"),
        member_toml.replace("1.0.0", "1.1.0")
    );
    assert_eq!(read("Cargo.lock"), lock.replace("1.0.0", "1.1.0"));
}

#[test]
fn single_package_release_through_a_symlinked_package_dir_commits_its_pixi_toml() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    write_file(&src, "pixi.toml", &package_pixi_toml("solo", ""));
    let link = e2e.path().join("link");
    std::os::unix::fs::symlink(&src, &link).unwrap();

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", link.to_str().unwrap()])
        .assert()
        .success();

    assert_eq!(
        git_assets(&src),
        serde_json::json!(["CHANGELOG.md", "pixi.toml"])
    );
}

fn git_assets(src: &std::path::Path) -> serde_json::Value {
    let releaserc: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(src.join(".releaserc")).unwrap()).unwrap();
    releaserc["plugins"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p[0] == "@semantic-release/git")
        .unwrap()[1]["assets"]
        .clone()
}

#[test]
fn one_package_of_many_releases_through_multi_semantic_release() {
    let e2e = E2e::new();
    e2e.respond(Shim::Npx, &[], "");
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "pixi.toml", "[workspace]\nname = \"mono\"\n");
    for pkg in ["liba", "nodeb"] {
        write_file(
            &src,
            &format!("packages/{pkg}/pixi.toml"),
            &package_pixi_toml(pkg, ""),
        );
    }

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "release", "--package-dir", "packages"])
        .args(["--package", "nodeb"])
        .assert()
        .success();

    // Plain semantic-release reads every commit in the repo; only
    // multi-semantic-release scopes them to the package's directory.
    let real = vec![
        "npx".to_string(),
        "--no-install".to_string(),
        "multi-semantic-release".to_string(),
        "--tag-format=${name}@${version}".to_string(),
        "--deps.release=inherit".to_string(),
    ];
    let mut dry = real.clone();
    dry.push("--dry-run".to_string());
    assert_eq!(e2e.shim_calls(), vec![dry, real]);

    // Only the named package is a workspace, so only it is released.
    let root_json: serde_json::Value =
        serde_json::from_str(&fs::read_to_string(src.join("package.json")).unwrap()).unwrap();
    assert_eq!(
        root_json["workspaces"],
        serde_json::json!(["packages/nodeb"])
    );
    assert!(!src.join("packages/liba/package.json").exists());
    assert!(!src.join("packages/liba/.releaserc").exists());
}
