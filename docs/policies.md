# Advanced Update Policies

DockerDog provides production-grade safety around updates: a manual **approval
gate**, **health-check + automatic rollback**, **maintenance windows**, and
encrypted **private-registry credentials**. All are configured on the
**Settings → Update policy** card (admin only) except credentials, which have
their own page.

## Approval gating

When **Require approval before updates** is on, an update that would otherwise
apply is instead **queued as a pending approval** — nothing is pulled or
recreated yet.

- Operators and admins review the queue on the **Approvals** page.
- **Approve** applies the update immediately (subject to health check below).
- **Reject** drops the request; the container goes back to *update available*.
- The container's status shows **Pending approval** while queued.
- An `approval` notification fires when items enter the queue.

This applies to both scheduled auto-updates and manual "update" clicks — the gate
is global. Use it when updates need a human in the loop (production, shared
environments).

## Health check + automatic rollback

When **Health check after update** is on, after recreating a container DockerDog
**waits for it to become healthy** before considering the update a success:

1. Container is recreated with the new image.
2. DockerDog polls the container state up to **Health timeout** seconds
   (default 30).
3. **Healthy** (or running with no healthcheck defined) → success.
4. **Unhealthy / exited / never started** within the timeout → **automatic
   rollback**: the previous image is re-tagged and the container recreated from
   it, returning to the last-known-good state.
5. A rollback is recorded in history with `trigger=rollback`, `result=rolled_back`,
   and fires a `rollback` notification.

A container's health is read from its Docker `HEALTHCHECK`. Containers without a
healthcheck are considered healthy as soon as they're running — rollback then
only triggers if the container fails to start at all.

## Maintenance windows

Restrict **automatic** updates to specific time windows. Outside any window,
scheduled auto-updates are deferred; manual updates and approvals are **never**
blocked — a human acting deliberately always goes through.

Configure one window per line on the Settings page:

```
mon-fri 01:00-04:00
sat 02:00-06:00
sun 02:00-06:00
```

- Days: `mon tue wed thu fri sat sun` (ranges with `-`, or comma lists).
- Times: 24-hour `HH:MM`, local to the control plane.
- **Empty = no restriction** (auto-updates run any time).

When the list is non-empty, a scheduled pass only auto-applies updates whose host
is *inside* an open window at that moment; everything else raises an
"update available" notification instead.

## Private registry credentials

Pulling from private registries (GHCR, private Docker Hub, self-hosted) needs a
login. Manage these on the **Credentials** page (admin only):

- **Registry** — the registry host the login applies to, e.g. `ghcr.io`,
  `registry-1.docker.io`, `registry.example.com`.
- **Username** / **Password** — the registry login.

Passwords are **encrypted at rest with AES-GCM** using a key derived from
`DOCKERDOG_SECRET`. The API never returns stored passwords — the list shows only
registry + username. Credentials are matched by registry host and supplied to the
engine (local and remote workers) for both detection and pulls.

> **Set `DOCKERDOG_SECRET`** to a stable, secret value in production. If unset it
> derives from the admin password, which means rotating the admin password would
> invalidate stored credentials. A fixed `DOCKERDOG_SECRET` keeps them decryptable
> across restarts and password changes.

## Putting it together

A typical production policy:

- **Approval required: on** — no surprise updates.
- **Health check: on, timeout 60** — bad images auto-revert.
- **Maintenance windows:** `mon-fri 01:00-04:00` — auto-updates only overnight.
- **Credentials:** your private registry login.
- Operators watch the **Approvals** page; admins own the policy.

See also: [RBAC](./rbac.md) · [Multi-host](./multi-host.md)
