# Setup

From nothing to unitdeck showing a server's units. Until 0.1 ships, this is the setup the code
will expect.

## 1. Rust

Install Rust with [rustup](https://rustup.rs). On Windows, rustup asks for the Visual Studio
C++ Build Tools ("Desktop development with C++"); install them when it does.

```bash
rustc --version     # 1.85 or later: the crate uses the 2024 edition
git clone https://github.com/FrancoCazal/unitdeck && cd unitdeck
cargo run
```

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

To read logs without sudo, add the account to the journal's group:

```bash
sudo usermod -aG systemd-journal franco
```

To narrow the rule, list the commands it allows, such as
`/usr/bin/systemctl restart nginx.service`.

## 4. The hosts file

`%APPDATA%\unitdeck\hosts.toml` on Windows, `~/.config/unitdeck/hosts.toml` on Linux,
`~/Library/Application Support/unitdeck/hosts.toml` on macOS:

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
| `protected` | the four above | Units whose stop, restart, disable and edits need their name typed |
| `host.name` | | An alias from `~/.ssh/config`, `user@address`, or `local` |
| `host.read_only` | `false` | Show the host, offer no action on it |

## Keys

| Key | Does |
|---|---|
| `←` `→` | Previous or next host |
| `↑` `↓` | Move through units |
| `/` | Filter by name |
| `f` | Failed units only |
| `l` | Logs of the unit, following |
| `s` `t` `r` `R` | Start, stop, restart, reload |
| `e` `d` | Enable, disable |
| `E` | Edit as a drop-in (0.4) |
| `?` | Help |
| `q` | Quit |

## When something goes wrong

| What you see | Why | What to do |
|---|---|---|
| `Permission denied (publickey)` for a host | The key is not on the host, or not in your agent | `ssh <host>` from a terminal until it works without a password |
| A host stays grey with `Host key verification failed` | The host is new or its key changed | Connect once from a terminal and check the fingerprint |
| `sudo: a password is required` on an action | No sudo rule for the account on that host | Step 3 |
| The units list is empty and logs say `No journal files were found` | The account cannot read the journal | Add it to `systemd-journal`, or use the sudo rule |
| Every refresh is slow on Windows | Each command opens a new SSH connection there | Raise `refresh_seconds` |
