# starfall

A small space shooter in the browser. No dependencies, no build step.

| File | Owns |
| --- | --- |
| `src/enemies.js` | enemy waves, their movement, what happens when a shot or the ship hits one |
| `src/score.js` | score, lives, combo, game over and the HUD |
| `src/render.js`, `styles.css` | everything that is drawn: background, ship, enemies, shots, effects |
| `src/update.js`, `src/state.js` | the ship, the shots and the shared state |

- Files talk through `state.events`, cleared each frame. An enemy hit pushes
  `{ type: 'kill', x, y, kind }`; the ship being hit pushes `{ type: 'hit', x, y }`.
  Every enemy has `x`, `y`, `r` and `kind`.
- Change only the files your task owns, so parallel work merges cleanly.
- Keep it small: at most about 150 lines a file. Write one or two tests first, run `npm test`, commit.
- `window.game` must keep `state` and `input`.
- Everything stays local: no remote, no push, no pull request.
- How many lives the player has is the owner's choice. Ask, never pick it yourself.
