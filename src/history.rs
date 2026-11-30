//! The local history of actions (docs/decisions/0010): one line per action
//! that ran, appended to a tab-separated file on this machine.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use crate::systemd::utc_parts;
use crate::worker::{Outcome, Report};

pub const FILE: &str = "history.tsv";
/// The first line of a new file, so it reads on its own.
pub const HEADER: &str = "time\thost\tunit\taction\tresult\n";

/// `~/.local/share/unitdeck/history.tsv` on Linux,
/// `%APPDATA%\unitdeck\data\history.tsv` on Windows.
pub fn default_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "unitdeck").map(|d| d.data_dir().join(FILE))
}

/// `2026-11-30T14:02:11Z  web-1  nginx.service  restart  done: active (running)`,
/// tab-separated, with a newline.
pub fn line(host: &str, report: &Report) -> String {
    let secs = report.at.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs() as i64);
    let [y, mo, d, h, mi, s] = utc_parts(secs);
    let time = format!("{y:04}-{mo:02}-{d:02}T{h:02}:{mi:02}:{s:02}Z");
    let result = result(report);
    let fields: [&str; 5] = [&time, host, &report.unit, report.action.verb(), &result];
    format!("{}\n", fields.map(clean).join("\t"))
}

/// `done`, with the unit's state after it; `failed` or `unknown`, with why.
pub fn result(report: &Report) -> String {
    match &report.outcome {
        Outcome::Done(Some(after)) => format!("done: {}", after.describe(report.action)),
        Outcome::Done(None) => "done".into(),
        Outcome::Failed { reason, .. } => format!("failed: {reason}"),
        Outcome::Unknown(reason) => format!("unknown: {reason}"),
    }
}

/// A field on one line: tabs and line breaks become spaces.
fn clean(field: &str) -> String {
    field.chars().map(|c| if c.is_control() { ' ' } else { c }).collect()
}

/// Appends one line, creating the file, with its header, and its folder.
pub fn append(path: &Path, line: &str) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let new = !path.exists();
    let mut file = std::fs::OpenOptions::new().create(true).append(true).open(path)?;
    let text = if new { format!("{HEADER}{line}") } else { line.to_string() };
    file.write_all(text.as_bytes())
}

#[cfg(test)]
mod tests {
    use std::time::{Duration, SystemTime};

    use super::*;
    use crate::sudo::SudoRule;
    use crate::systemd::{Action, After};

    fn report(outcome: Outcome) -> Report {
        Report {
            action: Action::Restart,
            unit: "nginx.service".into(),
            at: UNIX_EPOCH + Duration::from_secs(1_795_932_842),
            outcome,
        }
    }

    #[test]
    fn one_line_per_action_time_host_unit_action_result() {
        let after = After { active: "active".into(), sub: "running".into(), ..After::default() };
        assert_eq!(
            line("web-1", &report(Outcome::Done(Some(after)))),
            "2026-11-29T06:14:02Z\tweb-1\tnginx.service\trestart\tdone: active (running)\n"
        );
        let refused = Outcome::Failed {
            reason: "sudo: a password is required".into(),
            rule: Some(SudoRule { account: "deck".into(), line: "deck ALL=...".into() }),
        };
        assert!(line("web-1", &report(refused)).ends_with("\tfailed: sudo: a password is required\n"));
        assert!(
            line("web-1", &report(Outcome::Unknown("no answer in 120 s".into())))
                .ends_with("\tunknown: no answer in 120 s\n")
        );
        assert!(line("web-1", &report(Outcome::Done(None))).ends_with("\trestart\tdone\n"));
    }

    #[test]
    fn a_reason_cannot_break_the_columns() {
        let odd = Outcome::Failed { reason: "one\ttwo\nthree".into(), rule: None };
        let text = line("web-1", &report(odd));
        assert_eq!(text.matches('\t').count(), 4);
        assert!(text.ends_with("failed: one two three\n"));
    }

    #[test]
    fn the_file_gets_its_header_once_and_lines_are_appended() {
        let unique = SystemTime::now().duration_since(UNIX_EPOCH).unwrap().as_nanos();
        let dir = std::env::temp_dir().join(format!("unitdeck-history-{}-{unique}", std::process::id()));
        let path = dir.join("nested").join(FILE);
        append(&path, "a\n").unwrap();
        append(&path, "b\n").unwrap();
        assert_eq!(std::fs::read_to_string(&path).unwrap(), format!("{HEADER}a\nb\n"));
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn the_default_path_is_in_the_data_folder() {
        let path = default_path().expect("a home folder");
        assert!(path.ends_with("unitdeck/history.tsv") || path.ends_with("unitdeck\\data\\history.tsv"), "{path:?}");
    }
}
