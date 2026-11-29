# 0003. Changes as drop-ins, with a diff first

> **TL;DR:** Editing a unit writes a drop-in, `/etc/systemd/system/<unit>.d/override.conf`,
> as `systemctl edit` does; the diff is shown before anything is written, and the unit is
> verified after `daemon-reload`.

Proposed · November 2026

## Context

A unit's file under `/usr/lib/systemd/system` belongs to its package and is replaced on update.
`systemctl edit` solves that with drop-ins, but it needs an interactive terminal on the host,
which a TUI driving SSH does not have.

## Decision

- `systemctl cat <unit>` shows the unit and its drop-ins; the person edits the override in
  their own `$EDITOR`, on a local temporary file.
- The diff between the current override and the edited one is shown; nothing is written
  without `y`.
- The override is written with `sudo -n tee`, then `sudo -n systemctl daemon-reload`, then
  `systemd-analyze verify <unit>`; its warnings are shown.
- The previous override is kept beside it as `override.conf.unitdeck-<time>`, so a change can be
  undone by hand.

## Alternatives considered

- **Edit the unit file in place.** Simple, and lost on the next package update.
- **Run `systemctl edit` in a pseudo-terminal over SSH.** Works, but hands the screen to a
  remote editor and leaves no diff to confirm.

## Consequences

- Units written by hand in `/etc/systemd/system` are edited through drop-ins too, which is
  still correct, if unusual for them.
- A full replacement of a unit is out of scope; drop-ins can reset any setting with an empty
  assignment.
