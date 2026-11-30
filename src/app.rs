//! Everything on screen, changed only by keys, by the worker's events and by
//! the clock. Nothing here waits: what needs the host goes out as a command.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::sudo::SudoRule;
use crate::systemd::{Action, After, LogLine, State, Unit};
use crate::worker::{Command, Event, Outcome, Report};

/// How long the selection rests on a unit before its details are fetched, so
/// holding an arrow key does not send one `systemctl show` per row.
pub const DETAIL_DELAY: Duration = Duration::from_millis(400);
/// The journal pane keeps at most this many lines.
pub const LOG_LIMIT: usize = 5000;
/// How long a result that went well, or a note, stays on the status line.
/// Failures stay until the next action.
pub const STATUS_FOR: Duration = Duration::from_secs(10);

/// A dialog over everything else; it takes the keys while it is open.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Dialog {
    /// "Restart nginx.service on web-1?" For a protected unit, `typed` holds
    /// what has been typed of its name so far (docs/decisions/0004).
    Confirm { action: Action, unit: String, typed: Option<String> },
    /// sudo would not run the action without a password: what failed, and the
    /// rule to add (docs/decisions/0006).
    Rule { failed: String, rule: SudoRule },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tone {
    Pending,
    Done,
    Failed,
    Note,
}

/// The line above the keys: the action running, how the last one went, or a
/// note about a key that does nothing here.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    pub text: String,
    pub tone: Tone,
    pub since: Instant,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Focus {
    Units,
    Logs,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Details {
    Empty,
    Loading(String),
    Ready { unit: String, rows: Vec<(String, String)> },
    Failed { unit: String, error: String },
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Logs {
    pub unit: String,
    pub id: u64,
    pub lines: VecDeque<LogLine>,
    /// Lines up from the bottom; 0 follows new lines as they come.
    pub scroll: usize,
    /// Set when journalctl ended, with its reason when it failed.
    pub ended: Option<Option<String>>,
    /// When sudo would not read the journal: the rule to add.
    pub rule: Option<SudoRule>,
}

pub struct App {
    pub host: String,
    /// Sorted: failed, then changing, active, inactive, and by name.
    pub units: Vec<Unit>,
    pub answered_at: Option<Instant>,
    /// Why the last refresh failed; the units are the last ones that came.
    pub error: Option<String>,
    pub filter: String,
    pub editing_filter: bool,
    pub failed_only: bool,
    pub table: TableState,
    pub details: Details,
    pub logs: Option<Logs>,
    pub focus: Focus,
    pub help: bool,
    pub quit: bool,
    pub now: Instant,
    /// Rows that fit in the unit table and the log pane, set when drawn.
    pub unit_page: usize,
    pub log_page: usize,
    /// From the hosts file: no action is offered on this host.
    pub read_only: bool,
    /// Units whose stop, restart and disable need their name typed.
    pub protected: Vec<String>,
    pub dialog: Option<Dialog>,
    pub status: Option<Status>,
    /// The action sent and not answered yet. One at a time.
    pub pending: Option<(Action, String)>,
    selected: Option<String>,
    last_index: usize,
    detail_due: Option<(String, Instant)>,
    next_follow: u64,
    /// `q` was pressed once while an action was running.
    quit_armed: bool,
}

impl App {
    pub fn new(host: &str, now: Instant) -> Self {
        Self {
            host: host.to_string(),
            units: Vec::new(),
            answered_at: None,
            error: None,
            filter: String::new(),
            editing_filter: false,
            failed_only: false,
            table: TableState::default(),
            details: Details::Empty,
            logs: None,
            focus: Focus::Units,
            help: false,
            quit: false,
            now,
            unit_page: 10,
            log_page: 10,
            read_only: false,
            protected: Vec::new(),
            dialog: None,
            status: None,
            pending: None,
            selected: None,
            last_index: 0,
            detail_due: None,
            next_follow: 1,
            quit_armed: false,
        }
    }

    /// The units the table shows: the filter and "failed only" applied.
    pub fn visible(&self) -> Vec<&Unit> {
        let needle = self.filter.to_lowercase();
        self.units
            .iter()
            .filter(|u| !self.failed_only || u.state() == State::Failed)
            .filter(|u| needle.is_empty() || u.name.to_lowercase().contains(&needle))
            .collect()
    }

    #[cfg(test)]
    pub fn selected(&self) -> Option<&str> {
        self.selected.as_deref()
    }

    pub fn selected_index(&self) -> Option<usize> {
        let name = self.selected.as_deref()?;
        self.visible().iter().position(|u| u.name == name)
    }

    pub fn failed_count(&self) -> usize {
        self.units.iter().filter(|u| u.state() == State::Failed).count()
    }

    pub fn on_event(&mut self, event: Event) -> Vec<Command> {
        match event {
            Event::Units(units) => {
                self.units = units;
                self.sort_units();
                self.answered_at = Some(self.now);
                self.error = None;
                let before = self.selected.clone();
                self.reconcile();
                // Same unit as before: its details are refreshed with the list,
                // since memory, tasks and timestamps move.
                if self.selected.is_some() && self.selected == before && self.detail_due.is_none() {
                    return self.selected.clone().map(Command::Show).into_iter().collect();
                }
            }
            Event::RefreshFailed(reason) => self.error = Some(reason),
            Event::Details { unit, result } => {
                if self.selected.as_deref() == Some(unit.as_str()) {
                    self.details = match result {
                        Ok(rows) => Details::Ready { unit, rows },
                        Err(error) => Details::Failed { unit, error },
                    };
                }
            }
            Event::Log { id, line } => {
                if let Some(logs) = self.logs.as_mut().filter(|l| l.id == id) {
                    logs.lines.push_back(line);
                    if logs.lines.len() > LOG_LIMIT {
                        logs.lines.pop_front();
                    }
                    // Someone reading older lines keeps them in view.
                    if logs.scroll > 0 {
                        logs.scroll = (logs.scroll + 1).min(logs.lines.len().saturating_sub(1));
                    }
                }
            }
            Event::LogEnded { id, reason, rule } => {
                if let Some(logs) = self.logs.as_mut().filter(|l| l.id == id) {
                    logs.ended = Some(reason);
                    logs.rule = rule;
                }
            }
            Event::Acted(report) => return self.acted(report),
        }
        Vec::new()
    }

    /// An action's answer: the status line says how it went, the row takes the
    /// state read right after, and the host is refreshed. A refusal from sudo
    /// opens the rule to add.
    fn acted(&mut self, report: Report) -> Vec<Command> {
        let Report { action, unit, outcome, .. } = report;
        self.pending = None;
        self.quit_armed = false;
        let on = format!("{unit} on {}", self.host);
        let (text, tone) = match outcome {
            Outcome::Done(None) => (format!("{} {on}", action.done()), Tone::Done),
            Outcome::Done(Some(after)) => {
                let state = after.describe(action);
                let tone = if after.active == "failed" { Tone::Failed } else { Tone::Done };
                self.apply(&unit, &after);
                let text = if state.is_empty() {
                    format!("{} {on}", action.done())
                } else {
                    format!("{} {on} · now {state}", action.done())
                };
                (text, tone)
            }
            Outcome::Failed { reason, rule } => {
                let text = format!("{} {on} failed: {reason}", action.verb());
                if let Some(rule) = rule {
                    self.dialog = Some(Dialog::Rule { failed: text.clone(), rule });
                }
                (text, Tone::Failed)
            }
            Outcome::Unknown(reason) => {
                (format!("{} {on}: {reason}; the job may still be running there", action.verb()), Tone::Failed)
            }
        };
        self.status = Some(Status { text, tone, since: self.now });
        vec![Command::Refresh]
    }

    /// Puts the state read after an action on its row, before the refresh.
    fn apply(&mut self, name: &str, after: &After) {
        let Some(unit) = self.units.iter_mut().find(|u| u.name == name) else { return };
        if !after.active.is_empty() {
            unit.active = after.active.clone();
        }
        if !after.sub.is_empty() {
            unit.sub = after.sub.clone();
        }
        if !after.enabled.is_empty() {
            unit.enabled = Some(after.enabled.clone());
        }
        self.sort_units();
        self.reconcile();
    }

    fn sort_units(&mut self) {
        self.units.sort_by(|a, b| (a.state(), &a.name).cmp(&(b.state(), &b.name)));
    }

    /// A message about a key that did nothing, such as an action on a
    /// read-only host.
    fn note(&mut self, text: String) {
        self.status = Some(Status { text, tone: Tone::Note, since: self.now });
    }

    /// The history could not be written; the action itself stands.
    pub fn history_failed(&mut self, error: &str) {
        let text = match self.status.take() {
            Some(status) => format!("{} · not written to the history: {error}", status.text),
            None => format!("not written to the history: {error}"),
        };
        self.status = Some(Status { text, tone: Tone::Failed, since: self.now });
    }

    pub fn on_tick(&mut self, now: Instant) -> Vec<Command> {
        self.now = now;
        if let Some(status) = &self.status
            && matches!(status.tone, Tone::Done | Tone::Note)
            && now.saturating_duration_since(status.since) >= STATUS_FOR
        {
            self.status = None;
        }
        match self.detail_due.take() {
            Some((unit, at)) if at <= now => vec![Command::Show(unit)],
            due => {
                self.detail_due = due;
                Vec::new()
            }
        }
    }

    pub fn on_key(&mut self, key: KeyEvent) -> Vec<Command> {
        if key.modifiers.contains(KeyModifiers::CONTROL) && key.code == KeyCode::Char('c') {
            self.quit = true;
            return Vec::new();
        }
        if let Some(dialog) = self.dialog.take() {
            return self.dialog_key(dialog, key);
        }
        if self.help {
            match key.code {
                KeyCode::Char('q') => self.ask_quit(),
                _ => self.help = false,
            }
            return Vec::new();
        }
        if self.editing_filter {
            match key.code {
                KeyCode::Esc => {
                    self.filter.clear();
                    self.editing_filter = false;
                }
                KeyCode::Enter => self.editing_filter = false,
                KeyCode::Backspace => {
                    self.filter.pop();
                }
                KeyCode::Up => return self.move_units(-1),
                KeyCode::Down => return self.move_units(1),
                KeyCode::Char(c) if !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT) => {
                    self.filter.push(c)
                }
                _ => return Vec::new(),
            }
            self.reconcile();
            return Vec::new();
        }
        let plain = !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        if let KeyCode::Char(c) = key.code
            && plain
            && let Some(action) = Action::from_key(c)
        {
            return self.ask(action);
        }
        let logs_focused = self.focus == Focus::Logs && self.logs.is_some();
        match key.code {
            KeyCode::Char('q') => self.ask_quit(),
            KeyCode::Char('?') => self.help = true,
            KeyCode::F(5) => return vec![Command::Refresh],
            KeyCode::Char('/') => {
                self.editing_filter = true;
                self.focus = Focus::Units;
            }
            KeyCode::Char('f') => {
                self.failed_only = !self.failed_only;
                self.reconcile();
            }
            KeyCode::Tab | KeyCode::BackTab if self.logs.is_some() => {
                self.focus = if self.focus == Focus::Units { Focus::Logs } else { Focus::Units };
            }
            KeyCode::Enter | KeyCode::Char('l') => return self.toggle_logs(),
            KeyCode::Esc => {
                if self.logs.is_some() {
                    return self.close_logs();
                }
                if !self.filter.is_empty() || self.failed_only {
                    self.filter.clear();
                    self.failed_only = false;
                    self.reconcile();
                }
            }
            code if logs_focused => self.scroll_logs(code),
            KeyCode::Up | KeyCode::Char('k') => return self.move_units(-1),
            KeyCode::Down | KeyCode::Char('j') => return self.move_units(1),
            KeyCode::PageUp => return self.move_units(-(self.unit_page.max(1) as isize)),
            KeyCode::PageDown => return self.move_units(self.unit_page.max(1) as isize),
            KeyCode::Home | KeyCode::Char('g') => return self.move_units(isize::MIN / 2),
            KeyCode::End | KeyCode::Char('G') => return self.move_units(isize::MAX / 2),
            _ => {}
        }
        Vec::new()
    }

    /// `q` quits, unless an action is running: then it takes a second `q`, so
    /// an action is not left out of the history by accident.
    fn ask_quit(&mut self) {
        match &self.pending {
            Some((action, unit)) if !self.quit_armed => {
                self.quit_armed = true;
                let text = format!("{} {unit} on {}… q again to quit without waiting", action.doing(), self.host);
                self.status = Some(Status { text, tone: Tone::Pending, since: self.now });
            }
            _ => self.quit = true,
        }
    }

    /// An action key on the selected unit opens its dialog, if the host takes
    /// actions and none is running.
    fn ask(&mut self, action: Action) -> Vec<Command> {
        let Some(unit) = self.selected.clone() else { return Vec::new() };
        if self.read_only {
            self.note(format!("{} is read-only: no actions here (read_only in the hosts file)", self.host));
            return Vec::new();
        }
        // The status line already shows the one running.
        if self.pending.is_some() {
            return Vec::new();
        }
        let typed = (action.asks_for_name() && self.protected.contains(&unit)).then(String::new);
        self.dialog = Some(Dialog::Confirm { action, unit, typed });
        Vec::new()
    }

    /// `y` confirms; any other key cancels. A protected unit takes its name
    /// typed and `Enter`, or `Esc` to cancel. The rule closes with any key.
    fn dialog_key(&mut self, dialog: Dialog, key: KeyEvent) -> Vec<Command> {
        let plain = !key.modifiers.intersects(KeyModifiers::CONTROL | KeyModifiers::ALT);
        match dialog {
            Dialog::Rule { .. } => Vec::new(),
            Dialog::Confirm { action, unit, typed: None } => {
                if plain && key.code == KeyCode::Char('y') {
                    self.send_action(action, unit)
                } else {
                    Vec::new()
                }
            }
            Dialog::Confirm { action, unit, typed: Some(mut typed) } => {
                match key.code {
                    KeyCode::Esc => return Vec::new(),
                    KeyCode::Enter if typed == unit => return self.send_action(action, unit),
                    KeyCode::Backspace => {
                        typed.pop();
                    }
                    KeyCode::Char(c) if plain => typed.push(c),
                    _ => {}
                }
                self.dialog = Some(Dialog::Confirm { action, unit, typed: Some(typed) });
                Vec::new()
            }
        }
    }

    fn send_action(&mut self, action: Action, unit: String) -> Vec<Command> {
        let text = format!("{} {unit} on {}…", action.doing(), self.host);
        self.status = Some(Status { text, tone: Tone::Pending, since: self.now });
        self.pending = Some((action, unit.clone()));
        vec![Command::Act { action, unit }]
    }

    fn move_units(&mut self, delta: isize) -> Vec<Command> {
        let names: Vec<String> = self.visible().iter().map(|u| u.name.clone()).collect();
        if names.is_empty() {
            return Vec::new();
        }
        let current = self.selected_index().unwrap_or(0) as isize;
        let index = current.saturating_add(delta).clamp(0, names.len() as isize - 1) as usize;
        self.last_index = index;
        self.select(Some(names[index].clone()));
        Vec::new()
    }

    fn scroll_logs(&mut self, code: KeyCode) {
        let page = self.log_page.max(1);
        let Some(logs) = self.logs.as_mut() else { return };
        let top = logs.lines.len().saturating_sub(page);
        logs.scroll = match code {
            KeyCode::Up | KeyCode::Char('k') => logs.scroll + 1,
            KeyCode::Down | KeyCode::Char('j') => logs.scroll.saturating_sub(1),
            KeyCode::PageUp => logs.scroll + page,
            KeyCode::PageDown => logs.scroll.saturating_sub(page),
            KeyCode::Home | KeyCode::Char('g') => top,
            KeyCode::End | KeyCode::Char('G') => 0,
            _ => logs.scroll,
        }
        .min(top);
    }

    fn toggle_logs(&mut self) -> Vec<Command> {
        let Some(unit) = self.selected.clone() else { return Vec::new() };
        if self.logs.as_ref().is_some_and(|l| l.unit == unit) {
            return self.close_logs();
        }
        let id = self.next_follow;
        self.next_follow += 1;
        self.logs = Some(Logs { unit: unit.clone(), id, lines: VecDeque::new(), scroll: 0, ended: None, rule: None });
        vec![Command::Follow { unit, id }]
    }

    fn close_logs(&mut self) -> Vec<Command> {
        self.logs = None;
        self.focus = Focus::Units;
        vec![Command::Unfollow]
    }

    /// Keeps the selection on the same unit when the list or the filter
    /// changes; if that unit is gone, on the row where it was.
    fn reconcile(&mut self) {
        let names: Vec<String> = self.visible().iter().map(|u| u.name.clone()).collect();
        let kept = self.selected.as_ref().and_then(|n| names.iter().position(|v| v == n));
        let index = match kept {
            Some(i) => i,
            None if names.is_empty() => {
                self.select(None);
                return;
            }
            None => self.last_index.min(names.len() - 1),
        };
        self.last_index = index;
        self.select(Some(names[index].clone()));
    }

    fn select(&mut self, name: Option<String>) {
        if self.selected == name {
            return;
        }
        self.selected = name.clone();
        match name {
            Some(unit) => {
                self.details = Details::Loading(unit.clone());
                self.detail_due = Some((unit, self.now + DETAIL_DELAY));
            }
            None => {
                self.details = Details::Empty;
                self.detail_due = None;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::systemd::parse_units_json;

    const UNITS_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.json");

    fn key(code: KeyCode) -> KeyEvent {
        KeyEvent::new(code, KeyModifiers::NONE)
    }

    fn unit(name: &str, active: &str) -> Unit {
        Unit {
            name: name.into(),
            load: "loaded".into(),
            active: active.into(),
            sub: "x".into(),
            description: String::new(),
            enabled: None,
        }
    }

    fn loaded(start: Instant) -> App {
        let mut app = App::new("web-1", start);
        app.on_event(Event::Units(parse_units_json(UNITS_JSON).unwrap()));
        app
    }

    #[test]
    fn failed_units_come_first_then_changing_active_inactive() {
        let mut app = App::new("web-1", Instant::now());
        app.on_event(Event::Units(vec![
            unit("b.service", "inactive"),
            unit("c.service", "active"),
            unit("a.service", "active"),
            unit("z.service", "failed"),
            unit("d.service", "activating"),
        ]));
        let order: Vec<&str> = app.units.iter().map(|u| u.name.as_str()).collect();
        assert_eq!(order, ["z.service", "d.service", "a.service", "c.service", "b.service"]);
        assert_eq!(app.selected(), Some("z.service"));
        assert_eq!(app.failed_count(), 1);
    }

    #[test]
    fn details_wait_for_the_selection_to_rest() {
        let start = Instant::now();
        let mut app = loaded(start);
        assert_eq!(app.selected(), Some("unitdeck-fail.service"));
        assert_eq!(app.details, Details::Loading("unitdeck-fail.service".into()));
        app.on_key(key(KeyCode::Down));
        app.on_key(key(KeyCode::Down));
        assert!(app.on_tick(start + Duration::from_millis(300)).is_empty(), "still moving");
        let second = app.selected().unwrap().to_string();
        app.now = start + Duration::from_millis(300);
        app.on_key(key(KeyCode::Down));
        let third = app.selected().unwrap().to_string();
        assert_ne!(second, third);
        assert!(app.on_tick(start + Duration::from_millis(500)).is_empty(), "400 ms from the last move");
        assert_eq!(app.on_tick(start + Duration::from_millis(700)), vec![Command::Show(third.clone())]);
        assert!(app.on_tick(start + Duration::from_millis(900)).is_empty(), "once");

        app.on_event(Event::Details { unit: second, result: Ok(vec![]) });
        assert_eq!(app.details, Details::Loading(third.clone()), "a late answer for another unit is dropped");
        app.on_event(Event::Details { unit: third.clone(), result: Err("Access denied".into()) });
        assert_eq!(app.details, Details::Failed { unit: third, error: "Access denied".into() });
    }

    #[test]
    fn a_refresh_keeps_the_selection_and_refreshes_its_details() {
        let start = Instant::now();
        let mut app = loaded(start);
        app.on_key(key(KeyCode::Char('/')));
        for c in "sleep".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        app.on_key(key(KeyCode::Enter));
        assert_eq!(app.selected(), Some("unitdeck-sleep.service"));
        app.on_tick(start + Duration::from_secs(1));
        let commands = app.on_event(Event::Units(parse_units_json(UNITS_JSON).unwrap()));
        assert_eq!(commands, vec![Command::Show("unitdeck-sleep.service".into())]);
        assert_eq!(app.selected(), Some("unitdeck-sleep.service"));
    }

    #[test]
    fn the_filter_matches_names_and_esc_clears_it() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::Char('/')));
        for c in "GETTY".chars() {
            app.on_key(key(KeyCode::Char(c)));
        }
        assert!(app.editing_filter);
        let names: Vec<&str> = app.visible().iter().map(|u| u.name.as_str()).collect();
        assert!(!names.is_empty() && names.iter().all(|n| n.contains("getty")), "{names:?}");
        app.on_key(key(KeyCode::Esc));
        assert!(!app.editing_filter && app.filter.is_empty());
        assert_eq!(app.visible().len(), 197);

        app.on_key(key(KeyCode::Char('/')));
        app.on_key(key(KeyCode::Char('x')));
        app.on_key(key(KeyCode::Char('q')));
        app.on_key(key(KeyCode::Char('z')));
        assert!(!app.quit, "q is typed into the filter, it does not quit");
        assert!(app.visible().is_empty());
        assert_eq!(app.selected(), None);
        assert_eq!(app.details, Details::Empty);
    }

    #[test]
    fn failed_only_and_back() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::End));
        app.on_key(key(KeyCode::Char('f')));
        assert_eq!(app.visible().len(), 1);
        assert_eq!(app.selected(), Some("unitdeck-fail.service"));
        app.on_key(key(KeyCode::Esc));
        assert!(!app.failed_only);
        assert_eq!(app.selected(), Some("unitdeck-fail.service"), "the selection stays where it was");
    }

    #[test]
    fn a_host_that_stops_answering_keeps_its_units() {
        let mut app = loaded(Instant::now());
        app.on_event(Event::RefreshFailed("no answer in 20 s".into()));
        assert_eq!(app.units.len(), 197);
        assert_eq!(app.error.as_deref(), Some("no answer in 20 s"));
        app.on_event(Event::Units(parse_units_json(UNITS_JSON).unwrap()));
        assert_eq!(app.error, None);
    }

    #[test]
    fn logs_follow_scroll_and_drop_stale_lines() {
        let mut app = loaded(Instant::now());
        assert_eq!(
            app.on_key(key(KeyCode::Char('l'))),
            vec![Command::Follow { unit: "unitdeck-fail.service".into(), id: 1 }]
        );
        let line = |m: &str| LogLine { time: None, priority: None, source: None, message: m.into() };
        for i in 0..30 {
            app.on_event(Event::Log { id: 1, line: line(&format!("line {i}")) });
        }
        app.on_event(Event::Log { id: 99, line: line("from a closed pane") });
        assert_eq!(app.logs.as_ref().unwrap().lines.len(), 30);

        app.log_page = 10;
        app.on_key(key(KeyCode::Tab));
        assert_eq!(app.focus, Focus::Logs);
        app.on_key(key(KeyCode::PageUp));
        assert_eq!(app.logs.as_ref().unwrap().scroll, 10);
        app.on_event(Event::Log { id: 1, line: line("line 30") });
        assert_eq!(app.logs.as_ref().unwrap().scroll, 11, "the lines being read stay in view");
        app.on_key(key(KeyCode::Home));
        assert_eq!(app.logs.as_ref().unwrap().scroll, 21);
        app.on_key(key(KeyCode::End));
        assert_eq!(app.logs.as_ref().unwrap().scroll, 0);

        app.on_event(Event::LogEnded { id: 1, reason: Some("Connection closed".into()), rule: None });
        assert_eq!(app.logs.as_ref().unwrap().ended, Some(Some("Connection closed".into())));
        assert_eq!(app.on_key(key(KeyCode::Esc)), vec![Command::Unfollow]);
        assert_eq!((app.logs.is_none(), app.focus), (true, Focus::Units));
    }

    #[test]
    fn the_log_pane_keeps_at_most_the_limit() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::Enter));
        for i in 0..LOG_LIMIT + 10 {
            let line = LogLine { time: None, priority: None, source: None, message: i.to_string() };
            app.on_event(Event::Log { id: 1, line });
        }
        let logs = app.logs.as_ref().unwrap();
        assert_eq!(logs.lines.len(), LOG_LIMIT);
        assert_eq!(logs.lines.front().unwrap().message, "10");
    }

    #[test]
    fn l_on_another_unit_switches_the_journal() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::Char('l')));
        app.on_key(key(KeyCode::Down));
        let other = app.selected().unwrap().to_string();
        assert_eq!(app.on_key(key(KeyCode::Char('l'))), vec![Command::Follow { unit: other, id: 2 }]);
    }

    fn send(app: &mut App, text: &str) -> Vec<Command> {
        text.chars().flat_map(|c| app.on_key(key(KeyCode::Char(c)))).collect()
    }

    fn done(action: Action, unit: &str, after: After) -> Event {
        let outcome = Outcome::Done(Some(after));
        Event::Acted(Report { action, unit: unit.into(), at: std::time::UNIX_EPOCH, outcome })
    }

    fn running() -> After {
        After { active: "active".into(), sub: "running".into(), result: "success".into(), enabled: "static".into() }
    }

    #[test]
    fn an_action_asks_first_and_y_sends_it() {
        let mut app = loaded(Instant::now());
        assert!(send(&mut app, "s").is_empty(), "nothing goes to the host before the answer");
        assert_eq!(
            app.dialog,
            Some(Dialog::Confirm { action: Action::Start, unit: "unitdeck-fail.service".into(), typed: None })
        );
        assert_eq!(
            send(&mut app, "y"),
            vec![Command::Act { action: Action::Start, unit: "unitdeck-fail.service".into() }]
        );
        assert_eq!(app.dialog, None);
        assert_eq!(app.pending, Some((Action::Start, "unitdeck-fail.service".into())));
        let status = app.status.as_ref().unwrap();
        assert_eq!((status.text.as_str(), status.tone), ("starting unitdeck-fail.service on web-1…", Tone::Pending));
    }

    #[test]
    fn any_other_key_cancels() {
        let mut app = loaded(Instant::now());
        for cancel in [key(KeyCode::Char('n')), key(KeyCode::Enter), key(KeyCode::Esc), key(KeyCode::Char('Y'))] {
            send(&mut app, "r");
            assert!(app.dialog.is_some());
            assert!(app.on_key(cancel).is_empty(), "{cancel:?}");
            assert_eq!((app.dialog.as_ref(), app.pending.as_ref()), (None, None), "{cancel:?}");
        }
        assert!(app.logs.is_none(), "the key that cancels does nothing else");
        assert!(!app.quit);
    }

    #[test]
    fn protected_units_need_their_name_typed_to_stop_restart_or_disable() {
        let mut app = App::new("web-1", Instant::now());
        app.protected = vec!["ssh.service".into()];
        app.on_event(Event::Units(vec![unit("nginx.service", "active"), unit("ssh.service", "active")]));
        app.on_key(key(KeyCode::Down));
        assert_eq!(app.selected(), Some("ssh.service"));

        send(&mut app, "s");
        assert!(matches!(app.dialog, Some(Dialog::Confirm { typed: None, .. })), "starting it is a plain yes");
        send(&mut app, "n");

        send(&mut app, "t");
        assert!(send(&mut app, "y").is_empty(), "y is not enough");
        app.on_key(key(KeyCode::Backspace));
        assert!(send(&mut app, "ssh.servic").is_empty());
        assert!(app.on_key(key(KeyCode::Enter)).is_empty(), "a name that does not match keeps the dialog open");
        assert!(send(&mut app, "q").is_empty() && !app.quit, "q is typed, it does not quit");
        app.on_key(key(KeyCode::Backspace));
        send(&mut app, "e");
        assert_eq!(
            app.on_key(key(KeyCode::Enter)),
            vec![Command::Act { action: Action::Stop, unit: "ssh.service".into() }]
        );

        let mut app = App::new("web-1", Instant::now());
        app.protected = vec!["ssh.service".into()];
        app.on_event(Event::Units(vec![unit("ssh.service", "active")]));
        send(&mut app, "d");
        send(&mut app, "ssh");
        app.on_key(key(KeyCode::Esc));
        assert_eq!((app.dialog, app.pending), (None, None), "Esc cancels");
    }

    #[test]
    fn a_read_only_host_offers_no_actions() {
        let mut app = loaded(Instant::now());
        app.read_only = true;
        for c in "strRed".chars() {
            assert!(send(&mut app, &c.to_string()).is_empty());
            assert_eq!(app.dialog, None);
        }
        let status = app.status.as_ref().unwrap();
        assert_eq!(status.tone, Tone::Note);
        assert!(status.text.contains("web-1 is read-only"), "{}", status.text);
    }

    #[test]
    fn one_action_at_a_time() {
        let mut app = loaded(Instant::now());
        send(&mut app, "ry");
        assert!(send(&mut app, "t").is_empty());
        assert_eq!(app.dialog, None, "no second dialog while one runs");
        assert!(app.on_key(KeyEvent::new(KeyCode::Char('s'), KeyModifiers::CONTROL)).is_empty());
    }

    #[test]
    fn the_answer_updates_the_row_says_how_it_went_and_refreshes() {
        let start = Instant::now();
        let mut app = loaded(start);
        send(&mut app, "ry");
        let commands = app.on_event(done(Action::Restart, "unitdeck-fail.service", running()));
        assert_eq!(commands, vec![Command::Refresh]);
        assert_eq!(app.pending, None);
        let row = app.units.iter().find(|u| u.name == "unitdeck-fail.service").unwrap();
        assert_eq!(
            (row.active.as_str(), row.sub.as_str(), row.enabled.as_deref()),
            ("active", "running", Some("static"))
        );
        assert_eq!(app.failed_count(), 0);
        assert_eq!(app.selected(), Some("unitdeck-fail.service"), "the selection follows the unit to its new row");
        let status = app.status.clone().unwrap();
        assert_eq!(status.text, "restarted unitdeck-fail.service on web-1 · now active (running)");
        assert_eq!(status.tone, Tone::Done);

        app.on_tick(start + STATUS_FOR / 2);
        assert!(app.status.is_some());
        app.on_tick(start + STATUS_FOR);
        assert_eq!(app.status, None, "a result that went well fades");
    }

    #[test]
    fn a_unit_that_fails_after_starting_shows_red() {
        let mut app = loaded(Instant::now());
        send(&mut app, "sy");
        let failed = After { active: "failed".into(), sub: "failed".into(), result: "exit-code".into(), ..running() };
        app.on_event(done(Action::Start, "unitdeck-fail.service", failed));
        let status = app.status.as_ref().unwrap();
        assert_eq!(status.text, "started unitdeck-fail.service on web-1 · now failed (exit-code)");
        assert_eq!(status.tone, Tone::Failed);
    }

    #[test]
    fn a_refusal_from_sudo_opens_the_rule_and_stays() {
        let start = Instant::now();
        let mut app = loaded(start);
        send(&mut app, "ty");
        let rule = SudoRule { account: "deck".into(), line: "deck ALL=(root) NOPASSWD: /usr/bin/systemctl".into() };
        let outcome = Outcome::Failed { reason: "sudo: a password is required".into(), rule: Some(rule.clone()) };
        let report =
            Report { action: Action::Stop, unit: "unitdeck-fail.service".into(), at: std::time::UNIX_EPOCH, outcome };
        app.on_event(Event::Acted(report));
        let failed = "stop unitdeck-fail.service on web-1 failed: sudo: a password is required".to_string();
        assert_eq!(app.dialog, Some(Dialog::Rule { failed: failed.clone(), rule }));
        assert!(send(&mut app, "l").is_empty(), "the key that closes the rule does nothing else");
        assert_eq!((app.dialog.as_ref(), app.logs.as_ref()), (None, None));
        app.on_tick(start + STATUS_FOR * 6);
        assert_eq!(app.status.as_ref().map(|s| (s.text.as_str(), s.tone)), Some((failed.as_str(), Tone::Failed)));
    }

    #[test]
    fn no_answer_is_not_called_a_failure_of_the_unit() {
        let mut app = loaded(Instant::now());
        send(&mut app, "ty");
        let outcome = Outcome::Unknown("no answer in 120 s".into());
        app.on_event(Event::Acted(Report {
            action: Action::Stop,
            unit: "unitdeck-fail.service".into(),
            at: std::time::UNIX_EPOCH,
            outcome,
        }));
        let text = &app.status.as_ref().unwrap().text;
        assert_eq!(text, "stop unitdeck-fail.service on web-1: no answer in 120 s; the job may still be running there");
        app.history_failed("Permission denied (os error 13)");
        assert!(
            app.status
                .as_ref()
                .unwrap()
                .text
                .ends_with("there · not written to the history: Permission denied (os error 13)")
        );
    }

    #[test]
    fn quitting_while_an_action_runs_takes_a_second_q() {
        let mut app = loaded(Instant::now());
        send(&mut app, "ry");
        send(&mut app, "q");
        assert!(!app.quit);
        assert!(app.status.as_ref().unwrap().text.ends_with("q again to quit without waiting"));
        send(&mut app, "q");
        assert!(app.quit);

        let mut app = loaded(Instant::now());
        send(&mut app, "ry");
        send(&mut app, "q");
        app.on_event(done(Action::Restart, "unitdeck-fail.service", running()));
        send(&mut app, "q");
        assert!(app.quit, "once it answered, one q is enough");
    }

    #[test]
    fn a_journal_that_sudo_would_not_read_keeps_the_rule() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::Char('l')));
        let rule = SudoRule { account: "deck".into(), line: "deck ALL=...".into() };
        let reason = Some("sudo: a password is required".to_string());
        app.on_event(Event::LogEnded { id: 1, reason: reason.clone(), rule: Some(rule.clone()) });
        let logs = app.logs.as_ref().unwrap();
        assert_eq!((logs.ended.clone(), logs.rule.clone()), (Some(reason), Some(rule)));
    }

    #[test]
    fn keys_that_quit_and_help() {
        let mut app = loaded(Instant::now());
        app.on_key(key(KeyCode::Char('?')));
        assert!(app.help);
        app.on_key(key(KeyCode::Char('j')));
        assert!(!app.help, "any key closes the help");
        assert_eq!(app.on_key(key(KeyCode::F(5))), vec![Command::Refresh]);
        app.on_key(KeyEvent::new(KeyCode::Char('c'), KeyModifiers::CONTROL));
        assert!(app.quit);
    }
}
