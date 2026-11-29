# 0002. systemctl and journalctl, not D-Bus

> **TL;DR:** unitdeck talks to systemd through `systemctl` and `journalctl`, using their JSON
> output, not through systemd's D-Bus API.

Accepted · November 2026, with 0.1

## Context

systemd's D-Bus API is the precise interface: typed properties, signals when a unit changes.
But D-Bus is local: over SSH it would need a forwarded socket or a helper on each host. The
command-line tools exist on every systemd host, behave the same locally and remotely, and
recent versions print JSON.

## Decision

- Units: `systemctl list-units --all --output=json`, merged with
  `systemctl list-unit-files --output=json` for whether each is enabled.
- Details: `systemctl show <unit> -p <properties>`, `key=value` lines that every version prints.
- Logs: `journalctl -u <unit> -o json`, one JSON object per line.
- A `systemctl` without JSON output falls back to `--plain --no-legend`, parsed by column, with
  tests on recorded output. Such a `systemctl` still exits 0 for `--output=json`, printing its
  table: that is the signal to fall back, remembered for the host.

## Alternatives considered

- **D-Bus through `zbus`.** Signals instead of polling, but only locally, unless a helper is
  installed on every host, which unitdeck is designed not to need.
- **A small agent on each host.** Push updates and richer data; another thing to install,
  update and secure on every server.

## Consequences

- Polling every few seconds instead of signals: a unit that flaps between two refreshes can be
  missed. Its journal still shows it.
- The parsers carry the risk: their tests run on outputs recorded from a real systemd (255, on
  Ubuntu 24.04, for 0.1), the plain text included; more distributions as they are recorded.
- Nothing to install on the servers.
