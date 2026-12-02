import os
import re
import subprocess
import sys
from typing import NoReturn


def fail(message: str) -> NoReturn:
    print(f"::error::{message}", flush=True)
    sys.exit(1)


def parse_include(raw: str) -> str:
    globs = [glob.strip() for glob in re.split(r"[,\n]", raw) if glob.strip()]
    if not globs:
        fail("`include` is empty")
    return ",".join(globs)


def parse_flag(raw: str, input_name: str) -> bool:
    match raw:
        case "true":
            return True
        case "false":
            return False
        case _:
            fail(f"`{input_name}` must be true or false, got {raw!r}")


# git-lfs overrides lfs.fetchinclude and lfs.fetchexclude independently, so
# --include alone leaves a configured fetchexclude in force. --exclude= clears
# every configured exclude, targeted ones too, so it stays opt-in.
def pull_command(include: str, ignore_config_exclude: bool) -> list[str]:
    exclude = ["--exclude="] if ignore_config_exclude else []
    return ["git", "lfs", "pull", f"--include={include}", *exclude]


def main() -> None:
    include = parse_include(os.environ["INCLUDE"])
    ignore_config_exclude = parse_flag(
        os.environ["IGNORE_CONFIG_EXCLUDE"], "ignore-config-exclude"
    )
    command = pull_command(include, ignore_config_exclude)
    print(" ".join(command), flush=True)
    sys.exit(subprocess.run(command).returncode)


if __name__ == "__main__":
    main()
