use super::*;

const GREEN: &str = "\x1b[32m";
const RED: &str = "\x1b[31m";
const RESET: &str = "\x1b[0m";
const HEADING: &str = "\x1b[1m\x1b[36m";

fn render(sink: Sink, f: impl FnOnce(&mut Reporter<&mut Vec<u8>>)) -> String {
    let mut buf = Vec::new();
    f(&mut Reporter::new(sink, &mut buf));
    String::from_utf8(buf).unwrap()
}

fn pass(label: &str) -> Outcome {
    Outcome::Pass {
        label: label.into(),
        elapsed: Duration::from_millis(1250),
    }
}

fn fail(label: &str, message: &str) -> Outcome {
    Outcome::Fail {
        label: label.into(),
        elapsed: Duration::from_secs(2),
        message: message.into(),
    }
}

fn env_of(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
    move |name| {
        pairs
            .iter()
            .find(|(k, _)| *k == name)
            .map(|(_, v)| (*v).to_string())
    }
}

#[test]
fn actions_env_selects_github_sink_even_without_a_terminal() {
    let sink = Sink::from_env(env_of(&[("GITHUB_ACTIONS", "true")]), false);
    assert_eq!(sink, Sink::GithubActions);
    assert!(sink.color());
}

#[test]
fn terminal_color_follows_tty_by_default() {
    assert_eq!(
        Sink::from_env(env_of(&[]), true),
        Sink::Terminal { color: true }
    );
    assert_eq!(
        Sink::from_env(env_of(&[]), false),
        Sink::Terminal { color: false }
    );
}

#[test]
fn no_color_beats_tty_and_force() {
    let sink = Sink::from_env(env_of(&[("NO_COLOR", "1"), ("CLICOLOR_FORCE", "1")]), true);
    assert_eq!(sink, Sink::Terminal { color: false });
}

#[test]
fn clicolor_force_colors_a_pipe() {
    let sink = Sink::from_env(env_of(&[("CLICOLOR_FORCE", "1")]), false);
    assert_eq!(sink, Sink::Terminal { color: true });
}

#[test]
fn clicolor_force_zero_does_not_force() {
    let sink = Sink::from_env(env_of(&[("CLICOLOR_FORCE", "0")]), false);
    assert_eq!(sink, Sink::Terminal { color: false });
}

#[test]
fn actions_group_wraps_content_in_workflow_commands() {
    let out = render(Sink::GithubActions, |r| {
        let mut g = r.group("suite");
        g.outcome(&pass("alpha"));
    });
    let expected = format!(
        "::group::{HEADING}suite{RESET}\n{GREEN}✔ alpha{RESET} \x1b[2m(1.2s)\x1b[0m\n::endgroup::\n"
    );
    assert_eq!(out, expected);
}

#[test]
fn actions_failure_emits_error_annotation() {
    let out = render(Sink::GithubActions, |r| r.outcome(&fail("beta", "boom")));
    assert!(out.contains(&format!("{RED}✘ beta{RESET}")), "{out}");
    assert!(out.ends_with("::error title=beta::boom\n"), "{out}");
}

#[test]
fn actions_notice_is_an_annotation() {
    let out = render(Sink::GithubActions, |r| r.notice("released", "v1"));
    assert_eq!(out, "::notice title=released::v1\n");
}

#[test]
fn plain_terminal_has_no_escape_codes_and_no_annotations() {
    let out = render(Sink::Terminal { color: false }, |r| {
        let mut g = r.group("suite");
        g.outcome(&pass("alpha"));
        g.outcome(&fail("beta", "boom"));
        g.notice("note", "hello");
    });
    assert_eq!(out, "suite\n✔ alpha (1.2s)\n✘ beta (2.0s)\nnote: hello\n\n");
}

#[test]
fn colored_terminal_styles_outcomes_and_headers() {
    let out = render(Sink::Terminal { color: true }, |r| {
        let mut g = r.group("suite");
        g.outcome(&pass("alpha"));
    });
    assert!(out.starts_with("\x1b["), "{out}");
    assert!(out.contains(&format!("{GREEN}✔ alpha{RESET}")), "{out}");
    assert!(!out.contains("::"), "{out}");
}

#[test]
fn group_closes_even_when_the_scope_unwinds_early() {
    let out = render(Sink::GithubActions, |r| {
        let _g = r.group("suite");
    });
    assert_eq!(
        out,
        format!("::group::{HEADING}suite{RESET}\n::endgroup::\n")
    );
}

#[test]
fn data_escaping_protects_workflow_command_syntax() {
    let out = render(Sink::GithubActions, |r| {
        r.outcome(&fail("a:b,c", "100%\r\nnext"));
    });
    assert!(
        out.ends_with("::error title=a%3Ab%2Cc::100%25%0D%0Anext\n"),
        "{out}"
    );
}

#[test]
fn newline_in_group_title_cannot_inject_a_command() {
    let out = render(Sink::GithubActions, |r| {
        drop(r.group("x\n::error::pwned"));
    });
    assert_eq!(
        out,
        format!("::group::{HEADING}x%0A::error::pwned{RESET}\n::endgroup::\n")
    );
}
