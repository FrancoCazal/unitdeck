//! Everything on screen, changed only by keys, by the worker's events and by
//! the clock. Nothing here waits: what needs the host goes out as a command.

use std::collections::VecDeque;
use std::time::{Duration, Instant};

use crossterm::event::{KeyCode, KeyEvent, KeyModifiers};
use ratatui::widgets::TableState;

use crate::systemd::{LogLine, State, Unit};
use crate::worker::{Command, Event};

/// How long the selection rests on a unit before its details are fetched, so
/// holding an arrow key does not send one `systemctl show` per row.
pub const DETAIL_DELAY: Duration = Duration::from_millis(400);
/// The journal pane keeps at most this many lines.
pub const LOG_LIMIT: usize = 5000;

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
    selected: Option<String>,
    last_index: usize,
    detail_due: Option<(String, Instant)>,
    next_follow: u64,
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
            selected: None,
            last_index: 0,
            detail_due: None,
            next_follow: 1,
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
            Event::Units(mut units) => {
                units.sort_by(|a, b| (a.state(), &a.name).cmp(&(b.state(), &b.name)));
                self.units = units;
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
            Event::LogEnded { id, reason } => {
                if let Some(logs) = self.logs.as_mut().filter(|l| l.id == id) {
                    logs.ended = Some(reason);
                }
            }
        }
        Vec::new()
    }

    pub fn on_tick(&mut self, now: Instant) -> Vec<Command> {
        self.now = now;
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
        if self.help {
            match key.code {
                KeyCode::Char('q') => self.quit = true,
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
        let logs_focused = self.focus == Focus::Logs && self.logs.is_some();
        match key.code {
            KeyCode::Char('q') => self.quit = true,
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
        self.logs = Some(Logs { unit: unit.clone(), id, lines: VecDeque::new(), scroll: 0, ended: None });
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

        app.on_event(Event::LogEnded { id: 1, reason: Some("Connection closed".into()) });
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
