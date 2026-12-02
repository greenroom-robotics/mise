# mise/.github/actions/lfs

Pulls the Git LFS objects that match `include` and leaves every other LFS file as its pointer. Use it after `actions/checkout` in a repo with LFS test fixtures.

`actions/checkout` with `lfs: true` downloads the repo's whole LFS store. This action downloads only the files a job reads, so a job whose files have no LFS objects downloads nothing.

## Usage

```yaml
jobs:
  test:
    runs-on: 2vcpu-ubuntu-2404
    steps:
      - uses: actions/checkout@v6
      - uses: greenroom-robotics/mise/.github/actions/lfs@v9
        with:
          include: |
            packages/foo/**
            packages/shared_fixtures/**
      - uses: greenroom-robotics/mise/.github/actions/test@v9
        with:
          package: foo
          # ...
```

`include` takes git-lfs include globs, comma- or newline-separated, and must name at least one. A glob can point anywhere in the repo, not only into a package, for example `data/**` for fixtures at the repo root.

### Repos with a `.lfsconfig` fetchexclude

git-lfs overrides `lfs.fetchinclude` and `lfs.fetchexclude` independently. `include` sets only the first, so a `fetchexclude` in the repo's `.lfsconfig` still applies, and a repo with `fetchexclude = *` pulls nothing. Set `ignore-config-exclude: true` to pass `--exclude=` as well, so `include` alone decides what is pulled:

```yaml
      - uses: greenroom-robotics/mise/.github/actions/lfs@v9
        with:
          include: data/**
          ignore-config-exclude: true
```

Use it only when `fetchexclude` is a blanket `*`, set to stop local auto-fetch. Where `fetchexclude` names specific paths, it usually keeps large artefacts off CI, and `ignore-config-exclude` would download them on every job.
