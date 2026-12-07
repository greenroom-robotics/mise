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
    VersionFiles::resolve(&Package::read(pixi_toml)?)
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
fn applying_a_plan_writes_and_returns_only_the_files_it_changes() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &package_toml("pkg", "2.0.0"));
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));

    let plan = BumpPlan::default()
        .bump(&resolve(&pixi).unwrap(), &ver("2.0.0"))
        .unwrap();
    assert!(!plan.is_applied().unwrap());
    assert_eq!(plan.apply().unwrap(), vec![tmp.path().join("Cargo.toml")]);
    assert!(plan.is_applied().unwrap());
    assert_eq!(plan.apply().unwrap(), Vec::<PathBuf>::new());
    assert_eq!(read(tmp.path(), "Cargo.toml"), package_toml("foo", "2.0.0"));
}

#[test]
fn cargo_files_get_a_short_version_in_full() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));
    write(tmp.path(), "Cargo.lock", LOCK);

    bump(&pixi, "2.1").unwrap();
    assert_eq!(read(tmp.path(), "pixi.toml"), package_toml("pkg", "2.1"));
    assert_eq!(read(tmp.path(), "Cargo.toml"), package_toml("foo", "2.1.0"));
    assert_eq!(
        lock_versions(&tmp.path().join("Cargo.lock")),
        pairs(&[("foo", "2.1.0"), ("other", "1.0.0"), ("foo", "1.0.0")])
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

/// `foo` builds the crate foo; `bar` lists foo's Cargo.toml as its own.
fn two_packages_sharing_a_crate(root: &Path) {
    write(root, "Cargo.lock", LOCK);
    write(root, "foo/pixi.toml", &pixi_toml(""));
    write(root, "foo/Cargo.toml", &package_toml("foo", "1.0.0"));
    write(
        root,
        "bar/pixi.toml",
        &format!(
            "{}\n[tool.mise]\nversion-files = [\"../foo/Cargo.toml\"]\n",
            package_toml("bar", "1.0.0")
        ),
    );
}

fn plan_both(root: &Path, foo: &str, bar: &str) -> color_eyre::eyre::Result<BumpPlan> {
    BumpPlan::default()
        .bump(&resolve(&root.join("foo/pixi.toml"))?, &ver(foo))?
        .bump(&resolve(&root.join("bar/pixi.toml"))?, &ver(bar))
}

#[test]
fn one_file_planned_at_two_versions_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    two_packages_sharing_a_crate(tmp.path());
    let err = plan_both(tmp.path(), "2.0.0", "3.0.0").unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("foo/Cargo.toml"), "{msg}");
    assert!(msg.contains("2.0.0") && msg.contains("3.0.0"), "{msg}");
}

#[test]
fn one_file_planned_twice_at_the_same_version_is_bumped_once() {
    let tmp = tempfile::tempdir().unwrap();
    two_packages_sharing_a_crate(tmp.path());
    plan_both(tmp.path(), "2.0.0", "2.0.0")
        .unwrap()
        .apply()
        .unwrap();
    assert_eq!(
        read(tmp.path(), "foo/Cargo.toml"),
        package_toml("foo", "2.0.0")
    );
    assert_eq!(
        lock_versions(&tmp.path().join("Cargo.lock")),
        pairs(&[("foo", "2.0.0"), ("other", "1.0.0"), ("foo", "1.0.0")])
    );
}

/// `path` spelled relative to the cwd.
fn relative_to_cwd(path: &Path) -> PathBuf {
    let cwd = std::env::current_dir().unwrap();
    let up: PathBuf = cwd.components().skip(1).map(|_| "..").collect();
    up.join(path.strip_prefix("/").unwrap())
}

#[test]
fn one_file_reached_by_two_spellings_is_one_file_in_the_plan() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    let err = BumpPlan::default()
        .bump(&resolve(&pixi).unwrap(), &ver("2.0.0"))
        .unwrap()
        .bump(&resolve(&relative_to_cwd(&pixi)).unwrap(), &ver("3.0.0"))
        .unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("2.0.0") && msg.contains("3.0.0"), "{msg}");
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
fn a_package_xml_with_a_byte_order_mark_keeps_it_and_gets_the_new_version() {
    let tmp = tempfile::tempdir().unwrap();
    let with_bom = format!("\u{feff}{PACKAGE_XML}");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "package.xml", &with_bom);
    bump(&tmp.path().join("pixi.toml"), "2.0.0").unwrap();
    assert_eq!(
        read(tmp.path(), "package.xml"),
        with_bom.replace("<version>1.0.0</version>", "<version>2.0.0</version>")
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
fn a_toml_version_keeps_its_quotes_and_trailing_comment() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    let manifest = |name: &str, version: &str| {
        format!("[package]\nname = \"{name}\"\nversion = '{version}'   # released\n")
    };
    let pyproject =
        |version: &str| format!("[project]\nname = \"pkg\"\nversion = '{version}'   # released\n");
    write(tmp.path(), "pixi.toml", &manifest("pkg", "1.0.0"));
    write(tmp.path(), "Cargo.toml", &manifest("foo", "1.0.0"));
    write(tmp.path(), "pyproject.toml", &pyproject("1.0.0"));

    bump(&pixi, "2.0.0").unwrap();
    assert_eq!(read(tmp.path(), "pixi.toml"), manifest("pkg", "2.0.0"));
    assert_eq!(read(tmp.path(), "Cargo.toml"), manifest("foo", "2.0.0"));
    assert_eq!(read(tmp.path(), "pyproject.toml"), pyproject("2.0.0"));
}

#[test]
fn a_prerelease_without_a_pep440_spelling_fails_the_plan() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "pyproject.toml", PYPROJECT);
    let err = bump(&tmp.path().join("pixi.toml"), "2.0.0-feat-x.2.5").unwrap_err();
    assert!(format!("{err:#}").contains("pyproject.toml"), "{err:#}");
    assert_eq!(read(tmp.path(), "pyproject.toml"), PYPROJECT);
    assert_eq!(read(tmp.path(), "pixi.toml"), pixi_toml(""));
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

const DYNAMIC_PYPROJECT: &str = "[project]\nname = \"pkg\"\ndynamic = [\"version\"]\n";

#[test]
fn a_pyproject_with_a_dynamic_version_is_skipped() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "pyproject.toml", DYNAMIC_PYPROJECT);
    assert_eq!(resolved_paths(&pixi), vec![pixi.clone()]);
}

#[test]
fn a_poetry_version_beside_a_dynamic_project_version_is_bumped() {
    let tmp = tempfile::tempdir().unwrap();
    let pyproject = format!("{DYNAMIC_PYPROJECT}\n[tool.poetry]\nversion = \"1.0.0\"\n");
    write(tmp.path(), "pixi.toml", &pixi_toml(""));
    write(tmp.path(), "pyproject.toml", &pyproject);
    bump(&tmp.path().join("pixi.toml"), "2.0.0").unwrap();
    assert_eq!(
        read(tmp.path(), "pyproject.toml"),
        pyproject.replace("1.0.0", "2.0.0")
    );
}

fn listing(paths: &[&str]) -> String {
    let quoted: Vec<String> = paths.iter().map(|p| format!("\"{p}\"")).collect();
    pixi_toml(&format!(
        "\n[tool.mise]\nversion-files = [{}]\n",
        quoted.join(", ")
    ))
}

const VIRTUAL_WORKSPACE: &str =
    "[workspace]\nmembers = [\"crates/lighthouse\"]\n\n[workspace.package]\nedition = \"2024\"\n";
const MEMBER_LOCK: &str =
    "version = 3\n\n[[package]]\nname = \"lighthouse\"\nversion = \"1.0.0\"\n";

#[test]
fn a_listed_member_of_a_virtual_workspace_bumps_with_its_lock() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    let manifest = format!(
        "{}\n[package.build.backend]\nname = \"pixi-build-rattler-build\"\nversion = \"*\"\n",
        listing(&["crates/lighthouse/Cargo.toml"])
    );
    write(tmp.path(), "pixi.toml", &manifest);
    write(tmp.path(), "Cargo.toml", VIRTUAL_WORKSPACE);
    write(tmp.path(), "Cargo.lock", MEMBER_LOCK);
    write(
        tmp.path(),
        "crates/lighthouse/Cargo.toml",
        &package_toml("lighthouse", "1.0.0"),
    );

    assert_eq!(
        resolved_paths(&pixi),
        vec![
            pixi.clone(),
            tmp.path().join("crates/lighthouse/Cargo.toml"),
            tmp.path().join("Cargo.lock")
        ]
    );
    bump(&pixi, "1.1.0").unwrap();
    assert_eq!(read(tmp.path(), "Cargo.toml"), VIRTUAL_WORKSPACE);
    assert_eq!(
        read(tmp.path(), "crates/lighthouse/Cargo.toml"),
        package_toml("lighthouse", "1.1.0")
    );
    assert_eq!(
        read(tmp.path(), "Cargo.lock"),
        MEMBER_LOCK.replace("1.0.0", "1.1.0")
    );
}

#[test]
fn listed_crates_sharing_a_lock_bump_both_entries() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(
        tmp.path(),
        "pixi.toml",
        &listing(&["foo/Cargo.toml", "other/Cargo.toml"]),
    );
    write(
        tmp.path(),
        "Cargo.toml",
        "[workspace]\nmembers = [\"foo\", \"other\"]\n",
    );
    write(tmp.path(), "Cargo.lock", LOCK);
    write(tmp.path(), "foo/Cargo.toml", &package_toml("foo", "1.0.0"));
    write(
        tmp.path(),
        "other/Cargo.toml",
        &package_toml("other", "1.0.0"),
    );

    bump(&pixi, "2.0.0").unwrap();
    assert_eq!(
        lock_versions(&tmp.path().join("Cargo.lock")),
        pairs(&[("foo", "2.0.0"), ("other", "2.0.0"), ("foo", "1.0.0")])
    );
}

#[test]
fn a_file_both_detected_and_listed_resolves_once() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    write(
        tmp.path(),
        "pixi.toml",
        &listing(&["./Cargo.toml", "package.xml"]),
    );
    write(tmp.path(), "Cargo.toml", &package_toml("foo", "1.0.0"));
    write(tmp.path(), "Cargo.lock", LOCK);
    write(tmp.path(), "package.xml", PACKAGE_XML);
    assert_eq!(
        resolved_paths(&pixi),
        vec![
            pixi.clone(),
            tmp.path().join("Cargo.toml"),
            tmp.path().join("Cargo.lock"),
            tmp.path().join("package.xml")
        ]
    );
}

#[test]
fn a_listed_path_resolves_against_the_package_dir() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pkg/pixi.toml");
    write(
        tmp.path(),
        "pkg/pixi.toml",
        &listing(&["../src/package.xml"]),
    );
    write(tmp.path(), "src/package.xml", PACKAGE_XML);
    assert_eq!(
        resolved_paths(&pixi),
        vec![pixi.clone(), tmp.path().join("src/package.xml")]
    );
}

#[test]
fn a_listed_file_of_unknown_kind_is_an_error_at_resolve() {
    for name in ["Cargo.lock", "version.txt"] {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "pixi.toml", &listing(&[name]));
        write(tmp.path(), name, "1.0.0\n");
        let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
        assert!(format!("{err:#}").contains(name), "{err:#}");
    }
}

#[test]
fn a_listed_pixi_toml_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    write(
        tmp.path(),
        "pkg/pixi.toml",
        &listing(&["../other/pixi.toml"]),
    );
    write(tmp.path(), "other/pixi.toml", &pixi_toml(""));
    let err = resolve(&tmp.path().join("pkg/pixi.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("../other/pixi.toml"), "{err:#}");
}

#[test]
fn a_listed_absolute_path_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    let package_xml = tmp.path().join("package.xml");
    write(
        tmp.path(),
        "pixi.toml",
        &listing(&[package_xml.to_str().unwrap()]),
    );
    write(tmp.path(), "package.xml", PACKAGE_XML);
    let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
    assert!(format!("{err:#}").contains("is absolute"), "{err:#}");
}

#[test]
fn a_listed_path_outside_the_repository_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "outside/package.xml", PACKAGE_XML);
    write(tmp.path(), "repo/.git/HEAD", "");
    write(
        tmp.path(),
        "repo/pkg/pixi.toml",
        &listing(&["../../outside/package.xml"]),
    );
    let err = resolve(&tmp.path().join("repo/pkg/pixi.toml")).unwrap_err();
    assert!(
        format!("{err:#}").contains("outside the repository"),
        "{err:#}"
    );
}

#[test]
fn a_listed_file_holding_no_version_is_an_error_saying_why() {
    for (name, body, why) in [
        (
            "pyproject.toml",
            "[tool.ruff]\nline-length = 100\n",
            "pyproject.toml sets no static [project].version",
        ),
        (
            "pyproject.toml",
            DYNAMIC_PYPROJECT,
            "pyproject.toml lists version in [project].dynamic",
        ),
        (
            "Cargo.toml",
            VIRTUAL_WORKSPACE,
            "Cargo.toml is a virtual workspace",
        ),
        (
            "setup.py",
            "setup(name=\"pkg\", version=VERSION)\n",
            "no version= with a string literal",
        ),
        (
            "package.xml",
            "<package format=\"3\"><name>pkg</name></package>\n",
            "no <version> in <package>",
        ),
    ] {
        let tmp = tempfile::tempdir().unwrap();
        write(tmp.path(), "pixi.toml", &listing(&[name]));
        write(tmp.path(), name, body);
        let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
        assert!(format!("{err:#}").contains(why), "{err:#}");
    }
}

#[test]
fn a_missing_listed_file_is_an_error() {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &listing(&["setup.py"]));
    let err = resolve(&tmp.path().join("pixi.toml")).unwrap_err();
    assert!(
        format!("{err:#}").contains("setup.py does not exist"),
        "{err:#}"
    );
}

fn bump_setup_py(setup_py: &str, version: &str) -> color_eyre::eyre::Result<String> {
    let tmp = tempfile::tempdir().unwrap();
    write(tmp.path(), "pixi.toml", &listing(&["setup.py"]));
    write(tmp.path(), "setup.py", setup_py);
    bump(&tmp.path().join("pixi.toml"), version)?;
    Ok(read(tmp.path(), "setup.py"))
}

#[test]
fn setup_py_version_literal_is_replaced_keeping_its_quotes() {
    let double = "from setuptools import setup\n\nsetup(\n    name=\"pkg\",\n    version=\"1.0.0\",\n    python_requires=\">=3.8\",\n)\n";
    assert_eq!(
        bump_setup_py(double, "2.0.0").unwrap(),
        double.replace("version=\"1.0.0\"", "version=\"2.0.0\"")
    );
    let single = "setup(name='pkg', version = '1.0.0')\n";
    assert_eq!(
        bump_setup_py(single, "2.0.0-beta.3").unwrap(),
        "setup(name='pkg', version = '2.0.0b3')\n"
    );
}

#[test]
fn setup_py_version_lookalikes_are_left_alone() {
    for lookalike in [
        "# version = \"0.1\"\n",
        "self.version = '0.1'\n",
        "config.version='0.1'\n",
        "help = \"pass version='0.1' to pin\"\n",
        "doc = \"\"\"\nversion = \"0.1\"\n\"\"\"\n",
        "D = 'abc \\\nversion=\"9\" def'\n",
        "D = \"abc \\\nversion='9' def\"\n",
    ] {
        let setup_py = format!("{lookalike}setup(name=\"pkg\", version=\"1.0.0\")\n");
        assert_eq!(
            bump_setup_py(&setup_py, "2.0.0").unwrap(),
            setup_py.replace("version=\"1.0.0\"", "version=\"2.0.0\""),
            "{lookalike:?}"
        );
    }
}

#[test]
fn setup_py_with_a_triple_quoted_version_fails_the_plan() {
    let err =
        bump_setup_py("setup(name=\"pkg\", version=\"\"\"1.0.0\"\"\")\n", "2.0.0").unwrap_err();
    assert!(format!("{err:#}").contains("triple-quoted"), "{err:#}");
}

#[test]
fn setup_py_without_a_version_literal_fails_the_plan() {
    let err = bump_setup_py("setup(name=\"pkg\", version=VERSION)\n", "2.0.0").unwrap_err();
    assert!(format!("{err:#}").contains("setup.py"), "{err:#}");
}

#[test]
fn setup_py_with_two_version_literals_leaves_every_file_untouched() {
    let tmp = tempfile::tempdir().unwrap();
    let manifest = listing(&["setup.py"]);
    let setup_py = "version = \"1.0.0\"\nsetup(name=\"pkg\", version=\"1.0.0\")\n";
    write(tmp.path(), "pixi.toml", &manifest);
    write(tmp.path(), "setup.py", setup_py);

    let err = bump(&tmp.path().join("pixi.toml"), "2.0.0").unwrap_err();
    assert!(format!("{err:#}").contains("setup.py"), "{err:#}");
    assert_eq!(read(tmp.path(), "pixi.toml"), manifest);
    assert_eq!(read(tmp.path(), "setup.py"), setup_py);
}
