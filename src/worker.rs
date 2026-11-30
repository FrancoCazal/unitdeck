//! One task per host: it refreshes the units, fetches a unit's details,
//! follows its journal and runs actions, and reports back as events. The
//! interface never waits on it (docs/architecture.md, "The event loop").

use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{Duration, SystemTime};

use tokio::sync::{OnceCell, mpsc};
use tokio::task::JoinHandle;
use tokio::time::MissedTickBehavior;

use crate::sudo::{self, Account, SudoRule};
use crate::systemd::{self, Action, After, LogLine, Unit};
use crate::transport::{StreamItem, TimedOut, Transport};

/// How long an action may take: past systemd's default of 90 s for a unit to
/// start or stop, so its own timeout ends the job first.
pub const ACTION_TIMEOUT: Duration = Duration::from_secs(120);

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
    /// Run an action the person confirmed (docs/decisions/0004).
    Act {
        action: Action,
        unit: String,
    },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Event {
    Units(Vec<Unit>),
    RefreshFailed(String),
    Details {
        unit: String,
        result: Result<Vec<(String, String)>, String>,
    },
    Log {
        id: u64,
        line: LogLine,
    },
    /// The journal ended; with the rule to add when sudo refused to read it.
    LogEnded {
        id: u64,
        reason: Option<String>,
        rule: Option<SudoRule>,
    },
    Acted(Report),
}

/// How an action went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Report {
    pub action: Action,
    pub unit: String,
    /// When it was sent to the host.
    pub at: SystemTime,
    pub outcome: Outcome,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    /// systemctl ended well; the unit's state read right after, when that
    /// answered.
    Done(Option<After>),
    /// systemctl, ssh or sudo said why; with the rule to add when sudo would
    /// not run it.
    Failed { reason: String, rule: Option<SudoRule> },
    /// No answer in time. The job may still be running on the host.
    Unknown(String),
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
    // Who unitdeck is on the host, asked before the first action or journal.
    let account: Arc<OnceCell<Account>> = Arc::new(OnceCell::new());
    let mut ticker = tokio::time::interval(every);
    ticker.set_missed_tick_behavior(MissedTickBehavior::Delay);
    let (mut details, mut follow): (Option<Task>, Option<Task>) = (None, None);
    // The interface sends one action at a time; each runs to its end.
    let mut actions: Vec<Task> = Vec::new();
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
                    let (transport, account, events) = (transport.clone(), account.clone(), events.clone());
                    follow = Some(Task(tokio::spawn(follow_journal(transport, account, unit, id, events))));
                }
                Some(Command::Unfollow) => follow = None,
                Some(Command::Act { action, unit }) => {
                    actions.retain(|task| !task.0.is_finished());
                    let (transport, account, events) = (transport.clone(), account.clone(), events.clone());
                    actions.push(Task(tokio::spawn(async move {
                        let at = SystemTime::now();
                        let who = account_of(&transport, &account).await;
                        let outcome = act(&transport, &who, action, &unit).await;
                        let _ = events.send(Event::Acted(Report { action, unit, at, outcome })).await;
                    })));
                }
            },
        }
    }
    drop((refreshing, details, follow, actions));
}

/// The account on the host, asked once. If the host does not answer, the
/// defaults stand for this time and it is asked again next time.
async fn account_of(transport: &Transport, cell: &OnceCell<Account>) -> Account {
    cell.get_or_try_init(|| probe(transport)).await.cloned().unwrap_or_default()
}

pub async fn probe(transport: &Transport) -> Result<Account, String> {
    let out = transport.run(sudo::PROBE).await.map_err(|e| format!("{e:#}"))?;
    if !out.ok() {
        return Err(out.reason());
    }
    Ok(sudo::parse_probe(&out.stdout))
}

/// `sudo -n systemctl <action> -- <unit>`, or without sudo as root; then the
/// unit's state, read without sudo.
pub async fn act(transport: &Transport, who: &Account, action: Action, unit: &str) -> Outcome {
    let sudo = who.sudo_for_actions();
    let args = sudo::wrap(systemd::action_args(action, unit), sudo);
    let out = match transport.run_for(&args, ACTION_TIMEOUT).await {
        Ok(out) => out,
        Err(e) if e.downcast_ref::<TimedOut>().is_some() => return Outcome::Unknown(format!("{e:#}")),
        Err(e) => return Outcome::Failed { reason: format!("{e:#}"), rule: None },
    };
    if !out.ok() {
        let rule = (sudo && sudo::refused(&out.stderr)).then(|| who.rule());
        let reason = systemd::action_failure(&out.stderr).unwrap_or_else(|| out.reason());
        return Outcome::Failed { reason, rule };
    }
    let after = match transport.run(&systemd::after_args(unit)).await {
        Ok(out) if out.ok() => Some(systemd::parse_after(&out.stdout)),
        _ => None,
    };
    Outcome::Done(after)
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

/// `journalctl -f` for the unit; with `sudo -n` when the account is in none of
/// the journal's groups.
async fn follow_journal(
    transport: Transport,
    account: Arc<OnceCell<Account>>,
    unit: String,
    id: u64,
    events: mpsc::Sender<Event>,
) {
    let who = account_of(&transport, &account).await;
    let sudo = who.sudo_for_journal();
    let mut stream = match transport.stream(&sudo::wrap(systemd::journal_args(&unit), sudo)) {
        Ok(stream) => stream,
        Err(e) => {
            let _ = events.send(Event::LogEnded { id, reason: Some(format!("{e:#}")), rule: None }).await;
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
            StreamItem::Ended(reason) => {
                let rule = (sudo && reason.as_deref().is_some_and(sudo::refused)).then(|| who.rule());
                Event::LogEnded { id, reason, rule }
            }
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
    const SHOW_RUNNING: &str = include_str!("../tests/fixtures/ubuntu-24.04/show-running.txt");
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
        let (reason, rule) = loop {
            match rx.recv().await.unwrap() {
                Event::Log { id: 7, line } => lines.push(line),
                Event::LogEnded { id: 7, reason, rule } => break (reason, rule),
                other => panic!("unexpected {other:?}"),
            }
        };
        assert_eq!(lines.len(), 6);
        assert_eq!(lines[3].message, "could not open /var/lib/broken: No such file or directory");
        assert_eq!(lines[5].message, "-- No entries --", "a line that is not JSON is kept");
        assert_eq!(reason.as_deref(), Some("Connection to web-1 closed by remote host."));
        assert_eq!(rule, None);
    }

    const PROBE_DECK: &str = include_str!("../tests/fixtures/ubuntu-24.04/probe.txt");
    const REFUSED: &str = include_str!("../tests/fixtures/ubuntu-24.04/sudo-refused.txt");
    const START_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/start-failed.txt");

    fn line(args: &[String]) -> Vec<&str> {
        args.iter().map(String::as_str).collect()
    }

    fn deck() -> Account {
        sudo::parse_probe(PROBE_DECK)
    }

    #[tokio::test]
    async fn an_action_runs_with_sudo_and_reads_the_state_after() {
        let fake = Fake::new();
        let restart = sudo::wrap(systemd::action_args(Action::Restart, "unitdeck-sleep.service"), true);
        assert_eq!(restart.join(" "), "sudo -n systemctl restart -- unitdeck-sleep.service");
        fake.answer(&line(&restart), "");
        fake.answer(&line(&systemd::after_args("unitdeck-sleep.service")), SHOW_RUNNING);
        let outcome = act(&Transport::Fake(fake.clone()), &deck(), Action::Restart, "unitdeck-sleep.service").await;
        let Outcome::Done(Some(after)) = outcome else { panic!("{outcome:?}") };
        assert_eq!(after.describe(Action::Restart), "active (running)");
    }

    #[tokio::test]
    async fn sudo_that_wants_a_password_brings_the_rule() {
        let fake = Fake::new();
        let stop = sudo::wrap(systemd::action_args(Action::Stop, "unitdeck-sleep.service"), true);
        fake.fail(&line(&stop), 1, REFUSED);
        let outcome = act(&Transport::Fake(fake.clone()), &deck(), Action::Stop, "unitdeck-sleep.service").await;
        assert_eq!(
            outcome,
            Outcome::Failed { reason: "sudo: a password is required".into(), rule: Some(deck().rule()) }
        );
        assert_eq!(fake.calls().len(), 1, "nothing is read after a refusal");
    }

    #[tokio::test]
    async fn a_unit_that_fails_is_not_a_sudo_problem() {
        let fake = Fake::new();
        let start = sudo::wrap(systemd::action_args(Action::Start, "unitdeck-fail.service"), true);
        fake.fail(&line(&start), 1, START_FAILED);
        let outcome = act(&Transport::Fake(fake), &deck(), Action::Start, "unitdeck-fail.service").await;
        assert_eq!(
            outcome,
            Outcome::Failed {
                reason: "Job for unitdeck-fail.service failed because the control process exited with error code."
                    .into(),
                rule: None
            }
        );
    }

    #[tokio::test]
    async fn an_action_without_an_answer_is_unknown_not_failed() {
        let fake = Fake::new();
        fake.time_out(&sudo::wrap(systemd::action_args(Action::Stop, "slow.service"), true));
        let outcome = act(&Transport::Fake(fake), &deck(), Action::Stop, "slow.service").await;
        assert_eq!(outcome, Outcome::Unknown("no answer in 120 s".into()));

        let offline = Fake::new();
        offline.fail(
            &line(&sudo::wrap(systemd::action_args(Action::Stop, "a.service"), true)),
            255,
            "ssh: connect to host web-1 port 22: Connection refused\n",
        );
        let outcome = act(&Transport::Fake(offline), &deck(), Action::Stop, "a.service").await;
        assert_eq!(
            outcome,
            Outcome::Failed { reason: "ssh: connect to host web-1 port 22: Connection refused".into(), rule: None }
        );
    }

    #[tokio::test]
    async fn the_worker_asks_who_it_is_once_and_root_needs_no_sudo() {
        let fake = Fake::new();
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_JSON);
        fake.answer(systemd::LIST_FILES_JSON, FILES_JSON);
        fake.answer(sudo::PROBE, "name=root\nuid=0\ngroups=root\n");
        fake.answer(&line(&systemd::action_args(Action::Enable, "unitdeck-sleep.service")), "");
        fake.answer(&line(&systemd::action_args(Action::Disable, "unitdeck-sleep.service")), "");
        fake.answer(&line(&systemd::after_args("unitdeck-sleep.service")), SHOW_RUNNING);

        let (tx, mut rx) = mpsc::channel(16);
        let commands = spawn(Transport::Fake(fake.clone()), Duration::from_secs(3600), tx);
        assert!(matches!(rx.recv().await.unwrap(), Event::Units(_)));
        for action in [Action::Enable, Action::Disable] {
            commands.send(Command::Act { action, unit: "unitdeck-sleep.service".into() }).unwrap();
            let Event::Acted(report) = rx.recv().await.unwrap() else { panic!("expected the report") };
            assert_eq!((report.action, report.unit.as_str()), (action, "unitdeck-sleep.service"));
            assert!(matches!(report.outcome, Outcome::Done(Some(_))), "{:?}", report.outcome);
        }
        let calls = fake.calls();
        assert_eq!(calls.iter().filter(|c| c.starts_with("sh -c")).count(), 1, "{calls:#?}");
        assert!(!calls.iter().any(|c| c.starts_with("sudo")), "{calls:#?}");
    }

    #[tokio::test]
    async fn outside_the_journal_groups_logs_are_read_with_sudo() {
        let fake = Fake::new();
        fake.answer(systemd::LIST_UNITS_JSON, UNITS_JSON);
        fake.answer(systemd::LIST_FILES_JSON, FILES_JSON);
        fake.answer(sudo::PROBE, PROBE_DECK);
        let journal = sudo::wrap(systemd::journal_args("unitdeck-fail.service"), true);
        fake.stream_lines(&journal, vec![StreamItem::Ended(Some("sudo: a password is required".into()))]);

        let (tx, mut rx) = mpsc::channel(16);
        let commands = spawn(Transport::Fake(fake.clone()), Duration::from_secs(3600), tx);
        assert!(matches!(rx.recv().await.unwrap(), Event::Units(_)));
        commands.send(Command::Follow { unit: "unitdeck-fail.service".into(), id: 3 }).unwrap();
        assert_eq!(
            rx.recv().await.unwrap(),
            Event::LogEnded { id: 3, reason: Some("sudo: a password is required".into()), rule: Some(deck().rule()) }
        );
        assert!(fake.calls().contains(&journal.join(" ")));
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
