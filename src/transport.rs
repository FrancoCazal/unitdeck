//! Running a command on a host: over the system's OpenSSH, on this machine,
//! or against recorded answers in tests (docs/decisions/0001).

#[cfg(test)]
use std::collections::{HashMap, VecDeque};
use std::process::Stdio;
#[cfg(test)]
use std::sync::{Arc, Mutex};
use std::time::Duration;

use anyhow::{Context, Result, anyhow};
use tokio::io::{AsyncBufReadExt, AsyncReadExt, BufReader};
use tokio::process::{Child, Command};
use tokio::sync::mpsc;

/// How long a command may take before it counts as failed.
pub const RUN_TIMEOUT: Duration = Duration::from_secs(20);

/// What a command printed and how it ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub status: Option<i32>,
    pub stdout: String,
    pub stderr: String,
}

impl Output {
    pub fn ok(&self) -> bool {
        self.status == Some(0)
    }

    /// The reason to show when it failed: the last line of stderr, which is
    /// where ssh and systemctl put theirs.
    pub fn reason(&self) -> String {
        let last = self.stderr.lines().rev().find(|l| !l.trim().is_empty()).unwrap_or("").trim();
        match (last.is_empty(), self.status) {
            (false, _) => last.to_string(),
            (true, Some(code)) => format!("exited with status {code}"),
            (true, None) => "ended by a signal".to_string(),
        }
    }
}

/// A long-lived command's output, line by line; the process ends when this is
/// dropped.
pub struct Stream {
    pub lines: mpsc::Receiver<StreamItem>,
    _child: Option<Child>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamItem {
    Line(String),
    /// The command ended; with the reason when it failed.
    Ended(Option<String>),
}

#[derive(Clone)]
pub enum Transport {
    /// `ssh -o BatchMode=yes -- <host> <command>`.
    Ssh { host: String },
    /// This machine, for a host named `local`.
    Local,
    /// Recorded answers, in tests.
    #[cfg(test)]
    Fake(Arc<Fake>),
}

impl Transport {
    pub fn for_host(name: &str) -> Self {
        if name == "local" { Transport::Local } else { Transport::Ssh { host: name.to_string() } }
    }

    pub async fn run<S: AsRef<str>>(&self, args: &[S]) -> Result<Output> {
        let args: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
        #[cfg(test)]
        if let Transport::Fake(fake) = self {
            return fake.run(&args);
        }
        let mut child = self.command(&args)?.spawn().context(self.spawn_context())?;
        let mut stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let work = async {
            let (mut out, mut err) = (String::new(), String::new());
            let (a, b) = tokio::join!(stdout.read_to_string(&mut out), stderr.read_to_string(&mut err));
            a?;
            b?;
            let status = child.wait().await?;
            Ok::<_, std::io::Error>(Output { status: status.code(), stdout: out, stderr: err })
        };
        match tokio::time::timeout(RUN_TIMEOUT, work).await {
            Ok(result) => Ok(result?),
            Err(_) => Err(anyhow!("no answer in {} s", RUN_TIMEOUT.as_secs())),
        }
    }

    pub fn stream<S: AsRef<str>>(&self, args: &[S]) -> Result<Stream> {
        let args: Vec<String> = args.iter().map(|a| a.as_ref().to_string()).collect();
        #[cfg(test)]
        if let Transport::Fake(fake) = self {
            return Ok(fake.stream(&args));
        }
        let mut child = self.command(&args)?.spawn().context(self.spawn_context())?;
        let stdout = child.stdout.take().expect("piped");
        let mut stderr = child.stderr.take().expect("piped");
        let (tx, rx) = mpsc::channel(512);
        tokio::spawn(async move {
            let mut lines = BufReader::new(stdout).lines();
            while let Ok(Some(line)) = lines.next_line().await {
                if tx.send(StreamItem::Line(line)).await.is_err() {
                    return;
                }
            }
            let mut err = String::new();
            let _ = stderr.read_to_string(&mut err).await;
            let reason = err.lines().rev().find(|l| !l.trim().is_empty()).map(|l| l.trim().to_string());
            let _ = tx.send(StreamItem::Ended(reason)).await;
        });
        Ok(Stream { lines: rx, _child: Some(child) })
    }

    fn command(&self, args: &[String]) -> Result<Command> {
        let (program, argv) = match self {
            Transport::Ssh { host } => ("ssh".to_string(), ssh_args(host, args)),
            Transport::Local => {
                let (first, rest) = args.split_first().ok_or_else(|| anyhow!("an empty command"))?;
                (first.clone(), rest.to_vec())
            }
            #[cfg(test)]
            Transport::Fake(_) => unreachable!("fakes answer without a process"),
        };
        let mut cmd = Command::new(program);
        cmd.args(argv)
            // Nothing may read the keyboard or draw on the terminal unitdeck owns.
            .stdin(Stdio::null())
            .stdout(Stdio::piped())
            .stderr(Stdio::piped())
            .kill_on_drop(true);
        Ok(cmd)
    }

    fn spawn_context(&self) -> &'static str {
        match self {
            Transport::Ssh { .. } => "could not start ssh: is OpenSSH installed and on the PATH?",
            _ => "could not start the command",
        }
    }
}

/// ssh's arguments for running `args` on `host`. `BatchMode` makes a host that
/// would ask for a password fail at once instead of taking the terminal; `--`
/// keeps a host name from being read as an option.
pub fn ssh_args(host: &str, args: &[String]) -> Vec<String> {
    let remote = args.iter().map(|a| shell_quote(a)).collect::<Vec<_>>().join(" ");
    ["-o", "BatchMode=yes", "-o", "ConnectTimeout=10", "-o", "ServerAliveInterval=15", "--", host, remote.as_str()]
        .iter()
        .map(|s| s.to_string())
        .collect()
}

/// Quotes one argument for the remote POSIX shell that ssh hands the command to.
pub fn shell_quote(arg: &str) -> String {
    let safe = !arg.is_empty() && arg.chars().all(|c| c.is_ascii_alphanumeric() || "@%+=:,./_-".contains(c));
    if safe { arg.to_string() } else { format!("'{}'", arg.replace('\'', "'\\''")) }
}

/// Recorded answers, by command line, for tests.
#[cfg(test)]
#[derive(Default)]
pub struct Fake {
    replies: Mutex<HashMap<String, VecDeque<Result<Output, String>>>>,
    streams: Mutex<HashMap<String, Vec<StreamItem>>>,
    calls: Mutex<Vec<String>>,
}

#[cfg(test)]
impl Fake {
    pub fn new() -> Arc<Self> {
        Arc::new(Self::default())
    }

    /// The next time `command` runs, it prints `stdout` and exits 0. The last
    /// reply for a command is repeated.
    pub fn answer(&self, command: &[&str], stdout: &str) {
        self.reply(command, Ok(Output { status: Some(0), stdout: stdout.into(), stderr: String::new() }));
    }

    pub fn fail(&self, command: &[&str], status: i32, stderr: &str) {
        self.reply(command, Ok(Output { status: Some(status), stdout: String::new(), stderr: stderr.into() }));
    }

    /// The command cannot even run, as when ssh times out.
    pub fn error(&self, command: &[&str], message: &str) {
        self.reply(command, Err(message.into()));
    }

    pub fn reply(&self, command: &[&str], reply: Result<Output, String>) {
        self.replies.lock().unwrap().entry(command.join(" ")).or_default().push_back(reply);
    }

    pub fn stream_lines<S: AsRef<str>>(&self, command: &[S], items: Vec<StreamItem>) {
        let key = command.iter().map(|s| s.as_ref()).collect::<Vec<_>>().join(" ");
        self.streams.lock().unwrap().insert(key, items);
    }

    pub fn calls(&self) -> Vec<String> {
        self.calls.lock().unwrap().clone()
    }

    fn run(&self, args: &[String]) -> Result<Output> {
        let key = args.join(" ");
        self.calls.lock().unwrap().push(key.clone());
        let mut replies = self.replies.lock().unwrap();
        let queue = replies.get_mut(&key).ok_or_else(|| anyhow!("fake: nothing recorded for `{key}`"))?;
        let reply = if queue.len() > 1 { queue.pop_front() } else { queue.front().cloned() };
        reply.expect("non-empty").map_err(|e| anyhow!(e))
    }

    fn stream(&self, args: &[String]) -> Stream {
        let key = args.join(" ");
        self.calls.lock().unwrap().push(key.clone());
        let items = self.streams.lock().unwrap().get(&key).cloned().unwrap_or_default();
        let (tx, rx) = mpsc::channel(items.len().max(1) + 1);
        for item in items {
            let _ = tx.try_send(item);
        }
        // The sender is kept alive with the stream, like a process that keeps
        // following, unless the script ended it.
        std::mem::forget(tx);
        Stream { lines: rx, _child: None }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn arguments_are_quoted_for_the_remote_shell() {
        assert_eq!(shell_quote("nginx.service"), "nginx.service");
        assert_eq!(shell_quote("getty@tty1.service"), "getty@tty1.service");
        assert_eq!(shell_quote("Id,Description"), "Id,Description");
        assert_eq!(shell_quote("a b"), "'a b'");
        assert_eq!(shell_quote("it's"), "'it'\\''s'");
        assert_eq!(shell_quote("$(reboot)"), "'$(reboot)'");
        assert_eq!(shell_quote(""), "''");
    }

    #[test]
    fn ssh_runs_in_batch_mode_and_a_host_cannot_be_an_option() {
        let args = ssh_args("-oProxyCommand=evil", &["systemctl".into(), "show".into(), "a b".into()]);
        assert_eq!(
            args,
            [
                "-o",
                "BatchMode=yes",
                "-o",
                "ConnectTimeout=10",
                "-o",
                "ServerAliveInterval=15",
                "--",
                "-oProxyCommand=evil",
                "systemctl show 'a b'"
            ]
        );
    }

    #[test]
    fn the_reason_is_the_last_line_of_stderr() {
        let out = Output {
            status: Some(255),
            stdout: String::new(),
            stderr: "Warning: something\nfranco@web-1: Permission denied (publickey).\n".into(),
        };
        assert_eq!(out.reason(), "franco@web-1: Permission denied (publickey).");
        let silent = Output { status: Some(3), stdout: String::new(), stderr: String::new() };
        assert_eq!(silent.reason(), "exited with status 3");
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_commands_run_and_report_their_status() {
        let local = Transport::Local;
        let out = local.run(&["sh", "-c", "echo hi; echo oops >&2; exit 4"]).await.unwrap();
        assert_eq!((out.status, out.stdout.as_str(), out.reason().as_str()), (Some(4), "hi\n", "oops"));
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn local_streams_end_with_the_reason() {
        let mut stream = Transport::Local.stream(&["sh", "-c", "echo one; echo two; echo broke >&2; exit 1"]).unwrap();
        let mut items = Vec::new();
        while let Some(item) = stream.lines.recv().await {
            items.push(item);
        }
        assert_eq!(
            items,
            [StreamItem::Line("one".into()), StreamItem::Line("two".into()), StreamItem::Ended(Some("broke".into()))]
        );
    }
}
