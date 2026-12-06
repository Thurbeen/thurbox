# modeline-whichkey

Two panes in one mod:

- **A modeline**: one row above the status band and the footer. It shows the
  mode, the selected session's place, repository, branch and uncommitted diff
  counts, how many sessions are in each state, and the agent's context use when
  the agent reports it.
- **A which-key sheet**: a leader chord opens a sheet of next keys at the bottom
  of the screen. The sheet is built from the key registry, so a rebound key and
  another mod's action appear in it. Its first level lists the groups that
  the registry gives each key; a palette command without a key is listed under
  its mod's name. Each group lists its actions. The chord typed so far shows in
  the modeline. Choosing an entry runs the action with
  `command("action", …)` and passes it no arguments.

The kernel footer stays. The modeline adds one row and replaces nothing.

## Install and remove

```bash
thurbox-cli mod install modeline-whichkey
thurbox-cli mod remove modeline-whichkey
```

No `layout.lua` edit is needed: the modeline is a strip, and the sheet is a
float. `thurbox-cli mod check` passes after the install.

## Keys

| Key | Action | What it does |
|---|---|---|
| `alt+space` | `whichkey.open` | Open the sheet; press it again to close it. Global. |

While the sheet is open:

| Key | What it does |
|---|---|
| a letter or digit | Open that group, or run that action |
| `backspace` | Go up one level; at the top, close |
| `esc` | Close |

A click outside the sheet closes it.
Rebind `whichkey.open` in the help overlay (`F1`) like any other key.

Some terminals do not send `alt+space`. On Windows the console can open the
window menu instead. macOS Terminal sends a non-breaking space unless "Use
Option as Meta key" is on. Rebind the leader there.

Each level gives one letter or digit per entry, so a group shows at most 36
actions. An action past that is not in the sheet; the command palette still
lists it.

## Capabilities

None. The mod declares no `run`, `files`, `sessions` or `program` capability:
it reads the snapshot and the key registry, and it writes only through
`command("action", …)`, which runs an action the registry already lists.

## What it does not show

- **No clock.** The snapshot gives no wall-clock time in the local time zone,
  and a mod has no `os` library to read one.
- **No preview while a key is held.** An action runs when its key is chosen.
