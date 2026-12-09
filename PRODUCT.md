# Product

<!-- impeccable:product-schema 1 -->

## Platform

web

## Stack

Tauri v2 (Rust backend) with a React + TypeScript frontend rendered in the system webview. Chosen by the user over Electron and over a Rust-less Tauri variant.

## Users

A single technical operator: a developer or systems architect who already administers remote servers over SSH and now needs AI agents to inspect those servers safely. The immediate user is the human who owns the credentials. The indirect user is the agent that consumes a socket and never authenticates on its own.

## Product Purpose

Socketkeeper turns one authenticated SSH session into a narrow, explicitly named, instantly revocable socket that an agent can use without ever touching a password, a private key, or a passphrase. Success is: the operator connects once, grants a bridge, hands the agent one line, and can drop that bridge with a single action that provably closes the door.

## Positioning

The credential never leaves the human's side. The app holds the vault, establishes the OpenSSH ControlMaster, and exports only a socket path. Revocation is destroying the socket, not rotating a secret. Neighbouring approaches either hand a secret to the agent (shared key files, dotenv) or route every command through a proxy that must be trusted for every action.

## Operating Context

macOS and Windows desktop, long working sessions, the operator alternating between a terminal, an AI agent session, and this app. The servers are real staging or production machines, frequently on a non-standard SSH port, frequently protected by PuTTY-era `.ppk` keys with passphrases, a format OpenSSH cannot read. Institutional networks often expose the same host as a subdomain, a public IP, and an internal address that only resolves from inside.

## Capabilities and Constraints

Confirmed:

- Import `.ppk` (PuTTY v2 and v3), OpenSSH, and PEM keys; convert to OpenSSH without external binaries.
- Encrypted local vault for profiles, keys, and passphrases; unlock with a master password.
- Profiles carry host, port, user, auth method, and key reference.
- Bridges are OpenSSH ControlMaster sockets with explicit lifecycle: open, inspect, close.
- Local port forwards for exploring a web application through an already-authenticated session.
- The agent receives a copyable, self-contained command and never receives a secret.
- A stdio MCP server lets an agent list and use the bridges already open, without ever reading the vault or opening a bridge of its own.

Constraints:

- macOS and Windows x64 are supported. On Windows the bridge transport requires the MSYS OpenSSH from Git for Windows, because native Win32 OpenSSH has no ControlMaster; Linux is designed for but unverified.
- Transport depends on the system `ssh` (OpenSSH). ControlMaster is an OpenSSH feature; the app does not reimplement SSH.
- The app does not proxy or inspect agent commands. It grants transport and says so plainly.

Open decisions:

- Whether audit logging can ever exceed bridge lifecycle, given commands are not proxied.
- Whether Linux ships with a verified package.

## Brand Commitments

Name: Socketkeeper. Voice: precise, calm, technical, never alarmist. No mascots, no gamification, no security theatre.

## Evidence on Hand

None. Greenfield build. No screenshots, testimonials, customers, or benchmarks exist, and none may be invented.

## Product Principles

1. The secret stays with the human; the agent gets a door, never a key.
2. Every granted capability is named, visible, and revocable in one action.
3. Precision over reassurance: show the real socket path, the real process, the real state.
4. The app must be boringly reliable at the one thing it does, and must never imply a security guarantee it does not enforce.
5. Do not hide the mechanism. The operator should understand what the socket is after one session.

## Accessibility & Inclusion

WCAG 2.2 AA for the interface. Focus visibility, 4.5:1 body contrast, full keyboard operation, and reduced-motion respect are mandatory.
