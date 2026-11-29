# unitdeck

A terminal deck for the systemd services of your Linux servers. unitdeck lists every service on
every host you give it, shows which are running, failed or stopped, follows their logs, and
starts, stops, restarts or reloads them, asking first. It edits a unit the way `systemctl edit`
does, as a drop-in, and shows the diff before anything is written.

It runs on Windows, macOS or Linux and reaches the servers over SSH, with your own `ssh`
configuration and keys.

> **Status: design.** What unitdeck will do, and how, is written down in [docs](docs/); the
> code starts with 0.1, a read-only view of one host. See the [roadmap](docs/roadmap.md).

## Why

On one server, `systemctl` and `journalctl` are enough. On five, finding what failed overnight
means five SSH sessions and the same commands typed again. unitdeck keeps every host on one
screen, failed units first, with the logs one key away, and without giving up what makes SSH
safe: your keys, your agent, your `~/.ssh/config`.

## What it will look like

```
 unitdeck ── hosts: web-1 ● web-2 ● db-1 ✕                         ? help  q quit
┌ db-1 ─────────────────────────────────────────────────────────────────────────────┐
│ ✕ postgresql@16-main.service   failed    exited     enabled   PostgreSQL Cluster   │
│ ● backup.timer                 active    waiting    enabled   Nightly backup        │
│ ● nginx.service                active    running    enabled   A high performance…   │
│ ○ certbot.service              inactive  dead       static    Certbot               │
└───────────────────────────────────────────────────────────────────────────────────┘
┌ journal · postgresql@16-main.service ─────────────────────────────── following ─┐
│ 03:12:44 FATAL:  could not open file "pg_wal/000000010000000A": No space left   │
└──────────────────────────────────────────────────────────────────────────────────┘
 r restart  s stop  l logs  e edit  / filter  f failed only
```

## Plan

| Version | What |
|---|---|
| 0.1 | One host, read-only: units with their state, details, logs that follow |
| 0.2 | Start, stop, restart, reload, enable and disable, each confirmed |
| 0.3 | Several hosts on one screen; failed units across all of them |
| 0.4 | Edit a unit as a drop-in, with the diff before `daemon-reload` |

## Decisions worth knowing

- **The system's OpenSSH, not an SSH library:** your config, keys, agent and jump hosts work as
  they do in a terminal ([0001](docs/decisions/0001-the-systems-openssh.md)).
- **`systemctl` and `journalctl`, not D-Bus:** the same commands locally and over SSH, with their
  JSON output ([0002](docs/decisions/0002-systemctl-and-journalctl-not-dbus.md)).
- **Changes as drop-ins, with a diff first,** never the vendor's unit file
  ([0003](docs/decisions/0003-drop-ins-with-a-diff-first.md)).
- **Every change asks; the units that keep you connected ask twice,** so stopping `sshd` from
  over SSH takes deliberate work ([0004](docs/decisions/0004-every-change-asks-first.md)).
- **No stored passwords:** `sudo -n` with a rule limited to `systemctl` and `journalctl`
  ([0006](docs/decisions/0006-privilege-without-stored-passwords.md)).

## Documentation

- [Architecture](docs/architecture.md): the parts, a refresh, an action and a log stream, with
  diagrams.
- [Setup](docs/setup.md): Rust, SSH, the hosts file and the sudo rule.
- [Decisions](docs/decisions/README.md) and the [roadmap](docs/roadmap.md).

## License

MIT
