# Users & Role-Based Access Control

DockerDog supports multiple users with three roles. The first admin is seeded
from `DOCKERDOG_ADMIN_PASSWORD` on first run; further users are managed on the
**Users** page (admin only).

## Roles

| Role | Can do | Cannot do |
|---|---|---|
| **Viewer** | View containers, history, hosts, approvals. Read-only everywhere. | Detect, update, approve, or change any configuration. |
| **Operator** | Everything a viewer can, **plus** run detection, update containers, and approve/reject pending updates. | Manage hosts, users, credentials, templates, or settings. |
| **Admin** | Everything. Full configuration: hosts, users, credentials, templates, policy and settings. | — |

Roles are **hierarchical**: operator ⊇ viewer, admin ⊇ operator. Enforcement is
on the **server** — every privileged endpoint is guarded by a minimum-role
middleware, so the rules hold regardless of what the UI shows. The UI
additionally hides links and disables controls a role can't use, to keep the
experience clean.

### Endpoint → minimum role (reference)

| Action | Minimum role |
|---|---|
| View containers / history / hosts / approvals | viewer |
| Detect, update, update-all, toggle auto-update | operator |
| Approve / reject | operator |
| Send test notification | operator |
| Add / remove hosts | admin |
| Create / delete users, change roles | admin |
| Save / delete credentials | admin |
| Save / delete notification templates | admin |
| Change settings (schedule, policy, notifications) | admin |
| Change *your own* password | any authenticated user |

## Managing users

**Users** page (admin only):

- **Add user** — username, password (≥ 8 chars), and role.
- **Change role** — inline role selector per user; takes effect immediately.
- **Delete** — removes the user; they lose access at once. You **cannot delete
  yourself** (prevents locking the last admin out by accident).

Every user can change their own password from **Settings → Account**.

## First-run admin

On first start with an empty database, DockerDog creates an admin user:

```bash
DOCKERDOG_ADMIN_USER=admin \
DOCKERDOG_ADMIN_PASSWORD="a-strong-password" \
dockerdog
```

`DOCKERDOG_ADMIN_PASSWORD` is **required on first run** and **ignored** once any
user exists — it's a bootstrap, not an override. Rotate the admin password from
the UI afterward.

## Recommended setup

- One or two **admins** who own configuration.
- **Operators** for the people who run day-to-day updates and approvals.
- **Viewers** for stakeholders who only need visibility.
- Combine **operator + approval gating** ([policies](./policies.md)) so updates
  always pass through a person who is *not* the one who configured the system.

See also: [Advanced policies](./policies.md)
