//! The tracing subscriber: bare messages for info, a coloured badge for
//! warnings and errors, and a dim `$ ` prefix for subprocess command lines.

use std::fmt;

use anstyle::{AnsiColor, Style};
use tracing::{Event, Level, Subscriber};
use tracing_subscriber::fmt::format::Writer;
use tracing_subscriber::fmt::{FmtContext, FormatEvent, FormatFields};
use tracing_subscriber::registry::LookupSpan;

use crate::output::Sink;

pub const PROCESS_TARGET: &str = "mise::process";
pub const PROCESS_FAILURE_TARGET: &str = "mise::process::failure";

struct EventFormat;

fn badge_style(level: Level) -> Style {
    let color = if level == Level::ERROR {
        AnsiColor::Red
    } else {
        AnsiColor::Yellow
    };
    Style::new().fg_color(Some(color.into())).bold()
}

fn write_prefix(w: &mut Writer<'_>, event: &Event<'_>) -> fmt::Result {
    let level = *event.metadata().level();
    let ansi = w.has_ansi_escapes();
    if event.metadata().target() == PROCESS_TARGET {
        let dim = if ansi {
            Style::new().dimmed()
        } else {
            Style::new()
        };
        return write!(w, "{dim}${dim:#} ");
    }
    if level <= Level::WARN {
        let badge = if ansi {
            badge_style(level)
        } else {
            Style::new()
        };
        return write!(w, "{badge}{level}{badge:#} ");
    }
    Ok(())
}

impl<S, N> FormatEvent<S, N> for EventFormat
where
    S: Subscriber + for<'a> LookupSpan<'a>,
    N: for<'a> FormatFields<'a> + 'static,
{
    fn format_event(
        &self,
        ctx: &FmtContext<'_, S, N>,
        mut writer: Writer<'_>,
        event: &Event<'_>,
    ) -> fmt::Result {
        write_prefix(&mut writer, event)?;
        ctx.field_format().format_fields(writer.by_ref(), event)?;
        writeln!(writer)
    }
}

pub fn init(sink: Sink) {
    tracing_subscriber::fmt()
        .with_env_filter(
            tracing_subscriber::EnvFilter::try_from_default_env()
                .unwrap_or_else(|_| tracing_subscriber::EnvFilter::new("info")),
        )
        .with_writer(std::io::stderr)
        .with_ansi(sink.color())
        .event_format(EventFormat)
        .init();
}

#[cfg(test)]
#[path = "logging_tests.rs"]
mod tests;
