# Secret resource

## What it is for

A Secret says where a secret is kept. It never holds the secret. A
[Grant](grant.md) can name one, so that the broker knows which item to read.
Fleet has no broker yet, so nothing reads the item today.

## When you write one

You need no Secret for a GitHub Grant. Write one when you keep an item in
your system's keyring or in a password manager, and you want to allow a
worker to use it. Fleet refuses the apply and the delete of a Secret inside
a Task.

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

```sh
fleet apply -f secret.json
fleet list secrets
fleet delete secret shop-github
```

Anyone who can read the store can read `item` and the name of the Secret
that a Grant uses, a worker included. Fleet's messages to a worker do not
name them.
