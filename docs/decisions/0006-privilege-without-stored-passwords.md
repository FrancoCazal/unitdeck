# 0006. Privilege without stored passwords

> **TL;DR:** Actions run with `sudo -n`, which fails instead of asking. Hosts get a sudo rule
> limited to `systemctl` and `journalctl` for the person's account. unitdeck never asks for, or
> keeps, a password.

Proposed · November 2026

## Context

Starting and stopping services needs root; reading most logs needs the `systemd-journal` or
`adm` group. A TUI that asks for the sudo password would have to pass it over SSH and hold it
in memory, and `BatchMode` SSH has no terminal to prompt on.

## Decision

- Reading (`list-units`, `show`, `cat`, `journalctl`) runs without sudo where the account's
  groups allow it, and with `sudo -n` otherwise.
- Actions run as `sudo -n systemctl <action> <unit>`. If sudo needs a password, the action fails
  and unitdeck shows the rule to add.
- The setup guide gives a sudoers rule for the account, limited to `/usr/bin/systemctl` and
  `/usr/bin/journalctl`, and the polkit alternative.
- Logging in as root over SSH works and is not recommended.

## Alternatives considered

- **Prompt for the password and send it to `sudo -S`.** Works, and puts a password in unitdeck's
  memory and in a pipe over SSH on every action.
- **A helper service on each host.** Fine-grained permissions; something to install everywhere
  ([0002](0002-systemctl-and-journalctl-not-dbus.md)).

## Consequences

- One-time setup on each host, which the guide makes a copy-paste.
- The sudo rule grants `systemctl` broadly: whoever holds the account's key can stop any unit.
  The rule can be narrowed to specific units by listing them.
