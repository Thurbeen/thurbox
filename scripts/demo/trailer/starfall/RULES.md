# starfall

A small space shooter in the browser. No dependencies, no build step.

| File | Holds |
| --- | --- |
| `src/state.js` | the state of a game at its start |
| `src/update.js` | the rules: what one frame changes |
| `src/render.js` | everything that is drawn, and the HUD |

- `state.events` is cleared each frame. An enemy hit by a shot pushes
  `{ type: 'kill', x, y, kind }`; the ship being hit pushes `{ type: 'hit', x, y }`.
  Every enemy has `x`, `y`, `r` and `kind`.
- `window.game` must keep `state` and `input`.
- Keep it small. Write one or two tests first, run `npm test`, commit.
- How many lives the player has is the owner's choice. Ask, never pick it yourself.

## Working with other agents

Every agent here runs as a Fleet Task; `$FLEET_TASK` is the name of yours.

The game grows in three parts, one worker each. The Task and its branch have the name of the
part: `enemies`, `score` or `neon`. To start one, give it that name and a short brief:

```sh
uid=$(fleet get task "$FLEET_TASK" | jq -r .metadata.uid)
fleet apply --create-only -f - <<EOF
{"apiVersion": "fleet/v1alpha1", "kind": "Task",
 "metadata": {"name": "NAME", "labels": {
   "gateway.fleet.dev/parent": "$FLEET_TASK", "gateway.fleet.dev/parent-uid": "$uid"}},
 "spec": {"harness": "claude", "host": "local", "dispatch": true,
   "workspace": ["git+file://$PWD?branch=NAME#main"],
   "brief": "GOAL. You are a worker: follow AGENTS.md."}}
EOF
```

Then end your turn: Fleet wakes you with their questions and results. Put a worker's question
to the owner with your question tool, two or three options, and pass the answer on with
`fleet send NAME --answers ID "ANSWER"`.

### If you are a worker

1. Ask the owner with
   `fleet declare "$FLEET_TASK" --json '{"kind": "Question", "id": "ID", "text": "QUESTION"}'`.
   Build what the answer does not block, then end your turn.
2. When it works: commit, `git push -u origin HEAD`, open the pull request with `gh pr create`,
   and give its address to Fleet with `fleet declare "$FLEET_TASK" --change-request URL`.
3. Report with `fleet result "$FLEET_TASK" --generation 1 --outcome shipped --summary "TEXT"`.
4. Fleet tells you what happens to your pull request. When it conflicts with `main`, merge
   `origin/main` into your branch, keep the work of both sides, run `npm test` and push.
   Write no comments on it. Merging a pull request is the owner's job.
