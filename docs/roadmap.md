# Roadmap

0.1 is built; the rest is design. [The architecture](architecture.md) and
[the decisions](decisions/README.md) say what each version builds on. Every version ships with
tests of its parsers and its state.

## 0.1: one host, read-only (done)

- The hosts file, one host.
- Units with state, sub-state, enabled and description; failed first; filter by name.
- The detail pane: `systemctl show` for the selected unit.
- Logs: the last 200 lines, then following; errors colored.
- A host that does not answer keeps its last list, greyed, with the error.

Checked by hand over SSH against a real systemd 255: the list, details, a stop and start seen
on the next refresh, the journal following and its remote `journalctl` ended when the pane
closes, and a host that drops and comes back.

## 0.2: actions

- Start, stop, restart, reload, enable and disable, each confirmed, protected units by name
  ([0004](decisions/0004-every-change-asks-first.md)).
- `sudo -n`, and the rule to add when it fails
  ([0006](decisions/0006-privilege-without-stored-passwords.md)).
- The local history of actions.

## 0.3: several hosts

- Every host from the file, each with its own worker.
- A view of failed units across all hosts.
- `ControlMaster` on Linux and macOS, so refreshes reuse a connection.

## 0.4: editing

- Edit a unit's override in `$EDITOR`, diff, write, `daemon-reload`, verify
  ([0003](decisions/0003-drop-ins-with-a-diff-first.md)).
- The previous override kept, to undo by hand.

## Later

- Timers: next and last run, and running one now.
- Search in the journal pane, and its times in local time instead of UTC.
- Unit dependencies, as a tree.
- An integration test against a container running systemd.
- Releases with binaries for Windows, macOS and Linux.
