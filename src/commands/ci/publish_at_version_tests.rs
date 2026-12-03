use super::*;

fn sha(hex_digit: char) -> Sha40 {
    Sha40::new(std::iter::repeat_n(hex_digit, 40).collect::<String>()).unwrap()
}

fn tag(name: &str) -> ReleaseTag {
    ReleaseTag::new(
        &PackageName::new(name).unwrap(),
        &Version::parse("2.0.0").unwrap(),
    )
}

#[test]
fn package_glob_accepts_repo_relative_globs() {
    for glob in ["libs/gama_cli", "libs/gama_config*", "libs/*/", "."] {
        assert!(glob.parse::<PackageGlob>().is_ok(), "{glob}");
    }
}

#[test]
fn package_glob_rejects_paths_outside_the_repo() {
    for glob in ["", "/", "/abs/pkg", "../sibling", "libs/../../x"] {
        assert!(glob.parse::<PackageGlob>().is_err(), "{glob:?}");
    }
}

#[test]
fn no_existing_tags_means_a_new_bump_commit() {
    let tags = [
        (tag("a"), ExistingTag::Absent),
        (tag("b"), ExistingTag::Absent),
    ];
    assert_eq!(reusable_commit(&tags).unwrap(), None);
}

#[test]
fn tags_already_at_our_bump_reuse_its_commit() {
    let tags = [
        (tag("a"), ExistingTag::OurBump(sha('c'))),
        (tag("b"), ExistingTag::Absent),
        (tag("c"), ExistingTag::OurBump(sha('c'))),
    ];
    assert_eq!(reusable_commit(&tags).unwrap(), Some(sha('c')));
}

#[test]
fn a_foreign_tag_is_refused_by_name() {
    let tags = [
        (tag("a"), ExistingTag::OurBump(sha('c'))),
        (tag("b"), ExistingTag::Foreign(sha('f'))),
    ];
    let err = reusable_commit(&tags).unwrap_err().to_string();
    assert!(err.contains("b@2.0.0"), "{err}");
}

#[test]
fn tags_at_two_different_bumps_are_refused() {
    let tags = [
        (tag("a"), ExistingTag::OurBump(sha('c'))),
        (tag("b"), ExistingTag::OurBump(sha('d'))),
    ];
    assert!(reusable_commit(&tags).is_err());
}
