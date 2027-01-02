# Task controller

![TaskController: a Task, the runtime port and the agent's signals go in; a pure plan comes back; runtime effects and the Task status come out](task-flow.svg)

A Task runs one agent session for one brief. Its controller decides the next
step from stored Task state and explicit observations. The manager performs
that decision through the store and runtime ports.

| Read | Answers |
| --- | --- |
| [Task](../resources/task.md) | What do I apply, inspect and report as a worker? |
| [Session](../resources/session.md) | What is the agent a Task runs, and what does `sessionState` say about it? |
| [TaskConfig](../resources/task-config.md) | How do reusable defaults and frozen launches work? |
| [EnvProvider](../resources/env-provider.md) | How do stored/file/command environment sources work? |
| [Native config](../configuration.md#native-fleet-configuration-configtoml) | How do I configure the store, runtime and model variables? |
| [State machine](#task-state-machine) | Which transitions, retries and recovery paths are possible? |
| [Interface](#task-controller-interface) | What are the inputs, outputs, ports and write ordering? |
| [Overall architecture](../architecture.md) | Where does this controller fit in Fleet? |

## One run

1. A person applies a Task. `dispatch: false` keeps it Pending.
2. A caller runs `fleet reconcile`. For a dispatched Task on a reachable place,
   the controller plans a spawn under a deterministic session key.
3. The manager persists the intent, runs the effect and persists its receipt.
   Later passes recover ambiguous effects by their keys.
4. A ready session receives its brief in its agent's own inbox. It counts
   as delivered once the agent's prompt hook reports it through
   `fleet signal`; a lost answer waits for that report and is never sent
   again ([proven delivery](#proven-delivery)). Messages
   queued with `fleet send` follow the same way, oldest first, one per pass,
   each under its own key. A working turn receives them too.
5. The worker reports through `fleet result`. The controller concludes the
   Task, retaining the session until deletion; messages sent afterwards are
   still delivered.
6. With `pauseAfterMs` set, the controller pauses an idle session through
   the runtime. `fleet pause` pauses it at once, with or without
   `pauseAfterMs`. The next inbox entry, or `fleet attach --wake`, resumes it. See
   [pausing an idle session](#pausing-an-idle-session) and
   [pausing on request](#pausing-on-request). `fleet keep-alive` exempts a
   session from the idle pause; see
   [keeping a session alive](#keeping-a-session-alive).
7. Deletion enters Releasing. The finalizer holds the record until the
   recorded session is released, once proven at rest or gone. The wait for
   rest has a bound: see [releasing a session](#releasing-a-session).

`fleet reconcile` is a bounded command. It repeats passes while changes are
made, then exits at a fixed point or `--max-passes`. It does not sleep until a
retry deadline or run a background watch; the caller invokes it again.
`fleet up` is the resident alternative: it retains the manager lease and
periodically invokes bounded sweeps for all due Tasks, independently of agent
activity, and creates no Task of its own. See
[bootstrap and recovery](../configuration.md).

A starting Task does not wait for a sweep per step. A starting Task is a
dispatched Task that is not briefed yet. A Task with no brief stops starting
once its session runs. Each pass reconciles the starting Tasks first. Between
two Tasks of a pass, at most every 250 ms, the manager lists the Tasks again
and reconciles each starting Task that is new or has a new generation. The manager reconciles a
starting Task again after each step that moves it, up to 16 steps in a row.
A starting Task that waits for its agent keeps the length of its signal file.
The manager reconciles it again when that length changes: between two other
Tasks of the pass, or during the wait for the next sweep. The start of a Task
thus follows its agent, not the number of Tasks that run.

`NeedsAttention` is a condition, not a phase: delivery reads and releases can
recover while attention is raised. See the [state machine](#task-state-machine)
for the distinction between bounded sends and continuing recovery attempts.

## Implementation and evidence

| Responsibility | Source | Tests |
| --- | --- | --- |
| Pure decisions and requested probes | [TaskController](../../../crates/fleet-controllers/src/task.rs) | [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs) |
| Resource and effect types | [Task types](../../../crates/fleet-api/src/task.rs), [plans](../../../crates/fleet-api/src/plan.rs) | [CLI lifecycle](../../../crates/fleet-cli/tests/e2e_task_lifecycle.rs) |
| Lease, status, intent and receipt ordering | [Manager](../../../crates/fleet-manager/src/lib.rs) | [Store contract](../../../crates/fleet-store/tests/store_contract.rs), [CLI lifecycle](../../../crates/fleet-cli/tests/e2e_task_lifecycle.rs) |
| Session definition and observed state | [Session](../../../crates/fleet-api/src/session.rs), [TaskController](../../../crates/fleet-controllers/src/task.rs) | [Session unit tests](../../../crates/fleet-api/src/session.rs), [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs), [CLI lifecycle](../../../crates/fleet-cli/tests/e2e_task_lifecycle.rs) |
| Session identity and the runtime protocol | [Exec runtime](../../../crates/fleet-runtime/src/exec.rs) | [Exec runtime E2E](../../../crates/fleet-cli/tests/e2e_runtime_exec.rs) |
| Workspace trust before the brief | [Runtime port](../../../crates/fleet-api/src/runtime.rs), [Exec runtime](../../../crates/fleet-runtime/src/exec.rs), [harness profiles](../../../crates/fleet-api/src/harness.rs) | [Workspace trust E2E](../../../crates/fleet-cli/tests/e2e_workspace_trust.rs), [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs) |
| Pausing an idle session and resuming it | [TaskController](../../../crates/fleet-controllers/src/task.rs), [runtime port](../../../crates/fleet-api/src/runtime.rs), [Fake runtime](../../../crates/fleet-runtime/src/fake.rs) | [Pause E2E](../../../crates/fleet-cli/tests/e2e_task_pause.rs), [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs) |
| Restarting a session on request | [TaskController](../../../crates/fleet-controllers/src/task.rs), [runtime port](../../../crates/fleet-api/src/runtime.rs), [Exec runtime](../../../crates/fleet-runtime/src/exec.rs), [Fake runtime](../../../crates/fleet-runtime/src/fake.rs) | [Restart E2E](../../../crates/fleet-cli/tests/e2e_task_restart.rs), [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs) |
| Inbox: `fleet send`, typed mutations and delivery | [Inbox types](../../../crates/fleet-api/src/inbox.rs), [verbs](../../../crates/fleet-manager/src/verbs.rs), [store](../../../crates/fleet-store/src/lib.rs) | [Inbox E2E](../../../crates/fleet-cli/tests/e2e_inbox.rs), [Store contract](../../../crates/fleet-store/tests/store_contract.rs), [Controller transitions](../../../crates/fleet-controllers/tests/task_controller.rs) |
| Artifacts and threads: the `Artifact` declaration, `fleet send --about` and `--thread`, `status.threads` | See [Artifacts and threads](../artifact.md#where-the-code-is) | [Artifact E2E](../../../crates/fleet-cli/tests/e2e_artifact.rs) |

The lifecycle E2E suite drives the built CLI from apply to result and release,
including crashes, failed attempts and Unknown observations. The exec runtime
E2E suite drives `runtime-mux` and a reference script: start and release,
signals, a revive on the reported conversation, and brief delivery.

## Task state machine

`status.phase` records execution progress. Conditions describe facts and
problems within that phase; an effect intent or a worker's result is not
proof of an external artifact landing. The
[controller interface](#task-controller-interface) defines the probes and effects used here.

![Task lifecycle from Pending through Spawning, Spawned, Briefed and Concluded; bounded spawn and send failures lead to Stalled; deletion from any phase enters Releasing and removes the record only after release](task.svg)

### Transition rules

The manager only reconciles Tasks whose `notBefore` is absent or due. It
reconciles a Concluded Task only in these cases:

- Its inbox is nonempty, or it is owed a catch-up note.
- It is being deleted.
- Its session recheck is due: `status.sessionCheckedAt` is absent or 5
  minutes old.
- Its session may be paused: see
  [pausing an idle session](#pausing-an-idle-session). The manager then
  reconciles it on every sweep, so that its activity is watched.
- `fleet pause` asked for a pause that is not answered yet, and its
  session may be paused: see [pausing on request](#pausing-on-request).
  The manager then reconciles it on every sweep until the pause.
- A `fleet pause --if-idle` request, or a pause request that a later pause,
  resume or wake overtook, is not answered yet. One pass answers it, also when
  the session cannot be paused.
- It is paused and dispatched, and a `--wake` of `fleet attach` or
  `fleet shell` asked for it at or after the pause
  (`status.wakeRequestedAt`). The manager then reconciles it on every sweep
  until it resumes.

Deletion takes precedence over normal progress, including Stalled and
Concluded. With no deletion, Stalled is terminal. Concluded is terminal
until a delivered amendment re-opens it. A Concluded Task is due again for
delivery and for the session recheck only.
A recorded worker result for `status.brief.generation` concludes an active
Task before its ordinary phase logic runs. A result for an older generation
concludes nothing.

| Current phase | Observation or input | Next phase | Decision |
| --- | --- | --- | --- |
| Pending | `dispatch: false` | Pending | Set `Spawned=False/AwaitingDispatch`; do not spawn. |
| Pending | Dispatched; host false, Unknown or unanswered | Pending | Report host condition; do not spawn. |
| Pending | Dispatched; host reachable; a non-empty URL list and `status.workspace` is empty; no workspace call in flight | Pending | Increment materialize attempt; set `WorkspaceReady=Unknown/Materializing`; persist the intent and plan `Materialize`, the runtime's `workspace` call, under the workspace key. |
| Pending | Known `Materialized` receipt, or a missing/Unknown receipt and the same call again answers it made the workspace | Spawning | Record `status.workspace`; set `WorkspaceReady=True` (`Materialized` or `Adopted`); plan Spawn with the workspace as `ready`. |
| Pending | Known failure, or a missing/Unknown receipt and the same call again answers it made nothing; attempts below 3 | Pending | Set `WorkspaceReady=False/MaterializeRetry`; wait, then call again under the next key. |
| Pending | Known `Unsupported` receipt: the runtime does not handle a URL | Pending | Give the attempt back; set `WorkspaceReady=False` and raise NeedsAttention, both `WorkspaceUnsupported`; wait, then call again. Nothing spawns. |
| Pending | Same failure with 3 materialize attempts spent | Stalled | Set `WorkspaceReady=False/MaterializeFailed`; raise `Stalled/MaterializeAttemptsExhausted` and NeedsAttention. |
| Pending | Missing/Unknown receipt; the call again is Unknown too | Pending | Set `WorkspaceReady=Unknown/WorkspaceUnreadable`; spend no attempt. |
| Pending | Dispatched; host reachable | Spawning | Increment spawn attempt. On the first attempt, when `status.conversation` is empty, set it from `spec.resumeConversation`. Persist spawn intent and plan Spawn on `status.conversation`: the runtime starts the harness's resume argv when it names one. |
| Spawning | Known Spawned receipt | Spawned | Record returned SessionRef. |
| Spawning | Missing/Unknown receipt; session key found | Spawned | Adopt the session and recover its receipt. |
| Spawning | Known failure, or ambiguous outcome with key proven absent; attempts below 3 | Pending | Schedule a wait before another spawn. |
| Spawning | Known `TrustUnmapped` receipt | Pending | Give the attempt back; set `Spawned=False` and NeedsAttention, both `TrustUnmapped`; schedule a wait, then spawn again under the same key. |
| Spawning | Same failure with 3 spawn attempts spent | Stalled | Raise `Stalled/SpawnAttemptsExhausted` and NeedsAttention. |
| Spawning | Missing/Unknown receipt; session list unreadable | Spawning | Report Unknown; never infer absence or respawn blindly. |
| Spawned | Readable lookup lacks the recorded session identity | Spawned | Raise WorkerGone and NeedsAttention; do not send. |
| Spawned | `spec.brief` is empty: an interactive Task | Spawned | Set `Briefed=False/Interactive`; send nothing, deliver the inbox, and wait for the user. The Task stays Spawned. Its session is paused and resumed as a Briefed Task's is: see [pausing an idle session](#pausing-an-idle-session). |
| Spawned | Known Queued receipt for the brief | Spawned | Set `Briefed=False/BriefUndelivered` and raise `NeedsAttention/BriefUndelivered` with the runtime's note. Never send the brief again, and deliver no inbox entry. |
| Spawned | Known Delivered receipt, and the agent's prompt hook reported the brief (or its harness has none); or, with the answer lost, the hook reported it, or for a harness with no prompt hook the journal proves it | Briefed | Record the brief key and the generation of the brief intent; a recovered delivery becomes a receipt. |
| Spawned | The brief was sent, or may have been, and the agent's prompt hook has not reported it, or its report cannot be read | Spawned | Set `Briefed=Unknown/AwaitingPrompt`. Never send it again; read the hook's report on the next pass. When the agent stays idle, plan `Submit` and then raise `NeedsAttention/BriefNotTaken`: see [a brief the agent did not take](#a-brief-the-agent-did-not-take). |
| Spawned | Workspace trust Known untrusted | Spawned | Set `WorkspaceTrusted=False` with the gap as reason, raise `NeedsAttention/WorkspaceUntrusted`, wait, then probe again. Do not send. |
| Spawned and interactive, Spawned with the brief sent, Briefed or Concluded | Workspace trust Known untrusted | unchanged | Set the same condition and raise the same attention. Deliver nothing; set `MessageHeld=True/DialogOpen` while an inbox entry or a catch-up note waits. Probe again on the next pass, without a wait. A Trusted answer, or a screen that shows the agent at work or idle, clears the attention, and the entry is delivered. In Briefed and Concluded, Fleet asks for trust only until the hooks of an agent with full [authority](#harness-profiles) report, or while `WorkspaceTrusted` is False. At rest, a Concluded Task is not asked. |
| Spawned | Workspace trust Unknown | Spawned | Set `WorkspaceTrusted=Unknown/TrustUnknown`. After one minute of Unknown, add to the message that the harness has made no hook report yet, that the Task's terminal shows its screen and that `fleet doctor` checks its integration, and raise `NeedsAttention/BriefHeld` with that message. Do not send. Probe again on the next pass, without a wait. |
| Spawned | Workspace trust unanswered | Spawned | Do not send. Change nothing. |
| Spawned | No brief intent yet, or delivery proven absent; workspace trusted; fresh readiness true; fewer than 3 sends spent | Spawned | Set `WorkspaceTrusted=True/Trusted` and clear its attention. Persist brief intent and plan Brief, with the brief and every amendment so far as one message, for the current generation. A later pass consumes its receipt. |
| Spawned | Session not ready or readiness Unknown | Spawned | Do not send, including on a retry. Receipt recovery may still proceed. After one minute of `Briefed=Unknown/ReadyUnknown`, add the same hook-report hint, and raise the same attention, as for `TrustUnknown`. |
| Spawned | Delivery unreadable after an ambiguous send | Spawned | Wait, then probe again; after 3 unreadable probes raise NeedsAttention. |
| Spawned | Another send would exceed the 3-send bound | Stalled | Raise `Stalled/BriefAttemptsExhausted` and NeedsAttention. |
| Briefed | No result for `status.brief.generation`; recorded session present or lookup unreadable | Briefed | Wait for result; Unknown does not mean WorkerGone. |
| Briefed | No result for `status.brief.generation`; readable lookup lacks recorded identity | Briefed | Raise WorkerGone and NeedsAttention; never abandon or respawn. |
| Spawned, Briefed, or Concluded with a delivery due | Session lost: the runtime holds the session, but its agent's window is gone | unchanged | Set `SessionLost=True/WindowGone`. Send nothing. With `dispatch: true`, persist a revive intent and plan `Revive` under `revive/<n>`. A held Task is not revived. |
| Spawned, Briefed, or Concluded with a delivery due | Still lost after a revive | unchanged | Wait 30 seconds from the last revive, then revive again. After three revives have left the session lost, each further revive raises `NeedsAttention/ReviveFailed`. When each of those three started the agent (a Known `Revived` receipt) and its window still went away, its agent cannot resume it: set `SessionLost=True/CannotResume` and `NeedsAttention/CannotResume`, and revive no more until the window is seen again. `fleet attach` then exits 3 and opens no view. When the conversation is `spec.resumeConversation` and the agent's hooks never reported it, raise `NeedsAttention/CannotResume`, retire the conversation, and revive on a new one instead. As after a fresh restart, set `Restarted=True/Fresh`, and a Task with a brief is owed a catch-up note under `rebrief/<n>`. |
| Spawned, Briefed, or Concluded with a delivery due | Not lost while `SessionLost` is True | unchanged | Set `SessionLost=False/Revived`. Keep the revive count while the last revive is less than 30 seconds old. When the brief has a receipt and the Task has not concluded, owe a catch-up note under `catchup/<n>`; a Concluded Task is resumed plainly. In Spawned, the brief protocol continues. |
| Briefed or Concluded | A catch-up note is owed | unchanged | Send the note as an inbox entry is sent, before any inbox entry. In Briefed, the note repeats the brief, the amendments the worker has, and their generation. The note of a fresh restart repeats them in Concluded too, and lists the declared Questions that have no answer. |
| Briefed, interactive Spawned, or Concluded and watched | A pause setting and `keepAlive` not `true`; a harness with a resume argv and a reported conversation; the agent's hooks report Idle without a break for `pauseAfterMs`; the session observed running and not known lost; nothing to deliver or in flight | unchanged | Persist a pause intent and plan `Pause` under `pause/<n>`. See [pausing an idle session](#pausing-an-idle-session). |
| Briefed, interactive Spawned, or Concluded and watched | A pending `pauseRequestedAt`; a harness with a resume argv and a reported conversation; the session observed running and not known lost; nothing to deliver or in flight; with `pauseOnlyIfIdle`, also an empty inbox and an agent that is [Known Idle](#pausing-only-an-idle-agent) | unchanged | Record the request in `pauseRequestAnswered`, persist a pause intent and plan `Pause` under `pause/<n>`. See [pausing on request](#pausing-on-request). |
| Any | A pending `pauseRequestedAt` with `pauseOnlyIfIdle` that plans no pause in this pass, or an unanswered one that a later `Paused` transition or wake overtook | unchanged | Record the request in `pauseRequestAnswered`. Plan no pause for it. |
| Spawned, Briefed, or Concluded and watched | A pending `restartRequested`; `dispatch: true`; the session not known gone or lost; nothing else planned in the pass | unchanged | Record the request in `restartRequestAnswered` and persist a restart intent. Plan `Restart` under `restart/<n>`, on `status.conversation`, or for `fresh` on no conversation: move `status.conversation` to `retiredConversation`. Idle time, the inbox and a pause do not hold it back. In Spawned with a brief, a request without `fresh` waits while it is unknown whether the agent took the brief. See [restarting on request](#restarting-on-request). |
| Spawned with a brief | Known Restarted receipt | Spawned | Set `Restarted=True/Fresh`. Forget the brief's send, and send the brief to the new agent when it is ready. |
| Spawned with a brief, restarted on its kept conversation | Known Restarted receipt | Spawned | Set `Restarted=True/Resumed`. When the brief is known not taken, forget its send and send it again. When that is unknown, raise `NeedsAttention/BriefUnconfirmed` and send nothing. |
| Briefed, interactive Spawned, or Concluded | Known Restarted receipt | unchanged | Set `Restarted=True/Resumed`, or `Restarted=True/Fresh` and, when the Task has a brief, owe a catch-up note under `rebrief/<n>`. |
| Spawned, Briefed, or Concluded | Known RestartUnsupported or Failed restart receipt | unchanged | Set `Restarted=False/Unsupported` or `Restarted=False/RestartFailed`. A request is not tried again. |
| Spawned, Briefed, or Concluded | Missing/Unknown restart receipt | unchanged | Set `Restarted=Unknown/RestartUnconfirmed`. A request is not tried again. |
| Briefed, interactive Spawned, or Concluded | Known Paused receipt, or a missing/Unknown receipt with the session observed stopped | unchanged | Set `Paused=True/Requested` for a pending `pauseRequestedAt`, else `Paused=True/Idle`. Raise no WorkerGone, SessionLost or revive. |
| Briefed, interactive Spawned, or Concluded | Failed pause receipt, or a missing/Unknown receipt with the session observed running | unchanged | Set `Paused=False/PauseFailed`. The idle time starts again. A request is not tried again. |
| Briefed, interactive Spawned, or Concluded with a delivery due or watched | Session observed stopped and Fleet did not stop it | unchanged | Set `Paused=True/External`. |
| Briefed, interactive Spawned, or Concluded | Paused; an inbox entry to deliver, or `wakeRequestedAt` at or after the `Paused=True` transition; `dispatch: true` | unchanged | Persist a resume intent and plan `Resume` under `resume/<n>`. Send nothing. |
| Briefed, interactive Spawned, or Concluded | Known Resumed receipt, a missing/Unknown receipt with the session observed running, or a paused session observed running | unchanged | Set `Paused=False/Resumed`. Send nothing of Fleet's own: the agent continues its conversation, and only the inbox is delivered. |
| Briefed, interactive Spawned, or Concluded | Failed resume receipt, or a missing/Unknown receipt with the session observed stopped | unchanged | Wait 30 seconds from the last resume, then resume again. After three resumes have left the session stopped, each further resume also raises `NeedsAttention/ResumeFailed`. |
| Active phase | Accepted worker result for `status.brief.generation` is stored | Concluded | Set `Concluded=True/ResultRecorded`; keep the session. |
| Spawned, Briefed or Concluded | Oldest inbox entry has no receipt; session ready; nothing else sent this pass | unchanged | Persist the entry's intent and plan `Brief` under its key; one entry per pass. In Spawned the brief goes first: nothing is delivered before the brief was sent, while a brief send is unconfirmed, or while the agent's prompt hook has not reported the brief. |
| Spawned, Briefed or Concluded | Oldest inbox entry; session not ready or Unknown | unchanged | Do not send. Receipt recovery through `BriefDelivered` may still proceed. |
| Spawned, Briefed or Concluded | Known Delivered receipt and the agent's prompt hook reported the entry (or its harness has none); or, with the answer lost, the hook reported it, or for a harness with no prompt hook the journal proves it | unchanged | Record the receipt in `status.deliveries` with the runtime's route, and remove the entry, in one write; its intent, receipt and attempt records go with it. Until the hook reports it, the entry waits and is never sent again. Later entries wait behind it. |
| Spawned, Briefed or Concluded | Known Delivered receipt for an entry or a catch-up note; the agent's prompt hook has reported a new prompt since the send was planned, and not this one | unchanged | Raise `NeedsAttention/DeliveryUnconfirmed` naming it. It stays, marked failed, and is never sent again. Later entries are still delivered. |
| Spawned, Briefed or Concluded | Known Queued receipt for an entry or a catch-up note | unchanged | Mark it failed and raise `NeedsAttention/DeliveryQueued` with the runtime's note. Never send it again. The entry stays in `status.inbox`, and later entries are still delivered. |
| Spawned, Briefed or Concluded | Oldest entry is an amendment at or below `status.brief.generation`, or one never sent with a newer amendment queued behind it | unchanged | Record its receipt without a send. The worker has it already, or the newer message carries it. |
| Spawned, Briefed or Concluded | Oldest entry is a child's Question that `status.gateway.children.<child>.answered` names | unchanged | Record its receipt without a send. The Question has its answer. |
| Briefed | Amendment entry delivered | Briefed | Set `status.brief` to the entry's key and generation. |
| Concluded | Amendment entry delivered | Briefed | Set `status.brief` to the entry's key and generation, and `Concluded=False/Amended`. Keep the old result. |
| Spawned, Briefed or Concluded | Known Held receipt for an entry or a catch-up note: the agent shows a dialog | unchanged | Set `MessageHeld=True/DialogOpen`. Forget the intent and the receipt, and give back the send. Look again after 5 seconds. The entry stays in `status.inbox`, and later entries wait behind it. The next answer that is not Held sets `MessageHeld=False/NothingHeld`. |
| Spawned | Known Held receipt for the brief | Spawned | The same, with `Briefed=False/DialogOpen` in place of `MessageHeld`. |
| Spawned, Briefed or Concluded | Entry send refused (Known failure) | unchanged | Wait, then send again under the same key to a session observed ready; at most 3 sends. |
| Spawned, Briefed or Concluded | Entry delivery unreadable after an ambiguous send | unchanged | Wait, then read the journal again. After 3 unreadable reads, raise `NeedsAttention/DeliveryUnconfirmed` naming the entry. The entry stays, marked failed, and is never sent again. Later entries are still delivered. |
| Spawned, Briefed or Concluded | A fourth send of one entry would be needed | unchanged | `NeedsAttention/DeliveryFailed` naming the entry; the entry stays, marked failed, and later entries are still delivered. |
| Any phase | An attempt marked failed whose entry is no longer in `status.inbox`: a person ran `fleet send --retry` or `--drop` | unchanged | Forget the attempt, its intent, receipt and prompt digests. When no failed attempt is left, clear `NeedsAttention` whose reason is DeliveryUnconfirmed, DeliveryFailed or DeliveryQueued. Otherwise that attention keeps its reason and names an entry still given up on. A Concluded Task is due for this pass. |
| Spawned, Briefed or Concluded | More than 20 entries still to deliver, not counting entries given up on | unchanged | `NeedsAttention/InboxFull`; cleared once the count is back within the bound. |
| Concluded | Empty inbox; session recheck due; lookup answered | Concluded | Record `sessionCheckedAt`; the next recheck is due 5 minutes later. |
| Concluded | Readable lookup lacks the recorded session | Concluded | `WorkerGone` and `NeedsAttention`; never a respawn. |
| Stalled | Any inbox entry | Stalled | Nothing is delivered; Stalled has no session to deliver to. |
| Any phase | Task marked deleting | Releasing | Resolve spawn ambiguity if needed; release once at rest, proven absent, past `RELEASE_GRACE_MS`, or asked by `releaseRequestedAt`. A deleting Task delivers nothing. |
| Releasing | Busy session or Unknown rest, within `RELEASE_GRACE_MS` of `deletionTimestamp`, and no `releaseRequestedAt` | Releasing | Keep finalizer; wait for safe evidence. |
| Releasing | Busy session or Unknown rest, `RELEASE_GRACE_MS` or more after `deletionTimestamp`, or `releaseRequestedAt` set | Releasing | Plan `Release`, as for a session at rest. |
| Releasing | No recorded session after a spawn attempt, and an unreadable session lookup | Releasing | Keep finalizer; wait for a readable lookup. |
| Releasing | Failed, missing or Unknown release receipt | Releasing | Wait and retry. After 3 attempts raise NeedsAttention with the last failure, and double the wait with each further attempt, up to `RETRY_BACKOFF_MAX_MS`. |
| Releasing | Known Released receipt, or nothing was spawned and nothing remains to release | Record removed | Remove finalizer; removal is not another phase. |

A Spawned phase without a SessionRef is an invalid internal combination; the
controller returns it to Pending instead of sending to nobody. Normal store
and controller paths record identity before entering Spawned.

### Releasing a session

A deleted Task waits for its session to be at rest, so that Fleet does not
stop an agent in the middle of a turn. The agent's own hooks say whether it
is at rest. A hook can fail to report the end of a turn, for example when a
person interrupts the agent. Then the last report says `working` for ever.

The wait has a bound, `RELEASE_GRACE_MS` (5 minutes), from the Task's
`metadata.deletionTimestamp`:

1. Within the bound, a busy session keeps `Released=False/SessionBusy`. An
   Unknown rest keeps `Released=Unknown/AtRestUnknown`. The message of both
   names the bound and the command that ends the wait.
2. Past the bound, TaskController plans `Release` for a busy session or an
   Unknown rest, as for a session at rest.
3. The release and its workspace clean run as always. `workspace-git`
   commits the work that exists only in the worktree to
   `refs/fleet/preserved/<key>/<name>` before it removes the worktree. See
   [Workspace](../resources/workspace.md).

`fleet delete task NAME --now` ends the wait. It marks the Task for deletion,
or finds it marked, and sets `status.releaseRequestedAt`. TaskController then
plans `Release` as if the bound had passed. The agent's turn and its
background commands end at once. The workspace clean still keeps the work
that exists only in the worktree.

`fleet delete KIND NAME --if-unchanged RESOURCE_VERSION` is for a program that
read an object and decided to delete it. The store compares
`metadata.resourceVersion` under its lock, in the write that marks the object.
When anything was written to the object since, a message in the inbox for
example, it deletes nothing and exits 5. The program reads the object again and
decides again. The flag does not go with `--now`.

Once the object is marked, `fleet send` and `fleet amend` to that Task are
refused with exit 1 and `is being deleted`. Nothing enters the Task's inbox
between the mark and the release. A chat message in its thread stays in the
Conversation.

The flag says that the object is unchanged, not that nobody needs it. It does
not see what no controller has written to the Task yet: a child's result, a new
child Task, a forge comment, a chat message, or a turn that just started. A
message that already waited in the inbox when the program read the Task is not a
change either.

Neither the bound nor `--now` applies when a spawn was attempted, no session
is recorded, and Fleet cannot read the session lookup. Unknown is not absence.
A release then waits for a readable lookup. A failed release
is retried as the [retries table](#retries-and-recovery) says.

### Retries and recovery

`MAX_ATTEMPTS=3` bounds spawn effects and brief sends. `RETRY_DELAY_MS=30000`
is the wait between attempts, persisted as `status.notBefore` across process
restarts. Releases and workspace cleans have no bound on attempts. After 3
failures their wait doubles with each further failure, up to
`RETRY_BACKOFF_MAX_MS=3600000`. These are controller constants, not extra
configuration resources.

| Situation | Evidence required before proceeding | Wait and exhaustion behavior |
| --- | --- | --- |
| Spawn failed or was proven absent | A failure receipt, or readable key lookup after an ambiguous spawn | Wait before the next attempt; after the third failed attempt enter Stalled. |
| Workspace not trusted | A Trusted answer on a later pass | Wait before each probe. A held brief is not a send and spends no attempt; the Task never stalls on it. |
| Brief send refused | Known failure before confirmed delivery | Wait before retry; every retry needs fresh readiness; at most 3 sends. |
| Brief send answer missing/Unknown | The agent's prompt hook report of the brief's digest; for a harness with no prompt hook, the session's journal under the original brief key | Reported or Delivered recovers without sending; only a journal can prove it not delivered, which permits a ready-session send; an unreported or Unknown answer waits and reads again, never resends. |
| Delivery journal unreadable | A later readable journal answer | After 3 failures raise NeedsAttention, but keep probing after each wait. Recovery clears BriefUnconfirmed attention. |
| Release answer missing/Unknown or failed | Recorded session at rest, or key proven absent; adapter preserves exact identity | Wait once per failed attempt, then retry. After 3 attempts raise `NeedsAttention/ReleaseFailed` with the last failure, and back off: each further wait doubles, up to `RETRY_BACKOFF_MAX_MS`. Success releases the finalizer. A workspace clean retries the same way, with `NeedsAttention/CleanFailed`. |
| Session lookup unreadable | A later readable lookup | Unknown is not absence and does not by itself trigger WorkerGone or permit a blind spawn. |
| Session lost | A Known lost answer; Unknown revives nothing | Revive at once, then wait before each further revive. After three revives have left the session lost, raise NeedsAttention, and continue: a revive leaves a running session alone. |
| Pause answer missing/Unknown | Whether the session is stopped | Stopped records the pause. Running records a failed pause. Unknown waits; the stop is never repeated blindly. |
| Restart refused, or answer missing/Unknown | None | Never repeated: each restart ends the agent's turn. `Restarted` says what is known. A session left stopped reads `Paused=True/External`, and the next inbox entry or wake resumes it. |
| Resume refused, or answer missing/Unknown | Whether the session is stopped | Running records the resume. Stopped resumes again after a wait. Unknown waits. After three resumes have left the session stopped, raise NeedsAttention, and continue: a resume leaves a running session alone. |
| Catch-up note send refused or answer missing/Unknown | As for an inbox entry, under the note's key | At most 3 sends, then `DeliveryFailed` naming the note. After 3 unreadable reads, `DeliveryUnconfirmed` naming it. Either way the inbox goes next. |
| Inbox entry send refused or answer missing/Unknown | As for the brief, under the entry's key: a failure receipt, or the journal's answer | Wait before retry; every retry needs fresh readiness; at most 3 sends per entry, then `DeliveryFailed` and the next entry. Unknown journal reads continue after each wait; the third raises `DeliveryUnconfirmed` and the next entry goes. |

A single brief key is reused so retrying a proven-undelivered brief does not
create a new delivery identity, and each inbox entry's key is reused the same
way. A send whose answer is lost is never repeated until a proof says that
the text did not arrive. A key reused by a different
session is not proof that the original worker is alive and does not transfer
at-rest proof to that replacement.

`fleet reconcile` exits at a fixed point; it does not wait for `notBefore`.
Invoke it again after the deadline. Stalled Tasks do not retry automatically;
unreadable-delivery and release recovery continue on later due invocations.
A different brief or a fresh run requires a new Task. An addition to the
brief is an amendment, through `fleet amend`; a Stalled or deleting Task
refuses one. Changing `dispatch` does not clear attempt counters or revive a
Stalled Task.

### Conditions

Each condition carries `status` (True, False or Unknown), `reason`, `message`,
`observedGeneration` and `lastTransitionTime`. The transition timestamp is
retained when its status has not changed against stored state. Conditions
are last recorded observations; absence of a condition is not a True value.

| Type | True means / relevant reason |
| --- | --- |
| HostReachable | The host answered reachable during the dispatch check. |
| WorkspaceReady | The workspace the runtime makes is whole: `Materialized` or `Adopted`. Unknown while `Materializing`, `WorkspaceUnreadable`, `Cleaning` or `CleanRetry`. False with `MaterializeRetry`, `MaterializeFailed`, `WorkspaceUnsupported` or, after the release, `Cleaned`. Absent for an empty URL list. |
| Spawned | The spawn returned a session or the controller adopted its key. |
| Briefed | The brief has a `ReceiptWritten` or `ReceiptRecovered` record. |
| Stalled | `MaterializeAttemptsExhausted`, `SpawnAttemptsExhausted` or `BriefAttemptsExhausted`. |
| WorkerGone | A readable lookup no longer shows the recorded identity under its key (`SessionGone`). |
| Concluded | A worker result for `status.brief.generation` was accepted and observed (`ResultRecorded`). False with `Amended` after a delivered amendment re-opened the Task. |
| Released | A known release completed, or there was nothing to release. |
| WorkspaceTrusted | The session's agent trusts its workspace (`Trusted`). False reasons are `Unsupported` and `Mismatch`; Unknown is `TrustUnknown`. |
| SessionLost | The runtime holds the session, but its agent's window is gone (`WindowGone`). False after a lost session is back (`Revived`). |
| Restarted | The last `fleet restart` started the agent again: `Resumed` on its conversation, `Fresh` on a new one. False with `Unsupported` when the runtime cannot pause, and nothing was stopped, and with `RestartFailed`. Unknown with `RestartUnconfirmed` when the answer was lost. The phase does not change. |
| Paused | The runtime holds the session with its agent stopped. `Idle` when Fleet paused it while its agent was idle; `Requested` when Fleet paused it for `fleet pause`; `External` when Fleet found it stopped. False with `Resumed` once the agent runs again, and with `PauseFailed` after a pause that did not happen. The phase does not change. |
| LoginHeld | `LoginBroken`: the Task's harness has an open incident on its place ([Login](../resources/login.md)). The Task does not spawn, send its brief, deliver its inbox or type a note until the incident closes. False with `LoginWorks` once it closes. Unknown with `LoginUnreadable` while the Login cannot be read: the spawn waits 1 s and tries again. |
| MessageHeld | `DialogOpen`: the agent showed a dialog when Fleet last looked, and a message waits until it closes. Fleet looks only while the session can take a message, so the condition stays while the agent works. |
| NeedsAttention | Reason is Stalled, WorkerGone, BriefUnconfirmed, ReleaseFailed, DeliveryFailed, DeliveryUnconfirmed, DeliveryQueued, BriefUndelivered, BriefNotTaken, RestartFailed, RestartUnconfirmed, InboxFull, WorkspaceUnsupported, TrustUnmapped, WorkspaceUntrusted, BriefHeld, ReviveFailed, CannotResume, ResumeFailed, CleanFailed or HarnessUnknown. |

A Task whose agent's last report is a turn that failed on the login
records it in `status.loginFailed`. When the incident closes, the Task
gets one note to continue, once per incident (`status.loginNudged`). The
note goes out only to a Task that has a brief and whose agent's last report
is still that failure. A revive and a restart are not held: the agent
reports the failure again when its login still does not work.

WorkerGone clears when the exact recorded session is seen again.
WorkspaceUnsupported clears when a later workspace call does not answer Unsupported.
TrustUnmapped clears when a later spawn does not answer TrustUnmapped. A successful
delivery recovery clears attention whose reason is BriefUnconfirmed. A
delivery clears attention whose reason is DeliveryUnconfirmed while no
entry is marked failed. An inbox drained back within its bound clears InboxFull.
A Trusted answer clears WorkspaceUntrusted. After the brief was sent, and in
an interactive Task, a screen that shows the agent at work or idle clears it
too, and sets `WorkspaceTrusted=Unknown/TrustUnknown` until the agent reports.
A session seen paused, lost or gone does the same: nothing asks there now.
WorkspaceUntrusted takes the place of an attention for an entry given up on.
When it clears and such an entry is still in the inbox, Fleet raises
DeliveryFailed, DeliveryUnconfirmed or DeliveryQueued for it again.
A sent brief clears BriefHeld.
BriefUndelivered stays until a person acts on the Task.
ReviveFailed and CannotResume clear when the session is seen not lost.
ResumeFailed clears when the session is seen running.
DeliveryFailed, DeliveryUnconfirmed and DeliveryQueued stay while a failed
entry does. `fleet send --retry` and `--drop` remove a failed entry, and
the pass that forgets the last one clears them. A
successful release removes the Task; a worker result alone is not a general
reset of previous conditions. NeedsAttention does not universally stop the
controller: its reason and phase determine what continues. Delivering an
inbox entry changes no phase and no condition other than `NeedsAttention`
(`InboxFull`, `DeliveryFailed`, `DeliveryUnconfirmed`, `DeliveryQueued`). A
delivered amendment also re-opens a Concluded Task, with `Concluded=False/Amended`.

### After a host reboot

A host reboot ends every agent process. The Task keeps its session, brief
record, counters and conversation. Its workspace stays on disk. When the
runtime still holds the session's key with its process exited, `lost`
answers true. Fleet then resumes the work in the same session:

```text
fleet up starts ──> sweep ──> Lost? ─yes─> Revive (same id, same worktree, conversation resumed)
                                │                │
                                no               v
                                │          next pass: not lost ──> SessionLost=False/Revived
                                v                                    │
                       normal protocol                 Briefed: catch-up note + brief, generation unchanged
                                                       Concluded: plain resume, then the waiting inbox
```

- Spawned, Briefed and unconcluded Tasks are revived on the first sweep.
- A Concluded Task reads `SessionLost=True` and `sessionState: Lost` on
  its next session recheck, with no `agentState`. It is revived when its
  inbox has an entry for it, or when a view attaches it: `fleet attach`
  asks for the revive and waits for the window. Change requests the
  worker declared are still followed. Their feedback arrives as inbox
  entries.
- A held Task (`dispatch: false`) is never revived.
- A revive never creates a second session. The brief key is never sent
  again. The catch-up note has its own key and journal entry.
- The brief record keeps its generation. A result for another generation is
  still refused. An amendment that waits is delivered after the catch-up
  note.
- A deleting Task is released, not revived. A session with no window is at
  rest.
- A Task whose session row was deleted is `WorkerGone`, as before. Fleet
  does not respawn it.

The manager must run again after the reboot. See
[running `fleet up`](../configuration.md#running-fleet-up).

### Pausing an idle session

An idle session costs a process, its memory and a terminal while its Task
waits. Fleet pauses the session through the runtime and resumes it when work
arrives. A pause stops the agent's process. The Task, the session's key, its
workspace and the agent's conversation stay. A resume starts the harness
profile's resume argv on that conversation, under the same key.

A pause ends background work in the agent. A resumed agent does not start
its background shells, Monitors or loops again. For this reason, Fleet
pauses only on a Known Idle answer from the runtime. Fleet types nothing of
its own into a resumed agent: the agent continues its conversation, and only
the inbox is delivered.

```text
Briefed/Concluded ──Idle for pauseAfterMs──> Pause ──> Paused=True/Idle
        ^                                                   │
        │                         inbox entry, or fleet attach --wake
        │                                                   v
  the inbox, if any (no note) <── Paused=False/Resumed <── Resume
```

#### Claude Artifact watches

Claude Code watches each Claude Artifact that a session publishes. The watch
is a background task that waits for comments and can outlast the work by
days. Fleet does not count it as work, so the session pauses after
`pauseAfterMs`.

A pause ends the watch. **A comment on a Claude Artifact cannot wake a paused
session.** Do not rely on the watch after a resume either: Claude Code can
resume a session without it. To reach a paused session, use
`fleet send TASK TEXT`, or [a thread](../artifact.md#threads) on an Artifact
that the Task declared. To keep a session up for comments, use
`fleet keep-alive TASK`.

A background shell, a Monitor with a command or a scheduled prompt still
counts as work, and the session does not pause while one runs. Fleet cannot
tell a build from a shell that only sleeps in a loop.

#### When a session pauses

The controller plans a pause when all of these hold:

- `pauseAfterMs` is set, on the Task or on its TaskConfig.
- `keepAlive` is not `true`.
- `dispatch` is true, and the Task is not deleting.
- The phase is Briefed or Concluded. An interactive Task, which has no
  brief, may be paused in Spawned.
- The inbox holds no entry to deliver, and no catch-up note is owed.
- No brief, revive or resume waits for its outcome.
- The runtime can pause. The fake runtime can. The exec runtime can when
  the runtime's `manifest` declares the `pause` verb
  ([pause](../../runtime/README.md#pause)), as `runtime-mux` does.
- The harness profile has a resume argv, and the agent's hooks reported its
  conversation. A stop of any other agent ends its conversation, so Fleet
  never pauses aider or a program.
- The agent's own hooks reported Idle (`fleet signal idle`) on every pass
  for `pauseAfterMs`, and on the pass that plans the pause. `status.idleSince`
  records the first Idle answer. Active, Unknown, a pass that sent something, a recorded result or
  a pass that does not watch the session clears it.
- On that pass, the session is observed running and is not known lost.

These rules apply to a paused session:

- An inbox entry plans one resume. Entries that arrive meanwhile wait in the
  inbox. Delivery then waits for readiness, as before.
- `fleet attach --wake` and `fleet shell --wake` plan one resume too. They
  set `status.wakeRequestedAt` on a paused Task, then wait for `Paused` to
  leave True before they ask the runtime for the stream. A request older
  than the pause resumes nothing. A wake queues no text and types nothing:
  the agent continues its conversation. Without `--wake`, both exit 3 and
  say the Task is paused, so a view that attaches every Task in the background
  wakes nothing.
- A resumed worker is owed no catch-up note. Only a revived worker gets
  one.
- A session stopped outside Fleet sets `Paused=True/External`. The next
  inbox entry, or a wake, resumes it.
- A paused session found running again sets `Paused=False/Resumed`.
- A pause never raises WorkerGone or SessionLost, and never revives.
- Stalled, held and deleting Tasks are never resumed.
- Deleting a paused Task releases it: a stopped session is at rest.
- A revived Concluded Task owed a catch-up note is not paused again until
  the note is delivered. The manager reconciles it until then, and the note
  is sent once the session is ready, with or without an inbox entry.

`pauseAfterMs` absent means that Fleet never pauses the session. `fleet init`
writes the TaskConfig `default` with `pauseAfterMs` 1800000, 30 minutes,
which a Task with no `configRef` takes
([TaskConfig](../resources/task-config.md)).

`status.idleSince` is wall-clock time. After a long suspend of the host, each
idle session that is not kept alive pauses on the first pass.

### Keeping a session alive

`spec.keepAlive: true` exempts one session from the idle pause.
`pauseAfterMs` is frozen in `status.execution` at launch, but `keepAlive`
is not: it may change at any time, on a running or a paused Task.

```sh
fleet keep-alive TASK        # prints Task/TASK keep-alive on
fleet keep-alive --off TASK  # prints Task/TASK keep-alive off
```

The verb changes `spec.keepAlive` and nothing else. It does not touch
`status.execution`. It exits 3 for an unknown Task and 1 for a deleting one.
`fleet apply` writes the whole spec: a manifest without `keepAlive` clears it.

- While `keepAlive` is `true`, the controller plans no idle pause and keeps
  `status.idleSince` empty.
- `fleet pause` still pauses the session: a person asked for it.
- An inbox entry or `fleet attach --wake` resumes a paused session, kept
  alive or not.
- Setting `keepAlive` on a paused Task does not resume it.
- Clearing `keepAlive` starts the idle time again at the next Idle answer.
  The session pauses only after a fresh `pauseAfterMs` of Idle.
- `fleet restart` keeps the flag: it is on the Task, not on the session.
- The flag is per Task. A worker Task does not inherit it from its lead.

Activity comes from the agent's hooks, never from the runtime: see
[signals](#signals). A session whose hooks reported nothing, or whose
report cannot be read, has Unknown activity, so Fleet never pauses it.

### Pausing on request

`fleet pause TASK` asks for a pause now. The verb sets
`status.pauseRequestedAt` to the current time through a typed store
mutation, and prints that time: `Task/TASK pause requested at 1763120000000`.
It exits 3 for a Task that does not exist, and exits 1 for a deleting Task.
The pause is TaskController's, in the next pass that reconciles the Task. See
[reading the answer](#reading-the-answer).

A request is pending while it was made after all of these:

- the last request the controller planned a pause for
  (`status.pauseRequestAnswered`);
- the last `Paused` transition: a pause or a resume;
- the last wake (`status.wakeRequestedAt`).

The controller pauses for a pending request under the rules of
[pausing an idle session](#pausing-an-idle-session), with these
differences:

- `pauseAfterMs` is not necessary.
- The agent's activity does not decide. A working agent is paused too,
  and loses its background work, as a person asked.

The paused session is `Paused=True/Requested`. An inbox entry,
`fleet attach --wake` or `fleet shell --wake` resumes it as any paused
session.

A pending request that the controller cannot honour yet stays pending. It
raises nothing. The controller honours it when the session becomes
pausable, for example after the inbox is delivered. A later wake or resume
supersedes it: the controller answers it without a pause. The controller acts
on a request once: after a refused pause (`Paused=False/PauseFailed`) it does
not try again.

### Pausing only an idle agent

`fleet pause --if-idle TASK` is for a program that ends sessions nobody
needs. A plain `fleet pause` can stop an agent in the turn a message just
started. This request does not. It also sets `status.pauseOnlyIfIdle`.

```text
request --> agent idle, nothing waits --> Paused=True/Requested
        \-> anything else -------------> answered, no pause
```

The next pass that reconciles the Task answers the request. A Task whose
`notBefore` is in the future is not reconciled before that time. The pass
pauses the session only under the rules above and when both of these hold:

- The inbox is empty. An entry that Fleet gave up on counts too, because its
  text can still arrive.
- The agent is Known Idle. Its hooks reported Idle, and its state is Idle. For
  a harness with `authority = "full"`, the hooks are sufficient. Any
  other harness can work while its last report is Idle: the only hook of Codex
  reports the end of a turn. For such a harness, the screen must also show the
  agent idle. A screen that cannot be read, or that no rule matches, is not
  idle.

In every other case the pass answers without a pause, for example when an
observation is Unknown. An answered request pauses nothing later. The caller
asks again.

A plain request that still waits stays a plain one: `--if-idle` takes nothing
back from it. A plain `fleet pause` after `--if-idle` pauses a working agent.

Two limits:

- Fleet observes the agent, and then pauses it. A turn that starts between the
  two, for example because a person typed a prompt, can still be stopped.
- Fleet has no proof of delivery for an entry that is a command of the agent,
  such as `/compact`. When neither the hooks nor a screen that Fleet reads
  show that the agent works on it, the request can stop it.

An older Fleet refuses a Task with `status.pauseOnlyIfIdle`. Update every
`fleet` program on a machine together. While such a request has no answer, an
older `fleet list` fails and an older manager reconciles no Task. The answer
removes the field. An older manager never answers, so the field stays until
you start the new manager. Nothing in the store is lost.

### Reading the answer

`fleet pause` prints the time of its request. `fleet get task TASK` holds the
answer in `status`. Read it in this order:

1. `pauseRequestAnswered` is absent or less than that time: there is no answer
   yet.
2. `intents` has the key that ends in `/pause/<pauses>`, where `<pauses>` is
   `status.pauses`: a pause is in flight. There is no answer yet, also after
   a stop of the manager.
3. `Paused` is `True` and its `lastTransitionTime` is that time or later: the
   session was paused.
4. Anything else: the request paused nothing that is still paused, and it
   pauses nothing later.

A tool that polls for the answer needs its own time limit. A request waits
while no manager runs, while `notBefore` is in the future, or behind a plain
request. Stop also when `metadata.deletionTimestamp` is set or the Task is
gone: a deleting Task is released, not paused.

After the clock stepped back, the printed time can be later than the clock.
`Paused=True/Requested` can then have an earlier `lastTransitionTime`. Until
the clock catches up, a wake or a resume may not overtake a plain request.

In case 4, the `Paused` condition can tell more:

| `Paused` | Meaning |
| --- | --- |
| `False/PauseFailed` | The last pause was refused, the session still ran after it, or the session was gone or lost before the pause had its answer. |
| `False/Resumed`, with a `lastTransitionTime` at or after that time | A resume overtook the request or its pause. |
| `True`, with an earlier `lastTransitionTime` | The session was paused before the request, unless the clock stepped back. A message can be resuming it. |
| absent, or any other | The controller planned no pause for the request. |

While a plain request still waits, a later `--if-idle` request gets its answer
together with the plain one.

### Restarting on request

`fleet restart TASK [--fresh]` asks for a restart now. A restart stops the
session's agent and starts it again in the same session. The verb sets
`status.restartRequested` to `{at, fresh}` through a typed store mutation,
and prints `Task/TASK restart requested`, or `Task/TASK fresh restart
requested`. The restart is TaskController's, on its next pass.

The verb exits 3 for a Task that does not exist. It exits 1, and writes
nothing, for one of these Tasks:

- a deleting Task;
- a held Task (`dispatch: false`);
- a Task that has no session to restart yet: one that is not Spawned,
  Briefed or Concluded.

A Task in Spawned can wait for its agent to take the brief. The restart then
depends on what is known of the brief:

- **Not taken.** The restart is fresh, because the conversation has no prompt
  to resume. The controller forgets the send of the brief, and sends the brief
  to the new agent. It owes no catch-up note.
- **Not taken, with `spec.resumeConversation`.** The restart keeps
  `status.conversation`, except with `--fresh`, because the Task was made to
  go on with it. The controller sends the brief again only when the agent's
  reports still say that it was not taken. When the reports cannot be read
  after the restart, the controller does not send it again, and
  `NeedsAttention/BriefUnconfirmed` asks a person to look. Once a fresh
  restart retired the conversation, this rule no longer applies.
- **Taken.** The Task becomes Briefed first. The restart comes after that, and
  keeps the conversation, except with `--fresh`.
- **Unknown**, such as an agent whose reports cannot be read. The request
  waits, and `NeedsAttention/BriefUnconfirmed` says why. With `--fresh` it does
  not wait, because the person asked to discard the conversation. A request
  after a fresh restart that ended in `RestartUnconfirmed` does not wait
  either, because that restart already retired the conversation. After
  `RestartFailed` it does wait, because the conversation was given back.

An interactive Task has no brief, so a fresh restart of it sends no note.

```text
fleet restart ──> restartRequested ──> Restart (pause, then start) ──> Restarted=True/Resumed
                                                │
                                   --fresh: no conversation
                                                v
                                       Restarted=True/Fresh ──> rebrief note ──> the inbox
```

The controller plans one `Restart` effect under `restart/<n>`. The runtime's
`restart` stops the agent with its `pause` verb, and then starts it as a
resume does:

- By default, the start resumes `status.conversation` through the harness
  profile's resume argv. Fleet types nothing of its own: the agent continues
  its conversation.
- With `--fresh`, the start uses the harness profile's launch argv. The
  controller moves `status.conversation` to `status.retiredConversation`, so
  a later pause, resume or revive does not open the old conversation. A
  report that names the old conversation does not set `status.conversation`
  again. The new agent is owed a catch-up note under `rebrief/<n>`. The note
  says that the agent starts with no memory of the previous conversation,
  lists the declared Questions that have no answer, and repeats the brief
  and the amendments.
- A restart without `--fresh` is fresh when the Task has no conversation to
  resume: no reported `status.conversation`, or a harness profile with no
  resume argv. `restartRequestAnswered` then records `fresh`.

A restart differs from a pause:

- It does not wait for the agent to be idle. It ends the agent's current
  turn, as a person asked.
- An inbox entry, a catch-up note or a pause setting does not hold it back.
- It starts a paused session directly. `Paused` then reads
  `Paused=False/Resumed`.

A restart keeps the Task, its generation, spec, inbox, declarations,
answers, ChangeRequests, labels and result. The session keeps its key, its
workspace, its worktree and its branch. A restart is not a respawn: the
runtime starts the agent again under the same key. Entries that wait in the
inbox are delivered once the new agent reports ready, as always.

The runtime must declare the `pause` verb
([pause](../../runtime/README.md#pause)). `runtime-mux` and
`runtime-herdr` declare it. On a runtime without it, the controller sets
`Restarted=False/Unsupported`, and nothing is stopped.

The controller acts on a request once:

- A refused restart sets `Restarted=False/RestartFailed`.
- After `Unsupported` or `RestartFailed`, a fresh restart gives back the
  conversation it moved to `status.retiredConversation`
  (`status.restartRetired`): no new conversation started. A conversation
  that an earlier restart retired stays retired. It also gives back the line
  on what the worker does now (`status.restartRetiredDoing`), unless the
  worker wrote a later one. The controller does this before it revives a
  lost session, so the revive resumes that conversation.
- A lost answer sets `Restarted=Unknown/RestartUnconfirmed`. The agent may
  run, or may be stopped. A stopped session reads `Paused=True/External`,
  and the next inbox entry or wake resumes it. After a fresh restart, the
  first report of a conversation, other than a retired one, sets
  `Restarted=True/Fresh` and owes the catch-up note.
- A Task in Spawned with a brief raises `NeedsAttention/RestartFailed` or
  `NeedsAttention/RestartUnconfirmed`, because its agent can be stopped
  without its brief, and Fleet resumes only an agent that was briefed. After
  a lost answer, the brief waits until the new agent reports its
  conversation.
- In each case, run `fleet restart` again to ask for another restart.
- A request made during a restart waits for the pass after the one that reads
  the answer. Without `--fresh`, it then resumes the conversation that the
  restarted agent has reported, if there is one.

A pending request waits while the session is lost or gone, while the Task is
held, and while it is unknown whether the agent took its brief.

### Signals

The [signal port](../../../crates/fleet-api/src/signal.rs) is how an agent
reports its state. Each spawn gets `FLEET_SIGNAL_FILE` in its environment:
`<data dir>/signals/<session key>.jsonl` for a session on this machine. The
agent's [harness profile](#harness-profiles) installs hooks that run
`fleet signal <state>`, which appends one JSON line to that file and does
nothing when the variable is unset. The worker itself runs
`fleet signal doing "TEXT"`
([what the worker does now](../resources/session.md#what-the-worker-does-now)).
The hooks report these states:

| State | Claude Code hook | Codex | Means |
| --- | --- | --- | --- |
| `prompt` | `UserPromptSubmit` | the turn's `input-messages` at `notify` | the agent was given a text: its digest is recorded |
| `working` | `PreToolUse` | none | a turn runs |
| `idle` | `Stop`, `SessionStart` | `notify` (turn complete) | the turn ended; the agent waits. A `Stop` whose `background_tasks` or `session_crons` is not empty is stored as `working`: a stop would end that work. A watch on a Claude Artifact is not work, see [Claude Artifact watches](#claude-artifact-watches) |
| `blocked` | `StopFailure` with an error type of the `[login.failure]` plug | none | the agent waits for a person: not idle. A turn that failed on the login also records the error type |

Claude Code's `StopFailure` with any other error type, such as
`rate_limit` or `server_error`, reports `idle`: the turn ended, and the next
message can run.

The hook's JSON (stdin, or the last argument for Codex's `notify`) gives
the prompt and the conversation id. The harness profile's `[payload]`
fields name them ([signal contract](../signal-contract.md)). The
`Activity` probe reads the file through the port and answers both the
activity and the whole report. A file never written is a report of nothing;
a file that cannot be read, or that is not a regular file (a FIFO, a
symlink), is Unknown. The read neither blocks on it nor follows it. A
session on another place gets a file on that place, which the runtime port reads through the runtime's
`exec` ([signals on a remote place](../../runtime/README.md#signals-on-a-remote-place)).

Each spawn also gets `FLEET_EVENT_FILE`, the session's event outbox beside
its signal file. On each pass, the manager ingests it into the Boards as
TaskController, under the lease, and records the offset in
`status.outbox` ([publishing from a session](../resources/board.md#publishing-from-a-session)).

On each pass, the manager also reads the Boards that the Task subscribes
to, as TaskController. When a subscription has new matching events, it
queues one notice in the inbox and moves the cursor in
`status.subscriptions`, in one write under the lease. The controller then
delivers the notice as any inbox entry
([subscriptions](../resources/board.md#subscriptions)).

A reconcile that changes the phase also queues a `fleet.task.phase` event in
`status.fleetEvents.pending`, in the same write. After that write, and at
the start of each Task's turn in a pass, the manager appends the events the
Task is owed to Board `fleet`, as the controller, under the lease. Then it
writes `status.fleetEvents`. The events are the pending phase events, one
per new declaration, and one per new result
([Board `fleet`](../resources/board.md#board-fleet)).

The controller records the last reported conversation in
`status.conversation`. A revive or a resume names it, so the runtime starts
the harness profile's resume argv.

### Proven delivery

A brief, an inbox entry or a catch-up note counts as delivered only once
the agent's prompt hook reports it, not when the runtime typed it. When the
controller plans the send it records the text's digest in
`status.prompts` under the send key, in the same write as the intent. For
a profile that names a paste tag, it also records the text's loose digest
in `status.loosePrompts`. A report of either digest proves the send. For a
command (see `[payload] command_prefix`) the controller records no digest,
and its Known Delivered receipt is the delivery. Then:

- A Known Delivered receipt waits for the hook: `Briefed=Unknown/AwaitingPrompt`
  for the brief; an entry stays first in line.
- No inbox entry goes out while the brief waits for the hook. An entry
  typed before the agent took the brief joins the brief's prompt, and the
  hook then proves neither.
- An entry or a catch-up note whose hook has reported a new prompt since
  its send was planned, and not this one, is given up on with
  `NeedsAttention/DeliveryUnconfirmed`. It is never sent again. Each line
  `fleet signal` appends carries `seq`, the file's length before the line,
  plus one, so that no report is 0. The file only grows, so `seq` orders
  the reports and no clock does. The
  send records in `status.deliveryAttempts` the latest `seq` of a report of
  another prompt. A report of another prompt with a later `seq` is the
  evidence. A report of a text reported before carries a new `seq`, and a
  signal file read only in part keeps its newest lines. The manager reads a
  local signal file once, then only the complete lines appended since its
  last read. It reads a file that got shorter again from its start. A line with no
  `seq`, as an older Fleet wrote it, is no evidence. An attempt with no
  boundary, as one planned while the reports could not be read or by an
  older Fleet, records it on its first pass that reads them. A text the
  agent took in another form, as when it wraps or reflows it, holds back no
  later entry. A hook that reports nothing yet, as Codex's until its turn
  ends, keeps the entry waiting.
- An entry or a catch-up note whose agent stays idle for 30 s while the
  hook does not report it is also given up on with
  `NeedsAttention/DeliveryUnconfirmed`. This applies only to a profile with
  `authority = "full"`, whose hooks report each turn's start. Such an idle
  agent reports a submitted prompt at once, so the text sits unsent in its
  composer, as when Enter reached an agent that was still starting after a
  resume. Codex (`partial`) reports idle only when a turn ends, so its entry
  waits. The first pass
  that reads the agent idle records `idleSince` in
  `status.deliveryAttempts`, by Fleet's clock. A pass that reads another
  state clears it. A running turn keeps the entry waiting, however long it
  runs.
- A lost answer is settled by the hook's report alone, as a recovered
  delivery. It is never sent again, whatever the runtime's journal says.
- A proven key's digest is dropped; its receipt stands.

A harness with no prompt hook keeps the runtime's answer, and its journal
for a lost one. A profile has a prompt hook when its `authority` is `full`
or `partial` and its `[payload]` names a prompt field: every bundled
profile has one.

#### A brief the agent did not take

An agent can lose the Enter that follows its brief. Claude Code does this
when its composer is not on the screen yet: it reports `SessionStart`
before it draws the composer. On a loaded machine that gap is seconds long.
The brief then sits in the composer, and the agent stays idle.

```text
brief typed ──> hook reports it ───────────────────────────> Briefed
     │
     └─> idle 10 s ──> Submit ──> idle 20 s ──> Submit ──> idle 30 s ──> Submit
                                                                          │
              fleet restart <── NeedsAttention/BriefNotTaken <── idle 40 s
```

- The rule applies to a brief whose runtime answered Delivered or gave no
  answer, and to a profile with `authority = "full"`. After a lost answer,
  the 30 s wait between probes also spaces the steps.
- A profile with `authority = "partial"`, such as Codex, reports idle only
  when a turn ends. Its brief waits in `AwaitingPrompt`.
- A brief that is a command (see `[payload] command_prefix`) has no proof to
  wait for, so the rule does not apply to it.
- The idle time starts at the first pass that reads the agent idle. A pass
  that reads another state clears it.
- `Submit` types no text. The runtime reads the screen, and presses Enter only
  when the input box holds the whole brief and nothing else, with the cursor
  at its end. The box starts at the prompt sign at the left edge of the
  screen. Claude Code can show a long brief as `[Pasted text #1 +N lines]`;
  Fleet accepts it with the brief's own count of line breaks. When the box
  scrolled, its border counts the rows above, and the visible rows must be the
  end of the brief, with 40 characters or more. Any other text in the box is
  an edit in progress. On that screen, and on any other, it presses nothing.
- Some edits do not show on the screen, and Enter then sends the edited text:
  a line break where a row could wrap, blank lines, the indent of a row, and a
  change above the visible rows. When the agent lost the brief, a person's own
  first paste with as many line breaks looks like the brief too.
- The brief thus reaches the agent once. When the agent took the brief and
  its hook reports late, the composer is empty, and no Enter is pressed.
- `NeedsAttention/BriefNotTaken` says to open the Task's terminal and press
  Enter if the brief is in the input box, or else to run `fleet restart`.
- A late report of the brief still proves it, and clears the attention.
- When the hook reported another prompt since the send, a person changed the
  text or typed their own. No Enter is pressed, and the message of
  `BriefNotTaken` says so.
- No Enter is pressed while the harness's login has an open incident.
- `runtime-herdr` reads no cursor, so it presses nothing there. The attention
  is raised after the same time.

### Harness profiles

[Harness profiles](../../../crates/fleet-api/src/harness.rs) own how each
agent is launched, resumed and trusted, so a runtime only runs an argv.
A profile is data: one TOML document per harness. Fleet ships these:

| Harness | Launch argv | Resume argv | Trust |
| --- | --- | --- | --- |
| `claude-code`, `claude` | `claude --settings <hooks>` and `--add-dir` per extra directory | the launch argv, then `--resume <conversation>` | its dialog is read from the screen and never answered |
| `codex` | `codex -c notify=… -c check_for_update_on_startup=false -c projects=<root>` and `--add-dir` per extra directory | `codex resume <conversation>` and the launch arguments | the `projects=` launch override, for this session only; none when the branch changed `.codex`, and Codex asks |
| `pi` | `pi -e <Fleet's extension> --approve` | the launch argv, then `--session <conversation>` | `--approve`, for this run only; `--no-approve` when the branch changed `.pi` |
| `opencode` | `opencode --standalone`, and `OPENCODE_CONFIG_CONTENT` naming Fleet's plugin | the launch argv, then `--session <conversation>` | none Fleet knows |
| `kilo` | `kilo`, with `KILO_CONFIG_CONTENT` and `KILO_TUI_CONFIG` naming Fleet's plugins, and `KILO_NO_DAEMON=1` | the launch argv, then `--session <conversation>` | none Fleet knows |
| `omp` | `omp -e <Fleet's extension>` and `--add-dir` per extra directory, with `OMP_SKIP_SETUP=1` | the launch argv, then `--resume <conversation>` | none Fleet knows |
| `qwen` | `qwen` and `--add-dir` per extra directory, with `QWEN_CODE_SYSTEM_DEFAULTS_PATH` naming Fleet's settings | the launch argv, then `--resume <conversation>` | none Fleet knows |
| `copilot` | `copilot --plugin-dir <Fleet's plugin>` and `--add-dir` per extra directory | the launch argv, then `--resume <conversation>` | its dialog, which Fleet never answers |
| `kimi` | `kimi` and `--add-dir` per extra directory; its hooks are [installed](../integration.md) | the launch argv, then `--session <conversation>` | its dialog, which Fleet never answers |
| any other | the harness name | the launch argv: a fresh start | none Fleet knows |

Claude Code's hooks report its start (`SessionStart`, as `idle`), each
prompt, each tool use and each turn's end, all in one `--settings`: Claude
Code keeps the last of several `--settings` rather than merging them, so a
second one would drop Fleet's hooks or the other's.

Codex has no start hook: its `notify` runs only once a turn ends. Before
that report, the `exec` kind reads its screen: the empty composer under its
welcome screen, with Codex in the foreground, is ready and trusted (its
composer shows only in a workspace that Codex trusts).

pi, opencode, kilo, omp, qwen and Copilot take their hooks as a file, not an argument. Fleet
ships each file and writes it under its data dir, in `harness-assets/`, at
each command that starts sessions; the launch names it. Fleet never writes
the agent's config dir, and the agent loads the user's own plugins beside
Fleet's. Each file only runs `fleet signal <state>` with its JSON on stdin,
and registers nothing where `FLEET_SIGNAL_FILE` is unset
([signal contract](../signal-contract.md)).

| Harness | File | Reports |
| --- | --- | --- |
| `pi` | [`fleet-pi.ts`](../../../crates/fleet-runtime/src/assets/fleet-pi.ts), passed with `-e` | `session_start` as `idle`, `before_agent_start` as `prompt`, `agent_start` as `working`, `agent_settled` as `idle`, each with pi's session id |
| `opencode` | [`fleet-opencode/`](../../../crates/fleet-runtime/src/assets/fleet-opencode/index.js), an OpenCode 2 plugin directory named in `OPENCODE_CONFIG_CONTENT` | its terminal UI's start as `idle`; each user prompt as `prompt`; `working` while any session executes; `blocked` while a permission or a question is open; `idle` when every session ends |
| `kilo` | [`fleet-kilo/`](../../../crates/fleet-runtime/src/assets/fleet-kilo/index.js): a server plugin named in `KILO_CONFIG_CONTENT`, and a terminal UI config named in `KILO_TUI_CONFIG` that names its TUI plugin | its terminal UI's start as `idle`; each user prompt as `prompt`; `working` while any session is busy; `blocked` while a permission, a question, a suggestion or a network request is open; `idle` when every session is idle |
| `omp` | [`fleet-omp.ts`](../../../crates/fleet-runtime/src/assets/fleet-omp.ts), passed with `-e` | `session_start` as `idle`, `before_agent_start` as `prompt`, `agent_start` as `working`, `blocked` while a tool waits on its approval, and an `agent_end` that will not continue as `idle`, each with omp's session id |
| `qwen` | [`fleet-qwen.json`](../../../crates/fleet-runtime/src/assets/fleet-qwen.json), a settings file named in `QWEN_CODE_SYSTEM_DEFAULTS_PATH` | `SessionStart`, `Stop` and `StopFailure` as `idle`, `UserPromptSubmit` as `prompt`, `PreToolUse`, `PostToolUse` and `PostToolUseFailure` as `working`, `PermissionRequest` as `blocked`, each with qwen's session id |
| `copilot` | [`fleet-copilot/`](../../../crates/fleet-runtime/src/assets/fleet-copilot/hooks/hooks.json), a plugin directory passed with `--plugin-dir` | `sessionStart` and `agentStop` as `idle`, `userPromptSubmitted` as `prompt`, `preToolUse`, `postToolUse` and `postToolUseFailure` as `working`, a `notification` of a permission prompt or a question as `blocked`, each with Copilot's session id |

- pi asks a person nothing of its own: its hooks report no `blocked`. pi
  reports `idle` at `agent_settled`, not `agent_end`: after a run ends, pi
  may still retry, compact or take a queued message.
- pi asks to trust a directory with project resources (`.pi`, `.agents`,
  in it or a parent) before it loads them. `--approve` trusts the project
  for this run only, as Codex's launch override does.
- opencode runs its own server (`--standalone`). The shared background
  service was started with another environment: it would load neither
  Fleet's plugin nor the session's signal file.
- opencode's server loads before its terminal UI takes input, and a brief
  typed then is lost. So the plugin's TUI part reports the start, not its
  server part.
- An opencode subagent runs in a session of its own, with a parent. Its
  prompt is not a prompt to the agent, and its session is not the
  conversation.
- A Task's own `OPENCODE_CONFIG_CONTENT` replaces Fleet's, as every Task
  variable replaces the profile's: that session reports nothing.
- kilo merges `KILO_CONFIG_CONTENT` and the file `KILO_TUI_CONFIG` names
  with the user's and the project's config. kilo runs its server in its own
  process (`KILO_NO_DAEMON=1`): a running `kilo daemon` was started with
  another environment, and a terminal UI that attaches to it loads neither
  Fleet's server plugin nor the session's signal file.
- kilo's server, as opencode's, loads before its terminal UI takes input.
  So its TUI plugin reports the start, and a subagent's prompt and session
  are skipped as opencode's are.
- kilo runs one event's handler without waiting for the one before it. The
  plugin sends one signal at a time, in order: two `fleet signal` processes
  started together may append in either order. omp's extension does the
  same.
- An omp subagent runs in omp's process and loads the same extensions, in
  a session of its own and with no UI. Its events are skipped: they are not
  the agent's.
- omp shows a setup wizard at its first interactive start. Fleet never
  answers it, as it never answers pi's trust question: `OMP_SKIP_SETUP=1`
  skips it.
- qwen merges the hooks of its system defaults file with the user's, the
  project's and the system settings file's hooks.
  `QWEN_CODE_SYSTEM_DEFAULTS_PATH` replaces the path of the system defaults
  file (`/etc/qwen-code/system-defaults.json` on Linux): a Fleet session does
  not read the distribution's defaults. For example, Arch's package turns
  qwen's auto-update off there, and a Fleet session does not get that
  setting.
- The system settings file (`/etc/qwen-code/settings.json` on Linux) keeps
  its path, and an operator's settings there apply. Fleet does not name
  `QWEN_CODE_SYSTEM_SETTINGS_PATH`: qwen derives the defaults path from that
  file's directory, so the variable would hide both files.
- qwen writes a settings file of an older version again, migrated. Fleet's
  file has qwen's current version (`$version` 4).
- qwen's `Notification` hook is not used: qwen sends `idle_prompt` while its
  approval dialog opens, inside a turn.
- A turn that qwen cancels, a denied approval included, ends with no hook.
  The agent stays `attention` or `working` until its next prompt.
- Copilot loads a `--plugin-dir` plugin beside the user's plugins and the
  hooks in its own `hooks/` directory.
- Each Copilot hook has two forms: a POSIX shell command (`bash`) and a
  PowerShell command (`powershell`), which Copilot runs on Windows. Each
  form does nothing where `FLEET_SIGNAL_FILE` is unset, and exits 0 when
  `fleet` is missing. No Windows run has checked the PowerShell form yet.
- Copilot runs `permissionRequest` for every permission check, an allowed
  one included. So its hooks report `blocked` only from the notification
  that a person is asked: `permission_prompt` or `elicitation_dialog`.
- Copilot starts its session at its first message, and reports nothing
  before it, a resumed session included. Before that report, the `exec`
  kind reads its screen: the bare `❯` between two rules, the cursor after
  it and the `/ commands` footer under it, with Copilot in the foreground,
  is ready and trusted. Copilot asks its folder trust before it shows the
  composer, and that dialog is Untrusted. The brief is Copilot's first
  message.
- Copilot's npm package runs as `node`, which leads its process group. So
  `node` in the foreground counts as Copilot, and the screen tells it apart.
- A turn that Copilot cancels, a denied approval included, ends with no
  hook. So does a turn that fails, for example on a model that cannot be
  reached: Copilot runs only `errorOccurred`, once per retry, and marks each
  one recoverable. The agent stays `attention` or `working` until its next
  prompt.

Kimi Code reads hooks from its own `config.toml` only. Its hooks are a
block that `fleet integration install kimi` appends to that file
([installed integrations](../integration.md)). They report `SessionStart`,
`Stop`, `StopFailure` and `Interrupt` as `idle`, `UserPromptSubmit` as
`prompt`, `PreToolUse` and `PermissionResult` as `working`, and
`PermissionRequest` as `blocked`, each with Kimi's session id.

- Kimi starts its session at its first message, and reports nothing
  before it. Before that report, the `exec` kind reads its screen: the
  empty composer, the cursor in it and the `context:` footer under it,
  with Kimi in the foreground, is ready and trusted (Kimi asks its folder
  trust before it shows the composer). The brief is Kimi's first message.
- Kimi's prompt is a list of parts. `fleet signal` reads the text of each
  part as one prompt.

The `exec` runtime kind and the fake runtime run the profile's argv.

#### Profile format

A file `<config dir>/harnesses/<any name>.toml` replaces the bundled
profile of the same `name`, or adds a harness. The
[bundled profiles](../../../crates/fleet-api/src/harness/bundled.rs) are
complete examples.

```toml
name = "stub"                  # the harness name a Task gives
program = "stub-agent"         # the program the launch argv starts
aliases = []                   # other names for the same harness
authority = "full"             # full | partial | session | none

[launch]
args = []                      # after the program: the hooks, and more
env = { STUB_HOOKS = "on" }    # under the Task's own environment
add_dir = "--add-dir"          # one per other directory; omit for none

[resume]                       # omit for a fresh start on each revive
args = ["{program}", "--resume", "{conversation}", "{launch_args}"]

[trust]
mode = "unknown"               # launch-override | dialog | unknown
args = []                      # launch-override only; {root} is replaced
settings = []                  # the agent's settings folders in a repository
changed_args = []              # in place of args when the branch changed them

[payload]                      # read by `fleet signal`
prompt = ["prompt", "input-messages"]
conversation = ["session_id", "thread-id"]
paste = "pasted_content"       # omit when the agent does not wrap a paste
command_prefix = "/"           # omit when the agent has no typed commands

[screen]
rules = "codex"                # a bundled rule set; omit for the set named as the profile

[inbox]                        # the agent's own inbox; omit to type every message
address = "STUB_INBOX"         # a variable of the hooks' that `fleet signal` reports
args = ["stub-agent", "post", "{address}", "{text}"]

[telemetry]                    # the agent's own OpenTelemetry; omit for none
env = { STUB_OTEL_ENDPOINT = "{endpoint}", OTEL_RESOURCE_ATTRIBUTES = "{resource}" }
args = []                      # after the launch arguments; never {headers}

[login]                        # the agent's login plug; omit for none
warn_days = 10                 # days before the login ends to warn; needs json.ends_at

[login.check]                  # a cheap local check, run every 5 minutes
args = ["stub-agent", "auth", "status"]
json = { logged_in = "loggedIn", ends_at = "expiresAt" }  # or logged_in and logged_out
# logged_in = { exit = 0, says = "Logged in" }
# logged_out = { exit = 1, says = "Not logged in" }

[login.failure]                # a turn that failed on the login; needs [login.probe]
field = "error"                # the hook payload's field
values = ["authentication_failed"]

[login.probe]                  # a real minimal request that proves the login works
args = ["stub-agent", "-p", "Reply with OK."]

[install]                      # only for an agent that takes no hooks at launch
version = 1                    # a greater one makes an installed integration outdated
dir_env = ["STUB_AGENT_HOME"]  # the agent's variables for its config dir; the first set wins
dir = "~/.stub-agent"          # else this; `~/` is the home directory
windows = false                # true only when the hooks are checked on Windows

[[install.files]]              # a file Fleet owns whole
path = "hooks/fleet.json"      # inside the config dir
text = '{"version":{version}}' # `{version}` is install.version

[[install.blocks]]             # a block Fleet appends to a file of the user's
path = "config.toml"
text = "..."
comment = "#"                  # what starts a comment line there
```

- `authority` says what the hooks report: `full` reports working, idle and
  blocked; `partial` reports some states; `session` reports the
  conversation only; `none` has no hooks.
- In `[launch]` and `[resume]`, `{asset:<name>}` is the path of the file
  or directory `<name>` that Fleet ships, under `harness-assets/` in its
  data dir, with `/` separators. A data dir whose path holds a double
  quote or a control character stops each command that starts sessions:
  opencode's config names the file inside a JSON string.
- In `[resume]`, `{program}` is the launched program and `{conversation}`
  the reported conversation. The argument `{launch_args}`, alone, is every
  launch argument after the program.
- In `[trust]`, `{root}` is the trust root, escaped for a double-quoted
  string. A root with a control character fails the spawn.
- `[inbox]` hands an inbox entry to the agent's own inbox instead of its
  composer. `fleet signal` reports the value of the `address` variable in
  the hook. In `args`, `{program}` is the profile's program,
  `{conversation}` the reported conversation, `{address}` the reported
  address and `{text}` the entry. An entry goes out typed while an argument
  names a value no hook reported since the last start. The brief is always
  typed. Claude Code's address is its messaging socket, which
  `fleet inbox-post` writes to; Codex's entry goes to `codex queue`.
- `[payload] command_prefix` names the start of an agent command, such as
  Claude Code's `/compact`. A command is the prefix, then a name that does
  not hold the prefix, then the end of the text or whitespace. `/compact`
  and `/review 12` are commands. `/tmp/x is full` is not.
- A brief, an entry or a note that is a command is always typed, never
  posted to `[inbox]`. Fleet does not wait for a prompt report of it.
  Claude Code runs no command that reaches its messaging socket, and its
  built-in commands report no prompt
  ([#2087](https://github.com/Thurbeen/thurbox/issues/2087)).
- An omitted `[payload]` list is the default one, shown above.
- `[payload] paste` names the tag that the agent puts around a pasted
  text. `fleet signal` then also reports the text inside that wrapper. The
  runtime types a brief as a bracketed paste. Claude Code 2.1.325 gives its
  prompt hook that paste inside `<pasted_content id="…">` tags.
- With a paste tag, `fleet signal` also reports the loose digest of a prompt
  that holds the tag anywhere: the digest of the prompt without those tags
  and without whitespace. Claude Code 2.1.327 can take the start of a long
  paste as typed text and wrap only the rest.
- An unknown key is an error. Each command that reads the profiles stops,
  and names the file.
- Fleet never starts a harness that no profile names. Its Task does not
  spawn, revive, resume or restart. It gets `NeedsAttention/HarnessUnknown`,
  and Fleet tries again each second. When a profile names the harness, the
  Task starts and the condition clears.
- `[screen] rules` names a bundled rule set, which must exist. Omitted, the
  profile uses the set of its own name, when Fleet ships one.
- `[login]` is the agent's login plug, which the
  [Login controller](login.md#the-plug) runs. The check reads JSON, with a
  boolean field and an optional RFC 3339 end time, or an exit code with
  words that stdout or stderr holds. An answer it cannot read is blind,
  never logged out. Each failure value has lowercase letters, digits and
  `_` only.
- `[install]` is what `fleet integration install` writes
  ([installed integrations](../integration.md)). Each path is inside the
  config directory, and each is listed once.
- `[telemetry]` is used only when Fleet exports its own telemetry, the
  Task does not set `agentTelemetry` to `false`, and the Task's environment
  names no OTLP endpoint of its own
  ([coding agents](../../observability.md#coding-agents)). Fleet replaces
  `{endpoint}` with its collector's base URL, `{protocol}` with
  `http/protobuf`, `{headers}` with `OTEL_EXPORTER_OTLP_HEADERS`, and
  `{resource}` with `service.name=<name>,fleet.task=<Task>,fleet.uid=<uid>`.
  A variable that names `{headers}` is left out when Fleet has no headers.
  An argument may not name `{headers}`: a header can be a secret, and an
  argument list is visible to each user of the machine. The Task's own
  environment wins over each variable.

#### Screen rules

A screen rule reads an agent's state off its screen: the text and title the
runtime's `capture` returns. It is the second source of `agentState`, below
the hooks ([agent state](../contracts.md#agent-state)). Fleet ships one rule
set per agent whose screens it captured: `claude`, `codex`, `copilot`,
`opencode` and `pi`
([bundled rule sets](../../../crates/fleet-api/src/screen/bundled.rs)). A
harness that no profile names uses the set of its name.
A harness with no hooks and no rule set, such as a shell, has no agent state
to report: its Task gets no `activity`, so only an agent can be unknown.

```toml
[[rule]]
id = "action-required"         # reported as `<set>/<id>`
state = "blocked"              # working | idle | blocked
priority = 900                 # the highest match wins; the first listed on a tie
region = "osc_title"           # bottom_lines(<n>) | whole | osc_title
contains = ["Action Required"] # every string is in the region
# all = [<matcher>, ...]       # every matcher holds
# any = [<matcher>, ...]       # at least one matcher holds
# not = <matcher>              # the matcher does not hold
```

- `bottom_lines(<n>)` is the last `n` lines of text, after the blank rows
  under them are dropped.
- A matcher is a table of `contains`, `all`, `any` and `not`, read on the
  rule's region. A rule gives at least one of them.
- An unknown key, region or state is an error.
- Each bundled rule is checked against a real screen of its agent: the
  fixtures under `crates/fleet-api/tests/fixtures/screens/`, run by
  `crates/fleet-api/tests/screen_rules.rs`. A rule that no fixture shows
  fails that test.

### Deletion protocol

The [store](../../../crates/fleet-store/src/lib.rs) adds `fleet.dev/release` at
Task creation. `fleet delete` marks the Task, then reconciliation takes over.
No session ever spawned means nothing needs releasing. If a spawn was
interrupted before its receipt, the controller first looks up its key so it
cannot orphan an unknown session.

`fleet attach` and `fleet shell` on a Task being deleted exit 3 and say so,
with or without `--wake`. They suggest no wake.

For a recorded session, the controller requires Known at-rest or readable
absence before planning Release. The finalizer remains while release is failed or ambiguous. It is removed
only after Known Released, or when there is no session to release.

After Known Released, the finalizer also waits for the session's event
outbox: the manager's ingest must find no whole line left to read
(`outbox_drained`). A line still to ingest keeps
`Released=False/OutboxDraining` with no limit. An outbox that cannot be
read keeps `Released=Unknown/OutboxUnread` for `RELEASE_GRACE_MS` (5
minutes) from the first pass that could not read it: the condition's
`lastTransitionTime` while its reason is `OutboxUnread`. A pass that reads
the outbox changes the condition, and so starts that time again. Then its unread lines are given up,
and the release ends with `Released=True/OutboxGivenUp`. See
[Board](../resources/board.md#publishing-from-a-session).

When the runtime made the workspace, the release is followed by
`CleanWorkspace`, the runtime's `stop` with `release`:

- The finalizer stays until the clean has a `Deleted` receipt.
- A failed or unknown clean is repeated after each wait. Three raise
  `NeedsAttention/CleanFailed`.
- A Task deleted before its `workspace` call has a Known receipt releases
  the workspace key without making anything: a release of nothing is
  harmless. The
session and its conversation/workspace may be deleted by the runtime, so a
worker result does not itself authorize release before Task deletion.

See [implementation and tests](#implementation-and-evidence) for the
fault, lease-loss and identity regressions that exercise these paths.

## Task controller interface

The controller is a pure decision function. The manager owns I/O, persistence
and process execution. The [state machine](#task-state-machine) defines how the
values below change the Task; the [resource](../resources/task.md) defines the external
JSON fields.

### Controller API

Source: [TaskController](../../../crates/fleet-controllers/src/task.rs) and
[plan types](../../../crates/fleet-api/src/plan.rs).

```rust
pub struct TaskInput<'a> {
    pub task: &'a Object,
    pub observations: Observations,
    pub now: Millis,
}

pub fn probes(&self, input: &TaskInput<'_>) -> Result<Vec<Probe>, StoreError>;
pub fn reconcile(&self, input: &TaskInput<'_>) -> Result<Plan, StoreError>;
```

The two methods belong to `TaskController`. `task` is the stored object,
including metadata, spec and status. `now` is Unix time in milliseconds,
supplied by the manager's `Clock`. Missing status decodes to the default
Pending state; malformed typed spec or status returns `StoreError::Invalid`.
Neither method reads the clock, disk, environment or runtime itself.

The manager starts with empty observations, asks `probes`, performs those
probes through `Runtime`, then calls `reconcile` with their answers. It skips
Tasks with a future `status.notBefore` before asking for any probe. It also
skips a Concluded Task whose inbox is empty, unless one of these holds:

- The Task is being deleted.
- Its session recheck is due: `status.sessionCheckedAt` is absent or 5
  minutes old.
- Its session may be paused, or a pause or resume waits for its outcome.
- `WorkspaceTrusted` is False: its agent asks whether to trust the workspace.
- Its agent was resumed, revived or restarted less than one minute ago, and no
  hook of a harness with `authority = "full"` has reported since.

#### Requested probes

| Task state | Probes |
| --- | --- |
| Pending, `dispatch: false` | None. |
| Pending, `dispatch: true` | `Host { host }`; `FindWorkspace { host, key, urls, settings }`, the `workspace` call again, while one has no Known receipt. |
| Spawning | `Find { host, key }`. |
| Spawned | `Find`; `Lost`, `WorkspaceTrust` and `Ready` for the recorded session; `BriefDelivered` when a brief intent exists without a known receipt, else the inbox probes below. |
| Briefed, no worker result for `status.brief.generation` | `Find`; `Lost`; `Paused`; `WorkspaceTrust` while the trust is unsettled; the delivery probes below; `Activity` when the session may be paused. |
| Concluded, an inbox entry to deliver | `Find`; `Lost`; `Paused`; `WorkspaceTrust` while the trust is unsettled; the delivery probes below. |
| Concluded, session recheck due | `Find`. |
| Concluded, `WorkspaceTrusted` False, agent started again less than one minute ago without a report, session may be paused, or a pause or resume in flight | `Find` when the recheck is due; `Lost`; `Paused`; `WorkspaceTrust` while the trust is unsettled; `Activity` when the session may be paused. |
| Concluded otherwise, or Stalled | None. |
| Deleting, regardless of phase | `Find`; `AtRest` when a session is recorded. |

The inbox probes, for the oldest entry not given up on: `Ready` for the
recorded session, and `BriefDelivered` under the entry's key when it was
sent without a known receipt. The delivery probes are the same probes for
the catch-up note while one is owed, and the inbox probes otherwise. A
session may be paused when the conditions in
[pausing an idle session](#pausing-an-idle-session) hold,
apart from its activity. The trust is unsettled while `WorkspaceTrusted` is
False, and until the hooks of a harness with `authority = "full"` report.
For any other harness it is always unsettled.

`Observations` holds `host`, `find`, `ready`, `workspace_trust`,
`brief_delivered`, `at_rest`, `lost`, `paused`, `activity`, `signals` and
`workspace`. The manager answers `Activity` from the signal port, with the
activity and the whole report (`signals`); the probe is also asked while a
send waits for its prompt proof.
Each is optional: `None` means no answer was supplied, not a negative answer.
Each supplied answer is an [Observation](../../../crates/fleet-api/src/observation.rs):

| Value | Meaning | Safe inference |
| --- | --- | --- |
| `Known(true)` / `Known(false)` | A probe answered yes / no. | Use that specific answer for that specific probe. |
| `Known(Some(SessionRef))` | A readable lookup found a session under the key. | Adopt it while spawning; afterward compare it with recorded identity. |
| `Known(None)` from `find` | A readable lookup proved the key absent. | Handle absence; do not confuse it with an unreadable lookup. |
| `Unknown { why }` | A timeout, unreadable answer or ambiguous outcome. | Retain uncertainty and report why; never infer absence or success. |

#### Returned plan

```rust
pub struct Plan {
    pub status: Option<serde_json::Value>,
    pub effects: Vec<Effect>,
    pub remove_finalizer: Option<String>,
    pub delete: bool,                 // other controllers; TaskController leaves it false
    pub delivery: Option<DeliveryReceipt>,
    pub appends: Vec<InboxEntry>,     // other controllers; TaskController leaves it empty
    pub creates: Vec<Create>,         // other controllers; TaskController leaves it empty
}
```

| Field | Contract |
| --- | --- |
| `status` | Desired typed Task status serialized as JSON, including every new effect intent; `None` means unchanged. The worker-owned `result` and the unowned `inbox` are passed back as read. |
| `effects` | Ordered effects, each with a deterministic key and `Action`. The controller does not execute them. |
| `remove_finalizer` | Request to remove `fleet.dev/release` after the status and effects; present only for a deleting Task whose release is established. |
| `delivery` | An inbox entry proven delivered: `{key, at, recovered, deliveredVia, mayHold}`. `deliveredVia` is the runtime's route, when the send named one: `inbox` for the agent's own inbox, `input` for typed text. `mayHold` is true when that route can hold the text behind an approval dialog; it raises no attention. The manager writes it with `status` as one record-and-remove mutation: the receipt into `status.deliveries`, the entry out of `status.inbox`. |

TaskController plans the actions `Spawn(SpawnSpec)`, `Submit { session, text }`, `Brief { session,
text }`, `Release { session }`, `Revive { session }`, `Pause { session }`
and `Resume { session }`. SpawnSpec carries `host`, `key`, `harness`,
`workspace` (the Task's `dir` or `repositories`), optional `model`, the
private environment map and `environmentFrozen`. The
manager injects frozen values and prevents model-variable remapping before
performing a spawn; environment values are not persisted in effect intents.
`SessionRef` carries `id`, `host` and `key`; a later session
reusing a key does not inherit readiness or at-rest proof for the recorded id.

### Manager execution protocol

Source: [Manager](../../../crates/fleet-manager/src/lib.rs).

1. Acquire the manager lease and list Tasks. A list that is Unknown is not
   treated as an empty list.
2. For each due Task, renew the lease. For a dispatched Task with reusable
   configuration/environment, resolve or recover its private launch snapshot
   and persist its public identity before runtime probes/effects. Request and
   perform probes, renewing before each probe, then call the pure controller.
3. CAS-write planned status against the resourceVersion read, through the
   record-and-remove mutation when the plan carries a delivery. This
   persists intents before effects. A conflict drops this plan; no effect
   runs from it.
4. Renew before each effect, perform it, then persist its receipt. On a
   receipt conflict, reread current status and retry that receipt write so a
   concurrent worker result is preserved.
5. If requested, remove the finalizer with CAS and the current lease. The
   store removes the deleting record when no finalizers remain.
6. Repeat passes while changes or conflicts occur, up to `max_passes`, then
   release the lease when still owned. An idle report means no change in the
   last pass; it is not proof that every Task concluded.

`Manager::run(RunOptions)` returns `Result<RunReport, StoreError>`.
`RunOptions` holds `max_passes` and `lease_ttl`. The report carries counts,
`idle`, per-Task `errors` and `unknowns`. Lease loss ends the run; other
per-Task errors are reported rather than counted as successful progress.

`Manager::serve(RunOptions, wait)` retains one lease across bounded sweeps.
The edge supplies the wait/shutdown callback; controller scheduling still uses
persisted `notBefore`. `fleet up` supplies native signal handling and polling,
prints changed errors/unknowns, and stops on lease loss. A normal stop releases
the lease; a crashed process leaves an expiring lease. Neither stop deletes
Tasks or sessions. Bootstrap Task creation uses the manager's `ensure_task`
verb, retaining an existing Task's immutable inputs and identity.

The CLI's default lease is at least 30 seconds and twice the longest
operation bound of the configured ports (runtime, forge, gateway, plugins).
An explicitly supplied lease must be at least twice that bound, because a
renewal writes the lease only once half of it or less is left. A file-store
lease fences store writes and checks before effects; it cannot cancel an
external action already started. Recovery relies on stable runtime keys.

### Runtime port

Source: [Runtime](../../../crates/fleet-api/src/runtime.rs). Every call acts on
one Session, defined in [session](../../../crates/fleet-api/src/session.rs):
the agent a Task owns, named by `SessionRef`. All session operations
return `Observation<T>`; a refused effect is
`Known(EffectOutcome::Failed { why })`, distinct from an Unknown outcome.

| Method | Input | Answer |
| --- | --- | --- |
| `operation_bound` | None | Worst-case duration of one session operation, including timeout and cleanup grace, in milliseconds. |
| `prepare_execution` | Resolved execution | The execution to freeze, unchanged by default, or Unknown. |
| `env_source` | Explicit file/command source | Bounded manager-local JSON string map, or redacted Unknown. |
| `host` | Host name | Whether the runtime can reach it. |
| `spawn` | `SpawnSpec`, with `ready` when the runtime made the workspace | `Spawned { session, adopted }`, `TrustUnmapped { harness }` for a harness it knows no workspace-trust interface for, or Failed/Unknown. |
| `find` | Host and session key | Optional session under that key, or Unknown. |
| `ready` | `SessionRef` | Whether the session's agent can take a message now. A working turn can take one; a dialog that holds the agent cannot. |
| `workspace_trust` | `SessionRef`, the Task's workspace and the `ready` workspace Fleet made, if any | `Trusted { how }`, `Untrusted { gap, why }` with gap `Unsupported` or `Mismatch`, or Unknown. |
| `deliver` | As `brief`, with the argv of the agent's own inbox and the harness's screen rules, both optional | As `brief`, or `Held { why }`: the text had to be typed, and the screen showed a dialog. Nothing was typed. |
| `brief` | Session, text and intent key | `Delivered { already, via, may_hold }`, `Queued { why }`, or Failed/Unknown. `via` names the runtime's route. `may_hold` is true when the route can hold the text behind an approval dialog. `Queued` means the runtime kept the text where its agent does not read it. |
| `submit` | Session and the brief's text | `Delivered` after it pressed Enter on a composer that holds the text, `Failed` when the screen does not show that and nothing was pressed, or Unknown. |
| `brief_delivered` | Session and intent key | Whether that brief was delivered, or Unknown. |
| `at_rest` | `SessionRef` | Whether it is safe to release that recorded session, or Unknown. |
| `release` | `SessionRef` | `Released` if deleted or proven absent, or Failed/Unknown. Repeating a completed release is a no-op. |
| `lost` | `SessionRef` | Known true only when the runtime holds the session and proves its agent's window gone, and nobody stopped it. Known false for a running or stopped session. |
| `revive` | `SessionRef` and the reported conversation | `Revived` after the runtime started the lost session's agent again in its own workspace and conversation, under the same identity, or Failed/Unknown. A running session is left alone, so a repeat is harmless. |
| `paused` | `SessionRef` | Known true when the runtime holds the session with its agent stopped, by Fleet or anyone else. Known false for a running or lost session. Unknown on a runtime that cannot pause, so Fleet never pauses there. |
| `pause` | `SessionRef` | `Paused` after the runtime stopped the agent and kept its row, workspace and conversation, or Failed/Unknown. A stopped session is left alone. |
| `resume` | `SessionRef` and the reported conversation | `Resumed` after the runtime started the stopped agent again in its own workspace and conversation, under the same identity, or Failed/Unknown. A running session is left alone, so a repeat is harmless. |
| `create_dir` | Host and directory | `Ok(true)` when made, `Ok(false)` when it existed, `Err` with why, or Unknown. Used for a conversation Task's thread directory. |
| `remove_dir` | Host and directory | `Ok(())` when removed or absent, `Err` with why, or Unknown. |

The exec adapter runs each call as one bounded `<program> <verb>` of the
[runtime protocol](../../runtime/README.md#the-runtime-protocol) through
`fleet-exec`. Its session key and id are `<keyPrefix>.<uid>`, so a restart
keeps the id. `brief` is `input` of the text with a submit, answered as
`Delivered` with the route `input`, which may hold the text behind a dialog.
The adapter cannot read a brief back: `brief_delivered` is Unknown, and the
agent's prompt hook proves the delivery. `lost` is a key whose process
exited. A key the runtime no longer holds is Unknown, since a `stop` also
leaves none. `revive` and `resume` start the harness profile's resume argv
under the same key. A running agent is at rest once its hooks last
reported idle. A running agent whose hooks last reported working or blocked
is busy. An exited, paused or absent one is at rest. `release` is
`stop` with `release: true`. `pause` is the runtime's `pause` verb, and
`paused` is an `inspect` that answers `paused`, when the runtime's
`manifest` declares the verb. On any other runtime, `paused` is Unknown and
`pause` fails.

The fake adapter provides persisted sessions and faults without starting an
agent. Explicit provider commands still run through the same bounded executor
with either adapter; command resolution requires a lease above 20000 ms and
renews it per source. Both implement the same port; neither is called from
pure code.

#### Workspace calls

Source: the [runtime port](../../../crates/fleet-api/src/runtime.rs). The
runtime makes every workspace (see the [workspace
contract](../contracts.md#workspace-contract), which states the rules).

| Method | Input | Answer |
| --- | --- | --- |
| `workspace` | Host, workspace key, the Task's URLs and the harness's settings folders | `Materialized { workspace, adopted }`, `Unsupported { url }`, or Failed/Unknown. |
| `find_workspace` | Host, workspace key, the Task's URLs and the harness's settings folders | The same call again, which is idempotent: the whole workspace, `Known(None)` when the runtime made none, or Unknown. |
| `release_workspace` | `WorkspaceRef` | `Deleted`, also for a workspace already gone, or Failed/Unknown. |

The controller asks `FindWorkspace` only while a `workspace` call has no
Known receipt. The manager performs `Materialize` and `CleanWorkspace` as it
performs a spawn: intent first, then the effect, then the receipt.

#### Workspace trust

Workspace trust is an agent's own gate on a folder's project settings. It is
not a permission policy, and it approves no tool action. The controller sees
only the port's answer and knows no harness.

- `Trusted` lets the brief proceed to the readiness check.
- `Untrusted` holds the brief and asks a person, with the adapter's `why`
  and the advice to open the Task's terminal.
- Unknown holds the brief. It asks nobody, because it proves nothing.

The exec adapter reads the agent's signals, then its screen. The
[runtime contract](../contracts.md#workspace-trust) lists what each answer
proves. The fake adapter answers from each session's
`trusted` flag and its `workspaceTrust` fault.

### Store port and write ownership

Source: [Store](../../../crates/fleet-api/src/store.rs) and
[worker verbs](../../../crates/fleet-manager/src/verbs.rs).

| Writer | May change | Required fencing |
| --- | --- | --- |
| `apply` | New served resources, labels and permitted spec changes; request deletion. Never `spec.amendments`. | Store validation, exclusive creation or resourceVersion CAS for spec updates. |
| `worker` | `status.result` through `record_result` | Current resourceVersion, `status.brief.generation`, no amendment waiting, and the output types declared up to that generation. |
| `cli` | Appends to `status.inbox` through `send`. Appends to `spec.amendments` and `status.inbox` together through `amend_task`. | Current resourceVersion. No lease: the CLI calls a manager verb. |
| `plugin/<name>` | Appends to `spec.amendments` and `status.inbox` together through a plan's `amends[]`, with `amend_task`'s checks. | The Task's `uid`, `ifGeneration`, the plugin's `tasks` scope and live manager lease. |
| `forge-controller` | `status.forge`; appends to `status.inbox`, both through `record_relay` | Current resourceVersion and live manager lease. |
| `task-controller` | Other Task status, `status.deliveries` and the release finalizer; removes delivered `inbox` entries | Current resourceVersion and live manager lease. |

The worker's `status.declared` is written through `declare`, with the same
fencing as `record_result`. `status.inbox` has no owner. It is reached only
through three typed mutations, `append_inbox`, `record_relay` and
`record_delivery`, each named by its caller (`kinds::may_append_inbox`,
`kinds::may_record_relay`, `kinds::may_record_delivery`), with the rules the
store enforces: no duplicate key across `inbox` and `deliveries`, no
`about.revision` at or below the mirror's highest delivered one, no append
while more than 20 entries are still to deliver (entries given up on do not
count) or the Task is deleting, and no
other field of the Task changed by any of them. A plain `update_status` that
changes `inbox` is refused whoever writes it.

The amend mutation is the only write to `spec.amendments` and the only write
that queues an entry with `amends`. `fleet amend` reaches it through
`amend_task`, and a plugin through its plan's `amends[]` verb. In one CAS
write it appends the amendment, increments `metadata.generation` to the
amendment's generation and queues the entry under
`task/<name>/<uid>/amend/<generation>`, with the inbox's checks. It
refuses a deleting or Stalled Task. `update_spec`, and so `apply` and a
plugin patch, refuses any change to `spec.amendments`, and a create refuses a
Task that carries any.

`Store` supplies `get`, `list`, `create`, `update_spec`, `update_status`,
`append_inbox`, `amend_task`, `record_relay`, `record_delivery`, `delete`, `delete_fenced`,
`remove_finalizer`, validation and lease acquire/renew/release.
Private `launch`/`freeze_launch` methods recover or exclusively freeze launch
data under Task UID, separately from resources. Freezing checks Task UID,
resourceVersion and manager lease; final Task deletion removes the snapshot.
Reads return Known/Unknown; writes return values or `StoreError`. The store
checks ownership, CAS and lease tokens at the write boundary, including when
a holder name is reused with a newer token. Lease-free worker writes do not
permit controller fields to change.

### Intent, receipt and recovery keys

| Item | Stable identity / stored fields |
| --- | --- |
| Session key | `<name>.<uid>`; the uid prevents a recreated Task adopting an earlier Task's session. |
| Spawn effect | `task/<name>/<uid>/spawn/<attempt>`. |
| Brief effect | `task/<name>/<uid>/brief`, reused for every permitted send of that one brief. |
| Inbox entry | Its own `key`, reused for every permitted send of it: `task/<name>/<uid>/send/<n>` for `fleet send`, `n` the resourceVersion the append was made against; `task/<name>/<uid>/amend/<generation>` for `fleet amend`; `task/<name>/<uid>/relay/<change uid>/<revision>` for a forge relay; `task/<name>/<uid>/plugin/<plugin>/<key>` for a plugin's append; `task/<name>/<uid>/gateway/<conversation uid>/<revision>` for a chat relay; `task/<name>/<uid>/gateway/child/<child uid>/<item>` for a child's words. |
| Release effect | `task/<name>/<uid>/release/<attempt>`. |
| Intent | Action name, timestamp and generation, stored under the effect key. The brief's receipt records the generation of its intent. |
| Receipt | Action name, timestamp and `Observation<EffectOutcome>`, stored under the effect key. |

An intent without a receipt means the action may have happened. Spawn looks
up its session key, brief and inbox delivery read the delivery journal under
their keys, and release confirms absence or retries after the persisted wait.
Once an inbox entry's receipt is recorded in `status.deliveries`, its
intent, effect receipt and attempt record are removed with it, so a Task's
status stays bounded however many messages it is sent. The
[state machine](#retries-and-recovery) defines each decision.

### The second controller over the Task

The [Forge controller](forge.md#forge-controller-interface) extends this
interface without changing what exists:

- ForgeController has its own due gate (`ForgeController::due`: a
  declaration without an entry, or a following entry whose `notBefore` is
  absent or due) and runs after this controller on each sweep, from a fresh
  read of the Task, owning `status.forge` and appending to `status.inbox`.
  Its plan names no other Task field and adds no finalizer; its one effect,
  `MarkReady`, carries its intent and receipt on the entry, apart from this
  controller's.
- `Probe::Object { kind, name }` is answered by the manager from the store
  before any runtime or forge probe, and `Probe::Whoami { host }` through
  the `Forge` port, cached for the sweep, as `Probe::Change { change }` is for
  the [ChangeRequest controller](change-request.md#changerequest-controller-interface).
  `AtRest` is reused by ForgeController's `workerIdle` predicate. The
  plan's `delete` field, by which that controller retires its own object,
  `creates`, the Tasks ConversationController creates, and `appends`, the
  inbox entries ForgeController lands with its status,
  exist.
- Field managers `ChangeRequestController` and `ForgeController` exist, and
  `Worker` owns `status.declared` as it owns `status.result`.
