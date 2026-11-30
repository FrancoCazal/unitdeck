# Roadmap

0.1 and 0.2 are built; the rest, containers included, is design. [The architecture](architecture.md) and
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

## 0.2: actions (done)

- Start, stop, restart, reload, enable and disable, each confirmed, protected units by name
  ([0004](decisions/0004-every-change-asks-first.md)).
- `sudo -n`, and the rule to add when it fails
  ([0006](decisions/0006-privilege-without-stored-passwords.md)).
- The local history of actions ([0010](decisions/0010-the-history-of-actions.md)).

Checked by hand in a test container running Ubuntu 24.04 with systemd 255, over SSH to
localhost with an account in no group but its own, and as root on `local`, with test units made
for it:

- All six actions on a running service: the row updated with the state read after, a history
  line for each, and the jobs in its journal, read through `sudo -n journalctl`.
- A dialog cancelled with `n`. A protected unit (`ssh.service`): `y` typed as text, `Enter` with
  part of the name doing nothing, `Esc` cancelling, the unit still running.
- Without the sudo rule: the action failed and the dialog showed the rule with the account and
  the paths found on the host; the journal ended with the group to join and the same rule.
- A rule narrowed to `/usr/bin/systemctl restart -- <unit>`: that restart ran, a stop failed
  with the rule dialog.
- A unit that fails to start, and a reload it does not support: the reason systemctl gave, with
  the history line `failed: <reason>`.
- A `read_only` host: the header says so, action keys only give a note, nothing is written.
- Root on `local`: actions without sudo, and nothing new in `journalctl _COMM=sudo`.
- A unit that takes 12 s to start: the seconds while it runs, other action keys ignored, `q`
  asking twice; quitting with two `q` left the job running on the host and wrote no line.
- A unit that takes 130 s: after 120 s, `no answer in 120 s` and `unknown` in the history; the job
  ended on the host and the next refresh showed it.

To check:

- Actions from Windows or macOS, and the history file written there. On Windows only the tests
  ran, and `--print-history-path` printed the path the setup gives.
- Other distributions: the probe, the groups and sudo's messages on Debian, Fedora or Arch.
- A host whose sudo answers in another language, for example with `LANG` sent over SSH: the
  refusal is recognized by sudo's English messages, so the action would fail with sudo's reason
  and without the rule dialog.

## 0.3: several hosts

- Every host from the file, each with its own worker.
- A view of failed units across all hosts.
- `ControlMaster` on Linux and macOS, so refreshes reuse a connection.

## 0.4: editing

- Edit a unit's override in `$EDITOR`, diff, write, `daemon-reload`, verify
  ([0003](decisions/0003-drop-ins-with-a-diff-first.md)).
- The previous override kept, to undo by hand.

## 0.5: containers, read-only

- Hosts with Docker get a containers view next to the units, switched with `c`
  ([0008](decisions/0008-containers-through-the-docker-cli.md)).
- Containers grouped by Compose project: state, image, uptime or exit code, restart count.
- CPU and memory from `docker stats`, on their own interval.
- The detail pane from `docker inspect`: health, ports, mounts, restart policy, `OOMKilled`.
- Logs: the last 200 lines, then following; stderr marked.

## 0.6: container actions

- Start, stop and restart, each confirmed; `protected_containers` by name.
- Remove a stopped container, with its name typed; volumes and images kept; the Compose warning
  ([0009](decisions/0009-docker-access-and-removing-containers.md)).
- `sudo -n docker` when the account is not in the `docker` group, and the setup that explains
  what either grants.

## Later

- Timers: next and last run, and running one now.
- Search in the journal pane, and its times in local time instead of UTC.
- Unit dependencies, as a tree.
- An integration test against a container running systemd.
- Releases with binaries for Windows, macOS and Linux.
- Compose projects as a whole: restart every service of a project, in one confirmed action.
- A read-only view of Docker's disk use: images, volumes and build cache (`docker system df`).
- Podman, through the same parsers where its output matches Docker's.
