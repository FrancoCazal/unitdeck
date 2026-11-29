# Architecture

unitdeck is one Rust binary: a terminal interface on one side, a transport per host on the
other, and channels between them. The interface never waits on a host; hosts never draw.

> This is the design for 0.1 to 0.4. Names of modules and types may change when the code is
> written; the shape should not.

## Components

```mermaid
flowchart LR
  subgraph app["unitdeck"]
    ui["Interface<br/>ratatui · crossterm"]
    state["App state<br/>hosts · units · selection"]
    workers["Host workers<br/>one per host"]
    parse["Parsers<br/>systemctl · journalctl"]
    transport["Transport<br/>ssh · local · fake"]
  end

  h1["web-1<br/>systemd"]
  h2["db-1<br/>systemd"]
  here["This machine<br/>when it runs Linux"]

  ui -- "keys" --> state
  state -- "frame" --> ui
  state -- "commands" --> workers
  workers -- "events" --> state
  workers --> parse
  workers --> transport
  transport -- "OpenSSH" --> h1
  transport -- "OpenSSH" --> h2
  transport -- "a local process" --> here
```

| Part | What it does |
|---|---|
| Interface | Draws the host bar, the unit table, the detail and journal panes and the dialogs; turns keys into intents |
| App state | Everything on screen, changed only by keys and by events from the workers |
| Host workers | One task per host: refreshes its units, runs actions, streams logs; reports back as events |
| Transport | Runs a command on a host and returns its output or its lines: SSH, local, or a fake in tests |
| Parsers | Pure functions from `systemctl` and `journalctl` output to units, properties and log lines |
| Config | Hosts, refresh interval, the units that ask twice, read-only mode |

## The event loop

```mermaid
flowchart TD
  keys["Terminal events<br/>crossterm"] --> loop{"one loop,<br/>tokio::select!"}
  ev["Worker events<br/>mpsc channel"] --> loop
  tick["Tick<br/>every 250 ms"] --> loop
  loop -->|"update"| st["App state"]
  st -->|"draw if changed"| draw["ratatui frame"]
  st -->|"intents that need a host"| cmd["Worker commands<br/>mpsc channel"]
```

A key never blocks on the network: it changes the state at once (a spinner, a dialog) and, if it
needs a host, sends a command to that host's worker. The answer comes back as an event.

## A refresh

```mermaid
sequenceDiagram
  participant W as Worker for db-1
  participant T as SSH transport
  participant H as db-1

  W->>T: systemctl list-units --all --output=json
  T->>H: ssh db-1 -- systemctl ...
  H-->>T: JSON
  T-->>W: stdout
  W->>T: systemctl list-unit-files --output=json
  T->>H: ssh db-1 -- systemctl ...
  H-->>T: JSON
  W->>W: parse and merge: state, sub-state, enabled
  W-->>W: event UnitsRefreshed, to the app state
```

- Two commands per refresh per host: the live state, and whether each unit is enabled.
- Refresh every 5 seconds by default, and right after an action on that host.
- A host that does not answer keeps its last units, greyed, with the error and its time.
- Systems whose `systemctl` has no JSON output fall back to `--plain --no-legend`, parsed by
  column.

## An action

```mermaid
sequenceDiagram
  participant P as Person
  participant A as App state
  participant W as Worker
  participant H as Host

  P->>A: r on nginx.service
  A-->>P: dialog: restart nginx.service on web-1?
  P->>A: y
  A->>W: Restart(nginx.service)
  W->>H: sudo -n systemctl restart nginx.service
  H-->>W: exit 0, or the error
  W->>H: systemctl show nginx.service -p ActiveState,SubState,Result
  W-->>A: ActionDone or ActionFailed, with the new state
  A-->>P: status line, the row updated
```

- Every action that changes a host opens a dialog naming the action, the unit and the host
  ([0004](decisions/0004-every-change-asks-first.md)).
- Units in the `protected` list (by default `sshd`, `ssh`, `systemd-networkd`,
  `NetworkManager`) need the unit's name typed, not just `y`.
- A failed `sudo -n` (a password is required) says how to set the sudo rule
  ([0006](decisions/0006-privilege-without-stored-passwords.md)).
- Each action is written to a local history file: time, host, unit, action, result.

## Logs

`l` opens the journal pane for the selected unit: the last 200 lines, then following.

- The worker runs `journalctl -u <unit> -n 200 -f -o json` as a long-lived process over SSH and
  sends each line as an event; closing the pane kills the process.
- JSON gives the priority, so errors and warnings are colored; `MESSAGE` fields sent as byte
  arrays are decoded.
- The pane keeps at most 5,000 lines; `/` searches them.

## Editing a unit (0.4)

```mermaid
flowchart LR
  cat["systemctl cat unit<br/>the unit and its drop-ins"] --> edit["your editor<br/>$EDITOR, on a temp file"]
  edit --> diff["diff against<br/>the current override"]
  diff -->|"y"| write["sudo -n tee<br/>/etc/systemd/system/unit.d/override.conf"]
  write --> reload["sudo -n systemctl daemon-reload"]
  reload --> verify["systemd-analyze verify unit"]
  diff -->|"n"| drop["nothing written"]
```

The vendor's unit file is never touched ([0003](decisions/0003-drop-ins-with-a-diff-first.md)).

## The transport

```rust
// The shape, not the final code.
trait Transport {
    async fn run(&self, cmd: &Command) -> Result<Output>;
    fn stream(&self, cmd: &Command) -> Result<LineStream>; // for journalctl -f
}
```

- **SSH**: `ssh -o BatchMode=yes <host> -- <command>`, with arguments quoted for the remote
  shell. `BatchMode` makes a host that would ask for a password fail at once, instead of
  stealing the terminal. On Linux and macOS, a `ControlMaster` socket per host reuses one
  connection; Windows' OpenSSH does not support it, so each command opens its own
  ([0001](decisions/0001-the-systems-openssh.md)).
- **Local**: the same commands through `tokio::process`, when a host is `local`.
- **Fake**: recorded outputs, for tests.

## Configuration

`hosts.toml` in the platform's config folder (`directories`): on Windows
`%APPDATA%\unitdeck\hosts.toml`, on Linux `~/.config/unitdeck/hosts.toml`.

```toml
refresh_seconds = 5
protected = ["sshd.service", "ssh.service", "systemd-networkd.service", "NetworkManager.service"]

[[host]]
name = "web-1"          # an alias from ~/.ssh/config, or user@address
[[host]]
name = "db-1"
read_only = true        # actions are not offered
[[host]]
name = "local"          # this machine, when it runs Linux
```

## Testing

- **Parsers**, against outputs recorded from real hosts (Ubuntu 22.04 and 24.04, Debian 12),
  including the plain-text fallback.
- **The state**, by feeding it keys and events and checking what it would draw, with ratatui's
  `TestBackend`.
- **Workers**, against the fake transport: a host that times out, a `sudo` that needs a
  password, a unit that fails to restart.
- Later, an integration test against a container running systemd.

## Crates

`ratatui` and `crossterm` for the interface, `tokio` for processes and channels, `serde` and
`serde_json` for the JSON output, `toml` for the configuration, `directories` for its path, and
`similar` for diffs. No SSH library ([0001](decisions/0001-the-systems-openssh.md)).
