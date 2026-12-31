# Give an agent access without giving it the secret

An agent can use a service that needs a token, and never hold the token.
The agent asks for access. You allow it for that one Task. The broker, a
small program beside `fleet up`, adds the token to each request on its way
out. The access ends with the Task.

![You save the token in your keyring and allow the Grant. The worker sends a request without the token to the broker. The broker checks the Grant, adds the token and sends the request to the service](agent-access.svg)

The broker runs on Linux, WSL included. The Task must run on the same machine
as `fleet up`: a Task on an ssh place cannot reach the broker. The broker
cannot sign in to GitHub yet.

## 1. Name the service

Tell the broker where the token may go. Add the service to Fleet's
[config](configuration.md#the-broker-section), and restart `fleet up`:

```toml
[broker.services.shop]
url = "https://api.example.com"
header = "Authorization: Bearer {secret}"
env = { SHOP_URL = "{url}" }
```

- `url` is the only address that gets the token.
- `header` is how the service wants the token.
- `env` names the variables that your tool reads its address from. The broker
  writes an address of this machine in place of `{url}`.

## 2. Save the token in your keyring

```sh
fleet secret add shop-token --label "Shop orders"
```

Fleet asks for the token and does not show it. The token goes to the keyring
of your system. Fleet keeps the name only. Run the same command again to
replace the token.

Look whether the keyring is open:

```sh
fleet secret sources
```

## 3. Answer the request

The agent asks from inside its Task, and then ends its turn:

```sh
fleet grant ask --service shop --scope "orders, read only" --reason "Read the open orders."
```

You see the request, and allow it with the token that it may use:

```sh
fleet attention
fleet grant allow exporter-shop --secret shop-token
```

`fleet grant refuse exporter-shop` says no. The answer comes to the agent as
a message.

Read the scope before you allow. The broker sends the token to the service's
address only, but it does not check the scope. The token itself sets what the
agent can do there. So make a token that can do little, and give it an end
date.

## 4. The agent works

The agent puts `fleet grant use` before a command:

```sh
fleet grant use exporter-shop -- sh -c 'curl -s "$SHOP_URL/orders"'
```

Only this Task can use the address, and the address stops working when the
command ends. The command does not get the token.

## 5. See who may use what

```sh
fleet grant list
fleet grant log exporter-shop
```

The list shows each Task with access and its last use. The log shows each
request and each refusal: the time, the Task, the method, the host and the
path. It never shows a token, a query or a body.

## 6. Take it back

```sh
fleet grant end exporter-shop
```

The next request is refused, also in a command that already runs. A request
that still runs is cut within a few seconds. The access
also ends when the Task has a result, when you delete the Task, or on the
Grant's end date. The token stays valid at the service: revoke it there when
you do not need it.

## When the keyring is locked

The broker reads the token once and keeps it in memory. So a running Task goes
on when the keyring locks. After a restart of `fleet up`, the broker must read
the token again. If the keyring is locked then, the agent waits, and
`fleet attention` shows it. Open the keyring:

```sh
fleet secret unlock keyring
```

You do not have to allow anything again. The agent gets a message.

## What it protects against

| Risk | Protected? |
| --- | --- |
| The token gets into a chat, a log, a commit or the agent's provider | Yes. The agent has no token to print. The broker also removes it from the answers, in its usual encodings. |
| Another Task uses the access by mistake | Yes. The broker checks which Task calls. |
| The access stays open after the work | Yes. It ends with the Task. |
| The agent misuses what you allowed | No. It can do all that the token can do at that service. |
| The agent uses a login of your own, such as `gh` or a cloud tool | Not yet. A program of your user can use what you are signed in to. |
| A hostile program that runs as your user | Not yet. It can read an open keyring, and it can hide which Task it belongs to. |

The last two need a wall around the agent, a sandbox, which Fleet does not have
yet.

## What is not verified

The tests use a private `gnome-keyring-daemon` with made-up tokens. Nobody has
verified the broker with the keyring of a real desktop session, with KWallet,
with KeePassXC or on WSL.

## Reference

- [Grant](resources/grant.md): the request, its answer and what ends it.
- [Secret](resources/secret.md): the name of an item in your keyring.
- [The `[broker]` section](configuration.md#the-broker-section): services.
- [Secrets in text](secrets.md): what Fleet refuses to store, and how to
  remove a token that is already stored.
