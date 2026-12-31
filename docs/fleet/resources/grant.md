# Grant resource

## What it is for

A Grant records that a worker asked for access, and what a person answered.
It names one Task by its uid, and it ends with that Task. It never holds a
secret.

The [broker](../architecture.md#the-broker) is the program that adds the
secret to a request. [Give an agent access without giving it the
secret](../agent-access.md) shows the whole path. The broker cannot sign in to
GitHub yet, so a GitHub Grant records the answer only.

```mermaid
stateDiagram-v2
    [*] --> Asked: the worker runs fleet grant ask
    Asked --> Allowed: a person runs fleet grant allow
    Asked --> Refused: a person runs fleet grant refuse
    Asked --> Ended: the Task or the date ends
    Allowed --> Ended: a person runs fleet grant end, or the Task or the date ends
```

## When you write one

You do not write a manifest. A worker makes a Grant with `fleet grant ask`,
from inside its Task. `fleet apply` refuses a Grant.

## Example

A worker in the Task `exporter` asks:

```sh
fleet grant ask --service github --scope acme/shop \
  --reason "Open the pull request."
```

You answer in a terminal outside the Task:

```sh
fleet attention
fleet grant allow exporter-github
```

The answer goes to the Task's inbox, so the worker ends its turn after it
asks.

### A GitHub Grant

- It names one repository, `owner/name`. A worker that needs two
  repositories asks twice.
- Do not add `.git`. `Acme/Shop` and `acme/shop` are the same repository.
- It covers the repository's contents and pull requests, read and write,
  merging included. A Grant cannot make this narrower.
- It needs no Secret. The broker cannot sign in to GitHub yet, so `Ready` is
  `False` with `CannotBeUsed`.

### A Grant for another service

- The config describes the service, in
  [`[broker.services.<name>]`](../configuration.md#the-broker-section).
- `fleet grant allow` needs `--secret`.
- Fleet does not check the scope. The secret itself sets what it can do.

## Commands

| Command | Who | What it does |
| --- | --- | --- |
| `fleet grant ask --service S --scope TEXT --reason TEXT [--until DATE] [--json]` | A worker, inside its Task | Makes the Grant `TASK-SERVICE`, or `TASK-SERVICE-2` when that name is taken. The same request again gives the same open Grant. |
| `fleet grant allow GRANT [--secret NAME]` | A person | Allows it. `--secret` names a [Secret](secret.md), for an item that you already have. The worker's message does not name it. |
| `fleet grant refuse GRANT [--reason TEXT]` | A person | Refuses it, and gives the worker the reason. |
| `fleet grant end GRANT` | A person | Takes back an allowed Grant. |
| `fleet grant use GRANT -- COMMAND` | The worker of the Grant's Task | Runs one command that can reach the service. It exits with the command's code. |
| `fleet grant log GRANT [--json]` | Anyone | Prints each use and each refusal of the Grant that the [log](../architecture.md#the-broker) still has. |
| `fleet grant list [--all] [--json]` | Anyone | Lists the asked and allowed Grants with their last use in the log, or every Grant. The log drops its oldest lines, so "no use in the log" can also mean an old use. |

A repeated answer changes nothing. If a command stops before it tells the
worker, run it again. Fleet keeps the last 100 deliveries of a Task. When all
of them are newer than the answer, Fleet does not send the answer again. The
worker reads the answer when it repeats its request.

A Task cannot answer a Grant: not its own, not a child's, not another
Task's. Inside a Task, Fleet refuses `allow`, `refuse`, `end`, and the
delete of a Grant. It refuses them in what a Task can make the manager run
too: an EnvProvider's command, the git hooks and setup steps of a workspace,
the agent program that Fleet starts to check a login, and a plugin. This is a
guard rail and not a wall: a program that runs as your user can clear
`FLEET_TASK` or change your own tools.

Ended and refused Grants stay in the store. A Task name can have 100 Grants
for one service. After that, `fleet grant ask` fails until a person deletes
old ones with `fleet delete grant NAME`.

## Spec

The commands write the spec. What the worker asked for never changes, and a
Grant is answered once.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `task` | object | yes | The Task's `name`, `uid` and brief `generation` at the ask. A new Task with the same name has another uid, so it has no access. |
| `service` | string | yes | What the access is to, such as `github`: 1 to 40 lowercase letters, digits or `-`. |
| `scope` | string | yes | How far it goes. One repository, `owner/name`, for `github`. One line of text for another service. |
| `reason` | string | yes | What it is for. One line. |
| `until` | integer | no | The end date, in milliseconds since 1970. |
| `decision` | object | no | The person's answer: `answer` (`Allowed` or `Refused`), `by`, `at`, and an optional `reason` or `secret`. |
| `takenBack` | object | no | Who took the Grant back (`by`), and when (`at`). |

Fleet refuses a [known token shape](../secrets.md) in this text.

## Status

GrantController writes the status in each sweep. It reads the Grant, its
Task and the time.

| Field | Meaning |
| --- | --- |
| `phase` | `Asked`, `Allowed`, `Refused` or `Ended`. |
| `endedBy`, `endedAt` | What ended the Grant (`Person`, `Date` or `Task`), and when. |
| `observedGeneration` | The generation the phase is about. |
| `conditions` | `Ready`: whether the access can be used now. |

### What ends a Grant

- A person takes it back.
- Its end date comes.
- Its Task ends. The Task has a result for the brief it asked under, or for
  a later one. Or it is being deleted, it is gone, or its name belongs to a
  new Task.

Nothing else ends a Grant. When Fleet cannot read the Task, the Grant keeps
its phase. An ended Grant stays ended: a Task that an amendment opens again
asks again.

### Allowed is not ready

An allowed Grant can wait on the place that holds the secret. `Ready` says
so, and the phase stays `Allowed`:

| `Ready` | Reason | Meaning |
| --- | --- | --- |
| `True` | `Ready` | The broker can use the secret. |
| `False` | `SourceLocked` | The password manager or the keyring is locked. |
| `False` | `SignInNeeded` | The place that holds the secret needs a sign-in. The broker does not report this yet. |
| `False` | `SetupNeeded` | Something must be set up first. For example, the service is not in the config, or the keyring has no such item. The message says what. |
| `False` | `CannotBeUsed` | Nothing can make this Grant ready as it is. It is for GitHub, or the manager does not run on Linux. Or a person allowed it without a Secret: end it, and the worker asks again. |
| `False` | `BrokerDown` | The broker does not run. `fleet up` starts it. |
| `Unknown` | `NotReported` | The broker did not answer. A `False` value stays until it does. |

A `False` value raises the attention item
[Unlock](../attention.md#items), except with `CannotBeUsed`. When it becomes `True`, Fleet sends the
worker a message. Nothing has to be allowed again.

## Lifecycle

A Grant stays in the store after it ends, as the record of who allowed what.
Remove it with `fleet delete grant NAME`. A deleted Grant gives no access.

## Related kinds

- [Task](task.md): the Task that asks, and that the Grant ends with.
- [Secret](secret.md): where the secret for a Grant is kept.
