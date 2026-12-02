import json
import os
import shutil
import subprocess
import sys
import threading
import time
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from functools import partial
from typing import NoReturn

DEFAULT_PACKAGE_DIR = "packages"


@dataclass(frozen=True)
class Package:
    name: str
    dir: str

    @property
    def label(self) -> str:
        return self.name

    @property
    def selector(self) -> tuple[str, ...]:
        return ("--package", self.name, "--package-dir", self.dir)


@dataclass(frozen=True)
class EveryPackage:
    dir: str

    @property
    def label(self) -> str:
        return f"{self.dir}/*"

    @property
    def selector(self) -> tuple[str, ...]:
        return ("--package-dir", self.dir)


Target = Package | EveryPackage


@dataclass(frozen=True)
class Outcome:
    target: Target
    passed: bool
    seconds: int

    @property
    def result(self) -> str:
        return "pass" if self.passed else "fail"

    @property
    def duration(self) -> str:
        return f"{self.seconds // 60}m{self.seconds % 60:02d}s"


@dataclass(frozen=True)
class CiTest:
    mise: str
    env: dict[str, str]
    flags: tuple[str, ...]

    def command(self, target: Target) -> list[str]:
        return [self.mise, "ci", "test", *target.selector, *self.flags]


STDOUT = threading.Lock()


def emit(text: str) -> None:
    with STDOUT:
        sys.stdout.write(text + "\n")
        sys.stdout.flush()


def fail(message: str) -> NoReturn:
    emit(f"::error::{message}")
    sys.exit(1)


def parse_package(entry: object) -> Package:
    if not (
        isinstance(entry, dict)
        and entry.keys() == {"name", "dir"}
        and all(isinstance(value, str) and value for value in entry.values())
    ):
        fail(f"each `packages` entry must be {{name, dir}} with non-empty strings, got {entry!r}")
    return Package(entry["name"], entry["dir"])


def parse_packages(raw: str) -> tuple[Package, ...]:
    try:
        entries = json.loads(raw)
    except json.JSONDecodeError as error:
        fail(f"`packages` is not valid JSON: {error}")
    if not isinstance(entries, list) or not entries:
        fail(f"`packages` must be a non-empty JSON array, got {raw!r}")
    packages = tuple(parse_package(entry) for entry in entries)
    names = [package.name for package in packages]
    if len(set(names)) != len(names):
        fail(f"`packages` lists a package more than once: {' '.join(names)}")
    return packages


def single_target(package: str, package_dir: str) -> Target:
    return Package(package, package_dir) if package else EveryPackage(package_dir)


def parse_targets(packages: str, package: str, package_dir: str) -> tuple[Target, ...]:
    if not packages:
        return (single_target(package, package_dir or DEFAULT_PACKAGE_DIR),)
    if package or package_dir:
        fail("`packages` names each package's dir itself; drop `package` and `package-dir`")
    return parse_packages(packages)


def parse_concurrency(raw: str) -> int:
    if not raw.isdigit() or int(raw) < 1:
        fail(f"concurrency must be a whole number >= 1, got {raw!r}")
    return int(raw)


def ci_test_flags() -> tuple[str, ...]:
    flags = ["--report-dir", os.environ["REPORT_DIR"]]
    if os.environ["LOCKED"] == "false":
        flags.append("--no-locked")
    if os.environ["BUILD_ONLY"] == "true":
        flags.append("--build-only")
    for job in filter(None, os.environ["JOBS"].splitlines()):
        flags += ["--job", job]
    return tuple(flags)


def mise_environment() -> dict[str, str]:
    hook = subprocess.run(
        ["pixi", "shell-hook", "--json", "--manifest-path", os.environ["MISE_MANIFEST"]],
        stdout=subprocess.PIPE,
        text=True,
        check=True,
    ).stdout
    return {**os.environ, **json.loads(hook)["environment_variables"]}


def load_ci_test() -> CiTest:
    env = mise_environment()
    mise = shutil.which("mise", path=env["PATH"])
    if mise is None:
        fail(f"mise not found in the {os.environ['MISE_MANIFEST']} environment")
    return CiTest(mise, env, ci_test_flags())


# Streamed live, so a job killed by its timeout still shows how far the hung test got.
def run_streamed(ci_test: CiTest, target: Target) -> Outcome:
    emit(f"::group::mise ci test: {target.label}")
    start = time.monotonic()
    code = subprocess.run(ci_test.command(target), env=ci_test.env).returncode
    outcome = Outcome(target, code == 0, int(time.monotonic() - start))
    emit(f"::endgroup::\n{target.label}: {outcome.result} ({outcome.duration})")
    return outcome


# Targets running side by side would interleave line by line, so each one's
# output is held and printed as one group when it finishes.
def run_buffered(ci_test: CiTest, target: Target) -> Outcome:
    emit(f"started: {target.label}")
    start = time.monotonic()
    proc = subprocess.run(
        ci_test.command(target),
        env=ci_test.env,
        stdout=subprocess.PIPE,
        stderr=subprocess.STDOUT,
        encoding="utf-8",
        errors="replace",
    )
    outcome = Outcome(target, proc.returncode == 0, int(time.monotonic() - start))
    emit(
        "\n".join(
            [
                f"::group::mise ci test: {target.label}",
                proc.stdout.rstrip("\n"),
                "::endgroup::",
                f"{target.label}: {outcome.result} ({outcome.duration})",
            ]
        )
    )
    return outcome


def run_all(ci_test: CiTest, targets: tuple[Target, ...], concurrency: int) -> list[Outcome]:
    workers = min(concurrency, len(targets))
    if workers == 1:
        return [run_streamed(ci_test, target) for target in targets]
    with ThreadPoolExecutor(max_workers=workers) as pool:
        return list(pool.map(partial(run_buffered, ci_test), targets))


def summary_table(outcomes: list[Outcome]) -> str:
    rows = [f"| {o.target.label} | {o.result} | {o.duration} |" for o in outcomes]
    return "\n".join(
        ["## mise ci test", "", "| package | result | duration |", "| --- | --- | --- |", *rows]
    )


def append_step_summary(text: str) -> None:
    with open(os.environ["GITHUB_STEP_SUMMARY"], "a") as summary:
        summary.write(text + "\n")


def report(outcomes: list[Outcome]) -> None:
    table = summary_table(outcomes)
    emit(table)
    append_step_summary(table)
    failures = [o.target.label for o in outcomes if not o.passed]
    if failures:
        fail(f"failed packages: {' '.join(failures)}")


def main() -> None:
    targets = parse_targets(
        os.environ["PACKAGES"], os.environ["PACKAGE"], os.environ["PACKAGE_DIR"]
    )
    concurrency = parse_concurrency(os.environ["CONCURRENCY"])
    report(run_all(load_ci_test(), targets, concurrency))


if __name__ == "__main__":
    main()
