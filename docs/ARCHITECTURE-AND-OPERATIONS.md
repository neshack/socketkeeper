# Socketkeeper — detailed documentation

**Español:** [ARCHITECTURE-AND-OPERATIONS.es.md](ARCHITECTURE-AND-OPERATIONS.es.md)

Socketkeeper turns one authenticated SSH session into a narrow, named, instantly revocable
endpoint an agent can use, without the agent ever holding a password, a private key, or a
passphrase. Operator-facing steps live in the [Runbook](RUNBOOK.md); this document explains
what the system is made of, how each piece works, and which invariants must never be relaxed.

```mermaid
flowchart TB
    subgraph Trust["Trust boundary: the human's machine(s)"]
        UI["React/TypeScript UI<br/>src/ (Spanish copy, dual theme)"]
        subgraph Core["Rust core (src-tauri)"]
            CMD["commands.rs<br/>IPC surface — the only door<br/>from the frontend"]
            VAULT["vault.rs + crypto.rs<br/>Argon2id + XChaCha20-Poly1305<br/>envelope encryption"]
            KEYS["keys.rs<br/>PPK v2/v3 + OpenSSH import"]
            BRIDGE["bridge.rs<br/>bridge lifecycle + registry<br/>publishing"]
            RUSSH["russh_bridge.rs + bridge_ipc.rs<br/>app-held russh transport + framed IPC"]
            LOG["command_log.rs<br/>activity log"]
        end
        UI <-->|"Tauri IPC<br/>(camelCase → snake_case)"| CMD
    end
    MCP["socketkeeper-mcp (mcp/)<br/>stdio MCP: list_bridges + run_command<br/>reads bridges.json, never opens a bridge"]
    GUEST["socketkeeper-guest (guest only)<br/>publishes relay registry to shared folder"]
    SSHCLI["socketkeeper-ssh<br/>client for russh bridge endpoints"]
    SRV["Remote SSH server"]
    CMD --> VAULT & KEYS & BRIDGE
    BRIDGE --> RUSSH
    BRIDGE -->|"russh session"| SRV
    MCP -->|"reads bridges.json"| BRIDGE
    MCP -->|"run_command via endpoint"| BRIDGE
    MCP -->|"guest-relay: requests/results"| GUEST
    GUEST -->|"executes via local socketkeeper-ssh"| SSHCLI
    SSHCLI --> RUSSH
    classDef trust fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#052E16
    classDef ext fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    class UI,CMD,VAULT,KEYS,BRIDGE,RUSSH,LOG trust
    class MCP,GUEST,SSHCLI,SRV ext
```

## 1. Product invariants (load-bearing)

These are the product, not implementation details. Changing any of them requires recording the
reason in the feature log (`odd/tasks/`) first.

1. **The agent gets a door, never a key.** Nothing that reaches an agent may carry a private key,
   a passphrase, an account password, or a vault-derived key.
2. **The MCP cannot grant access.** `mcp/src/main.rs` exposes exactly two tools: `list_bridges`
   and `run_command`. It never opens a bridge and never reads the vault. It reads
   `bridges.json`, a non-secret registry the app republishes on every open and close.
3. **Closing is revocation.** Closing a bridge disconnects the app-held russh session, closes its
   endpoint and removes the Unix socket file or named pipe, so a copied command stops working.
4. **Secrets never touch disk.** Every platform uses the app-held russh transport: keys and
   passwords stay in memory, and no identity files or askpass helpers are written.
5. **A crash must not leave secrets behind.** `BridgeManager::purge_stale()` wipes the bridge root
   at startup. Keep that behavior — the guest watcher depends on it to fail closed.
6. **Errors never interpolate secrets.** `src-tauri/src/error.rs` is written for that. A variant
   that formats key material would be a defect even if it compiles.

Magenta (`--channel` in `src/styles.css`) is semantic: it means the channel is live. It is never
chrome, never a focus ring, never a decorative accent.

## 2. Repository layout

| Path | What lives there |
|---|---|
| `src/` | React/TypeScript frontend (UI copy in Spanish) |
| `src/components/` | LockChamber (signature visual), Rail, ActivityPanel, SecretsSection, dialogs |
| `src/styles.css` | Every design token. No CSS framework, on purpose |
| `src/lib/mock.ts` | Dev-only transport mock (`?mock=absent|locked|empty|stale`, `&theme=dark|light`) |
| `src-tauri/src/crypto.rs` | Argon2id key derivation, XChaCha20-Poly1305 seal/open, AAD binding |
| `src-tauri/src/vault.rs` | Vault file, session mutex, store, atomic private writes |
| `src-tauri/src/keys.rs` | PPK v2/v3 and OpenSSH import, conversion, fingerprint |
| `src-tauri/src/bridge.rs` | Bridge lifecycle, endpoint naming (named pipe / Unix socket), registry publishing, workdir hygiene |
| `src-tauri/src/russh_bridge.rs`, `bridge_ipc.rs` | App-held russh transport and framed IPC on every platform |
| `src-tauri/src/command_log.rs` | Activity/command log backing the Activity panel |
| `src-tauri/src/commands.rs` | The IPC surface — the only place the frontend can reach |
| `src-tauri/src/model.rs` | Stored types and IPC-facing summaries (`hasPassword` only, never the value) |
| `src-tauri/src/bin/socketkeeper-ssh.rs` | Client binary for `russh` bridge endpoints (pipe or Unix socket) |
| `src-tauri/src/bin/socketkeeper-guest.rs` | Guest relay watcher binary |
| `mcp/src/main.rs` | Stdio MCP server: JSON-RPC, two tools, no vault access |
| `portable/Socketkeeper/` | Assembled portable bundle (build output, **not** committed to Git) |
| `odd/tasks/` | Feature documents: specs S1…Sn, task log, traps already paid for |

## 3. The vault (at rest)

One file per installation: `vault.json` under the platform app-data directory
(`com.socketkeeper.app`), or under `SOCKETKEEPER_DATA_DIR` in portable mode.

| Property | Value |
|---|---|
| Master key | Argon2id, 64 MiB, t=3, p=1, 16-byte salt |
| Envelope (v2) | Contents sealed once with a random 32-byte data key (XChaCha20-Poly1305, fresh 24-byte nonce per write, AAD `socketkeeper-vault-v2-payload`); the data key is wrapped separately for the master password and for the recovery key, each bound to its own AAD |
| Upgrade | A v1 vault upgrades to the v2 envelope on first unlock: same password, same data |
| Writes | Atomic, `0600`, inside a `0700` directory |
| On lock | Key material zeroized; auto-lock after 15 min idle; locking closes every bridge |
| Recovery | `SK-XXXX-…` key (160 bits, eight groups of four). Resets the master password without losing profiles; rotating the master password can rotate the recovery key |

Stored password (per profile) is **three-state**: `password: null` keeps whatever the vault
holds, a value replaces it, `clearPassword: true` removes it. An empty string must never mean
"clear" — the dialog starts blank, so that would silently wipe the secret. The UI only ever
learns `hasPassword`, never the value.

### Keys

- PuTTY `.ppk` v2 and v3, encrypted or not, are converted to OpenSSH in-process via the
  `ssh-key` crate (features `ed25519`, `rsa`, `p256`, `dsa` are opt-in — without them a valid
  PPK parses but its key material fails with `unsupported algorithm`).
- OpenSSH-format keys are supported. Classic PEM/PKCS#1 is refused with an explicit message
  rather than half-parsed; supporting it needs a PKCS#8 path through `ssh-key`.
- The SHA-256 fingerprint is shown before a key is used.
- On Windows, secret-bearing paths are protected by a DACL (`private_fs`, `icacls` granted to
  the current user's SID from `whoami /user`), because NTFS has no unix modes; account names can
  fail to resolve (Azure AD), so the SID is used. `ssh-keygen` on Windows enforces that DACL.

## 4. Bridges and transports

A bridge is one authenticated SSH session held open by the app, exposed as a local endpoint.
The registry entry (`bridges.json`) records which transport serves it:

| `transport` | Platform / scenario | Endpoint | Client |
|---|---|---|---|
| `russh` | Windows direct | App-held russh session behind `\\.\pipe\socketkeeper-<id>` | `socketkeeper-ssh --endpoint …` |
| `russh` | macOS and Linux direct | App-held russh session behind `<short-socket-root>/<short-id>.sock` (private `0700` directory under the system temp dir; macOS rejects AF_UNIX paths ≥ 104 bytes) | `socketkeeper-ssh --endpoint …` |
| `guest-relay` | Windows guest in VMware, agent on host | Shared-folder relay (see §6) | Host MCP ↔ guest watcher ↔ guest `socketkeeper-ssh` |

An old registry entry without `transport` is still read by the MCP as the retired OpenSSH mux
path; this build writes `russh` for every bridge it opens.

Why `russh` on every platform: on Windows, native Win32 OpenSSH cannot multiplex
(`getsockname failed: Not a socket`), and MSYS2/Git-for-Windows OpenSSH mux sessions cannot pass
file descriptors (`mm_receive_fd: no message header`) — a ControlMaster looks healthy (`-O check`
passes) but every slave session dies; the app-held russh transport avoids fd passing entirely.
On Unix the same transport replaces the ControlMaster so the held session can see the command
stream (PTY requested, output inspected by the secret gate, audit recorded) and so keys and
passwords stay in memory instead of a handshake file. `SOCKETKEEPER_CLIENT` overrides the
`socketkeeper-ssh` client used by the MCP and the app; the copyable agent command invokes that
client with `--endpoint` and is PowerShell-quoted on Windows and POSIX-quoted on Unix.
`SOCKETKEEPER_SSH` overrides the Unix `ssh` binary the MCP uses for legacy mux entries.

Bridge lifecycle:

1. **Open** — authenticate once in-process from the vault (stored key or password; nothing written
   to disk), bind the per-bridge endpoint (named pipe or Unix domain socket), prove readiness with
   a ping, publish the registry.
2. **Inspect** — the UI shows label/host/port/user/transport and the copyable agent command.
3. **Close / lock / crash** — disconnect the russh session, close the listener (the Unix socket
   file is removed), republish the registry without the bridge. `purge_stale()` wipes the bridge
   root and socket root at every startup.

## 5. The MCP server (direct scenario)

`mcp/` is a small stdio JSON-RPC server with exactly two tools:

| Tool | Arguments | Behavior |
|---|---|---|
| `list_bridges` | — | Returns the bridges the human has open right now, merged from the local registry and (if configured) the guest relay |
| `run_command` | `profile` (label or id), `command`, optional `timeout_seconds` | Runs one command over one open bridge; returns exit code + stdout/stderr, output capped at 100 000 bytes |

Registry location precedence: `SOCKETKEEPER_REGISTRY` wins, then `SOCKETKEEPER_DATA_DIR`
(portable: `<dir>/bridges.json`), then the platform app-data default. Unset, empty, or
whitespace-only `SOCKETKEEPER_DATA_DIR` values keep the platform default (values are otherwise
used verbatim — trimming is only the emptiness check).

Fail-closed contract: an unknown/closed bridge, a missing registry, or a stale relay
publication produces a secret-free error, never a fallback to dialing the server directly.
The MCP server has no tool that opens a bridge and cannot read the vault.

## 6. Guest relay (VM scenario)

When the bridge master must live inside a Windows VMware guest (no `sshd` in the guest, no
installs allowed), the portable watcher `socketkeeper-guest` bridges the gap over the permanent
HGFS shared folder. The shared folder is the trust boundary; the session id only prevents
stale/crossed requests.

```mermaid
sequenceDiagram
    participant MCP as Host MCP<br/>SOCKETKEEPER_RELAY_DIR
    participant Share as Shared folder
    participant Watch as socketkeeper-guest<br/>(guest, manual launch)
    participant GApp as Guest app + bridge
    participant Srv as Remote server
    Note over Watch,GApp: Watcher reads guest bridges.json,<br/>republishes heartbeat ≤ every 2 s
    Watch->>Share: registry.json {version, publishedAtMs, bridges[]}
    Note over MCP: Host lists only publications<br/>fresh within 10 s (RELAY_FRESHNESS_MS)
    MCP->>Share: Atomic write requests/req-‹id›.json<br/>{id, sessionId, profileId, command,<br/>timeoutSeconds, expiresAtMs}
    Watch->>Share: Poll requests/ (default 250 ms)
    Watch->>Watch: Reject foreign session / expired / duplicate
    Watch->>GApp: Execute through already-open bridge<br/>via local socketkeeper-ssh
    GApp->>Srv: command
    Srv-->>Watch: exitCode, stdout, stderr (≤ 100 000 bytes)
    Watch->>Share: Atomic write results/res-‹id›.json, delete request
    MCP->>Share: Poll results/
    MCP-->>Agent: exitCode + output
```

Protocol facts (single source of truth: `odd/tasks/socketkeeper-guest-relay.md`):

| Item | Rule |
|---|---|
| Layout | `registry.json`, `requests/req-<id>.json`, `results/res-<id>.json` under the relay dir |
| Writes | Atomic (temp file + rename in the same directory) on both sides |
| Registry heartbeat | Rewritten when the bridge set changes, and at most every 2 s |
| Host freshness | Only publications within ±10 s of now are listed |
| Requests | `{id, sessionId, profileId, command, timeoutSeconds, expiresAtMs}`; foreign-session, expired, and duplicate requests are rejected |
| Results | `{id, exitCode, stdout, stderr}`, or `{id, error}` with a fixed secret-free message when the bridge is gone/unusable; output capped at 100 000 bytes |
| Cleanup | Request/result files deleted after completion; leftovers purged on watcher start |
| Fail-closed | If the guest registry disappears (e.g. `purge_stale()` at guest app start), the watcher clears and stops republishing bridges instead of executing against stale state (fixed after verifier blocker B1) |
| Secrets | Never enter the shared folder; the guest-local `socketPath` in the relay registry is informational only on the host |

Known advisories (none executes beyond the documented shared-folder trust boundary): per-stream
output-cap wording, leftover duplicate/wrong-session files until purge, a possible orphan result
if the host MCP times out first, verbatim relay error passthrough, and an unvalidated request-id
path. See the feature log for details.

## 7. Portable mode

`SOCKETKEEPER_DATA_DIR` makes app, MCP, and watcher agree on a portable data directory instead
of the platform app-data dir. The portable bundle is four binaries (app, `socketkeeper-ssh`,
`socketkeeper-guest`, `socketkeeper-mcp`) assembled as documented in the
[Runbook §Before you start](RUNBOOK.md#before-you-start-both-scenarios). The binaries are build
artifacts and are not committed to Git; `portable/` is ignored. Remember the Tauri CLI caveat:
only `npm run tauri build -- --no-bundle` produces a production-context app binary.

## 8. Build, test, and verify

| Command | Result |
|---|---|
| `npm install` | Install frontend deps |
| `npm run tauri dev` | App with hot reload |
| `npm run dev` + `http://localhost:5173/?mock=1` | UI-only iteration without Rust (`?mock=absent|locked|empty|stale`, `&theme=dark\|light`) |
| `npm run build` | `tsc -b` + vite build |
| `cargo test --manifest-path src-tauri/Cargo.toml` | App suite (all platforms; loopback russh server tests) |
| `cargo test --manifest-path mcp/Cargo.toml` | MCP suite |
| `npm run tauri build` | Installers (`.app`/`.dmg`, Windows `.msi`/NSIS `.exe`, Linux `.deb`/AppImage) |
| `npm run tauri build -- --bundles appimage` | Linux AppImage only |
| `npm run mcp:build` | Release MCP binary |

Conventions: Rust `cargo fmt` before committing; no `unwrap()` in command paths (return
`AppError`); Conventional Commits, no `Co-Authored-By`; tests and docs travel with the behavior;
test-first when a deterministic test exists and the expected outcome is clear.

Traps already paid for (full list in `AGENTS.md`): `rename_all_fields` on IPC enums (variant
fields are not renamed by `rename_all`); the three-state stored password; the 104-byte macOS
socket-path limit; interprocess `GenericFilePath` on Unix; loopback `known_hosts` isolation;
Windows MSYS fd-passing limits (historical); Windows paths
inside JSON fixtures need escaping; `ssh-key` algorithm features are opt-in; never call a
mutex-method while holding its guard (deadlocks); `key` is a reserved React prop; Tauri maps
camelCase JS args to snake_case Rust params; plain `cargo build --release` embeds the dev
context; a stale `.dmg` breaks bundling (`hdiutil: convert failed`).

## 9. Platform support matrix

| Platform | App + vault | Bridge transport | Status |
|---|---|---|---|
| macOS | ✅ | App-held `russh` over a Unix domain socket via `socketkeeper-ssh` | Built and verified |
| Windows x64 | ✅ | App-held `russh` named pipe via `socketkeeper-ssh`; guest relay for VM guests | Built and verified |
| Linux x86_64 | ✅ | App-held `russh` over a Unix domain socket via `socketkeeper-ssh` | AppImage built and smoke-tested on Fedora 45; not yet published as a release asset |
| Windows guest (VMware) | ✅ portable, no install | `russh` in guest + `guest-relay` to host | Code, suites and live VM E2E verified (feature log L10) |

Deferred / refused: local port forwarding for web-app exploration (deferred, not designed);
classic PEM/PKCS#1 keys (refused explicitly). The app does not proxy, inspect, or restrict agent
commands; it grants transport, records a secret-free command activity log, and gates typed secrets
behind human approval.
