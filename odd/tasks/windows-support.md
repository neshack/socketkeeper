# windows-support

Objective: run Socketkeeper on Windows x64 without weakening the door-not-a-key model, using the MSYS OpenSSH shipped with Git for Windows as the multiplexing transport (native Win32 OpenSSH has no ControlMaster).
Branch: `feat/windows-support`. Delivery strategy: `exception-ok` (personal tool, work-unit commits on the feature branch, no chained PR). Test runner: `cargo test` (both crates), `tsc -b` + `vite build`, `npm run tauri build`.

## Specs

- **S1** The application builds and runs on Windows x64: "Quiero que construyas la aplicación para que corra también en windows". The Tauri app (vault, key import, profile store, Spanish UI) and the MCP server work there, and `npm run tauri build` produces a Windows bundle.
- **S2** On Windows the bridge master, the control operations and the copyable agent command use the ssh from Git for Windows (MSYS OpenSSH), resolved automatically from the Git installation (git in PATH, standard install dirs) or from `SOCKETKEEPER_SSH` when set. Rationale, observed on this machine: native Win32 OpenSSH cannot multiplex ("getsockname failed: Not a socket"), while Git's ssh opens the mux client path normally. When no multiplexing-capable ssh is found, opening a bridge fails with one clear error and leaves no secret on disk.
- **S3** The control socket stays under the AF_UNIX path limit on every platform (100 bytes kept as the safe bound), using the short per-user temp root; a UUID profile still fits.
- **S4** Password/askpass auth works on Windows with the MSYS ssh: the helper stays a `#!/bin/sh` script (observed executable by MSYS programs), is removed after a successful handshake and after any failure, and never appears in argv, logs or the registry.
- **S5** Secret-bearing paths on Windows get a user-only ACL (best effort, the equivalent of 0700/0600), the vault keeps its atomic write, and failures never block the safe path.
- **S6** `purge_stale` does not wipe another instance's live bridges on Windows: `process_is_alive` is implemented for Windows.
- **S7** The MCP server runs on Windows: it defaults to the same registry the app publishes (`%APPDATA%\com.socketkeeper.app\bridges.json`), resolves the MCP binary with its `.exe` suffix, and uses the same MSYS ssh for `run_command`.
- **S8** Both Rust test suites compile and pass on Windows. Unix-only tests (shell stubs, unix permissions) stay gated to unix so macOS coverage does not regress; new Windows tests cover ssh resolution, the socket path length, process liveness, registry defaults and ACL hardening.
- **S9** The UI is usable on Windows: the window is undecorated with in-app minimize/maximize/close controls, shortcut hints read Ctrl on Windows (the handlers already accept ctrl), and the macOS traffic-light padding is not applied.
- **S10** Documentation states platform support honestly: Windows verified with Git for Windows ssh; Linux remains unverified.

Acceptance checks: S2 by unit tests over a fake Git layout plus the observed mux probe; S3 by the existing path-length test on Windows; S6 by process liveness tests; S8 by `cargo test` on both crates in this Windows session; S9 by the frontend build and a rendered mock screenshot; a real end-to-end bridge against a live SSH server remains a manual check, because this machine has no SSH server.

## Tasks

- T1 branch + feature document — S1..S10 — inline — ✅ branch `feat/windows-support` created; this document.
- T2 test baseline: both suites compile on Windows, unix tests gated, portable tests added (path length, process liveness, purge owner) — S8 — inline — ✅ `cargo test` on Windows: MCP 12 green, app 53 green; unix transport tests kept under `#[cfg(all(test, unix))]`; JSON fixture now escapes Windows paths.
- T3 Windows ssh resolution, agent command and clear error (app) with tests — S2 — inline — ✅ `resolve_windows_ssh` (PATH git, Program Files, LOCALAPPDATA, `SOCKETKEEPER_SSH` override), PowerShell-quoted agent command naming the MSYS ssh, `CREATE_NO_WINDOW` on every spawn, clear error when absent; 2 Windows tests.
- T4 askpass, private ACLs, socket root and `process_is_alive` (app) with tests — S3, S4, S5, S6 — inline — ✅ `private_fs` module: icacls DACL by user SID (Azure AD names do not resolve), inheritable on directories; `whoami /user` cached; `tasklist` liveness; Cygwin-safe socket bound; askpass shebang verified executable by MSYS programs; `ssh-keygen` round-trip test now passes on Windows with a hardened file.
- T5 MCP on Windows: registry default, ssh resolution, `.exe` suffix, tests — S7 — inline — ✅ `%APPDATA%\com.socketkeeper.app\bridges.json`, MSYS ssh resolver, `.exe` in `resolve_mcp_binary`, console hidden; Windows registry-default test.
- T6 UI/window: `tauri.windows.conf.json`, window controls, Ctrl hints, CSS — S9 — inline — ✅ window created hidden and shown after setup; on Windows the frame is removed at runtime and `WindowControls` (minimize/maximize/close) draws the chrome, with the window permissions added to the capability; shortcut hints read Ctrl on Windows; macOS traffic-light gutter kept only on macOS; `tsc -b` + `vite build` clean and the mock rendered at 1180×780.
- T7 docs: README, PRODUCT.md, AGENTS.md, feature log mirror — S10 — inline — ✅ README states macOS+Windows and the Git for Windows requirement; PRODUCT.md operating context, constraints and open decisions updated; AGENTS.md gained the Windows traps (native ssh has no mux, DACL privacy, JSON path escaping) and honest pending items (Linux unverified).
- T8 full verification: both suites, `npm run build`, `npm run tauri build`; evidence recorded and work-unit commits made.

## Log

- **L1** (2026-12-09) User request, verbatim: "Quiero que construyas la aplicación para que corra también en windows".
- **L2** (2026-12-09) Product decision, chosen by the user: use Git for Windows' MSYS ssh as the Windows transport (over WSL or a degraded Windows build).
- **L3** Observed evidence before writing code, on this Windows machine: native `C:\Windows\System32\OpenSSH\ssh.exe` (9.5p2) fails `-O check` with "getsockname failed: Not a socket"; `C:\Program Files\Git\usr\bin\ssh.exe` (10.2p1) reaches "Control socket connect(...): No such file or directory", i.e. its mux client path is real; a `#!/bin/sh` script executes through Git's `env.exe`, so an askpass helper in that shape is runnable by MSYS ssh; WSL Ubuntu 24.04 exists but has no sshd, so no local SSH server is available for an end-to-end bridge.
- **L4** Baseline on Windows before any change: `cargo test --no-run` fails to compile the test targets of both crates on unix-only test code (`std::os::unix::fs::PermissionsExt` in `bridge.rs`, `keys.rs` and `mcp/src/main.rs`). The library and binary sources themselves compile.
- **L5** (2026-12-09) Backend decisions, all with observed evidence: unix transport tests are gated under `#[cfg(all(test, unix))]` and a cross-platform module adds path-length, spawn-failure, purge-owner and process-liveness tests; the MCP registry fixture now JSON-escapes the socket path (a raw Windows path made it invalid JSON and four portable tests failed until fixed). Windows privacy uses an icacls DACL granted by the current user's SID, because the Azure AD account name does not resolve; `ssh-keygen` on Windows enforces that DACL, so the converted-key round trip needs it too. `SOCKETKEEPER_SSH` overrides the resolved MSYS ssh. Every ssh spawn uses `CREATE_NO_WINDOW`.
- **L6** (2026-12-09) UI: the Windows window is undecorated, so the app draws minimize/maximize/close itself; the window is created hidden and shown after setup so no native frame flashes. The macOS traffic-light gutter applies only on macOS.
