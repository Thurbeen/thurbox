# Task resource

![Task: fleet apply, a TaskConfig and the inbox go in; TaskController runs the session; the session, the status and the worker's answer come out](task.svg)

## What it is for

A Task is one agent session doing one brief on one place. TaskController
makes the workspace, starts the session, sends the brief, delivers the
messages queued for it, records the worker's answer, and releases the
session when you delete the Task.

## When you write one

Write a Task for each piece of work you hand to an agent. Write one with an
empty brief for an interactive session that waits for its user.

## Example

```json
{
  "apiVersion": "fleet/v1alpha1",
  "kind": "Task",
  "metadata": {"name": "design-305"},
  "spec": {
    "harness": "claude-code",
    "host": "local",
    "brief": "Write the controller design.",
    "workspace": ["git+https://github.com/example/app.git#main"],
    "dispatch": true,
    "outputs": {"prUrl": {"type": "string", "required": true}}
  }
}
```

## Spec

You write the spec with `fleet apply`. It is fixed once created, except
`dispatch`, `keepAlive`, `forge` and `subscriptions`. A change to one of them makes a
new generation. `fleet amend` appends to `amendments`; a manifest
cannot change them.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `harness` | string | unless its TaskConfig, the `configRef` one or [`default`](task-config.md#the-default-taskconfig), gives it | The agent harness, such as `claude-code`, passed to the runtime as is. |
| `host` | string | no | The place the session runs on: `<runtime>/<place>`, or `local`, the default runtime's `local` place. Default `local`. |
| `model` | string | no | The model the harness runs. A runtime under `[runtimes]` passes no model to its harness and refuses a Task that has one. |
| `configRef` | `{name}` | no | A [TaskConfig](task-config.md) with execution defaults. |
| `env` | object of strings | no | Environment values. They override inherited ones: the session inherits the environment of the manager that started the runtime's server, not of your login shell ([a session's environment](../configuration.md#a-sessions-environment)). |
| `pauseAfterMs` | integer, at least 1 | no | Pause the session once its agent was idle this long. Overrides the TaskConfig's, including [the default TaskConfig](task-config.md#the-default-taskconfig)'s. Absent with no TaskConfig value: never. See [pausing an idle session](../controllers/task.md#pausing-an-idle-session). |
| `agentTelemetry` | boolean | no | `false`: the agent exports no telemetry of its own, also when Fleet exports. Overrides the TaskConfig's. Absent with no TaskConfig value: on. See [coding agents](../../observability.md#coding-agents). |
| `brief` | string | no | The brief, sent once to the ready session. Empty or absent: an interactive Task, which `fleet amend` refuses. A blank brief is refused. |
| `amendments` | array | no | Additions to the brief, oldest first. Only `fleet amend` appends one. See [Amendments](#amendments). |
| `workspace` | array of URLs | yes | What the session works in. `[]` is the runtime's default directory. See [Workspace](workspace.md). |
| `dispatch` | boolean | no | Nothing spawns while it is `false`, the default. Setting it back to `false` does not stop a session. |
| `keepAlive` | boolean | no | `true`: the session is never paused for idleness, whatever `pauseAfterMs` says. `fleet pause` still pauses it. It may change at any time, through `fleet keep-alive`. Default `false`. See [keeping a session alive](../controllers/task.md#keeping-a-session-alive). |
| `outputs` | object | no | The structured outputs a result must carry, by name: each `{"type": T, "required": bool}`, where T is `string`, `integer`, `number`, `boolean`, `object` or `array`. |
| `forge` | object | no | Overrides of the `[forge]` defaults for the changes this Task's worker declares: `relay.notes`, `relay.checks`, `draft.policy` (a name under `[forge.readyPolicies]`, or `null` for no mark-ready). |
| `subscriptions` | array | no | The Boards whose new events the session hears of, at most 16: each `{"board": B, "filter": {...}, "after": SEQ}`. See [Subscriptions](#subscriptions). |
| `resumeConversation` | string | no | The harness's id of a conversation to start on. The first spawn starts the harness's resume argv on it and sets `status.conversation` to it, so a revive or a resume before the agent's first report names it too. A harness with no resume argv starts a new conversation, and so does a Task whose agent cannot resume it after three revives, before its hooks ever report it. Empty, flag-shaped or NUL is refused, and a CronTask template or a Workflow node may not name one. Immutable. `thurbox-cli migrate` sets it for a 2.x session that ran in the directory its Task runs in. |

`harness`, `host` and `model` may not be empty, contain NUL or start with
`-`. Any other field is refused. The store assigns `uid`, `generation`,
`resourceVersion`, the creation time and the `fleet.dev/release` finalizer.
A manifest with a status, `ownerReferences` or a label that Fleet alone
writes is refused.

### Workspaces

`workspace` is a list of absolute URLs. The runtime of the place makes one
directory per URL before the session starts, and the agent starts in the
first. [Workspace](workspace.md) says who makes it, where it lives, what
happens to it when the Task is deleted, and how to span several
repositories.

## Status

| Field | Writer | Meaning |
| --- | --- | --- |
| `phase` | TaskController | See [Lifecycle](#lifecycle). |
| `conditions` | TaskController | One entry per [condition type](../controllers/task.md#conditions): `status`, `reason`, `message`, `lastTransitionTime`, `observedGeneration`. |
| `observedGeneration` | TaskController | The spec generation it last acted on. |
| `execution` | TaskController | The frozen launch: harness, place, model and the identity of each source, without values. Only for a Task with `configRef`, `env` or [the default TaskConfig](task-config.md#the-default-taskconfig). See [TaskConfig](task-config.md#resolution-and-freezing). |
| `session` | TaskController | `{id, host, key}`: the session's runtime id, place and Fleet's key. See [Session](session.md). |
| `sessionState` | TaskController | What the runtime last proved: `Running`, `Idle`, `Paused`, `Lost` or `Gone`. An Unknown answer keeps the last state. |
| `agentState`, `activity` | TaskController | What the agent does (`working`, `attention`, `idle`, `unknown`) and where that came from: its hooks or a screen rule. See [Session](session.md#agent-state). |
| `conversation` | TaskController | The harness's id of the session's conversation, as its hooks reported it, or `spec.resumeConversation` from the first spawn until they report. A revive, a resume or a restart names it. A fresh restart clears it until the new agent reports its own. |
| `conversationReported` | TaskController | Whether the agent's hooks have reported `conversation`. A conversation from `spec.resumeConversation` that was never reported is given up after three revives fail; a reported one never is. |
| `retiredConversation` | TaskController | The conversation the last fresh restart left. A report that names it does not set `conversation` again. |
| `restartRetired` | TaskController | Whether the last planned restart retired `retiredConversation`. A restart that stopped nothing gives back only that conversation. |
| `workspace` | TaskController | The workspace the runtime made: `key`, `host` and `dirs`, one per URL. See [Workspace](workspace.md). |
| `intents`, `receipts` | TaskController | Each effect's intent, written before it runs, and its outcome, written after. |
| `prompts` | TaskController | Per send key, the digest of the text sent, until the agent's prompt hook proves delivery. |
| `loosePrompts` | TaskController | Per send key in `prompts`, the loose digest of the same text, for a harness profile that names a paste tag. A report of either digest proves delivery. |
| `brief` | TaskController | `{key, generation, recovered}`: the newest brief or amendment the worker received. A result names this generation. |
| `spawnAttempts`, `briefSends`, `materializeAttempts`, `cleanAttempts`, `archiveAttempts`, `releaseAttempts`, `briefProbeFailures`, `revivals`, `reviveAttempts`, `pauses`, `resumes`, `resumeAttempts`, `restarts`, `catchUps`, `catchUp` | TaskController | Counters and keys of bounded retries. Three failures raise `NeedsAttention`. `restarts` counts the restarts planned, and names the next one's key. |
| `idleSince`, `notBefore`, `sessionCheckedAt` | TaskController | When the agent became idle, the earliest next reconcile after a failure (30 s later), and the last session lookup of a Concluded Task (repeated every 5 minutes). |
| `pauseRequestAnswered` | TaskController | The `pauseRequestedAt` it last planned a pause for. A request is acted on once. |
| `restartRequestAnswered` | TaskController | The `restartRequested` it last planned a restart for. A request is acted on once. |
| `deliveries`, `deliveryAttempts` | TaskController | Receipts of delivered inbox entries, and sends and probes per entry in delivery. `otherPromptSeq` is the latest place in the agent's signal file of a report of another prompt when the entry's send was planned. `idleSince` is when TaskController first read the agent idle with the entry typed and unreported. |
| `outbox` | TaskController | `{offset, generation, skipped, lastSkipped, closed, discarding}`: how far the session's event outbox is ingested into the Boards. See [Board](board.md#publishing-from-a-session). |
| `subscriptions` | TaskController | `{notices, cursors}`: the count of notices queued, and per subscription its Board, filter, `boardUid`, cursor (`after`) and the key of its last notice. See [Subscriptions](#subscriptions). |
| `fleetEvents` | TaskController | `{started, pending, phases, declared, result, skipped, lastSkipped}`: the `fleet.task.*` events on Board `fleet`. `started` is set once the record follows the Task. `pending` holds the phase events not appended yet. `phases` counts the phase changes. `declared` counts the declarations with an event. `result` is the generation of the last result with an event. See [Board](board.md#board-fleet). |
| `result` | the worker, `fleet result` | The worker's claim: outcome, generation, summary, artifacts, outputs. See [Worker result](#worker-result). |
| `declared` | the worker, `fleet declare` | Facts the worker declared, each a JSON object with a string `kind`. |
| `forge` | ForgeController | One entry per declared change, and its conditions. See [Following declared changes](#following-declared-changes). |
| `gateway` | GatewayController | The tie to a chat thread, the relay cursor and the posts. See [Talking in a conversation](#talking-in-a-conversation). |
| `inbox` | nobody; typed appends | Messages queued for the session. See [Inbox](#inbox). |
| `answered` | nobody; inbox appends | Per Question id, the entry that answered it. First answer wins. |
| `threads` | nobody; inbox appends, and the store on a status write | Per thread id, the feedback on a declared Artifact and who owes the next word. See [Artifacts and threads](#artifacts-and-threads). |
| `wakeRequestedAt` | nobody; `fleet attach --wake` and `fleet shell --wake` | When a wake last asked for the session. TaskController resumes a paused session for a request made at or after its pause. See [Pausing an idle session](../controllers/task.md#pausing-an-idle-session). |
| `pauseRequestedAt` | nobody; `fleet pause` | When `fleet pause` last asked for a pause. TaskController pauses the session for a request made after the last `Paused` transition and after the last wake. See [Pausing on request](../controllers/task.md#pausing-on-request). |
| `restartRequested` | nobody; `fleet restart` | `{at, fresh}`: when `fleet restart` last asked for a restart, and whether the agent starts on a new conversation. TaskController restarts the session once for a request newer than `restartRequestAnswered`. See [Restarting on request](../controllers/task.md#restarting-on-request). |

## Lifecycle

![Task lifecycle from Pending through Spawning, Spawned, Briefed and Concluded; bounded spawn and send failures lead to Stalled; deletion from any phase enters Releasing and removes the record only after release](../controllers/task.svg)

- `Pending`: nothing spawns until `dispatch` is `true`.
- `Spawning`, `Spawned`: the workspace is made and the session starts on
  the place.
- `Briefed`: the agent's prompt hook proved that the brief arrived.
- `Concluded`: a result for the current generation arrived. The session
  stays, and inbox entries still reach it. An amendment re-opens the Task.
  `fleet send --answers` to it is an amendment there.
- `Stalled`: spawn or brief attempts are exhausted.
- `Releasing`: the Task is deleting. TaskController releases the session,
  cleans the workspace and [archives the Task](#archive). Then the
  finalizer goes.

`NeedsAttention` is a condition, not a phase.
[The Task state machine](../controllers/task.md#task-state-machine) has the
transition rules.

## Archive

Fleet keeps a copy of each Task it deletes, for diagnosis and for
improving workflows. Every deletion path archives the Task: `fleet delete
task`, a CronTask's `historyLimit`, a Workflow's retirement and a
conversation's retirement.

1. TaskController plans `ArchiveTask` under `archiveTask/<n>` after the
   release and the workspace clean, and before the `fleet.dev/release`
   finalizer goes.
2. The manager writes the Task as it is then, with its own Board events,
   to `<data dir>/archive/<yyyy-mm>/<name>.<uid>.json.zst`. `<yyyy-mm>` is
   the UTC month of `metadata.deletionTimestamp`. `<name>` holds at most
   the first 200 bytes of the name, so the file name stays under 255
   bytes. A Task's own events are
   the events whose source is `task/<name>` with the Task's uid, on every
   Board.
3. The finalizer goes after an `Archived` receipt. A failed write is
   retried after each wait, and three failures raise
   `NeedsAttention/ArchiveFailed`, as a failed workspace clean does.

A failed archive holds the deletion: the Task stays in `Releasing` until
a write succeeds. To delete without an archive, set `[archive] enabled =
false` and restart `fleet up`. The manager then reads no Board and writes no file.

The write is idempotent by uid: a file already there is kept, and the
receipt says `already`. The file is zstd-compressed JSON with
`archivedAt`, `task` and `events`. On Unix, files have mode 600 and
directories mode 700. On Windows, they inherit the data directory's ACL.
The archive stays on the manager's machine,
and no telemetry carries its content. The archived Task keeps the agent's
conversation id (`status.conversation`) as a reference to the agent's own
transcript; the archive never copies the transcript.

`[archive] maxAgeDays` in the
[configuration](../configuration.md#the-archive-section) bounds the
archive: each archive write removes the month directories older than it,
on the store's clock. A file can stay up to one month past `maxAgeDays`.
`0` keeps every archive. `[archive] enabled = false` turns the archive off.
`fleet archive list` and `fleet archive get NAME|UID` read it.

## Related kinds

- `spec.configRef` names a [TaskConfig](task-config.md), which names
  [EnvProviders](env-provider.md).
- A Task owns at most one [Session](session.md), from spawn to release, and
  at most one [Workspace](workspace.md).
- `fleet declare --change-request URL` makes the Task follow a
  [ChangeRequest](change-request.md).
- A [Conversation](conversation.md) can create a Task, and ties it to its
  thread.
- A [plugin](plugin-kinds.md) can create and act on Tasks.
- A [CronTask](cron-task.md) creates a Task at each scheduled time. It
  labels the Task `crontask.fleet.dev/name` and `crontask.fleet.dev/uid`.
- A [Workflow](workflow.md) creates a Task for each node. It labels the
  Task `workflow.fleet.dev/name` and `workflow.fleet.dev/uid`. Only the
  creating controller sets these labels, and nobody changes them.

## Worker result

`fleet result` writes `status.result`: `outcome` is `shipped`, `stuck`,
`failed` or `not-applicable`, and `generation` must match
`status.brief.generation`. Optional `summary`, `artifacts` (strings) and
`outputs` carry the answer. The declared outputs are `spec.outputs` plus the
outputs of each amendment at or below that generation. Required outputs must
be present with their declared JSON types; undeclared outputs and top-level
null output values are refused.
Nested object and
array contents have no additional schema validation.

A result is accepted only after a brief receipt exists and before deletion.
A result is refused while an amendment waits to be delivered, unless its
delivery was given up. Repeating the same result is a no-op. Within one
generation, replacing a result is refused. A result for a newer generation
replaces the result for an older one. `shipped` is a worker's claim: Fleet
does not verify a forge artifact.
A result for `status.brief.generation` changes the phase to `Concluded` on
the next reconcile. It does not release the session until the Task is
deleted.

## Amendments

`fleet amend TASK` adds to a Task's brief without a new Task. The worker keeps
its session, its conversation, its worktree, its branch and the changes it
declared. An amendment can give more context, add an ask, add a constraint or
ask the worker a question. `spec.brief` stays exactly as written.

```sh
fleet amend design-305 --text "Also cover the migration notes." \
  --reason "the requester asked for migration notes"
# Task/design-305 amended: amendment 1 appended, generation 1 → 2
fleet amend design-305 --file more.md --output notesUrl=string! --if-generation 2
```

| Option | Meaning |
| --- | --- |
| `--text TEXT` or `--file PATH` | What the amendment adds. `--file -` reads stdin. Empty text is refused. |
| `--reason TEXT` | Why, kept in the amendment. |
| `--output NAME=TYPE[!]` | A new output that a result must carry. A trailing `!` makes it required. A name already declared in `spec.outputs` or an earlier amendment is refused. Repeatable. |
| `--if-generation N` | A precondition: the amend is refused unless the Task is at generation N. Exit code 5, `Task/NAME is at generation M, not N`. |
| `--json` | Prints `{task, amendment, previousGeneration, generation, key, from}`. |

One compare-and-swap write does three things:

1. It appends `{text, reason, outputs, from, at, generation}` to
   `spec.amendments`. `from` is `cli/<user>`, or `plugin/<name>` for a
   plugin's amend.
2. It increments `metadata.generation` to the amendment's `generation`.
3. It queues an inbox entry under `task/<name>/<uid>/amend/<generation>` with
   `amends` set to that generation.

The caller does not need to know a generation. Without `--if-generation`,
the verb retries on a conflict, and two concurrent amends both land in order.
Two identical amendments are both kept. A script that retries uses
`--if-generation`, so that a retry cannot append twice.

An amend is refused for a missing Task, a Stalled Task, a deleting Task and a
full inbox. Nothing would deliver it. A plugin amends a Task through its plan's
`amends[]`, with the same checks and a required `ifGeneration`. See
[Plugin operations](#plugin-operations). An amend is accepted while `WorkerGone`
is True; it waits for the session, as `fleet send` does. Only the store's amend
mutation can queue an entry with `amends`, or append to `spec.amendments`. A
manifest that creates a Task with `amendments` is refused. A Task of a
[Workflow](workflow.md) node that has a result takes no amendment.

The worker's assignment is the brief plus every amendment, in order.
TaskController delivers an amendment as an inbox entry:

- An amendment written before the brief goes out is part of the brief's
  message. The brief is then sent for the newest generation. The amendment's
  entry is recorded without a send.
- An amendment to a briefed worker goes to the same session's agent inbox
  when the session is next ready. Its message names the generation that the worker's
  result must name.
- When a newer amendment is queued behind one that was never sent, the newer
  message carries both. The older entry is recorded without a send.
- Its receipt sets `status.brief` to the entry's key and generation.
- A delivered amendment re-opens a Concluded Task: the phase goes back to
  `Briefed` with `Concluded=False/Amended`. The old result stays until the
  worker records a result for the new generation.

`fleet send` is a conversational message. It changes no contract, leaves no
trace in the spec and does not re-open a Concluded Task. The exception is
`fleet send --answers` to a Concluded Task: the answer starts work, so
`fleet send` appends it as an amendment, as `fleet amend` does. A
[Workflow](workflow.md) node's Task that has a result refuses it. The
amendment's reason is `answers ID`. Its inbox entry carries the `answers`.
The worker's next result names the new generation, and the parent receives
it. A different
deliverable, repository, harness or host, or a brief that is wrong, needs a
new Task.

## Inbox

`fleet send TASK TEXT` queues a message for the Task's session. It appends
one entry to `status.inbox` as `cli/<user>` under the key
`task/<name>/<uid>/send/<n>`, where `n` is the resourceVersion the append
was made against, so a key never repeats for the life of the Task. `--json`
prints the entry as appended.

| Field | Meaning |
| --- | --- |
| `key` | Deterministic and unique across `inbox` and `deliveries`; also the runtime intent key the delivery is journaled under. |
| `from` | `cli/<user>` for `fleet send` and `fleet amend`; `forge/<change>` for a relay, the ChangeRequest's name; `plugin/<name>` for a plugin's append or amend; `board/<board>` for a subscription's notice. |
| `text` | The message. The runtime can put its own header before it. For an amendment, the amendment's text; TaskController composes the delivered message from the spec. |
| `about` | For a relay: the mirror's `uid`, `revision` and `head`. Absent for `fleet send`. |
| `answers` | The declared Question ids this entry answers: `fleet send --answers ID`, or a plugin append's `answers`. Absent when empty. The store refuses an id that names no declared Question. |
| `amends` | For an amendment: the spec generation it created. Absent otherwise. |
| `thread` | For a message on an Artifact: the thread `id`, the `artifact` and its `revision`, the `anchor` when one was given, and the `text` as written. `fleet send --about` and `--thread` set it. Absent otherwise. See [Artifacts and threads](#artifacts-and-threads). |
| `notice` | For an `event-notice`: `board`, `count`, `first`, `last` and `expiredBefore`. See [Subscriptions](#subscriptions). Absent otherwise. |
| `queuedAt` | Unix milliseconds. |

An entry is given up on when TaskController stops sending it, as the
delivery rules below describe. An entry is still to deliver when it is not
given up on.

`status.inbox` has no owner. The store reaches it through typed mutations,
each named by its caller: append (`fleet send`, the Forge controller's
relay write, which also replaces `status.forge`, and TaskController's notice
write, which also replaces `status.subscriptions`), which refuses a key
already in `inbox` or `deliveries`, an `about.revision` not above the
mirror's highest delivered one, an append while more than 20 entries are
still to deliver, and a deleting Task; record-and-remove, TaskController's
status write that also moves one entry's receipt into `deliveries` and the
entry out of `inbox`; and resolve (`fleet send --retry` and `--drop`), which
removes one entry given up on and, for a retry, appends its copy as append
does, except for the delivered-revision check. No manager may replace the list.

TaskController delivers inbox entries as it delivers the brief, oldest first,
one per pass: only to a session observed ready on that pass, under the entry's
key as the runtime intent key, at most 3 sends, then a receipt. The entry
counts as delivered once the agent's prompt hook reports it through
`fleet signal`; a send whose answer was lost is settled by that report, never
repeated. A harness with no prompt hook falls back on the runtime's journal.
An entry that exhausts its sends raises
`NeedsAttention/DeliveryFailed` naming it and stays queued behind nothing: later
entries are still delivered. An entry whose journal stays unreadable for 3 reads,
or whose prompt hook reported another prompt since the send and not this
one, or whose agent stayed idle for 30 s with the entry unreported (a
profile with `authority = "full"` only), raises
`NeedsAttention/DeliveryUnconfirmed` naming it. That entry is never sent
again, stays in `status.inbox`, and holds back no later entry. An entry the
runtime only queued, where the agent does not read it, raises
`NeedsAttention/DeliveryQueued` naming it, with the same outcome. More than
20 entries still to deliver raise
`NeedsAttention/InboxFull`. An entry given up on does not count. Such an entry
can never be delivered, so it can never make room.

A person resolves an entry given up on by its key:

- `fleet send TASK --retry KEY` removes the entry and queues a copy of it
  (the same `from`, `text`, `about` and `answers`) under a new
  `task/<name>/<uid>/send/<n>` key. The copy gets 3 sends of its own. A
  relay's copy is queued even when a newer revision of its change was
  delivered since: the later relay does not repeat what the lost one said.
- `fleet send TASK --drop KEY` removes the entry. Fleet records no receipt
  and never delivers it.

Both refuse a key that is not an entry given up on, and name where it
stands: delivered, still being delivered, or not in the inbox. On its next
pass, TaskController forgets the entry's attempt. When no entry given up on
is left, it clears `NeedsAttention` raised as `DeliveryUnconfirmed`,
`DeliveryFailed` or `DeliveryQueued`. While one is left, that attention names
it. A Concluded Task is due for that pass. A Concluded Task with a
nonempty inbox is due again for delivery, and at rest for a session recheck
every 5 minutes, as the [Task state
machine](../controllers/task.md#transition-rules) describes;
a readable lookup that no longer shows its session is `WorkerGone` and
`NeedsAttention`, never a respawn. A session that is still there without its
window, as after a host reboot, is revived to read its inbox. See [after a host
reboot](../controllers/task.md#after-a-host-reboot). A paused
session, stopped by Fleet or by anyone else, is resumed to read its inbox.
See [pausing an idle session](../controllers/task.md#pausing-an-idle-session). A Stalled or
deleting Task delivers nothing: a deleting Task refuses `fleet send` and
releases its session as before.

## Subscriptions

A Task can subscribe to [Boards](board.md). Its session then gets one
inbox notice per subscription when new events match. The notice gives the
count, the `seq` range and the `fleet event list` command that reads them.
The session reads the events itself.

```sh
fleet event subscribe design-305 --board ci --type 'ci.*'
fleet event unsubscribe design-305 --board ci --type 'ci.*'
```

Each item of `spec.subscriptions` has these fields:

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `board` | string | yes | The Board. It need not exist yet. |
| `filter` | object | no | `type`, `subject`, `source` and `correlation`, as the `fleet event list` flags take them. A value that ends in `*` matches a prefix. Absent: every event. |
| `after` | integer | no | The `seq` of the last event the Task knows of. Absent: the Board's head when TaskController first reads the subscription. |

Two items with the same `board` and `filter` are refused. `fleet event
unsubscribe` removes the item with the same `board` and `filter`, and
TaskController then drops its cursor. A notice already in the inbox is
still delivered. [Board](board.md#subscriptions) has the rules for the
cursors and the notices.

## Following declared changes

The [Forge controller](../controllers/forge.md), a second controller
over the Task, reads the changes a worker declared and relays what is new on
each into the inbox.

| Field or verb | Owner | Meaning |
| --- | --- | --- |
| `spec.forge` | `apply`; mutable like `dispatch` | Optional overrides of the `[forge]` defaults: `relay.notes`, `relay.checks`, `draft.policy` (a name under `[forge.readyPolicies]`, refused at apply when the config does not define it; `null` disables mark-ready). Field-level: absent fields inherit. |
| `status.declared` | `worker`, through `fleet declare` | Facts the worker declared, each a JSON object with a required string `kind`. `fleet declare` also checks an `Artifact` and a `Comment` that names a thread, see [Artifacts and threads](#artifacts-and-threads); it validates nothing else. `--change-request URL` writes `{kind: "ChangeRequest", url, name}` and ensures the named ChangeRequest exists; `--json` writes any object. Accepted after the brief has a receipt and before deletion; a repeated URL is a no-op; it concludes nothing. |
| `status.forge` | ForgeController | One entry per declared change, keyed by ChangeRequest name: its `uid`, `state`, `cursor`, `gaps`, mark-ready record and `notBefore`; plus this controller's conditions. Absent for a Task that declared nothing. |

The Forge controller appends to `status.inbox` as `forge/<change>`, with
`about` set, in the same write that advances the entry's cursor. The
[Forge controller interface](../controllers/forge.md#fields-this-controller-reads-and-owns)
defines every field of `status.declared` and `status.forge`, with an example
of a Task following two changes.

Any Task may declare a change, with or without a `spec.forge` block; the
standing worker policy tells every worker to open its change as a draft, to
declare it, and to end every post on it with
`<!-- fleet:worker <task uid> -->` on its own line, which is how Fleet tells
the worker's words from a person's on the same account and one worker's from
another's. Those three rules are the worker's to keep: a change opened ready
is never marked ready, a change never declared is never followed, and a post
without the mark comes back to its author as feedback. Nothing forge-related
has to be created in advance, and a second Task may declare a change another
Task opened. No new finalizer and no owner reference: a ChangeRequest
outlives the Tasks that follow it, and deleting a Task deletes nothing else.
The [Forge controller interface](../controllers/forge.md#store-port-and-write-ownership)
lists the resulting writers.

## Talking in a conversation

The [Gateway controller](../controllers/gateway.md) ties a Task to a
chat thread and relays the thread into its inbox, as the Forge controller
does for a change. It posts what the Task declares in that thread, and it
opens a thread for a Question. It posts every Task's Drafts, result and
change news in the `gateway.logs` channel, never in a thread. A tied
thread gets one notice when a followed change is first ready for review.
A worker never posts in a chat and holds no platform credential: it
declares, and Fleet relays.

| Field, label or verb | Owner | Meaning |
| --- | --- | --- |
| `fleet declare --json '{"kind":"Question","id":"q1","text":"…"}'` | `worker` | Ask once. Posted in the tied thread, or, on a Task with no tie and no parent, opens a thread in the questions route's channel and ties the Task to it. Never reposted. |
| `fleet declare --json '{"kind":"Comment","id":"c1","text":"…"}'` | `worker` | Say something in the tied thread. Never opens a thread. The `id`, unique for the Task, keeps two identical Comments apart. |
| `fleet declare --json '{"kind":"Draft","id":"d1","title":"…","text":"…"}'` | `worker` | Show a draft for review. Logged in the `gateway.logs` channel, never posted in a thread. |
| `status.gateway` | GatewayController | `conversation`, the verified tie; `cursor`, the Conversation revision relayed through; `seen`, `declared`, `logged`, `result`, `changes`, `ready`, `announced`, `children` and `posted`, what was read, posted or logged; `posts`, the post, log and reaction effects' intents and receipts; `questions`, each posted Question; `gaps`; `reactions`, how each message of the thread is marked; and its conditions. Absent for a Task that never talks. |
| `status.answered` | none; inbox appends carrying `answers` | Per Question id `{key, from, at}`, first writer wins. Another channel showing the same Question reads it and stops waiting. |
| `gateway.fleet.dev/conversation`, `gateway.fleet.dev/conversation-uid` labels | the Conversation's controller, at creation; `apply` refuses both | The Conversation a conversation Task was created for, by name and `uid`. |
| `gateway.fleet.dev/parent`, `gateway.fleet.dev/parent-uid` labels | whoever creates a child and may already append to the parent's inbox (a person, or a plugin whose Task scope covers the parent), at creation only | The parent Task's name and `uid`. A child never talks in a thread; its parent relays its Questions, Comments, Drafts, Artifacts and results into its own inbox, so naming a parent is writing to it. A verified tie wins over them. |
| `gateway.fleet.dev/route` label | whoever creates the Task | The route whose channel a Question from this untied Task opens a thread in, instead of `gateway.questions`. |
| `fleet send TASK --answers ID TEXT` | `cli` | Answer a declared Question from the command line, or as a parent answering a child, recording `status.answered`. On a Concluded Task, the answer is an amendment that re-opens it. |
| `fleet send TASK --retry KEY`, `fleet send TASK --drop KEY` | `cli` | Send an inbox entry given up on again under a new key, or remove it. See [delivery](#inbox). |

Inbox entries from the Gateway come from `gateway/<conversation>` or
`gateway/child/<child>`, under keys the
[interface](../controllers/gateway.md#inbox-entries) defines.
Unknown declaration kinds are ignored, as the Forge controller ignores
them.

## Artifacts and threads

An Artifact is a plan, a design, a doc or a report that a worker shows to
people. A thread is the feedback on one Artifact. Fleet stores both on the
Task, so no feedback depends on the page that showed the Artifact.

```sh
fleet declare design-305 --json '{"kind":"Artifact","id":"design","type":"design","title":"Export pipeline","revision":2,"summary":"r2: writes go through the queue","source":{"path":"design.md","media":"text/markdown"},"renders":[{"renderer":"page","url":"https://example.test/design"}],"questions":["gate-approval-g1"],"addresses":["t-1"]}'
fleet send design-305 --about design --anchor "writes go through the queue" "Why not a direct write?"
fleet send design-305 --thread t-2 "Then say so in the design."
fleet declare design-305 --json '{"kind":"Comment","id":"re-t-2-1","thread":"t-2","text":"Added to section 3.","resolves":true}'
```

| Field or verb | Owner | Meaning |
| --- | --- | --- |
| `fleet declare --json '{"kind":"Artifact",…}'` | `worker` | Show an Artifact. `id`, `title` and `revision`, a whole number from 1, are required. An `id` has no `@` and no white space. `type` is a label without white space: `plan`, `design`, `doc` or `report`. `summary` says what the revision holds or changes. `source` names the content. `renders` lists the views of it as `{renderer, url}`, each with a `url`. `questions` lists the ids of the declared Questions that belong to it. `addresses` lists the threads this revision settles. `fleet declare` checks `id`, `title`, `revision`, `type`, `renders` and `addresses`. Fleet reads `summary` and each render's `url` for the parent, and no other field. |
| A new revision | `worker` | The same `id` declared again with a higher `revision`. `fleet declare` refuses a revision that is not higher than the last one. `status.declared` keeps every revision, and the highest is the current one. |
| `fleet send TASK --about ID[@REVISION] [--anchor QUOTE] TEXT` | `cli` | Comment on an Artifact, or ask its session about it. Opens the thread `t-<n>` on the current revision, or on the revision named. `--anchor` quotes the text the message is about. Refused when no Artifact with that id and revision is declared. |
| `fleet send TASK --thread ID TEXT` | `cli` | Continue a thread. The thread is `open` again. Refused when the Task has no such thread. |
| `fleet declare --json '{"kind":"Comment","thread":"t-1",…}'` | `worker` | Reply in a thread. The Comment is relayed as every Comment is. `"resolves": true` settles the thread. Refused when the Task has no such thread. |
| `status.threads` | none; inbox appends, and the store on a status write | Per thread id `{artifact, revision, anchor, state, messages}`. Each message is `{key, from, at, text, declared}`: the inbox entry that carried it, the text as written, and how many declarations the Task had then. |

The store writes the thread and the inbox entry in one write. The entry's
`text` names the thread, the Artifact, the revision and the anchor before
the message, and ends with the declaration that replies. The thread keeps
the message after the entry is delivered and removed.

A thread has one of three states. The store sets the state from the
declarations made after the thread's last message, on the append and on
every status write:

| State | Meaning |
| --- | --- |
| `open` | The worker owes a reply. No declaration after the last message names the thread. Delivery of the entry does not change the state. |
| `replied` | A Comment after the last message names the thread. The person can answer with `--thread`. |
| `resolved` | A Comment after the last message names the thread with `"resolves": true`, or an Artifact revision after it lists the thread in `addresses`. |

A thread stays on a Concluded Task and on a Task whose session is gone,
in the state it had. A Task holds at most 200 threads, and a thread holds
at most 50 messages. A message is at most 4000 bytes, and so is an anchor.

`fleet send --drop KEY` removes the message of an entry given up on from
its thread. A thread with no message left is `resolved`, and its id is not
used again. `fleet send --retry KEY` keeps the message under the new key.

A Question that belongs to an Artifact is an ordinary Question:
`fleet send --answers ID` answers it. `--about` and `--thread` do not
combine with `--answers`.

A [parent](#talking-in-a-conversation) receives each revision of a
child's Artifact in its inbox: the title, the summary, the URL of each
render and the command that comments on it. The Gateway posts no Artifact
in a thread and logs none in the `gateway.logs` channel.

## Commands

```sh
fleet apply -f task.json             # create, or change dispatch or keepAlive
fleet status task design-305 --json  # phase and conditions
fleet send design-305 "Also update the docs."  # queue a message for the session
fleet send design-305 --about design "Add the cost of option C."  # comment on an Artifact, or ask about it
fleet pause design-305               # pause the session now; a message or attach --wake resumes it
fleet keep-alive design-305          # never pause it for idleness; --off lets it pause again
fleet event subscribe design-305 --type 'ci.*'  # hear of new ci events on Board shared
fleet amend design-305 --text "Also cover the docs." --reason "asked by the requester"  # add to the brief
fleet declare design-305 --change-request https://github.com/OWNER/app/pull/88  # follow the change the worker opened
fleet declare design-305 --json '{"kind": "Note", "text": "docs need a pass"}'   # any fact with a kind
fleet result design-305 --generation 1 --outcome shipped \
  --output prUrl='"https://example.test/pr/1"'
fleet delete task design-305         # release the session, archive the Task, then remove
fleet archive list                   # the deleted Tasks Fleet kept
fleet archive get design-305         # one of them, with its own Board events, as JSON
fleet reconcile                      # run the controller under the lease
```

## Plugin operations

The [Plugin controller](../controllers/plugin.md)
lets a registered plugin do to a Task what a person does, through the same
manager verbs, never through a status write:

| Verb | On a Task | Carried by |
| --- | --- | --- |
| Create | A full Task manifest, exclusive by name; the store labels it `fleet.dev/plugin: <plugin>`, a label `apply` refuses to set | The plan's `creates` |
| Patch | `dispatch` and `forge`; a patch never changes `amendments` or `subscriptions` | The plan's `patches` |
| Amend | `fleet amend` on the Task's behalf: an amendment from `plugin/<name>`, with that verb's checks. `ifGeneration` is required; on any other generation the verb is refused and recorded in `host.verbs`, so a repeated pass appends nothing | The plan's `amends` |
| Send | An inbox entry from `plugin/<name>` under `task/<name>/<uid>/plugin/<plugin>/<key>`, with the inbox's own checks | The plan's `appends` |
| Declare | `fleet declare TASK --change-request URL` on the Task's behalf, with that verb's preconditions | The plan's `declares` |
| Delete | By name and `uid`; the release finalizer then runs as for any deletion | The plan's `deletes` |

`status.result` stays the worker's: no plugin writes it. Under the config's
`tasks = "own"`, every verb but create requires the Task to carry the
plugin's label; `tasks = "any"` lifts that. The field owners above are
unchanged; the inbox gains a third named appender beside `fleet send` and
the Forge controller.
