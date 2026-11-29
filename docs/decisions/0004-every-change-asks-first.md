# 0004. Every change asks first; the units that keep you connected ask twice

> **TL;DR:** Every action that changes a host opens a dialog naming the action, the unit and the
> host. For protected units, such as `sshd`, the dialog asks for the unit's name to be typed.

Proposed · November 2026

## Context

A TUI makes actions one key away, which is the point and the danger: `s` on the wrong row, or
the wrong host selected, stops a production service. Stopping `sshd`, or the network, from over
SSH can lock you out of the machine.

## Decision

- Start, stop, restart, reload, enable, disable and every edit open a dialog: "Restart
  nginx.service on web-1?" `y` confirms; anything else cancels.
- Units in `protected` (by default `sshd.service`, `ssh.service`, `systemd-networkd.service`,
  `NetworkManager.service`) need the unit's name typed to confirm stop, restart, disable and
  edits.
- A host with `read_only = true` offers no action at all.
- Every action is appended to a local history file: time, host, unit, action, result.

## Alternatives considered

- **Undo instead of confirm.** A stopped service cannot be un-stopped without the downtime it
  already caused.
- **Confirm only the risky actions.** Every action that changes a host is risky on the wrong
  host.

## Consequences

- One extra key per action, by design.
- The history file answers "who restarted this?" only for this machine's unitdeck; the host's
  journal remains the real record.
