# mise/.github/actions/submodules

Inits the calling repo's git submodules, recursively and at depth 1, with a GitHub App installation token. Use it after `actions/checkout` in a repo whose packages build from submodule sources, such as a path dep into a vendored proto contract.

`actions/checkout`'s own `submodules:` input authenticates with `GITHUB_TOKEN`, which can read only the calling repo, so a private org submodule fails with a 404. This action mints an installation token for the repository owner instead. It maps both `https://github.com/` and `git@github.com:` remotes to the token URL through git's environment config (`GIT_CONFIG_COUNT`, needs git 2.31 or newer), so the URL form in `.gitmodules` does not matter. The rewrite lives only in the fetch step's environment. Nothing is written to `~/.gitconfig`, even when the fetch fails.

## Usage

```yaml
jobs:
  test:
    runs-on: 2vcpu-ubuntu-2604
    steps:
      - uses: actions/checkout@v6
      - uses: greenroom-robotics/mise/.github/actions/submodules@v9
        with:
          gh-app-client-id: ${{ secrets.GH_APP_CLIENT_ID }}
          gh-app-private-key: ${{ secrets.GH_APP_PRIVATE_KEY }}
      - uses: greenroom-robotics/mise/.github/actions/test@v9
        with:
          # ...
```
