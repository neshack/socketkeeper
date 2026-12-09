# Socketkeeper

A desktop app for macOS and Windows that turns an authenticated SSH session into a named,
revocable socket an agent can use — without the agent ever holding a password, a private key, or a
passphrase.

## The idea

Most ways of giving an agent access to a server hand over a secret: a key file in the repo, a
password in `.env`, a proxy that must be trusted for every command. Socketkeeper gives the agent a
door instead.

You connect once. The app opens an OpenSSH ControlMaster, keeps the socket, and hands you one line:

```
ssh -S "/Users/you/Library/Application Support/com.socketkeeper.app/bridges/<id>/control.sock" -p 2222 deploy@host
```

That line carries no secret. Closing the bridge exits the master, deletes the socket, and that
line stops working for anyone who kept a copy.

## Keys

PuTTY `.ppk` files (v2 and v3, encrypted or not) are converted to OpenSSH inside the process using
[`ssh-key`](https://crates.io/crates/ssh-key). No `puttygen`, no external binary, no temporary file
outside the vault. The SHA-256 fingerprint is shown before you use the key.

OpenSSH-format keys are supported too. Classic PEM/PKCS#1 is refused with a clear message rather
than half-parsed.

## The vault

Profiles, keys and passwords live in one file:

```
~/Library/Application Support/com.socketkeeper.app/vault.json
```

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

- It does not proxy, inspect, or log the agent's commands. The app grants transport; what happens
  over the socket is between the agent and the server.
- It does not hide the mechanism. The socket path is the credential, and the interface says so.
- It does not claim Linux support yet. macOS and Windows x64 are built and verified; on Windows
  the bridge transport needs the MSYS OpenSSH that ships with Git for Windows, because the native
  Win32 OpenSSH cannot multiplex a ControlMaster. The app, the vault and the MCP server run
  natively on Windows.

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

Two environment variables exist for testing and unusual layouts: `SOCKETKEEPER_REGISTRY` points at
a different registry file, and `SOCKETKEEPER_SSH` at a different `ssh` binary.

## Development

```bash
npm install
npm run tauri dev      # app with hot reload
cargo test --manifest-path src-tauri/Cargo.toml
npm run build          # typecheck + frontend bundle
npm run tauri build    # .app bundle
```

Requires Rust 1.90+, Node 20+, and the system OpenSSH client. On Windows, bridges additionally
require [Git for Windows](https://git-scm.com/download/win) (its `usr\bin\ssh.exe` is the only
OpenSSH there that supports ControlMaster); set `SOCKETKEEPER_SSH` to point at a different one.
`npm run tauri build` produces the `.msi` and NSIS `.exe` installers on Windows.

## License

MIT. See [LICENSE](LICENSE).
