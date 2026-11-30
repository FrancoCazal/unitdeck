# 0010. The history of actions, in a local text file

> **TL;DR:** Every action that reached a host is appended as one tab-separated line to
> `history.tsv` in this machine's data folder: the time in UTC, the host, the unit, the action and
> the result. Nothing is written on the hosts; their own logs keep their side.

Accepted · November 2026, with 0.2

## Context

[0004](0004-every-change-asks-first.md) promises a local history of actions: time, host, unit,
action, result. It is there to answer "who restarted this, and did it come back?" for this
machine's unitdeck, and it has to be read when unitdeck is not running, often with `tail` or
`grep` over SSH from somewhere else. It has to survive unitdeck being closed or killed, and it
should not need a dependency.

## Decision

- One line per action that was confirmed and sent to the host, appended when its answer comes:
  `time`, `host`, `unit`, `action`, `result`, separated by tabs. A new file starts with that header.
- The time is when the action was sent, in UTC, to the second: `2026-11-30T14:02:11Z`.
- The result is one of:
  - `done: <state>`, the state read right after: `done: active (running)`, `done: failed
    (exit-code)`, or the unit file's state after enable and disable, `done: enabled`;
  - `failed: <reason>`, the last line systemctl, sudo or ssh wrote, such as `failed: sudo: a
    password is required`;
  - `unknown: <reason>`, when the host did not answer in time and the job may still be running.
- Dialogs that were cancelled, and keys that did nothing on a read-only host, are not written.
- Tabs and line breaks inside a field become spaces, so every line has five columns.
- The file is `history.tsv` in the platform's data folder: `~/.local/share/unitdeck` on Linux,
  `%APPDATA%\unitdeck\data` on Windows, `~/Library/Application Support/unitdeck` on macOS.
  `unitdeck --print-history-path` prints it.
- If the line cannot be written, the status line says so. The action itself stands.

## Alternatives considered

- **JSON Lines.** Easier for another program, harder to read with `tail` and `column -t`, which
  is how this file is meant to be read. Tab-separated fields serve both.
- **SQLite.** Queries, at the cost of a dependency and a binary file, for a few lines a day.
- **A line in the host's journal, with `logger`.** The record would live with the host and be
  shared by everyone who manages it, but it is one more command per action. The host already keeps
  its side: sudo logs each command with the account that ran it, and systemd logs the job.
- **Writing the dialogs too, cancelled ones included.** More lines, and none of them answer the
  question the file is for.

## Consequences

- The history is per machine: actions from another laptop, or from a terminal, are not in it. The
  host's journal is the shared record (`journalctl _COMM=sudo` lists the commands sudo ran).
- An action whose answer never comes, because unitdeck was closed while it ran, is not written.
  `q` asks twice while an action is running.
- unitdeck never trims the file. At one line per action it stays small; it can be moved or
  deleted by hand at any time, and the next action starts a new one, with its header.
