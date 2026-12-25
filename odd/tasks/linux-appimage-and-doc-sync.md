# linux-appimage-and-doc-sync

Objective: fix the documentation drift against the shipped russh/guest-relay code and produce a verified Linux AppImage build.
Branch: `feat/linux-appimage-doc-sync`. Delivery strategy: `ask-on-risk` (personal tool, work-unit commits, no push). Test runners: `cargo test` (both manifests), `npm run build`, `npm run lint`, `npm run tauri build -- --bundles appimage`.
Forecast: ~450 authored changed lines (doc drift spans 10 files; exceeded the ~400 planning heuristic because every EN/ES doc pair carried the same stale Windows/Linux claims).

## Specs

- **S1** User request, verbatim: "Ok, corrige el problema del desfase documental, completa la compilación en Appimage para Linux"
- **S2** Top-level documentation matches the code at `ce41fea`: Windows uses the app-held russh transport over named pipes (`socketkeeper-ssh`), not MSYS ControlMaster; reusable secrets, secret-approval gate, `command_log`, guest relay, `SOCKETKEEPER_CLIENT`/`SOCKETKEEPER_RELAY_DIR`/`SOCKETKEEPER_DATA_DIR`, askpass `0700`, and the real copyable commands are described accurately. Local port forwarding is not implemented. No doc claims Linux is unverified once the AppImage is built.
- **S3** Linux AppImage builds on Fedora 45 x86_64 and the resulting AppImage launches; both Rust suites, `npm run build` and `npm run lint` are green on Linux; Linux window decorations and platform shortcut hints are correct.
- **S4** Fix the `stub_ssh` test-only root cause: capture `argv="$*"` before shifting so `probe_master_session` succeeds, restoring the 10 failing unix bridge tests without weakening production checks.

## Tasks

- T1 (S4) — inline — ✅ `src-tauri/src/bridge.rs`: `argv="$*"` captured before the `shift` loop in the shared stub and the three test-local stubs. RED: 10 failures with `Bridge("the server did not answer in time")`; GREEN: 103 lib + 8 watcher + 19 ssh client tests.
- T2 (S3) — inline — ✅ Linux platform/config fixes (`platform.ts`, `main.tsx`, `WindowControls.tsx`, `styles.css`, `lib.rs`, `tauri.conf.json`, `mock.ts`) and AppImage build + startup smoke test on Fedora 45 x86_64.
- T3 (S2) — inline — ✅ reconciled `AGENTS.md`, `README.md`, `README.es.md`, `PRODUCT.md`, `DESIGN.md`, `docs/ARCHITECTURE-AND-OPERATIONS{,.es}.md`, `docs/RUNBOOK{,.es}.md` with the observed Linux output.
- T4 (S1-S4) — inline — ✅ final verification: both suites, `cargo fmt --check`, `oxlint`, `vite build`, AppImage artifact SHA-256; work-unit commits on the feature branch.

## Log

- **L1** User request, verbatim: "Ok, corrige el problema del desfase documental, completa la compilación en Appimage para Linux"
- **L2** Environment: Fedora 45 x86_64, rustc 1.98.1, node 26.13.0, webkit2gtk-4.1 2.54.5, gtk+-3.0 3.24.52, libsoup-3.0 3.8.2; network available; no `appimagetool`/`mksquashfs` on PATH (Tauri downloaded `linuxdeploy`). `npm ci` succeeded.
- **L3** Baseline `cargo test --manifest-path src-tauri/Cargo.toml` on Linux: 93 passed, 10 failed, all in `bridge::tests` with `Bridge("the server did not answer in time")`. Root cause: four test stub scripts checked `$*` for `PreferredAuthentications=none` after the `while` loop had shifted every argument away; the L15 probe-specific stub captured `argv="$*"` first. Production `probe_master_session` was correct; the test stubs were defective. First fix (shared stub only) reduced failures from 10 to 5; capturing argv in all remaining stubs reached GREEN.
- **L4** Read-only explorer handoff mapped all stale doc claims and Linux/AppImage risks (macOS-only titlebar hints, icon list, libfuse2 runtime caveat, GTK decorations, command_log omissions, EN/ES doc pairs).
- **L5** Linux AppImage built with `npm run tauri build -- --bundles appimage`: `src-tauri/target/release/bundle/appimage/Socketkeeper_0.1.0_amd64.AppImage` (102.81 MiB, SHA-256 `51d1174784fdc3f4bd9ad3376a2a18d27ca9632e336ebac8321caec4685e6375`). Startup smoke test on DISPLAY=:0: process stayed alive 8 s with no error output; `libfuse.so.2` present. No Linux release asset or distro packaging published (publishing remains a human decision).
- **L6** Final checks: `cargo fmt --check` clean; app suites 103 lib + 8 watcher + 19 ssh client green; MCP 38 green; `npm run lint` and `npm run build` clean.
