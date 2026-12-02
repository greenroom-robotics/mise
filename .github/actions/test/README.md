# mise/.github/actions/test

One-liner CI step for pixi-native ROS package repos. Sets up the environment (GitHub App token, Azure login, pixi fork) and runs `mise ci test`.

`mise ci test` runs one or more `<env>:<task>` jobs per package (failing at the end, not fail-fast) and collects each package's JUnit XML from colcon's result locations under `build/` (`build/<pkg>/test_results/`, `build/<pkg>/pytest.xml`, and `*.xml` directly in `build/`) into `report-dir`, namespaced by env so jobs that share a `build/` dir don't overwrite each other's reports. By default it runs a single `default:test` job (the package's `default` pixi environment); pass the `jobs` input to fan out across environments (e.g. a Boost-Asio build variant and a lint env alongside the standard tests). The action then uploads `report-dir` as the `artifact-name` artifact (default `pixi-test-reports`) and publishes a rendered test-report check named `check-name` (default `Test Report`).

If the test task emits no JUnit XML (e.g. `cargo nextest`), report collection and the publish step are skipped silently — the action's success still reflects whether the tests passed.

## Usage

```yaml
jobs:
  test:
    runs-on: 2vcpu-ubuntu-2404
    steps:
      - uses: actions/checkout@v6
      - uses: greenroom-robotics/mise/.github/actions/test@v9
        with:
          gh-app-client-id: ${{ secrets.GH_APP_CLIENT_ID }}
          gh-app-private-key: ${{ secrets.GH_APP_PRIVATE_KEY }}
          azure-client-id: ${{ secrets.AZURE_CLIENT_ID }}
          azure-tenant-id: ${{ secrets.AZURE_TENANT_ID }}
          azure-subscription-id: ${{ secrets.AZURE_SUBSCRIPTION_ID }}
```

That's the whole workflow. Add `package` or `package-dir` inputs to filter or rename defaults, `report-dir` to change where JUnit XML is collected, or `artifact-name` and `check-name` to rename the uploaded artifact and the rendered report check.

### Testing several packages

`package` takes one or more package names and `package-dir` one or more dirs, both whitespace-separated (space or newline). Each name must be under exactly one of the dirs, as `<dir>/<name>/pixi.toml` or as a `<dir>/pixi.toml` whose `[package]` has that name, like a package at the repo root with `package-dir: .`. For example:

```yaml
      - uses: greenroom-robotics/mise/.github/actions/test@v9
        with:
          package: foo bar
          package-dir: libs packages
          concurrency: 2
          # ...secrets as above
```

Each package runs as its own `mise ci test`, and every package runs even when one fails. With `package` empty, each dir gets one `mise ci test` over every package under it. The step summary gets a result table with one row per run, and the step fails at the end listing the failed runs. With `concurrency` at 1 (the default) the runs go one at a time and each log streams live, so a job killed by its timeout keeps its log. Above 1 they run side by side and each log is printed when its run finishes.

### Running multiple environments

To fan out across environments — for example a standard build, a Boost-Asio build variant, and a lint env — pass `jobs` as newline-separated `<env>:<task>` pairs:

```yaml
      - uses: greenroom-robotics/mise/.github/actions/test@v9
        with:
          jobs: |
            default:test
            tests-boost:test
            lint:lint
          # ...secrets as above
```

Each line runs as a separate `pixi run -e <env> <task>`, and reports are collected under `<report-dir>/<package>/<env>/` so variants that share a `build/` dir don't clobber each other.

## Contract on the consumer

The consumer's workspace `pixi.toml` must define a `tests` environment with a `test` task (and any extra environments referenced via `jobs`). Example:

```toml
[feature.tests.dependencies]
pytest = "*"

[feature.tests.tasks]
test = "pytest packages/"

[environments]
tests = ["tests"]
```
