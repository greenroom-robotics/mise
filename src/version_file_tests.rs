use super::*;
use crate::types::Version;
use std::path::{Path, PathBuf};

fn ver(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn write(root: &Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

fn read(root: &Path, rel: &str) -> String {
    std::fs::read_to_string(root.join(rel)).unwrap()
}

fn package_toml(name: &str, version: &str) -> String {
    format!("[package]\nname = \"{name}\"\nversion = \"{version}\"\n")
}

fn pixi_toml(extra: &str) -> String {
    format!("{}{extra}", package_toml("pkg", "1.0.0"))
}

fn resolve(pixi_toml: &Path) -> color_eyre::eyre::Result<VersionFiles> {
    VersionFiles::resolve(&Package::read(pixi_toml).unwrap())
}

fn resolved_paths(pixi_toml: &Path) -> Vec<PathBuf> {
    resolve(pixi_toml)
        .unwrap()
        .paths()
        .map(Path::to_path_buf)
        .collect()
}

fn bump(pixi_toml: &Path, version: &str) -> color_eyre::eyre::Result<Vec<PathBuf>> {
    BumpPlan::default()
        .bump(&resolve(pixi_toml)?, &ver(version))?
        .apply()
}

fn lock_versions(path: &Path) -> Vec<(String, String)> {
    let doc: toml_edit::DocumentMut = std::fs::read_to_string(path).unwrap().parse().unwrap();
    doc["package"]
        .as_array_of_tables()
        .unwrap()
        .iter()
        .map(|p| {
            (
                p["name"].as_str().unwrap().to_owned(),
                p["version"].as_str().unwrap().to_owned(),
            )
        })
        .collect()
}

fn pairs(entries: &[(&str, &str)]) -> Vec<(String, String)> {
    entries
        .iter()
        .map(|(name, version)| ((*name).to_owned(), (*version).to_owned()))
        .collect()
}

const LOCK: &str = r#"version = 3

[[package]]
name = "foo"
version = "1.0.0"

[[package]]
name = "other"
version = "1.0.0"

[[package]]
name = "foo"
version = "1.0.0"
source = "registry+https://github.com/rust-lang/crates.io-index"
"#;

#[test]
fn a_package_without_other_manifests_resolves_to_its_pixi_toml() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    assert_eq!(
        resolved_paths(&tmp.path().join("pixi.toml")),
        vec![tmp.path().join("pixi.toml")]
    );
}

#[test]
fn a_crate_beside_pixi_toml_bumps_cargo_toml_and_its_local_lock_entry() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));
    write(tmp.path(), "Cargo.lock", LOCK);

    assert_eq!(
        resolved_paths(&pixi),
        vec![
            pixi.clone(),
            tmp.path().join("Cargo.toml"),
            tmp.path().join("Cargo.lock")
        ]
    );
    bump(&pixi, "2.0.0").unwrap();
    assert_eq!(
        read(tmp.path(), "pixi.toml"),
        pixi_toml("").replace("1.0.0", "2.0.0")
    );
    assert_eq!(read(tmp.path(), "Cargo.toml"), package_toml("foo", "2.0.0"));
    assert_eq!(
        lock_versions(&tmp.path().join("Cargo.lock")),
        pairs(&[("foo", "2.0.0"), ("other", "1.0.0"), ("foo", "1.0.0")])
    );
}

#[test]
fn the_lock_is_found_at_an_ancestor_workspace_root() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("ws/pixi.toml");
    write(
        tmp.path(),
        "ws/pixi.toml",
        &pixi_toml("\n[package.build]\nsource.path = \"crates/foo\"\n"),
    );
    write(
        tmp.path(),
        "ws/Cargo.toml",
        "[workspace]\nmembers = [\"crates/foo\"]\n",
    );
    write(tmp.path(), "ws/Cargo.lock", LOCK);
    write(
        tmp.path(),
        "ws/crates/foo/Cargo.toml",
        &package_toml("foo", "1.0.0"),
    );

    assert_eq!(
        resolved_paths(&pixi),
        vec![
            pixi.clone(),
            tmp.path().join("ws/crates/foo/Cargo.toml"),
            tmp.path().join("ws/Cargo.lock")
        ]
    );
    bump(&pixi, "2.0.0").unwrap();
    assert_eq!(
        lock_versions(&tmp.path().join("ws/Cargo.lock")),
        pairs(&[("foo", "2.0.0"), ("other", "1.0.0"), ("foo", "1.0.0")])
    );
}

#[test]
fn a_crate_without_a_lock_resolves_only_its_cargo_toml() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));
    assert_eq!(
        resolved_paths(&pixi),
        vec![pixi.clone(), tmp.path().join("Cargo.toml")]
    );
}

#[test]
fn the_lock_search_stops_at_the_git_root() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "Cargo.lock", LOCK);
    write(tmp.path(), "repo/.git/HEAD", "");
    write(tmp.path(), "repo/foo/pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "repo/foo/Cargo.toml",
        &package_toml("foo", "1.0.0"),
    );
    let pixi = tmp.path().join("repo/foo/pixi.toml");
    assert_eq!(
        resolved_paths(&pixi),
        vec![pixi.clone(), tmp.path().join("repo/foo/Cargo.toml")]
    );
}

#[test]
fn a_virtual_workspace_cargo_toml_is_not_a_version_file() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "Cargo.toml",
        "[workspace]\nmembers = [\"crates/foo\"]\n\n[workspace.package]\nedition = \"2024\"\n",
    );
    write(tmp.path(), "Cargo.lock", LOCK);
    assert_eq!(resolved_paths(&pixi), vec![pixi.clone()]);
}

#[test]
fn a_cargo_toml_without_package_or_workspace_is_an_error_naming_it() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "Cargo.toml", "[dependencies]\nanyhow = \"1\"\n");
    let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("Cargo.toml"), "{err:#}");
}

#[test]
fn a_workspace_inherited_crate_version_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "Cargo.toml",
        "[package]\nname = \"foo\"\nversion.workspace = true\n",
    );
    let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("Cargo.toml"), "{err:#}");
}

#[test]
fn a_non_local_build_source_has_no_crate() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(
        tmp.path(),
        "pixi.toml",
        &pixi_toml("\n[package.build]\nsource.git = \"https://example.com/tool\"\n"),
    );
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));
    assert_eq!(resolved_paths(&pixi), vec![pixi.clone()]);
}

#[test]
fn a_file_that_cannot_be_bumped_leaves_every_file_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "Cargo.toml", &package_toml("absent", "1.0.0"));
    write(tmp.path(), "Cargo.lock", LOCK);

    let err = bump(&tmp.path().join("pixi.toml"), "2.0.0").unwrap_err();
    assert!(format!("{err:#}").contains("absent"), "{err:#}");
    assert_eq!(read(tmp.path(), "pixi.toml"), pixi_toml(""));
    assert_eq!(
        read(tmp.path(), "Cargo.toml"),
        package_toml("absent", "1.0.0")
    );
    assert_eq!(read(tmp.path(), "Cargo.lock"), LOCK);
}

#[test]
fn packages_sharing_a_lock_keep_both_bumps_in_one_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "Cargo.lock", LOCK);
    write(tmp.path(), "foo/pixi.toml", &pixi_toml(""));
    write(tmp.path(), "foo/Cargo.toml", &package_toml("foo", "1.0.0"));
    write(tmp.path(), "other/pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "other/Cargo.toml",
        &package_toml("other", "1.0.0"),
    );

    BumpPlan::default()
        .bump(
            &resolve(&tmp.path().join("foo/pixi.toml")).unwrap(),
            &ver("2.0.0"),
        )
        .unwrap()
        .bump(
            &resolve(&tmp.path().join("other/pixi.toml")).unwrap(),
            &ver("3.0.0"),
        )
        .unwrap()
        .apply()
        .unwrap();
    assert_eq!(
        lock_versions(&tmp.path().join("Cargo.lock")),
        pairs(&[("foo", "2.0.0"), ("other", "3.0.0"), ("foo", "1.0.0")])
    );
}

const PACKAGE_XML: &str = r#"<?xml version="1.0"?>
<?xml-model href="http://download.ros.org/schema/package_format3.xsd" schematypens="http://www.w3.org/2001/XMLSchema"?>
<package format="3">
  <name>pkg</name>
  <!-- <version>9.9.9</version> -->
  <version>1.0.0</version>
  <description>Has a <version>nested</version> lookalike</description>
  <depend version_gte="1.0.0">other</depend>
  <export><version>7.7.7</version></export>
</package>
"#;

#[test]
fn a_package_xml_beside_pixi_toml_gets_only_its_version_text_replaced() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "package.xml", PACKAGE_XML);

    assert_eq!(
        resolved_paths(&pixi),
        vec![pixi.clone(), tmp.path().join("package.xml")]
    );
    bump(&pixi, "2.1.0").unwrap();
    assert_eq!(
        read(tmp.path(), "package.xml"),
        PACKAGE_XML.replace("<version>1.0.0</version>", "<version>2.1.0</version>")
    );
}

#[test]
fn a_package_xml_drops_the_prerelease() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "package.xml", PACKAGE_XML);
    bump(&tmp.path().join("pixi.toml"), "2.1.0-alpha.3").unwrap();
    assert!(read(tmp.path(), "package.xml").contains("\n  <version>2.1.0</version>\n"));
    assert!(read(tmp.path(), "pixi.toml").contains("version = \"2.1.0-alpha.3\""));
}

#[test]
fn a_package_xml_without_a_version_fails_the_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "package.xml",
        "<package format=\"3\"><name>pkg</name></package>\n",
    );
    let err = bump(&tmp.path().join("pixi.toml"), "2.0.0").unwrap_err();
    assert!(format!("{err:#}").contains("package.xml"), "{err:#}");
    assert_eq!(read(tmp.path(), "pixi.toml"), pixi_toml(""));
}

const PYPROJECT: &str = r#"[project]
name = "pkg"
# kept
version = "1.0.0"
dependencies = ["other>=1.0.0"]
"#;

#[test]
fn a_pyproject_with_a_static_version_is_bumped_in_pep440() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "pyproject.toml", PYPROJECT);

    assert_eq!(
        resolved_paths(&pixi),
        vec![pixi.clone(), tmp.path().join("pyproject.toml")]
    );
    bump(&pixi, "2.0.0-rc.2").unwrap();
    assert_eq!(
        read(tmp.path(), "pyproject.toml"),
        PYPROJECT.replace("version = \"1.0.0\"", "version = \"2.0.0rc2\"")
    );
}

#[test]
fn a_poetry_version_is_bumped() {
    let tmp = tempfile::tempdir().unwrap();
    let poetry = "[tool.poetry]\nname = \"pkg\"\nversion = \"1.0.0\"\n";
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "pyproject.toml", poetry);
    bump(&tmp.path().join("pixi.toml"), "2.0.0-alpha.1").unwrap();
    assert_eq!(
        read(tmp.path(), "pyproject.toml"),
        poetry.replace("1.0.0", "2.0.0a1")
    );
}

#[test]
fn a_pyproject_without_a_version_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "pyproject.toml",
        "[tool.ruff]\nline-length = 100\n",
    );
    assert_eq!(resolved_paths(&pixi), vec![pixi.clone()]);
}

#[test]
fn a_pyproject_with_a_dynamic_version_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(
        tmp.path(),
        "pyproject.toml",
        "[project]\nname = \"pkg\"\ndynamic = [\"version\"]\n",
    );
    let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("pyproject.toml"), "{err:#}");
}
