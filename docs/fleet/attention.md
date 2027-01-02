# Attention

**Attention** is the list of places where a person must act. Each entry is
an *attention item*. The word has the meaning that `NeedsAttention` and
`agentState: attention` already have. The Task's `status.inbox` holds
messages to the agent, and it keeps its name.

Fleet computes the list from the Tasks, ChangeRequests and Grants. Nothing stores
it. Each fact has one owner already, and a stored copy can drift
([ADR-43](../thurbox/architecture.md#adr-43-attention-is-computed-never-stored)).

## Rules

1. Every item belongs to one Task.
2. Every item names where to act: a command or a URL.
3. An item clears when its facts change. Nothing marks an item read.
   Nothing snoozes an item.
4. An item appears only when no agent and no controller will act. A child
   Task's Question and result go to its parent, so they are not items. A
   request for access always goes to a person, also when the Task has a parent.
5. An Unknown observation raises no item and clears no item.
6. Every item has a stable id. A view notifies once per id.
7. Everyone who reads the Fleet sees every item.

## Items

| Item | When | Where to act |
| --- | --- | --- |
| Blocked | The agent waits on a permission or on input (`agentState: attention`). | The Task's terminal, for example in thurbox; `fleet status task TASK` shows its state |
| Question | A declared Question has no answer in `status.answered`, the worker did not [close](resources/task.md#closing-a-question) it, and the Task has no parent. | `fleet send TASK --answers ID`. When the id holds other characters than letters, digits, `.`, `_` and `-`, or starts with `-`: `fleet get task TASK` |
| Outcome | The result's outcome is `stuck` or `failed`, for the delivered brief's generation, and the Task has no parent. | The summary; then `fleet amend TASK`, `fleet restart TASK` or `fleet delete task TASK` |
| Repair | The Task or its forge status has a `NeedsAttention` reason. | The fix for that reason |
| Review | A counted PR is ready (not a draft), not approved, and the worker is not busy. | The PR URL |
| Checks | Checks failed on a counted PR's current head (draft or ready), the failure reached the worker, and the worker is idle. | The PR URL and the failing checks' URLs |
| Merge | A counted PR is approved, its checks are `passed`, it is mergeable, and the worker is not busy. | The PR URL |
| Access | A [Grant](resources/grant.md) of the Task has no answer, and the Task has not ended. | `fleet grant allow GRANT`, with `--secret NAME` for a service that is not `github`; or `fleet grant refuse GRANT` |
| Unlock | An allowed Grant's `Ready` condition is `False`: the place that holds the secret is locked or needs a sign-in, something is not set up, or the broker does not run. The reason `CannotBeUsed` raises no item. | `fleet status grant GRANT` |

Each item has an id:

| Item | Id |
| --- | --- |
| Blocked | `task/TASK/Blocked` |
| Question | `task/TASK/Question/ID` |
| Outcome | `task/TASK/Outcome/GENERATION` |
| Repair | `task/TASK/Repair/Task/REASON` or `task/TASK/Repair/Forge/REASON` |
| Review, Checks, Merge | `task/TASK/Review/CHANGE`, `task/TASK/Checks/CHANGE`, `task/TASK/Merge/CHANGE` |
| Access, Unlock | `task/TASK/Access/GRANT`, `task/TASK/Unlock/GRANT` |

A Task has a parent when its `gateway.fleet.dev/parent` label names a Task
that exists, with the uid in `gateway.fleet.dev/parent-uid`. A child whose
parent is gone raises its Questions and its result as items.

A PR is approved when its `reviewDecision` is `approved`. A forge that
requires no review reports `none`. Then a PR is approved when a review on
the current head approves it and no review on that head requests changes.

`CHANGE` is the name of the ChangeRequest that the Task declared. A new
generation, a new reason or a new change is a new place to act, so it gets a
new id.

### The fix for a reason

| Reason | Where to act |
| --- | --- |
| `DeliveryUnconfirmed`, `DeliveryFailed`, `DeliveryQueued` | `fleet send TASK --retry KEY` or `fleet send TASK --drop KEY`, for the inbox entry that Fleet gave up on |
| `Stalled`, `WorkerGone`, `SessionLost`, `CannotResume`, `BriefNotTaken`, `RestartFailed`, `RestartUnconfirmed` | `fleet restart TASK`, then `fleet status task TASK` |
| Any other reason | `fleet status task TASK` |

The item's summary holds the condition's reason and message.

### A counted PR

A counted PR is a ChangeRequest that the Task declared. Its base branch is
the repository's default branch. The ChangeRequest mirrors both branches in
`status.branches` ([ChangeRequest](resources/change-request.md#status)).

- A PR stacked on another PR does not count.
- When the PR below it merges, the forge moves its base to the default
  branch. Then the PR counts.
- While the adapter reports no branches, Fleet does not know whether the PR
  counts. The PR then raises no item (rule 5).
- A mirror that is not `Watching` raises no item. A `Settled` mirror is
  merged, closed for good, or gone from the forge.

### The worker is busy

The worker is busy when one of these is true for the Task that declared the
PR:

- The agent is `working`.
- An inbox entry is not delivered yet. An entry that Fleet gave up on does
  not count: it raises a Repair item instead.
- A review thread waits on the worker's reply. A thread waits when it is
  unresolved and its newest note does not carry the worker mark
  (`<!-- fleet:worker UID -->`).
  The mark counts only in a note that Fleet's login wrote.

The worker is absent when the Task has no session, or the session is `Lost`
or `Gone`. Fleet then clears `agentState`. An absent worker is not busy and
counts as idle, because it will not act.

An `unknown` agent state makes the worker's state Unknown. An absent
`agentState` on a session that is still there is Unknown too.

### The failure reached the worker

A check failure reached the worker when both are true:

- The Task's forge cursor for the change is at or past the head's `seq`.
- No inbox entry about the change waits for delivery.

## Unknown facts

`fleet_api::attention::attention` returns the items and the *held* id
prefixes. A held prefix names items whose facts are Unknown:

- An Unknown worker state holds Blocked. It also holds each Review, Checks
  and Merge item that depends on the worker's state.
- A declared change with no mirror yet, or a mirror with no `state` or no
  `branches`, holds that change's items.
- A mirror whose `Reachable` condition is not `True` holds that change's
  items. Its facts are from the last poll that worked.
- A `mergeable` value of `null` holds Merge.
- More unresolved threads on the forge (`threads.unresolved`) than in the
  retained notes holds Review and Merge. The mirror keeps only the newest
  100 notes, so the hidden thread can wait on the worker.
- A `NeedsAttention` condition with the status `Unknown` holds the Repair
  items of its source.
- A Grant's `Ready` condition with the status `Unknown` holds Unlock. A Grant
  status that does not parse holds Access and Unlock.
- A Task status that does not parse holds every item of the Task.

A held id ends with `/` when it holds every id below it. Any other held id
holds itself only. A watcher keeps an item whose id is held. A watcher never
raises a held item.

## The command

```sh
fleet attention            # one line per item: id, summary, where to act
fleet attention --json     # one JSON array of items
fleet attention --watch --json --poll-ms 500
```

Each item has `id`, `task`, `kind`, `summary`, `act` and an optional
`since`. `act` holds `commands` and `urls`. `--watch` streams `raised`,
`cleared` and `synced` events by item id. A list reads each object on its
own, so `--watch` reports a read only when the next read gives the same
items. The events are in
[the command line](contracts.md#the-command-line). The command reads the
store and takes no lease.

## Out of scope

- A worker that is idle with no result and no Question ("silent idle").
- Merge conflicts. ForgeController relays a conflict to the worker. A
  conflict that is not addressed is a Fleet bug, not a person's task.
- Workflow-level items. A Workflow's node Tasks are ordinary Tasks here.
- Facts that belong to no Task: no `fleet up` running, a gateway listener
  that is down, Workflow `NeedsAttention/CreateUnknown`.
- Pushing items out: no Board events and no gateway posts.
- Snooze and assignees.
