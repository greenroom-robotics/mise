//! End-to-end characterization suite: pins current behavior ahead of
//! refactoring.
//!
//! Runs the real `mise` binary in temp dirs against fixture trees, with
//! PATH-shim executables standing in for `gh`, `pixi` and `npx` (argv recorded,
//! canned stdout replayed) and real `git` operating on local temp repos only.
//! No network is touched anywhere. Golden files live under
//! `tests/e2e/fixtures/`; regenerate with `UPDATE_GOLDENS=1 cargo test`.
#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

// A root test target resolves bare `mod` declarations against tests/, hence
// the explicit paths.
#[path = "e2e/harness.rs"]
mod harness;

#[path = "e2e/ci_test.rs"]
mod ci_test;
#[path = "e2e/publish_at_version.rs"]
mod publish_at_version;
#[path = "e2e/recipes_pr.rs"]
mod recipes_pr;
#[path = "e2e/release.rs"]
mod release;
