# top

CPU, memory and load as gauges, with the busiest processes, parsed from `top`.

## What you see

A focusable pane in the `top` slot: three gauges (CPU, memory, load) and the
six busiest processes. `F7` opens it from anywhere.

## Interface

- Reads: `store.selected` and `thurbox.sessions` (the selected session),
  and `thurbox.runs`.
- Runs: `top -bn1` (Linux) or `top -l 1` (macOS) on this machine, in the
  selected session's directory, every 2 seconds while the pane draws. It
  declares the `run` capability for that.
- Exposes: no setting and no event.
- Keys: `f7` opens the pane (global). `r` reads `top` again (while focused).

## Setup

1. Run `thurbox-cli mod check`.
2. If it reports the `top` slot as unplaced, add the line it prints to
   `layout.lua`.

## Integration

This mod provides no topic and accepts none.

## Watch out

- The host needs a `top` program whose output the pane can parse. When it
  cannot, the pane says so instead of drawing gauges.
- A session on another machine gets no gauges: thurbox refuses to run a
  mod's program there, and the pane shows the refusal. Do not install `top`
  on a remote host for this mod.
- Another mod may claim `F7`. `mod check` names a clash.

## Remove

Remove the `top` line you added to `layout.lua`, if any.

## Done when

`thurbox-cli mod check` exits 0, and `F7` shows the gauges filled.
