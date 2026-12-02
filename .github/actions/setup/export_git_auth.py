"""Route every https://github.com/ URL through the App token for the rest of the job.

The rewrite is git environment config exported via GITHUB_ENV, so it ends with
the job and nothing is written to ~/.gitconfig.
"""

from __future__ import annotations

import os
from typing import Mapping, NamedTuple

GITHUB_URL = "https://github.com/"


class ConfigEntry(NamedTuple):
    key: str
    value: str


def read_entries(env: Mapping[str, str]) -> list[ConfigEntry]:
    count = int(env.get("GIT_CONFIG_COUNT") or 0)
    return [
        ConfigEntry(env[f"GIT_CONFIG_KEY_{i}"], env[f"GIT_CONFIG_VALUE_{i}"]) for i in range(count)
    ]


def rewrites_github(entry: ConfigEntry) -> bool:
    key = entry.key.lower()
    return key.startswith("url.") and key.endswith(".insteadof") and entry.value == GITHUB_URL


# On equal-length insteadOf matches git uses the first rule, so a second rule
# for the same URL would never apply. Replace it instead.
def upsert(entries: list[ConfigEntry], rule: ConfigEntry) -> list[ConfigEntry]:
    index = next((i for i, e in enumerate(entries) if rewrites_github(e)), len(entries))
    return entries[:index] + [rule] + entries[index + 1 :]


def env_lines(entries: list[ConfigEntry]) -> list[str]:
    lines = [f"GIT_CONFIG_COUNT={len(entries)}"]
    for i, entry in enumerate(entries):
        lines += [f"GIT_CONFIG_KEY_{i}={entry.key}", f"GIT_CONFIG_VALUE_{i}={entry.value}"]
    return lines


def main() -> None:
    token = os.environ["GH_TOKEN"]
    rule = ConfigEntry(f"url.https://x-access-token:{token}@github.com/.insteadOf", GITHUB_URL)
    entries = upsert(read_entries(os.environ), rule)
    with open(os.environ["GITHUB_ENV"], "a") as github_env:
        github_env.writelines(f"{line}\n" for line in env_lines(entries))


if __name__ == "__main__":
    main()
