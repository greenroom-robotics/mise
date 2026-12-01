use super::*;

fn pkg(s: &str) -> PackageName {
    PackageName::new(s).unwrap()
}

fn ver(s: &str) -> Version {
    Version::parse(s).unwrap()
}

fn chan(s: &str) -> Channel {
    Channel::new(s).unwrap()
}

fn known(names: &[&str]) -> BTreeSet<PackageName> {
    names.iter().map(|n| pkg(n)).collect()
}

fn route_error(result: Result<()>) -> RouteError {
    result
        .unwrap_err()
        .downcast_ref::<RouteError>()
        .cloned()
        .expect("a RouteError")
}

/// A copy of the recipes repo's routing.yaml.
const REAL: &str = r#"# Ordered routing rules: a built .conda filename is matched against each rule's
# `pattern` top to bottom; the first match routes it to every listed channel.
# A filename matching no rule routes to `general`.
#
#   - pattern: <glob>
#     channels: [<channel>, ...]
#
# `*` matches any run of characters. `{variant}` may appear once in `pattern`
# and again in a `channels` entry: the captured text (underscores replaced
# with hyphens) is substituted into the channel name.
#
# Keep a `{variant}` rule before the plain rule for the same package.
rules:
  # A bare `{` after `[` opens a YAML flow mapping, so this channel must be quoted.
  - pattern: gama_config_{variant}-*
    channels: ["gama-variant-{variant}"]
  - pattern: gama_config-*
    channels: [gama]
  - pattern: gama_cli-*
    channels: [gama]
  - pattern: lookout_config-*
    channels: [lookout]
  - pattern: lookout_cli-*
    channels: [lookout]
  - pattern: missim_config-*
    channels: [missim]
  - pattern: missim_cli-*
    channels: [missim]
  - pattern: greenstream_config-*
    channels: [greenstream]
  - pattern: ros-kilted-fastdds-*
    channels: [overrides]
  - pattern: ros-kilted-rcutils-*
    channels: [overrides]
  - pattern: ros-kilted-rclpy-*_cython*
    channels: [overrides]
  - pattern: ros-kilted-ament-cmake-ros-*_no_test_fixture*
    channels: [overrides]
  - pattern: fluxconf-*
    channels: [public]
  - pattern: launch_ext-*
    channels: [public]
"#;

const APPENDED_MY_TOOL: &str = "  - pattern: my_tool-*\n    channels: [tools]\n";

#[test]
fn upsert_appends_a_new_rule_after_the_last_rule() {
    let out = upsert_rule(REAL, &pkg("my_tool"), &chan("tools")).unwrap();
    assert_eq!(out, format!("{REAL}{APPENDED_MY_TOOL}"));
}

#[test]
fn upsert_twice_equals_upsert_once() {
    let once = upsert_rule(REAL, &pkg("my_tool"), &chan("tools")).unwrap();
    let twice = upsert_rule(&once, &pkg("my_tool"), &chan("tools")).unwrap();
    assert_eq!(twice, once);
}

#[test]
fn upsert_returns_text_that_already_holds_the_rule_unchanged() {
    assert_eq!(
        upsert_rule(REAL, &pkg("fluxconf"), &chan("public")).unwrap(),
        REAL
    );
    let quoted = "rules:\n  - pattern: \"my_tool-*\"   \n    channels: [ tools ]\n";
    assert_eq!(
        upsert_rule(quoted, &pkg("my_tool"), &chan("tools")).unwrap(),
        quoted
    );
}

#[test]
fn upsert_rewrites_an_existing_rule_in_place() {
    let out = upsert_rule(REAL, &pkg("gama_cli"), &chan("tools")).unwrap();
    let expected = REAL.replacen(
        "  - pattern: gama_cli-*\n    channels: [gama]\n",
        "  - pattern: gama_cli-*\n    channels: [tools]\n",
        1,
    );
    assert_ne!(expected, REAL);
    assert_eq!(out, expected);
}

#[test]
fn upsert_rewrite_keeps_comments_and_replaces_a_block_channel_list() {
    let text = "\
rules:
  - pattern: 'my_tool-*'
    # why it is routed
    channels:
      - general
      - public
  # caption of the next rule
  - pattern: other-*
    channels: [general]
";
    let out = upsert_rule(text, &pkg("my_tool"), &chan("tools")).unwrap();
    assert_eq!(
        out,
        "\
rules:
  - pattern: 'my_tool-*'
    # why it is routed
    channels: [tools]
  # caption of the next rule
  - pattern: other-*
    channels: [general]
"
    );
}

#[test]
fn upsert_appends_inside_rules_with_its_item_indent() {
    let text = "\
rules:
    - pattern: other-*
      channels: [general]

next_key: 1
";
    let out = upsert_rule(text, &pkg("my_tool"), &chan("tools")).unwrap();
    assert_eq!(
        out,
        "\
rules:
    - pattern: other-*
      channels: [general]
    - pattern: my_tool-*
      channels: [tools]

next_key: 1
"
    );
}

#[test]
fn upsert_round_trips_crlf() {
    let crlf = REAL.replace('\n', "\r\n");
    let appended = upsert_rule(&crlf, &pkg("my_tool"), &chan("tools")).unwrap();
    assert_eq!(
        appended,
        format!("{REAL}{APPENDED_MY_TOOL}").replace('\n', "\r\n")
    );
    let rewritten = upsert_rule(&crlf, &pkg("gama_cli"), &chan("tools")).unwrap();
    assert_eq!(
        rewritten,
        crlf.replacen(
            "gama_cli-*\r\n    channels: [gama]\r\n",
            "gama_cli-*\r\n    channels: [tools]\r\n",
            1
        )
    );
    assert_eq!(
        upsert_rule(&appended, &pkg("my_tool"), &chan("tools")).unwrap(),
        appended
    );
}

#[test]
fn upsert_errors_without_a_rules_block() {
    assert!(upsert_rule("other: 1\n", &pkg("my_tool"), &chan("tools")).is_err());
    assert!(upsert_rule("rules: []\n", &pkg("my_tool"), &chan("tools")).is_err());
}

fn upserted_and_verified(text: &str, name: &str, known_names: &[&str]) -> Result<()> {
    let upserted = upsert_rule(text, &pkg(name), &chan("tools")).unwrap();
    verify(
        &upserted,
        &pkg(name),
        &ver("1.2.3"),
        &chan("tools"),
        &known(known_names),
    )
}

#[test]
fn verify_accepts_a_rule_that_routes_on_its_own() {
    upserted_and_verified(REAL, "my_tool", &["my_tool", "launch_ext", "my_toolbox"]).unwrap();
}

#[test]
fn verify_reports_a_rule_shadowed_by_an_earlier_broad_glob() {
    let text = "rules:\n  - pattern: my*\n    channels: [general]\n";
    assert_eq!(
        route_error(upserted_and_verified(text, "my_tool", &[])),
        RouteError::Shadowed {
            pattern: "my*".to_string()
        }
    );
}

#[test]
fn verify_reports_shadowing_even_when_the_earlier_rule_has_the_same_channel() {
    let text = "rules:\n  - pattern: my*\n    channels: [tools]\n";
    assert_eq!(
        route_error(upserted_and_verified(text, "my_tool", &[])),
        RouteError::Shadowed {
            pattern: "my*".to_string()
        }
    );
}

#[test]
fn verify_reports_a_rule_shadowed_by_an_earlier_variant_rule() {
    let text = "rules:\n  - pattern: app_{variant}-*\n    channels: [\"app-{variant}\"]\n";
    assert_eq!(
        route_error(upserted_and_verified(text, "app_config", &[])),
        RouteError::Shadowed {
            pattern: "app_{variant}-*".to_string()
        }
    );
}

#[test]
fn verify_reports_a_rule_that_claims_another_known_package() {
    assert_eq!(
        route_error(upserted_and_verified(REAL, "foo", &["foo", "foo-bar"])),
        RouteError::Collides {
            package: pkg("foo-bar")
        }
    );
}

#[test]
fn verify_does_not_collide_with_the_package_itself() {
    upserted_and_verified(REAL, "foo", &["foo", "foo_bar", "foobar"]).unwrap();
}

const SAMPLE: &str = r#"
rules:
  - pattern: app_config_{variant}-*
    channels: ["app-variant-{variant}"]
  - pattern: app_config-*
    channels: [app]
  - pattern: stream_config-*
    channels: [stream, general]
"#;

fn channels_of(filename: &str) -> Option<Vec<String>> {
    let rules = parse_rules(SAMPLE).unwrap();
    first_match(&rules, filename).map(|(_, channels)| channels)
}

#[test]
fn first_match_wins_and_variant_substitutes() {
    assert_eq!(
        channels_of("app_config_some_variant-5.0.0-py_0.conda"),
        Some(vec!["app-variant-some-variant".to_string()])
    );
    // The `-` anchor keeps plain app_config out of the variant rule.
    assert_eq!(
        channels_of("app_config-7.5.0-py_0.conda"),
        Some(vec!["app".to_string()])
    );
    assert_eq!(
        channels_of("stream_config-4.18.0-py_0.conda"),
        Some(vec!["stream".to_string(), "general".to_string()])
    );
    assert_eq!(channels_of("launch_utils-2.0.1-py_0.conda"), None);
}

#[test]
fn rules_with_empty_patterns_or_channels_are_rejected() {
    assert!(parse_rules("rules:\n  - pattern: ''\n    channels: [a]\n").is_err());
    assert!(parse_rules("rules:\n  - pattern: a-*\n    channels: []\n").is_err());
    assert!(parse_rules("rules: notalist\n").is_err());
}

const PIXI_NATIVE: &str = "\
packages:
  - name: launch_ext
    url: https://github.com/example/launch_ext.git
    rev: 1111111111111111111111111111111111111111

  - name: launch-plugins
    url: https://github.com/example/launch-plugins.git
    rev: 2222222222222222222222222222222222222222
";

fn recipes_repo(routing: Option<&str>, vendored: &[&str]) -> tempfile::TempDir {
    let td = tempfile::TempDir::new().unwrap();
    if let Some(routing) = routing {
        std::fs::write(td.path().join(ROUTING_YAML), routing).unwrap();
    }
    std::fs::write(td.path().join(PIXI_NATIVE_PACKAGES_YAML), PIXI_NATIVE).unwrap();
    for dir in vendored {
        let dir = td.path().join(VENDOR_RECIPES_DIR).join(dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join(RECIPE_YAML), "package: {}\n").unwrap();
    }
    std::fs::create_dir_all(td.path().join(VENDOR_RECIPES_DIR).join("no_recipe-x")).unwrap();
    td
}

fn routing_yaml(repo: &tempfile::TempDir) -> String {
    std::fs::read_to_string(repo.path().join(ROUTING_YAML)).unwrap()
}

#[test]
fn route_writes_the_rule_and_a_rerun_changes_nothing() {
    let repo = recipes_repo(Some(REAL), &["deepstream"]);
    route(repo.path(), &pkg("my_tool"), &ver("1.0.0"), &chan("tools")).unwrap();
    assert_eq!(routing_yaml(&repo), format!("{REAL}{APPENDED_MY_TOOL}"));
    route(repo.path(), &pkg("my_tool"), &ver("1.0.1"), &chan("tools")).unwrap();
    assert_eq!(routing_yaml(&repo), format!("{REAL}{APPENDED_MY_TOOL}"));
}

#[test]
fn route_refuses_a_rule_that_claims_a_vendored_or_pixi_native_package() {
    let repo = recipes_repo(Some(REAL), &["deepstream-extensions"]);
    let vendored = route(
        repo.path(),
        &pkg("deepstream"),
        &ver("1.0.0"),
        &chan("tools"),
    );
    assert_eq!(
        route_error(vendored),
        RouteError::Collides {
            package: pkg("deepstream-extensions")
        }
    );
    let pixi_native = route(repo.path(), &pkg("launch"), &ver("1.0.0"), &chan("tools"));
    assert_eq!(
        route_error(pixi_native),
        RouteError::Collides {
            package: pkg("launch-plugins")
        }
    );
    assert_eq!(routing_yaml(&repo), REAL);
}

#[test]
fn route_ignores_a_vendored_folder_without_a_recipe() {
    let repo = recipes_repo(Some(REAL), &[]);
    route(
        repo.path(),
        &pkg("no_recipe"),
        &ver("1.0.0"),
        &chan("tools"),
    )
    .unwrap();
}

#[test]
fn route_errors_when_routing_yaml_is_missing() {
    let repo = recipes_repo(None, &[]);
    assert!(route(repo.path(), &pkg("my_tool"), &ver("1.0.0"), &chan("tools")).is_err());
}
