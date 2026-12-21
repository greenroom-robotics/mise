//! Human-facing run output: collapsible groups, pass/fail lines and
//! annotations, rendered for either GitHub Actions or a terminal.

use std::io::{IsTerminal, Write};
use std::time::Duration;

use anstyle::{AnsiColor, Style};

/// Where output is going, which decides how structure and colour are spelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Sink {
    /// Workflow commands (`::group::`, `::error::`) with ANSI colour, which
    /// the Actions log viewer renders even though stderr is not a terminal.
    GithubActions,
    Terminal {
        color: bool,
    },
}

impl Sink {
    #[must_use]
    pub fn detect() -> Self {
        Self::from_env(
            |name| std::env::var(name).ok(),
            std::io::stderr().is_terminal(),
        )
    }

    pub fn from_env(env: impl Fn(&str) -> Option<String>, is_terminal: bool) -> Self {
        if env("GITHUB_ACTIONS").as_deref() == Some("true") {
            return Self::GithubActions;
        }
        let set = |name: &str| env(name).is_some_and(|v| !v.is_empty());
        let color = if set("NO_COLOR") {
            false
        } else if env("CLICOLOR_FORCE").is_some_and(|v| !v.is_empty() && v != "0") {
            true
        } else {
            is_terminal
        };
        Self::Terminal { color }
    }

    #[must_use]
    pub const fn color(self) -> bool {
        match self {
            Self::GithubActions => true,
            Self::Terminal { color } => color,
        }
    }
}

/// The result of one labelled unit of work.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Outcome {
    Pass {
        label: String,
        elapsed: Duration,
    },
    Fail {
        label: String,
        elapsed: Duration,
        message: String,
    },
}

#[derive(Clone, Copy)]
struct Palette {
    ok: Style,
    bad: Style,
    heading: Style,
    note: Style,
    dim: Style,
}

impl Palette {
    fn for_sink(sink: Sink) -> Self {
        if !sink.color() {
            let plain = Style::new();
            return Self {
                ok: plain,
                bad: plain,
                heading: plain,
                note: plain,
                dim: plain,
            };
        }
        let fg = |c: AnsiColor| Style::new().fg_color(Some(c.into()));
        Self {
            ok: fg(AnsiColor::Green),
            bad: fg(AnsiColor::Red),
            heading: fg(AnsiColor::Cyan).bold(),
            note: fg(AnsiColor::Blue),
            dim: Style::new().dimmed(),
        }
    }
}

/// Escape the data part of a workflow command.
fn escape_data(s: &str) -> String {
    s.replace('%', "%25")
        .replace('\r', "%0D")
        .replace('\n', "%0A")
}

/// Escape a workflow command property value.
fn escape_property(s: &str) -> String {
    escape_data(s).replace(':', "%3A").replace(',', "%2C")
}

fn seconds(elapsed: Duration) -> String {
    format!("{:.1}s", elapsed.as_secs_f64())
}

/// Writes structured run output to `W`.
pub struct Reporter<W: Write> {
    sink: Sink,
    out: W,
}

impl Reporter<std::io::Stderr> {
    #[must_use]
    pub fn stderr() -> Self {
        Self::new(Sink::detect(), std::io::stderr())
    }
}

impl<W: Write> Reporter<W> {
    pub const fn new(sink: Sink, out: W) -> Self {
        Self { sink, out }
    }

    /// Open a group; it closes when the returned guard drops. The guard holds
    /// the only mutable borrow, so a second group cannot start inside it.
    pub fn group(&mut self, title: &str) -> Group<'_, W> {
        self.emit_group_open(title);
        Group { reporter: self }
    }

    pub fn outcome(&mut self, outcome: &Outcome) {
        self.emit_outcome(outcome);
    }

    pub fn notice(&mut self, title: &str, message: &str) {
        self.emit_notice(title, message);
    }

    fn palette(&self) -> Palette {
        Palette::for_sink(self.sink)
    }

    fn line(&mut self, text: &str) {
        writeln!(self.out, "{text}").ok();
    }

    fn emit_group_open(&mut self, title: &str) {
        match self.sink {
            Sink::GithubActions => {
                let h = self.palette().heading;
                let title = escape_data(title);
                self.line(&format!("::group::{h}{title}{h:#}"));
            }
            Sink::Terminal { .. } => {
                let h = self.palette().heading;
                self.line(&format!("{h}{title}{h:#}"));
            }
        }
    }

    fn emit_group_close(&mut self) {
        match self.sink {
            Sink::GithubActions => self.line("::endgroup::"),
            Sink::Terminal { .. } => self.line(""),
        }
    }

    fn emit_outcome(&mut self, outcome: &Outcome) {
        let p = self.palette();
        match outcome {
            Outcome::Pass { label, elapsed } => {
                let (ok, dim) = (p.ok, p.dim);
                let took = seconds(*elapsed);
                self.line(&format!("{ok}✔ {label}{ok:#} {dim}({took}){dim:#}"));
            }
            Outcome::Fail {
                label,
                elapsed,
                message,
            } => {
                let (bad, dim) = (p.bad, p.dim);
                let took = seconds(*elapsed);
                self.line(&format!("{bad}✘ {label}{bad:#} {dim}({took}){dim:#}"));
                self.emit_failure_annotation(label, message);
            }
        }
    }

    fn emit_failure_annotation(&mut self, label: &str, message: &str) {
        if self.sink == Sink::GithubActions {
            self.line(&format!(
                "::error title={}::{}",
                escape_property(label),
                escape_data(message)
            ));
        }
    }

    fn emit_notice(&mut self, title: &str, message: &str) {
        match self.sink {
            Sink::GithubActions => self.line(&format!(
                "::notice title={}::{}",
                escape_property(title),
                escape_data(message)
            )),
            Sink::Terminal { .. } => {
                let n = self.palette().note;
                self.line(&format!("{n}{title}{n:#}: {message}"));
            }
        }
    }
}

/// An open group. Dropping it closes the group.
pub struct Group<'a, W: Write> {
    reporter: &'a mut Reporter<W>,
}

impl<W: Write> Group<'_, W> {
    pub fn outcome(&mut self, outcome: &Outcome) {
        self.reporter.emit_outcome(outcome);
    }

    pub fn notice(&mut self, title: &str, message: &str) {
        self.reporter.emit_notice(title, message);
    }
}

impl<W: Write> Drop for Group<'_, W> {
    fn drop(&mut self) {
        self.reporter.emit_group_close();
    }
}

#[cfg(test)]
#[path = "output_tests.rs"]
mod tests;
