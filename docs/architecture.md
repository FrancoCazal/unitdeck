# Architecture

unitdeck is one Rust binary: a terminal interface on one side, a transport per host on the
other, and channels between them. The interface never waits on a host; hosts never draw.

> 0.1 and 0.2 are built as described here; the parts for 0.3 to 0.6 (several hosts, editing,
> containers) are still design, and their names may change when the code is written.

## Components

```mermaid
flowchart LR
  subgraph app["unitdeck"]
    ui["Interface<br/>ratatui · crossterm"]
    state["App state<br/>hosts · units · selection"]
    workers["Host workers<br/>one per host"]
    parse["Parsers<br/>systemctl · journalctl · docker"]
    transport["Transport<br/>ssh · local · fake"]
  end

  h1["web-1<br/>systemd · Docker"]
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
| Parsers | Pure functions from `systemctl`, `journalctl` and `docker` output to units, containers, stats, properties and log lines |
| Config | Hosts, refresh intervals, the units and containers that ask twice, read-only mode, Docker per host |
| History | Appends each action to a local file: time, host, unit, action, result |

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
  column. When some unit has a job queued, that output grows a `JOB` column, blank on every
  other row; the parser tells it from the description by where each column starts.
- Failed units sort first: `failed`, or a unit file systemd could not load. Units that are only
  referenced (`not-found`) are inactive ([0007](decisions/0007-what-counts-as-failed.md)).

## An action

```mermaid
sequenceDiagram
  participant P as Person
  participant A as App state
  participant W as Worker
  participant H as Host

  P->>A: r on nginx.service
  A-->>P: dialog: Restart nginx.service on web-1?
  P->>A: y
  A->>W: Act(Restart, nginx.service)
  W->>H: id, groups, where systemctl is (once per host)
  W->>H: sudo -n systemctl restart -- nginx.service
  H-->>W: exit 0, or the error
  W->>H: systemctl show -p ActiveState,SubState,Result,UnitFileState -- nginx.service
  W-->>A: Acted: done with the new state, failed with why, or no answer
  A-->>P: status line, the row updated, a refresh
  A->>A: one line in the history file
```

- Every action that changes a host opens a dialog naming the action, the unit and the host;
  `y` confirms and any other key cancels ([0004](decisions/0004-every-change-asks-first.md)).
- Units in the `protected` list (by default `sshd`, `ssh`, `systemd-networkd`,
  `NetworkManager`) need the unit's name typed and `Enter` to stop, restart or disable them.
- A host with `read_only = true` opens no dialog; the status line says why.
- One action at a time per host. The status line shows it running, with the seconds it has
  taken, and `q` asks twice while it runs.
- The first action or journal on a host asks who unitdeck is there: the account, its uid and
  groups, and the paths of `systemctl` and `journalctl`. As root, actions run without sudo.
- `systemctl` waits for the job to end, up to 120 s, more than the 90 s systemd gives a unit by
  default to start or stop. Past that, the result is "no answer": the process is killed here, and
  the job may still end on the host, where the next refresh sees it.
- A failed `sudo -n` (a password is required, or the command is not allowed) opens a dialog with
  the rule to add, filled in with the account and the paths found on the host
  ([0006](decisions/0006-privilege-without-stored-passwords.md)).
- When `systemctl` fails, the reason shown is its last line without the "See systemctl status ...
  for details." that follows; a unit that starts and then fails shows red with its result, such
  as `now failed (exit-code)`.
- Each action is written to a local history file: time, host, unit, action, result
  ([0010](decisions/0010-the-history-of-actions.md)). The event loop writes it when the answer
  comes, so the workers never touch local files.

## Logs

`l` opens the journal pane for the selected unit: the last 200 lines, then following.

- The worker runs `journalctl -u <unit> -n 200 -f -o json` as a long-lived process over SSH and
  sends each line as an event; closing the pane kills the process.
- An account in none of the journal's groups (`systemd-journal`, `adm`, `wheel`) reads it with
  `sudo -n journalctl`. If sudo refuses, the pane shows the group to join and the rule to add.
- JSON gives the priority, so errors and warnings are colored; `MESSAGE` fields sent as byte
  arrays are decoded.
- The pane keeps at most 5,000 lines. Times are UTC, and the title says so.
- Closing the pane ends `ssh`, and with the connection the remote `journalctl`.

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

## Containers (0.5 and 0.6)

A host that runs Docker gets a second view next to its units: its containers, grouped by
Compose project. `c` switches between the two; `Tab` still moves between panes. Everything
above holds for containers too: the same transport, the same worker per host, the same dialogs
([0008](decisions/0008-containers-through-the-docker-cli.md)).

```
 unitdeck ── hosts: staging ● web-1 ●            [ units | containers ]     ? help  q quit
┌ staging · containers ─────────────────────────────────────────────────────────────────┐
│ focalpoint-backend                                                                     │
│   ● api        focalpoint/api:1.8.2     Up 3 days        41.2%   612MiB / 2GiB  ↻ 0    │
│   ● worker     focalpoint/api:1.8.2     Up 3 days         3.1%   288MiB / 1GiB  ↻ 2    │
│   ✕ migrate    focalpoint/api:1.8.2     Exited (1) 2h     -        -                   │
│   ● postgres   postgres:16              Up 3 days         1.4%   180MiB          ↻ 0  ⚿ │
│ (no project)                                                                           │
│   ● redis      redis:7                  Up 9 days         0.3%    12MiB          ↻ 0   │
└────────────────────────────────────────────────────────────────────────────────────────┘
 s start  t stop  r restart  x remove  l logs  c units
```

### A refresh

```mermaid
sequenceDiagram
  participant W as Worker for staging
  participant T as SSH transport
  participant H as staging

  W->>T: docker ps --all --no-trunc --format '{{json .}}'
  T->>H: ssh staging -- docker ps ...
  H-->>T: one JSON object per container
  T-->>W: stdout
  W->>W: parse; group by com.docker.compose.project
  W-->>W: event ContainersRefreshed, to the app state
  Note over W,H: every stats_seconds, on its own
  W->>T: docker stats --no-stream --format '{{json .}}'
  T->>H: ssh staging -- docker stats ...
  H-->>W: CPU %, memory used / limit, per container
  W-->>W: event StatsRefreshed
```

- Whether a host has Docker is checked once, with `docker version --format '{{json .}}'`, when
  its `docker` setting is `auto`.
- `docker ps` runs on the same interval as the units; `docker stats` samples for about a second,
  so it runs every `stats_seconds` (10 by default) and only while the containers view is open.
- Columns: state (running, exited with its code, restarting, paused), image, uptime or time since
  exit, CPU, memory used and its limit, and the restart count from `docker inspect`, which flags a
  container that keeps crashing.
- The detail pane is `docker inspect <id>`, trimmed to what helps: image and its digest, created
  and started, restart policy, health check status, ports, mounts, the last exit code and whether
  it was killed for running out of memory (`OOMKilled`).

### Logs

`l` on a container runs `docker logs --tail 200 --follow --timestamps <id>` as a long-lived
process, like `journalctl -f` for units. Lines the container wrote to stderr are marked, and the
pane has the same 5,000-line limit and `/` search.

### Actions

```mermaid
flowchart LR
  key["s · t · r · x<br/>on a container"] --> ro{"host read_only?"}
  ro -->|"yes"| none["not offered"]
  ro -->|"no"| kind{"which action"}
  kind -->|"start · stop · restart"| prot{"in protected_containers?"}
  prot -->|"no"| yn["dialog: y to confirm"]
  prot -->|"yes"| typed["dialog: type the name"]
  kind -->|"remove"| running{"running?"}
  running -->|"yes"| stopfirst["stop it first<br/>as its own action"]
  running -->|"no"| rmdialog["dialog: type the name<br/>+ Compose warning"]
  yn --> run["docker start · stop · restart id"]
  typed --> run
  rmdialog --> rm["docker rm id<br/>never -f, never -v"]
  run --> after["docker inspect: new state<br/>history file"]
  rm --> after
```

- Removal only for stopped containers, with the name typed, and it keeps volumes and images; for
  a Compose container the dialog says that `docker compose up` will create it again
  ([0009](decisions/0009-docker-access-and-removing-containers.md)).
- Commands run as the account when it can reach Docker, and with `sudo -n docker` otherwise.

## The transport

```rust
enum Transport {
    Ssh { host: String },
    Local,
    Fake(Arc<Fake>), // tests only
}

impl Transport {
    async fn run(&self, args: &[&str]) -> Result<Output>;   // 20 s timeout
    async fn run_for(&self, args: &[&str], timeout: Duration) -> Result<Output>; // actions: 120 s
    fn stream(&self, args: &[&str]) -> Result<Stream>;      // journalctl -f, ends when dropped
}
```

A command that runs past its timeout fails with a `TimedOut` error, so an action without an
answer is told apart from one that failed.

- **SSH**: `ssh -o BatchMode=yes -o ConnectTimeout=10 -- <host> <command>`, with each argument
  quoted for the remote shell and `--` so a host name is never read as an option. `BatchMode` makes a host that would ask for a password fail at once, instead of
  stealing the terminal. On Linux and macOS, a `ControlMaster` socket per host reuses one
  connection; Windows' OpenSSH does not support it, so each command opens its own
  ([0001](decisions/0001-the-systems-openssh.md)).
- **Local**: the same commands through `tokio::process`, when a host is `local`.
- **Fake**: recorded outputs, for tests.

## Configuration

`hosts.toml` in the platform's config folder (`directories`): on Windows
`%APPDATA%\unitdeck\config\hosts.toml`, on Linux `~/.config/unitdeck/hosts.toml`.
`unitdeck --print-config-path` prints it; `--config PATH` reads another file, and `--host NAME`
picks the host (0.1 shows one: the first, by default).

```toml
refresh_seconds = 5
protected = ["sshd.service", "ssh.service", "systemd-networkd.service", "NetworkManager.service"]
stats_seconds = 10       # docker stats, while the containers view is open (0.5)
protected_containers = ["postgres"]   # stop and restart need the name typed (0.6)

[[host]]
name = "web-1"          # an alias from ~/.ssh/config, or user@address
docker = "auto"         # "auto" (check once), "on" or "off" (0.5)
[[host]]
name = "db-1"
read_only = true        # actions are not offered
[[host]]
name = "local"          # this machine, when it runs Linux
```

## Testing

- **Parsers**, against outputs recorded from a real systemd (255, Ubuntu 24.04) in
  `tests/fixtures`, including the plain-text fallback and its `JOB` column, and a journal line
  whose `MESSAGE` is bytes. From the same host: the probe of an account in no journal group,
  sudo refusing it, and what `systemctl` says when a start fails and when a unit has no reload.
  Ubuntu 22.04 and Debian 12 come as they are recorded.
- **The state**, by feeding it keys and events and checking what it would draw, with ratatui's
  `TestBackend`: the dialogs, a protected unit's typed name, a read-only host, one action at a
  time, the rule when sudo refuses.
- **Workers**, against the fake transport: a host that times out, a `sudo` that needs a
  password, a unit that fails to start, an action without an answer, root without sudo, a
  journal read with sudo; from 0.5, a host without Docker and a container that will not stop.
- **The history**, its line format and a file appended to twice.
- **Docker parsers (0.5)**, against `docker ps`, `docker stats` and `docker inspect` output
  recorded from a real Docker, with Compose and plain containers.
- By hand, before a release: unitdeck over real SSH to a systemd booted in its own PID and
  mount namespace, with a unit that fails and one that runs; from 0.2, also one that takes
  longer than the action timeout, and an account first without and then with the sudo rule. The
  [roadmap](roadmap.md) lists what each version was checked against.
- Later, an automated integration test against a container running systemd, and one against a
  host with Docker and a small Compose project.

## Crates

`ratatui` and `crossterm` for the interface (with `futures-util` for its event stream), `tokio`
for processes, channels and timers, `serde` and `serde_json` for the JSON output, `toml` for the
configuration, `directories` for its path, and `anyhow` for errors; `similar` for diffs comes
with 0.4. No SSH library and no date library: journal times are converted by hand
([0001](decisions/0001-the-systems-openssh.md)).
