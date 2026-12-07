use super::*;
use crate::consts::{PIXI_NATIVE_PACKAGES_YAML, ROSDISTRO_RECIPES_YAML};
use crate::types::PackageName;
use std::fmt::Write as _;
use std::fs;
use std::process::Command;
use tempfile::TempDir;

#[test]
fn latest_tagged_version_picks_semver_max_for_package() {
    let tags = vec![
        "geolocation@1.9.0".into(),
        "geolocation@1.21.0".into(),
        "geolocation@1.10.3".into(),
        "geolocation_node@9.9.9".into(),     // other package, ignored
        "geolocation@1.21.0-alpha.2".into(), // prerelease loses to release
    ];
    assert_eq!(
        latest_tagged_version(&tags, &PackageName::new("geolocation").unwrap()),
        Some("1.21.0")
    );
    assert_eq!(
        latest_tagged_version(&tags, &PackageName::new("nope").unwrap()),
        None
    );
}

// Prerelease identifiers that look numeric order numerically, so `alpha.10`
// is newer than `alpha.2`. Lexicographic string ordering gets this backwards.
#[test]
fn latest_tagged_version_orders_numeric_prereleases_numerically() {
    let tags = vec![
        "geolocation@1.0.0-alpha.2".into(),
        "geolocation@1.0.0-alpha.10".into(),
    ];
    assert_eq!(
        latest_tagged_version(&tags, &PackageName::new("geolocation").unwrap()),
        Some("1.0.0-alpha.10")
    );
}

fn git(dir: &Path, args: &[&str]) {
    let st = Command::new("git")
        .args(args)
        .current_dir(dir)
        .env("GIT_AUTHOR_NAME", "t")
        .env("GIT_AUTHOR_EMAIL", "t@t")
        .env("GIT_COMMITTER_NAME", "t")
        .env("GIT_COMMITTER_EMAIL", "t@t")
        .status()
        .unwrap();
    assert!(st.success(), "git {args:?} failed");
}

const DEP_MANIFEST: &str = r#"[workspace]
channels = ["conda-forge"]
platforms = ["linux-64"]
requires-pixi = ">=0.40"
preview = ["pixi-build"]

[package]
name = "dep"
version = "1.0.0"
description = "a sibling"

[package.build]
backend = { name = "pixi-build-python", version = "*" }

[package.build.config]
build-number = 0

[package.host-dependencies]
python = "*"

[package.run-dependencies]
numpy = "*"

[package.target.linux-64.run-dependencies]
libfoo = "*"

[tasks]
test = "pytest"

[feature.test.dependencies]
pytest = "*"

[environments]
test = ["test"]
"#;

fn consumer_manifest(siblings: &[&str]) -> String {
    let mut manifest = String::from(
        "[package]\nname = \"consumer\"\nversion = \"1.0.0\"\n\n[package.run-dependencies]\n",
    );
    for name in siblings {
        writeln!(manifest, "{name} = {{ path = \"../{name}\" }}").unwrap();
    }
    manifest
}

/// A repo with packages/dep, tagged dep@1.0.0, and packages/consumer, which
/// has a path dep on it.
fn fixture() -> TempDir {
    fixture_with(&["dep"])
}

/// A repo where each of `siblings` is a package tagged `<name>@1.0.0`, and
/// packages/consumer has a path dep on each.
fn fixture_with(siblings: &[&str]) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let root = tmp.path();
    git(root, &["init", "-q", "-b", "main"]);
    write(
        root,
        "packages/consumer/pixi.toml",
        &consumer_manifest(siblings),
    );
    for name in siblings {
        let manifest = DEP_MANIFEST.replace(r#"name = "dep""#, &format!(r#"name = "{name}""#));
        write(root, &format!("packages/{name}/pixi.toml"), &manifest);
        write(root, &format!("packages/{name}/src.py"), "print('dep')\n");
    }
    git(root, &["add", "."]);
    git(root, &["commit", "-qm", "init"]);
    for name in siblings {
        git(root, &["tag", &format!("{name}@1.0.0")]);
    }
    tmp
}

fn write(root: &Path, rel: &str, body: &str) {
    let path = root.join(rel);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, body).unwrap();
}

/// Rewrites `rel` under the dep package with `edit` and commits it.
fn commit_dep_edit(root: &Path, rel: &str, edit: fn(String) -> String) {
    commit_edit(root, "dep", rel, edit);
}

/// Rewrites `rel` under `package` with `edit` and commits it. The commit
/// fails when `edit` changes nothing.
fn commit_edit(root: &Path, package: &str, rel: &str, edit: fn(String) -> String) {
    let rel = format!("packages/{package}/{rel}");
    let before = fs::read_to_string(root.join(&rel)).unwrap_or_default();
    write(root, &rel, &edit(before));
    git(root, &["add", "-f", "--", &rel]);
    git(root, &["commit", "-qm", "ci: touch"]);
}

/// Which recipes-repo file lists a package.
#[derive(Debug, Clone, Copy)]
enum Listed {
    Vendored,
    Rosdistro,
    PixiNative,
}

/// A recipes repo that lists each package as paired, with a pixi-native
/// listing present even when it names none of them.
fn recipes_listing(packages: &[(&str, Listed)]) -> TempDir {
    let tmp = TempDir::new().unwrap();
    let mut rosdistro = String::new();
    let mut pixi_native = String::from("packages:\n");
    for (name, listed) in packages {
        match listed {
            Listed::Vendored => write(
                tmp.path(),
                &format!("vendor_recipes/{name}/recipe.yaml"),
                &format!("package:\n  name: {name}\n  version: 1.0.0\n"),
            ),
            Listed::Rosdistro => write!(
                rosdistro,
                "{name}:\n  url: https://github.com/example/{name}.git\n  tag: {name}@1.0.0\n  version: 1.0.0\n"
            )
            .unwrap(),
            Listed::PixiNative => write!(
                pixi_native,
                "  - name: {name}\n    url: https://github.com/example/{name}\n    rev: 0000000000000000000000000000000000000000\n"
            )
            .unwrap(),
        }
    }
    write(tmp.path(), ROSDISTRO_RECIPES_YAML, &rosdistro);
    write(tmp.path(), PIXI_NATIVE_PACKAGES_YAML, &pixi_native);
    tmp
}

fn names(names: &[&str]) -> BTreeSet<PackageName> {
    names
        .iter()
        .map(|n| PackageName::new(*n).unwrap())
        .collect()
}

/// Verifies a release of the consumer alone, with a local recipes repo that
/// lists dep as `listed` in place of the clone.
fn verify(root: &Path, listed: Listed) -> Result<()> {
    verify_listing(root, &[("dep", listed)])
}

/// Verifies a release of the consumer alone, with a local recipes repo built
/// from `listing` in place of the clone.
fn verify_listing(root: &Path, listing: &[(&str, Listed)]) -> Result<()> {
    verify_unreleased_siblings(&root.join("packages"), &names(&["consumer"]), || {
        Ok(recipes_listing(listing))
    })
}

/// Verifies a release of `releasing` where cloning the recipes repo fails.
fn verify_without_recipes(root: &Path, releasing: &[&str]) -> Result<()> {
    verify_unreleased_siblings(&root.join("packages"), &names(releasing), || {
        color_eyre::eyre::bail!("cloned the recipes repo")
    })
}

type Edit = (&'static str, fn(String) -> String);

/// Edits under the dep package that leave its pixi build unchanged.
fn build_neutral_edits() -> [Edit; 11] {
    [
        ("pixi.toml", |m| {
            m.replace(r#"test = "pytest""#, r#"test = "pytest -x""#)
        }),
        ("pixi.toml", |m| m.replace(">=0.40", ">=0.50")),
        ("pixi.toml", |m| m.replace("a sibling", "the sibling")),
        ("pixi.toml", |m| m + "# a trailing comment\n"),
        ("pixi.toml", |m| {
            m.replace(r#"pytest = "*""#, r#"pytest = ">=8""#)
        }),
        ("pixi.toml", |m| {
            m.replace(r#"test = ["test"]"#, r#"test = { features = ["test"] }"#)
        }),
        ("pixi.toml", |m| {
            m.replace(
                "[package.build]\nbackend = { name = \"pixi-build-python\", version = \"*\" }\n",
                "[package.build.backend]\nversion = \"*\"\nname = \"pixi-build-python\"\n",
            )
        }),
        ("pixi.toml", |m| {
            m.replace("[package.run-dependencies]\nnumpy = \"*\"\n", "")
                .replace(
                    "description = \"a sibling\"\n",
                    "description = \"a sibling\"\nrun-dependencies = { numpy = \"*\" }\n",
                )
        }),
        ("README.md", |_| "# dep\n".into()),
        ("pixi.lock", |_| "version: 6\n".into()),
        (".pixi/envs/default/conda-meta/history", |_| "x\n".into()),
    ]
}

#[test]
fn unchanged_siblings_pass_without_the_recipes_repo() {
    let tmp = fixture();
    let result = verify_without_recipes(tmp.path(), &["consumer"]);
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_drifted_sibling_releasing_with_its_consumer_passes_without_the_recipes_repo() {
    let tmp = fixture();
    commit_dep_edit(tmp.path(), "src.py", |_| "print('changed')\n".into());
    let result = verify_without_recipes(tmp.path(), &["consumer", "dep"]);
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn a_never_released_sibling_releasing_with_its_consumer_passes() {
    let tmp = fixture();
    git(tmp.path(), &["tag", "-d", "dep@1.0.0"]);
    let result = verify_without_recipes(tmp.path(), &["consumer", "dep"]);
    assert!(result.is_ok(), "{result:?}");
}

#[test]
fn pixi_native_sibling_ignores_edits_outside_its_build() {
    for (rel, edit) in build_neutral_edits() {
        let tmp = fixture();
        commit_dep_edit(tmp.path(), rel, edit);
        let result = verify(tmp.path(), Listed::PixiNative);
        assert!(result.is_ok(), "edit to {rel}: {result:?}");
    }
}

#[test]
fn vendored_and_rosdistro_siblings_count_every_edit() {
    for listed in [Listed::Vendored, Listed::Rosdistro] {
        for (rel, edit) in build_neutral_edits() {
            let tmp = fixture();
            commit_dep_edit(tmp.path(), rel, edit);
            let err = verify(tmp.path(), listed).unwrap_err().to_string();
            assert!(
                err.contains(&format!("Changed: {rel}")),
                "{listed:?}: {err}"
            );
        }
    }
}

#[test]
fn pixi_native_sibling_fails_on_build_input_edits() {
    let cases: [(Edit, &str); 11] = [
        (
            ("pixi.toml", |m| {
                m.replace("build-number = 0", "build-number = 1")
            }),
            "pixi.toml [package.build.config]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(r#"["conda-forge"]"#, r#"["conda-forge", "extra"]"#)
            }),
            "pixi.toml [workspace]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(
                    "[workspace]\n",
                    "[workspace]\nchannel-priority = \"disabled\"\n",
                )
            }),
            "pixi.toml [workspace]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(
                    "[workspace]\n",
                    "[workspace]\nexclude-newer = \"2026-01-01\"\n",
                )
            }),
            "pixi.toml [workspace]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(r#"numpy = "*""#, r#"numpy = ">=2""#)
            }),
            "pixi.toml [package.run-dependencies]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(r#"python = "*""#, r#"python = ">=3.10""#)
            }),
            "pixi.toml [package.host-dependencies]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace(r#"libfoo = "*""#, r#"libfoo = ">=1""#)
            }),
            "pixi.toml [package.target.linux-64.run-dependencies]",
        ),
        (
            ("pixi.toml", |m| {
                m + "\n[package.build-dependencies]\ncmake = \"*\"\n"
            }),
            "pixi.toml [package.build-dependencies]",
        ),
        (
            ("pixi.toml", |m| {
                m.replace("[package.host-dependencies]\npython = \"*\"\n", "")
            }),
            "pixi.toml [package.host-dependencies]",
        ),
        (
            ("pixi.toml", |m| m + "\n[newtable]\nkey = 1\n"),
            "pixi.toml [newtable]",
        ),
        (("src.py", |_| "print('changed')\n".into()), "src.py"),
    ];
    for ((rel, edit), named) in cases {
        let tmp = fixture();
        commit_dep_edit(tmp.path(), rel, edit);
        let err = verify(tmp.path(), Listed::PixiNative)
            .unwrap_err()
            .to_string();
        assert!(err.contains(&format!("Changed: {named}.")), "{err}");
    }
}

#[test]
fn pixi_native_sibling_fails_on_a_version_edit_without_a_release() {
    let tmp = fixture();
    commit_dep_edit(tmp.path(), "pixi.toml", |m| {
        m.replace(r#"version = "1.0.0""#, r#"version = "2.0.0""#)
    });
    let err = verify(tmp.path(), Listed::PixiNative)
        .unwrap_err()
        .to_string();
    assert!(err.contains("sibling dep (pixi-native)"), "{err}");
    assert!(err.contains("Changed: pixi.toml [package]."), "{err}");
}

#[test]
fn each_sibling_is_checked_against_its_own_route() {
    let tmp = fixture_with(&["alpha", "beta"]);
    for sibling in ["alpha", "beta"] {
        commit_edit(tmp.path(), sibling, "README.md", |_| "# readme\n".into());
    }
    let err = verify_listing(
        tmp.path(),
        &[("alpha", Listed::PixiNative), ("beta", Listed::Rosdistro)],
    )
    .unwrap_err()
    .to_string();
    assert!(err.contains("sibling beta (rosdistro)"), "{err}");
    assert!(err.contains("Changed: README.md."), "{err}");
    assert!(!err.contains("alpha"), "{err}");
}

#[test]
fn drifted_sibling_fails_naming_route_tag_and_remedy() {
    let tmp = fixture();
    commit_dep_edit(tmp.path(), "src.py", |_| "print('changed')\n".into());
    let err = verify(tmp.path(), Listed::PixiNative)
        .unwrap_err()
        .to_string();
    assert!(err.contains("sibling dep (pixi-native)"), "{err}");
    assert!(err.contains("since dep@1.0.0"), "{err}");
    assert!(err.contains("fix:/feat:"), "{err}");
}

// A source file renamed to markdown is a deleted build input, even though
// the path it now has is one a pixi build ignores.
#[test]
fn pixi_native_sibling_fails_when_a_source_moves_to_an_ignored_path() {
    let tmp = fixture();
    let root = tmp.path();
    git(root, &["mv", "packages/dep/src.py", "packages/dep/src.md"]);
    git(root, &["commit", "-qm", "docs: move"]);
    let err = verify(root, Listed::PixiNative).unwrap_err().to_string();
    assert!(err.contains("Changed: src.py."), "{err}");
}

#[test]
fn never_released_sibling_fails() {
    let tmp = fixture();
    git(tmp.path(), &["tag", "-d", "dep@1.0.0"]);
    let err = verify(tmp.path(), Listed::PixiNative)
        .unwrap_err()
        .to_string();
    assert!(err.contains("never been released") || err.contains("no release tag"));
}

#[test]
fn package_without_path_deps_passes_without_the_recipes_repo() {
    let tmp = fixture();
    commit_dep_edit(tmp.path(), "src.py", |_| "print('changed')\n".into());
    let result = verify_without_recipes(tmp.path(), &["dep"]);
    assert!(result.is_ok(), "{result:?}");
}

// A tag we cannot order still means "released". Returning None here makes
// the sibling check bail with "has never been released", which would block the
// release of a package whose only crime is an old tag spelling.
#[test]
fn latest_tagged_version_falls_back_to_an_unorderable_tag() {
    let tags = vec!["geolocation@1.0".into()];
    assert_eq!(
        latest_tagged_version(&tags, &PackageName::new("geolocation").unwrap()),
        Some("1.0")
    );
    let junk = vec!["geolocation@rolling".into()];
    assert_eq!(
        latest_tagged_version(&junk, &PackageName::new("geolocation").unwrap()),
        Some("rolling")
    );
    // ...but it never outranks a tag that does order.
    let mixed = vec!["geolocation@rolling".into(), "geolocation@0.1.0".into()];
    assert_eq!(
        latest_tagged_version(&mixed, &PackageName::new("geolocation").unwrap()),
        Some("0.1.0")
    );
}
