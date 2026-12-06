# command-palette

One fuzzy search over your sessions, every action in the key registry,
the text in your sessions' terminals, and the themes. It opens as a float
on `ctrl+space`, so it changes nothing on screen until you press the key.

```text
╭ Command palette ─────────────────────────────────────────────────────╮
│ ❯ auth                         > actions  ? keys  @ hosts  # themes  │
│──────────────────────────────────────────────────────────────────────│
│  SESSIONS                            │ ◆ auth-refactor               │
│▌ ◆ auth-refactor          needs you  │ api · feat/auth-refactor      │
│  ACTIONS                             │                               │
│  › Open the session         enter    │ State   blocked               │
│  TRANSCRIPTS                         │ Where   local                 │
│  ≡ rate-limit: “…reuse the auth…”    │ claude · 12m · $1.12          │
│──────────────────────────────────────────────────────────────────────│
│ ↑↓ move  enter run  tab actions  esc close         scope: everything │
╰──────────────────────────────────────────────────────────────────────╯
```

## Install and remove

```bash
thurbox-cli mod install command-palette
thurbox-cli mod remove command-palette
```

The pane places itself: it is a float, so `layout.lua` needs no edit.
`thurbox-cli mod check` passes straight after the install.

## What it draws

- **Empty query**: `RECENT` (the sessions that need you, the selected
  session, what you last ran from the palette, the current theme) and
  `SUGGESTED` (new session, search, settings, help, reload).
- **A query**: `SESSIONS` (name, repository or branch), `ACTIONS` (every
  key and palette command the interface declares) and, from three
  characters, `TRANSCRIPTS` (lines from the content search).
- **`#` first**: the themes, the current one first. Moving the cursor
  shows each theme live without saving it; `enter` keeps and saves it,
  and `esc` puts the old one back.
- **`>` first**: actions only.
- **`?` first**: every key the interface declares, each with all its
  chords, under the mod that declares them. The query matches a key's
  description, action, chord or group, and `enter` runs the action. This
  is the one place that lists every key, the looks' keys included.
- **`@` first**: the sessions, grouped by the place they run on; the
  query matches a session's name or its place.
- **The right column** previews the item under the cursor: a session's
  state, branch, diff, context gauge, what its agent last said, and its
  model, run time and cost when the agent reports them; an action's key and
  owner; a theme's colours; a transcript line.
- **The screen behind** the palette is dimmed, and the palette casts a
  one-cell shadow.

## Keys

| Key | Does |
| --- | --- |
| `ctrl+space` | open or close the palette, from anywhere, the agent pane included |
| `up` / `down` | move; past the last row comes the first again |
| `enter` | run the item: open a session, run an action, keep a theme |
| `tab` | on a session, list its actions (open, rename, pause or start, keep alive, restart, delete) without opening it; `tab` again goes back |
| `esc` | back out of the actions, then close |

`command-palette.keys` opens the palette straight on the keys view. It has
no global chord yet: type `?` in the palette, or run it from `Ctrl+P`.

Every key is declared in the mod, so you can rebind it. In thurbox, open help
(`F1`), select the row, press `enter` and then the new chord. An agent can
write the same thing into `ui.json`'s `bindings`, keyed by action:

```json
{ "bindings": { "command-palette.open": "alt+p" } }
```

`thurbox-cli config validate` checks the file. `Ctrl+P` stays the kernel's
own action palette.

## Capabilities

None. The palette reads the snapshot (`thurbox.sessions`,
`thurbox.registry`, `thurbox.theme`, `thurbox.search`). It writes only
through what every mod has:

- `command("action")` runs the action you picked, through its own mod;
- `command("theme")` previews a theme (`preview = true`) or keeps it;
- `store.want_content` asks the content search for transcript lines, and
  goes back to its earlier value when the palette closes;
- `store["terminal.reveal"]` scrolls a session to the transcript line you
  opened.

It runs no program, reads no file, and cannot type into a session.

A session action you pick from `tab` runs the session list's own action, so
`Delete` asks the same confirmation the list does.
