# Security Policy

## Threat model — read this first

DockerDog controls the Docker daemon on every host it manages. It can stop,
remove, and recreate any container, pull arbitrary images, and read container
configuration. **A host running DockerDog (or a DockerDog agent) is effectively
under root-equivalent control by whoever can reach that component.**

Treat the control plane and its database as highly sensitive:

- **Never expose the control plane (or an agent) directly to the public
  internet.** Keep it on a private network or VPN, or behind a reverse proxy
  that terminates TLS and adds its own access controls.
- Authentication is mandatory and always on; there is no switch to disable it.
- Set `DOCKERDOG_SECURE_COOKIE=true` whenever you serve over HTTPS.
- Set a stable, secret `DOCKERDOG_SECRET` in production. It encrypts stored
  registry credentials at rest (AES-GCM). If unset it is derived from the admin
  password, so rotating that password would invalidate stored credentials.
- The control-plane database holds session data, encrypted registry
  credentials, and agent tokens. Back it up and protect it like a secret.
- Agent tokens are bearer credentials. Use long random values, keep agents on
  trusted networks, and rotate a token by restarting the agent with a new value
  and re-registering the host.

## Supported versions

Security fixes are applied to the latest released version. Please upgrade to the
most recent release before reporting an issue.

## Reporting a vulnerability

Please report security issues privately rather than opening a public issue.

- Use GitHub's **"Report a vulnerability"** (Security → Advisories) on this
  repository, **or**
- open a minimal issue asking a maintainer to contact you privately, without
  disclosing the details.

Include the version/commit, affected component (control plane or agent), a
description of the impact, and steps to reproduce. We aim to acknowledge reports
within a few days. Please give us reasonable time to ship a fix before any
public disclosure.
