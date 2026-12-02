import json
import os
import shutil
import subprocess
import sys
import threading
import time
import tomllib
from collections import Counter
from concurrent.futures import ThreadPoolExecutor
from dataclasses import dataclass
from functools import partial
from typing import NoReturn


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


def unique_words(raw: str, input_name: str) -> tuple[str, ...]:
    words = raw.split()
    repeated = [word for word, count in Counter(words).items() if count > 1]
    if repeated:
        fail(f"`{input_name}` lists {' '.join(repeated)} more than once")
    return tuple(words)


def parse_package_dirs(raw: str) -> tuple[str, ...]:
    dirs = unique_words(raw, "package-dir")
    if not dirs:
        fail("`package-dir` is empty")
    return dirs


def declares_package(manifest: str, name: str) -> bool:
    try:
        with open(manifest, "rb") as f:
            package = tomllib.load(f).get("package")
    except (OSError, tomllib.TOMLDecodeError):
        return False
    return isinstance(package, dict) and package.get("name") == name


def holds(package_dir: str, name: str) -> bool:
    return os.path.isfile(os.path.join(package_dir, name, "pixi.toml")) or declares_package(
        os.path.join(package_dir, "pixi.toml"), name
    )


def dirs_holding(name: str, dirs: tuple[str, ...]) -> list[str]:
    return [d for d in dirs if holds(d, name)]


def resolve(name: str, dirs: tuple[str, ...]) -> Package:
    match dirs_holding(name, dirs):
        case [package_dir]:
            return Package(name, package_dir)
        case []:
            fail(f"package {name!r} not found under {' or '.join(dirs)}")
        case found:
            fail(f"package {name!r} found under {' and '.join(found)}; names must be unique")


def parse_targets(package: str, package_dir: str) -> tuple[Target, ...]:
    dirs = parse_package_dirs(package_dir)
    names = unique_words(package, "package")
    if not names:
        return tuple(EveryPackage(d) for d in dirs)
    return tuple(resolve(name, dirs) for name in names)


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
    targets = parse_targets(os.environ["PACKAGE"], os.environ["PACKAGE_DIR"])
    concurrency = parse_concurrency(os.environ["CONCURRENCY"])
    report(run_all(load_ci_test(), targets, concurrency))


if __name__ == "__main__":
    main()
