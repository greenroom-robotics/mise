//! `mise ci test` refusals that come before any pixi command runs.

use crate::harness::{E2e, package_pixi_toml, write_file};

#[test]
fn a_missing_listed_version_file_fails_before_any_pixi_command() {
    let e2e = E2e::new();
    let src = e2e.path().join("source");
    write_file(
        &src,
        "packages/solo/pixi.toml",
        &package_pixi_toml(
            "solo",
            "\n[tool.mise]\nversion-files = [\"python/setup.py\"]\n",
        ),
    );

    e2e.mise()
        .current_dir(&src)
        .args(["ci", "test", "--package-dir", "packages"])
        .assert()
        .failure()
        .stderr(predicates::str::contains("python/setup.py does not exist"));
    assert_eq!(e2e.shim_calls(), Vec::<Vec<String>>::new());
}
