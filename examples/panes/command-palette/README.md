# command-palette

One fuzzy search over your sessions, every action in the key registry,
the text in your sessions' terminals, and the themes. It opens as a float
on `alt+k`, so it changes nothing on screen until you press the key.

```text
╭ Command palette ─────────────────────────────────────────────────────╮
│ ❯ auth                                         > actions   # themes  │
│──────────────────────────────────────────────────────────────────────│
│  SESSIONS                            │ ◆ auth-refactor               │
│▌ ◆ auth-refactor          needs you  │ api · feat/auth-refactor      │
│  ACTIONS                             │                               │
│  › Open the session         enter    │ State   blocked               │
│  TRANSCRIPTS                         │ Agent   claude                │
│  ≡ rate-limit: “…reuse the auth…”    │ Where   local                 │
│──────────────────────────────────────────────────────────────────────│
│ down move  enter run  tab actions  esc close       scope: everything │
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
- **`#` first**: the themes. Moving the cursor applies each theme live;
  `enter` keeps it and `esc` puts the old one back.
- **`>` first**: actions only.
- **The right column** previews the item under the cursor: a session's
  state, branch, diff and what its agent last said; an action's key and
  owner; a theme's colours; a transcript line.

## Keys

| Key | Does |
| --- | --- |
| `alt+k` | open or close the palette, from anywhere |
| `up` / `down` | move |
| `enter` | run the item: open a session, run an action, keep a theme |
| `tab` | on a session, list its actions (open, rename, pause or start, keep alive, restart, delete) without opening it; `tab` again goes back |
| `esc` | back out of the actions, then close |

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
`thurbox.registry`, `thurbox.theme`, `thurbox.search`) and writes only
through commands every mod has: `action` (it runs the action you picked,
through its own mod), `theme` and the content search request
(`store.want_content`). It runs no program, reads no file, and cannot type
into a session.

A session action you pick from `tab` runs the session list's own action, so
`Delete` asks the same confirmation the list does.
