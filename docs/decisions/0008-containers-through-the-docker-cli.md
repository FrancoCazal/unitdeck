# 0008. Containers through the docker CLI, over the same SSH

> **TL;DR:** unitdeck reads and manages a host's Docker containers by running the `docker`
> command over the same SSH transport as `systemctl`, with its JSON output. It does not talk to
> the Docker Engine API, locally or through a forwarded socket.

Proposed · November 2026

## Context

Servers like a staging backend run part of their software as systemd units and part as Docker
containers, often grouped by Docker Compose. Seeing only the units leaves half of the machine
out. Docker offers two ways in: the Engine API on a Unix socket, and the `docker` command, which
is a client of that same API.

## Decision

- Containers come from the `docker` command on the host, run through the existing transport:
  `ssh <host> -- docker ...` ([0001](0001-the-systems-openssh.md)).
- Every read asks for JSON with `--format '{{json .}}'`, one object per line, the same way
  `systemctl` and `journalctl` are read ([0002](0002-systemctl-and-journalctl-not-dbus.md)).
- Each host has a `docker` setting: `auto` (the default) checks once with `docker version`
  whether Docker is there; `off` never shows containers; `on` shows an error if it is missing.
- Containers started by Compose are grouped by their `com.docker.compose.project` label and
  named by their `com.docker.compose.service` label.

## Alternatives considered

- **The Engine API through `bollard`, over a socket forwarded with `ssh -L`.** Typed responses
  and events instead of polling, but a forwarded socket per host, an HTTP client and a second
  way of failing next to the SSH one.
- **`docker context` with an `ssh://` endpoint, from this machine.** Needs Docker installed on
  the machine running unitdeck, which a Windows laptop managing Linux servers may not have.
- **A dedicated tool such as lazydocker, side by side.** It already does this well for one
  host; the point of unitdeck is units and containers of several hosts on one screen.

## Consequences

- Polling, as with units: a container that restarts and comes back between two refreshes shows
  only as a higher restart count and in its logs.
- `docker stats --no-stream` samples for about a second before it answers, so stats refresh on
  their own, slower interval.
- Nothing new to install on the servers, and nothing on this machine besides `ssh`.
- Podman's CLI accepts most of the same commands and formats; supporting it later is a parser
  and a setting, not a new transport.
