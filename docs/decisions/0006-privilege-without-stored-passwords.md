# 0006. Privilege without stored passwords

> **TL;DR:** Actions run with `sudo -n`, which fails instead of asking. Hosts get a sudo rule
> limited to `systemctl` and `journalctl` for the person's account. unitdeck never asks for, or
> keeps, a password.

Accepted · November 2026, with 0.2

## Context

Starting and stopping services needs root; reading most logs needs the `systemd-journal` or
`adm` group. A TUI that asks for the sudo password would have to pass it over SSH and hold it
in memory, and `BatchMode` SSH has no terminal to prompt on.

## Decision

- Before the first action or journal on a host, unitdeck asks once who it is there: the account,
  its uid and groups, and where `systemctl` and `journalctl` are.
- Reading the list and the details (`list-units`, `list-unit-files`, `show`) never uses sudo:
  systemd answers them for any account. The journal is read with `sudo -n journalctl` when the
  account is in none of the groups that read it (`systemd-journal`, `adm`, `wheel`), and without
  sudo otherwise.
- Actions run as `sudo -n systemctl <action> -- <unit>`. If sudo needs a password, or the account
  may not run that command, the action fails and unitdeck shows the rule to add, with the
  account's name and the paths found on the host. A journal that sudo will not read shows the same
  rule, and the group to join instead.
- The setup guide gives a sudoers rule for the account, limited to `/usr/bin/systemctl` and
  `/usr/bin/journalctl`.
- Logging in as root over SSH works, without sudo, and is not recommended.

## Alternatives considered

- **Prompt for the password and send it to `sudo -S`.** Works, and puts a password in unitdeck's
  memory and in a pipe over SSH on every action.
- **A helper service on each host.** Fine-grained permissions; something to install everywhere
  ([0002](0002-systemctl-and-journalctl-not-dbus.md)).
- **A polkit rule instead of sudo.** It lets the account manage units through `systemctl` alone,
  but unitdeck would need a setting per host to stop putting `sudo -n` in front. It was in the
  proposal and left out of 0.2.

## Consequences

- One-time setup on each host, which the guide makes a copy-paste, and which unitdeck shows
  filled in when it is missing.
- One more SSH round trip per host, the first time it acts or opens a journal. The answer is kept
  until unitdeck quits, so a group added on the host counts from its next start; a sudo rule
  counts at once.
- The sudo rule grants `systemctl` broadly: whoever holds the account's key can stop any unit.
  The rule can be narrowed to specific units by listing them.
