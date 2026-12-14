use super::*;
use crate::types::{GithubRepoUrl, PackageName, ReleaseTag, Sha40, Version};

fn pkg(s: &str) -> PackageName {
    PackageName::new(s).unwrap()
}

fn ver(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn sha(s: &str) -> Sha40 {
    Sha40::new(s).unwrap()
}

fn url(s: &str) -> GithubRepoUrl {
    GithubRepoUrl::parse_remote(s).unwrap()
}

fn entry<'a>(
    package: &'a PackageName,
    repo: &'a GithubRepoUrl,
    version: &'a Version,
    tag: &'a ReleaseTag,
) -> Entry<'a> {
    Entry {
        package,
        url: repo,
        tag,
        version,
        subdir: None,
    }
}

fn foo_entry() -> (PackageName, GithubRepoUrl, Version, ReleaseTag) {
    let (package, version) = (pkg("foo"), ver("1.2.3"));
    let tag = ReleaseTag::new(&package, &version);
    (
        package,
        url("https://github.com/example/foo.git"),
        version,
        tag,
    )
}

#[test]
fn upsert_into_empty_yields_fresh_block() {
    let (p, u, v, t) = foo_entry();
    let out = upsert_text("", &entry(&p, &u, &v, &t));
    assert_eq!(
        out,
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n"
    );
}

#[test]
fn upsert_appends_new_entry_with_blank_line_separator() {
    let (p, u, v, t) = foo_entry();
    let existing = "bar:\n  url: https://example.invalid/bar.git\n  tag: 0.1.0\n  version: 0.1.0\n";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.starts_with(existing));
    assert!(out.contains("\n\nfoo:\n"));
    assert!(out.ends_with(
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n"
    ));
}

#[test]
fn upsert_replaces_existing_block_in_place() {
    let (p, u, v, t) = foo_entry();
    let existing = "\
foo:
  url: https://github.com/example/foo.git
  tag: 1.0.0
  version: 1.0.0
bar:
  url: https://example.invalid/bar.git
  tag: 0.1.0
  version: 0.1.0
";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.contains(
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n"
    ));
    assert!(out.contains(
        "bar:\n  url: https://example.invalid/bar.git\n  tag: 0.1.0\n  version: 0.1.0\n"
    ));
    // No duplicate foo: line
    assert_eq!(
        out.matches("\nfoo:").count() + usize::from(out.starts_with("foo:")),
        1
    );
}

#[test]
fn upsert_preserves_comments_outside_the_block() {
    let (p, u, v, t) = foo_entry();
    let existing = "\
# Top of file comment
foo:
  url: https://github.com/example/foo.git
  tag: 1.0.0
  version: 1.0.0

# Notes about bar — important context
bar:
  url: https://example.invalid/bar.git
  tag: 0.1.0
  version: 0.1.0
";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.contains("# Top of file comment"));
    assert!(out.contains("# Notes about bar — important context"));
}

#[test]
fn upsert_keeps_unowned_fields_and_writes_real_tag() {
    let (p, u, v, t) = foo_entry();
    let existing = "\
foo:
  url: https://github.com/example/foo.git
  tag: foo@1.0.0
  version: 1.0.0
  additional_folder: packages/foo
  manifest_file: package.xml
bar:
  url: https://example.invalid/bar.git
  tag: 0.1.0
  version: 0.1.0
";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.starts_with(
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n  \
         additional_folder: packages/foo\n  manifest_file: package.xml\nbar:\n"
    ));
    assert!(out.contains("bar:\n  url: https://example.invalid/bar.git"));
}

#[test]
fn upsert_keeps_existing_url_casing_for_the_same_repo() {
    let (p, u, v, t) = foo_entry();
    let existing =
        "foo:\n  url: https://github.com/Example/Foo.git\n  tag: foo@1.0.0\n  version: 1.0.0\n";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert_eq!(
        out,
        "foo:\n  url: https://github.com/Example/Foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n"
    );
}

#[test]
fn upsert_rewrites_url_pointing_at_another_repo() {
    let (p, u, v, t) = foo_entry();
    let existing =
        "foo:\n  url: https://github.com/example/moved.git\n  tag: foo@1.0.0\n  version: 1.0.0\n";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.contains("url: https://github.com/example/foo.git\n"));
}

#[test]
fn upsert_adds_additional_folder_to_existing_entry_lacking_it() {
    let (p, u, v, t) = foo_entry();
    let existing = "foo:\n  url: https://github.com/example/foo.git\n  tag: v1.0.0\n  version: 1.0.0\n\nbar:\n  url: x\n";
    let out = upsert_text(
        existing,
        &Entry {
            subdir: Some("sub/foo"),
            ..entry(&p, &u, &v, &t)
        },
    );
    assert_eq!(
        out,
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n  \
         additional_folder: sub/foo\n\nbar:\n  url: x\n"
    );
}

#[test]
fn upsert_new_entry_in_subdirectory_sets_additional_folder() {
    let (p, u, v, t) = foo_entry();
    let out = upsert_text(
        "",
        &Entry {
            subdir: Some("sub/foo"),
            ..entry(&p, &u, &v, &t)
        },
    );
    assert_eq!(
        out,
        "foo:\n  url: https://github.com/example/foo.git\n  tag: foo@1.2.3\n  version: 1.2.3\n  \
         additional_folder: sub/foo\n"
    );
}

#[test]
fn upsert_updates_a_block_whose_body_continues_past_a_column_zero_comment() {
    let (p, u, v, t) = foo_entry();
    // The reader (`field_of`) and the writer (`section_bounds`) must agree
    // that `# a note` is interior here: if the writer stopped at the comment
    // it would splice in a fresh block and strand the old `version:` beside
    // it, and the reader would keep reporting the stale value.
    let existing = "\
foo:
  url: https://github.com/example/foo.git
  tag: 1.0.0
# a note
  version: 1.0.0
bar:
  url: https://example.invalid/bar.git
  tag: 0.1.0
";
    assert_eq!(
        yaml_block::field_of(existing, "foo", "version"),
        Some("1.0.0")
    );

    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert_eq!(
        out,
        "\
foo:
  url: https://github.com/example/foo.git
  tag: foo@1.2.3
# a note
  version: 1.2.3
bar:
  url: https://example.invalid/bar.git
  tag: 0.1.0
"
    );
    assert_eq!(yaml_block::field_of(&out, "foo", "version"), Some("1.2.3"));
    assert_eq!(out.matches("version:").count(), 1);
}

#[test]
fn upsert_keeps_a_comment_that_captions_the_next_block() {
    let (p, u, v, t) = foo_entry();
    let existing = "\
foo:
  url: https://github.com/example/foo.git
  tag: 1.0.0
# vendored fork — do not bump
bar:
  url: https://example.invalid/bar.git
";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert!(out.contains("# vendored fork — do not bump\nbar:\n"));
    assert!(out.contains("  tag: foo@1.2.3\n"));
}

#[test]
fn upsert_reemits_crlf_line_endings() {
    let (p, u, v, t) = foo_entry();
    let existing = "foo:\r\n  url: old\r\n  tag: 0.1.0\r\nbar:\r\n  url: keep\r\n";
    let out = upsert_text(existing, &entry(&p, &u, &v, &t));
    assert_eq!(
        out,
        "foo:\r\n  url: https://github.com/example/foo.git\r\n  tag: foo@1.2.3\r\n  \
         version: 1.2.3\r\nbar:\r\n  url: keep\r\n"
    );
}

const VENDORED_FIXTURE: &str = r"# yaml-language-server: $schema=https://example.com/schema.json
#
# Vendor recipe for foo — header comment must survive.

package:
  name: foo
  version: 1.2.3

source:
  git: https://github.com/example/foo.git
  rev: 4bcfd421c52387b3f7872b23e60059e521176f35

build:
  number: 2
  script: ${{ '$RECIPE_DIR/build.sh' }}

requirements:
  host:
    - bar ==1.1.3
";

#[test]
fn vendored_updates_version_rev_and_resets_build_number() {
    let out = mutate_vendored_recipe(
        VENDORED_FIXTURE,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap();
    assert!(out.contains("  version: 1.3.0"));
    assert!(out.contains("  rev: 1111111111111111111111111111111111111111"));
    assert!(out.contains("  number: 0"));
    assert!(out.contains("# Vendor recipe for foo — header comment must survive."));
    assert!(out.contains("  script: ${{ '$RECIPE_DIR/build.sh' }}"));
    assert!(out.contains("    - bar ==1.1.3"));
    assert!(out.contains("  name: foo"));
}

#[test]
fn vendored_noop_when_version_and_rev_match() {
    let out = mutate_vendored_recipe(
        VENDORED_FIXTURE,
        &ver("1.2.3"),
        &sha("4bcfd421c52387b3f7872b23e60059e521176f35"),
    )
    .unwrap();
    assert_eq!(out, VENDORED_FIXTURE);
}

#[test]
fn vendored_keeps_build_number_when_version_unchanged() {
    // Same version, new rev (re-tag): rev updates, number stays manual.
    let out = mutate_vendored_recipe(
        VENDORED_FIXTURE,
        &ver("1.2.3"),
        &sha("2222222222222222222222222222222222222222"),
    )
    .unwrap();
    assert!(out.contains("  rev: 2222222222222222222222222222222222222222"));
    assert!(out.contains("  number: 2"));
}

#[test]
fn vendored_errors_when_rev_missing() {
    let no_rev = VENDORED_FIXTURE.replace("  rev: 4bcfd421c52387b3f7872b23e60059e521176f35\n", "");
    let err = mutate_vendored_recipe(
        &no_rev,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("source.rev"));
}

#[test]
fn vendored_errors_when_version_missing() {
    let no_version = VENDORED_FIXTURE.replace("  version: 1.2.3\n", "");
    let err = mutate_vendored_recipe(
        &no_version,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("package.version"));
}

#[test]
fn vendored_errors_when_build_number_missing() {
    let no_number = VENDORED_FIXTURE.replace("  number: 2\n", "");
    let err = mutate_vendored_recipe(
        &no_number,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("build.number"));
}

#[test]
fn vendored_errors_on_templated_version() {
    let templated = VENDORED_FIXTURE.replace("  version: 1.2.3\n", "  version: ${{ some_var }}\n");
    let err = mutate_vendored_recipe(
        &templated,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap_err();
    assert!(err.to_string().contains("templated"));
}

#[test]
fn vendored_preserves_trailing_newline() {
    let out = mutate_vendored_recipe(
        VENDORED_FIXTURE,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap();
    assert!(out.ends_with('\n'));
}

#[test]
fn vendored_reemits_crlf_line_endings() {
    let crlf = VENDORED_FIXTURE.replace('\n', "\r\n");
    let out = mutate_vendored_recipe(
        &crlf,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap();
    // Every LF is still part of a CRLF pair — no line was silently converted.
    assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
    assert!(out.contains("  version: 1.3.0\r\n"));
    // A no-op edit is byte-exact.
    let noop = mutate_vendored_recipe(
        &out,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap();
    assert_eq!(noop, out);
}

#[test]
fn vendored_preserves_a_missing_trailing_newline() {
    let no_nl = VENDORED_FIXTURE.trim_end_matches('\n');
    let out = mutate_vendored_recipe(
        no_nl,
        &ver("1.3.0"),
        &sha("1111111111111111111111111111111111111111"),
    )
    .unwrap();
    assert!(!out.ends_with('\n'));
}

const PIXI_FIXTURE: &str = "\
# Header comment must survive.
packages:
  - name: alpha
    url: https://github.com/example/alpha
    ref: main

  - name: beta
    url: https://github.com/example/beta.git
    rev: 1111111111111111111111111111111111111111
    subdir: packages/beta

  - name: gamma
    url: https://github.com/example/gamma
    rev: 2222222222222222222222222222222222222222
";

#[test]
fn pixi_replaces_ref_with_rev_on_existing_entry() {
    let out = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("alpha"),
        &url("https://github.com/example/alpha.git"),
        &sha("3333333333333333333333333333333333333333"),
        None,
        false,
    );
    assert!(!out.contains("ref: main"));
    assert!(out.contains("rev: 3333333333333333333333333333333333333333"));
    assert!(out.contains("url: https://github.com/example/alpha.git"));
    assert!(out.contains("subdir: packages/beta"));
    assert!(out.contains("# Header comment"));
}

#[test]
fn pixi_updates_subdir_when_passed() {
    let out = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("beta"),
        &url("https://github.com/example/beta.git"),
        &sha("4444444444444444444444444444444444444444"),
        Some("packages/beta-new"),
        false,
    );
    assert!(out.contains("subdir: packages/beta-new"));
    assert!(!out.contains("subdir: packages/beta\n"));
    assert!(out.contains("rev: 4444444444444444444444444444444444444444"));
}

#[test]
fn pixi_lfs_is_authoritative_on_existing_and_new_entries() {
    let on = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("beta"),
        &url("https://github.com/example/beta.git"),
        &sha("4444444444444444444444444444444444444444"),
        Some("packages/beta"),
        true,
    );
    assert!(on.contains("    lfs: true"));

    let off = mutate_pixi_entry(
        &on,
        &pkg("beta"),
        &url("https://github.com/example/beta.git"),
        &sha("4444444444444444444444444444444444444444"),
        Some("packages/beta"),
        false,
    );
    assert!(!off.contains("lfs:"));

    let appended = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("delta"),
        &url("https://github.com/example/delta.git"),
        &sha("5555555555555555555555555555555555555555"),
        None,
        true,
    );
    assert!(appended.contains("- name: delta"));
    assert!(appended.contains("    lfs: true"));
}

#[test]
fn pixi_appends_new_entry_when_absent() {
    let out = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("delta"),
        &url("https://github.com/example/delta.git"),
        &sha("5555555555555555555555555555555555555555"),
        Some("packages/delta"),
        false,
    );
    assert!(out.contains("- name: alpha"));
    assert!(out.contains("- name: delta"));
    assert!(out.contains("url: https://github.com/example/delta.git"));
    assert!(out.contains("rev: 5555555555555555555555555555555555555555"));
    assert!(out.contains("subdir: packages/delta"));
}

#[test]
fn pixi_appends_without_subdir() {
    let out = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("epsilon"),
        &url("https://github.com/example/epsilon"),
        &sha("6666666666666666666666666666666666666666"),
        None,
        false,
    );
    assert!(out.contains("- name: epsilon"));
    assert!(!out.lines().any(|l| l.trim() == "subdir:"));
}

#[test]
fn pixi_reemits_crlf_line_endings() {
    let crlf = PIXI_FIXTURE.replace('\n', "\r\n");
    let out = mutate_pixi_entry(
        &crlf,
        &pkg("alpha"),
        &url("https://github.com/example/alpha.git"),
        &sha("3333333333333333333333333333333333333333"),
        None,
        false,
    );
    assert_eq!(out.matches('\n').count(), out.matches("\r\n").count());
    assert!(out.contains("    rev: 3333333333333333333333333333333333333333\r\n"));
    // Only alpha's lines differ; the rest of the file is byte-identical.
    assert!(out.ends_with("  - name: gamma\r\n    url: https://github.com/example/gamma\r\n    rev: 2222222222222222222222222222222222222222\r\n"));
}

#[test]
fn pixi_preserves_a_missing_trailing_newline() {
    let no_nl = PIXI_FIXTURE.trim_end_matches('\n');
    let out = mutate_pixi_entry(
        no_nl,
        &pkg("alpha"),
        &url("https://github.com/example/alpha.git"),
        &sha("3333333333333333333333333333333333333333"),
        None,
        false,
    );
    assert!(!out.ends_with('\n'));
}

#[test]
fn pixi_preserves_tab_indented_sub_keys_it_does_not_own() {
    let text = "packages:\n  - name: alpha\n    url: old\n\tcomment_key: kept\n    rev: aaaa\n";
    let out = mutate_pixi_entry(
        text,
        &pkg("alpha"),
        &url("https://github.com/example/alpha.git"),
        &sha("bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb"),
        None,
        false,
    );
    assert!(out.contains("\tcomment_key: kept\n"));
    assert!(out.contains("    url: https://github.com/example/alpha.git\n"));
    assert!(out.contains("    rev: bbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbbb\n"));
}

#[test]
fn pixi_preserves_blank_line_between_items() {
    // After mutating `alpha`, the blank line that originally separated it
    // from the next item must remain between items, NOT migrate inside
    // alpha's block.
    let out = mutate_pixi_entry(
        PIXI_FIXTURE,
        &pkg("alpha"),
        &url("https://github.com/example/alpha.git"),
        &sha("7777777777777777777777777777777777777777"),
        None,
        false,
    );
    let lines: Vec<&str> = out.lines().collect();
    let alpha_idx = lines
        .iter()
        .position(|l| l.trim() == "- name: alpha")
        .unwrap();
    let beta_idx = lines
        .iter()
        .position(|l| l.trim() == "- name: beta")
        .unwrap();
    let alpha_block_end = lines[alpha_idx + 1..beta_idx]
        .iter()
        .position(|l| l.trim().is_empty())
        .map_or(beta_idx, |p| alpha_idx + 1 + p);
    for line in &lines[alpha_idx + 1..alpha_block_end] {
        assert!(
            !line.trim().is_empty(),
            "alpha block should be contiguous, got blank inside: {out}"
        );
    }
    assert!(
        lines[alpha_block_end..beta_idx]
            .iter()
            .any(|l| l.trim().is_empty()),
        "blank line between items lost: {out}"
    );
}

fn write(root: &std::path::Path, rel: &str, body: &str) {
    let p = root.join(rel);
    std::fs::create_dir_all(p.parent().unwrap()).unwrap();
    std::fs::write(p, body).unwrap();
}

/// Route then apply, the pair a release actually runs. Returns the file the
/// target writes and the pin it replaced.
fn route_and_apply(
    root: &std::path::Path,
    package: &PackageName,
    url: &GithubRepoUrl,
    version: &Version,
    sha: &Sha40,
    subdir: Option<&str>,
) -> color_eyre::eyre::Result<(std::path::PathBuf, Option<OldRef>)> {
    let target = route(
        root,
        package,
        url,
        version,
        sha,
        PixiEntryOpts { subdir, lfs: false },
    )?;
    let path = target.rel_path();
    Ok((path, apply(root, &target)?))
}

#[test]
fn release_patches_vendored_recipe_when_present() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/vendor_recipes/is-core/recipe.yaml",
        "package:\n  name: is-core\n  version: 1.0.0\n\nsource:\n  git: https://github.com/example/is-core.git\n  rev: 0000000000000000000000000000000000000000\n\nbuild:\n  number: 2\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("is-core"),
        &url("https://github.com/example/is-core.git"),
        &ver("1.1.0"),
        &sha("1111111111111111111111111111111111111111"),
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/vendor_recipes/is-core/recipe.yaml")
    );
    assert_eq!(
        old_ref,
        Some(OldRef::Rev(
            "0000000000000000000000000000000000000000".into()
        ))
    );
    let out =
        std::fs::read_to_string(root.join("shared/vendor_recipes/is-core/recipe.yaml")).unwrap();
    assert!(
        out.contains("version: 1.1.0")
            && out.contains("rev: 1111111111111111111111111111111111111111")
            && out.contains("number: 0")
    );
}

#[test]
fn release_updates_existing_pixi_native_entry() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/pixi_native_packages.yaml",
        "rebuild_epoch: 0\n\npackages:\n  - name: mise\n    url: https://github.com/greenroom-robotics/mise\n    rev: 0000000000000000000000000000000000000000\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("mise"),
        &url("https://github.com/greenroom-robotics/mise"),
        &ver("4.4.0"),
        &sha("2222222222222222222222222222222222222222"),
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/pixi_native_packages.yaml")
    );
    assert_eq!(
        old_ref,
        Some(OldRef::Rev(
            "0000000000000000000000000000000000000000".into()
        ))
    );
    let out = std::fs::read_to_string(root.join("shared/pixi_native_packages.yaml")).unwrap();
    assert!(out.contains("rev: 2222222222222222222222222222222222222222"));
    assert!(
        !root
            .join("shared/rosdistro_additional_recipes.yaml")
            .exists()
    );
}

#[test]
fn release_updates_existing_rosdistro_entry() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/pixi_native_packages.yaml",
        "rebuild_epoch: 0\n\npackages:\n",
    );
    write(
        root,
        "shared/rosdistro_additional_recipes.yaml",
        "foo_pkg:\n  url: https://github.com/example/foo_pkg.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("foo_pkg"),
        &url("https://github.com/example/foo_pkg.git"),
        &ver("0.2.0"),
        &sha("3333333333333333333333333333333333333333"),
        Some("packages/foo_pkg"),
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/rosdistro_additional_recipes.yaml")
    );
    assert_eq!(old_ref, Some(OldRef::Tag("0.1.0".into())));
    let out =
        std::fs::read_to_string(root.join("shared/rosdistro_additional_recipes.yaml")).unwrap();
    assert!(out.contains("tag: foo_pkg@0.2.0") && out.contains("version: 0.2.0"));
    assert!(out.contains("additional_folder: packages/foo_pkg"));
}

#[test]
fn release_defaults_brand_new_package_to_pixi_native() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/pixi_native_packages.yaml",
        "rebuild_epoch: 0\n\npackages:\n  - name: existing\n    url: https://example.invalid/existing\n    rev: 0000000000000000000000000000000000000000\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("newpkg"),
        &url("https://github.com/example/newpkg.git"),
        &ver("1.0.0"),
        &sha("4444444444444444444444444444444444444444"),
        Some("packages/newpkg"),
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/pixi_native_packages.yaml")
    );
    assert_eq!(old_ref, None);
    let out = std::fs::read_to_string(root.join("shared/pixi_native_packages.yaml")).unwrap();
    assert!(out.contains("- name: newpkg"));
    assert!(out.contains("rev: 4444444444444444444444444444444444444444"));
    assert!(out.contains("subdir: packages/newpkg"));
}

#[test]
fn release_errors_when_pixi_native_absent() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    let err = route_and_apply(
        root,
        &pkg("newpkg"),
        &url("https://github.com/example/newpkg.git"),
        &ver("1.0.0"),
        &sha("5555555555555555555555555555555555555555"),
        None,
    )
    .unwrap_err();
    assert!(err.to_string().contains("shared/pixi_native_packages.yaml"));
}

#[test]
fn release_updates_rosdistro_entry_without_a_pixi_native_listing() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/rosdistro_additional_recipes.yaml",
        "foo_pkg:\n  url: https://github.com/example/foo_pkg.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("foo_pkg"),
        &url("https://github.com/example/foo_pkg.git"),
        &ver("0.2.0"),
        &sha("3333333333333333333333333333333333333333"),
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/rosdistro_additional_recipes.yaml")
    );
    assert_eq!(old_ref, Some(OldRef::Tag("0.1.0".into())));
}

#[test]
fn release_resolves_hyphenated_vendored_dir() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/vendor_recipes/deepstream-extensions/recipe.yaml",
        "package:\n  name: deepstream-extensions\n  version: 1.0.1\n\nsource:\n  git: https://github.com/example/pp.git\n  rev: 0000000000000000000000000000000000000000\n\nbuild:\n  number: 0\n",
    );
    // Called with the underscore ROS/tag name; must resolve the hyphen dir.
    let (path, _old_ref) = route_and_apply(
        root,
        &pkg("deepstream_extensions"),
        &url("https://github.com/example/pp.git"),
        &ver("1.1.0"),
        &sha("1111111111111111111111111111111111111111"),
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/vendor_recipes/deepstream-extensions/recipe.yaml")
    );
    let out = std::fs::read_to_string(
        root.join("shared/vendor_recipes/deepstream-extensions/recipe.yaml"),
    )
    .unwrap();
    assert!(out.contains("version: 1.1.0"));
    assert!(out.contains("rev: 1111111111111111111111111111111111111111"));
    assert!(out.contains("number: 0"));
}

#[test]
fn route_picks_pixi_native_over_rosdistro_when_both_list_the_package() {
    // A package that got migrated keeps its stale rosdistro block; the
    // pixi-native entry wins.
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/pixi_native_packages.yaml",
        "packages:\n  - name: both\n    url: https://github.com/example/both\n    rev: 0000000000000000000000000000000000000000\n",
    );
    write(
        root,
        "shared/rosdistro_additional_recipes.yaml",
        "both:\n  url: https://github.com/example/both.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    let target = route(
        root,
        &pkg("both"),
        &url("https://github.com/example/both.git"),
        &ver("0.2.0"),
        &sha("1111111111111111111111111111111111111111"),
        PixiEntryOpts {
            subdir: None,
            lfs: false,
        },
    )
    .unwrap();
    assert!(matches!(target, ReleaseTarget::PixiNative { .. }));
    assert_eq!(
        target.rel_path(),
        std::path::Path::new("shared/pixi_native_packages.yaml")
    );
    assert!(
        std::fs::read_to_string(root.join("shared/rosdistro_additional_recipes.yaml"))
            .unwrap()
            .contains("tag: 0.1.0")
    );
}

#[test]
fn route_carries_only_the_facts_its_arm_records() {
    // The vendored recipe keeps its own source.git, so no url or tag reaches
    // the target; only the version and the sha it pins do.
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/vendor_recipes/vend/recipe.yaml",
        "package:\n  name: vend\n  version: 1.0.0\n\nsource:\n  rev: 0000000000000000000000000000000000000000\n\nbuild:\n  number: 0\n",
    );
    let target = route(
        root,
        &pkg("vend"),
        &url("https://github.com/example/vend.git"),
        &ver("1.1.0"),
        &sha("1111111111111111111111111111111111111111"),
        PixiEntryOpts {
            subdir: Some("packages/vend"),
            lfs: false,
        },
    )
    .unwrap();
    assert_eq!(
        target,
        ReleaseTarget::Vendored {
            recipe_rel: std::path::PathBuf::from("shared/vendor_recipes/vend/recipe.yaml"),
            version: ver("1.1.0"),
            sha: sha("1111111111111111111111111111111111111111"),
        }
    );
}

/// The route of `pkg_a` in a recipes repo holding `files`.
fn classify_with(files: &[(&str, &str)]) -> color_eyre::eyre::Result<RecipeRoute> {
    let td = tempfile::TempDir::new().unwrap();
    for (rel, body) in files {
        write(td.path(), rel, body);
    }
    classify(td.path(), &pkg("pkg_a"))
}

#[test]
fn classify_follows_routing_precedence() {
    let pixi_native_listed = (
        "shared/pixi_native_packages.yaml",
        "packages:\n  - name: pkg_a\n    url: https://github.com/example/pkg_a\n    rev: 0000000000000000000000000000000000000000\n",
    );
    let pixi_native_empty = ("shared/pixi_native_packages.yaml", "packages:\n");
    let rosdistro_listed = (
        "shared/rosdistro_additional_recipes.yaml",
        "pkg_a:\n  url: https://github.com/example/pkg_a.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    let vendored = (
        "shared/vendor_recipes/pkg-a/recipe.yaml",
        "package:\n  name: pkg-a\n",
    );

    let vendored_route = RecipeRoute::Vendored {
        recipe_rel: std::path::PathBuf::from("shared/vendor_recipes/pkg-a/recipe.yaml"),
    };

    assert_eq!(
        classify_with(&[vendored, pixi_native_listed, rosdistro_listed]).unwrap(),
        vendored_route,
    );
    assert_eq!(classify_with(&[vendored]).unwrap(), vendored_route);
    assert_eq!(
        classify_with(&[pixi_native_empty, rosdistro_listed]).unwrap(),
        RecipeRoute::Rosdistro
    );
    assert_eq!(
        classify_with(&[rosdistro_listed]).unwrap(),
        RecipeRoute::Rosdistro
    );
    assert!(matches!(
        classify_with(&[pixi_native_listed, rosdistro_listed]).unwrap(),
        RecipeRoute::PixiNative(_)
    ));
    assert!(matches!(
        classify_with(&[pixi_native_empty]).unwrap(),
        RecipeRoute::PixiNative(_)
    ));
}

#[test]
fn classify_errors_when_an_unlisted_package_has_no_pixi_native_listing() {
    let rosdistro_other = (
        "shared/rosdistro_additional_recipes.yaml",
        "other:\n  url: https://github.com/example/other.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    for files in [&[][..], &[rosdistro_other][..]] {
        let err = classify_with(files).unwrap_err().to_string();
        assert!(err.contains("pixi_native_packages.yaml not found"), "{err}");
    }
}

#[test]
fn classify_reports_a_root_level_layout_as_not_found() {
    let old_layout = [
        (
            "pixi_native_packages.yaml",
            "packages:\n  - name: pkg_a\n    url: https://github.com/example/pkg_a\n    rev: 0000000000000000000000000000000000000000\n",
        ),
        (
            "rosdistro_additional_recipes.yaml",
            "pkg_a:\n  url: https://github.com/example/pkg_a.git\n  tag: 0.1.0\n  version: 0.1.0\n",
        ),
        (
            "vendor_recipes/pkg-a/recipe.yaml",
            "package:\n  name: pkg-a\n",
        ),
    ];
    let err = classify_with(&old_layout).unwrap_err().to_string();
    assert!(
        err.contains("shared/pixi_native_packages.yaml not found"),
        "{err}"
    );
}

#[test]
fn release_of_root_rosdistro_entry_keeps_the_entry_shape_and_pins_the_tag() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    write(
        root,
        "shared/rosdistro_additional_recipes.yaml",
        "navico_radar_vendor:\n  url: https://github.com/example/navico_radar_vendor.git\n  tag: 1.5.2\n  version: 1.5.2\n",
    );
    let (path, old_ref) = route_and_apply(
        root,
        &pkg("navico_radar_vendor"),
        &url("https://github.com/example/navico_radar_vendor.git"),
        &ver("1.6.0"),
        &sha("3333333333333333333333333333333333333333"),
        None,
    )
    .unwrap();
    assert_eq!(
        path,
        std::path::Path::new("shared/rosdistro_additional_recipes.yaml")
    );
    assert_eq!(old_ref, Some(OldRef::Tag("1.5.2".into())));
    let out =
        std::fs::read_to_string(root.join("shared/rosdistro_additional_recipes.yaml")).unwrap();
    assert_eq!(
        out,
        "navico_radar_vendor:\n  url: https://github.com/example/navico_radar_vendor.git\n  tag: navico_radar_vendor@1.6.0\n  version: 1.6.0\n"
    );
}

#[test]
fn hand_maintained_recipe_counts_vendored_and_rosdistro_listings_only() {
    let td = tempfile::TempDir::new().unwrap();
    let root = td.path();
    let name = pkg("foo_pkg");
    assert!(!has_hand_maintained_recipe(root, &name).unwrap());
    write(
        root,
        "shared/pixi_native_packages.yaml",
        "rebuild_epoch: 0\n\npackages:\n",
    );
    assert!(!has_hand_maintained_recipe(root, &name).unwrap());
    write(
        root,
        "shared/rosdistro_additional_recipes.yaml",
        "foo_pkg:\n  url: https://github.com/example/foo_pkg.git\n  tag: 0.1.0\n  version: 0.1.0\n",
    );
    assert!(has_hand_maintained_recipe(root, &name).unwrap());
    let other = pkg("bar_pkg");
    assert!(!has_hand_maintained_recipe(root, &other).unwrap());
    write(
        root,
        "shared/vendor_recipes/bar_pkg/recipe.yaml",
        "package:\n  version: 1.0.0\n",
    );
    assert!(has_hand_maintained_recipe(root, &other).unwrap());
}
