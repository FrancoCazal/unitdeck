# Decisions

One note per design decision: the context, what was decided, the alternatives and what it
costs. Each starts with a one-line summary. A decision is proposed until the code that follows
it ships; 0.1 accepted 0001, 0002, 0005 and 0007, and 0.2 accepted 0004, 0006 and 0010.

| Note | Decision |
|---|---|
| [0001](0001-the-systems-openssh.md) | The system's OpenSSH, not an SSH library |
| [0002](0002-systemctl-and-journalctl-not-dbus.md) | systemctl and journalctl, not D-Bus |
| [0003](0003-drop-ins-with-a-diff-first.md) | Changes as drop-ins, with a diff first |
| [0004](0004-every-change-asks-first.md) | Every change asks first; the units that keep you connected ask twice |
| [0005](0005-ratatui-and-one-event-loop.md) | ratatui, and one event loop fed by channels |
| [0006](0006-privilege-without-stored-passwords.md) | Privilege without stored passwords |
| [0007](0007-what-counts-as-failed.md) | What counts as failed: not the units that are only referenced |
| [0008](0008-containers-through-the-docker-cli.md) | Containers through the docker CLI, over the same SSH |
| [0009](0009-docker-access-and-removing-containers.md) | Docker access, and removing a container |
| [0010](0010-the-history-of-actions.md) | The history of actions, in a local text file |
