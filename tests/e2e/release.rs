//! `mise ci release` characterization: the command's observable output is the
//! `.releaserc` / `package.json` files it synthesizes and the `npx` argv it
//! hands to (multi-)semantic-release. `npx` is a shim, so nothing actually
//! releases.

use crate::harness::{
    E2e, Shim, actions_group, assert_appear_in_order, assert_golden, normalize_path,
    package_pixi_toml, write_file,
};
use std::fs;
use std::path::PathBuf;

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

const RECIPES_URL: &str = "git@github.com:greenroom-robotics/ros-recipes.git";

/// A monorepo whose `main` is pushed to a local bare `origin`.
struct Monorepo {
    src: PathBuf,
    origin: PathBuf,
}

impl Monorepo {
    /// packages/liba, and packages/nodeb with a path dep on it, both released
    /// as `<name>@1.0.0`.
    fn released(e2e: &E2e) -> Self {
        let src = e2e.path().join("source");
        write_file(&src, "pixi.toml", "[workspace]\nname = \"mono\"\n");
        write_file(
            &src,
            "packages/liba/pixi.toml",
            &package_pixi_toml("liba", ""),
        );
        write_file(&src, "packages/liba/src.py", "print('a')\n");
        write_file(
            &src,
            "packages/nodeb/pixi.toml",
            &package_pixi_toml(
                "nodeb",
                "\n[package.run-dependencies]\nliba = { path = \"../liba\" }\n",
            ),
        );
        for pkg in ["liba", "nodeb"] {
            write_file(&src, &format!("packages/{pkg}/CHANGELOG.md"), "## 1.0.0\n");
        }
        e2e.git_init_commit(&src, "feat: initial");
        for pkg in ["liba", "nodeb"] {
            e2e.git(&src, &["tag", &format!("{pkg}@1.0.0")]);
        }
        let origin = e2e.path().join("origin.git");
        e2e.git(
            e2e.path(),
            &["init", "--quiet", "--bare", origin.to_str().unwrap()],
        );
        e2e.git(&src, &["remote", "add", "origin", origin.to_str().unwrap()]);
        e2e.git(&src, &["push", "--quiet", "origin", "main"]);
        Self { src, origin }
    }

    /// Writes `body` to `rel` and commits it to `main`, pushed.
    fn commit(&self, e2e: &E2e, rel: &str, body: &str, msg: &str) {
        write_file(&self.src, rel, body);
        e2e.git_commit_all(&self.src, msg);
        e2e.git(&self.src, &["push", "--quiet", "origin", "main"]);
    }

    /// What a release run that pushed `pkg`'s bump to `version` but never
    /// tagged it left on `main`.
    fn commit_untagged_release(&self, e2e: &E2e, pkg: &str, version: &str) {
        let pixi = fs::read_to_string(self.src.join(format!("packages/{pkg}/pixi.toml"))).unwrap();
        write_file(
            &self.src,
            &format!("packages/{pkg}/pixi.toml"),
            &pixi.replace("version = \"1.0.0\"", &format!("version = \"{version}\"")),
        );
        let changelog = format!("{}\n\n## 1.0.0\n", notes(pkg, version));
        self.commit(
            e2e,
            &format!("packages/{pkg}/CHANGELOG.md"),
            &changelog,
            &format!("chore(release): {pkg} {version} [skip ci]"),
        );
    }

    fn head(&self, e2e: &E2e) -> String {
        e2e.git(&self.src, &["rev-parse", "HEAD"])
    }

    fn origin_main(&self, e2e: &E2e) -> String {
        e2e.git(&self.origin, &["rev-parse", "main"])
    }

    fn read(&self, rel: &str) -> String {
        fs::read_to_string(self.src.join(rel)).unwrap()
    }

    fn release(&self, e2e: &E2e, args: &[&str]) -> assert_cmd::assert::Assert {
        e2e.mise()
            .current_dir(&self.src)
            .args(["ci", "release", "--package-dir", "packages"])
            .args(args)
            .assert()
    }
}

fn notes(pkg: &str, version: &str) -> String {
    format!("## {pkg} {version}\n\n* change")
}

/// Makes the dry-run pass record `releases` as the next release of each
/// package, the way the record plugin does; the real pass does nothing.
fn plan_releases(e2e: &E2e, releases: &[(&str, &str)]) {
    let plan = e2e.path().join("plan");
    for (pkg, version) in releases {
        let recorded = serde_json::json!({ "version": version, "notes": notes(pkg, version) });
        write_file(&plan, &format!("{pkg}.json"), &recorded.to_string());
    }
    e2e.script(
        Shim::Npx,
        &format!(
            "case \" $* \" in *\" --dry-run \"*)\n\
             for f in $(find \"$TMPDIR\" -maxdepth 2 -name record_release.js); do\n\
             cp {plan}/*.json \"$(dirname \"$f\")\"\n\
             done ;;\n\
             esac\n",
            plan = plan.display()
        ),
    );
}

fn files_in_head(e2e: &E2e, repo: &Monorepo) -> Vec<String> {
    e2e.git(&repo.src, &["show", "--name-only", "--format=", "HEAD"])
        .lines()
        .map(str::to_string)
        .collect()
}

fn head_subject(e2e: &E2e, repo: &Monorepo) -> String {
    e2e.git(&repo.src, &["log", "-1", "--format=%s"])
        .trim()
        .to_string()
}

#[test]
fn a_drifted_path_sibling_outside_the_plan_stops_the_release_before_any_commit() {
    let e2e = E2e::new();
    let repo = Monorepo::released(&e2e);
    make_recipes_repo(
        &e2e,
        &[(
            "shared/vendor_recipes/liba/recipe.yaml",
            "package:\n  name: liba\n",
        )],
    );
    repo.commit(
        &e2e,
        "packages/liba/src.py",
        "print('b')\n",
        "chore: touch liba",
    );
    repo.commit(
        &e2e,
        "packages/nodeb/node.py",
        "print('b')\n",
        "feat: nodeb",
    );
    plan_releases(&e2e, &[("nodeb", "1.1.0")]);
    let (head, origin) = (repo.head(&e2e), repo.origin_main(&e2e));

    let assert = repo.release(&e2e, &[]).failure();

    let stderr = String::from_utf8_lossy(&assert.get_output().stderr).into_owned();
    assert!(stderr.contains("sibling liba"), "{stderr}");
    assert_eq!(repo.head(&e2e), head);
    assert_eq!(repo.origin_main(&e2e), origin);
    assert!(
        repo.read("packages/nodeb/pixi.toml")
            .contains("version = \"1.0.0\"")
    );
    assert_eq!(e2e.shim_calls().len(), 1, "only the dry run may run");
}

#[test]
fn a_drifted_path_sibling_releasing_in_the_same_run_is_committed_with_its_consumer() {
    let e2e = E2e::new();
    let repo = Monorepo::released(&e2e);
    e2e.git_redirect(RECIPES_URL, &e2e.path().join("no-recipes-repo"));
    repo.commit(&e2e, "packages/liba/src.py", "print('b')\n", "fix: liba");
    repo.commit(
        &e2e,
        "packages/nodeb/node.py",
        "print('b')\n",
        "feat: nodeb",
    );
    plan_releases(&e2e, &[("liba", "1.0.1"), ("nodeb", "1.1.0")]);

    repo.release(&e2e, &[]).success();

    assert_eq!(repo.origin_main(&e2e), repo.head(&e2e));
    assert_eq!(
        head_subject(&e2e, &repo),
        "chore(release): liba 1.0.1, nodeb 1.1.0 [skip ci]"
    );
    assert!(
        repo.read("packages/liba/pixi.toml")
            .contains("version = \"1.0.1\"")
    );
    assert!(
        repo.read("packages/nodeb/pixi.toml")
            .contains("version = \"1.1.0\"")
    );
}

#[test]
fn a_rerun_after_the_release_commit_was_pushed_commits_nothing() {
    for changelog in ["false", "true"] {
        let e2e = E2e::new();
        let repo = Monorepo::released(&e2e);
        repo.commit_untagged_release(&e2e, "liba", "1.0.1");
        repo.commit_untagged_release(&e2e, "nodeb", "1.1.0");
        plan_releases(&e2e, &[("liba", "1.0.1"), ("nodeb", "1.1.0")]);
        let head = repo.head(&e2e);
        let changelogs =
            ["liba", "nodeb"].map(|p| repo.read(&format!("packages/{p}/CHANGELOG.md")));

        repo.release(&e2e, &["--changelog", changelog]).success();

        assert_eq!(repo.head(&e2e), head, "--changelog {changelog}");
        assert_eq!(repo.origin_main(&e2e), head, "--changelog {changelog}");
        assert_eq!(
            ["liba", "nodeb"].map(|p| repo.read(&format!("packages/{p}/CHANGELOG.md"))),
            changelogs,
            "--changelog {changelog}"
        );
        assert_eq!(e2e.shim_calls().len(), 2, "the real pass still runs");
    }
}

#[test]
fn a_rerun_commits_only_the_packages_whose_bump_is_not_on_head() {
    let e2e = E2e::new();
    let repo = Monorepo::released(&e2e);
    repo.commit_untagged_release(&e2e, "nodeb", "1.1.0");
    repo.commit(&e2e, "packages/liba/src.py", "print('b')\n", "fix: liba");
    plan_releases(&e2e, &[("liba", "1.0.1"), ("nodeb", "1.1.0")]);
    let nodeb_changelog = repo.read("packages/nodeb/CHANGELOG.md");

    repo.release(&e2e, &[]).success();

    assert_eq!(repo.origin_main(&e2e), repo.head(&e2e));
    assert_eq!(
        head_subject(&e2e, &repo),
        "chore(release): liba 1.0.1 [skip ci]"
    );
    assert_eq!(
        files_in_head(&e2e, &repo),
        ["packages/liba/CHANGELOG.md", "packages/liba/pixi.toml"]
    );
    assert_eq!(repo.read("packages/nodeb/CHANGELOG.md"), nodeb_changelog);
}

/// A recipes repo holding `files`, served at the URL releases clone it from.
fn make_recipes_repo(e2e: &E2e, files: &[(&str, &str)]) {
    let seed = e2e.path().join("recipes-seed");
    for (rel, body) in files {
        write_file(&seed, rel, body);
    }
    e2e.git_init_commit(&seed, "seed recipes repo");
    e2e.git_redirect(RECIPES_URL, &seed);
}

#[test]
fn bump_pixi_groups_its_bumped_lines_on_stderr_under_github_actions() {
    let e2e = E2e::new();
    let src = e2e.path().join("source");
    write_file(&src, "pixi.toml", &package_pixi_toml("solo", ""));

    let out = e2e
        .mise()
        .current_dir(&src)
        .env("GITHUB_ACTIONS", "true")
        .args(["ci", "bump-pixi", "--version=1.1.0"])
        .assert()
        .success()
        .get_output()
        .clone();

    assert_appear_in_order(
        &String::from_utf8_lossy(&out.stderr),
        &[
            &format!("{}\n", actions_group("bump \u{b7} solo \u{2192} 1.1.0")),
            "Bumped ",
            "pixi.toml",
            "to version 1.1.0\n",
            "::endgroup::\n",
        ],
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "");
}

/// Runs a single-package release with the `npx` shim recording the
/// `FORCE_COLOR` it was given; returns that record.
fn force_color_seen_by_semantic_release(env: &[(&str, &str)]) -> String {
    let e2e = E2e::new();
    let record = e2e.path().join("force_color");
    e2e.script(
        Shim::Npx,
        &format!("echo \"${{FORCE_COLOR-unset}}\" > {}\n", record.display()),
    );
    let src = e2e.path().join("source");
    fs::create_dir_all(&src).unwrap();
    write_file(&src, "pixi.toml", &package_pixi_toml("solo", ""));

    let mut cmd = e2e.mise();
    cmd.current_dir(&src)
        .args(["ci", "release", "--package-dir", src.to_str().unwrap()]);
    for (k, v) in env {
        cmd.env(k, v);
    }
    cmd.assert().success();

    fs::read_to_string(record).unwrap().trim().to_string()
}

#[test]
fn semantic_release_is_forced_to_colour_under_github_actions() {
    assert_eq!(
        force_color_seen_by_semantic_release(&[("GITHUB_ACTIONS", "true")]),
        "1"
    );
}

#[test]
fn semantic_release_is_forced_to_colour_on_a_forced_colour_terminal() {
    assert_eq!(
        force_color_seen_by_semantic_release(&[("CLICOLOR_FORCE", "1")]),
        "1"
    );
}

#[test]
fn semantic_release_colour_is_left_alone_when_the_log_is_plain() {
    assert_eq!(force_color_seen_by_semantic_release(&[]), "unset");
}

#[test]
fn no_color_keeps_semantic_release_plain() {
    assert_eq!(
        force_color_seen_by_semantic_release(&[("CLICOLOR_FORCE", "1"), ("NO_COLOR", "1")]),
        "unset"
    );
}
