# socketkeeper-v1

Objective: a macOS desktop app that turns an authenticated SSH session into a named, revocable socket an agent can use without ever holding a secret.
Branch: `main`. Delivery strategy: `exception-ok` (personal tool, single branch, work-unit commits). Test runner: `cargo test` (Rust), `tsc --noEmit` + `vite build` (frontend).

## Specs

- **S1** The app lives in its own directory as a cross-platform desktop application: "genera un directorio y en el una app de escritorio multiplataforma". Built with Tauri v2 + React/TypeScript; verified on macOS arm64 in v1, architecture portable to Windows/Linux.
- **S2** It creates socket bridges so agents can connect to servers securely: "hacer estos puestos con sockets para que agentes puedan conectarse a los servidores de forma segura". A bridge is an OpenSSH ControlMaster socket with an explicit lifecycle (open, inspect, close).
- **S3** It resolves keys: "quiero que la app resuelva el tema de las llaves". Import `.ppk` (PuTTY v2 and v3, encrypted or not) and OpenSSH; convert to OpenSSH natively; report the SHA-256 fingerprint; never require `puttygen` or any external binary.
- **S4** It stores profiles and data encrypted, securely, and locally: "que guarde perfiles y datos de forma encriptada, segura y local". The vault is Argon2id-derived and XChaCha20-Poly1305-authenticated; secrets are zeroized; nothing leaves the machine.
- **S5** The interface is visual and intuitive: "muy visual e intuitiva en su UI UX", designed with the `ui-ux-pro-max` and `impeccable` skills under the committed lock-chamber direction.
- **S6** A profile carries the real-world fields the operator already uses: host or subdomain, non-standard port, user, auth method, and key reference. Reachability is not assumed: subdomain, public IP and internal IP are alternatives, not one address.
- **S7** The agent receives one copyable command and no secret. Closing the bridge destroys the socket; that is revocation.
- **S8** Ship no secret-leaking surface: no plaintext secret on disk, no secret in logs, no secret in the copyable command, no secret in IPC error messages.
- **S9** An MCP server lets an agent connect directly: "Sería bueno integrar un MCP para que se pueda conectar directamente a la gente". It speaks stdio JSON-RPC and exposes `list_bridges` and `run_command`.
- **S10** The MCP cannot grant access. It has no tool that opens, creates, modifies or closes a bridge, and it fails closed when nothing is live. Granting access stays a human action in the app.
- **S11** Secrets never reach the MCP. It reads only a non-secret registry (label, host, port, user, socket path) and never the vault, a key, or a passphrase.

Acceptance checks: S3 verified by unit tests over real PPK v2/v3 fixtures (plain and encrypted) plus a round-trip through OpenSSH's own parser; S4 by tests that a wrong master password fails closed and that ciphertext never equals plaintext; S2 by the bridge lifecycle state machine over a stub ssh binary, with the real ControlMaster verified manually against a live server.

## Tasks

- T1 scaffold Tauri v2 + React + TS — S1 — inline — ✅ `cargo build` produces `target/debug/socketkeeper`, window boots, app data dir created.
- T2 crypto vault module — S4 — inline — ✅ 5 tests: key determinism, salt/password sensitivity, seal/open, tampered ciphertext, wrong key.
- T3 ppk import/convert/fingerprint — S3 — inline — ✅ 7 tests over PPK v2, v3, both encrypted, plus OpenSSH round-trip and a wrong-passphrase refusal.
- T4 encrypted profile store + IPC contract — S4, S6 — inline — ✅ 6 vault tests including plaintext-never-on-disk and locked-vault-refuses-reads.
- T5 bridge orchestration — S2, S7 — inline — ✅ 6 tests: open creates socket + agent command, close removes both, idempotent reopen, key file does not survive the handshake.
- T6 UI shell and design system — S5 — inline — ✅ built; verified by render at 1180×780 in clear, empty and stale states.
- T7 flows: unlock, profile editor, key import, bridge detail — S5, S6, S7 — inline — ✅ implemented; unlock/create verified by render.
- T8 verification — S1..S8 — inline — ✅ `cargo test` 25/25, `tsc -b` clean, `vite build` clean, binary boots.
- T9 DESIGN.md, detector, review — S5 — inline — ✅ `DESIGN.md` + `.impeccable/design.json`; `impeccable detect` returned no findings.
- T10 publish a non-secret bridge registry from the app — S11 — inline — ✅ `bridges.json` rewritten on open, close and close-all; test asserts it lists a live bridge and never carries key material.
- T11 stdio MCP server — S9, S10 — inline — ✅ 12 tests: initialize, tools/list without any granting tool, notifications, unknown method, closed bridge refusal, unknown profile refusal, real execution path.
- T12 MCP docs and wiring — S9 — inline — ✅ README config snippet, `mcp:build` script, PRODUCT.md updated.

## Log

- **L1** (2026-11-21) User request, verbatim: "Quiero que generes un directorio y en el una app de escritorio multiplataforma que permita de forma fácil y práctica hacer estos puestos con sockets para que agentes puedan conectarse a los servidores de forma segura, quiero que la app resuelva el tema de las llaves, que guarde perfiles y datos de forma encriptada, segura y local, muy visual e intuitiva en su UI UX, utiliza las skills de UI UX Pro Max e Impeccable para el diseño de la app"
- **L2** Decisions confirmed by the user: Tauri v2; personal/small-team tool; macOS first.
- **L3** Direction confirmed by the user: build the lock-chamber direction (nautical chart world, magenta reserved for the live channel). Seed `seed:393e95fc38d4134d`.
- **L4** `ssh_key::PrivateKey::from_ppk(text, passphrase)` confirmed available with the `ppk` feature, and `to_openssh` / `fingerprint` complete the conversion path. No external binary needed.
- **L5** Corrected during implementation: `ssh-key`'s key algorithms are opt-in features. The first build parsed PPK containers but failed with "unsupported algorithm: ssh-ed25519". Enabled `ed25519`, `rsa`, `p256` and `dsa`. Encrypted fixtures use the passphrase `123` (public in the upstream crate's tests), not the passphrase used by its OpenSSH fixtures.
- **L6** Corrected during implementation: `Vault::create`, `unlock` and `lock` called `status()` while still holding the session mutex, deadlocking on the first unlock. Caught by the test suite hanging; fixed by dropping the guard before reading status. This would have frozen the app on first use.
- **L7** Scope narrowed honestly: classic PEM/PKCS#1 keys are refused with an explicit message instead of half-parsed, so S3 says OpenSSH rather than PEM. Windows/Linux remain designed-for but unverified. Local port forwarding and MCP are deferred; the socket plus a copyable command already serves any agent.
- **L8** Visual defects found by rendering, not by reading code: the closed chamber drew as an X instead of two mitre gates; the magenta focus ring read as an error state and was moved to neutral ink; the socket path forced a two-line caption; the command block broke mid-token. All four fixed and re-rendered.
- **L9** Two correctness defects closed before delivery: `save_profile` validated the password requirement *after* pushing the profile, so a rejected save left a phantom profile in memory; and a crash could leave the materialized key or askpass helper inside `bridges/`. Validation now runs before any mutation, and `purge_stale()` wipes the bridge root at startup.
- **L10** (2026-11-21) User request, verbatim: "Sería bueno integrar un MCP para que se pueda conectar directamente a la gente". Implemented as a separate stdio binary in `mcp/`, deliberately vault-blind: the app publishes a non-secret `bridges.json` and the server can only use what the human already opened. No `open_bridge` tool exists, by design.
- **L11** Independent verification found two blockers that the suite had missed, both fatal: (1) the control socket was built as `appData/bridges/<uuid>/control.sock` — 117 bytes, while macOS rejects AF_UNIX paths of 104 or more, so no real profile could ever open a bridge; (2) the askpass helper was written 0600 and `ssh` exec()s it, so password auth could never work. Root cause of the blind spot: tests used the short id `profile-1` and a stub that created a regular file instead of a real socket. Fixed by moving sockets to a short private root under the temp dir with a 16-char id, writing askpass 0700, and adding regression tests for the path length (including a real AF_UNIX bind probe), the executable helper and a real `ssh-keygen -y` round-trip. Also closed: `truncate` panics on non-ASCII, secrets left in the workdir when a spawn fails, `Session` not wiped on drop, unquoted host in the agent command, redundant host/user charset validation, MCP scratch permissions, and a second instance wiping the first one's bridges. Still open by decision: `open_bridge` holds the manager mutex for up to 20s, and agent auth from a Finder-launched app may lack `SSH_AUTH_SOCK`.
- **L12** Independent recheck at `3ef8dab` confirmed both blockers resolved: the production socket path measures 83 bytes and a real AF_UNIX bind succeeds; the old layout measured 117; the askpass helper is 0700 and the test executes it and checks its output; 30/30 green with no regression on the agent command, the close cleanup or the key-free registry. The two known-open items above are documented, not defects.
