use crate::manifest::TestTarget;
use crate::output::{Outcome, Reporter};
use crate::version_file::VersionFiles;
use clap::Args;
use color_eyre::eyre::{ContextCompat, WrapErr};
use std::ffi::OsStr;
use std::io::Stderr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

#[derive(Args, Debug)]
pub struct Test {
    /// Single package name (default: all packages under --package-dir).
    #[arg(long)]
    pub package: Option<crate::types::PackageName>,
    /// Directory containing per-package pixi workspaces.
    #[arg(long, default_value = "packages")]
    pub package_dir: PathBuf,
    /// Directory to collect `JUnit` XML test reports into.
    #[arg(long, default_value = "test-reports")]
    pub report_dir: PathBuf,
    /// A `<env>:<task>` pair to run per package, repeatable. Defaults to
    /// `default:test` when none are given — the package's `default` pixi
    /// environment (test deps come in via an `extras = ["test"]` self-dep).
    /// Pass multiple to fan out across environments, e.g.
    /// `--job default:test --job tests-boost:test --job lint:lint`.
    #[arg(long = "job")]
    pub jobs: Vec<String>,
    /// Opt out of lockfile-strict runs. By default `pixi run --locked` requires
    /// the committed pixi.lock to satisfy the manifest and fails on drift — the
    /// committed lock is the permanent state and CI should catch drift against
    /// it. Pass `--no-locked` to re-resolve from the manifest instead
    /// (conda-forge style) — useful when a lock predates a backend change.
    #[arg(long = "no-locked", action = clap::ArgAction::SetFalse, default_value_t = true)]
    pub locked: bool,
    /// Skip running the job's task; still install the pixi environment
    /// (respecting `--locked`) to verify the lock is satisfiable and the
    /// package builds. For workspaces with no tests to run (e.g. a
    /// docker-build variant) that still want lock/build verification in CI.
    #[arg(long)]
    pub build_only: bool,
}

/// A single `<env>:<task>` unit of work run against a package.
struct Job {
    env: String,
    task: String,
}

/// Parse `env:task` pairs, defaulting to a single `default:test` job when empty.
fn parse_jobs(raw: &[String]) -> color_eyre::eyre::Result<Vec<Job>> {
    if raw.is_empty() {
        return Ok(vec![Job {
            env: "default".into(),
            task: "test".into(),
        }]);
    }
    raw.iter()
        .map(|spec| {
            let (env, task) = spec.split_once(':').with_context(|| {
                format!("invalid --job {spec:?}: expected `<env>:<task>` (e.g. default:test)")
            })?;
            if env.is_empty() || task.is_empty() {
                color_eyre::eyre::bail!(
                    "invalid --job {spec:?}: env and task must both be non-empty"
                );
            }
            Ok(Job {
                env: env.to_string(),
                task: task.to_string(),
            })
        })
        .collect()
}

impl Test {
    pub fn run(self) -> color_eyre::eyre::Result<()> {
        let jobs = parse_jobs(&self.jobs)?;
        let pkgs =
            crate::manifest::discover_test_targets(&self.package_dir, self.package.as_ref())?;
        if pkgs.is_empty() {
            color_eyre::eyre::bail!("no packages found under {}", self.package_dir.display());
        }
        resolve_version_files(&pkgs)?;
        let mut reporter = Reporter::stderr();
        let failed: Vec<String> = pkgs
            .iter()
            .flat_map(|pkg| jobs.iter().map(move |job| (pkg, job)))
            .map(|(pkg, job)| self.run_job(&mut reporter, pkg, job))
            .filter_map(Result::transpose)
            .collect::<color_eyre::eyre::Result<_>>()?;
        if !failed.is_empty() {
            color_eyre::eyre::bail!("tests failed for: {}", failed.join(", "));
        }
        Ok(())
    }

    /// Run one `<env>:<task>` against one package inside its own log group,
    /// then report its outcome outside the group so it stays visible when the
    /// group is collapsed.
    /// Returns the failure label when the job did not exit 0 — the exit code is
    /// the test result, not an error, so a failing job (including one killed by
    /// a signal, which ROS tests do manage) is reported alongside the others by
    /// the caller rather than abandoning the remaining packages.
    fn run_job(
        &self,
        reporter: &mut Reporter<Stderr>,
        pkg: &TestTarget,
        job: &Job,
    ) -> color_eyre::eyre::Result<Option<String>> {
        let title = self.job_title(pkg, job);
        let started = Instant::now();
        let code = {
            let _group = reporter.group(&title);
            self.run_and_collect(pkg, job)?
        };
        reporter.outcome(&job_outcome(title, started.elapsed(), job, code));
        Ok((code != Some(0)).then(|| failure_label(pkg, job)))
    }

    fn job_title(&self, pkg: &TestTarget, job: &Job) -> String {
        format!(
            "{} \u{b7} {}:{}{}",
            pkg.dir().display(),
            job.env,
            job.task,
            if self.build_only { " (build-only)" } else { "" }
        )
    }

    /// Run the job's pixi command and collect its reports, returning pixi's
    /// exit code.
    fn run_and_collect(
        &self,
        pkg: &TestTarget,
        job: &Job,
    ) -> color_eyre::eyre::Result<Option<i32>> {
        let mut argv: Vec<&OsStr> =
            vec![OsStr::new(if self.build_only { "install" } else { "run" })];
        if self.locked {
            argv.push(OsStr::new("--locked"));
        }
        argv.extend([
            OsStr::new("--manifest-path"),
            pkg.manifest_path().as_os_str(),
            OsStr::new("-e"),
            OsStr::new(&job.env),
        ]);
        if !self.build_only {
            argv.push(OsStr::new(&job.task));
        }
        let code = crate::process::status_code("pixi", &argv)?;
        // Collected regardless of pass/fail so failing-test XML is captured too.
        self.report_collection(pkg.dir(), &job.env);
        Ok(code)
    }

    fn report_collection(&self, pkg_dir: &Path, env: &str) {
        match collect_reports(pkg_dir, &self.report_dir, env) {
            Ok(0) => eprintln!("no JUnit XML found under {}/build", pkg_dir.display()),
            Ok(n) => eprintln!("collected {n} report(s) into {}", self.report_dir.display()),
            Err(e) => eprintln!("failed to collect reports: {e:#}"),
        }
    }
}

fn failure_label(pkg: &TestTarget, job: &Job) -> String {
    format!("{} [{}:{}]", pkg.dir().display(), job.env, job.task)
}

fn job_outcome(label: String, elapsed: Duration, job: &Job, code: Option<i32>) -> Outcome {
    match code {
        Some(0) => Outcome::Pass { label, elapsed },
        Some(n) => Outcome::Fail {
            message: format!("{}:{} exited with code {n}", job.env, job.task),
            label,
            elapsed,
        },
        None => Outcome::Fail {
            message: format!("{}:{} was killed by a signal", job.env, job.task),
            label,
            elapsed,
        },
    }
}

/// Resolves, without writing any, the version files of every package among
/// `targets`.
fn resolve_version_files(targets: &[TestTarget]) -> color_eyre::eyre::Result<()> {
    for pkg in targets.iter().filter_map(TestTarget::package) {
        VersionFiles::resolve(pkg)?;
    }
    Ok(())
}

/// Collect a package's `JUnit` XML test reports into `report_dir`.
///
/// Copies the `JUnit` files colcon writes under `<pkg_dir>/build/` (see
/// [`find_xml`]) to `<report_dir>/<package-dir-name>/<env>/<path-relative-to-pkg_dir>`,
/// preserving the relative path so filenames never collide across packages or
/// across environments that share the same `build/` dir. Returns the number of
/// files copied.
fn collect_reports(
    pkg_dir: &Path,
    report_dir: &Path,
    env: &str,
) -> color_eyre::eyre::Result<usize> {
    let build = pkg_dir.join("build");
    if !build.is_dir() {
        return Ok(0);
    }
    let pkg_name = pkg_dir
        .file_name()
        .map_or_else(|| "package".into(), std::borrow::ToOwned::to_owned);
    let dest_root = report_dir.join(&pkg_name).join(env);

    let xml = find_xml(&build)?;
    for src in &xml {
        let rel = src.strip_prefix(pkg_dir).unwrap_or(src);
        let dest = dest_root.join(rel);
        if let Some(parent) = dest.parent() {
            std::fs::create_dir_all(parent)
                .with_context(|| format!("creating {}", parent.display()))?;
        }
        std::fs::copy(src, &dest)
            .with_context(|| format!("copying {} to {}", src.display(), dest.display()))?;
    }
    Ok(xml.len())
}

/// Find the `JUnit` reports under a colcon `build` dir: `*.xml` directly in
/// `build/` (a pytest `--junitxml=build/...` path), `build/<pkg>/pytest.xml`
/// (colcon's `ament_python` result) and everything under
/// `build/<pkg>/test_results/` (`ament_cmake` gtest and lint results). Other
/// XML under `build/` (`CTest`'s `Testing/`, `package.xml`, vendored source
/// trees) is not a report and is never visited.
fn find_xml(build: &Path) -> color_eyre::eyre::Result<Vec<PathBuf>> {
    let mut out = Vec::new();
    for entry in read_dir(build)? {
        if entry.is_dir() {
            let pkg_build = entry;
            let pytest_xml = pkg_build.join("pytest.xml");
            if pytest_xml.is_file() {
                out.push(pytest_xml);
            }
            let results = pkg_build.join("test_results");
            if results.is_dir() {
                collect_xml_recursive(&results, &mut out)?;
            }
        } else if is_xml(&entry) {
            out.push(entry);
        }
    }
    Ok(out)
}

fn collect_xml_recursive(dir: &Path, out: &mut Vec<PathBuf>) -> color_eyre::eyre::Result<()> {
    for path in read_dir(dir)? {
        if path.is_dir() {
            collect_xml_recursive(&path, out)?;
        } else if is_xml(&path) {
            out.push(path);
        }
    }
    Ok(())
}

fn read_dir(dir: &Path) -> color_eyre::eyre::Result<Vec<PathBuf>> {
    std::fs::read_dir(dir)
        .with_context(|| format!("reading {}", dir.display()))?
        .map(|entry| Ok(entry?.path()))
        .collect()
}

fn is_xml(path: &Path) -> bool {
    path.extension().is_some_and(|e| e == "xml")
}

#[cfg(test)]
#[path = "test_tests.rs"]
mod tests;
