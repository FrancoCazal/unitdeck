# Setup

From nothing to unitdeck showing a server's units. Reading them needs steps 1, 2 and 5; the
actions need the sudo rule in step 3, and the containers that come with 0.5 need step 4.

## 1. Rust

Install Rust with [rustup](https://rustup.rs). On Windows, rustup asks for the Visual Studio
C++ Build Tools ("Desktop development with C++"); install them when it does.

```bash
rustc --version     # 1.88 or later: the crate uses the 2024 edition
cargo install --git https://github.com/FrancoCazal/unitdeck
```

Or from a clone: `cargo run -- --host web-1`, and `cargo test` for the tests.

## 2. SSH to each host

unitdeck uses your `ssh` ([why](decisions/0001-the-systems-openssh.md)), so each host has to work
from a terminal first, without a password prompt:

```bash
ssh web-1 -- systemctl --version
```

If that asks for a password, set up a key (`ssh-keygen`, then `ssh-copy-id web-1`, or add the
public key to `~/.ssh/authorized_keys` on the host) and load it in your agent. An alias in
`~/.ssh/config` keeps the hosts file short:

```
Host web-1
  HostName 203.0.113.10
  User franco
```

OpenSSH comes with Windows 10 and 11; `ssh -V` in PowerShell confirms it.

## 3. The sudo rule, on each host

Actions run with `sudo -n`, which never asks for a password
([why](decisions/0006-privilege-without-stored-passwords.md)). On each host, for your account:

```bash
sudo visudo -f /etc/sudoers.d/unitdeck
```

```
franco ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl
```

When the rule is missing, the first action on that host fails and unitdeck shows this line with
the account's name and the paths of `systemctl` and `journalctl` on that host, ready to copy. An
account that logs in as root needs no rule.

Logs are read without sudo when the account is in `systemd-journal`, `adm` or `wheel`, and with
`sudo -n journalctl` otherwise. To read them without sudo, add the account to the journal's group:

```bash
sudo usermod -aG systemd-journal franco
```

unitdeck reads the account's groups once per run, so start it again after this.

To narrow the rule, list the commands it allows. unitdeck puts the unit after `--`, so a rule for
one unit reads `/usr/bin/systemctl restart -- nginx.service`. An action outside the list fails
with `sudo: a password is required`, like a missing rule.

## 4. Docker on a host (0.5)

unitdeck runs `docker` over the same SSH connection
([why](decisions/0008-containers-through-the-docker-cli.md)). Check it from a terminal first:

```bash
ssh staging -- docker ps
```

If that says `permission denied while trying to connect to the Docker daemon socket`, the
account cannot reach Docker. There are two ways to allow it, and **both give that account root
on the host**: whoever can run `docker` can start a container that mounts the whole filesystem
([0009](decisions/0009-docker-access-and-removing-containers.md)).

- Add the account to the `docker` group, then log in again:

  ```bash
  sudo usermod -aG docker franco
  ```

- Or extend the sudo rule from step 3, and leave the group alone:

  ```
  franco ALL=(root) NOPASSWD: /usr/bin/systemctl, /usr/bin/journalctl, /usr/bin/docker
  ```

Rootless Docker, where the daemon runs as the account itself, needs neither.

## 5. The hosts file

`%APPDATA%\unitdeck\config\hosts.toml` on Windows, `~/.config/unitdeck/hosts.toml` on Linux,
`~/Library/Application Support/unitdeck/hosts.toml` on macOS. `unitdeck --print-config-path`
prints it, and `--config PATH` reads another file:

```toml
refresh_seconds = 5
protected = ["sshd.service", "ssh.service", "systemd-networkd.service", "NetworkManager.service"]

[[host]]
name = "web-1"

[[host]]
name = "db-1"
read_only = true
```

| Setting | Default | What it is |
|---|---|---|
| `refresh_seconds` | `5` | How often each host's units are read again |
| `protected` | the four above | Units whose stop, restart, disable and edits need their name typed; a name without a suffix is a `.service` |
| `host.name` | | An alias from `~/.ssh/config`, `user@address`, or `local` |
| `host.read_only` | `false` | Show the host, offer no action on it |
| `host.docker` | `auto` | `auto` checks once for Docker; `on` or `off` decide it (0.5) |
| `stats_seconds` | `10` | How often CPU and memory of containers are read, while that view is open (0.5) |
| `protected_containers` | none | Containers whose stop and restart need their name typed (0.6) |

unitdeck shows one host: the first in the file, or the one named with `--host`. `local` runs the
commands on this machine, so it works when unitdeck itself runs on Linux. Unknown settings are
an error, so a typo does not go unnoticed.

Every action is written to a local history, one line each: time in UTC, host, unit, action and
result ([why](decisions/0010-the-history-of-actions.md)). `unitdeck --print-history-path` prints
where it is: `~/.local/share/unitdeck/history.tsv` on Linux, `%APPDATA%\unitdeck\data\history.tsv`
on Windows.

## Keys

| Key | Does |
|---|---|
| `↑` `↓` or `j` `k` | Move through units, or scroll the journal |
| `PgUp` `PgDn`, `Home` `End` | A page; first and last. `End` in the journal follows it again |
| `/` | Filter by name; `Enter` keeps it, `Esc` clears it |
| `f` | Failed units only |
| `l` or `Enter` | Open or close the selected unit's journal |
| `Tab` | Move between the units and the journal |
| `Esc` | Close the journal, or clear the filter |
| `F5` | Refresh now |
| `?` | Help |
| `q` or `Ctrl-C` | Quit; while an action runs, `q` asks twice |
| `s` `t` `r` `R` | Start, stop, restart, reload the selected unit |
| `e` `d` | Enable, disable it at boot, without starting or stopping it |
| `y` | Confirm the action in the dialog; any other key cancels. A protected unit takes its name typed and `Enter`, or `Esc` |
| `←` `→` | Previous or next host (0.3) |
| `E` | Edit as a drop-in (0.4) |
| `c` | Units or containers, on a host with Docker (0.5) |
| `x` | Remove a stopped container, with its name typed (0.6) |

## When something goes wrong

| What you see | Why | What to do |
|---|---|---|
| `no hosts file at ...` when it starts | The hosts file does not exist yet | Create it at that path; the message has an example |
| `offline: could not start ssh` | OpenSSH is not installed or not on the `PATH` | Install the OpenSSH client; on Windows, the optional feature "OpenSSH Client" |
| `offline: ... Connection refused` or `timed out` | The host is down, or the port or address is wrong | `ssh <host>` from a terminal; the list stays, greyed, and comes back on its own |
| `Permission denied (publickey)` for a host | The key is not on the host, or not in your agent | `ssh <host>` from a terminal until it works without a password |
| A host stays grey with `Host key verification failed` | The host is new or its key changed | Connect once from a terminal and check the fingerprint |
| `sudo: a password is required` on an action, with the rule to add | No sudo rule for the account on that host | Add the rule it shows (step 3) |
| The journal ends with `sudo: a password is required` | The account is in no journal group and has no sudo rule | Add it to `systemd-journal`, or add the rule (step 3) |
| An action says `no answer in 120 s` | The unit took longer than that to start or stop | The job may still be running on the host; the list shows how it ends |
| An action key says the host `is read-only` | `read_only = true` for that host | Remove it from the hosts file to allow actions |
| Every refresh is slow on Windows | Each command opens a new SSH connection there | Raise `refresh_seconds` |
| No containers view on a host that runs Docker | `docker = "auto"` found no `docker` the account can run | `ssh <host> -- docker ps`, then step 4 |
| `x` is not offered on a container | It is running, or the host is `read_only` | Stop it first, or remove it from a terminal |
