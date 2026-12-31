# Signal contract for agent vendors

This page is for the vendor of a coding agent. It tells you how your agent
reports its state to Fleet. Fleet then shows the state in thurbox, proves
prompt delivery, and resumes the agent on its conversation.

Your agent needs no Fleet library. It runs one command from its hooks.

```text
 Fleet starts your agent             your agent's hook
 ───────────────────────             ─────────────────
 env FLEET_SIGNAL_FILE=<file>  ───▶  FLEET_SIGNAL_FILE set?
 env FLEET_HARNESS=<harness>           │ no ──▶ do nothing
                                       │ yes
                                       ▼
                               fleet signal <state>  ◀── hook JSON on stdin
                                       │
                                       ▼
                               one JSON line in <file> ──▶ Fleet reads it
```

## The rule

1. Read `FLEET_SIGNAL_FILE` from the environment.
2. If it is unset or empty, do nothing. Fleet did not start this session.
3. If it is set, run `fleet signal <state>`. Write the hook's JSON payload
   to its standard input.
4. Ignore the result. Do not fail the agent's turn when `fleet` is missing
   or fails. For example, in a POSIX shell:
   `fleet signal idle 2>/dev/null || true`.

`fleet signal` also does nothing when `FLEET_SIGNAL_FILE` is unset. The check
in step 2 only saves one process.

Each line `fleet signal` appends carries `seq`, the file's length before
the line, plus one. `seq` is never 0, which stands for no report. The file
only grows, so `seq` orders the reports, whatever the host's clock says.
Fleet uses that order, not the line's time, to tell whether the agent
reported another prompt after a send. Write lines only through
`fleet signal`, so that each one has its place.

## States

| State | Run it when | Fleet shows |
| --- | --- | --- |
| `prompt` | The agent receives a prompt, before the turn starts. | `working` |
| `working` | The agent works on a turn, for example before a tool runs. | `working` |
| `blocked` | The agent waits for a person to approve something. | `attention` |
| `idle` | The turn ends and the agent waits for input. Also at session start. | `idle` |

Use these rules:

- Send `idle` at session start. Fleet then knows the agent is ready for its
  brief. An agent that sends nothing before its first prompt waits for a
  person to type it, unless its harness profile knows its ready screen
  ([harness profiles](controllers/task.md#harness-profiles)).
- Send `blocked` only when a person must act. Do not send it when the agent
  only waits for its next prompt.
- Until the agent sends a state, Fleet shows `unknown`. Fleet never guesses
  `idle`.

## What the worker does now

`fleet signal doing "TEXT"` is for the worker, not for a hook. The worker
runs it when its step changes. It appends one line that holds the text and no
state, so the last state stays. An older Fleet ignores that line. See
[Session](resources/session.md#what-the-worker-does-now) for its rules.

Unlike a hook, this command reads nothing from its standard input. It exits 1
when the text is empty, too long, or holds a control character or a known
token shape.

## Payload

The payload is the hook's JSON object. Fleet reads two kinds of field from
it. Each harness profile names the fields in its `[payload]` table
([harness profiles](controllers/task.md#harness-profiles)).

| Field kind | Default names | Value | Fleet uses it to |
| --- | --- | --- | --- |
| prompt | `prompt`, `input-messages` | a string, or a list of strings or of parts with a `text` string | prove that a prompt reached the agent |
| conversation | `session_id`, `thread-id` | a string | resume the agent on its conversation |

- Fleet stores a prompt only as a digest. It never stores the prompt text.
- A digest counts no control character except tab and line breaks, because a
  runtime types none ([one paste](../runtime/README.md#one-paste)). It reads
  CRLF, CR and LF as the same line break.
- A profile can name a paste tag in `[payload] paste`. A prompt that is
  all one `<tag …>…</tag …>` wrapper then gives two digests: one of the
  prompt, and one of the text inside the wrapper. A tag inside the text
  stays part of the text.
- A prompt that holds the paste tag anywhere also gives a loose digest:
  the digest of the prompt without those tags and without whitespace. It
  proves a text that the agent split around a paste.
- Fleet reads the first conversation field that is a string. An empty
  string is no conversation.
- Nonempty `background_tasks` or `session_crons` lists turn `idle` into
  `working`: the turn left work running.
- A Claude Artifact's watch in `background_tasks` is not work. Its `type` is
  `monitor`, it has no `command`, and its `description` starts with
  `live updates for artifact `. A list that holds only such watches leaves
  `idle` as it is.
- `notification_type = "idle_prompt"` turns `blocked` into `idle`: the agent
  only waits for its next prompt.
- These state rules apply to every harness. Fleet ignores every other
  field.
- A payload that is not JSON gives no prompt and no conversation. The state
  still counts.

### A turn that failed on the login

Send `blocked` when a turn fails because the agent's login does not work.
A person must act: they must log the agent in again. When the harness
profile has a `[login.failure]` plug
([Login controller](controllers/login.md#the-plug)), `fleet signal blocked`
reads the plug's `field` from the payload. When its value equals one of
the plug's `values`, the line also carries `login`, that value.

- Fleet records only a listed value. It never records the field's text
  otherwise.
- The last line decides. A later `prompt`, `working` or `idle` clears the
  failure.
- One such line opens an incident on the harness's
  [Login](resources/login.md) for its place.

`fleet signal` also takes the payload as its last argument, in place of
stdin.

When the profile has an `[inbox] address`, `fleet signal` also writes that
variable's value from the hook's environment, as `inbox`. Fleet delivers
inbox entries there. A restart drops the address the previous process
reported.

## Which fields Fleet reads

Fleet sets `FLEET_HARNESS` to the session's harness name at spawn, and
`FLEET_HARNESS_DIR` to the directory it read the user's profiles from.
`fleet signal` reads the payload with the `[payload]` fields of that
harness's profile:

1. `fleet signal --harness <name>` names the harness. It overrides
   `FLEET_HARNESS`.
2. Else `FLEET_HARNESS` names the harness.
3. A harness with no profile, or no name, uses the default names.

`fleet signal` reads the user's profiles from `FLEET_HARNESS_DIR`. Without
it, it reads them beside the config file that this `fleet` finds
(`--config`, else `FLEET_CONFIG`, else the per-user config). A user profile
that `fleet signal` cannot read does not fail the hook. Fleet skips that one
file, and the bundled profile or the default names apply.

## Limits

- One `fleet signal` run writes one line of at most 4 KiB.
- For a session on another place, `FLEET_SIGNAL_FILE` is
  `~/.local/state/fleet/signals/<key>.jsonl`. The `fleet` on that place
  expands `~` to its home and makes the directory. Fleet reads the file
  through the runtime's `exec`. A place without `fleet` on its `PATH`
  reports nothing, and the state stays Unknown.
- Fleet also passes `FLEET_EVENT_FILE`, the session's event outbox:
  the signal file's name with `.events` after it. `fleet event publish`
  appends to it. A hook never writes to it. See
  [Board](resources/board.md#publishing-from-a-session).
- The manager deletes a released session's files on this machine just
  before it removes the Task's release finalizer. The outbox is drained
  before then. For a local session, these are the signal file and the outbox.
  For a session on another place, this is the `.started` restart mark. The
  signal file and the outbox on the other place stay.

## Examples

Fleet's own hook files follow this contract
([harness profiles](controllers/task.md#harness-profiles)).

A hook that reports the end of a turn, with the conversation `s1`:

```sh
[ -n "$FLEET_SIGNAL_FILE" ] || exit 0
printf '%s' '{"session_id":"s1"}' | fleet signal idle 2>/dev/null || true
```
