//! One task per host: it refreshes the units, fetches a unit's details and
//! follows its journal, and reports back as events. The interface never waits
//! on it (docs/architecture.md, "The event loop").

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use tokio::sync::mpsc;
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::systemd::{self, LogLine, Unit};
use crate::transport::{StreamItem, Transport};

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Command {
    /// Refresh now, and restart the interval from here.
    Refresh,
    /// `systemctl show` for this unit; a newer Show replaces one in flight.
    Show(String),
    /// Follow this unit's journal. `id` marks its lines, so lines from a pane
    /// that was closed are told apart from the new one's.
    Follow {
        unit: String,
        id: u64,
    },
    Unfollow,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Units(Vec<Unit>),
    RefreshFailed(String),
    Details { unit: String, result: Result<Vec<(String, String)>, String> },
    Log { id: u64, line: LogLine },
    LogEnded { id: u64, reason: Option<String> },
}

/// Starts the worker for one host. It stops when the command sender is
/// dropped, and with it whatever it was running.
pub fn spawn(transport: Transport, every: Duration, events: mpsc::Sender<Event>) -> mpsc::UnboundedSender<Command> {
    let (tx, rx) = mpsc::unbounded_channel();
    tokio::spawn(run(transport, every, rx, events));
    tx
}

/// A task that is stopped when this is dropped or replaced.
struct Task(JoinHandle<()>);

impl Drop for Task {
    fn drop(&mut self) {
        self.0.abort();
    }
}

async fn run(
    transport: Transport,
    every: Duration,
    mut commands: mpsc::UnboundedReceiver<Command>,
    events: mpsc::Sender<Event>,
) {
    // Set once a host answered the JSON command with something else: its
    // systemd is older than JSON output, so ask for plain text from then on.
    let plain = Arc::new(AtomicBool::new(false));
    let mut ticker = tokio::time::interval(every);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut details, mut follow): (Option<Task>, Option<Task>) = (None, None);
    // A slow host gets one refresh at a time, not a pile of them; one asked
    // for meanwhile runs when the current one ends.
    let mut refreshing: Option<Task> = None;
    let mut again = false;

    let start_refresh = || {
        let (transport, plain, events) = (transport.clone(), plain.clone(), events.clone());
        Task(tokio::spawn(async move {
            let event = match refresh(&transport, &plain).await {
                Ok(units) => Event::Units(units),
                Err(reason) => Event::RefreshFailed(reason),
            };
            let _ = events.send(event).await;
        }))
    };

    loop {
        tokio::select! {
            _ = async { (&mut refreshing.as_mut().expect("guarded").0).await }, if refreshing.is_some() => {
                refreshing = again.then(start_refresh);
                again = false;
            }
            // A tick during a slow refresh is skipped: a host that times out
            // is asked again on the next tick, not as soon as it fails.
            _ = ticker.tick() => {
                if refreshing.is_none() { refreshing = Some(start_refresh()) }
            }
            command = commands.recv() => match command {
                None => break,
                Some(Command::Refresh) => {
                    if refreshing.is_some() { again = true } else { refreshing = Some(start_refresh()) }
                    ticker.reset();
                }
                Some(Command::Show(unit)) => {
                    let (transport, events) = (transport.clone(), events.clone());
                    details = Some(Task(tokio::spawn(async move {
                        let result = show(&transport, &unit).await;
                        let _ = events.send(Event::Details { unit, result }).await;
                    })));
                }
                Some(Command::Follow { unit, id }) => {
                    // The old journalctl ends before the new one starts.
                    drop(follow.take());
                    let (transport, events) = (transport.clone(), events.clone());
                    follow = Some(Task(tokio::spawn(follow_journal(transport, unit, id, events))));
                }
                Some(Command::Unfollow) => follow = None,
            },
        }
    }
    drop((refreshing, details, follow));
}

/// The units with their state and whether each is enabled: `list-units` and
/// `list-unit-files`, at the same time.
pub async fn refresh(transport: &Transport, plain: &AtomicBool) -> Result<Vec<Unit>, String> {
    if !plain.load(Ordering::Relaxed) {
        let (units, files) =
            tokio::join!(transport.run(systemd::LIST_UNITS_JSON), transport.run(systemd::LIST_FILES_JSON));
        let units = units.map_err(|e| format!("{e:#}"))?;
        if !units.ok() {
            return Err(units.reason());
        }
        // A systemd without JSON output still exits 0, with its table.
        if let Ok(mut parsed) = systemd::parse_units_json(&units.stdout) {
            // Without the unit files, the units still show; only "enabled" is blank.
            if let Ok(files) = files
                && files.ok()
            {
                let list = systemd::parse_unit_files_json(&files.stdout)
                    .unwrap_or_else(|_| systemd::parse_unit_files_plain(&files.stdout));
                systemd::merge_enabled(&mut parsed, &list);
            }
            return Ok(parsed);
        }
        plain.store(true, Ordering::Relaxed);
    }
    let (units, files) =
        tokio::join!(transport.run(systemd::LIST_UNITS_PLAIN), transport.run(systemd::LIST_FILES_PLAIN));
    let units = units.map_err(|e| format!("{e:#}"))?;
    if !units.ok() {
        return Err(units.reason());
    }
    let mut parsed = systemd::parse_units_plain(&units.stdout);
    if let Ok(files) = files
        && files.ok()
    {
        systemd::merge_enabled(&mut parsed, &systemd::parse_unit_files_plain(&files.stdout));
    }
    Ok(parsed)
}

pub async fn show(transport: &Transport, unit: &str) -> Result<Vec<(String, String)>, String> {
    let out = transport.run(&systemd::show_args(unit)).await.map_err(|e| format!("{e:#}"))?;
    if !out.ok() {
        return Err(out.reason());
    }
    Ok(systemd::detail_rows(&systemd::parse_show(&out.stdout)))
}

async fn follow_journal(transport: Transport, unit: String, id: u64, events: mpsc::Sender<Event>) {
    let mut stream = match transport.stream(&systemd::journal_args(&unit)) {
        Ok(stream) => stream,
        Err(e) => {
            let _ = events.send(Event::LogEnded { id, reason: Some(format!("{e:#}")) }).await;
            return;
        }
    };
    while let Some(item) = stream.lines.recv().await {
        let event = match item {
            StreamItem::Line(text) => {
                // A line that is not JSON is shown as it came, not dropped.
                let line = systemd::parse_journal_line(&text).unwrap_or(LogLine {
                    time: None,
                    priority: None,
                    source: None,
                    message: text,
                });
                Event::Log { id, line }
            }
            StreamItem::Ended(reason) => Event::LogEnded { id, reason },
        };
        if events.send(event).await.is_err() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::transport::{Fake, Output};

    const UNITS_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.json");
    const UNITS_PLAIN: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.txt");
    const FILES_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-unit-files.json");
    const FILES_PLAIN: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-unit-files.txt");
    const SHOW_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/show-failed.txt");
    const JOURNAL_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/journal-failed.jsonl");

    fn enabled_of<'a>(units: &'a [Unit], name: &str) -> Option<&'a str> {
        units.iter().find(|u| u.name == name).and_then(|u| u.enabled.as_deref())
    }

    #[tokio::test]
    async fn a_refresh_reads_json_and_merges_enabled() {
        let fake = Fake::new();
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_JSON);
        fake.answer(systemd::LIST_FILES_JSON, FILES_JSON);
        let plain = AtomicBool::new(false);
        let units = refresh(&Transport::Fake(fake.clone()), &plain).await.unwrap();
        assert_eq!(units.len(), 197);
        assert_eq!(enabled_of(&units, "unitdeck-sleep.service"), Some("enabled"));
        assert!(!plain.load(Ordering::Relaxed));
    }

    #[tokio::test]
    async fn an_old_systemd_falls_back_to_plain_once_and_remembers() {
        let fake = Fake::new();
        // systemd before JSON output ignores --output=json and prints its table.
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_PLAIN);
        fake.answer(systemd::LIST_FILES_JSON, FILES_PLAIN);
        fake.answer(systemd::LIST_UNITS_PLAIN, UNITS_PLAIN);
        fake.answer(systemd::LIST_FILES_PLAIN, FILES_PLAIN);
        let transport = Transport::Fake(fake.clone());
        let plain = AtomicBool::new(false);
        let first = refresh(&transport, &plain).await.unwrap();
        assert_eq!(first.len(), 197);
        assert_eq!(enabled_of(&first, "unitdeck-sleep.service"), Some("enabled"));
        assert!(plain.load(Ordering::Relaxed));
        refresh(&transport, &plain).await.unwrap();
        let json_calls = fake.calls().iter().filter(|c| c.contains("--output=json")).count();
        assert_eq!(json_calls, 2, "JSON is asked once per command, then plain from then on");
    }

    #[tokio::test]
    async fn a_host_that_does_not_answer_is_a_failed_refresh_not_a_fallback() {
        let fake = Fake::new();
        fake.fail(systemd::LIST_UNITS_JSON, 255, "ssh: connect to host web-1 port 22: Connection timed out\n");
        fake.fail(systemd::LIST_FILES_JSON, 255, "ssh: connect to host web-1 port 22: Connection timed out\n");
        let plain = AtomicBool::new(false);
        let err = refresh(&Transport::Fake(fake), &plain).await.unwrap_err();
        assert_eq!(err, "ssh: connect to host web-1 port 22: Connection timed out");
        assert!(!plain.load(Ordering::Relaxed));

        let timeout = Fake::new();
        timeout.error(systemd::LIST_UNITS_JSON, "no answer in 20 s");
        timeout.error(systemd::LIST_FILES_JSON, "no answer in 20 s");
        assert_eq!(refresh(&Transport::Fake(timeout), &plain).await.unwrap_err(), "no answer in 20 s");
    }

    #[tokio::test]
    async fn units_still_show_when_the_unit_files_fail() {
        let fake = Fake::new();
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_JSON);
        fake.fail(systemd::LIST_FILES_JSON, 1, "Failed to list unit files: Access denied\n");
        let units = refresh(&Transport::Fake(fake), &AtomicBool::new(false)).await.unwrap();
        assert_eq!(units.len(), 197);
        assert_eq!(enabled_of(&units, "unitdeck-sleep.service"), None);
    }

    #[tokio::test]
    async fn details_and_their_errors() {
        let fake = Fake::new();
        let args = systemd::show_args("unitdeck-fail.service");
        let args: Vec<&str> = args.iter().map(String::as_str).collect();
        fake.answer(&args, SHOW_FAILED);
        let rows = show(&Transport::Fake(fake.clone()), "unitdeck-fail.service").await.unwrap();
        assert_eq!(rows[0], ("Id".to_string(), "unitdeck-fail.service".to_string()));

        let missing = systemd::show_args("nope.service");
        let missing: Vec<&str> = missing.iter().map(String::as_str).collect();
        fake.reply(
            &missing,
            Ok(Output {
                status: Some(1),
                stdout: String::new(),
                stderr: "Unit nope.service could not be found.\n".into(),
            }),
        );
        let err = show(&Transport::Fake(fake), "nope.service").await.unwrap_err();
        assert_eq!(err, "Unit nope.service could not be found.");
    }

    #[tokio::test]
    async fn the_worker_refreshes_at_once_and_streams_the_journal() {
        let fake = Fake::new();
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_JSON);
        fake.answer(systemd::LIST_FILES_JSON, FILES_JSON);
        let mut items: Vec<StreamItem> = JOURNAL_FAILED.lines().map(|l| StreamItem::Line(l.to_string())).collect();
        items.push(StreamItem::Line("-- No entries --".into()));
        items.push(StreamItem::Ended(Some("Connection to web-1 closed by remote host.".into())));
        fake.stream_lines(&systemd::journal_args("unitdeck-fail.service"), items);

        let (tx, mut rx) = mpsc::channel(64);
        let commands = spawn(Transport::Fake(fake), Duration::from_secs(3600), tx);
        match rx.recv().await.unwrap() {
            Event::Units(units) => assert_eq!(units.len(), 197),
            other => panic!("expected units first, got {other:?}"),
        }

        commands.send(Command::Follow { unit: "unitdeck-fail.service".into(), id: 7 }).unwrap();
        let mut lines = Vec::new();
        let reason = loop {
            match rx.recv().await.unwrap() {
                Event::Log { id: 7, line } => lines.push(line),
                Event::LogEnded { id: 7, reason } => break reason,
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[3].message, "could not open /var/lib/broken: No such file or directory");
        assert_eq!(lines[5].message, "-- No entries --", "a line that is not JSON is kept");
        assert_eq!(reason.as_deref(), Some("Connection to web-1 closed by remote host."));
    }

    #[tokio::test]
    async fn a_failing_host_reports_each_refresh() {
        let fake = Fake::new();
        fake.error(systemd::LIST_UNITS_JSON, "no answer in 20 s");
        fake.error(systemd::LIST_FILES_JSON, "no answer in 20 s");
        let (tx, mut rx) = mpsc::channel(8);
        let commands = spawn(Transport::Fake(fake), Duration::from_secs(3600), tx);
        assert_eq!(rx.recv().await.unwrap(), Event::RefreshFailed("no answer in 20 s".into()));
        commands.send(Command::Refresh).unwrap();
        assert_eq!(rx.recv().await.unwrap(), Event::RefreshFailed("no answer in 20 s".into()));
    }
}
