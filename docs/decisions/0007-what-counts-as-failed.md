# 0007. What counts as failed

> **TL;DR:** A unit is failed when systemd says it failed, or when its unit file could not be
> loaded. A unit that is only referenced and not installed (`not-found`) is inactive, not
> failed, even though `systemctl` paints it red.

Accepted · November 2026

## Context

unitdeck sorts failed units first and counts them in the header: that is where you look after
a bad night. `systemctl list-units --all` also lists units that other units mention but that are
not installed, with load state `not-found`. A fresh Ubuntu 24.04 host had 22 of them
(`home.mount`, `auditd.service`, `connman.service`...), against one real failure. `systemctl`
highlights them like failures.

## Decision

- **Failed:** `active` is `failed`, or `load` is `error` or `bad-setting` (a broken unit file
  someone has to fix).
- **Changing:** `activating`, `deactivating`, `reloading`, `refreshing`, `maintenance`.
- **Active:** `active`.
- **Inactive:** everything else, `not-found` and `masked` included.

## Alternatives considered

- **Follow `systemctl`'s colors,** red for `not-found`: the one service that crashed ends up
  among 22 rows that need nothing.
- **Hide `not-found` units:** they can be real news (a unit was removed while something still
  wants it), so they stay in the list, at the bottom with the inactive ones.

## Consequences

- The failed count matches `systemctl --failed`, plus broken unit files.
- A unit that is wanted but missing does not stand out; the filter finds it, and its detail
  pane says `load not-found`.
