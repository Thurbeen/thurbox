# Secrets in text

Fleet keeps what you write to it. A brief, a message or an environment
value stays readable in `fleet get`, `fleet list`, `fleet watch` and the
store. The [archive](resources/task.md#archive) keeps it for 365 days by
default, and the agent's provider receives it. So Fleet refuses new text
that holds a known token shape.

## What Fleet refuses

| Command | Text that is checked |
| --- | --- |
| `fleet grant` | What `ask` says, and the reason that `refuse` gives |
| `fleet apply` | The name, the labels and the whole spec of every kind: briefs, `env`, templates, an EnvProvider's `data` |
| `fleet send` | The message, its quote and the answered ids |
| `fleet amend` | The text, the reason and the outputs |
| `fleet declare` | The whole declaration, or the change's URL |
| `fleet result` | The summary, the artifacts and the outputs |
| `fleet signal doing` | The line on what the worker does now |

A refused command exits 1 and does not write the text. The error names the field and
the kind of token. It never repeats the value:

```text
error: Task/push-export spec.brief holds a github-pat token; it was not written
hint: leave the secret out and ask a person for access with `fleet grant ask`. …
```

A worker that needs access asks for it with a
[Grant](resources/grant.md), which holds no secret. See [Give an agent access
without giving it the secret](agent-access.md).

Only new text is checked. A resource that already holds a token can still
change: `fleet apply` skips a token that the stored resource holds too.

A worker can write to its signal file without the command. So
TaskController checks the line of `fleet signal doing` again, and does not
write a refused line to `status.doing`.

## Where the shapes come from

The shapes are the rules of
[Betterleaks](https://github.com/betterleaks/betterleaks), the maintained
successor of Gitleaks, for tokens that a fixed prefix tells apart, such as
`ghp_`, or a fixed frame, such as a private key. A password or a key with no
prefix looks like any other text, so Fleet does not find it. Some prefixed
tokens are not in the list. An old Vault token (`s.` and 24 characters) looks
like code, so Fleet finds it only beside the word `vault`, such as in the
variable `VAULT_TOKEN`. `crates/fleet-api/src/secret_text/shapes.rs` holds
the list.

`scripts/fleet/update-secret-shapes.sh VERSION` writes that file from a
release of Betterleaks, and stops at a rule it cannot read. The script adds
one shape that Betterleaks does not have yet: GitHub's longer app token,
`ghs_APPID_JWT`.

## A wrong alarm

A wrong alarm is rare. The shapes raised none on 6205 texts of this
repository: 1970 pull requests, 229 issues, 2205 commit messages, 1125
files and 33793 git hashes in 676 blocks. Usual placeholders, such as
`ghp_xxxx…` and `AKIAIOSFODNN7EXAMPLE`, raise none either.

When it happens, read the text. When it holds no secret, run the command
again with `--allow-secret-shape`. Fleet refuses that flag inside a Task,
so a worker rewords its text or asks a person. This is a guard rail and not
a wall: a program that runs as your user can clear `FLEET_TASK`.

## What is not checked

- Text that a controller writes: a chat message, a forge comment, a Task
  that a chat thread, a CronTask, a Workflow or a plugin creates.
- Board events (`fleet event publish`) and `fleet label`.
- A file that Fleet passes on by its path, such as an EnvProvider's file
  source or an Artifact's `source.path`.
- Text from a 2.x store that `fleet migrate` imports.

## Remove a secret that is already stored

1. Revoke the token at its service first. Copies can be in the agent's
   transcript and at its provider, where Fleet cannot remove them.

2. Find the Tasks that hold it. Search for the prefix, not for the value:
   your shell keeps a history.

   ```sh
   fleet list tasks --json |
     jq -r '.[] | select(tostring | test("ghp_|github_pat_")) | .metadata.name'
   ```

   Do the same for `taskconfigs`, `envproviders`, `crontasks`, `workflows`,
   `changerequests` and `conversations`. Search each Board with
   `fleet event list --board BOARD --json`.

3. Find the archived Tasks that hold it:

   ```sh
   fleet archive list --json | jq -r '.[] | "\(.uid) \(.file)"' |
     while read -r uid file; do
       fleet archive get "$uid" | grep -qE 'ghp_|github_pat_' && echo "$file"
     done
   ```

4. Remove it:
   - A Task's brief and messages do not change. Delete the Task with
     `fleet delete task NAME`. The delete only marks the Task: `fleet up`
     removes it later, and writes its archive file then.
   - Wait until `fleet get task NAME` says that the Task is not found. Then
     run step 3 again, and delete each archive file that it prints.
   - Apply a TaskConfig, an EnvProvider or a CronTask again without the
     value. A Task that already started from it keeps the value in its
     private launch snapshot, `launches/<uid>.json` in the data directory,
     until you delete that Task.
   - Delete a Workflow, a ChangeRequest or a Conversation. Its spec does not
     change.
   - A Board event cannot be removed on its own. It goes when the
     [Board's retention](resources/board.md) ends.
   - After a migration from Fleet 2, delete the `.v2` copies of the store
     and of the config that [`fleet migrate`](configuration.md) keeps.
