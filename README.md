# Socketkeeper

**Español:** [README.es.md](README.es.md)

A desktop app for macOS, Windows and Linux that turns an authenticated SSH session into a named,
revocable socket an agent can use — without the agent ever holding a password, a private key, or a
passphrase.

## The idea

Most ways of giving an agent access to a server hand over a secret: a key file in the repo, a
password in `.env`, a proxy that must be trusted for every command. Socketkeeper gives the agent a
door instead.

You connect once. The app holds your SSH session and hands you one line that reaches it through the
`socketkeeper-ssh` client. On macOS and Linux the line names the bridge's local Unix socket:

```
'/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-ssh' --endpoint '<socket-root>/<16-char-id>.sock'
```

On Windows the bridge is a named pipe:

```
& 'C:\path\to\socketkeeper-ssh.exe' --endpoint '\\.\pipe\socketkeeper-<id>'
```

Neither line carries a secret. Closing the bridge stops the app-held SSH session, closes the
endpoint (removing the socket file or named pipe), and that line stops working for anyone who kept
a copy.

Named, reusable secrets can be stored in the vault and injected into the SSH channel only after a
human approves the request in the secret-approval dialog; their values never reach the agent, the
UI, argv, logs or the registry.

## Keys

PuTTY `.ppk` files (v2 and v3, encrypted or not) are converted to OpenSSH inside the process using
[`ssh-key`](https://crates.io/crates/ssh-key). No `puttygen`, no external binary, no temporary file
outside the vault. The SHA-256 fingerprint is shown before you use the key.

OpenSSH-format keys are supported too. Classic PEM/PKCS#1 is refused with a clear message rather
than half-parsed.

## The vault

Profiles, keys, passwords and reusable secrets live in one encrypted file:

| Platform | Vault location |
| --- | --- |
| macOS | `~/Library/Application Support/com.socketkeeper.app/vault.json` |
| Windows | `%APPDATA%\com.socketkeeper.app\vault.json` |
| Linux | `${XDG_DATA_HOME:-$HOME/.local/share}/com.socketkeeper.app/vault.json` |

`SOCKETKEEPER_DATA_DIR` overrides the platform directory for portable setups.

- Master key: Argon2id, 64 MiB, t=3, p=1, 16-byte salt.
- Envelope encryption (v2): the contents are sealed once with a random 32-byte data key using
  XChaCha20-Poly1305 and a fresh 24-byte nonce on every write, bound to `socketkeeper-vault-v2-payload`.
  That data key is wrapped separately for the master password and, when one exists, for the recovery
  key, each bound to its own associated data.
- A v1 vault upgrades to this envelope on its first unlock: same password, same data.
- Written atomically, `0600`, in a `0700` directory.
- Key material is zeroized on lock; the derived key never leaves the process.
- Auto-lock after 15 minutes idle. Locking closes every bridge.

**Recovery.** Creating a vault issues a recovery key shaped `SK-XXXX-...` (160 bits, eight groups of
four characters). It resets the master password without losing the profiles, and changing the master
password can rotate it. Lose both the master password and the recovery key and the data is gone:
there is no server, no account, and no escrow.

## What it does not do

- It does not proxy or restrict the agent's commands. The app grants transport and the held russh
  session must see the command stream to relay it and gate typed secrets; every transport appends
  a secret-free activity log (`command-log.jsonl`, shown in the Activity panel) with the command,
  exit code and duration. Secret values and prompt text are never recorded. The Activity panel
  filters by profile and exports a Markdown report with local date/time and detail; the log is
  capped at 10 MiB and rotation keeps the newest 10,000 entries.
- It does not hide the mechanism. The endpoint path is the credential, and the interface says so.
- SSH agent authentication is not supported by the russh transport: a profile that asks for the
  agent's key is refused on open with a clear message; use a stored key or password instead.
- macOS, Windows x64 and Linux x86_64 are built and verified. Every platform uses the app-held
  russh transport: a named pipe on Windows, a Unix domain socket on macOS and Linux. The OpenSSH
  mux path is retired; the MCP server still reads a legacy registry entry without `transport`
  as mux for older builds.

## Agents: the MCP server

`mcp/` is a small stdio MCP server with two tools:

- `list_bridges` — the bridges the human has open right now, and nothing else.
- `run_command` — one command over one of those bridges, with an exit code and a timeout.

It has **no tool that opens a bridge**. It cannot read the vault, and it never sees a key or a
password: it reads a non-secret registry (`bridges.json`) that the app rewrites whenever a bridge
opens or closes. Closing the bridge in the app makes the tool fail closed on the next call.

```bash
cargo build --release --manifest-path mcp/Cargo.toml
```

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp"
    }
  }
}
```

Environment variables: `SOCKETKEEPER_REGISTRY` points at a different registry file,
`SOCKETKEEPER_SSH` at a different Unix `ssh` binary (only for legacy registry entries without
`transport`), `SOCKETKEEPER_CLIENT` overrides the `socketkeeper-ssh` client,
`SOCKETKEEPER_RELAY_DIR` enables the guest relay described
below, and `SOCKETKEEPER_DATA_DIR` points both the app and this server at a portable data directory:
the registry is read from `<dir>/bridges.json` instead of the platform app-data directory
(`SOCKETKEEPER_REGISTRY` still wins when set). Unset, empty, or whitespace-only values keep
the platform default.

### Guest relay (bridge inside a VM)

When the bridge master lives inside a Windows guest VM, the portable `socketkeeper-guest`
watcher runs in the guest and publishes a relay registry into a shared folder. Point the MCP
server at that folder with `SOCKETKEEPER_RELAY_DIR` and the guest bridges appear in
`list_bridges` like any other bridge; `run_command` reaches them through the shared folder
instead of a local socket:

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

Only fresh relay publications (within 10 seconds) are listed, and closing the bridge in the
guest makes the next call fail closed. Secrets never enter the shared folder: requests and
results carry only the command and its output.

Inside the guest, copy the portable folder to a local disk, unlock the vault there, open the
bridge, then launch the watcher by hand:

```powershell
.\socketkeeper-guest.exe `
  --relay-dir "\\vmware-host\Shared Folders\socketkeeper-relay" `
  --registry "$env:APPDATA\com.socketkeeper.app\bridges.json"
```

Pass `--registry "<data dir>\bridges.json"` instead when the guest app runs with
`SOCKETKEEPER_DATA_DIR`. The watcher republishes the guest bridge list every two seconds and
fails closed as soon as the guest registry disappears, so restarting the guest app revokes
host access until a bridge is opened again.

The `portable/Socketkeeper` folder is assembled from three builds; refresh it after changing
the app, the client, or the watcher:

```powershell
npm run tauri build -- --no-bundle
cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh --bin socketkeeper-guest
cargo build --release --manifest-path mcp/Cargo.toml
```

Copy `src-tauri\target\release\socketkeeper.exe`, `socketkeeper-ssh.exe`,
`socketkeeper-guest.exe`, and `mcp\target\release\socketkeeper-mcp.exe` into it. A plain
`cargo build --release` is not enough for the app binary: the Tauri CLI is what selects the
production context.

## Documentation

- [Runbook](docs/RUNBOOK.md) — visual step-by-step for the direct scenario and the VMware guest-relay scenario, with verification checklists and troubleshooting.
- [Architecture and operations](docs/ARCHITECTURE-AND-OPERATIONS.md) — vault cryptography, bridge transports, MCP contract, guest-relay wire protocol, portable mode, and the platform support matrix.
- Editable diagram source: [docs/diagrams/runbook-vm-scenarios.drawio](docs/diagrams/runbook-vm-scenarios.drawio).
- Versiones en español: [README.es.md](README.es.md), [docs/RUNBOOK.es.md](docs/RUNBOOK.es.md),
  [docs/ARCHITECTURE-AND-OPERATIONS.es.md](docs/ARCHITECTURE-AND-OPERATIONS.es.md).

## Development

```bash
npm install
npm run tauri dev      # app with hot reload
cargo test --manifest-path src-tauri/Cargo.toml
npm run build          # typecheck + frontend bundle
npm run tauri build                        # .app/.dmg, .msi/NSIS .exe, or .deb/AppImage
npm run tauri build -- --bundles appimage   # Linux AppImage only
```

Requires Rust 1.90+ and Node 20+. Linux builds need the WebKitGTK 4.1 development packages;
AppImages need `libfuse2` at runtime or `--appimage-extract-and-run`. Bridges do not need the
system OpenSSH client: every platform uses the app-held russh transport and the `socketkeeper-ssh`
client. Build it with
`cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh` and keep it
beside the app executable: the installed macOS `.app` looks for it in
`Socketkeeper.app/Contents/MacOS/`, the MCP server looks beside itself, and
`SOCKETKEEPER_CLIENT` overrides the path.

## License

MIT. See [LICENSE](LICENSE).
