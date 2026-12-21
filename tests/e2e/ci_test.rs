//! `mise ci test` refusals that come before any pixi command runs.

use crate::harness::{E2e, Shim, package_pixi_toml, write_file};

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

const FAIL_ON_NOPE: &str = r#"case "$*" in *nope*) exit 3;; esac
exit 0
"#;

fn solo_package(e2e: &E2e) -> std::path::PathBuf {
    let src = e2e.path().join("source");
    write_file(
        &src,
        "packages/solo/pixi.toml",
        &package_pixi_toml("solo", ""),
    );
    e2e.script(Shim::Pixi, FAIL_ON_NOPE);
    src
}

fn run_passing_and_failing_job(e2e: &E2e, src: &std::path::Path, env: &[(&str, &str)]) -> String {
    let mut cmd = e2e.mise();
    cmd.current_dir(src).args([
        "ci",
        "test",
        "--no-locked",
        "--package-dir",
        "packages",
        "--job",
        "default:test",
        "--job",
        "default:nope",
    ]);
    for (k, v) in env {
        cmd.env(k, v);
    }
    let out = cmd.assert().failure().get_output().clone();
    String::from_utf8_lossy(&out.stderr).into_owned()
}

fn assert_appear_in_order(haystack: &str, needles: &[&str]) {
    needles.iter().fold(haystack, |rest, needle| {
        rest.split_once(needle)
            .unwrap_or_else(|| panic!("{needle:?} missing or out of order in:\n{haystack}"))
            .1
    });
}

#[test]
fn github_actions_gets_one_group_per_job_and_an_annotation_for_the_failure() {
    let e2e = E2e::new();
    let src = solo_package(&e2e);

    let stderr = run_passing_and_failing_job(&e2e, &src, &[("GITHUB_ACTIONS", "true")]);

    assert_appear_in_order(
        &stderr,
        &[
            "::group::packages/solo \u{b7} default:test\n",
            "::endgroup::",
            "\u{2714} packages/solo \u{b7} default:test",
            "::group::packages/solo \u{b7} default:nope\n",
            "::endgroup::",
            "\u{2718} packages/solo \u{b7} default:nope",
            "::error title=packages/solo \u{b7} default%3Anope::default:nope exited with code 3",
            "tests failed for: packages/solo \u{b7} default:nope",
        ],
    );
    assert_eq!(stderr.matches("::group::").count(), 2, "{stderr}");
    assert_eq!(stderr.matches("::error").count(), 1, "{stderr}");
}

#[test]
fn a_coloured_terminal_gets_coloured_outcomes_and_no_workflow_commands() {
    let e2e = E2e::new();
    let src = solo_package(&e2e);

    let stderr = run_passing_and_failing_job(&e2e, &src, &[("CLICOLOR_FORCE", "1")]);

    assert!(!stderr.contains("::group::") && !stderr.contains("::error"));
    assert!(
        stderr.contains("\u{1b}[32m\u{2714} packages/solo"),
        "{stderr}"
    );
    assert!(
        stderr.contains("\u{1b}[31m\u{2718} packages/solo"),
        "{stderr}"
    );
}

#[test]
fn build_only_jobs_are_marked_in_their_group_title() {
    let e2e = E2e::new();
    let src = solo_package(&e2e);

    e2e.mise()
        .current_dir(&src)
        .env("GITHUB_ACTIONS", "true")
        .args([
            "ci",
            "test",
            "--no-locked",
            "--build-only",
            "--package-dir",
            "packages",
        ])
        .assert()
        .success()
        .stderr(predicates::str::contains(
            "::group::packages/solo \u{b7} default:test (build-only)",
        ));
}

#[test]
fn a_childs_stdout_lands_on_stderr_inside_its_group() {
    let e2e = E2e::new();
    let src = e2e.path().join("source");
    write_file(
        &src,
        "packages/solo/pixi.toml",
        &package_pixi_toml("solo", ""),
    );
    e2e.script(Shim::Pixi, "echo child-stdout-line\n");

    let out = e2e
        .mise()
        .current_dir(&src)
        .env("GITHUB_ACTIONS", "true")
        .args(["ci", "test", "--no-locked", "--package-dir", "packages"])
        .assert()
        .success()
        .get_output()
        .clone();

    let stderr = String::from_utf8_lossy(&out.stderr);
    assert_appear_in_order(
        &stderr,
        &[
            "::group::packages/solo \u{b7} default:test\n",
            "child-stdout-line\n",
            "::endgroup::",
        ],
    );
    assert!(
        out.stdout.is_empty(),
        "{}",
        String::from_utf8_lossy(&out.stdout)
    );
}
