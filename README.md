# thurbox default UI/UX: proposals

What a new user sees after install, and five ways to improve it, ranked by impact.
Pick the ones to build. Each one you pick becomes its own draft PR, with tests and
these visuals in the description.

- **Before** is current `main` (`dbcea3b9`).
- **After** is a prototype on top of `main`, one commit per proposal (P1 to P3). The
  commits are in [`prototype/`](prototype/) as patches (`git am prototype/*.patch`).
- Each capture runs in a fresh sandbox: its own `HOME`, XDG directories, Fleet store and
  tmux socket. No real config and no real sessions. A stand-in `demo-agent` plays the
  coding agent.
- The scripts are in [`capture/`](capture/). For example,
  `capture.sh <repo> first-run.tape out/ --light --cols 80 --rows 24`.
- The dark terminal is Catppuccin Mocha. The light terminal is Tango Light (GNOME
  Terminal's default). The thurbox theme is `Default`, which a new install uses.

## How a first run goes today

![first run, before](img/first-run-before.gif)

What a new user meets, in order:

1. Two empty states disagree. The list says "No sessions yet / Press ctrl+n to create
   one". The center box says "No active sessions / F1 Help" and does not mention creating
   a session.
2. The footer shows Help, Theme, Settings and Quit. "New session" and the command palette
   (`Ctrl+P`) appear nowhere on screen.
3. Chords are written three ways: `ctrl+n`, `^N` and `F1`.
4. `Ctrl+N`, then `Enter`, starts a session in the **thurbox interface folder**. The
   folder thurbox was started in is not offered.
5. The agent list shows `claude` and `claude-code` side by side (one is an alias), and
   does not say which agents are installed.
6. On a light terminal, the `Default` theme draws white text and dark-grey modal boxes.
   Session names, the header and modal text become unreadable.
7. At 80 columns, the footer's left part runs into the pills (`^H/Help · F1`).

## P1: the Default theme follows the terminal (light terminals)

`Default` hard-codes white text, grey secondary text and dark-grey (256-colour 235/236)
modal fills. On a light terminal, the unselected session names, the header tagline and
the modal text disappear.

**Change.** Primary and secondary text use the terminal's own foreground. Modal fills use
the terminal's own background. Unfocused borders use bright black. 5 roles in
`default_palette()`, no new setting.

| | Before | After |
|---|---|---|
| Light: sessions | ![](img/p1-light-sessions-before.png) | ![](img/p1-light-sessions-after.png) |
| Light: help | ![](img/p1-light-help-before.png) | ![](img/p1-light-help-after.png) |
| Dark: help | ![](img/p1-dark-help-before.png) | ![](img/p1-dark-help-after.png) |

**Existing users notice.** On a dark terminal, modals lose their grey fill and draw on the
terminal background, inside their border. The other 35 themes do not change.
**Left for the build.** Text on accent chips (modal titles, the `Agent` badge) is still
low-contrast on some light palettes. The PR will check it against more than one light
terminal.

## P2: a welcome card and a "New" pill

The empty center shows one card with the three keys that matter: start a session, run any
command, see every key. Each chord comes from the keybinding registry, so a rebind shows
up in the card. The list's empty state says `^N new session`, in the same chord style as
the footer. The footer gains **New · ^N**. **Commands · ^P** takes Theme's place.

| | Before | After |
|---|---|---|
| 120×32 | ![](img/p2-first-run-before.png) | ![](img/p2-first-run-after.png) |
| 80×24 | ![](img/p2-80col-before.png) | ![](img/p2-80col-after.png) |

**Existing users notice.** The footer shows `New · ^N` and `Commands · ^P` instead of
`Theme · F4`. `F4` and `Ctrl+Y` still open the theme picker, and help and the palette
list it. No key changes.
**Left for the build.** The card's border shows through beside a modal. The
same thing happens on `main` with the smaller box.

## P3: offer the folder thurbox started in

When thurbox starts inside a git repository, the repo picker lists that repository first
as "acme-api — the folder you started thurbox in". The cursor starts on it, so
`Ctrl+N`, `Enter` starts the session in the user's project, not in the interface folder.

| | Before | After |
|---|---|---|
| Repos | ![](img/p3-repos-before.png) | ![](img/p3-repos-after.png) |
| Name | ![](img/p3-name-before.png) | ![](img/p3-name-after.png) |

**Existing users notice.** An extra first row when they start thurbox in a repository
that is not bookmarked yet. Nothing is saved until a session uses it.

![first run, after P1 to P3](img/first-run-after.gif)

## P4: the agent picker lists each agent once, installed first (not prototyped)

![agents, before](img/p4-agents-before.png)

`fleet version --json` lists aliases as names (`claude`, `claude-code`), and thurbox shows
the list as it comes. **Proposal.** Fleet reports each harness with its aliases and
whether its program is on `PATH`. The picker shows one row per harness, installed ones
first, and marks the others "not installed". This touches Fleet's output contract, so it
is a Fleet change plus a thurbox change.

## P5: plain session rows and pane titles (not prototyped)

![rows, before](img/p5-rows-before.png)

Each row ends with "agent running · no status reported". The pane title repeats the name
and adds the harness program path: `fix login bug (/tmp/…/bin/demo-agent) [Running]`.
**Proposal.** The row shows the status glyph and a short state ("running"). It drops
"no status reported", which is Fleet's internal wording. The pane title is
`fix login bug · claude · running`.

## Out of scope, noted

- The dev build shows an `INFO interface from ui · set THURBOX_UI_DIR…` notice. It is
  dev-only (`cfg!(dev_build)`). Release builds never show it.
- Typing `?` does nothing. Help is on `F1`/`Ctrl+G`. With a terminal focused, `?` belongs
  to the agent, so binding it would help only when the list has focus. Not proposed.
