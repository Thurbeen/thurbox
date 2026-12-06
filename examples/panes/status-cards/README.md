# status-cards

The session column as cards, grouped by what each session needs from you:

- **NEEDS YOU**: blocked, failed or unreachable.
- **WORKING**: working, in the background, or running.
- **READY FOR REVIEW**: done.
- **IDLE**: everything else.

Each card has three lines:

1. The state glyph, the name, and how long the session has been in that state.
2. The host (when it is not local), the repo and the branch, with a gauge of the
   agent's context use when the agent reports it.
3. What the agent says it is doing, with a sparkline of the session's CPU use
   since the pane loaded.

A card moves to its new group as soon as its state changes. Its selection moves
with it. `v` folds every card to one line.

The cards are the first pane in the `sessions` slot, which they put in switch
mode, so they are what the column shows. The session tree stays loaded behind
them. `alt+v`, or the **Cards/Tree** pill in the action band, switches between
the two.

## Install and remove

```bash
thurbox-cli mod install status-cards
thurbox-cli mod remove status-cards
```

The install puts one file in your interface directory,
`mods/05_status-cards.lua`. You do not edit `layout.lua`. The remove takes the
file away, and the column shows the tree again.

## Keys

All keys are declared in the pane, so you can rebind them in settings.

| Key | What it does | Scope |
|---|---|---|
| `j` / `k`, `down` / `up` | next or previous card | cards |
| `g` / `G` | first or last card | cards |
| `enter` | open the session in the agent pane | cards |
| `n` | next session that needs you (blocked, failed, unreachable or done) | cards |
| `v` | cards or compact rows | cards |
| `s` | start a stopped session | cards |
| `p` | pause a running session | cards |
| `a` | keep a session from pausing when idle, or let it pause again | cards |
| `R` | restart a session on its conversation | cards |
| `alt+v` | switch the column between cards and tree | global |

A right click on a card opens the session menu (open, rename, editor, start,
pause, keep alive, restart, delete). A click selects a card, and a double click
opens it. The tree's global keys (`ctrl+d`, `ctrl+e`, `ctrl+o`, `ctrl+j`,
`ctrl+k`, `F9`) still work and act on the card you selected.

## Capabilities

None. The pane declares no `run`, `files`, `sessions` or `program`
capability. It reads the session list and the metrics thurbox already
publishes. It does not act on a session itself: it hands each action to the
session tree, which asks you to confirm a pause, a restart or a delete as it
always does.

## What `mod check` says

The check passes. It prints two warnings, and neither one is an error:

- `05_status-cards.lua` handles `on_click`. The check notes this for every
  pane that is not bundled. The pane also declares `status-cards.select`
  with a `session_id` argument, so a script can select a card without a click.
- `10_sessions.lua` is in a switch slot without a pill of its own. The
  **Cards/Tree** pill and `alt+v` from this pane reach it. The tree file stays
  unchanged, so the check does not see them.
