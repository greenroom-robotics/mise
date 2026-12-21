use std::sync::{Arc, Mutex};

use tracing_subscriber::fmt::MakeWriter;

use super::*;

#[derive(Clone, Default)]
struct Capture(Arc<Mutex<Vec<u8>>>);

impl std::io::Write for Capture {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.0.lock().unwrap().extend_from_slice(buf);
        Ok(buf.len())
    }
    fn flush(&mut self) -> std::io::Result<()> {
        Ok(())
    }
}

impl MakeWriter<'_> for Capture {
    type Writer = Self;
    fn make_writer(&self) -> Self {
        self.clone()
    }
}

fn logged(ansi: bool, emit: impl FnOnce()) -> String {
    let capture = Capture::default();
    let subscriber = tracing_subscriber::fmt()
        .with_max_level(Level::DEBUG)
        .with_writer(capture.clone())
        .with_ansi(ansi)
        .event_format(EventFormat)
        .finish();
    tracing::subscriber::with_default(subscriber, emit);
    String::from_utf8(capture.0.lock().unwrap().clone()).unwrap()
}

#[test]
fn info_is_a_bare_message() {
    assert_eq!(logged(false, || tracing::info!("hello")), "hello\n");
}

#[test]
fn warn_and_error_keep_a_level_badge() {
    assert_eq!(
        logged(false, || tracing::warn!("careful")),
        "WARN careful\n"
    );
    assert_eq!(logged(false, || tracing::error!("bad")), "ERROR bad\n");
}

#[test]
fn colored_warn_badge_is_styled() {
    let out = logged(true, || tracing::warn!("careful"));
    assert!(out.starts_with("\x1b["), "{out}");
    assert!(out.contains("WARN"), "{out}");
}

#[test]
fn process_labels_render_as_a_shell_prompt_line() {
    let out = logged(false, || tracing::info!(target: PROCESS_TARGET, "git push"));
    assert_eq!(out, "$ git push\n");
}

#[test]
fn colored_process_prefix_is_dim() {
    let out = logged(true, || tracing::info!(target: PROCESS_TARGET, "git push"));
    assert!(out.starts_with("\x1b[2m$"), "{out}");
}

#[test]
fn process_failure_detail_is_not_mistaken_for_a_command_line() {
    let out = logged(false, || {
        tracing::debug!(target: PROCESS_FAILURE_TARGET, "exited");
    });
    assert_eq!(out, "exited\n");
}
