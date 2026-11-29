# 0001. The system's OpenSSH, not an SSH library

> **TL;DR:** unitdeck runs the `ssh` already on the machine for every command, so a host that
> works in a terminal works in unitdeck: same config, keys, agent and jump hosts.

Accepted · November 2026, with 0.1

## Context

unitdeck reaches its hosts over SSH from Windows, macOS or Linux. People's SSH setups carry a
lot: aliases and jump hosts in `~/.ssh/config`, keys in an agent, hardware keys, known hosts. A
Rust SSH library would have to reimplement or read all of that, and every gap would be a host
that works in the terminal but not in unitdeck.

## Decision

- Every command runs as `ssh -o BatchMode=yes <host> -- <command>`, with the remote command's
  arguments quoted for a POSIX shell.
- `BatchMode=yes`: a host that would ask for a password or a passphrase fails at once with the
  reason, instead of taking over the terminal unitdeck is drawing on.
- On Linux and macOS, `ControlMaster=auto` with a socket per host keeps one connection open, so
  each refresh does not pay a handshake. Windows' OpenSSH has no `ControlMaster`; there, each
  command opens a connection.
- Log streams are long-lived `ssh` processes, killed when the pane closes.

## Alternatives considered

- **`russh` or another pure-Rust client.** One connection with channels, no process per
  command; but `~/.ssh/config`, agents on each platform and jump hosts become unitdeck's
  problem.
- **`ssh2` (libssh2 bindings).** A C dependency to build on Windows, and the same gaps.

## Consequences

- On Windows, a refresh costs a handshake per command, so the default refresh is 5 seconds and
  each refresh is two commands.
- OpenSSH must be installed: it ships with Windows 10 and 11, macOS and every Linux desktop.
- Errors are OpenSSH's own text, which people already know how to read.
