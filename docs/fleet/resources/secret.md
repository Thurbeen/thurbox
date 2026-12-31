# Secret resource

## What it is for

A Secret says where a secret is kept. It never holds the secret. A
[Grant](grant.md) can name one, so that the [broker](../architecture.md#the-broker)
knows which item to read. The broker reads the `keyring` source only.

## When you write one

`fleet secret add NAME` saves a value in your keyring and writes the Secret.
Write one yourself when the item is in your keyring already. You need no
Secret for a GitHub Grant. Fleet refuses `fleet secret add`, and the apply and
the delete of a Secret, inside a Task.

## Example

```json
{
  "apiVersion": "fleet/v1alpha1",
  "kind": "Secret",
  "metadata": {"name": "shop-github"},
  "spec": {
    "label": "GitHub, shop repository",
    "source": "keyring",
    "item": "fleet/github-acme-shop"
  }
}
```

An item in a password manager has the same shape:

| `source` | `item` | `field` |
| --- | --- | --- |
| `keyring` | `fleet/github-acme-shop` | |
| `bitwarden` | the item's id | `password` |
| `onepassword` | `op://Agents/github-shop/token` | |

The broker finds a keyring item by two attributes. `fleet/github-acme-shop` is
the item with the `service` `fleet` and the `username` `github-acme-shop`.

## Spec

You write the spec with `fleet apply`. You can change it at any time.

| Field | Type | Required | Meaning |
| --- | --- | --- | --- |
| `label` | string | yes | The name that people read. One line. |
| `source` | string | yes | Where the item is kept. Fleet takes any name: the broker decides which ones it can read. |
| `item` | string | yes | The item's own reference in that source. Fleet does not read it. |
| `field` | string | no | The field of the item, when it has several. For `bitwarden`, the broker will use `password` when it is absent. |

Do not put the secret in these fields. Fleet refuses a
[known token shape](../secrets.md) here, but it cannot tell a password from
other text.

## Status

A Secret has no status and no controller.

## Commands

| Command | What it does |
| --- | --- |
| `fleet secret add NAME [--label TEXT]` | Asks for the value and saves it in your keyring, as `fleet/NAME`, or as the `item` of the Secret when it exists. It replaces an older value, in the collection that holds it. It refuses when the item is only in a locked collection, when several unlocked items match, or when a new item needs the default collection and that is locked. From a script, it reads the value from stdin. |
| `fleet secret sources [--json]` | Says whether the broker can read your keyring. |
| `fleet secret unlock keyring` | Opens the default collection of your keyring. Your system asks for its password. Unlock another collection in your keyring program. |
| `fleet apply -f secret.json` | Writes a Secret for an item that you have. |
| `fleet list secrets` | Lists the Secrets. |
| `fleet delete secret NAME` | Deletes the Secret. The item stays in your keyring. |

A value has 8 characters or more, all printable ASCII, without a space.

The broker reads an item once for each Grant and keeps the value in memory.
After you change an item in the keyring itself, restart `fleet up`. A change
with `fleet secret add` works at once.

Anyone who can read the store can read `item` and the name of the Secret
that a Grant uses, a worker included. Fleet's messages to a worker do not
name them.
