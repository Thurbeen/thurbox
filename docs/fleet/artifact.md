# Artifacts and threads

![In: the worker's fleet declare, a person's fleet send. The store: writes the thread and the inbox entry in one write, and sets each thread's state from the declarations. Out: Task status, Readers.](artifact.svg)

## What it is for

An **Artifact** is a plan, a design, a doc or a report that a worker shows
to people. A **thread** is the feedback on one Artifact: a comment, an
answer or a question to the session.

Fleet stores both on the [Task](resources/task.md). The page that shows an
Artifact is a view. No feedback depends on that page, and no feedback
depends on a session that listens.

An Artifact is a declaration, not a resource kind. `fleet apply` does not
take it, and no controller reconciles it. This page is its one
description; the pages of the Task and of the controllers link here.

## Example

```sh
fleet declare design-305 --json '{"kind":"Artifact","id":"design","type":"design","title":"Export pipeline design","revision":2,"summary":"r2: writes go through the queue","source":{"path":"design.md","media":"text/markdown"},"renders":[{"renderer":"page","url":"https://example.test/design"}],"questions":["gate-approval-g1"],"addresses":["t-1"]}'
fleet send design-305 --about design --anchor "writes go through the queue" "Why not a direct write?"
fleet send design-305 --thread t-2 "Then say so in the design."
fleet declare design-305 --json '{"kind":"Comment","id":"re-t-2-1","thread":"t-2","text":"Added to section 3.","resolves":true}'
```

1. The worker declares revision 2 of the Artifact `design`. The revision
   settles the thread `t-1`.
2. A person comments on a sentence of it. Fleet opens the thread `t-2`.
3. The person continues the thread.
4. The worker replies and settles the thread.

## The Artifact declaration

The worker declares an Artifact with `fleet declare TASK --json`, as it
declares every fact. Fleet appends it to the Task's `status.declared`.

| Field | Required | Meaning |
| --- | --- | --- |
| `kind` | yes | `Artifact`. |
| `id` | yes | The key of the Artifact in the Task. It holds only letters, digits, `.`, `_` and `-`. Every revision has the same `id`. |
| `title` | yes | The title that people see. Not blank. |
| `revision` | yes | A whole number from 1. |
| `type` | no | A label without white space: `plan`, `design`, `doc` or `report`. Fleet's behaviour does not depend on it. |
| `summary` | no | What the revision holds, or what it changes. Fleet quotes it to the parent Task. |
| `source` | no | The content: `path`, a file in the workspace, and `media`, its media type. |
| `renders` | no | The views of the content, each `{renderer, url}`. A view needs a `url`. Fleet does not know a renderer. |
| `questions` | no | The ids of the declared Questions that belong to the Artifact. |
| `addresses` | no | The ids of the threads that this revision settles. |

`fleet declare` checks `id`, `title`, `revision`, `type`, `renders` and
`addresses`. It refuses a thread id in `addresses` that the Task does not
have. Fleet reads `summary` and each render's `url` for the parent Task,
and no other field.

A new revision is the same `id` declared again with a higher `revision`.
`fleet declare` refuses a revision that is not higher than the last one.
The same declaration given twice is a no-op. `status.declared` keeps every
revision. The highest revision is the current one.

A Question that belongs to an Artifact is an ordinary Question.
`fleet send TASK --answers ID TEXT` answers it, and `status.answered`
records the answer.

## Threads

A person, or the parent Task, sends feedback with `fleet send`. The
worker replies with a declaration.

| Verb | Writer | Meaning |
| --- | --- | --- |
| `fleet send TASK --about ID[@REVISION] [--anchor QUOTE] TEXT` | `cli` | Comment on an Artifact, or ask its session about it. Opens the thread `t-<n>` on the current revision, or on the revision named. `--anchor` quotes the text that the message is about. Refused when the Task declared no Artifact with that id and revision. |
| `fleet send TASK --thread ID TEXT` | `cli` | Continue a thread. The thread is `open` again. Refused when the Task has no such thread. |
| `fleet declare TASK --json '{"kind":"Comment","id":…,"thread":"t-1","text":…}'` | `worker` | Reply in a thread. The Gateway relays the Comment as it relays every Comment. `"resolves": true` settles the thread. Refused when the Task has no such thread. |
| An Artifact revision with `addresses` | `worker` | Settle each thread that the revision lists. |

`--about` and `--thread` do not combine with `--answers`. `--anchor`
needs `--about`. `fleet send` prints the thread id, and `--json` prints
the inbox entry with its `thread` field.

Fleet reads no comment from a renderer. A comment on a Claude Artifact
[cannot wake a paused session](controllers/task.md#claude-artifact-watches).

### The thread record

The store writes the message in `status.threads` and the inbox entry in
`status.inbox` in one write. The thread keeps the message after the entry
is delivered and removed.

| Field of `status.threads["t-<n>"]` | Meaning |
| --- | --- |
| `artifact` | The `id` of the Artifact. |
| `revision` | The revision that the thread is on. |
| `anchor` | The quoted text, when the first message gave one. |
| `state` | `open`, `replied` or `resolved`. |
| `messages` | Each message from a person: `key`, the inbox entry that carried it; `from`; `at`, in Unix milliseconds; `text`, as written; and `declared`, how many declarations the Task had then. |

The inbox entry has a `thread` field: `id`, `artifact`, `revision`,
`anchor` and `text`. The entry's own `text` is what the session reads. It
names the thread, the Artifact, the revision and the anchor
([quoted](controllers/forge.md#quoted-text)) before the message, and it ends with the declaration that replies.

### States

The store sets the state of each thread from the declarations made after
the thread's last message. It does this on the append, on every Task
status write, and on a retry or a drop. No status write may change
`status.threads`.

| State | Meaning |
| --- | --- |
| `open` | The worker owes a reply. No declaration after the last message names the thread. Delivery of the entry does not change the state. |
| `replied` | A Comment after the last message names the thread. The person can answer with `--thread`. |
| `resolved` | A Comment after the last message names the thread with `"resolves": true`, or an Artifact revision after it lists the thread in `addresses`. |

A thread stays on a Concluded Task and on a Task whose session is gone,
in the state it had.

### Limits and removed entries

- A Task holds at most 200 threads. A thread holds at most 50 messages.
- A message is at most 4000 bytes. An anchor is at most 4000 bytes.
- `fleet send --drop KEY` removes the message of an entry given up on
  from its thread. A thread with no message left is `resolved`. Its id is
  not used again.
- `fleet send --retry KEY` keeps the message under the new key.

## What a parent receives

The [Gateway controller](controllers/gateway.md#children) relays each
revision of a child's Artifact into the inbox of the parent Task, from
`gateway/child/<child>`. The entry holds the title, the summary, the URL
of each render and the command that comments on that revision:
`fleet send CHILD --about ID@REVISION TEXT`.

A worker's reply is a Comment, so a tied thread and a parent receive it.
The parent's entry names the thread and the Artifact, says when the reply
settled the thread, and ends with the command that continues it:
`fleet send CHILD --thread ID TEXT`.

The Gateway posts no Artifact in a chat thread, and it logs none in the
`gateway.logs` channel.

## What Fleet does not do

- Fleet stores no content. `source` and `renders` are references.
- Fleet reads no feedback from a renderer. A page that takes comments
  sends each one with `fleet send --about`.
- A person cannot settle a thread. The worker settles it.

## Where the code is

| Capability | Code | Tests |
| --- | --- | --- |
| The declaration checks, the thread record and its state | [Artifact types](../../crates/fleet-api/src/artifact.rs) | its unit tests |
| `fleet send --about` and `--thread`, the declare check | [verbs](../../crates/fleet-manager/src/verbs.rs), [CLI](../../crates/fleet-cli/src/main.rs) | [Artifact E2E](../../crates/fleet-cli/tests/e2e_artifact.rs) |
| The one write, the state on every status write, retry and drop | [store](../../crates/fleet-store/src/lib.rs) | [Store contract](../../crates/fleet-store/tests/store_contract.rs) |
| The relay to the parent | [Gateway controller](../../crates/fleet-controllers/src/gateway.rs) | [Artifact E2E](../../crates/fleet-cli/tests/e2e_artifact.rs) |
