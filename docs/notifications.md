# Notification Template Editor

DockerDog ships with optimized, bilingual notification messages out of the box.
The template editor lets you **override the message for any event** with your own
[Go `text/template`](https://pkg.go.dev/text/template) body — with a live preview
and validation before anything is saved.

## Events

Each event has its own template:

| Event | Fires when |
|---|---|
| `updated` | One or more containers were updated. |
| `available` | Updates are available but were *not* applied (auto-update off, or manual detect). |
| `approval` | Updates are queued and waiting for manual approval. |
| `rollback` | An update failed its health check and was rolled back. |
| `test` | The **Send test** button on the Settings page. |

## The editor

**Templates** page (admin only):

1. **Pick an event** from the dropdown.
2. The editor loads the current body — your saved override, or the built-in
   default if none.
3. Edit the body. A **live preview** renders against representative sample data
   (debounced ~400ms), so you see the real output as you type.
4. A badge shows **Using built-in default** or **Customized**.
5. **Use custom template** toggle: when off, the default is used even if a custom
   body is saved — handy for A/B-ing without deleting your work.
6. **Save** validates and persists. **Reset to default** deletes the override.

### Validation

Saving renders the template against sample data first. A syntax error
(`unclosed action`, unknown function, …) is rejected with the exact message —
a broken template can never reach your notification channel.

## Template data

Variables available depend on the event. Common fields:

| Field | Type | Available in | Example |
|---|---|---|---|
| `.Host` | string | all | `edge-node-1` |
| `.Items` | list | `updated`, `available`, `approval` | iterate with `{{range .Items}}` |
| `.Items[].Name` | string | — | `nginx` |
| `.Items[].Image` | string | — | `nginx:latest` |
| `.Items[].FromDigest` | string | — | `sha256:abc…` |
| `.Items[].ToDigest` | string | — | `sha256:def…` |
| `.Count` | int | `updated`, `available`, `approval` | `3` |
| `.Time` | time | all | render with `{{.Time.Format ...}}` |

### Helper functions

The editor exposes a few formatting helpers so messages stay readable:

| Function | Does | Example |
|---|---|---|
| `short` | trims a `sha256:…` digest to 12 chars | `{{short .ToDigest}}` |
| `upper` | uppercases | `{{upper .Host}}` |
| `tick` | ✅ when emoji on, empty otherwise | `{{tick}} done` |
| `bell` | 🔔 when emoji on | `{{bell}} heads-up` |
| `gate` | 🚦 when emoji on | approval prefix |
| `warn` | ⚠️ when emoji on | rollback prefix |
| `bullet` | `•` / emoji bullet | list items |

Whether emoji render is controlled by the **Use emoji** toggle on the Settings
page, so a single template works for both emoji and plain-text channels.

## Example

A custom `updated` template:

```
{{tick}} *{{.Count}} container(s) updated on {{.Host}}*
{{range .Items}}{{bullet}} {{.Name}} → {{short .ToDigest}}
{{end}}
```

Preview (emoji on):

```
✅ *2 container(s) updated on edge-node-1*
• nginx → 9bae60ec1d3e
• redis → 4f2c8a1b77de
```

## Tips

- Leave a body **empty** and save to fall back to the built-in default for that
  event.
- The default templates respect the **notification language** (en/zh) set on the
  Settings page; custom templates are whatever you write.
- Changes take effect immediately — the next notification uses the new template,
  no restart.

See also: [Settings & notifications](../README.md)
