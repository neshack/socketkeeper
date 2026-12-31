# Unix russh transport (option B1)

Objective: run the app-held russh transport on macOS and Linux, replacing the
OpenSSH ControlMaster bridge, so every desktop platform shares one transport
and the secret-approval gate works on Unix.
Branch: `feat/unix-russh-transport`. Delivery: `ask-on-risk` (forecast: the
change removes the Unix mux path and adds cross-platform endpoint handling;
authored delta well over the ~400-line heuristic). Test runners:
`cargo test --manifest-path src-tauri/Cargo.toml`,
`cargo test --manifest-path mcp/Cargo.toml`, `cargo fmt`.

## Specs

- S1: macOS and Linux bridges are app-held russh sessions (same transport as
  Windows): `BridgeManager` authenticates from the vault (stored key or
  password) and publishes a per-bridge IPC endpoint. No OpenSSH ControlMaster,
  no `-M`/`-S` mux socket, no `ssh -O` probing on Unix. Windows behavior is
  unchanged.
- S2: The endpoint is a Unix domain socket under the short socket root
  (`short_socket_root()`), named `<short_id>.sock`, path within the macOS
  `sun_path` limit (`UNIX_SOCKET_LIMIT` = 100), inside the private (`0700`)
  socket directory. Closing the bridge disconnects the russh session, closes
  the listener and removes the socket file, so a copied path stops working
  (closing is revocation). `purge_stale()` keeps wiping the socket root at
  startup.
- S3: Credentials never leave the app process: no private key, passphrase or
  account password reaches argv, logs, the registry, the client binary or the
  MCP; Unix opens write no `identity`/`askpass.sh` files. Agent-auth profiles
  are refused on this transport with a clear, secret-free error (parity with
  Windows: `AuthRef::Agent` is unsupported by russh).
- S4: `socketkeeper-ssh` runs on Unix with the same argv contract:
  `--endpoint <path> [--ping | --command <string> | --shell | [--] words...]`.
  The Unix endpoint is an absolute filesystem path ending in `.sock` whose stem
  is a socketkeeper short id (alphanumeric, 1-16 chars). Exit codes: remote
  exit code, 2 protocol/connection error, 1 usage error. Interactive shell
  uses raw mode and window resize on Unix.
- S5: The MCP `run_command` routes bridges whose registry entry says
  `transport: "russh"` through `socketkeeper-ssh`; the existing fallback for
  entries without a transport (mux) stays for backward compatibility. Client
  resolution works on Unix (`SOCKETKEEPER_CLIENT`, beside the executable,
  workspace `target/{release,debug}`), with no `.exe` suffix.
- S6: Secret-approval gate on macOS/Linux: exec and shell sessions request a
  PTY; output matching `[sudo] password for`, `password:`, `passphrase:`
  (case-insensitive) pauses forwarding, emits `socketkeeper://secret-request`,
  and waits for the human. `answer_secret_request` works on all platforms:
  approve with a typed value, the profile's stored password, or a stored named
  secret, or deny; the app writes the secret into the SSH channel, echoes are
  redacted, and deny/expiry/bridge close resolve as deny. The typed secret
  never reaches the agent, argv, logs, registry or error text. Audit entries
  (`exec`, `shell`, `secret-approved`, `secret-denied`) are recorded in
  `command-log.jsonl` on Unix too.
- S7: Host key verification keeps accept-new semantics against
  `~/.ssh/known_hosts` on Unix as on Windows: unknown keys are learned,
  mismatched or revoked keys fail closed, and errors are secret-free.
- S8: The agent command shown for an open bridge on macOS/Linux names the
  `socketkeeper-ssh` client and the endpoint path (shell-quoted), never
  `ssh -S`; the Windows PowerShell form stays as it was.
- S9: Docs and packaging: README/README.es, PRODUCT.md, AGENTS.md,
  docs/ARCHITECTURE-AND-OPERATIONS(.es).md, docs/RUNBOOK(.es).md describe the
  russh transport on macOS/Linux and instruct copying `socketkeeper-ssh` beside
  the mac app binary.

## Tasks

- T1 (S4): `socketkeeper-ssh` Unix endpoints, connect, raw terminal; unit
  tests and an integration test over a real Unix socket. Route: inline.
  Status: done — commit 7d4a4ea; 19 client unit tests + 3 Unix integration
  tests (tests/socketkeeper_ssh_unix.rs) green on macOS.
- T2 (S1-S3, S6-S8): move russh/interprocess/tokio deps to common; ungate
  `russh_bridge`, `bridge_ipc` async frames, `command_log`, `model`,
  `commands::answer_secret_request`; replace the Unix bridge path in
  `bridge.rs` with the russh path; Unix endpoint naming and agent command;
  tests. Route: inline. Status: done — commits 97ad643 (transport + UI
  label/i18n) and d4c9ef1 (loopback russh server end-to-end tests); 170 lib
  + 19 guest + 19 ssh + 3 integration tests green on macOS; MCP 43 green;
  `npm run build` and `npm run lint` clean.
- T3 (S9): update docs and feature log; record commit identities. Route:
  inline. Status: done — commit 5ad6728 (PRODUCT, AGENTS, README EN/ES,
  ARCHITECTURE-AND-OPERATIONS EN/ES, RUNBOOK EN/ES).
- T4 (live): user opens a real bridge on macOS and runs a command through the
  MCP. Status: pending (needs the user's vault password; also copy
  `socketkeeper-ssh` into `Socketkeeper.app/Contents/MacOS/`).

## Log

- L1 (2026-12-31): user request, verbatim: "Implementa la B1". B1 as explained
  in the prior conversation: port the app-held russh transport (Windows) to
  macOS/Linux, keeping the "door, never a key" invariant and adding the
  human-approved secret gate on Unix.
- L2 (2026-12-31): implementation decisions. Unix endpoint is
  `<short_socket_root>/<short_id>.sock` (private 0700 dir, <= 100 bytes),
  bound with interprocess `GenericFilePath` and `try_overwrite(true)`; the
  listener reclaims the file on drop and teardown removes any stale path.
  Windows keeps `\\.\pipe\socketkeeper-<id>`. `russh_bridge::start` now takes
  the endpoint string from `BridgeManager::endpoint_for`. The registry entry
  on Unix now says `"transport": "russh"` with the socket path; the MCP
  keeps reading a missing transport as the retired mux path for old entries.
  `AuthRef::Agent` is refused on every platform with
  "agent authentication is not supported on this transport" (parity with the
  Windows russh transport, as disclosed before B1 was chosen). The app no
  longer writes identity/askpass files. The UI label on Unix is now
  "russh · Socket Unix"; obsolete Windows-transport i18n keys replaced.
- L3 (2026-12-31): verification evidence (macOS arm64, debug + tests).
  `cargo test --manifest-path src-tauri/Cargo.toml`: lib 170 passed, guest 19
  passed, socketkeeper-ssh 19 passed, tests/socketkeeper_ssh_unix 3 passed.
  `cargo test --manifest-path mcp/Cargo.toml`: 43 passed. `npm run build`
  (tsc -b + vite build) OK; `npm run lint` (oxlint) OK; `cargo fmt` applied.
  New loopback tests exercise connect -> start -> ping -> exec -> close over
  the Unix endpoint with a real in-process russh server, and a sudo prompt
  held for approval whose secret reaches only the SSH channel.
- L4 (2026-12-31): risk line — Risk: item 2 (security: SSH transport and
  secret-handling path replaced on macOS/Linux), item 3 (contracts: registry
  transport value and copyable agent command change on Unix; registry/agent
  command contract), item 5 (delivery/packaging: `socketkeeper-ssh` must be
  built and placed beside the mac app / MCP). Independent verification of
  this branch pending (high-risk change).
- L5 (2026-12-31): next step — T4 live validation: unlock the vault in the
  mac app, open a real bridge, run a command via the MCP, and confirm a sudo
  prompt on the remote asks for approval in the app.
- L6 (2026-12-31): review outcome and release build. `gentle-ai review
  assess` on the branch (f92b57a..5ad6728) returned `risk: high` ("code that
  starts other processes in src-tauri/src/russh_bridge.rs"), review_due true.
  The user chose "Revisar este cambio"; `review start` failed in preflight
  with `lens_context_budget_exceeded` (2 788 changed lines, 21 files; no
  review authority created, `mutation_outcome: not_started`). The user then
  chose "Dejarlo así": no native review record for this branch; review mode
  stays enabled. An independent verifier subagent could not be launched
  (runtime denied subagent permission), so closure rests on the inline
  suites above. Release verification: `npm run tauri build` succeeded
  (Socketkeeper.app 15.54 MiB, Socketkeeper_0.1.0_aarch64.dmg 5.91 MiB);
  `cargo build --release --bin socketkeeper-ssh` succeeded and the binary
  was copied into the bundle's Contents/MacOS; smoke checks: missing
  endpoint exits 2 with "could not connect", invalid endpoint prints the
  Unix usage and exits 1.
- L7 (2026-12-31): status — T1-T3 done; T4 live validation pending (unlock
  the vault in the mac app, open a real bridge, run a command through the
  MCP; sudo prompts now ask for approval in the app).
