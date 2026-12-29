# Design — Socketkeeper

<!-- impeccable:design-schema 1 -->

## World

**Socketkeeper Cyber-Ops** — an instrument-grade cryptographic lock chamber with
stratified technical glassmorphism. Built primarily for **Cámara de Cristal
Cyber-Ops** (deep obsidian canvas `#080e17` with subtle `28px` micro-grid and
frosted translucent glass panels) alongside a calibrated **Cristal Técnico Claro**
light surface, using strict semantic neon accents: Cryptographic Mint (`#6effc3`)
for live open channels and authorized primary actions, Telemetry Cyan (`#7bd0ff`)
for socket paths, MCP wiring, and activity telemetry, Sealed Amber (`#fbbb55`) for
locked vault state and protected secrets, and Revocation Crimson (`#93000a` /
`#ffb4ab`) strictly for immediate revocation and destructive actions.

## Direction contract

**THESIS.** A bridge is an armored cryptographic lock chamber. Closing it is an
immediate physical cutoff; opening it energizes a directional conduit between
operator (`TÚ · Bóveda local · Sin llaves expuestas`) and remote server
(`SERVIDOR`).

**OWN-WORLD.** Dual calibrated themes (`Oscuro` default / `Claro` / `Sistema`)
with WCAG AA contrast (≥ 4.5:1 across all readable copy); frosted glass panels
with `backdrop-filter: blur(14px)` and luminous 1px borders; semantic color
coding paired with explicit Spanish state labels. One grotesque (`Archivo
Variable`) for interface language, one mono (`JetBrains Mono Variable`,
`tabular-nums`) for measurement, sockets, commands, and fingerprints.

**STORY.** The operator unlocks the sealed local vault (with offline recovery
key support), sees live and closed chambers in the collapsible left rail, opens
a bridge with animated gate opening and flowing packet telemetry, copies the
agent command or socket path in one click, inspects secret-free live activity in
the collapsible right dock, and revokes one or all bridges immediately.

**FIRST VIEWPORT.** A `48px` translucent titlebar with shield-lock mark,
sidebar toggle (`⌘B`), `Revocar todos (N)`, `Actividad` dock toggle, theme
switcher, `Ajustes`, and `Bloquear` (`⌘L`); a 3-column spatial layout with a
collapsible left rail (`264px` expanded / `64px` compact) holding `Perfiles`,
`Llaves`, and `Secretos`, a centerpiece animated glass LockChamber and stacked
collapsible accordions (`Acceso para agentes`, `Detalles técnicos`,
`Integración MCP`, `Zona de peligro`), and a collapsible docked right `Actividad`
panel (`280px` on desktop, slide-over drawer below `1060px`).

**LANGUAGE.** 100% Spanish UI copy across every view, dialog, state, and
translated backend error.

## Color

### Dark — Cámara de Cristal Cyber-Ops (`[data-theme="dark"]`)
| Token | Value | Role |
| --- | --- | --- |
| `--paper` | `#080e17` | Ground. Deep obsidian with subtle 28px cyber-grid. |
| `--paper-raised` | `#161c25` | Dialogs, elevated containers. |
| `--glass-rail` | `rgba(22, 28, 37, 0.80)` | Translucent side rail & activity dock (`blur(14px)`). |
| `--glass-card` | `rgba(26, 32, 41, 0.74)` | Translucent chamber & accordion cards (`blur(14px)`). |
| `--paper-sunk` | `rgba(8, 14, 23, 0.90)` | Code wells, socket bar, inputs. |
| `--ink` | `#dde2f0` | Primary text. |
| `--ink-2` | `#bacbbf` | Secondary text, labels. |
| `--ink-3` | `#8c9d93` | Tertiary text, timestamps, metadata (≥ 5.0:1). |
| `--channel` | `#6effc3` | Cryptographic Mint: live channel, open gates, primary CTA. |
| `--telemetry` | `#7bd0ff` | Telemetry Cyan: socket path, MCP, key & activity accents. |
| `--warn` | `#fbbb55` | Sealed Amber: locked vault, protected secrets, warnings. |
| `--danger` | `#ffb4ab` | Revocation Crimson text on `--danger-solid` (`#93000a`). |

### Light — Cristal Técnico Claro (`[data-theme="light"]`)
| Token | Value | Role |
| --- | --- | --- |
| `--paper` | `#eef2f5` | Ground. Cool technical glass paper. |
| `--glass-card` | `rgba(255, 255, 255, 0.82)` | Translucent cards. |
| `--ink` | `#101820` | Primary text. |
| `--channel` | `#007a52` | Live channel & primary action (≥ 5.1:1). |
| `--telemetry` | `#03608a` | Socket paths & telemetry accents (≥ 6.4:1). |
| `--warn` | `#8a5600` | Sealed vault & warnings (≥ 5.6:1). |
| `--danger` | `#9e1b18` | Revocation & errors (≥ 6.8:1). |

## Typography

- **Language:** Archivo Variable, 400/500/600/700.
- **Measurement:** JetBrains Mono Variable, 400/500/600 (`tabular-nums`). Used
  for hosts, ports, socket paths, fingerprints, recovery keys, shortcuts, and
  commands.

## Motion

- **LockChamber packet & gate flow:** Scrolling dashed conduit (`1.15s` linear),
  breathing chevron gates (`2.4s`), and staggered mint/cyan energy packets
  (`2.1s` linear) traveling from `TÚ` to `SERVIDOR` only when `open`.
- **Sealed vault emblem:** Slow orbital ring (`22s`), breathing core (`2.6s`),
  and vertical scan line (`3.2s`) on `LockScreen`.
- **Collapsible panels & 3-column grid:** Smooth `220ms cubic-bezier(0.2, 0, 0, 1)`
  transitions on grid tracks and accordion rows.
- **`prefers-reduced-motion`:** Collapses all animations and transitions while
  preserving clear static state geometry.
