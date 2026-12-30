# Detection plugins

Select **Plugins → Add plugin → Read JSON** and open [the example](../examples/plugin.json). You can also edit the manifest directly. This format is intentionally data-only.

| Field | Meaning |
| --- | --- |
| `version` | Must be 1 |
| `id` | A unique lowercase identifier, up to 64 ASCII characters. Hyphen, underscore and dot are allowed. |
| `name` | Display name of the matching monitored process |
| `executables` | One to twenty exact file names. Paths and wildcards are rejected. Matching ignores case and a final .exe suffix. |
| `alertMib` | Optional memory alert threshold in MiB |

A detection plugin does not grant process-control rights or authorize inclusion in the creation ledger. Unknown fields such as `script` cause the manifest to be rejected. Built-in program identities take precedence when assigning display names.
