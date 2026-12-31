# Socketkeeper Runbook

**Español:** [RUNBOOK.es.md](RUNBOOK.es.md)

**One idea to remember:** the human opens and owns every bridge. The agent only ever receives a
door (a socket, a named pipe, or a relay entry) — never a key, a password, or a passphrase.
Closing the bridge destroys the door, so anything the agent copied stops working.

This runbook covers the only two supported execution scenarios:

| Scenario | Where the bridge master lives | How the agent reaches it | Go to |
|---|---|---|---|
| **A — Direct** | On your own machine (macOS, Windows or Linux) | Local socket / named pipe via the MCP server | [Scenario A](#scenario-a--direct-execution-on-your-machine) |
| **B — VM guest relay** | Inside a Windows VMware guest | Shared folder (`\\vmware-host\Shared Folders\…`) via the `socketkeeper-guest` watcher | [Scenario B](#scenario-b--execution-through-a-windows-vmware-guest) |

```mermaid
flowchart TD
    Q{Where do you run<br/>Socketkeeper?} -->|Same machine<br/>as your agent| A[Scenario A<br/>Direct]
    Q -->|Inside a Windows VM<br/>guest, agent stays on host| B[Scenario B<br/>Guest relay]
    A --> A1[Open bridge in the app<br/>MCP reads bridges.json]
    B --> B1[Open bridge in the guest app<br/>Watcher publishes to shared folder]
    A1 --> C{Close the bridge}
    B1 --> C
    C -->|Master killed, endpoint deleted| D[Revoked<br/>agent calls fail closed]
    classDef a fill:#1E6F5C,stroke:#0B3D31,stroke-width:2px,color:#FFFFFF
    classDef b fill:#7A5AF8,stroke:#3D2A8C,stroke-width:2px,color:#FFFFFF
    classDef end fill:#B42318,stroke:#6E130D,stroke-width:2px,color:#FFFFFF
    class A,A1 a
    class B,B1 b
    class D end
```

---

## Before you start (both scenarios)

### Prerequisites

| Requirement | Direct (A) | VM guest relay (B) |
|---|---|---|
| Socketkeeper app built or installed | ✅ host | ✅ host **and** guest (portable copy, no install in the guest) |
| `socketkeeper-mcp` binary | ✅ host | ✅ host |
| `socketkeeper-ssh` client | Built for the host and placed beside the app (macOS: `Socketkeeper.app/Contents/MacOS/`) | ✅ guest (the watcher drives it) |
| `socketkeeper-guest` watcher | — | ✅ guest only |
| VMware Tools + HGFS shared folder mounted both ways | — | ✅ |
| System OpenSSH with ControlMaster | Not needed: bridges use the app-held `russh` transport | Not needed on the host (relay uses the shared folder) |
| Network route guest → SSH server (e.g. guest VPN) | — | ✅ the guest must reach the server |

### The four portable binaries

The portable bundle (`portable/Socketkeeper/`) is assembled from three builds. Refresh it after
any change to the app, the client, or the watcher:

```powershell
npm run tauri build -- --no-bundle
cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh --bin socketkeeper-guest
cargo build --release --manifest-path mcp/Cargo.toml
```

Copy these four files into `portable/Socketkeeper/`:

| File | Built by | Role |
|---|---|---|
| `socketkeeper.exe` | Tauri CLI | The desktop app (vault + bridge master) |
| `socketkeeper-ssh.exe` | `cargo build --bin socketkeeper-ssh` | Client that speaks to a `russh` bridge endpoint (the same binary is built for macOS/Linux hosts and placed beside the app) |
| `socketkeeper-guest.exe` | `cargo build --bin socketkeeper-guest` | Guest watcher that publishes the relay registry |
| `socketkeeper-mcp.exe` | MCP crate | Stdio MCP server the agent talks to |

> ⚠️ A plain `cargo build --release` is **not** enough for the app binary: the Tauri CLI selects
> the production context. A cargo-only binary opens `localhost:5173` in production and fails when
> Vite is not running. Always use `npm run tauri build -- --no-bundle` for the portable app.
>
> The `.exe` files are build artifacts and are intentionally **not** committed to Git
> (`portable/` is ignored). Rebuild them with the commands above.

Binary help lines (verify you have the right build):

```text
socketkeeper-guest --help
  usage: socketkeeper-guest --relay-dir <dir> --registry <bridges.json> [--poll-ms <n>] [--client <socketkeeper-ssh>]

socketkeeper-ssh (no --help flag; wrong options print usage to stderr)
  usage: socketkeeper-ssh --endpoint <endpoint> [--ping | --command <string> | --shell | [--] [command words...]]
```

---

## Scenario A — Direct execution on your machine

The bridge master, the MCP server, and the agent all live on the same machine.

```mermaid
flowchart LR
    subgraph HOST["Your machine"]
        APP["Socketkeeper app<br/>vault + bridge master"]
        MCP["socketkeeper-mcp<br/>stdio MCP server"]
        REG[("bridges.json<br/>non-secret registry")]
        AGENT["Agent<br/>OpenCode / any MCP client"]
        APP -->|"republishes on<br/>open / close"| REG
        REG --> MCP
        MCP -->|"list_bridges"| AGENT
        MCP -->|"run_command"| AGENT
        APP -.->|"socket / named pipe<br/>(the door)"| MCP
    end
    APP -->|"SSH session<br/>(authenticated once, by you)"| SRV["Remote server<br/>deploy@host:2222"]
    classDef host fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#0B2E23
    classDef srv fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    class APP,MCP,REG,AGENT host
    class SRV srv
```

### A1. Create or unlock the vault

1. Launch the app (`socketkeeper.exe`, or `npm run tauri dev` while developing).
2. First run: create the vault with a master password. **Save the recovery key** shown once —
   lose both the password and the recovery key and the data is gone (there is no server, no
   account, no escrow).
3. Later runs: unlock with the master password (or the recovery key to reset it).

### A2. Add a profile and a key

1. Import the key: PuTTY `.ppk` v2/v3 (encrypted or not) or an OpenSSH key. PEM/PKCS#1 is refused
   explicitly — convert it first with `ssh-keygen -p` / PuTTYgen outside Socketkeeper.
2. Check the SHA-256 fingerprint shown before you use the key.
3. Optional: store a password beside the key (three-state field: blank keeps the stored secret,
   a value replaces it, `clearPassword: true` removes it).
4. Create the profile: label, host, port, user, auth (key and/or password).

### A3. Open the bridge

1. In the app, open the bridge for the profile.
2. The app authenticates **once**, as you, and holds the SSH session:
   - Windows: the app-held `russh` transport behind the named pipe
     `\\.\pipe\socketkeeper-<id>`, reached through `socketkeeper-ssh`.
   - macOS/Linux: the same app-held `russh` transport behind a Unix domain socket
     (`<temp>/socketkeeper/<id>.sock`), reached through `socketkeeper-ssh`.
3. The app republishes `bridges.json` (profile id, label, host, port, user, `socketPath`,
   optional `transport`, opened-at). It contains **no secrets**.
4. Copy the agent command shown by the app, or let the MCP server use the registry directly.

### A4. Wire the MCP server into your agent

Point your MCP client at the release binary (direct scenario, platform defaults):

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp"
    }
  }
}
```

Optional environment overrides:

| Variable | Effect |
|---|---|
| `SOCKETKEEPER_REGISTRY` | Read a different `bridges.json` (wins over everything) |
| `SOCKETKEEPER_DATA_DIR` | Portable mode: registry at `<dir>/bridges.json` (unset/blank = platform default) |
| `SOCKETKEEPER_SSH` | Use a different Unix `ssh` binary (legacy mux entries only) |
| `SOCKETKEEPER_CLIENT` | Use a different `socketkeeper-ssh` client |
| `SOCKETKEEPER_RELAY_DIR` | Enable the guest relay (scenario B) |

### A5. Verify (expected results)

```mermaid
sequenceDiagram
    participant You as You (human)
    participant App as Socketkeeper app
    participant MCP as socketkeeper-mcp
    participant Agent as Agent
    participant Srv as Remote server
    You->>App: Unlock vault, open bridge
    App->>Srv: Authenticate once (key/password)
    App->>App: Become session master
    App->>MCP: Publish bridges.json
    Agent->>MCP: list_bridges
    MCP-->>Agent: [ { label, host, user, transport, ... } ]
    Agent->>MCP: run_command { profile: "<label>", command: "hostname" }
    MCP->>App: Reuse master via socket / named pipe
    App->>Srv: hostname
    Srv-->>Agent: exitCode 0 + stdout
    You->>App: Close bridge
    App->>App: Kill master, delete endpoint
    Agent->>MCP: run_command { profile: "<label>", command: "hostname" }
    MCP-->>Agent: Error — bridge closed / not found (fail closed)
```

- [ ] `list_bridges` returns exactly the bridges you opened — nothing else.
- [ ] `run_command` with `hostname` returns exit code `0` and the server's hostname.
- [ ] After closing the bridge in the app, the same `run_command` **fails closed**.
- [ ] The copyable agent command stops working in a terminal too.

The MCP server exposes exactly two tools — `list_bridges` and `run_command`. There is **no tool
that opens a bridge**, and it cannot read the vault.

---

## Scenario B — Execution through a Windows VMware guest

Use this when the bridge must live inside a Windows VM guest (for example because only the guest
has the VPN route to the server), while your agent runs on the host. **Nothing is installed in
the guest**: portable binaries run from a local copy, and the vault never leaves the guest.

![VM guest-relay deployment diagram (editable draw.io source: diagrams/runbook-vm-scenarios.drawio)](diagrams/runbook-vm-scenarios.drawio.svg)

```mermaid
flowchart TB
    subgraph HOST["Host machine"]
        HAGENT["Agent (OpenCode)"]
        HMCP["socketkeeper-mcp<br/>env: SOCKETKEEPER_RELAY_DIR"]
        HAGENT --> HMCP
    end
    subgraph SHARE["HGFS shared folder<br/>= the trust boundary"]
        REGR[("registry.json<br/>heartbeat ≤ 2 s")]
        REQD[("requests/req-‹id›.json")]
        RESD[("results/res-‹id›.json")]
    end
    subgraph GUEST["Windows VMware guest"]
        GAPP["Socketkeeper app (portable)<br/>vault stays in the guest"]
        GWATCH["socketkeeper-guest.exe<br/>watcher (manual launch)"]
        GSSH["socketkeeper-ssh.exe<br/>local client"]
        GREG[("bridges.json<br/>guest-local")]
        GAPP --> GREG
        GWATCH -->|"reads"| GREG
        GWATCH -->|"publishes / heartbeat"| REGR
        GWATCH -->|"polls requests/"| REQD
        GWATCH -->|"writes results/"| RESD
        GWATCH -->|"executes only through<br/>the already-open bridge"| GSSH
        GSSH --> GAPP
    end
    HMCP -->|"fresh (≤ 10 s) publications<br/>merged into list_bridges"| REGR
    HMCP -->|"run_command:<br/>atomic request write"| REQD
    HMCP -->|"polls for result"| RESD
    GAPP -->|"SSH over guest VPN"| SRV["Remote server"]
    classDef share fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    classDef guest fill:#EDE9FE,stroke:#5B21B6,stroke-width:2px,color:#2E1065
    classDef host fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#052E16
    class REGR,REQD,RESD share
    class GAPP,GWATCH,GSSH,GREG guest
    class HAGENT,HMCP host
```

### B1. Prepare the shared folder (host side, once)

1. In VMware, share a folder (for example `socketkeeper-relay`) with the guest,
   read/write both ways. It stays mounted while you work: `Está montada mientras trabajo con la virtual`.
2. Create three entries inside it (the watcher also tolerates creating them, but pre-creating
   avoids first-run races):

```text
\\vmware-host\Shared Folders\socketkeeper-relay\
├── registry.json        (published by the watcher)
├── requests\            (host MCP writes req-<id>.json here)
└── results\             (guest watcher writes res-<id>.json here)
```

### B2. Copy the portable bundle into the guest (no install)

1. Copy `portable/Socketkeeper/` (the four `.exe` files) to a **local** folder inside the guest,
   for example `C:\Socketkeeper\`. Run from the local copy — never from the shared folder itself,
   and never put the vault in the shared folder.
2. Confirm the guest can reach the shared folder both ways and can reach the SSH server
   (directly or through the guest VPN).

### B3. In the guest: unlock, create profiles, open the bridge

1. Launch `C:\Socketkeeper\socketkeeper.exe` in the guest.
2. Create/unlock the **guest** vault (profiles are created separately in the guest vault — they
   do not sync from the host).
3. Import the key / define the profile, then open the bridge. The guest app republishes its
   local `bridges.json`:

| Guest launch mode | Guest registry path |
|---|---|
| Default (platform app-data) | `%APPDATA%\com.socketkeeper.app\bridges.json` |
| Portable (`SOCKETKEEPER_DATA_DIR` set) | `<data dir>\bridges.json` |

### B4. In the guest: launch the watcher (by hand, every session)

```powershell
cd C:\Socketkeeper
.\socketkeeper-guest.exe `
  --relay-dir "\\vmware-host\Shared Folders\socketkeeper-relay" `
  --registry "$env:APPDATA\com.socketkeeper.app\bridges.json"
```

| Flag | Required | Meaning |
|---|---|---|
| `--relay-dir <dir>` | ✅ | Shared relay directory (`registry.json`, `requests/`, `results/`) |
| `--registry <path>` | ✅ | Guest `bridges.json` published by the guest app |
| `--poll-ms <n>` | optional | Poll interval in ms (default `250`) |
| `--client <path>` | optional | `socketkeeper-ssh` binary (default: beside the watcher exe) |

If the guest app runs portable, pass `--registry "<data dir>\bridges.json"` instead.
The watcher republishes the guest bridge list as a heartbeat at most every 2 seconds and
**fails closed as soon as the guest registry disappears** (for example after `purge_stale()` on
app start): host access is revoked until a bridge is opened again.

### B5. On the host: point the MCP server at the relay

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp",
      "env": {
        "SOCKETKEEPER_DATA_DIR": "D:\\Portable\\Socketkeeper",
        "SOCKETKEEPER_RELAY_DIR": "\\\\vmware-host\\Shared Folders\\socketkeeper-relay"
      }
    }
  }
}
```

| Variable | Effect |
|---|---|
| `SOCKETKEEPER_RELAY_DIR` | Merge guest-relay bridges into `list_bridges`; route their `run_command` through the shared folder |
| `SOCKETKEEPER_DATA_DIR` | Host portable mode: local registry at `<dir>/bridges.json` (`SOCKETKEEPER_REGISTRY` still wins) |

### B6. Verify (expected results)

```mermaid
sequenceDiagram
    participant Agent as Agent (host)
    participant MCP as socketkeeper-mcp (host)
    participant Share as Shared folder
    participant Watch as socketkeeper-guest (guest)
    participant GApp as Socketkeeper app (guest)
    participant Srv as Remote server
    Note over GApp,Watch: Guest: unlock, open bridge, launch watcher
    Watch->>Share: registry.json (heartbeat ≤ 2 s)
    Agent->>MCP: list_bridges
    MCP-->>Agent: Host bridges + guest bridges (transport: guest-relay)
    Agent->>MCP: run_command { profile: "Guest staging", command: "hostname" }
    MCP->>Share: Atomic write requests/req-<id>.json
    Watch->>Share: Poll requests/ (default 250 ms)
    Watch->>GApp: Execute via local socketkeeper-ssh<br/>(only through the already-open bridge)
    GApp->>Srv: hostname
    Srv-->>Watch: exitCode + stdout/stderr (≤ 100 000 bytes)
    Watch->>Share: Write results/res-<id>.json, delete request
    MCP->>Share: Poll results/
    MCP-->>Agent: exitCode 0 + stdout
    Note over GApp: You close the bridge in the guest
    GApp->>GApp: Kill master, delete endpoint, registry shrinks
    Watch->>Share: Republish (bridge gone) or stop heartbeating
    Agent->>MCP: run_command { profile: "Guest staging", command: "hostname" }
    MCP-->>Agent: Fail-closed error (secret-free)
```

- [ ] Host `list_bridges` includes the guest bridge with `transport: "guest-relay"`.
- [ ] Only **fresh** relay publications (published within the last 10 seconds) are listed.
- [ ] `run_command hostname` returns exit code `0` and the remote hostname.
- [ ] Request/result files are deleted after completion; leftovers are purged on watcher start.
- [ ] Closing the bridge **in the guest** makes the next host call fail closed.
- [ ] No secret ever enters the shared folder: requests/results carry only command + output.

Full manual checklist (completed by the user in the live VM, feature log L10):
copy bundle → unlock/open in guest over its VPN → launch watcher → set
`SOCKETKEEPER_RELAY_DIR` on host → `list_bridges` → `run_command hostname` → close in guest →
confirm fail-closed.

---

## Revocation (both scenarios)

```mermaid
flowchart TD
    Close{You close the bridge<br/>in the app} --> Kill[Master process killed]
    Kill --> Del[Socket / named pipe deleted]
    Del --> Repub[bridges.json republished<br/>bridge removed]
    Repub --> Fail{Agent calls<br/>run_command?}
    Fail -->|Direct| F1[Error: bridge not found / closed]
    Fail -->|Guest relay| F2[Watcher republishes without it<br/>or heartbeat stops → stale → hidden]
    F2 --> F3[Error: fail-closed, secret-free]
    classDef stop fill:#B42318,stroke:#6E130D,stroke-width:2px,color:#FFFFFF
    class F1,F3 stop
```

Closing is revocation. A copied command, a stale `list_bridges` result, or a leftover request
file cannot resurrect access: the master is gone and the endpoint is deleted.

---

## Environment variable reference

| Variable | Used by | Precedence / default |
|---|---|---|
| `SOCKETKEEPER_REGISTRY` | App + MCP | Wins over `SOCKETKEEPER_DATA_DIR` |
| `SOCKETKEEPER_DATA_DIR` | App + MCP | Portable data dir; unset/empty/whitespace keeps the platform default |
| `SOCKETKEEPER_RELAY_DIR` | Host MCP | Enables the `guest-relay` transport merge |
| `SOCKETKEEPER_SSH` | MCP (legacy mux entries) | Overrides the Unix OpenSSH client |
| `SOCKETKEEPER_CLIENT` | App / MCP (russh path) | Overrides `socketkeeper-ssh` |

Relay protocol constants: registry heartbeat ≤ 2 s, host freshness window 10 s, watcher poll
default 250 ms, output capture bound 100 000 bytes, requests carry an expiry (`expiresAtMs`)
and a session id; foreign, expired, and duplicate requests are rejected.

---

## Troubleshooting

| Symptom | Likely cause | Fix |
|---|---|---|
| Channel/bridge never appears in `list_bridges` | MCP reads the wrong registry | Check precedence: `SOCKETKEEPER_REGISTRY` > `SOCKETKEEPER_DATA_DIR` > platform default; restart the MCP server after changing env |
| Guest bridge missing on host | Relay publication stale (> 10 s) or watcher down | Confirm `socketkeeper-guest` is running in the guest and `registry.json` mtime is fresh; check `SOCKETKEEPER_RELAY_DIR` path spelling (`\\vmware-host\Shared Folders\…`) |
| `run_command` times out in relay mode | Watcher not polling, or result lost | Verify the guest can write `results\`; check `--relay-dir` in the guest matches the host env exactly; raise `--poll-ms` is **not** the fix — look for a dead watcher |
| Host call succeeds but should be revoked | Bridge still open in guest app | Close it in the **guest** app (the master lives there); host-side config cannot revoke it |
| Watcher keeps publishing 0 bridges | Guest registry disappeared (`purge_stale()` at guest app start) | This is fail-closed by design: reopen the bridge in the guest app; the watcher picks it up within one heartbeat |
| Portable app opens `ERR_CONNECTION_REFUSED` / `localhost:5173` | App binary built with plain `cargo build --release` | Rebuild with `npm run tauri build -- --no-bundle` and recopy `socketkeeper.exe` |
| Windows: `getsockname failed: Not a socket` | Native Win32 OpenSSH cannot multiplex | Windows builds use the app-held `russh` transport behind a named pipe; a mux path is no longer used in production |
| Agent command fails with `socketkeeper-ssh` not found | The client binary is not beside the app or the MCP | Build it (`cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh`), copy it beside the app (macOS: `Socketkeeper.app/Contents/MacOS/`) or the MCP, or set `SOCKETKEEPER_CLIENT` |
| Open fails with `agent authentication is not supported on this transport` | The profile uses SSH agent auth | Use a stored key or password profile; the russh transport does not support agent auth |
| `socketkeeper-ssh --help` errors | The client has no `--help` flag | Expected: it prints usage to stderr. Use `--endpoint <endpoint> --ping` to probe a bridge |
| Shared folder works one way only | HGFS mount not enabled both ways in VMware settings | Enable the share read/write in both VM settings and guest VMware Tools |
| Leftover `req-*.json` after a timeout | MCP timed out before the watcher answered | Harmless but noisy: the watcher purges leftovers on start and rejects expired/duplicate ids; delete stale files manually if needed |

---

## Shutdown order

| Step | Direct (A) | VM guest relay (B) |
|---|---|---|
| 1 | Close bridges in the app (or lock the vault — locking closes every bridge) | Close bridges in the **guest** app |
| 2 | Stop the agent session / MCP server | Stop the guest watcher (`Ctrl+C` in its console) |
| 3 | Confirm `run_command` fails closed | Confirm the host `list_bridges` no longer shows the guest bridge, then stop the MCP server |
| 4 | — | Unmount/disable the shared folder only after the watcher is stopped |

## Next steps

- Detailed internals (vault crypto, transports, wire protocols, security invariants):
  [ARCHITECTURE-AND-OPERATIONS.md](ARCHITECTURE-AND-OPERATIONS.md)
- Repository conventions and traps already paid for: `AGENTS.md` at the repo root.
