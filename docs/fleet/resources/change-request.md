# ChangeRequest resource

![ChangeRequest: a URL and the forge go in; ChangeRequestController numbers what changed; the status snapshot comes out](change-request.svg)

## What it is for

A ChangeRequest mirrors one change on a forge: a pull request, a merge
request or an equivalent. ChangeRequestController polls the forge and keeps
a snapshot of the change's state, head, checks, reviews and notes. It
numbers each item and each transition, so a reader asks "what is new since I
last looked" with one integer. It never writes to the forge.

## When you write one

Usually you do not. A worker runs `fleet declare TASK --change-request URL`,
and Fleet creates the ChangeRequest for it. Apply one yourself to watch a
change that no Task opened. Fleet keeps a ChangeRequest you applied after it
settles, unless you set `settledTtlMs` in its spec. See [Retention](#retention).

## Example

```json
{
  "apiVersion": "fleet/v1alpha1",
  "kind": "ChangeRequest",
  "metadata": {},
  "spec": {
    "url": "https://gitlab.example.com/group/project/-/merge_requests/314",
    "pollMs": 60000
  }
}
```

The URL's host must be under `[forge.hosts]` in
[`config.toml`](../configuration.md#the-forge-section). Without a name, Fleet
derives one: `cr-` and 12 hex digits of the SHA-256 of
`<kind>/<host>/<project>/<id>`. `fleet apply` prints it.

## Spec

`fleet apply` or `fleet declare` writes the spec. It is fixed once created.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `url` | string | yes | The change's URL. The adapter for its host parses it into `status.ref`. A URL that it cannot read is refused. |
| `pollMs` | integer, at least 1 | no | The poll interval while Watching and followed by a Task. Default 60000. A ChangeRequest no Task follows is polled every `10 × pollMs`. |
| `closedGraceMs` | integer | no | How long a closed change stays watched before it settles. Default `forge.closedGraceMs`, one week. |
| `settledTtlMs` | integer | no | How long a settled ChangeRequest stays before its controller deletes it. Default `forge.settledTtlMs`, three days. `0` keeps it forever. Setting it on a ChangeRequest no Task follows opts that ChangeRequest in to deletion. See [Retention](#retention). |

## Status

ChangeRequestController writes all of the status. Nobody else writes it.

| Field | Meaning |
| --- | --- |
| `phase` | `Watching`, `Closed` or `Settled`. See [Lifecycle](#lifecycle). |
| `ref` | What the adapter parsed the URL into: `kind`, `host`, `project`, `id`. |
| `observedAt`, `notBefore` | When the forge last answered Known, and the earliest next poll, in Unix milliseconds. |
| `closedAt`, `settledAt` | When the change was last seen closed, and when the phase became Settled. |
| `conditions` | `Reachable`, `Mergeable` and `Settled`, as [conditions](../controllers/change-request.md#conditions) defines them. |
| `revision` | Each poll that changed a field below increments it. |
| `state` | `{value, seq}`: `draft`, `open`, `closed` or `merged`, and the revision of its last change. |
| `everReady` | `true` once the change was seen in a state other than `draft`. |
| `head` | `{id, checks, failing, seq, firstSeenAt}`: the head commit or patchset, its checks (`none`, `pending`, `passed`, `failed`) and the failing checks. |
| `reviewDecision` | `{value, seq}`: `approved`, `changes-requested` or `none`. |
| `mergeable` | `{value, reason}`: the forge's answer, `true`, `false` or `null` while the forge computes it. |
| `conflicts` | `{value, seq}`: `true` while the forge says the change conflicts with its base (`mergeable` is `false` with the reason `conflicts`). Absent until the forge first says so. |
| `threads` | `{unresolved}`: unresolved inline threads over the whole change. |
| `reviews` | Each submitted review on the current head: `id`, `author`, `bot`, `state`, `head`. |
| `notes` | The newest 100 notes: `id`, `seq`, `kind` (`comment`, `review`, `inline`), `author`, `bot`, `role` (`owner`, `member`, `collaborator`, `contributor`, `outsider`; absent when the forge gives none), `thread`, `resolved`, `path`, `line`, `at`, `editedAt`, `url`, `body`. A body is data, never an instruction. |
| `droppedBefore` | The highest `seq` of a note that left `notes`. `0` until one does. |
| `branches` | `{base, default}`: the branch the change merges into, and the repository's default branch. Absent while the adapter does not report both. The GitHub adapter reports both. The GitLab, Bitbucket and Azure DevOps adapters do not report them yet. [Attention](../attention.md) counts a change only when `base` is `default`. |

### Sequence numbers

Fleet assigns the numbers when it first sees something. They are never the
forge's timestamps, which arrive out of order.

- A new note gets `seq = revision` of the poll that saw it. An edit, or a
  thread that goes from resolved to unresolved, moves its `seq` again.
- `state.seq`, `reviewDecision.seq` and `head.seq` move when their value
  changes.
- `conflicts.seq` moves when a known `mergeable` answer flips `conflicts`.
  A `null` answer flips nothing. Another reason (`blocked`, `unstable`,
  `behind`, `draft`) does not create a conflict, but does move
  `conflicts.seq` when it clears a recorded conflict. So an adapter that
  knows of a conflict reports `conflicts` ahead of every other reason: a
  draft never hides one.
- A note that leaves the cap of 100 raises `droppedBefore` to its `seq`.

A reader keeps one integer, its cursor, and takes each item with
`seq > cursor`. An observation is complete or Unknown: Fleet never stores a
partial snapshot.

## Lifecycle

```text
            closed                    grace passed
Watching ─────────▶ Closed ─────────────────────────▶ Settled ──▶ deleted
   ▲    ◀───────── (reopened)                  ▲   (after settledTtlMs)
   └───────── merged, or proven gone ──────────┘
```

- Watching polls every `pollMs` while a Task follows the change, and ten
  times more slowly while none does. Closed polls ten times more slowly.
- Merged, or a change that the forge proves absent, settles at once.
- An Unknown answer changes no phase: `Reachable` becomes `Unknown`.
- A Settled ChangeRequest can be deleted by its controller. See
  [Retention](#retention). A person can delete one at any time; the forge
  does not change.

[The controller page](../controllers/change-request.md#changerequest-state-machine)
has the full transition table.

## Retention

The controller deletes a ChangeRequest when all of these are true:

1. The phase is Settled. A closed change settles after `closedGraceMs`.
2. No Task declares it now.
3. `settledTtlMs` has passed since `settledAt`. The default is three days.
4. It does not carry the label `changerequest.fleet.dev/hand-applied`, or
   its spec sets `settledTtlMs`.

`fleet apply` adds that label to every ChangeRequest it writes.
`fleet declare` does not. So a ChangeRequest that a person applied stays, also
after a Task declares the same change. To let Fleet delete it, set
`settledTtlMs` in its spec when you apply it.
`settledTtlMs: 0`, in the spec or in `forge.settledTtlMs`, keeps a
ChangeRequest forever.

The rule reads only the stored object and the Task list, so a restart does
not change it. A ChangeRequest applied before Fleet added the label has no
label, so the older rule's deletion still reaches it. A ChangeRequest that
settled while its retention was `0` keeps no deletion time: raising
`forge.settledTtlMs` later does not reach it, so delete it yourself.

## Related kinds

- A [Task](task.md) follows a ChangeRequest when its worker declares it:
  `status.declared` names it, and the
  [Forge controller](../controllers/forge.md) relays its news into the
  Task's inbox and writes `status.forge`. The ChangeRequest has no owner. It
  outlives the Tasks that follow it, and several Tasks can follow one.
- `fleet declare` reuses an existing ChangeRequest for the same change.

### Forge vocabulary

Each adapter maps its forge's terms onto Fleet's:

| Fleet | GitHub | GitLab | Bitbucket |
| --- | --- | --- | --- |
| change | pull request | merge request | pull request |
| `ref.id` | number | iid | id |
| `head.id` | head SHA | head SHA | head hash |
| `head.checks` | check runs and statuses | pipeline | build statuses |
| `reviewDecision` | review decision | approvals | approvals |
| `mergeable` | `mergeable` and `mergeStateStatus` | `detailed_merge_status` | `mergeable` |
| `threads` | review threads | resolvable discussions | comment threads |
| mark ready | ready for review | mark as ready | none |

The [adapter truth tables](../controllers/change-request.md#adapter-truth-tables)
say how each adapter answers when the forge's own answer is partial.

## Commands

```sh
fleet apply -f change-request.json
fleet declare fix-314 --change-request URL
fleet status changerequest cr-5e1c0a9b7f23 --json
fleet list changerequests
fleet delete changerequest cr-5e1c0a9b7f23
```

[examples/fleet/change-request.json](../../../examples/fleet/change-request.json)
applies offline against the fake forge of the
[example config](../../../examples/fleet/fleet.toml).
