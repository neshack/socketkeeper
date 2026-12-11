# Windows russh transport (no OpenSSH mux)

Objective: on Windows, replace the broken OpenSSH ControlMaster session
transport with an app-held russh session reached by agents through a local
IPC endpoint, keeping the "door, never a key" invariant.
Branch: `feat/windows-russh-transport`. Delivery: `ask-on-risk` (forecast
well over the ~400-line heuristic; chain strategy decided before the first
feature commit that crosses it). Test runners: `cargo test` on both
manifests, `cargo fmt`, plus live validation against the user's Contabo 2
profile (user unlocks the vault and opens the bridge).

## Specs

- S1: Windows bridges must not depend on OpenSSH ControlMaster fd passing.
  Observed failure, verbatim: `mux_master_process_new_session: failed to receive fd 0 from client`.
  Reproduced identically with Git ssh, MSYS2 ssh 10.6p2, key and password
  auth, and every client launch context. User decision, verbatim:
  "Transporte propio sin mux" — "Olvidar el mux de ssh en Windows: mantener la sesión con una librería Rust (russh) y dar acceso a los agentes por el MCP/socket propio. Rediseño grande, sin comando ssh reutilizable."
- S2: The app holds one authenticated russh session per open bridge.
  Credentials come only from the vault in the app process (password, or
  stored key material). No private key, passphrase, or account password may
  reach argv, logs, the registry, the client binary, or the MCP server.
  Agent-socket auth is unsupported on this transport and must fail with a
  clear, secret-free error.
- S3: Agents reach the session through a per-bridge local IPC endpoint
  (Windows named pipe via interprocess). The endpoint is the door:
  possession plus OS access control; closing the bridge disconnects the
  russh session and closes the listener, revoking access immediately.
- S4: Execution surfaces: the MCP `run_command` tool and a small
  `socketkeeper-ssh` client binary both speak the IPC protocol and return
  remote stdout, stderr, and exit status. The client also supports an
  interactive shell session. No reusable-family `ssh -S` command is
  produced for these bridges.
- S5: Host key verification keeps accept-new semantics against the user's
  `known_hosts`: unknown keys are learned, mismatched keys fail closed,
  and errors never interpolate secret material.
- S6: The existing Unix OpenSSH mux transport is unchanged. The bridge
  registry stays backward compatible (new fields are additive/optional);
  entries record which transport serves each bridge.
- S7: A bridge is reported open only after russh authentication succeeded
  and the IPC endpoint answers (ping), extending the L15 session-probe
  principle from `odd/tasks/socketkeeper-v1.md`.
- S8 (secret approval gate, russh transport only): when output of an
  interactive shell session matches a password-prompt pattern
  (`[sudo] password for`, `password:`, `Password:`, case-insensitive),
  the app pauses forwarding to the agent, emits the request to its UI,
  and waits for the human. The secret is written by the app directly into
  the SSH channel; it never reaches the agent, argv, logs, the registry or
  any error text. Deny, expiry (60 s) or bridge close resolves as deny.
- S9 (secret sources, MVP): the prompt offers exactly two sources — the
  profile's stored password from the vault, or a one-time value typed in
  the dialog that is never stored. The offer never reveals stored values
  to the agent; the dialog is the only place a human sees the request.
- S10 (UI contract): event `socketkeeper://secret-request` with payload
  `{ id, profileId, label, prompt, preview, expiresAt }` and command
  `answer_secret_request(id, action, source, value?)` where action is
  `approve | deny`, source is `profile-password | typed`, and `value` is
  required for typed. The dialog is modal, Spanish, and states that the
  agent will never see the secret.

## Tasks

- T1 IPC protocol module: length-prefixed framed request/response
  (`ping`, `exec`, `shell`, stdout/stderr chunks, exit) shared by app,
  client, and MCP; unit tests for framing. Route: inline. Status: done (Unit A; protocol tests green on Windows).
- T2 Windows russh bridge session: connect/auth (password + stored key),
  known_hosts accept-new, session task, `BridgeManager` Windows branch for
  open/close/snapshot, registry transport field, agent command via the
  client binary. Route: inline. Status: done (Unit A; live auth validation is T6).
- T3 `socketkeeper-ssh` client binary: connect to the endpoint, proxy
  stdio for exec and shell, propagate exit codes. Route: inline. Status: done (Unit B; 16 client tests).
- T4 MCP execution over IPC for russh-transport registry entries
  (`run_command`), keeping the existing ssh-spawn path for mux entries.
  Route: inline. Status: done (Unit C; 24 MCP tests).
- T5 Docs and log: feature log entry, AGENTS traps for the Windows
  transport, portable rebuild. Route: inline. Status: pending.
- T6 Live validation: user opens Contabo 2 on the new Windows transport;
  agent runs a remote command through MCP/client and verifies output and
  revocation on close. Route: inline (user action for vault unlock/open).
  Status: done for exec/ping/exit codes (S1-S4 live), shell revalidated
  with T9; revocation check pending.
- T7 Backend gate (S8, S9): prompt detection + masking buffer + pending
  registry + `answer_secret_request` command + event emission seam.
  Route: delegated (parallel unit D). Status: done; verifier found no
  blockers, and its two advisories were closed inline: `resolve_secret`
  now refuses expired requests, and approved secrets are redacted from
  later output so an echoing prompt cannot hand the value back (PTY was
  also added to the shell in the same pass, without which sudo prompts
  never reach stdout).
- T8 UI dialog (S10): modal, listener, api/types/i18n. Route: delegated
  (parallel unit E). Status: pending.
- T9 Gate tests and live revalidation: detection/masking/deny/expiry unit
  tests; live sudo prompt on Contabo 2 with the user approving. Route:
  inline. Status: pending.
- T10 Docs: AGENTS invariant note and feature log. Route: inline.
  Status: pending.

## Log

- L1 (2026-12-09) User request, verbatim: "Ejecuta la aplicación para debuguearla, después conectate con el perfil de Contabo 2 y abre el tunel para que pruebes si ya funciona". After Git and MSYS2 ssh both reproduced the fd-passing failure, user chose verbatim: "Transporte propio sin mux".
- L2 (2026-12-09) Evidence: with the L15 session probe, `open` on the debug
  build failed honestly with "El servidor no respondió a tiempo al establecer el puente."
  Live log capture showed `mm_receive_fd` failures from ~0.9s after master
  creation, every ~0.7s, with no authentication errors. A local WSL sshd
  experiment with a throwaway key reproduced the identical failure for
  both Git ssh and MSYS2 ssh 10.6p2 in every launch context, ruling out
  password/askpass, the Contabo server, and the profile. External
  corroboration: lima-vm/lima#909 hit the same msys2/cygwin mux failure.
- L3 (2026-12-09) Design: Windows-only russh transport behind the existing
  BridgeManager/registry/MCP shape; Unix keeps the proven OpenSSH mux
  path. Local IPC via interprocess (named pipe on Windows). Host keys use
  accept-new against the user's known_hosts. Independent verifier required
  at the end (Risk item 2: credential handling; item 3: registry/client
  contract other processes consume).
- L4 (2026-12-09) Units A-C implemented (protocol + russh Windows bridge,
  socketkeeper-ssh client, MCP over IPC). Independent verification found
  B1-B4 (shutdown abort defeated, hashed/wildcard known_hosts fail-open,
  unbounded auth phase, duplicate --endpoint); one correction batch fixed
  all four with regression tests, and the same verifier cleared B1-B4 on
  recheck (74 lib + 16 bin + 24 MCP tests green on Windows). MSYS2 ssh
  10.6p2 was also tested and reproduces the same fd-passing failure, so
  Windows no longer depends on any MSYS ssh. Remaining: T5 portable
  rebuild (installer builds still need the client bundled as a sidecar)
  and T6 live validation with Contabo 2.
- L5 (2026-12-09) Docs closed for T5: L16 in socketkeeper-v1.md and the
  Windows mux fd-passing trap in AGENTS.md.
- L7 (2026-12-10) Secret approval gate implemented (S8-S10): prompt
  detection withholds the prompt and later output, the human answers in
  the app (vault password or one-time value), the secret is written only
  into the SSH channel, echoes are masked, and deny/expiry/close resolve
  as deny. PTY added to the interactive shell because sudo writes its
  prompt to /dev/tty without one. 111 lib + 16 bin + 24 MCP tests green;
  independent verifier cleared S8-S10 with no blockers.
- L6 (2026-12-09) Portable rebuilt for T6 after a false start: a plain
  `cargo build --release` embeds the dev context, so the window loaded
  `localhost:5173` and showed Edge's connection-refused page. Fixed by
  building with `npm run tauri build -- --no-bundle` (and adding
  `default-run = "socketkeeper"`, required once the second bin exists);
  verified with a 5173 listener that the production binary does not
  connect to Vite. Portable holds socketkeeper.exe, socketkeeper-ssh.exe
  and socketkeeper-mcp.exe.
- L8 (2026-12-10) Follow-up units landed: command audit log
  (`command-log.jsonl` beside the registry, exec/shell/secret decisions,
  never values) with a lateral Activity panel, and PTY sizing/resize
  end-to-end (crossterm client) with the secret gate extended to
  non-interactive exec (PTY before exec; stdout/stderr merge accepted).
  Verification found and cleared two redaction defects: complete echoes
  split across chunks (stateful StreamRedactor) and the redactor hiding a
  following prompt from the gate (gate now inspects raw data; redaction
  applies only to forwarded bytes, per-stream). Suites green on Windows
  (144 lib + 19 client-bin; MCP 38 with the parallel guest-relay agent's
  tests). Live Contabo 2 validation of the exec gate remains the user's
  next manual pass.
