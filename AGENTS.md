# AGENTS.md — Socketkeeper

Start here, then read in this order:

1. `PRODUCT.md` — users, purpose, positioning, hard constraints. Product truth beats taste.
2. `DESIGN.md` — the committed visual world, its tokens, and what it refuses.
3. `odd/tasks/socketkeeper-v1.md` — specs `S1..S18`, the task log, and the traps already paid for.
4. `odd/tasks/windows-russh-transport.md`, `odd/tasks/reusable-secrets.md`, `odd/tasks/socketkeeper-guest-relay.md`, `odd/tasks/unix-russh-transport.md` — later feature specs and decisions.

## What this is

A desktop app for macOS, Windows and Linux (Tauri v2 + React/TypeScript) that turns one authenticated SSH
session into a narrow, named, instantly revocable socket an agent can use. The agent never receives
a password, a private key, or a passphrase — it receives a socket path.

A separate stdio MCP server (`mcp/`) lets an agent list and use the bridges the human already
opened, so an agent can connect directly instead of being handed a shell command.

## Load-bearing security invariants

These are the product, not implementation details. Do not relax them to make a UI problem easier,
and do not "temporarily" route a secret somewhere convenient.

1. **The agent gets a door, never a key.** Nothing that reaches an agent may carry a private key, a
   passphrase, an account password, or a vault-derived key.
2. **The MCP cannot grant access.** `mcp/src/main.rs` exposes exactly two tools: `list_bridges` and
   `run_command`. It never opens a bridge and never reads the vault. It reads `bridges.json`, a
   non-secret registry the app republishes on every open and close.
3. **Closing is revocation.** Closing a bridge must stop the app-held russh session, close its
   endpoint (and remove the Unix socket file or named pipe), so a copied command stops working.
4. **Secrets never touch disk.** Every platform uses the app-held russh transport: keys and
   passwords stay in memory, and no identity files or askpass helpers are written.
5. **A crash must not leave secrets behind.** `BridgeManager::purge_stale()` wipes the bridge root
   at startup. Keep that behavior.
6. **Errors never interpolate secrets.** `src-tauri/src/error.rs` is written for that. A variant that
   formats key material would be a defect even if it compiles.

If a change must touch any of the above, record it in the feature log first and say why.

## Layout

| Path | What lives there |
| --- | --- |
| `src-tauri/src/crypto.rs` | Argon2id key derivation, XChaCha20-Poly1305 seal/open, AAD binding |
| `src-tauri/src/vault.rs` | Vault file, session mutex, store, atomic private writes |
| `src-tauri/src/keys.rs` | PPK v2/v3 and OpenSSH import, conversion, fingerprint |
| `src-tauri/src/bridge.rs` | Bridge lifecycle on the app-held russh transport, endpoint naming (named pipe on Windows, Unix socket elsewhere), registry publishing, workdir hygiene |
| `src-tauri/src/russh_bridge.rs` | App-held russh transport on every platform, secret approval and output inspection |
| `src-tauri/src/bridge_ipc.rs` | Framed IPC protocol shared by bridges, `socketkeeper-ssh` and the MCP server |
| `src-tauri/src/command_log.rs` | Command Activity log (`command-log.jsonl`), secret-free |
| `src-tauri/src/bin/socketkeeper-ssh.rs` | Client that relays stdin/stdout to a bridge endpoint (named pipe or Unix socket) |
| `src-tauri/src/bin/socketkeeper-guest.rs` | Portable VM watcher that publishes a relay registry over a shared folder |
| `src-tauri/src/commands.rs` | The IPC surface. This is the only place the frontend can reach |
| `src-tauri/src/model.rs` | Stored types and the IPC-facing summaries |
| `mcp/src/main.rs` | Stdio MCP server: JSON-RPC, two tools, no vault access |
| `src/components/LockChamber.tsx` | The signature move: a bridge drawn as a lock chamber in plan |
| `src/styles.css` | Every design token. No CSS framework, on purpose |
| `src/lib/mock.ts` | Dev-only transport mock so the UI renders without Rust |
| `src-tauri/tests/fixtures/` | Throwaway keys. Read that folder's README before trusting them |

## Commands

```bash
npm install
npm run tauri dev            # app with hot reload
npm run build                # tsc -b + vite build
npm run tauri build          # .app/.dmg, .msi/NSIS .exe or AppImage/.deb

npm run tauri build -- --bundles appimage   # Linux AppImage
cargo test --manifest-path src-tauri/Cargo.toml    # app suite (all platforms; includes Unix socket integration test)
cargo test --manifest-path mcp/Cargo.toml          # 43 tests (legacy mux + relay transport)
npm run mcp:build            # release MCP binary
```

On Windows the same commands work from PowerShell; `npm run tauri build` produces the `.msi` and
NSIS `.exe` installers. On Linux an AppImage needs the WebKitGTK 4.1 development packages to build
and `libfuse2` (or `--appimage-extract-and-run`) to run without FUSE installed. The bundle does
not copy `socketkeeper-ssh`: build it with
`cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh` and keep it
beside the app executable (macOS: `Socketkeeper.app/Contents/MacOS/`) and the MCP binary, or
point `SOCKETKEEPER_CLIENT` at it.

Design iteration without a Rust build: `npm run dev`, then open
`http://localhost:5173/?mock=1`. States: `?mock=absent` (create vault), `?mock=locked` (unlock & recovery),
`?mock=empty` (no profiles), `?mock=stale` (a bridge whose master died), plus `&theme=dark|light`. The mock
replaces only the transport, never the UI tree.

Headless screenshots at the shipping size:

```bash
"/Applications/Google Chrome.app/Contents/MacOS/Google Chrome" \
  --headless=new --disable-gpu --hide-scrollbars --window-size=1180,780 \
  --force-device-scale-factor=2 --virtual-time-budget=2500 \
  --screenshot=.impeccable/review/desktop.png "http://localhost:5173/?mock=1"
```

## Conventions

- Technical artifacts (code, identifiers, comments, docs, commit messages) in English; user-facing UI copy is in Spanish.
- Conventional Commits. No `Co-Authored-By`, no AI attribution.
- One commit per reviewable work unit; tests and docs travel with the behavior.
- Test-first when a deterministic test exists and the expected outcome is clear.
- Rust: `cargo fmt` before committing. No `unwrap()` in command paths — return `AppError`.
- No CSS framework. Tokens live in `src/styles.css`; adding a utility-class dependency would undo
  the world committed in `DESIGN.md`.
- Cryptographic Mint (`--channel`, `#6effc3` dark / `#007a52` light) is semantic: it means live
  channels and primary authorized actions. It is never chrome, never a decorative accent.

## Current state

**Done and verified:** vault v2 envelope encryption (create/unlock/recover/change-password/rotate-recovery-key, Argon2id + XChaCha20-Poly1305, transparent v1→v2 upgrade), PPK v2/v3 import including encrypted keys, profile store with optional password beside key, reusable secrets with a human approval gate, per-profile secret-free command activity log with Markdown report export, app-held russh transport on macOS, Windows and Linux (named pipe on Windows, Unix domain socket on macOS/Linux) with revocation, kill switch and human-approved secret injection, portable guest relay for VMware VMs, Spanish dual-theme UI (`light`/`dark`/`system`) with collapsible rail/panels, Vault Settings, high-voltage animated LockChamber, and the vault-blind MCP server. Both suites green on macOS (181 lib + 19 guest + 19 ssh client + 3 Unix integration = 222 app, 43 MCP), `oxlint` and `vite build` clean. Release `v0.2.0` ships the macOS arm64 DMG/portable ZIP with `socketkeeper-ssh` and `socketkeeper-mcp` bundled inside the app; Windows x64 installers and the four-binary portable bundle shipped in `v0.1.0`; live VM E2E passed.

**Pending:**

- Local port forwarding for exploring a web app over an existing session. Deferred, not designed.
- Classic PEM/PKCS#1 keys are refused with an explicit message rather than parsed. Supporting them
  means a PKCS#8 path through `ssh-key`.
- Linux AppImage built and smoke-tested on Fedora 45 x86_64, but no Linux release asset or distro
  packaging has been published yet.

macOS, Windows x64 and Linux x86_64 build: `npm run tauri build` produces a macOS `.app`/`.dmg`, a
Windows `.msi`/NSIS `.exe`, or Linux `.deb`/AppImage (`npm run tauri build -- --bundles appimage`).
Every platform uses the app-held russh transport and `socketkeeper-ssh`; on macOS copy
`socketkeeper-ssh` into `Socketkeeper.app/Contents/MacOS/` beside the app binary.

## Traps already paid for

- **`rename_all` on an enum renames the variants, not the variant fields.** `AuthRef` sends
  `{ kind: "key", keyId }` from the UI while serde demanded `key_id`, so every save of a key
  profile failed with `missing field 'key_id'`. Nothing caught it because the Rust suites build
  `ProfileInput` values directly and never cross the IPC edge. Use `rename_all_fields` and keep
  the model test that deserializes the payload the UI actually sends.
- **The stored password is three-state.** `password: null` keeps whatever the vault holds, a value
  replaces it, and `clearPassword: true` removes it. An empty string must never mean "clear": the
  dialog starts blank, so that would silently wipe the secret. The UI only ever learns
  `hasPassword`, never the value.
- **The endpoint socket has a hard path limit.** macOS rejects AF_UNIX paths of 104 bytes or more,
  so the Unix endpoint lives under the system temp dir with a 16-char id, never under the app data
  directory with a full UUID (that combination measured 117 bytes and failed every bridge). If you
  touch `endpoint_path_for` or `short_socket_root`, keep the regression test green.
- **`GenericNamespaced` is not a Unix socket path you choose.** interprocess maps it to named pipes
  on Windows, the Linux abstract namespace on Linux, and a forced `/tmp/<name>` on other Unices.
  Unix bridges therefore use `GenericFilePath` with a path under the private short socket root
  (`<root>/<short_id>.sock`), and the listener uses `try_overwrite(true)` so a stale file from a
  crash never blocks the next open.
- **The askpass helper must be executable (historical).** The retired OpenSSH mux transport wrote
  an identity file (0600) and an executable askpass helper (0700) for the handshake; the russh
  transport keeps keys in memory and writes none of that.
- **Native Windows ssh cannot multiplex (historical v1 transport, superseded).**
  `C:\Windows\System32\OpenSSH\ssh.exe` fails a ControlMaster with `getsockname failed: Not a
  socket`, while Git for Windows' MSYS ssh (`usr\bin\ssh.exe`) opens the mux client path. The v1
  Windows transport used that MSYS ssh; the current transport on every platform is the app-held
  russh session (see the russh trap below).
- **Windows privacy is a DACL, not a mode.** `private_fs` restricts secret-bearing paths with
  `icacls`, granted to the current user's SID from `whoami /user`; account names can fail to
  resolve (an Azure AD name did). `ssh-keygen` on Windows enforces that DACL, so any test that
  hands it a key must harden the file first.
- **A Windows path inside a JSON fixture is invalid JSON.** Backslashes are escapes; the MCP
  registry test failed four portable assertions until the socket path was JSON-encoded before
  substitution.
- **The old stub-ssh bridge tests are gone with the mux transport (historical).** The OpenSSH
  ControlMaster tests used POSIX shell stubs that only created a regular file and had to capture
  `argv="$*"` before their `shift` loop for the L15 probe. The russh transport is tested against a
  real in-process russh server over a loopback endpoint instead.
- **Loopback russh tests must pass their own `known_hosts` path.** `connect` defaults to
  `~/.ssh/known_hosts` with accept-new semantics; a test that used the default would learn the
  fixture host key into the developer's real file. Use `connect_with_known_hosts` with a scratch
  file (the loopback tests do).
- **`socketkeeper-ssh` is not bundled automatically.** `npm run tauri build` builds the app
  binary only; the app and the MCP look for `socketkeeper-ssh` beside the executable (macOS:
  `Socketkeeper.app/Contents/MacOS/`), then the workspace `target/{release,debug}` (debug
  builds), or `SOCKETKEEPER_CLIENT`. Build it explicitly on every platform.
- **SSH agent auth is refused on the russh transport** (`Auth::Agent` → a clear error before any
  network traffic). The UI still offers "Agente SSH"; opening such a profile fails with that
  message on every platform.
- **`ssh-key` key algorithms are opt-in features.** Without `ed25519`, `rsa`, `p256`, `dsa` you get
  `unsupported algorithm: ssh-ed25519` while parsing a perfectly valid PPK. The PPK container parses
  fine; only the key material fails.
- **Never call a method that re-locks the mutex while holding its guard.** `Vault::create`,
  `unlock` and `lock` each deadlocked the whole app by calling `status()` before dropping the guard.
  Drop the guard first, or read the state inline.
- **`react`'s `key` prop is reserved.** A component prop named `key` silently becomes React's key and
  TypeScript reports a bizarre `bigint & KeySummary` intersection error.
- **Tauri v2 maps camelCase JS arguments to snake_case Rust parameters.** `invoke("f", { profileId })`
  reaches `profile_id`.
- **`cargo build --release` alone does not produce a portable app on Windows.** The Tauri
  CLI is what selects the production context; a plain cargo release build embeds the dev
  configuration and the window opens `localhost:5173` (Edge's `ERR_CONNECTION_REFUSED`
  neterror page) when Vite is not running. Always build with
  `npm run tauri build -- --no-bundle` for the portable, and verify with a listener on
  5173: a production binary must not connect to it. Once `[[bin]] socketkeeper-ssh`
  exists, `[package] default-run = "socketkeeper"` is required or the CLI reports
  "failed to find main binary".
- **A stale `.dmg` breaks the next bundle** with `hdiutil: convert failed - Archivo existente`.
  Remove `src-tauri/target/release/bundle/dmg/*.dmg` and the `rw.*.dmg` intermediates first.
- **Windows OpenSSH mux sessions cannot pass file descriptors.** With both Git's MSYS
  ssh and MSYS2 ssh, a ControlMaster looks healthy (`-O check` passes, TCP established)
  but every slave session dies with `mm_receive_fd: no message header` /
  `failed to receive fd 0 from client` — AF_UNIX fd passing does not work between
  MSYS2/Cygwin ssh processes on Windows, for key or password auth. Every desktop bridge
  therefore uses the app-held russh transport (`russh_bridge.rs` + `bridge_ipc.rs`)
  behind a local endpoint, reached via `socketkeeper-ssh` and the MCP; the registry
  `transport` field says which path serves a bridge.
- **The test fixtures are real keys from a public corpus.** The encrypted ones use the passphrase
  `123`. Never treat them as anything but test data.

## Before you claim something works

Run the commands and paste the observed result. The two suites are the only thing standing between
this app and a leaked key; a green typecheck says nothing about cryptography.
