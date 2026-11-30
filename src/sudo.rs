//! Privilege without stored passwords (docs/decisions/0006). Actions run as
//! `sudo -n`, which fails instead of asking; when it fails, unitdeck shows the
//! sudoers rule that would let it run. It never asks for a password.

use crate::systemd::parse_show;

/// Asked once per host, before the first action or journal: who the account
/// is, its groups, and where `systemctl` and `journalctl` are, for the rule.
pub const PROBE: &[&str] = &[
    "sh",
    "-c",
    r#"echo "name=$(id -un)"; echo "uid=$(id -u)"; echo "groups=$(id -Gn)"; echo "systemctl=$(command -v systemctl)"; echo "journalctl=$(command -v journalctl)""#,
];

/// Groups whose members read the whole journal without sudo.
pub const JOURNAL_GROUPS: &[&str] = &["systemd-journal", "adm", "wheel"];

/// The account unitdeck runs as on a host.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Account {
    pub name: Option<String>,
    pub root: bool,
    /// Root, or in one of the journal's groups: logs need no sudo.
    pub reads_journal: bool,
    pub systemctl: Option<String>,
    pub journalctl: Option<String>,
}

/// When the probe did not answer: sudo for actions, none for the journal, as
/// before the probe existed.
impl Default for Account {
    fn default() -> Self {
        Self { name: None, root: false, reads_journal: true, systemctl: None, journalctl: None }
    }
}

/// The probe's `key=value` lines. A missing or empty value is unknown; with
/// the groups unknown, the journal is read without sudo, as by default.
pub fn parse_probe(text: &str) -> Account {
    let props = parse_show(text);
    let get =
        |key: &str| props.iter().find(|(k, _)| k == key).map(|(_, v)| v.trim().to_string()).filter(|v| !v.is_empty());
    let root = get("uid").as_deref() == Some("0");
    let in_journal_group = match get("groups") {
        Some(groups) => groups.split_whitespace().any(|g| JOURNAL_GROUPS.contains(&g)),
        None => true,
    };
    Account {
        name: get("name"),
        root,
        reads_journal: root || in_journal_group,
        systemctl: get("systemctl"),
        journalctl: get("journalctl"),
    }
}

impl Account {
    /// Actions need sudo unless the account is root.
    pub fn sudo_for_actions(&self) -> bool {
        !self.root
    }

    pub fn sudo_for_journal(&self) -> bool {
        !self.reads_journal
    }

    /// The sudoers line that lets this account run `systemctl` and
    /// `journalctl` as root without a password, as in docs/setup.md.
    pub fn rule(&self) -> SudoRule {
        let account = self.name.clone().unwrap_or_else(|| "<account>".into());
        let systemctl = self.systemctl.as_deref().unwrap_or("/usr/bin/systemctl");
        let journalctl = self.journalctl.as_deref().unwrap_or("/usr/bin/journalctl");
        let line = format!("{account} ALL=(root) NOPASSWD: {systemctl}, {journalctl}");
        SudoRule { account, line }
    }
}

/// What to add on a host when sudo would not run without a password.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SudoRule {
    pub account: String,
    pub line: String,
}

/// Where the rule goes, edited with `visudo` so a typo cannot lock sudo.
pub const RULE_COMMAND: &str = "sudo visudo -f /etc/sudoers.d/unitdeck";

/// `sudo -n` in front of a command, when `yes`.
pub fn wrap(args: Vec<String>, yes: bool) -> Vec<String> {
    if !yes {
        return args;
    }
    ["sudo".to_string(), "-n".to_string()].into_iter().chain(args).collect()
}

/// Whether a command failed because sudo would not run it: it wanted a
/// password, the account may not run that command, or there is no sudo.
pub fn refused(stderr: &str) -> bool {
    stderr.lines().any(|line| {
        let line = line.trim();
        line.starts_with("sudo: a password is required")
            || (line.starts_with("Sorry, user ") && line.contains(" is not allowed to execute "))
            || line.contains("is not in the sudoers file")
            || line.ends_with("sudo: command not found")
            || line.ends_with("sudo: not found")
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    // Recorded on Ubuntu 24.04 for an account in no group but its own, and
    // with no sudo rule.
    const PROBE_DECK: &str = include_str!("../tests/fixtures/ubuntu-24.04/probe.txt");
    const REFUSED: &str = include_str!("../tests/fixtures/ubuntu-24.04/sudo-refused.txt");

    #[test]
    fn a_recorded_probe_gives_the_rule_to_add() {
        let deck = parse_probe(PROBE_DECK);
        assert_eq!(deck.name.as_deref(), Some("deck"));
        assert!(!deck.root && deck.sudo_for_actions() && deck.sudo_for_journal());
        assert_eq!(deck.rule().line, "deck ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl");
        assert!(refused(REFUSED));
    }

    #[test]
    fn the_probe_says_who_the_account_is() {
        let franco = parse_probe(
            "name=franco\nuid=1000\ngroups=franco adm cdrom sudo\nsystemctl=/usr/bin/systemctl\njournalctl=/usr/bin/journalctl\n",
        );
        assert_eq!(franco.name.as_deref(), Some("franco"));
        assert!(!franco.root && franco.reads_journal, "adm reads the journal");
        assert!(franco.sudo_for_actions() && !franco.sudo_for_journal());

        let deck = parse_probe("name=deck\nuid=1001\ngroups=deck\nsystemctl=/bin/systemctl\njournalctl=\n");
        assert!(deck.sudo_for_journal(), "no journal group: the journal is read with sudo");
        assert_eq!(deck.rule().line, "deck ALL=(root) NOPASSWD: /bin/systemctl, /usr/bin/journalctl");

        let root = parse_probe("name=root\nuid=0\ngroups=root\n");
        assert!(
            !root.sudo_for_actions() && !root.sudo_for_journal(),
            "root needs no sudo, even where none is installed"
        );
    }

    #[test]
    fn without_an_answer_actions_use_sudo_and_the_journal_does_not() {
        let unknown = parse_probe("");
        assert_eq!(unknown, Account::default());
        assert!(unknown.sudo_for_actions() && !unknown.sudo_for_journal());
        assert_eq!(
            unknown.rule(),
            SudoRule {
                account: "<account>".into(),
                line: "<account> ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl".into()
            }
        );
    }

    #[test]
    fn sudo_goes_in_front_only_when_needed() {
        let args = vec!["systemctl".to_string(), "stop".into(), "--".into(), "a.service".into()];
        assert_eq!(wrap(args.clone(), true).join(" "), "sudo -n systemctl stop -- a.service");
        assert_eq!(wrap(args.clone(), false), args);
    }

    #[test]
    fn refusals_are_told_apart_from_the_unit_failing() {
        assert!(refused("sudo: a password is required\n"));
        assert!(refused(
            "Sorry, user deck is not allowed to execute '/usr/bin/systemctl restart a.service' as root on web-1.\n"
        ));
        assert!(refused("deck is not in the sudoers file.\n"));
        assert!(refused("bash: line 1: sudo: command not found\n"));
        assert!(refused("sh: 1: sudo: not found\n"));
        assert!(!refused("Job for a.service failed because the control process exited with error code.\n"));
        assert!(!refused("Failed to restart nope.service: Unit nope.service not found.\n"));
        assert!(!refused(
            "sudo: unable to resolve host web-1: Name or service not known\nFailed to stop x.service: Access denied\n"
        ));
    }
}
