#![allow(clippy::unwrap_used)]
use assert_cmd::Command;
use predicates::prelude::*;

fn mise() -> Command {
    Command::cargo_bin("mise").unwrap()
}

#[test]
fn help_lists_top_subcommands() {
    mise()
        .arg("--help")
        .assert()
        .success()
        .stdout(predicate::str::contains("ci"))
        .stdout(
            predicate::str::is_match(r"(?m)^\s+(snapshot|route)\b")
                .unwrap()
                .not(),
        );
}

#[test]
fn ci_help_lists_test_and_build() {
    let out = mise().args(["ci", "--help"]).output().unwrap();
    assert!(
        out.status.success(),
        "stderr: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("test"));
    assert!(stdout.contains("build"));
}

#[test]
fn ci_test_help_lists_known_flags() {
    let out = mise().args(["ci", "test", "--help"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--package"));
    assert!(stdout.contains("--package-dir"));
}

#[test]
fn ci_build_help_lists_known_flags() {
    let out = mise().args(["ci", "build", "--help"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--package"));
    assert!(stdout.contains("--package-dir"));
    assert!(stdout.contains("--target-platform"));
}

#[test]
fn ci_test_against_empty_dir_errors_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let out = mise()
        .args(["ci", "test", "--package-dir"])
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no packages found") || stderr.contains("reading"));
}

#[test]
fn ci_release_help_lists_known_flags() {
    let out = mise().args(["ci", "release", "--help"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--package"));
    assert!(stdout.contains("--package-dir"));
    assert!(stdout.contains("--recipes-repo"));
    assert!(stdout.contains("--changelog"));
    assert!(stdout.contains("--release-branches"));
}

#[test]
fn ci_recipes_pr_help_lists_known_flags() {
    let out = mise()
        .args(["ci", "recipes-pr", "--help"])
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--version"));
    assert!(stdout.contains("--recipes-repo"));
    assert!(stdout.contains("--package-dir"));
}

#[test]
fn ci_bump_pixi_help_lists_known_flags() {
    let out = mise().args(["ci", "bump-pixi", "--help"]).output().unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(stdout.contains("--version"));
    assert!(stdout.contains("--pixi-toml"));
}

#[test]
fn ci_bump_pixi_prints_the_version_each_file_got() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    std::fs::write(&pixi, "[package]\nname = \"pkg\"\nversion = \"1.0.0\"\n").unwrap();
    std::fs::write(
        tmp.path().join("pyproject.toml"),
        "[project]\nname = \"pkg\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    std::fs::write(
        tmp.path().join("package.xml"),
        "<package><version>1.0.0</version></package>\n",
    )
    .unwrap();
    let out = mise()
        .args(["ci", "bump-pixi", "--version=2.0.0-rc.1", "--pixi-toml"])
        .arg(&pixi)
        .output()
        .unwrap();
    assert!(out.status.success());
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("pixi.toml to version 2.0.0-rc.1"),
        "{stdout}"
    );
    assert!(
        stdout.contains("pyproject.toml to version 2.0.0rc1"),
        "{stdout}"
    );
    assert!(
        stdout.contains("package.xml to version 2.0.0\n"),
        "{stdout}"
    );
}

#[test]
fn ci_release_against_empty_dir_errors_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let out = mise()
        .args(["ci", "release", "--package-dir"])
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(stderr.contains("no packages found") || stderr.contains("reading"));
}

#[test]
fn ci_recipes_pr_against_empty_dir_errors_cleanly() {
    let tmp = tempfile::tempdir().unwrap();
    let out = mise()
        .args(["ci", "recipes-pr", "--version", "1.0.0", "--package-dir"])
        .arg(tmp.path())
        .output()
        .unwrap();
    assert!(!out.status.success());
}

#[test]
fn ci_test_discovers_fixture_package() {
    // The `pixi run` itself fails (the fixture's env isn't installed); only
    // getting past discovery is asserted.
    let fixture =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/ci/packages");
    let out = mise()
        .args([
            "ci",
            "test",
            "--package",
            "foo",
            "--no-locked",
            "--package-dir",
        ])
        .arg(&fixture)
        .output()
        .unwrap();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(
        stdout.contains("mise ci test :: ") && stdout.contains("foo"),
        "expected discovery banner in stdout. stdout={stdout} stderr={stderr}"
    );
}
