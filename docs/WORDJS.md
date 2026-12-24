# What to reuse from WordJS

[WordJS](https://github.com/jaimemartinez/wordjs) is a sister project (TypeScript, MIT).
Oxhive is written in Rust, so it reuses **proven designs**, not files. If any code is ever
translated directly, that file will keep its MIT license notice.

| WordJS piece | Use in Oxhive | Phase |
|---|---|---|
| `core/totp`, `core/mfa` | Second factor: each code works only once, recovery codes are stored hashed, and a short-lived challenge proves the password was already checked | 5 |
| `models/ApiToken` | API tokens with limited, revocable permissions | 5 |
| `core/audit` | Append-only audit log with a closed catalogue of actions and no secrets | 5 |
| `core/updater` | Update with a prior backup, a verified checksum and rollback if the new version does not start | 5 |
| `core/sandbox-linux` | Confine each QEMU process with Landlock and seccomp: a VM escape must not reach the rest of the machine | 4 |
| `core/webhooks` | Signed notifications, with a durable queue and no access to internal addresses | 5 |
| `gateway/rate-limit` | Request limits per origin | 5 |
| `core/backup` | Checklist for backing up and restoring the configuration | 4 |

## What does not fit

- **Interface (React/Next.js) and visual editor**: the Oxhive web interface has no
  dependencies or build step and ships inside the executable.
- **Cluster certificates (`cluster-ca`)**: Oxhive uses keys instead of certificates, so
  nothing expires silently.
- **Plugin system**: a good base if third-party extensions ever exist; for now, isolated
  modules cover the need.

## One necessary difference

In WordJS, auditing never blocks an operation. In Oxhive, destructive or permission-related
actions fail if they cannot be recorded: see [AUDIT.md](AUDIT.md).
