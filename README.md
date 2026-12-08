# mise

Build and release automation for Greenroom's conda/pixi ROS packaging: the `mise` CLI plus the composite GitHub Actions that wrap it.

## CLI

```
mise ci            # test, build, and release pixi-native ROS package repos
```

`mise ci` also carries the semantic-release hook callbacks (`prepare`, `publish`, `recipes-pr`, …). They exist for semantic-release to invoke, not for you to run by hand.

`mise ci publish-at-version` releases packages at a version chosen outside the repo. It commits the version bump on top of the commit the release was built from, tags `<pkg>@<version>`, brings that commit into the branch, and opens the recipes PR. With `--no-recipes-pr` it stops after the push. In GitHub Actions it sets the step outputs `tags` and `commit`.

## Actions

Each is a composite action under `.github/actions/`, versioned with the repo (`@v9`):

| action | purpose |
| --- | --- |
| `setup` | GitHub App token, Azure credentials, the Greenroom pixi fork, and the pinned `mise` CLI. Use this to build custom workflows. |
| `test` | `mise ci test` |
| `submodules` | init the repo's git submodules with a GitHub App token, so private org submodules work |
| `lfs` | pull only the Git LFS objects that match a set of globs |
| `lint` | `prek run --all-files` via `pixi exec` with prek and the `lint-tools-meta` conda package; no pixi workspace needed |
| `build` | `mise ci build`, emitting `.conda` artifacts under `$RUNNER_TEMP/conda-bld` |
| `release` | `mise ci release` (semantic-release) |
| `recipes-pr` | open/update the conda recipe PR for the `<pkg>@<version>` tags a deb release just cut |
| `bump-pixi` | `mise ci publish-at-version --no-recipes-pr` on the checked-out HEAD, for the given pixi.toml paths, then fast-forward the checkout to the bump commit — pair with `recipes-pr` |
| `publish-at-version` | `mise ci publish-at-version`: release packages at an externally-chosen version and open the recipes PR, in one step |
| `discover` | find per-package pixi workspaces and emit a `paths-filter` map keyed by package |

### Reusable workflow: publish-at-version

`.github/workflows/publish-at-version.yml` runs the `publish-at-version` action on its own runner: it checks out the calling commit and releases the packages its `packages` globs select at `version`. The calling workflow must grant `contents: write` and `id-token: write`.

```yaml
jobs:
  cli:
    needs: [version]
    uses: greenroom-robotics/mise/.github/workflows/publish-at-version.yml@v9
    with:
      version: ${{ needs.version.outputs.version }}
      packages: |
        libs/my_cli
        libs/my_config*
    secrets: inherit
```

Optional inputs: `runs-on` (default `ubuntu-latest`), `recipes-repo`, `lfs-packages`. Outputs: `tags` and `commit`.

## Development

```sh
cargo test
cargo run -- --help
```

Releases are cut by semantic-release.

## Version files

A release writes the new version into every version file of a package and commits the files it bumped. The package's `pixi.toml` is always one. These are found without configuration:

- the crate that `[package.build]` builds: its `Cargo.toml` and its entry in the closest `Cargo.lock` at or above it, searching no higher than the first directory that holds `.git`. Both get the full `X.Y.Z` and any prerelease. A virtual workspace `Cargo.toml` is skipped, and a version inherited from the workspace is an error.
- a `package.xml` beside `pixi.toml`, set to `X.Y.Z` with any prerelease dropped.
- a `pyproject.toml` beside `pixi.toml` with a static `[project].version` or `[tool.poetry].version`, set as a PEP 440 version (`1.2.0-alpha.3` becomes `1.2.0a3`, `1.2.0-next.1` becomes `1.2.0.dev1`). A prerelease other than `label` or `label.N` is an error. A `pyproject.toml` with neither, such as one listing `version` in `[project].dynamic`, is skipped.

List any other files in `pixi.toml`, relative to its directory:

```toml
[tool.mise]
version-files = ["crates/my-crate/Cargo.toml", "python/setup.py"]
```

Each must be a `Cargo.toml`, `pyproject.toml`, `setup.py` or `package.xml` inside the repository, and must hold a version. A listed `Cargo.toml` brings its `Cargo.lock` entry with it. A `setup.py` gets the same PEP 440 version as a `pyproject.toml`, and must have exactly one `version=` set to a single- or double-quoted string literal.

When `mise ci release` releases one package, every version file must be inside the directory it runs from.
