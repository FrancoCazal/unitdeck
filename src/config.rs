//! The hosts file and the command line.

use std::collections::HashSet;
use std::path::{Path, PathBuf};

use anyhow::{Context, Result, anyhow, bail};
use serde::Deserialize;

pub const DEFAULT_REFRESH_SECONDS: u64 = 5;

fn default_refresh() -> u64 {
    DEFAULT_REFRESH_SECONDS
}

fn default_protected() -> Vec<String> {
    ["sshd.service", "ssh.service", "systemd-networkd.service", "NetworkManager.service"].map(String::from).to_vec()
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    #[serde(default = "default_refresh")]
    pub refresh_seconds: u64,
    /// Units whose stop, restart and disable need the name typed
    /// (docs/decisions/0004). A name without a suffix is a `.service`.
    #[serde(default = "default_protected")]
    pub protected: Vec<String>,
    #[serde(rename = "host", default)]
    pub hosts: Vec<HostConfig>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct HostConfig {
    /// An alias from `~/.ssh/config`, `user@address`, or `local`.
    pub name: String,
    /// Actions are not offered.
    #[serde(default)]
    pub read_only: bool,
}

impl Config {
    pub fn parse(text: &str) -> Result<Self> {
        let mut config: Config = toml::from_str(text)?;
        config.check()?;
        config.protected = config.protected.iter().map(String::as_str).map(unit_name).collect();
        Ok(config)
    }

    pub fn load(path: &Path) -> Result<Self> {
        if !path.exists() {
            bail!("no hosts file at {}. Create it with at least one host:\n\n{}", path.display(), EXAMPLE);
        }
        let text = std::fs::read_to_string(path).with_context(|| format!("could not read {}", path.display()))?;
        Self::parse(&text).with_context(|| format!("{} is not a valid hosts file", path.display()))
    }

    fn check(&self) -> Result<()> {
        if self.hosts.is_empty() {
            bail!("no hosts: add at least one [[host]] with a name");
        }
        if !(1..=3600).contains(&self.refresh_seconds) {
            bail!("refresh_seconds must be between 1 and 3600, not {}", self.refresh_seconds);
        }
        if let Some(name) = self.protected.iter().find(|n| n.trim().is_empty() || n.chars().any(char::is_whitespace)) {
            bail!("protected has {name:?}: a unit name, such as \"sshd.service\"");
        }
        let mut seen = HashSet::new();
        for host in &self.hosts {
            let name = host.name.as_str();
            if name.is_empty() {
                bail!("a host has an empty name");
            }
            if name.chars().any(char::is_whitespace) {
                bail!("host name {name:?} has a space in it; use an alias from ~/.ssh/config");
            }
            // ssh would read it as an option, whatever comes before it.
            if name.starts_with('-') {
                bail!("host name {name:?} starts with '-'");
            }
            if !seen.insert(name) {
                bail!("host {name:?} is listed twice");
            }
        }
        Ok(())
    }

    /// The host to show: the one named, or the first in the file.
    pub fn pick(&self, name: Option<&str>) -> Result<&HostConfig> {
        match name {
            None => Ok(&self.hosts[0]),
            Some(name) => self.hosts.iter().find(|h| h.name == name).ok_or_else(|| {
                let known: Vec<&str> = self.hosts.iter().map(|h| h.name.as_str()).collect();
                anyhow!("no host {name:?} in the hosts file; it has {}", known.join(", "))
            }),
        }
    }
}

/// A unit name as systemctl reads it: without a suffix, a service.
pub fn unit_name(name: &str) -> String {
    if name.contains('.') { name.to_string() } else { format!("{name}.service") }
}

pub const EXAMPLE: &str = r#"refresh_seconds = 5

[[host]]
name = "web-1"     # an alias from ~/.ssh/config, or user@address

[[host]]
name = "local"     # this machine, when it runs Linux
"#;

/// Where the hosts file lives by default: `~/.config/unitdeck/hosts.toml` on
/// Linux, `%APPDATA%\unitdeck\config\hosts.toml` on Windows.
pub fn default_path() -> Option<PathBuf> {
    directories::ProjectDirs::from("", "", "unitdeck").map(|d| d.config_dir().join("hosts.toml"))
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Cli {
    Run { config: Option<PathBuf>, host: Option<String> },
    PrintConfigPath,
    PrintHistoryPath,
    Version,
    Help,
}

pub const USAGE: &str = "\
unitdeck: the systemd services of your Linux servers, in a terminal

Usage: unitdeck [--host NAME] [--config PATH]

Options:
  --host NAME            the host to show, from the hosts file (default: the first)
  --config PATH          the hosts file (default: see --print-config-path)
  --print-config-path    print where the hosts file is read from, and exit
  --print-history-path   print where actions are recorded, and exit
  -V, --version          print the version
  -h, --help             print this help
";

pub fn parse_args<I: IntoIterator<Item = String>>(args: I) -> Result<Cli> {
    let mut config = None;
    let mut host = None;
    let mut args = args.into_iter();
    while let Some(arg) = args.next() {
        let (flag, inline) = match arg.split_once('=') {
            Some((f, v)) if f.starts_with("--") => (f.to_string(), Some(v.to_string())),
            _ => (arg.clone(), None),
        };
        let mut value = |name: &str| {
            inline
                .clone()
                .or_else(|| args.next())
                .filter(|v| !v.is_empty())
                .ok_or_else(|| anyhow!("{name} needs a value"))
        };
        match flag.as_str() {
            "--config" => config = Some(PathBuf::from(value("--config")?)),
            "--host" => host = Some(value("--host")?),
            "--print-config-path" => return Ok(Cli::PrintConfigPath),
            "--print-history-path" => return Ok(Cli::PrintHistoryPath),
            "-V" | "--version" => return Ok(Cli::Version),
            "-h" | "--help" => return Ok(Cli::Help),
            other => bail!("unknown argument {other:?}\n\n{USAGE}"),
        }
    }
    Ok(Cli::Run { config, host })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_documented_file_parses_with_defaults() {
        let config = Config::parse(
            r#"
            [[host]]
            name = "web-1"
            [[host]]
            name = "db-1"
            read_only = true
            "#,
        )
        .unwrap();
        assert_eq!(config.refresh_seconds, 5);
        assert_eq!(config.protected, default_protected());
        assert_eq!(config.hosts[1], HostConfig { name: "db-1".into(), read_only: true });
        assert!(!config.hosts[0].read_only);
        assert_eq!(config.pick(None).unwrap().name, "web-1");
        assert_eq!(config.pick(Some("db-1")).unwrap().name, "db-1");
        let err = config.pick(Some("db-2")).unwrap_err().to_string();
        assert!(err.contains("web-1, db-1"), "{err}");
        assert!(Config::parse(EXAMPLE).is_ok(), "the example in the error message is valid");
    }

    #[test]
    fn protected_names_without_a_suffix_are_services() {
        let config = Config::parse(
            "protected = [\"sshd\", \"postgresql@16-main.service\", \"home.mount\"]\n[[host]]\nname = \"a\"",
        )
        .unwrap();
        assert_eq!(config.protected, ["sshd.service", "postgresql@16-main.service", "home.mount"]);
        let none = Config::parse("protected = []\n[[host]]\nname = \"a\"").unwrap();
        assert!(none.protected.is_empty(), "the list can be emptied on purpose");
    }

    #[test]
    fn bad_files_say_what_is_wrong() {
        let cases = [
            ("protected = [\"\"]\n[[host]]\nname = \"a\"", "a unit name"),
            ("protected = [\"ssh service\"]\n[[host]]\nname = \"a\"", "a unit name"),
            ("refresh_seconds = 5", "no hosts"),
            ("[[host]]\nname = \"\"", "empty name"),
            ("[[host]]\nname = \"web 1\"", "space"),
            ("[[host]]\nname = \"-oProxyCommand=x\"", "starts with '-'"),
            ("[[host]]\nname = \"a\"\n[[host]]\nname = \"a\"", "twice"),
            ("refresh_seconds = 0\n[[host]]\nname = \"a\"", "between 1 and 3600"),
            ("[[hosts]]\nname = \"a\"", "unknown field"),
            ("[[host]]\nname = \"a\"\nport = 22", "unknown field"),
        ];
        for (text, expected) in cases {
            let err = format!("{:#}", Config::parse(text).unwrap_err());
            assert!(err.contains(expected), "{text:?}: {err}");
        }
    }

    #[test]
    fn a_missing_file_shows_an_example() {
        let err = format!("{:#}", Config::load(Path::new("/nonexistent/hosts.toml")).unwrap_err());
        assert!(err.starts_with("no hosts file at") && err.ends_with(EXAMPLE), "{err}");
    }

    #[test]
    fn the_command_line() {
        let parse = |args: &[&str]| parse_args(args.iter().map(|s| s.to_string()));
        assert_eq!(parse(&[]).unwrap(), Cli::Run { config: None, host: None });
        assert_eq!(
            parse(&["--host", "web-1", "--config=/tmp/h.toml"]).unwrap(),
            Cli::Run { config: Some("/tmp/h.toml".into()), host: Some("web-1".into()) }
        );
        assert_eq!(parse(&["--host=db-1"]).unwrap(), Cli::Run { config: None, host: Some("db-1".into()) });
        assert_eq!(parse(&["-V"]).unwrap(), Cli::Version);
        assert_eq!(parse(&["--print-config-path"]).unwrap(), Cli::PrintConfigPath);
        assert_eq!(parse(&["--print-history-path"]).unwrap(), Cli::PrintHistoryPath);
        assert!(parse(&["--host"]).unwrap_err().to_string().contains("needs a value"));
        assert!(parse(&["--host="]).is_err());
        assert!(parse(&["web-1"]).unwrap_err().to_string().contains("unknown argument"));
    }

    #[test]
    fn the_default_path_ends_in_hosts_toml() {
        let path = default_path().expect("a home folder");
        assert!(path.ends_with("unitdeck/hosts.toml") || path.ends_with("unitdeck\\config\\hosts.toml"), "{path:?}");
    }
}
