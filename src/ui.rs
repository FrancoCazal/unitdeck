//! Drawing the state: the header, the unit table, the detail and journal
//! panes, the status line, the footer, the help and the dialogs. Nothing here
//! changes what is on screen except the page sizes the keys need.

use std::time::Instant;

use ratatui::Frame;
use ratatui::layout::{Constraint, Layout, Rect};
use ratatui::style::{Color, Modifier, Style, Stylize};
use ratatui::text::{Line, Span};
use ratatui::widgets::{Block, Cell, Clear, Padding, Paragraph, Row, Table};

use crate::app::{App, Details, Dialog, Focus, Tone};
use crate::sudo::{RULE_COMMAND, SudoRule};
use crate::systemd::{Action, LogLine, State};

/// The detail pane sits beside the table from this width; below it, it is
/// left out and the table gets the whole width.
pub const DETAIL_MIN_WIDTH: u16 = 100;

const DIM: Style = Style::new().fg(Color::DarkGray);
const FOCUSED: Style = Style::new().fg(Color::Cyan);

pub fn icon(state: State) -> Span<'static> {
    match state {
        State::Failed => Span::styled("✕", Style::new().fg(Color::Red).add_modifier(Modifier::BOLD)),
        State::Changing => Span::styled("◐", Style::new().fg(Color::Yellow)),
        State::Active => Span::styled("●", Style::new().fg(Color::Green)),
        State::Inactive => Span::styled("○", DIM),
    }
}

fn state_style(state: State) -> Style {
    match state {
        State::Failed => Style::new().fg(Color::Red),
        State::Changing => Style::new().fg(Color::Yellow),
        State::Active => Style::new().fg(Color::Green),
        State::Inactive => DIM,
    }
}

pub fn ago(now: Instant, then: Instant) -> String {
    let secs = now.saturating_duration_since(then).as_secs();
    match secs {
        0 => "just now".to_string(),
        1..=59 => format!("{secs} s ago"),
        60..=3599 => format!("{} min ago", secs / 60),
        _ => format!("{} h ago", secs / 3600),
    }
}

pub fn draw(frame: &mut Frame, app: &mut App) {
    let status_height = u16::from(app.status.is_some());
    let [header, body, status, footer] = Layout::vertical([
        Constraint::Length(1),
        Constraint::Fill(1),
        Constraint::Length(status_height),
        Constraint::Length(1),
    ])
    .areas(frame.area());
    draw_header(frame, app, header);
    draw_status(frame, app, status);
    draw_footer(frame, app, footer);

    let (top, logs) = if app.logs.is_some() {
        let [top, logs] = Layout::vertical([Constraint::Percentage(45), Constraint::Fill(1)]).areas(body);
        (top, Some(logs))
    } else {
        (body, None)
    };
    if top.width >= DETAIL_MIN_WIDTH {
        let width = (top.width / 3).clamp(40, 60);
        let [units, details] = Layout::horizontal([Constraint::Fill(1), Constraint::Length(width)]).areas(top);
        draw_units(frame, app, units);
        draw_details(frame, app, details);
    } else {
        draw_units(frame, app, top);
    }
    if let Some(area) = logs {
        draw_logs(frame, app, area);
    }
    if app.help {
        draw_help(frame, app);
    }
    if app.dialog.is_some() {
        draw_dialog(frame, app);
    }
}

fn draw_header(frame: &mut Frame, app: &App, area: Rect) {
    let mut spans =
        vec![" unitdeck ".bold().reversed(), Span::raw(" "), Span::from(app.host.clone()).bold(), Span::raw("  ")];
    if app.read_only {
        spans.push(Span::styled("read-only  ", Style::new().fg(Color::Yellow)));
    }
    match (&app.error, app.answered_at) {
        (Some(error), at) => {
            spans.push(Span::styled(format!("✕ offline: {error}"), Style::new().fg(Color::Red)));
            let since =
                at.map(|t| format!("last answer {}", ago(app.now, t))).unwrap_or_else(|| "never answered".into());
            spans.push(Span::styled(format!("  ·  {since}"), DIM));
        }
        (None, None) => spans.push(Span::styled("connecting…", Style::new().fg(Color::Yellow))),
        (None, Some(at)) => {
            spans.push(Span::styled("● online", Style::new().fg(Color::Green)));
            spans.push(Span::styled(format!("  ·  updated {}", ago(app.now, at)), DIM));
        }
    }
    if app.answered_at.is_some() {
        spans.push(Span::raw(format!("  ·  {} units", app.units.len())));
        let failed = app.failed_count();
        if failed > 0 {
            spans.push(Span::raw("  ·  "));
            spans.push(Span::styled(format!("{failed} failed"), Style::new().fg(Color::Red).bold()));
        }
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_footer(frame: &mut Frame, app: &App, area: Rect) {
    let line = if app.editing_filter {
        Line::from(vec![
            " / ".bold(),
            Span::raw(app.filter.clone()),
            "▏".slow_blink(),
            Span::styled("   Enter keep · Esc clear", DIM),
        ])
    } else {
        let mut spans = vec![Span::raw(" ")];
        let keys: Vec<(&str, &str)> = if app.focus == Focus::Logs && app.logs.is_some() {
            vec![("↑↓", "scroll"), ("End", "follow"), ("Tab", "units"), ("Esc", "close"), ("?", "help"), ("q", "quit")]
        } else {
            let mut keys = vec![("/", "filter"), ("f", "failed"), ("l", "logs")];
            if !app.read_only {
                keys.push(("s t r R e d", "actions"));
            }
            keys.extend([("Tab", "focus"), ("F5", "refresh"), ("?", "help"), ("q", "quit")]);
            // A narrow terminal leaves out what the help also lists.
            let width: usize = 1 + keys.iter().map(|(k, w)| k.chars().count() + w.chars().count() + 4).sum::<usize>();
            if width > area.width as usize {
                keys.retain(|(k, _)| !matches!(*k, "Tab" | "F5"));
            }
            keys
        };
        for (key, what) in keys {
            spans.push(Span::from(key).bold());
            spans.push(Span::styled(format!(" {what}   "), DIM));
        }
        Line::from(spans)
    };
    frame.render_widget(line, area);
}

/// The action running, or how the last one went.
fn draw_status(frame: &mut Frame, app: &App, area: Rect) {
    let Some(status) = &app.status else { return };
    let (mark, style) = match status.tone {
        Tone::Pending => ("◐", Style::new().fg(Color::Yellow)),
        Tone::Done => ("✓", Style::new().fg(Color::Green)),
        Tone::Failed => ("✕", Style::new().fg(Color::Red)),
        Tone::Note => ("·", DIM),
    };
    let mut spans = vec![Span::styled(format!(" {mark} {}", status.text), style)];
    let secs = app.now.saturating_duration_since(status.since).as_secs();
    if status.tone == Tone::Pending && secs > 0 {
        spans.push(Span::styled(format!("  {secs} s"), DIM));
    }
    frame.render_widget(Line::from(spans), area);
}

fn draw_units(frame: &mut Frame, app: &mut App, area: Rect) {
    // Two borders and the column names.
    app.unit_page = area.height.saturating_sub(3) as usize;
    let visible = app.visible();
    let mut title = vec![Span::raw(" units ")];
    if app.failed_only {
        title.push(Span::styled("failed only ", Style::new().fg(Color::Red)));
    }
    if !app.filter.is_empty() {
        title.push(Span::styled(format!("matching \"{}\" ", app.filter), Style::new().fg(Color::Cyan)));
    }
    let count = if app.answered_at.is_none() {
        String::new()
    } else if visible.len() == app.units.len() {
        format!(" {} ", app.units.len())
    } else {
        format!(" {} of {} ", visible.len(), app.units.len())
    };
    let border = if app.logs.is_some() && app.focus == Focus::Units { FOCUSED } else { Style::new() };
    let block =
        Block::bordered().title(Line::from(title)).title_top(Line::from(count).right_aligned()).border_style(border);

    if visible.is_empty() {
        let message = if app.answered_at.is_none() {
            match &app.error {
                Some(_) => "no answer yet: see the reason above".to_string(),
                None => format!("connecting to {}…", app.host),
            }
        } else if !app.filter.is_empty() {
            format!("no units match \"{}\"", app.filter)
        } else if app.failed_only {
            "no failed units".to_string()
        } else {
            "no units".to_string()
        };
        frame.render_widget(Paragraph::new(Span::styled(message, DIM)).block(block), area);
        return;
    }

    // Long names (mount units, escaped paths) are cut so the description shows.
    let longest = visible.iter().map(|u| u.name.chars().count()).max().unwrap_or(4) as u16;
    let name_width = longest.clamp(4, 44).min(area.width.saturating_sub(2) * 2 / 5);
    let offline = app.error.is_some();
    let rows: Vec<Row> = visible
        .iter()
        .map(|u| {
            let state = u.state();
            let row = Row::new(vec![
                Cell::from(icon(state)),
                Cell::from(u.name.clone()),
                Cell::from(Span::styled(u.active.clone(), state_style(state))),
                Cell::from(u.sub.clone()),
                Cell::from(Span::styled(u.enabled.clone().unwrap_or_default(), DIM)),
                Cell::from(u.description.clone()),
            ]);
            // A host that does not answer shows its last list, greyed.
            if offline { row.style(DIM) } else { row }
        })
        .collect();
    let widths = [
        Constraint::Length(1),
        Constraint::Length(name_width),
        Constraint::Length(12),
        Constraint::Length(10),
        Constraint::Length(9),
        Constraint::Fill(1),
    ];
    let header =
        Row::new(["", "UNIT", "ACTIVE", "SUB", "ENABLED", "DESCRIPTION"]).style(DIM.add_modifier(Modifier::BOLD));
    let selected = app.selected_index();
    drop(visible);
    app.table.select(selected);
    // The table keeps its scroll offset from a longer list. After a filter, or
    // a refresh with fewer units, rows before it would stay hidden with room
    // to show them, so the offset is never more than the rows that do not fit.
    let hidden = rows.len().saturating_sub(app.unit_page);
    *app.table.offset_mut() = app.table.offset().min(hidden);
    let table = Table::new(rows, widths)
        .header(header)
        .block(block)
        .row_highlight_style(Style::new().add_modifier(Modifier::REVERSED));
    frame.render_stateful_widget(table, area, &mut app.table);
}

/// What the detail pane calls each property. `Id` is the pane's title.
fn label(key: &str) -> Option<&str> {
    Some(match key {
        "Id" => return None,
        "Description" => "description",
        "LoadState" => "load",
        "ActiveState" => "active",
        "SubState" => "sub",
        "UnitFileState" => "enabled",
        "Result" => "result",
        "MainPID" => "main PID",
        "ExecMainStatus" => "exit status",
        "NRestarts" => "restarts",
        "ActiveEnterTimestamp" => "became active",
        "InactiveEnterTimestamp" => "became inactive",
        "MemoryCurrent" => "memory",
        "TasksCurrent" => "tasks",
        "FragmentPath" => "unit file",
        other => other,
    })
}

const LABEL_WIDTH: usize = 16;

/// Word-wraps `text` to `width` columns; a word longer than that is cut.
pub fn wrap(text: &str, width: usize) -> Vec<String> {
    let width = width.max(1);
    let mut lines = Vec::new();
    let mut line = String::new();
    for word in text.split_whitespace() {
        let mut word: Vec<char> = word.chars().collect();
        while word.len() > width {
            if !line.is_empty() {
                lines.push(std::mem::take(&mut line));
            }
            lines.push(word.drain(..width).collect());
        }
        let used = line.chars().count();
        if used > 0 && used + 1 + word.len() > width {
            lines.push(std::mem::take(&mut line));
        }
        if !line.is_empty() {
            line.push(' ');
        }
        line.extend(word);
    }
    if !line.is_empty() || lines.is_empty() {
        lines.push(line);
    }
    lines
}

fn draw_details(frame: &mut Frame, app: &App, area: Rect) {
    let value_width = (area.width as usize).saturating_sub(2 + LABEL_WIDTH);
    let (title, body): (String, Vec<Line>) = match &app.details {
        Details::Empty => (" details ".into(), Vec::new()),
        Details::Loading(unit) => (format!(" {unit} "), vec![Line::styled("loading…", DIM)]),
        Details::Failed { unit, error } => (
            format!(" {unit} "),
            wrap(error, value_width + LABEL_WIDTH)
                .into_iter()
                .map(|l| Line::styled(l, Style::new().fg(Color::Red)))
                .collect(),
        ),
        Details::Ready { unit, rows } => {
            let mut lines = Vec::new();
            for (key, value) in rows {
                let Some(label) = label(key) else { continue };
                let style = match (key.as_str(), value.as_str()) {
                    ("ActiveState" | "Result", "failed" | "exit-code" | "signal" | "core-dump" | "timeout") => {
                        Style::new().fg(Color::Red)
                    }
                    _ => Style::new(),
                };
                // Continuation lines sit under the value, not under the label.
                for (i, part) in wrap(value, value_width).into_iter().enumerate() {
                    let left = if i == 0 { format!("{label:<LABEL_WIDTH$}") } else { " ".repeat(LABEL_WIDTH) };
                    lines.push(Line::from(vec![Span::styled(left, DIM), Span::styled(part, style)]));
                }
            }
            (format!(" {unit} "), lines)
        }
    };
    frame.render_widget(Paragraph::new(body).block(Block::bordered().title(title)), area);
}

fn log_line(line: &LogLine) -> Line<'static> {
    let style = match line.priority {
        Some(0..=3) => Style::new().fg(Color::Red),
        Some(4) => Style::new().fg(Color::Yellow),
        Some(5) => Style::new().add_modifier(Modifier::BOLD),
        Some(7) => DIM,
        _ => Style::new(),
    };
    let mut spans = Vec::with_capacity(4);
    if let Some(time) = &line.time {
        spans.push(Span::styled(format!("{time} "), DIM));
    }
    if let Some(source) = &line.source {
        spans.push(Span::styled(format!("{source}: "), Style::new().fg(Color::Cyan)));
    }
    spans.push(Span::styled(line.message.clone(), style));
    Line::from(spans)
}

fn draw_logs(frame: &mut Frame, app: &mut App, area: Rect) {
    let Some(logs) = app.logs.as_ref() else { return };
    let status = match (&logs.ended, logs.scroll) {
        (Some(Some(reason)), _) => Span::styled(format!(" ended: {reason} "), Style::new().fg(Color::Red)),
        (Some(None), _) => Span::styled(" ended ", DIM),
        (None, 0) => Span::styled(" following ", Style::new().fg(Color::Green)),
        (None, n) => Span::styled(format!(" {n} lines up · End to follow "), Style::new().fg(Color::Yellow)),
    };
    let border = if app.focus == Focus::Logs { FOCUSED } else { Style::new() };
    let block = Block::bordered()
        .title(format!(" logs · {} · UTC ", logs.unit))
        .title_top(Line::from(status).right_aligned())
        .border_style(border);
    let inner = block.inner(area);
    let height = inner.height as usize;
    let end = logs.lines.len().saturating_sub(logs.scroll);
    let start = end.saturating_sub(height);
    let lines: Vec<Line> = if let (true, Some(rule)) = (logs.lines.is_empty(), &logs.rule) {
        journal_rule(&app.host, rule)
    } else if logs.lines.is_empty() {
        let note = if logs.ended.is_some() { "no entries" } else { "waiting for the journal…" };
        vec![Line::styled(note, DIM)]
    } else {
        logs.lines.range(start..end).map(log_line).collect()
    };
    frame.render_widget(Paragraph::new(lines).block(block), area);
    app.log_page = height;
}

/// What to do when sudo would not read the journal: the group, or the rule.
fn journal_rule(host: &str, rule: &SudoRule) -> Vec<Line<'static>> {
    let code = Style::new().fg(Color::Cyan);
    vec![
        Line::raw(format!("Reading this journal on {host} needs sudo, and sudo wants a password. Either:")),
        Line::raw(format!("  add {} to the systemd-journal group on {host}, then start unitdeck again:", rule.account)),
        Line::styled(format!("    sudo usermod -aG systemd-journal {}", rule.account), code),
        Line::raw(format!("  or add this rule on {host} with {RULE_COMMAND} (docs/setup.md, step 3):")),
        Line::styled(format!("    {}", rule.line), code),
    ]
}

fn draw_help(frame: &mut Frame, app: &App) {
    let rows: &[(&str, &str)] = &[
        ("↑ ↓  j k", "move, or scroll the journal"),
        ("PgUp PgDn", "a page"),
        ("Home End  g G", "first and last; End follows the journal"),
        ("/", "filter units by name"),
        ("f", "failed units only"),
        ("l  Enter", "open or close the selected unit's journal"),
        ("Tab", "move between the units and the journal"),
        ("Esc", "close the journal, or clear the filter"),
        ("F5", "refresh now"),
        ("s t r R", "start, stop, restart, reload the selected unit"),
        ("e d", "enable, disable it at boot"),
        ("q  Ctrl-C", "quit"),
    ];
    let note = if app.read_only {
        format!(" {} is read-only: no actions", app.host)
    } else {
        " every action asks first; a protected unit, its name typed".to_string()
    };
    let lines: Vec<Line> = rows
        .iter()
        .map(|(keys, what)| Line::from(vec![Span::from(format!(" {keys:<15}")).bold(), Span::raw(*what)]))
        .chain([Line::raw(""), Line::styled(note, DIM)])
        .collect();
    let area = frame.area().centered(Constraint::Length(66), Constraint::Length(lines.len() as u16 + 2));
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(Block::bordered().title(" keys ").border_style(FOCUSED)), area);
}

/// Prose in a dialog wraps at this width; commands and the rule do not.
const DIALOG_TEXT: usize = 62;

fn prose(text: &str, style: Style) -> impl Iterator<Item = Line<'static>> {
    wrap(text, DIALOG_TEXT).into_iter().map(move |l| Line::styled(l, style))
}

fn capitalized(word: &str) -> String {
    let mut chars = word.chars();
    chars.next().map(|c| c.to_uppercase().chain(chars).collect()).unwrap_or_default()
}

/// "Restart nginx.service on web-1?" with `y`, or with the name to type for a
/// protected unit (docs/decisions/0004).
fn confirm_dialog(app: &App, action: Action, unit: &str, typed: Option<&str>) -> (String, Vec<Line<'static>>, Style) {
    let verb = action.verb();
    let mut lines = vec![Line::from(format!("{} {unit} on {}?", capitalized(verb), app.host)).bold()];
    if let Some(note) = action.note() {
        lines.extend(prose(note, Style::new()));
    }
    lines.push(Line::raw(""));
    match typed {
        None => {
            lines.push(Line::from(vec![
                Span::from("y").bold(),
                Span::styled(format!(" {verb}   any other key cancels"), DIM),
            ]));
            (format!(" {verb} "), lines, FOCUSED)
        }
        Some(typed) => {
            lines.extend(prose(&format!("{unit} is protected: type its name to {verb} it."), Style::new()));
            let style = if typed == unit { Style::new().fg(Color::Green) } else { Style::new().fg(Color::Yellow) };
            lines.push(Line::from(vec![
                Span::styled("> ", DIM),
                Span::styled(typed.to_string(), style),
                "▏".slow_blink(),
            ]));
            lines.push(Line::raw(""));
            lines.push(Line::from(vec![
                Span::from("Enter").bold(),
                Span::styled(format!(" {verb}   "), DIM),
                Span::from("Esc").bold(),
                Span::styled(" cancel", DIM),
            ]));
            (format!(" {verb} · protected "), lines, Style::new().fg(Color::Red))
        }
    }
}

/// sudo would not run the action: why, and the rule that lets it
/// (docs/decisions/0006).
fn rule_dialog(app: &App, failed: &str, rule: &SudoRule) -> (String, Vec<Line<'static>>, Style) {
    let code = Style::new().fg(Color::Cyan);
    let mut lines: Vec<Line> = prose(failed, Style::new().fg(Color::Red)).collect();
    lines.push(Line::raw(""));
    lines.extend(prose("unitdeck runs sudo -n, which fails instead of asking for a password.", Style::new()));
    lines.push(Line::raw(format!("To allow it, run this on {}:", app.host)));
    lines.push(Line::styled(format!("  {RULE_COMMAND}"), code));
    lines.push(Line::raw("and add this line:"));
    lines.push(Line::styled(format!("  {}", rule.line), code));
    lines.push(Line::raw(""));
    lines.push(Line::styled("docs/setup.md, step 3 · any key closes", DIM));
    (format!(" sudo wants a password on {} ", app.host), lines, Style::new().fg(Color::Yellow))
}

fn draw_dialog(frame: &mut Frame, app: &App) {
    let (title, lines, border) = match &app.dialog {
        Some(Dialog::Confirm { action, unit, typed }) => confirm_dialog(app, *action, unit, typed.as_deref()),
        Some(Dialog::Rule { failed, rule }) => rule_dialog(app, failed, rule),
        None => return,
    };
    let screen = frame.area();
    // Two borders and a space of padding on each side.
    let widest = lines.iter().map(Line::width).max().unwrap_or(0).max(title.chars().count());
    let width = (widest as u16).saturating_add(4).max(40).min(screen.width);
    let height = (lines.len() as u16 + 2).min(screen.height);
    let area = screen.centered(Constraint::Length(width), Constraint::Length(height));
    let block = Block::bordered().title(title).border_style(border).padding(Padding::horizontal(1));
    frame.render_widget(Clear, area);
    frame.render_widget(Paragraph::new(lines).block(block), area);
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use ratatui::Terminal;
    use ratatui::backend::TestBackend;

    use super::*;
    use crate::systemd::{detail_rows, parse_show, parse_units_json};
    use crate::worker::Event;

    const UNITS_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.json");
    const SHOW_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/show-failed.txt");

    fn screen(app: &mut App, width: u16, height: u16) -> Vec<String> {
        let mut terminal = Terminal::new(TestBackend::new(width, height)).unwrap();
        terminal.draw(|f| draw(f, app)).unwrap();
        let buffer = terminal.backend().buffer().clone();
        (0..height).map(|y| (0..width).map(|x| buffer[(x, y)].symbol().to_string()).collect::<String>()).collect()
    }

    fn loaded() -> App {
        let start = Instant::now();
        let mut app = App::new("web-1", start);
        app.on_event(Event::Units(parse_units_json(UNITS_JSON).unwrap()));
        app.now = start + Duration::from_secs(3);
        app
    }

    #[test]
    fn before_the_first_answer() {
        let mut app = App::new("web-1", Instant::now());
        let lines = screen(&mut app, 80, 10);
        assert!(lines[0].contains("web-1  connecting…"), "{}", lines[0]);
        assert!(lines.iter().any(|l| l.contains("connecting to web-1…")));
    }

    #[test]
    fn the_failed_unit_is_the_first_row_with_details_beside_it() {
        let mut app = loaded();
        let rows = detail_rows(&parse_show(SHOW_FAILED));
        app.on_event(Event::Details { unit: "unitdeck-fail.service".into(), result: Ok(rows) });
        let lines = screen(&mut app, 140, 20);
        assert!(lines[0].contains("● online  ·  updated 3 s ago  ·  197 units  ·  1 failed"), "{}", lines[0]);
        assert!(lines[2].contains("UNIT") && lines[2].contains("DESCRIPTION"), "{}", lines[2]);
        assert!(lines[3].contains("✕ unitdeck-fail.service") && lines[3].contains("failed"), "{}", lines[3]);
        assert!(lines.iter().any(|l| l.contains("result          exit-code")), "{lines:#?}");
        // 140 columns: a 46-column pane, values 28 wide, the description wraps under itself.
        let at =
            lines.iter().position(|l| l.contains("description     unitdeck test: a service ")).expect("description");
        assert!(lines[at + 1].contains(&format!("│{}that fails", " ".repeat(LABEL_WIDTH))), "{}", lines[at + 1]);
        assert!(lines[19].contains("/ filter"), "{}", lines[19]);
    }

    #[test]
    fn wrapping_keeps_words_and_cuts_long_ones() {
        assert_eq!(wrap("unitdeck test: a service that fails", 16), ["unitdeck test: a", "service that", "fails"]);
        assert_eq!(wrap("/etc/systemd/system/x.service", 10), ["/etc/syste", "md/system/", "x.service"]);
        assert_eq!(wrap("", 10), [""]);
    }

    #[test]
    fn narrow_terminals_leave_the_details_out() {
        let mut app = loaded();
        let lines = screen(&mut app, 80, 12);
        assert!(!lines.iter().any(|l| l.contains("loading…")));
        assert!(lines[3].contains("unitdeck-fail.service"));
    }

    #[test]
    fn an_offline_host_says_why_and_since_when() {
        let mut app = loaded();
        app.on_event(Event::RefreshFailed("ssh: connect to host web-1 port 22: Connection timed out".into()));
        app.now += Duration::from_secs(60);
        let lines = screen(&mut app, 140, 10);
        assert!(
            lines[0].contains("✕ offline: ssh: connect to host web-1 port 22: Connection timed out"),
            "{}",
            lines[0]
        );
        assert!(lines[0].contains("last answer 1 min ago"), "{}", lines[0]);
        assert!(lines[3].contains("unitdeck-fail.service"), "the last list stays");
    }

    #[test]
    fn the_journal_pane_shows_the_newest_lines_with_the_unit() {
        let mut app = loaded();
        app.on_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('l')));
        for i in 0..40 {
            let line = LogLine {
                time: Some("11-29 06:14:02".into()),
                priority: Some(if i == 39 { 3 } else { 6 }),
                source: Some("sh".into()),
                message: format!("message {i}"),
            };
            app.on_event(Event::Log { id: 1, line });
        }
        let lines = screen(&mut app, 120, 30);
        let text = lines.join("\n");
        assert!(text.contains("logs · unitdeck-fail.service · UTC"), "{text}");
        assert!(text.contains(" following "));
        assert!(text.contains("11-29 06:14:02 sh: message 39"));
        assert!(!text.contains("message 20\n") && !text.contains("message 0 "), "only the newest lines fit");
        assert!(app.log_page > 0);
    }

    fn press(app: &mut App, keys: &str) {
        for c in keys.chars() {
            app.on_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(c)));
        }
    }

    #[test]
    fn an_action_dialog_names_the_action_the_unit_and_the_host() {
        let mut app = loaded();
        press(&mut app, "r");
        let text = screen(&mut app, 100, 20).join("\n");
        assert!(text.contains("Restart unitdeck-fail.service on web-1?"), "{text}");
        assert!(text.contains("y restart   any other key cancels"), "{text}");

        press(&mut app, "ne");
        let text = screen(&mut app, 100, 20).join("\n");
        assert!(text.contains("Enable unitdeck-fail.service on web-1?"), "{text}");
        assert!(text.contains("It will start at boot. It is not started now."), "{text}");
    }

    #[test]
    fn a_protected_unit_asks_for_its_name() {
        let mut app = App::new("web-1", Instant::now());
        app.protected = vec!["ssh.service".into()];
        app.on_event(Event::Units(parse_units_json(r#"[{"unit":"ssh.service","load":"loaded","active":"active","sub":"running","description":"OpenBSD Secure Shell server"}]"#).unwrap()));
        press(&mut app, "tssh.");
        let text = screen(&mut app, 100, 20).join("\n");
        assert!(text.contains(" stop · protected "), "{text}");
        assert!(text.contains("Stop ssh.service on web-1?"), "{text}");
        assert!(text.contains("ssh.service is protected: type its name to stop it."), "{text}");
        assert!(text.contains("> ssh."), "{text}");
        assert!(text.contains("Enter stop   Esc cancel"), "{text}");
    }

    #[test]
    fn the_rule_to_add_when_sudo_wants_a_password_is_shown_whole() {
        let mut app = loaded();
        let rule = SudoRule {
            account: "deck".into(),
            line: "deck ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl".into(),
        };
        app.dialog = Some(Dialog::Rule {
            failed: "stop unitdeck-fail.service on web-1 failed: sudo: a password is required".into(),
            rule: rule.clone(),
        });
        let text = screen(&mut app, 120, 24).join("\n");
        assert!(text.contains(" sudo wants a password on web-1 "), "{text}");
        assert!(text.contains("sudo visudo -f /etc/sudoers.d/unitdeck"), "{text}");
        assert!(text.contains(&rule.line), "the rule is on one line, to copy: {text}");

        app.dialog = None;
        press(&mut app, "l");
        app.on_event(Event::LogEnded { id: 1, reason: Some("sudo: a password is required".into()), rule: Some(rule) });
        let text = screen(&mut app, 120, 30).join("\n");
        assert!(text.contains("ended: sudo: a password is required"), "{text}");
        assert!(text.contains("sudo usermod -aG systemd-journal deck"), "{text}");
        assert!(text.contains("deck ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl"), "{text}");
    }

    #[test]
    fn the_status_line_sits_above_the_keys() {
        let mut app = loaded();
        let lines = screen(&mut app, 100, 12);
        assert!(lines[11].contains("s t r R e d actions   Tab focus   F5 refresh"), "{}", lines[11]);
        let narrow = screen(&mut app, 80, 12);
        assert!(narrow[11].contains("s t r R e d actions   ? help"), "the help lists the rest: {}", narrow[11]);

        press(&mut app, "ry");
        app.now += Duration::from_secs(4);
        let lines = screen(&mut app, 100, 12);
        assert!(lines[10].contains("◐ restarting unitdeck-fail.service on web-1…  4 s"), "{}", lines[10]);
        assert!(lines[11].contains("/ filter"), "{}", lines[11]);
    }

    #[test]
    fn a_read_only_host_says_so_and_lists_no_actions() {
        let mut app = loaded();
        app.read_only = true;
        let lines = screen(&mut app, 120, 12);
        assert!(lines[0].contains("web-1  read-only  ● online"), "{}", lines[0]);
        assert!(!lines[11].contains("actions"), "{}", lines[11]);
        app.help = true;
        let text = screen(&mut app, 120, 24).join("\n");
        assert!(text.contains("web-1 is read-only: no actions"), "{text}");
    }

    #[test]
    fn a_shorter_list_after_a_filter_shows_from_its_first_row() {
        use crossterm::event::{KeyCode, KeyEvent};
        let mut app = loaded();
        app.on_key(KeyEvent::from(KeyCode::End));
        screen(&mut app, 100, 12);
        for key in [KeyCode::Char('/'), KeyCode::Char('g'), KeyCode::Char('e')]
            .into_iter()
            .chain("tty".chars().map(KeyCode::Char))
            .chain([KeyCode::Enter])
        {
            app.on_key(KeyEvent::from(key));
        }
        let lines = screen(&mut app, 100, 12);
        assert!(lines[1].contains("7 of 197"), "{}", lines[1]);
        // Seven rows fit: every match shows, the selected one last.
        assert!(lines[3].contains("● getty@tty1.service"), "{lines:#?}");
        assert!(lines[9].contains("○ serial-getty@ttyS0"), "{lines:#?}");
    }

    #[test]
    fn filter_and_help() {
        let mut app = loaded();
        app.on_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char('/')));
        for c in "zzz".chars() {
            app.on_key(crossterm::event::KeyEvent::from(crossterm::event::KeyCode::Char(c)));
        }
        let lines = screen(&mut app, 100, 10);
        assert!(lines[1].contains("matching \"zzz\"") && lines[1].contains("0 of 197"), "{}", lines[1]);
        assert!(lines.iter().any(|l| l.contains("no units match \"zzz\"")));
        assert!(lines[9].contains("/ zzz"), "{}", lines[9]);

        app.editing_filter = false;
        app.help = true;
        let lines = screen(&mut app, 100, 20);
        assert!(lines.iter().any(|l| l.contains("filter units by name")));
        assert!(lines.iter().any(|l| l.contains("start, stop, restart, reload the selected unit")));
        assert!(lines.iter().any(|l| l.contains("every action asks first")));
    }
}
