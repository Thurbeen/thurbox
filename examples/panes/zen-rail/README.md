# zen-rail

A thurbox interface mod. It gives the agent pane almost the full width.

## What it draws

- `alt+z` collapses the session list to a rail of 5 columns. Each row of
  the list becomes one row of the rail: a status dot for a session, a `·`
  for a host or repository heading. A bar marks the selected session.
  Press `alt+z` again to get the session list back.
- The rail is the session list in a narrow shape. Its rows, folds and
  scroll position are the list's own, so its keys and clicks stay the
  same: `ctrl+h` focuses it, `j`/`k` move, `enter` opens a session, and a
  click on a dot selects that session.
- `alt+e` opens a peek card over the agent. The card shows another
  session: its status and how long it has had it, its agent, its
  repository, its branch, and its last activity. `j`/`k` show the next
  or previous session. `enter` goes to that session. `esc` closes the card.
- `alt+j` goes to the next session that needs you: blocked, done,
  failed or unreachable. `alt+h` goes back to the session you came from.
- While the rail is open, a session that becomes blocked or done puts
  one line in the message band. The line names the session and the jump
  key.

Nothing changes until you press `alt+z`. The session list keeps its
usual width while the rail is closed.

## Install and remove

```bash
thurbox-cli mod install zen-rail
thurbox-cli mod remove zen-rail
```

Before a release, install from a checkout with
`thurbox-cli mod install ./examples/panes/zen-rail`.

The mod places itself. You do not edit `layout.lua`. If you remove the
mod while the rail is open, the session list gets its usual width back
at the next reload.

## Keys

| Key | Action | Does |
| --- | --- | --- |
| `alt+z` | `zen_rail.toggle` | Opens or closes the rail. |
| `alt+j` | `zen_rail.jump` | Goes to the next session that needs you. |
| `alt+h` | `zen_rail.back` | Goes back to the session you jumped from. |
| `alt+e` | `zen_peek.open` | Opens or closes the peek card. |

All four keys are global, and you can rebind each one. A global key is
taken before the agent's terminal sees it, so the agent's shell loses
these four chords. They avoid the `alt` chords that readline uses most
(`alt+b`, `alt+f`, `alt+d`, `alt+n`, `alt+p`). The action band shows a
`Zen` pill for `alt+z`.

## Capabilities

This mod declares no capability. It runs no program (`run`, `program`),
reads no file (`files`), and does not type into or create a session
(`sessions`). It reads the session list that thurbox publishes to every
pane.

## Files

| File | Installed as | Is |
| --- | --- | --- |
| `rail.lua` | `mods/56_zen_rail.lua` | A decorator of the `sessions` slot: the rail, and the toggle, jump and back keys. |
| `peek.lua` | `mods/57_zen_peek.lua` | A float: the peek card. |
| `zen.lua` | `lib/zen-rail/zen.lua` | Session lookup, the jump and peek order, and the message text. |

The rail asks for its width with `panels.set_cols("sessions", 5, "zen-rail")`.
The shipped `layout.lua` uses that width only while the `zen-rail` mod is
loaded. A `layout.lua` that you edited before that release does not read it.
Then the rail draws inside the usual 25% column.

## Cost

A decorator runs each time the session list draws. While the rail is
closed, the decorator returns the list's tree unchanged. The kernel still
copies that tree to Lua and back once per draw of the list.
