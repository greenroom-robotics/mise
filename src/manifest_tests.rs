use super::*;
use crate::types::{LocalChannel, PackageName, SiblingPinStyle, Version};

fn pn(s: &str) -> PackageName {
    PackageName::new(s).unwrap()
}

fn ver(s: &str) -> Version {
    Version::parse(s).unwrap()
}
use std::fs;
use tempfile::TempDir;

fn make_pkg(root: &Path, name: &str) {
    let pkg = root.join(name);
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        format!(
            "[workspace]\nname = \"{name}\"\n[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n"
        ),
    )
    .unwrap();
}

/// A dev-environment manifest: workspace, no `[package]`.
fn make_workspace_only(root: &Path, name: &str) {
    let pkg = root.join(name);
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        format!("[workspace]\nname = \"{name}\"\n[tasks]\nbuild = \"colcon build\"\n"),
    )
    .unwrap();
}

fn manifest_paths(pkgs: &[Package]) -> Vec<PathBuf> {
    pkgs.iter().map(|p| p.manifest_path.clone()).collect()
}

// ---------------------------------------------------------------------------
// Read view
// ---------------------------------------------------------------------------

#[test]
fn reads_name_and_version() {
    let tmp = TempDir::new().unwrap();
    let p = tmp.path().join("pixi.toml");
    fs::write(
        &p,
        "[workspace]\nname = \"foo\"\n[package]\nname = \"foo\"\nversion = \"1.2.3\"\n",
    )
    .unwrap();
    let pkg = Package::read(&p).unwrap();
    assert_eq!(
        pkg.identity(),
        PackageIdentity {
            name: pn("foo"),
            version: ver("1.2.3")
        }
    );
    assert_eq!(pkg.dir, tmp.path());
}

#[test]
fn errors_when_package_section_missing() {
    let tmp = TempDir::new().unwrap();
    let p = tmp.path().join("pixi.toml");
    fs::write(&p, "[workspace]\nname = \"foo\"\n").unwrap();
    let err = Package::read(&p).unwrap_err();
    assert!(err.to_string().contains("no [package] section"));
}

#[test]
fn workspace_only_manifest_parses_as_its_own_variant() {
    assert!(matches!(
        Manifest::parse("[workspace]\nname = \"foo\"\n").unwrap(),
        Manifest::WorkspaceOnly
    ));
}

// Identity is mandatory: a [package] table missing either key is not a
// package this tool can release, and saying so at the manifest is what makes
// `identity()` infallible everywhere downstream.
#[test]
fn package_without_a_name_is_rejected_at_parse() {
    let err = PackageManifest::parse("[package]\nversion = \"1.0.0\"\n").unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("[package]"), "got: {msg}");
    assert!(msg.contains("missing field `name`"), "got: {msg}");
}

#[test]
fn package_without_a_version_is_rejected_at_parse() {
    let err = PackageManifest::parse("[package]\nname = \"foo\"\n").unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("[package]"), "got: {msg}");
    assert!(msg.contains("missing field `version`"), "got: {msg}");
}

// ...and the file is named, so the report points at the manifest to fix.
#[test]
fn reading_a_manifest_with_no_package_name_names_the_file() {
    let tmp = TempDir::new().unwrap();
    let p = tmp.path().join("pixi.toml");
    fs::write(&p, "[package]\nversion = \"1.0.0\"\n").unwrap();
    let msg = format!("{:#}", Package::read(&p).unwrap_err());
    assert!(msg.contains(&p.display().to_string()), "got: {msg}");
    assert!(msg.contains("name"), "got: {msg}");
}

#[test]
fn parses_minimal() {
    let p = PackageManifest::parse("[package]\nname = \"foo\"\nversion = \"1.2.3\"\n").unwrap();
    assert_eq!(*p.name(), pn("foo"));
    assert_eq!(*p.version(), ver("1.2.3"));
}

#[test]
fn ignores_unknown_keys() {
    PackageManifest::parse(
        "[package]\nname = \"foo\"\nversion = \"1.0.0\"\n\
         [tasks]\nci = \"test\"\n[dependencies]\nsomething = \"1\"\n",
    )
    .unwrap();
}

#[test]
fn deps_are_collected_from_every_dep_table() {
    let m = PackageManifest::parse(
        "[dependencies]\nnode = { path = \".\" }\n\
         [package]\nname=\"node\"\nversion=\"1\"\n\
         [package.run-dependencies]\nlib = { path = \"../lib\" }\n\
         [package.host-dependencies]\nmsgs = { path = \"../msgs\" }\n\
         [package.build-dependencies]\ngen = \"==1.2.3\"\n\
         [package.extra-dependencies.test]\nbin = { path = \"../bin\" }\n\
         [package.extra-dependencies.docs]\nsphinx = \"*\"\n",
    )
    .unwrap();
    let names: Vec<&str> = m.deps().iter().map(|d| d.name.as_str()).collect();
    assert_eq!(names, vec!["node", "lib", "msgs", "gen", "sphinx", "bin"]);
}

// conda-forge really ships these, and conda virtual packages surface with a
// double underscore. A manifest that copies a solved environment's deps in
// must parse, not vanish from discovery behind a warning.
#[test]
fn dep_keys_may_be_underscore_prefixed_conda_packages() {
    let m = PackageManifest::parse(
        "[package]\nname=\"node\"\nversion=\"1\"\n\
         [package.run-dependencies]\n\
         _libgcc_mutex = \"*\"\n_openmp_mutex = \"*\"\n\
         _sysroot_linux-64_curr_repodata_hack = \"*\"\n__cuda = \">=12\"\n",
    )
    .unwrap();
    let names: Vec<&str> = m.deps().iter().map(|d| d.name.as_str()).collect();
    assert_eq!(
        names,
        vec![
            "__cuda",
            "_libgcc_mutex",
            "_openmp_mutex",
            "_sysroot_linux-64_curr_repodata_hack",
        ]
    );
}

#[test]
fn deps_inside_if_tables_are_read_as_deps() {
    let m = PackageManifest::parse(
        "[package]\nname=\"node\"\nversion=\"1\"\n\
         [package.host-dependencies]\ngstreamer = \"*\"\n\
         [package.host-dependencies.\"if(host_platform == 'linux-64')\"]\n\
         cuda-cudart-dev = \"*\"\n\
         [package.extra-dependencies.test]\nros-dev-tools-meta = \"*\"\n\
         [package.extra-dependencies.test.\"if(host_platform == 'linux-64')\"]\n\
         cuda-cudart-dev = \"*\"\nlib = { path = \"../lib\" }\n",
    )
    .unwrap();
    let mut names: Vec<&str> = m.deps().iter().map(|d| d.name.as_str()).collect();
    names.sort_unstable();
    assert_eq!(
        names,
        vec![
            "cuda-cudart-dev",
            "cuda-cudart-dev",
            "gstreamer",
            "lib",
            "ros-dev-tools-meta"
        ]
    );
    assert_eq!(
        m.path_dep_rel_paths(Path::new("pkgs/node")),
        vec!["../lib".to_string()]
    );
}

#[test]
fn nested_if_tables_are_rejected() {
    let err = PackageManifest::parse(
        "[package]\nname=\"node\"\nversion=\"1\"\n\
         [package.host-dependencies.\"if(unix)\".\"if(linux)\"]\nx = \"*\"\n",
    )
    .unwrap_err();
    assert!(format!("{err:#}").contains("nested condition"), "{err:#}");
}

#[test]
fn a_non_if_non_package_key_is_still_rejected() {
    assert!(PackageManifest::parse(
        "[package]\nname=\"node\"\nversion=\"1\"\n[package.host-dependencies]\n\"if(unix\" = \"*\"\n",
    )
    .is_err());
}

#[test]
fn path_dep_rel_paths_excludes_self_idiom() {
    let t = PackageManifest::parse(
        "[dependencies]\nnode = { path = \".\" }\n\
         [package]\nname=\"node\"\nversion=\"1\"\n\
         [package.run-dependencies]\nlib = { path = \"../lib\" }\nros-kilted-rclpy = \"*\"\n\
         [package.host-dependencies]\nmsgs = { path = \"../msgs\" }\n",
    )
    .unwrap();
    let mut got = t.path_dep_rel_paths(Path::new("packages/node"));
    got.sort();
    assert_eq!(got, vec!["../lib".to_string(), "../msgs".to_string()]);
}

// ---------------------------------------------------------------------------
// Discovery
// ---------------------------------------------------------------------------

#[test]
fn discovers_all_packages_when_no_filter() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_pkg(tmp.path(), "beta");
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 2);
    assert!(result[0].ends_with("alpha/pixi.toml"));
    assert!(result[1].ends_with("beta/pixi.toml"));
}

#[test]
fn discovery_parses_each_manifest_once_into_a_package() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkgs = discover(tmp.path(), None).unwrap();
    let alpha = &pkgs[0];
    assert_eq!(alpha.identity().name, pn("alpha"));
    assert_eq!(alpha.identity().version, ver("1.0.0"));
    assert_eq!(alpha.dir, tmp.path().join("alpha"));
    assert_eq!(alpha.manifest_path, tmp.path().join("alpha/pixi.toml"));
}

#[test]
fn discover_with_filter_returns_single_package() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_pkg(tmp.path(), "beta");
    let result = manifest_paths(&discover(tmp.path(), Some(&pn("alpha"))).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn discover_filter_unknown_package_errors() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let err = discover(tmp.path(), Some(&pn("ghost"))).unwrap_err();
    assert!(err.to_string().contains("ghost"));
}

#[test]
fn discover_returns_root_package_when_pixi_declares_package() {
    let tmp = TempDir::new().unwrap();
    fs::write(
        tmp.path().join("pixi.toml"),
        "[workspace]\nname = \"mise\"\n[package]\nname = \"mise\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    let result = discover(tmp.path(), None).unwrap();
    assert_eq!(result.len(), 1);
    assert!(result[0].manifest_path.ends_with("pixi.toml"));
    // Filter matching the root package name also returns it.
    let filtered = discover(tmp.path(), Some(&pn("mise"))).unwrap();
    assert_eq!(filtered.len(), 1);
}

#[test]
fn discover_falls_through_when_root_pixi_is_workspace_only() {
    // A workspace-only root pixi.toml must NOT shadow real subdir packages.
    let tmp = TempDir::new().unwrap();
    fs::write(tmp.path().join("pixi.toml"), "[workspace]\nname = \"ws\"\n").unwrap();
    make_pkg(tmp.path(), "alpha");
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn discover_skips_workspace_only_manifest() {
    // A workspace-only dev env must not break the whole repo's release.
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_workspace_only(tmp.path(), "deepstream_extensions");
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn discover_filter_on_workspace_only_manifest_errors() {
    let tmp = TempDir::new().unwrap();
    make_workspace_only(tmp.path(), "devenv");
    let err = discover(tmp.path(), Some(&pn("devenv"))).unwrap_err();
    assert!(err.to_string().contains("no [package] section"));
}

#[test]
fn a_syntactically_broken_sibling_does_not_hide_its_neighbours() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "[workspace\nname = ").unwrap();
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn a_sibling_with_an_invalid_dependency_key_does_not_hide_its_neighbours() {
    // Valid TOML with a readable identity, but the manifest is rejected
    // elsewhere. alpha's release never reads broken/, so a mistake there must
    // not make alpha undiscoverable.
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        "[package]\nname = \"broken\"\nversion = \"1.0.0\"\n\
         [dependencies]\n\"bad key\" = \"*\"\n",
    )
    .unwrap();
    // The manifest really is rejected...
    assert!(Manifest::read(&pkg.join("pixi.toml")).is_err());
    // ...and discovery survives it.
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn a_sibling_whose_package_key_is_not_a_table_does_not_hide_its_neighbours() {
    // A `package` that is a scalar rather than a table is a malformed manifest
    // — a stray line or a `[[package]]` typo — not a package that names itself
    // unreadably. It must stay a tolerated skip, or one broken file aborts
    // discovery for every sibling beside it.
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "package = \"oops\"\n").unwrap();

    assert!(Manifest::read(&pkg.join("pixi.toml")).is_err());
    let result = manifest_paths(&discover(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("alpha/pixi.toml"));
}

#[test]
fn a_sibling_with_no_package_name_is_fatal_to_the_sweep() {
    // The other side of the line: a real `[package]` table that fails to name
    // itself IS a package, so warn-and-skip would silently drop it from a
    // release. It has to be loud.
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkg = tmp.path().join("nameless");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "[package]\nversion = \"1.0.0\"\n").unwrap();

    let err = discover(tmp.path(), None).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("nameless"), "got: {msg}");
}

// A short conda version is legal in pixi.toml. It must not take the package
// out of a release run, and writing the manifest back must not rewrite it.
#[test]
fn a_two_component_version_is_a_package_and_keeps_its_spelling() {
    let tmp = TempDir::new().unwrap();
    let pkg = tmp.path().join("shortver");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        "[package]\nname = \"shortver\"\nversion = \"1.0\"\n",
    )
    .unwrap();
    let found = discover(tmp.path(), None).unwrap();
    assert_eq!(found.len(), 1);
    assert_eq!(found[0].identity().version.to_string(), "1.0");
}

// The opposite of the tolerant sweep: a version we genuinely cannot read
// belongs to a package that exists, so skipping it would drop it from the run
// without failing the run.
#[test]
fn a_sibling_whose_version_is_unreadable_fails_the_sweep_loudly() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    let pkg = tmp.path().join("epoch");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        "[package]\nname = \"epoch\"\nversion = \"1!1.0.0\"\n",
    )
    .unwrap();
    let err = discover(tmp.path(), None).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("cannot identify"), "got: {msg}");
    assert!(msg.contains("epoch"), "got: {msg}");
}

fn make_pkg_with_mise_table(root: &Path, name: &str, mise_table: &str) {
    let pkg = root.join(name);
    fs::create_dir_all(&pkg).unwrap();
    fs::write(
        pkg.join("pixi.toml"),
        format!("[package]\nname = \"{name}\"\nversion = \"1.0.0\"\n\n[tool.mise]\n{mise_table}"),
    )
    .unwrap();
}

#[test]
fn a_sibling_with_a_malformed_mise_table_is_fatal_to_the_sweep() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_pkg_with_mise_table(tmp.path(), "listed", "version-files = \"Cargo.toml\"\n");
    let msg = format!("{:#}", discover(tmp.path(), None).unwrap_err());
    assert!(msg.contains("listed"), "got: {msg}");
    assert!(msg.contains("[tool.mise]"), "got: {msg}");
}

#[test]
fn a_misspelled_mise_key_is_fatal_to_the_sweep() {
    for key in ["version_files", "version-file"] {
        let tmp = TempDir::new().unwrap();
        make_pkg(tmp.path(), "alpha");
        make_pkg_with_mise_table(tmp.path(), "listed", &format!("{key} = [\"Cargo.toml\"]\n"));
        let msg = format!("{:#}", discover(tmp.path(), None).unwrap_err());
        assert!(msg.contains(key), "got: {msg}");
    }
}

#[test]
fn another_tools_table_is_not_read() {
    let manifest = PackageManifest::parse(
        "[package]\nname = \"x\"\nversion = \"1.0.0\"\n\n[tool.other]\nversion_files = 1\n",
    )
    .unwrap();
    assert_eq!(manifest.listed_version_files().len(), 0);
}

#[test]
fn discover_with_a_filter_still_reports_a_malformed_manifest() {
    // An explicit request is answered or refused — never silently empty.
    let tmp = TempDir::new().unwrap();
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "[workspace\nname = ").unwrap();
    let err = discover(tmp.path(), Some(&pn("broken"))).unwrap_err();
    assert!(format!("{err:#}").contains("parsing"));
}

#[test]
fn discover_skips_directories_without_pixi_toml() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    fs::create_dir_all(tmp.path().join("not-a-package")).unwrap();
    let result = discover(tmp.path(), None).unwrap();
    assert_eq!(result.len(), 1);
}

// ---------------------------------------------------------------------------
// discover_test_targets — unlike discover(), includes workspace-only
// manifests, since `mise ci test` runs pixi against any pixi manifest.
// ---------------------------------------------------------------------------

fn test_target_paths(targets: &[TestTarget]) -> Vec<PathBuf> {
    targets
        .iter()
        .map(|t| t.manifest_path().to_path_buf())
        .collect()
}

#[test]
fn discover_test_targets_includes_workspace_only_manifests() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_workspace_only(tmp.path(), "robot_variant");
    let result = test_target_paths(&discover_test_targets(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 2);
    assert!(result.iter().any(|p| p.ends_with("alpha/pixi.toml")));
    assert!(
        result
            .iter()
            .any(|p| p.ends_with("robot_variant/pixi.toml"))
    );
}

#[test]
fn discover_test_targets_filter_returns_workspace_only_manifest() {
    let tmp = TempDir::new().unwrap();
    make_workspace_only(tmp.path(), "robot_variant");
    let result = discover_test_targets(tmp.path(), Some(&pn("robot_variant"))).unwrap();
    assert_eq!(result.len(), 1);
    assert!(
        result[0]
            .manifest_path()
            .ends_with("robot_variant/pixi.toml")
    );
    assert_eq!(result[0].dir(), tmp.path().join("robot_variant"));
}

#[test]
fn discover_test_targets_filter_unknown_name_errors() {
    let tmp = TempDir::new().unwrap();
    make_workspace_only(tmp.path(), "robot_variant");
    let err = discover_test_targets(tmp.path(), Some(&pn("ghost"))).unwrap_err();
    assert!(err.to_string().contains("ghost"));
}

#[test]
fn discover_test_targets_filter_still_reports_a_malformed_manifest() {
    let tmp = TempDir::new().unwrap();
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "[workspace\nname = ").unwrap();
    let err = discover_test_targets(tmp.path(), Some(&pn("broken"))).unwrap_err();
    assert!(format!("{err:#}").contains("parsing"));
}

#[test]
fn discover_test_targets_fails_on_a_malformed_mise_table() {
    let tmp = TempDir::new().unwrap();
    make_pkg(tmp.path(), "alpha");
    make_pkg_with_mise_table(tmp.path(), "listed", "version-files = \"Cargo.toml\"\n");
    let msg = format!("{:#}", discover_test_targets(tmp.path(), None).unwrap_err());
    assert!(msg.contains("listed"), "got: {msg}");
    assert!(msg.contains("[tool.mise]"), "got: {msg}");
}

#[test]
fn discover_test_targets_skips_broken_manifest_without_filter() {
    let tmp = TempDir::new().unwrap();
    make_workspace_only(tmp.path(), "ok");
    let pkg = tmp.path().join("broken");
    fs::create_dir_all(&pkg).unwrap();
    fs::write(pkg.join("pixi.toml"), "[workspace\nname = ").unwrap();
    let result = test_target_paths(&discover_test_targets(tmp.path(), None).unwrap());
    assert_eq!(result.len(), 1);
    assert!(result[0].ends_with("ok/pixi.toml"));
}

// ---------------------------------------------------------------------------
// Edit view
// ---------------------------------------------------------------------------

#[test]
fn set_package_version_bumps_version_in_package_table() {
    let before = r#"[workspace]
name = "foo"
[package]
name = "foo"
version = "1.0.0"
description = "Test"
"#;
    let after = set_package_version(before, &ver("1.2.3")).unwrap();
    assert!(after.contains(r#"version = "1.2.3""#));
    assert!(!after.contains(r#"version = "1.0.0""#));
    assert!(after.contains(r#"description = "Test""#));
    assert!(after.contains(r#"name = "foo""#));
}

#[test]
fn set_package_version_does_not_touch_workspace_version() {
    let before = "[workspace]\nname = \"foo\"\nversion = \"0.0.0\"\n\
                  [package]\nname = \"foo\"\nversion = \"1.0.0\"\n";
    let after = set_package_version(before, &ver("1.2.3")).unwrap();
    let parsed: toml_edit::DocumentMut = after.parse().unwrap();
    assert_eq!(parsed["workspace"]["version"].as_str(), Some("0.0.0"));
    assert_eq!(parsed["package"]["version"].as_str(), Some("1.2.3"));
}

#[test]
fn set_package_version_errors_when_no_package_table() {
    let err = set_package_version("[workspace]\nname = \"foo\"\n", &ver("1.2.3")).unwrap_err();
    assert!(err.to_string().contains("[package]"));
}

#[test]
fn set_package_version_errors_when_no_version_key() {
    let err = set_package_version("[package]\nname = \"foo\"\n", &ver("1.2.3")).unwrap_err();
    assert!(err.to_string().contains("version"));
}

#[test]
fn set_package_version_preserves_comments_within_package_table() {
    let before = r#"[package]
name = "foo"
# Bump deliberately — this comment must survive
version = "1.0.0"
description = "Test"
"#;
    let after = set_package_version(before, &ver("1.2.3")).unwrap();
    assert!(after.contains("# Bump deliberately"));
    assert!(after.contains(r#"version = "1.2.3""#));
}

#[test]
fn set_package_version_keeps_the_quotes_and_comment_of_the_version() {
    for quoted in [r#""1.0.0""#, "'1.0.0'", r#""""1.0.0""""#, "'''1.0.0'''"] {
        let before = format!("[package]\nname = \"foo\"\nversion = {quoted}  # released\n");
        let after = set_package_version(&before, &ver("1.2.3")).unwrap();
        assert_eq!(after, before.replace("1.0.0", "1.2.3"));
    }
}

#[test]
fn set_package_version_bumps_only_the_package_version_in_cargo_toml() {
    let before = r#"[package]
name = "mise"
version = "1.0.0"
edition = "2021"

[dependencies]
anyhow = "1.0.0"
"#;
    let after = set_package_version(before, &ver("2.3.4")).unwrap();
    let doc: toml_edit::DocumentMut = after.parse().unwrap();
    assert_eq!(doc["package"]["version"].as_str(), Some("2.3.4"));
    assert_eq!(doc["dependencies"]["anyhow"].as_str(), Some("1.0.0"));
}

#[test]
fn range_pin_derives_major_cap() {
    assert_eq!(ver("2.5.0").range_pin(), ">=2.5.0,<3");
    assert_eq!(ver("1.24.0-alpha.2").range_pin(), ">=1.24.0-alpha.2,<2");
    assert_eq!(ver("0.3.1").range_pin(), ">=0.3.1,<1");
}

fn channels_of(path: &Path) -> Vec<String> {
    let doc: toml::Value = toml::from_str(&fs::read_to_string(path).unwrap()).unwrap();
    doc["workspace"]["channels"]
        .as_array()
        .unwrap()
        .iter()
        .map(|v| v.as_str().unwrap().to_string())
        .collect()
}

#[test]
fn prepend_channels_front_inserts_and_skips_listed_ones() {
    let tmp = TempDir::new().unwrap();
    let path = tmp.path().join("pixi.toml");
    fs::write(
        &path,
        "[workspace]\nname = \"x\"\nchannels = [\"https://prefix.dev/conda-forge\"]\n\
         [package]\nname = \"x\"\nversion = \"1.0.0\"\n",
    )
    .unwrap();
    let out = LocalChannel::fresh(&tmp.path().join("out")).unwrap();
    let local = LocalChannel::fresh(&tmp.path().join("local-deps")).unwrap();
    prepend_channels(&path, &[out.url().clone(), local.url().clone()]).unwrap();
    prepend_channels(&path, std::slice::from_ref(local.url())).unwrap();
    assert_eq!(
        channels_of(&path),
        vec![
            out.to_string(),
            local.to_string(),
            "https://prefix.dev/conda-forge".to_string()
        ]
    );
    assert!(lists_channel(&path, &local).unwrap());
}

fn write_checkout_pkg(root: &Path, name: &str, extra: &str) -> PathBuf {
    let dir = root.join("packages").join(name);
    fs::create_dir_all(&dir).unwrap();
    let p = dir.join("pixi.toml");
    fs::write(
        &p,
        format!(
            "[workspace]\nname = \"{name}\"\nchannels = [\"https://prefix.dev/conda-forge\"]\n\
             [dependencies]\n{name} = {{ path = \".\" }}\n\
             [package]\nname = \"{name}\"\nversion = \"2.5.0\"\n{extra}"
        ),
    )
    .unwrap();
    p
}

#[test]
fn resolve_path_deps_rewrites_to_sibling_manifest_version() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "lib", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\nlib = { path = \"../lib\" }\nros-kilted-rclpy = \"*\"\n",
    );
    let resolved = resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].name, pn("lib"));
    assert_eq!(resolved[0].version, ver("2.5.0"));

    let text = fs::read_to_string(&consumer).unwrap();
    assert!(text.contains("lib = \">=2.5.0,<3\""), "rewritten: {text}");
    assert!(
        text.contains("node = { path = \".\" }"),
        "self idiom untouched: {text}"
    );
    assert!(
        text.contains("ros-kilted-rclpy = \"*\""),
        "externals untouched: {text}"
    );
}

#[test]
fn resolve_path_deps_uses_dep_key_not_sibling_package_name() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "lib", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\nros-kilted-lib = { path = \"../lib\" }\n",
    );
    let resolved = resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].name, pn("ros-kilted-lib"));
    assert_eq!(resolved[0].version, ver("2.5.0"));

    let text = fs::read_to_string(&consumer).unwrap();
    assert!(
        text.contains("ros-kilted-lib = \">=2.5.0,<3\""),
        "rewritten under the dep key: {text}"
    );
}

#[test]
fn resolve_path_deps_errors_clearly_when_sibling_has_no_version() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let dir = root.join("packages").join("lib");
    fs::create_dir_all(&dir).unwrap();
    fs::write(
        dir.join("pixi.toml"),
        "[workspace]\nname = \"lib\"\nchannels = [\"https://prefix.dev/conda-forge\"]\n\
         [dependencies]\nlib = { path = \".\" }\n\
         [package]\nname = \"lib\"\n",
    )
    .unwrap();
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\nlib = { path = \"../lib\" }\n",
    );
    let err = resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap_err();
    let msg = format!("{err:#}");
    assert!(msg.contains("path dep lib"), "got: {msg}");
    assert!(msg.contains("missing field `version`"), "got: {msg}");
}

#[test]
fn resolve_path_deps_exact_style_writes_lockstep_pins() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "lib", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\nlib = { path = \"../lib\" }\n",
    );
    let resolved = resolve_path_deps(&consumer, SiblingPinStyle::Exact).unwrap();
    assert_eq!(resolved[0].version, ver("2.5.0"));

    let text = fs::read_to_string(&consumer).unwrap();
    assert!(text.contains("lib = \"==2.5.0\""), "rewritten: {text}");
    assert!(
        text.contains("node = { path = \".\" }"),
        "self idiom untouched: {text}"
    );
}

#[test]
fn resolve_path_deps_keeps_other_keys_of_a_path_dep() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "lib", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\n\
         lib = { path = \"../lib\", extras = [\"test\"] }\n\
         other = { version = \">=1\", channel = \"x\" }\n",
    );
    resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap();

    let text = fs::read_to_string(&consumer).unwrap();
    assert!(
        text.contains("lib = { extras = [\"test\"], version = \">=2.5.0,<3\" }"),
        "rewritten: {text}"
    );
    let doc: toml::Value = toml::from_str(&text).unwrap();
    let deps = &doc["package"]["run-dependencies"];
    assert_eq!(
        deps["lib"],
        toml::toml! { extras = ["test"] version = ">=2.5.0,<3" }.into()
    );
    assert_eq!(
        deps["other"],
        toml::toml! { version = ">=1" channel = "x" }.into()
    );
}

#[test]
fn resolve_path_deps_rewrites_path_deps_inside_extras() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "bin", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.extra-dependencies.test]\nbin = { path = \"../bin/\" }\n",
    );
    let resolved = resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap();
    assert_eq!(resolved.len(), 1);
    assert_eq!(resolved[0].name.as_str(), "bin");

    let doc: toml::Value = toml::from_str(&fs::read_to_string(&consumer).unwrap()).unwrap();
    assert_eq!(
        doc["package"]["extra-dependencies"]["test"]["bin"].as_str(),
        Some(">=2.5.0,<3")
    );
}

#[test]
fn resolve_path_deps_rewrites_path_deps_inside_if_tables() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    write_checkout_pkg(root, "bin", "");
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.host-dependencies.\"if(unix)\"]\nbin = { path = \"../bin\" }\n\
         [package.extra-dependencies.test.\"if(unix)\"]\nbin = { path = \"../bin\" }\n",
    );
    let resolved = resolve_path_deps(&consumer, SiblingPinStyle::Range).unwrap();
    assert_eq!(resolved.len(), 2);

    let doc: toml::Value = toml::from_str(&fs::read_to_string(&consumer).unwrap()).unwrap();
    let pkg = &doc["package"];
    assert_eq!(
        pkg["host-dependencies"]["if(unix)"]["bin"].as_str(),
        Some(">=2.5.0,<3")
    );
    assert_eq!(
        pkg["extra-dependencies"]["test"]["if(unix)"]["bin"].as_str(),
        Some(">=2.5.0,<3")
    );
}

#[test]
fn resolve_path_deps_treats_every_spelling_of_self_as_self() {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    let consumer = write_checkout_pkg(
        root,
        "node",
        "[package.run-dependencies]\n\
         a = { path = \"./\" }\n\
         b = { path = \"../node\" }\n\
         c = { path = \"../../packages/node\" }\n",
    );
    let before = fs::read_to_string(&consumer).unwrap();
    assert!(
        resolve_path_deps(&consumer, SiblingPinStyle::Range)
            .unwrap()
            .is_empty()
    );
    assert_eq!(fs::read_to_string(&consumer).unwrap(), before);
}

#[test]
fn is_self_path_resolves_a_root_package_named_by_its_parent() {
    let cwd = std::env::current_dir().unwrap();
    let name = cwd.file_name().unwrap().to_str().unwrap();
    assert!(is_self_path(Path::new(""), &format!("../{name}")));
    assert!(is_self_path(Path::new(""), "."));
    assert!(!is_self_path(Path::new(""), "../elsewhere-not-this-dir"));
}

fn crate_source(build: &str) -> CrateSource {
    let text = format!("[package]\nname = \"tool\"\nversion = \"1.0.0\"\n{build}");
    PackageManifest::parse(&text)
        .unwrap()
        .crate_source()
        .clone()
}

#[test]
fn crate_source_defaults_to_package_dir() {
    assert_eq!(crate_source(""), CrateSource::PackageDir);
    assert_eq!(
        crate_source("[package.build]\nbackend = { name = \"pixi-build-rust\" }\n"),
        CrateSource::PackageDir
    );
}

#[test]
fn crate_source_reads_local_path() {
    assert_eq!(
        crate_source("[package.build]\nsource.path = \"tool-cli\"\n"),
        CrateSource::Subpath(PathBuf::from("tool-cli"))
    );
}

#[test]
fn crate_source_non_local_when_source_has_no_path() {
    assert_eq!(
        crate_source("[package.build]\nsource.git = \"https://example.com/tool\"\n"),
        CrateSource::NonLocal
    );
}

#[test]
fn package_crate_dir_joins_source_path() {
    let tmp = tempfile::tempdir().unwrap();
    let pixi = tmp.path().join("pixi.toml");
    let write = |build: &str| {
        std::fs::write(
            &pixi,
            format!("[package]\nname = \"tool\"\nversion = \"1.0.0\"\n{build}"),
        )
        .unwrap();
        Package::read(&pixi).unwrap().crate_dir()
    };
    assert_eq!(write(""), Some(tmp.path().to_path_buf()));
    assert_eq!(
        write("[package.build]\nsource.path = \"tool-cli\"\n"),
        Some(tmp.path().join("tool-cli"))
    );
    assert_eq!(
        write("[package.build]\nsource.git = \"https://example.com/tool\"\n"),
        None
    );
}
