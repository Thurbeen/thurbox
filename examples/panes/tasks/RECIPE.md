# tasks

A scratch to-do list pane. The list lasts until thurbox quits.

## What you see

A focusable pane in the `tasks` slot with one row per task and its state:
todo, doing or done. `F5` opens it from anywhere.

## Interface

- Reads: nothing from the snapshot.
- Runs: nothing. It declares no capability.
- Exposes: no setting and no event. The list lives in the pane's own
  memory, so no other mod and no file can read it.
- Keys: `f5` opens the pane (global). `j`/`k` move, `space` cycles the
  state, `n` adds a task and `x` deletes one (press twice), all while
  focused.

## Setup

1. Run `thurbox-cli mod check`.
2. If it reports the `tasks` slot as unplaced, add the line it prints to
   `layout.lua`.

## Integration

This mod provides no topic and accepts none.

## Watch out

The list is lost when thurbox quits. Tell the user before they rely on it.

## Remove

Remove the `tasks` line you added to `layout.lua`, if any.

## Done when

`thurbox-cli mod check` exits 0, and `F5` shows the list.
