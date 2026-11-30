![unitdeck](docs/brand/banner-1280x320.png)

# unitdeck

A terminal deck for the systemd services of your Linux servers. unitdeck lists the services on
a host, shows which are running, failed or stopped, follows their logs, and starts, stops,
restarts, reloads, enables or disables them, asking first. Next it will do that across every
host you give it, and edit a unit the way `systemctl edit` does, as a drop-in, with the diff
before anything is written. On hosts that also run Docker, it will show their containers next to
the units, grouped by Compose project, with their CPU, memory and logs, and restart, stop or
remove them, asking first.

It runs on Windows, macOS or Linux and reaches the servers over SSH, with your own `ssh`
configuration and keys.

> **Status: 0.2, one host, with actions.** Units with their state, failed first; the details of
> the selected one; its journal, following; start, stop, restart, reload, enable and disable,
> each confirmed, through `sudo -n`, and written to a local history. Several hosts come with 0.3.
> See the [roadmap](docs/roadmap.md).

## Why

On one server, `systemctl` and `journalctl` are enough. On five, finding what failed overnight
means five SSH sessions and the same commands typed again. unitdeck keeps every host on one
screen, failed units first, with the logs one key away, and without giving up what makes SSH
safe: your keys, your agent, your `~/.ssh/config`.

## What it looks like

0.1 over SSH, against a test host running systemd 255 with one service that fails:

```
 unitdeck  deck-test  ● online  ·  updated just now  ·  205 units  ·  1 failed
┌ units ───────────────────────────────────────────────────────────────────── 205 ┐┌ unitdeck-fail.service ────────────────┐
│  UNIT                             ACTIVE       SUB        ENABLED   DESCRIPTION ││description     unitdeck test: a       │
│✕ unitdeck-fail.service            failed       failed     static    unitdeck tes││                service that fails     │
│◐ dev-vda.device                   activating   tentative            /dev/vda    ││load            loaded                 │
│◐ dev-vdb.device                   activating   tentative            /dev/vdb    ││active          failed                 │
│◐ dev-vdc.device                   activating   tentative            /dev/vdc    ││sub             failed                 │
│◐ dev-vdd.device                   activating   tentative            /dev/vdd    ││enabled         static                 │
│◐ dev-vde.device                   activating   tentative            /dev/vde    ││result          exit-code              │
│◐ dev-vdf.device                   activating   tentative            /dev/vdf    ││exit status     3                      │
│● -.mount                          active       mounted              Root Mount  ││restarts        0                      │
└─────────────────────────────────────────────────────────────────────────────────┘└───────────────────────────────────────┘
┌ logs · unitdeck-fail.service · UTC ─────────────────────────────────────────────────────────────────────────── following ┐
│11-29 06:14:02 systemd: Started unitdeck-fail.service - unitdeck test: a service that fails.                              │
│11-29 06:14:02 systemd: unitdeck-fail.service: Main process exited, code=exited, status=3/NOTIMPLEMENTED                  │
│11-29 06:14:02 sh: starting the broken thing                                                                              │
│11-29 06:14:02 sh: could not open /var/lib/broken: No such file or directory                                              │
│11-29 06:14:02 systemd: unitdeck-fail.service: Failed with result 'exit-code'.                                            │
└──────────────────────────────────────────────────────────────────────────────────────────────────────────────────────────┘
 / filter   f failed   l logs   Tab focus   F5 refresh   ? help   q quit
```

0.2 on the same host. `ssh.service` is protected, so restarting it takes its name typed:

```
 unitdeck  deck-test  ● online  ·  updated just now  ·  171 units  ·  1 failed
┌ units ───────────────────────────────────────────────────────────────────── 171 ┐┌ ssh.service ──────────────────────────┐
│  UNIT                             ACTIVE       SUB        ENABLED   DESCRIPTION ││description     OpenBSD Secure Shell   │
│● etc-resolv.conf.mount            active       mounted              /etc/resolv.││                server                 │
│● getty.target                     active       active     static    Login Prompt││load            loaded                 │
│● getty@tty1.service               active       running    enabled   Getty on tty││active          active                 │
│● graphical.target                 active       active     static    Graphical In││sub             running                │
│● init.scope                    ┌ restart · protected ───────────────────────────────────┐         enabled                │
│● integritysetup.target         │ Restart ssh.service on deck-test?                      │         success                │
│● ldconfig.service              │                                                        │D        90                     │
│● local-fs-pre.target           │ ssh.service is protected: type its name to restart it. │atus     0                      │
│● local-fs.target               │ > ssh.ser▏                                             │s        0                      │
│● motd-news.timer               │                                                        │active   Mon 2026-11-30 11:49:59│
│● multi-user.target             │ Enter restart   Esc cancel                             │         UTC                    │
│● paths.target                  └────────────────────────────────────────────────────────┘         11.7 MiB               │
│● proc-sys-fs-binfmt_misc.automoun active       waiting    static    Arbitrary Ex││tasks           4                      │
│● remote-fs.target                 active       active     enabled   Remote File ││unit file       /usr/lib/systemd/system│
│● slices.target                    active       active     static    Slice Units ││                /ssh.service           │
│● sockets.target                   active       active     static    Socket Units││                                       │
│● ssh.service                      active       running    enabled   OpenBSD Secu││                                       │
└─────────────────────────────────────────────────────────────────────────────────┘└───────────────────────────────────────┘
 / filter   f failed   l logs   s t r R e d actions   Tab focus   F5 refresh   ? help   q quit
```

After an action, the status line above the keys says how it ended, for example
`✓ restarted unitdeck-test.service on deck-test · now active (running)`, and the history gets a
line:

```
2026-11-30T12:12:24Z	deck-test	unitdeck-test.service	restart	done: active (running)
```

## Try it

```bash
cargo install --git https://github.com/FrancoCazal/unitdeck
unitdeck --print-config-path      # where the hosts file goes
unitdeck                          # the first host in the file
unitdeck --host db-1              # another one
unitdeck --print-history-path     # where actions are recorded
```

The hosts file needs one line per host: an alias from your `~/.ssh/config`, `user@address`, or
`local` for this machine. Each host has to answer `ssh <host> -- systemctl --version` without a
password prompt first, and actions need a sudo rule for `systemctl`, which unitdeck shows when it
is missing. [Setup](docs/setup.md) has the details.

## Plan

| Version | What |
|---|---|
| 0.1 | One host, read-only: units with their state, details, logs that follow |
| 0.2 | Start, stop, restart, reload, enable and disable, each confirmed |
| 0.3 | Several hosts on one screen; failed units across all of them |
| 0.4 | Edit a unit as a drop-in, with the diff before `daemon-reload` |
| 0.5 | Docker containers, read-only: grouped by Compose project, CPU and memory, logs |
| 0.6 | Start, stop and restart containers; remove stopped ones, with the name typed |

## Decisions worth knowing

0.1 accepted 0001, 0002, 0005 and 0007, and 0.2 accepted 0004, 0006 and 0010; the others stay
proposed until the code that follows them ships ([decisions](docs/decisions/README.md)).

- **The system's OpenSSH, not an SSH library:** your config, keys, agent and jump hosts work as
  they do in a terminal ([0001](docs/decisions/0001-the-systems-openssh.md)).
- **`systemctl` and `journalctl`, not D-Bus:** the same commands locally and over SSH, with their
  JSON output ([0002](docs/decisions/0002-systemctl-and-journalctl-not-dbus.md)).
- **Changes as drop-ins, with a diff first,** never the vendor's unit file
  ([0003](docs/decisions/0003-drop-ins-with-a-diff-first.md)).
- **Every change asks; the units that keep you connected ask twice,** so stopping `sshd` from
  over SSH takes deliberate work ([0004](docs/decisions/0004-every-change-asks-first.md)).
- **No stored passwords:** `sudo -n` with a rule limited to `systemctl` and `journalctl`; when it
  is missing, unitdeck shows the rule to add
  ([0006](docs/decisions/0006-privilege-without-stored-passwords.md)).
- **A local history of actions,** one tab-separated line each, readable with `tail`
  ([0010](docs/decisions/0010-the-history-of-actions.md)).
- **Failed means failed:** the dozens of units that are only referenced and not installed do not
  bury the one that crashed ([0007](docs/decisions/0007-what-counts-as-failed.md)).
- **Containers through the `docker` command, over the same SSH,** not the Engine API: nothing
  to install on the servers or on this machine
  ([0008](docs/decisions/0008-containers-through-the-docker-cli.md)).
- **Removing a container takes its name typed,** only once it is stopped, and never takes its
  volumes or images ([0009](docs/decisions/0009-docker-access-and-removing-containers.md)).

## Documentation

- [Architecture](docs/architecture.md): the parts, a refresh, an action, a log stream and
  containers, with diagrams; and how it is tested.
- [Setup](docs/setup.md): Rust, SSH, the sudo rule, Docker access, the hosts file and the keys.
- [Decisions](docs/decisions/README.md) and the [roadmap](docs/roadmap.md).

## License

MIT
