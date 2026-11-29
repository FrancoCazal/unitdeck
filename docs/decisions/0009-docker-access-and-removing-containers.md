# 0009. Docker access, and removing a container

> **TL;DR:** Access to Docker is access to root, so the setup says so and offers the narrowest
> rule it can. Stop, restart and removal ask first; removal needs the container's name typed,
> only removes a stopped container, and never touches its volumes or images.

Proposed · November 2026

## Context

Whoever can run `docker` on a host can start a container that mounts the host's filesystem as
root. Membership in the `docker` group and a sudo rule for `/usr/bin/docker` are both, in
practice, root. Removing a container is also the one container action that cannot be undone
from unitdeck: its writable layer is gone, and for a Compose service, the next `docker compose
up` creates it again from the file, which may not be what the person expected.

## Decision

- Reads and actions run as the account when it can reach Docker (it is in the `docker` group,
  or Docker runs rootless for it), and with `sudo -n docker` otherwise, as for `systemctl`
  ([0006](0006-privilege-without-stored-passwords.md)). The setup guide states plainly that
  both are equivalent to root on that host.
- Start, stop and restart open the same dialog as for units: action, container, host
  ([0004](0004-every-change-asks-first.md)).
- Containers whose name is in `protected_containers` (for example a database) need the name
  typed to stop or restart.
- Removal:
  - is offered only for a stopped container; a running one has to be stopped first, as its own
    confirmed action;
  - always needs the container's name typed;
  - runs `docker rm <id>`: never `-f`, never `-v`, so named and anonymous volumes stay;
  - for a Compose container, the dialog says that the service is still in the Compose file and
    that `docker compose up` will create it again.
- unitdeck offers no image removal, no `prune` and no volume removal.
- A host with `read_only = true` offers no container actions either, and every action goes to
  the local history file.

## Alternatives considered

- **Hide removal altogether.** Safer, but leaves dead containers to be cleaned up from another
  terminal, which is half of what the person asked for.
- **`docker rm -f` in one step.** One key less, and a running database gone by mistake.
- **Pass the sudo password to `sudo -S`.** Rejected for units already, for the same reasons.

## Consequences

- Two steps to remove a running container, by design.
- Disk used by old images and volumes is not reclaimed from unitdeck; a read-only view of it is
  on the roadmap.
- The setup guide has to be honest about the `docker` group, so nobody adds an account to it
  without knowing what it grants.
