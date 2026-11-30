//! What unitdeck asks systemd, and how it reads the answers.
//!
//! Everything goes through `systemctl` and `journalctl` (docs/decisions/0002),
//! with their JSON output where the host's systemd has it, and plain text
//! otherwise. The parsers are pure functions, tested on outputs recorded from
//! a real systemd (tests/fixtures).

use anyhow::{Context, Result};
use serde::Deserialize;

pub const LIST_UNITS_JSON: &[&str] = &["systemctl", "list-units", "--all", "--output=json", "--no-pager"];
pub const LIST_UNITS_PLAIN: &[&str] = &["systemctl", "list-units", "--all", "--plain", "--no-legend", "--no-pager"];
pub const LIST_FILES_JSON: &[&str] = &["systemctl", "list-unit-files", "--output=json", "--no-pager"];
pub const LIST_FILES_PLAIN: &[&str] = &["systemctl", "list-unit-files", "--plain", "--no-legend", "--no-pager"];

/// The properties the detail pane shows, in this order.
pub const DETAIL_PROPERTIES: &[&str] = &[
    "Id",
    "Description",
    "LoadState",
    "ActiveState",
    "SubState",
    "UnitFileState",
    "Result",
    "MainPID",
    "ExecMainStatus",
    "NRestarts",
    "ActiveEnterTimestamp",
    "InactiveEnterTimestamp",
    "MemoryCurrent",
    "TasksCurrent",
    "FragmentPath",
];

/// How many journal lines to show before following.
pub const JOURNAL_BACKLOG: usize = 200;

/// The unit's name goes after `--`: `-.mount`, the root file system, would
/// otherwise be read as options.
pub fn show_args(unit: &str) -> Vec<String> {
    let props = DETAIL_PROPERTIES.join(",");
    ["systemctl", "show", "--no-pager", "-p", &props, "--", unit].map(String::from).to_vec()
}

/// What a key asks systemd to do to a unit. Each one is confirmed first
/// (docs/decisions/0004).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Action {
    Start,
    Stop,
    Restart,
    Reload,
    Enable,
    Disable,
}

impl Action {
    pub fn from_key(key: char) -> Option<Action> {
        Some(match key {
            's' => Action::Start,
            't' => Action::Stop,
            'r' => Action::Restart,
            'R' => Action::Reload,
            'e' => Action::Enable,
            'd' => Action::Disable,
            _ => return None,
        })
    }

    /// systemctl's verb for it, which is also what the history calls it.
    pub fn verb(self) -> &'static str {
        match self {
            Action::Start => "start",
            Action::Stop => "stop",
            Action::Restart => "restart",
            Action::Reload => "reload",
            Action::Enable => "enable",
            Action::Disable => "disable",
        }
    }

    pub fn done(self) -> &'static str {
        match self {
            Action::Start => "started",
            Action::Stop => "stopped",
            Action::Restart => "restarted",
            Action::Reload => "reloaded",
            Action::Enable => "enabled",
            Action::Disable => "disabled",
        }
    }

    pub fn doing(self) -> &'static str {
        match self {
            Action::Start => "starting",
            Action::Stop => "stopping",
            Action::Restart => "restarting",
            Action::Reload => "reloading",
            Action::Enable => "enabling",
            Action::Disable => "disabling",
        }
    }

    /// What the dialog adds when the verb alone could mislead.
    pub fn note(self) -> Option<&'static str> {
        match self {
            Action::Reload => Some("It reads its configuration again without a restart; not every unit can."),
            Action::Enable => Some("It will start at boot. It is not started now."),
            Action::Disable => Some("It will not start at boot. If it is running, it keeps running."),
            _ => None,
        }
    }

    /// The actions that can cut off a protected unit, which ask for its name
    /// typed: stop, restart and disable.
    pub fn asks_for_name(self) -> bool {
        matches!(self, Action::Stop | Action::Restart | Action::Disable)
    }

    /// Enable and disable change the unit file, not whether the unit runs.
    pub fn about_unit_file(self) -> bool {
        matches!(self, Action::Enable | Action::Disable)
    }
}

/// `systemctl <verb> -- <unit>`; sudo is put in front by the caller when the
/// account needs it.
pub fn action_args(action: Action, unit: &str) -> Vec<String> {
    ["systemctl", action.verb(), "--", unit].map(String::from).to_vec()
}

/// Why an action failed: the last line systemctl, sudo or ssh wrote, leaving
/// out the "See systemctl status ... for details." that follows a failed job.
pub fn action_failure(stderr: &str) -> Option<String> {
    stderr
        .lines()
        .map(str::trim)
        .rfind(|line| !line.is_empty() && !(line.starts_with("See ") && line.ends_with("for details.")))
        .map(str::to_string)
}

/// What is read right after an action, to say how the unit ended up.
pub const AFTER_PROPERTIES: &str = "ActiveState,SubState,Result,UnitFileState";

pub fn after_args(unit: &str) -> Vec<String> {
    ["systemctl", "show", "--no-pager", "-p", AFTER_PROPERTIES, "--", unit].map(String::from).to_vec()
}

/// A unit's state right after an action.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct After {
    pub active: String,
    pub sub: String,
    pub result: String,
    pub enabled: String,
}

pub fn parse_after(text: &str) -> After {
    let mut after = After::default();
    for (key, value) in parse_show(text) {
        match key.as_str() {
            "ActiveState" => after.active = value,
            "SubState" => after.sub = value,
            "Result" => after.result = value,
            "UnitFileState" => after.enabled = value,
            _ => {}
        }
    }
    after
}

impl After {
    /// How the status line and the history put it: `active (running)`,
    /// `failed (exit-code)`, or the unit file's state after enable and disable.
    pub fn describe(&self, action: Action) -> String {
        if action.about_unit_file() && !self.enabled.is_empty() {
            return self.enabled.clone();
        }
        match self.active.as_str() {
            "failed" if !self.result.is_empty() => format!("failed ({})", self.result),
            active if !self.sub.is_empty() => format!("{active} ({})", self.sub),
            active => active.to_string(),
        }
    }
}

pub fn journal_args(unit: &str) -> Vec<String> {
    vec![
        "journalctl".into(),
        "-u".into(),
        unit.into(),
        "-n".into(),
        JOURNAL_BACKLOG.to_string(),
        "-f".into(),
        "-o".into(),
        "json".into(),
        "--no-pager".into(),
    ]
}

/// One unit, as `systemctl list-units` reports it, with whether it is enabled
/// from `list-unit-files` when that answered.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    pub name: String,
    pub load: String,
    pub active: String,
    pub sub: String,
    pub description: String,
    pub enabled: Option<String>,
}

/// What a unit's state means for sorting and color.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum State {
    Failed,
    Changing,
    Active,
    Inactive,
}

impl Unit {
    /// Failed is what `systemctl --failed` lists, plus unit files systemd could
    /// not load. A unit that is only referenced and not installed (`not-found`,
    /// dozens on any host with `--all`) is inactive, not a failure: putting
    /// those first would bury the real one.
    pub fn state(&self) -> State {
        match self.active.as_str() {
            "failed" => State::Failed,
            _ if self.load == "error" || self.load == "bad-setting" => State::Failed,
            "active" => State::Active,
            "activating" | "deactivating" | "reloading" | "refreshing" | "maintenance" => State::Changing,
            _ => State::Inactive,
        }
    }
}

#[derive(Deserialize)]
struct RawUnit {
    unit: String,
    #[serde(default)]
    load: String,
    #[serde(default)]
    active: String,
    #[serde(default)]
    sub: String,
    #[serde(default)]
    description: String,
}

/// `systemctl list-units --output=json`: an array of objects with `unit`,
/// `load`, `active`, `sub`, `job` and `description`.
pub fn parse_units_json(text: &str) -> Result<Vec<Unit>> {
    let raw: Vec<RawUnit> = serde_json::from_str(text.trim()).context("list-units did not answer with JSON")?;
    Ok(raw
        .into_iter()
        .map(|r| Unit {
            name: r.unit,
            load: r.load,
            active: r.active,
            sub: r.sub,
            description: r.description,
            enabled: None,
        })
        .collect())
}

/// Splits off the first `n` whitespace-separated fields; the rest of the line,
/// spaces kept, is the last element.
fn fields(line: &str, n: usize) -> Option<(Vec<&str>, &str)> {
    let mut rest = line.trim_start();
    let mut out = Vec::with_capacity(n);
    for _ in 0..n {
        let end = rest.find(char::is_whitespace).unwrap_or(rest.len());
        if end == 0 {
            return None;
        }
        out.push(&rest[..end]);
        rest = rest[end..].trim_start();
    }
    Some((out, rest.trim_end()))
}

/// `systemctl list-units --plain --no-legend`, for a systemd without JSON:
/// `UNIT LOAD ACTIVE SUB DESCRIPTION...`, one per line, in padded columns.
///
/// When some unit has a job queued, a `JOB` column appears before the
/// description, blank on every other line. It is found by alignment: the text
/// after `SUB` starts at one offset on lines with a job and at a later one on
/// the rest, which is where the description column starts.
pub fn parse_units_plain(text: &str) -> Vec<Unit> {
    let rows: Vec<(Vec<&str>, &str, usize)> = text
        .lines()
        .filter_map(|line| {
            // Without --plain, failed units carry a marker; strip it either way.
            let line = line.trim_start().trim_start_matches(['●', '*']).trim_start();
            let (f, rest) = fields(line, 4)?;
            let offset = rest.as_ptr() as usize - line.as_ptr() as usize;
            Some((f, rest, offset))
        })
        .collect();
    let mut offsets: Vec<usize> = rows.iter().filter(|(_, rest, _)| !rest.is_empty()).map(|r| r.2).collect();
    offsets.sort_unstable();
    offsets.dedup();
    let job_column = match offsets[..] {
        [job, description, ..] => Some((job, description)),
        _ => None,
    };
    rows.into_iter()
        .map(|(f, rest, offset)| {
            let description = match job_column {
                Some((job, description)) if offset == job => rest.get(description - job..).map(str::trim).unwrap_or(""),
                _ => rest,
            };
            Unit {
                name: f[0].to_string(),
                load: f[1].to_string(),
                active: f[2].to_string(),
                sub: f[3].to_string(),
                description: description.to_string(),
                enabled: None,
            }
        })
        .collect()
}

#[derive(Deserialize)]
struct RawFile {
    #[serde(alias = "unit file", alias = "unit")]
    unit_file: String,
    state: String,
}

/// `systemctl list-unit-files --output=json`: `unit_file`, `state`, `preset`.
pub fn parse_unit_files_json(text: &str) -> Result<Vec<(String, String)>> {
    let raw: Vec<RawFile> = serde_json::from_str(text.trim()).context("list-unit-files did not answer with JSON")?;
    Ok(raw.into_iter().map(|r| (r.unit_file, r.state)).collect())
}

/// `systemctl list-unit-files --plain --no-legend`: `UNIT STATE [PRESET]`.
pub fn parse_unit_files_plain(text: &str) -> Vec<(String, String)> {
    text.lines()
        .filter_map(|line| {
            let (f, _) = fields(line, 2)?;
            Some((f[0].to_string(), f[1].to_string()))
        })
        .collect()
}

/// Puts each unit file's state (enabled, disabled, static...) on its unit.
/// Instances such as `getty@tty1.service` take their template's state.
pub fn merge_enabled(units: &mut [Unit], files: &[(String, String)]) {
    use std::collections::HashMap;
    let by_name: HashMap<&str, &str> = files.iter().map(|(n, s)| (n.as_str(), s.as_str())).collect();
    for unit in units {
        let template = unit
            .name
            .split_once('@')
            .and_then(|(prefix, rest)| rest.rsplit_once('.').map(|(_, kind)| format!("{prefix}@.{kind}")));
        unit.enabled = by_name
            .get(unit.name.as_str())
            .or_else(|| template.as_deref().and_then(|t| by_name.get(t)))
            .map(|s| s.to_string());
    }
}

/// `systemctl show -p ...`: `Key=value` lines, in the order systemd prints them.
pub fn parse_show(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|line| line.split_once('=')).map(|(k, v)| (k.to_string(), v.to_string())).collect()
}

/// The detail pane's rows: the properties in DETAIL_PROPERTIES order, without
/// the ones systemd left empty or unset.
pub fn detail_rows(props: &[(String, String)]) -> Vec<(String, String)> {
    DETAIL_PROPERTIES
        .iter()
        .filter_map(|key| {
            let value = props.iter().find(|(k, _)| k == key).map(|(_, v)| v.as_str())?;
            if value.is_empty() || value == "[not set]" || (*key == "MainPID" && value == "0") {
                return None;
            }
            let shown = match *key {
                "MemoryCurrent" => value.parse::<u64>().map(human_bytes).unwrap_or_else(|_| value.to_string()),
                _ => value.to_string(),
            };
            Some((key.to_string(), shown))
        })
        .collect()
}

fn human_bytes(n: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KiB", "MiB", "GiB", "TiB"];
    let mut value = n as f64;
    let mut i = 0;
    while value >= 1024.0 && i < UNITS.len() - 1 {
        value /= 1024.0;
        i += 1;
    }
    if i == 0 { format!("{n} B") } else { format!("{value:.1} {}", UNITS[i]) }
}

/// One journal entry, as the log pane shows it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LogLine {
    /// `MM-DD HH:MM:SS`, in UTC.
    pub time: Option<String>,
    /// syslog priority: 0 emergency to 7 debug.
    pub priority: Option<u8>,
    pub source: Option<String>,
    pub message: String,
}

/// One line of `journalctl -o json`. `MESSAGE` is a string, or an array of
/// bytes when it is not valid UTF-8, or null.
pub fn parse_journal_line(line: &str) -> Option<LogLine> {
    let value: serde_json::Value = serde_json::from_str(line.trim()).ok()?;
    let obj = value.as_object()?;
    let text = |key: &str| obj.get(key).and_then(|v| v.as_str()).map(str::to_string);
    let message = match obj.get("MESSAGE") {
        Some(serde_json::Value::String(s)) => s.clone(),
        Some(serde_json::Value::Array(bytes)) => {
            let raw: Vec<u8> = bytes.iter().filter_map(|b| b.as_u64()).map(|b| b as u8).collect();
            String::from_utf8_lossy(&raw).replace('\0', "")
        }
        _ => String::new(),
    };
    let time = text("__REALTIME_TIMESTAMP").and_then(|t| t.parse::<i64>().ok()).map(format_utc_micros);
    let priority = text("PRIORITY").and_then(|p| p.parse::<u8>().ok());
    let source = text("SYSLOG_IDENTIFIER").or_else(|| text("_COMM"));
    Some(LogLine { time, priority, source, message })
}

/// Microseconds since the epoch as `MM-DD HH:MM:SS` in UTC.
pub fn format_utc_micros(micros: i64) -> String {
    let [_, month, day, h, m, s] = utc_parts(micros.div_euclid(1_000_000));
    format!("{month:02}-{day:02} {h:02}:{m:02}:{s:02}")
}

/// Seconds since the epoch as year, month, day, hour, minute and second in
/// UTC, without a date library: days to a civil date by Howard Hinnant's
/// algorithm.
pub fn utc_parts(secs: i64) -> [i64; 6] {
    let days = secs.div_euclid(86_400);
    let rem = secs.rem_euclid(86_400);
    let (h, m, s) = (rem / 3600, (rem % 3600) / 60, rem % 60);
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    [year, month, day, h, m, s]
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNITS_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.json");
    const UNITS_PLAIN: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-units.txt");
    const FILES_JSON: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-unit-files.json");
    const FILES_PLAIN: &str = include_str!("../tests/fixtures/ubuntu-24.04/list-unit-files.txt");
    const SHOW_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/show-failed.txt");
    const SHOW_RUNNING: &str = include_str!("../tests/fixtures/ubuntu-24.04/show-running.txt");
    const JOURNAL_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/journal-failed.jsonl");
    const JOURNAL_BYTES: &str = include_str!("../tests/fixtures/journal-bytes.jsonl");
    const START_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/start-failed.txt");
    const RELOAD_FAILED: &str = include_str!("../tests/fixtures/ubuntu-24.04/reload-failed.txt");

    fn find<'a>(units: &'a [Unit], name: &str) -> &'a Unit {
        units.iter().find(|u| u.name == name).unwrap_or_else(|| panic!("{name} missing"))
    }

    #[test]
    fn json_and_plain_list_the_same_units() {
        let json = parse_units_json(UNITS_JSON).unwrap();
        let plain = parse_units_plain(UNITS_PLAIN);
        assert_eq!(json.len(), 197);
        assert_eq!(json, plain, "the plain fallback reads what the JSON says");
        let failed = find(&json, "unitdeck-fail.service");
        assert_eq!((failed.active.as_str(), failed.sub.as_str()), ("failed", "failed"));
        assert_eq!(failed.description, "unitdeck test: a service that fails");
        assert_eq!(failed.state(), State::Failed);
        assert_eq!(find(&json, "unitdeck-sleep.service").state(), State::Active);
        assert_eq!(find(&json, "dev-vda.device").state(), State::Changing);
        let not_found = find(&json, "home.mount");
        assert_eq!((not_found.load.as_str(), not_found.state()), ("not-found", State::Inactive));
        let failed: Vec<&str> = json.iter().filter(|u| u.state() == State::Failed).map(|u| u.name.as_str()).collect();
        assert_eq!(failed, ["unitdeck-fail.service"], "only the real failure is red");
    }

    #[test]
    fn plain_output_with_markers_still_parses() {
        let units = parse_units_plain("● nginx.service loaded failed failed A high performance web server\n");
        assert_eq!(units[0].name, "nginx.service");
        assert_eq!(units[0].description, "A high performance web server");
        assert!(parse_units_plain("\n   \n").is_empty());
    }

    #[test]
    fn a_job_column_is_told_apart_from_the_description() {
        let text = "\
a.service  loaded active   running       Starts with start in the description
b.service  loaded inactive dead    start B, waiting
c.service  loaded active   exited        start of something
";
        let units = parse_units_plain(text);
        let descriptions: Vec<&str> = units.iter().map(|u| u.description.as_str()).collect();
        assert_eq!(descriptions, ["Starts with start in the description", "B, waiting", "start of something"]);
        let fixture = parse_units_plain(UNITS_PLAIN);
        assert_eq!(find(&fixture, "dev-ttyS0.device").description, "/dev/ttyS0");
        assert_eq!(find(&fixture, "serial-getty@ttyS0.service").description, "Serial Getty on ttyS0");
    }

    #[test]
    fn json_that_is_not_json_is_an_error_so_the_caller_falls_back() {
        assert!(parse_units_json("UNIT LOAD ACTIVE SUB DESCRIPTION\n").is_err());
    }

    #[test]
    fn enabled_comes_from_the_unit_files_including_templates() {
        let files_json = parse_unit_files_json(FILES_JSON).unwrap();
        let files_plain = parse_unit_files_plain(FILES_PLAIN);
        assert_eq!(files_json, files_plain);
        let mut units = parse_units_json(UNITS_JSON).unwrap();
        merge_enabled(&mut units, &files_json);
        assert_eq!(find(&units, "unitdeck-sleep.service").enabled.as_deref(), Some("enabled"));
        assert_eq!(find(&units, "unitdeck-fail.service").enabled.as_deref(), Some("static"));

        let mut instance = vec![Unit {
            name: "getty@tty1.service".into(),
            load: "loaded".into(),
            active: "active".into(),
            sub: "running".into(),
            description: "Getty on tty1".into(),
            enabled: None,
        }];
        merge_enabled(&mut instance, &[("getty@.service".into(), "enabled".into())]);
        assert_eq!(instance[0].enabled.as_deref(), Some("enabled"));
    }

    #[test]
    fn show_becomes_ordered_detail_rows_without_unset_values() {
        let rows = detail_rows(&parse_show(SHOW_FAILED));
        let keys: Vec<&str> = rows.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(
            keys,
            [
                "Id",
                "Description",
                "LoadState",
                "ActiveState",
                "SubState",
                "UnitFileState",
                "Result",
                "ExecMainStatus",
                "NRestarts",
                "ActiveEnterTimestamp",
                "InactiveEnterTimestamp",
                "FragmentPath"
            ],
            "MainPID=0 and [not set] values are left out"
        );
        assert!(rows.contains(&("Result".into(), "exit-code".into())));
        assert_eq!(human_bytes(5_452_595), "5.2 MiB");
    }

    #[test]
    fn journal_lines_carry_time_priority_source_and_message() {
        let lines: Vec<LogLine> = JOURNAL_FAILED.lines().filter_map(parse_journal_line).collect();
        assert_eq!(lines.len(), 5);
        assert_eq!(lines[3].message, "could not open /var/lib/broken: No such file or directory");
        assert_eq!(lines[3].source.as_deref(), Some("sh"));
        assert_eq!(lines[4].priority, Some(4));
        assert!(lines[0].time.as_deref().unwrap().len() == "11-29 06:14:02".len());
    }

    #[test]
    fn journal_messages_as_bytes_are_decoded() {
        let lines: Vec<LogLine> = JOURNAL_BYTES.lines().filter_map(parse_journal_line).collect();
        assert_eq!(lines[0].message, "copied ✓ \u{fffd}done");
        assert_eq!(lines[0].priority, Some(3));
        assert_eq!(lines[1].message, "", "a null MESSAGE is an empty line, not a dropped one");
        assert_eq!(parse_journal_line("not json"), None);
    }

    #[test]
    fn utc_times_without_a_date_library() {
        assert_eq!(format_utc_micros(0), "01-01 00:00:00");
        // 2026-11-29T06:14:02Z
        assert_eq!(format_utc_micros(1_795_932_842_000_000), "11-29 06:14:02");
        // 2024-02-29T23:59:59Z, a leap day
        assert_eq!(format_utc_micros(1_709_251_199_000_000), "02-29 23:59:59");
        assert_eq!(utc_parts(1_795_932_842), [2026, 11, 29, 6, 14, 2]);
        assert_eq!(utc_parts(951_782_400), [2000, 2, 29, 0, 0, 0]);
    }

    #[test]
    fn keys_name_the_actions_and_systemctl_gets_the_unit_after_dashes() {
        let keys: Vec<Option<Action>> = "strRedx".chars().map(Action::from_key).collect();
        use Action::*;
        assert_eq!(keys, [Some(Start), Some(Stop), Some(Restart), Some(Reload), Some(Enable), Some(Disable), None]);
        assert_eq!(action_args(Restart, "nginx.service").join(" "), "systemctl restart -- nginx.service");
        assert_eq!(action_args(Stop, "-.mount")[2..], ["--", "-.mount"]);
        let named: Vec<Action> =
            [Start, Stop, Restart, Reload, Enable, Disable].into_iter().filter(|a| a.asks_for_name()).collect();
        assert_eq!(named, [Stop, Restart, Disable], "what can cut a protected unit off asks for its name");
        assert_eq!((Reload.doing(), Reload.done()), ("reloading", "reloaded"));
        assert!(Enable.note().unwrap().contains("not started now"));
        assert_eq!(
            after_args("a.service").join(" "),
            format!("systemctl show --no-pager -p {AFTER_PROPERTIES} -- a.service")
        );
    }

    #[test]
    fn a_failed_job_says_why_not_where_to_look() {
        assert_eq!(
            action_failure(START_FAILED).as_deref(),
            Some("Job for unitdeck-fail.service failed because the control process exited with error code.")
        );
        assert_eq!(action_failure(RELOAD_FAILED).as_deref(), Some(RELOAD_FAILED.trim()));
        assert_eq!(action_failure("\n  \n"), None);
    }

    #[test]
    fn the_state_after_an_action_is_read_from_show() {
        let running = parse_after(SHOW_RUNNING);
        assert_eq!(
            running,
            After {
                active: "active".into(),
                sub: "running".into(),
                result: "success".into(),
                enabled: "enabled".into()
            }
        );
        assert_eq!(running.describe(Action::Restart), "active (running)");
        assert_eq!(running.describe(Action::Enable), "enabled");
        let failed = parse_after(SHOW_FAILED);
        assert_eq!(failed.describe(Action::Start), "failed (exit-code)");
        assert_eq!(failed.describe(Action::Disable), "static", "enable and disable report the unit file");
        assert_eq!(parse_after("").describe(Action::Stop), "");
    }

    #[test]
    fn commands_ask_for_what_the_panes_show() {
        let show = show_args("-.mount");
        assert!(show[4].starts_with("Id,Description,"));
        assert_eq!(show[5..], ["--", "-.mount"], "a name that starts with '-' is not an option");
        assert_eq!(journal_args("a.service").join(" "), "journalctl -u a.service -n 200 -f -o json --no-pager");
    }
}
