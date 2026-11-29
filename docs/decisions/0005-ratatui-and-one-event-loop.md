# 0005. ratatui, and one event loop fed by channels

> **TL;DR:** The interface is ratatui on crossterm. One loop takes terminal events, worker events
> and a tick, updates the state, and draws; hosts run in their own tasks and never touch the
> screen.

Accepted · November 2026, with 0.1

## Context

A host can take seconds to answer, or never answer. If drawing waited for it, the whole screen
would freeze with one slow server. And the interface has to work in Windows Terminal as well as
on Linux and macOS.

## Decision

- ratatui for widgets and layout, crossterm as the backend, which supports Windows' console.
- One `tokio::select!` loop over terminal events, a channel of worker events and a 250 ms tick.
  The state changes only there; the frame is drawn when the state changed.
- One task per host owns its transport, its refresh timer and its log streams, and talks to the
  loop only through channels.

## Alternatives considered

- **Cursive.** Higher-level widgets and its own event loop, which fits async workers less well.
- **A thread per host with shared state behind a lock.** Simpler at first; the lock becomes the
  place where a slow host blocks the interface.

## Consequences

- The state can be tested without a terminal: feed it keys and events, check what it would
  draw with ratatui's `TestBackend`.
- Every interaction with a host is asynchronous in the interface, with a visible pending state.
