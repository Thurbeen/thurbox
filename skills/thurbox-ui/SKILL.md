---
name: thurbox-ui
description: Edit the thurbox TUI — add, change or remove a pane of the running interface, which is Lua files in the thurbox interface directory (not the repository the session sits in). Use whenever the user asks to change how thurbox itself looks or behaves on screen — a new pane, mod or panel, a different layout, a keybinding, a status line, colours or theme roles, mouse behaviour, or "add X to the sidebar". Also use for `thurbox-cli mod` work — new, install, sync, check or debug a mod, or a pane that loads but draws nothing.
---

# Editing the thurbox interface

Every pane of thurbox is a Lua file in one directory. thurbox reads that
directory at startup and reloads a file when it is saved. Changing the TUI means
editing Lua there: never Rust, and never the repository this session sits in.

## 1. Find the directory and read its guide

```bash
thurbox-cli mod dir     # the live directory, and the rule that chose it
```

The directory holds `AGENTS.md` and `README.md`. thurbox writes both, and they
match the installed binary. `mod dir` only reports the path. If the directory or
its `AGENTS.md` is missing, thurbox has not set it up yet: run step 2's
`thurbox-cli mod new <name>` first, which creates it. Read `AGENTS.md` before
the first edit: it lists the mistakes that look like success. `README.md` is
the API reference.

## 2. Start from the starter

```bash
thurbox-cli mod new <name>   # mods/90_<name>.lua, which loads and checks clean
```

A pane in a slot the layout already places needs no other edit. A new slot
needs one line in `layout.lua`: `mod check` prints it. Build on `lib/ui.lua`
(`ui.panel`, `ui.list`, `ui.cursor`, `ui.row`), not on raw nodes.

## 3. Give every pane with selectable items the mouse baseline

Do this unasked. Users expect a list, a card or a chip to answer the mouse:

- [ ] **Hover** lights the item under the pointer (`thurbox.hover`), and the
      light differs from the selection bar. `ui.list` does both. A hand-built
      row uses `hover.id(item.id)` and `hover.row_style()` from `lib/hover.lua`.
- [ ] **A click selects**: the node or run carries `id = item.id`, and
      `on_click` selects it.
- [ ] **A double-click opens** (`hit.clicks == 2`), or a click on the item's
      primary target opens it.
- [ ] **The wheel scrolls**: declare `up`/`down` keys, which the wheel arrives
      as, or an `on_scroll`.
- [ ] **Pills and buttons click**: `role = "action:<mod>.<verb>"` on the run.
- [ ] **Each gesture is also an action**: a key or a `commands` entry, so
      keyboard and palette users get the same.

```lua
keys = {
  { key = "down", action = "mine.next", desc = "next" },
  { key = "up", action = "mine.previous", desc = "previous" },
  { key = "enter", action = "mine.open", desc = "open" },
},
on_click = function(hit)
  if not hit.id or ui.cursor("mine", items()):select_by_id(hit.id) == nil then
    return false
  end
  if hit.clicks == 2 then
    open(hit.id)
  end
  return true
end,
```

## 4. Check after every edit

```bash
thurbox-cli mod check
```

It loads the interface as thurbox does. It exits non-zero when a file does not
load and when a pane loads but no layout places it. Do not report an edit as
done without it. Read its warnings too: a pill the band drops, a chord another
mod holds, and a list pane that lacks a piece of the mouse baseline.

## 5. Install, do not copy

A distributed mod is installed, not copied by hand:

```bash
thurbox-cli mod available           # what installs by bare name
thurbox-cli mod install <name|url>  # recorded in mods.toml
thurbox-cli mod sync                # after editing mods.toml
thurbox-cli mod guide [<name>]      # recipes, and topics shared across mods
```

After `install`, `update` or `remove`, read the recipe the output names. Its
sections are Interface, Setup, Integration and Remove. Follow its Setup. A
`topic …: provided by` or `accepted by` line means another installed mod
shares that topic. Read both recipes' Integration sections, then offer the
user the connection; do not make it unasked. Mods never name each other, so
do not hard-code one mod's name into another mod's files.

Never build under the directory, and never write inside an installed mod's
working copy: a dirty tree stops `mod update`.

## Do not break the way back

`layout.lua` and `lib/` are shared by every pane. Never edit a `lib/` file; put
helpers of your own in a module such as `lib/mine.lua`. In `layout.lua`, add
only the line `mod check` prints. A shipped file
is restored from `Ctrl+,` → `]` → `r`. A file you added is turned off with
`space` on its row in that tab. Always tell the user which files you changed.
