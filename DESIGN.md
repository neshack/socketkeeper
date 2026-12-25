# Design — Socketkeeper

<!-- impeccable:design-schema 1 -->

## World

An instrument-grade lock chamber and high-voltage channel controller. Built in
two calibrated surfaces — **Carta clara** (cool chart paper, ink hairlines) and
**Sala de máquinas oscura** (industrial obsidian graphite, crisp metal hairlines)
— with magenta/crimson reserved exclusively for the live energized channel.
A bridge is not a passive tunnel; it is an armored chamber with mitre gates,
measurable state, and an unmistakable energized conduit when open.

## Direction contract

**THESIS.** A bridge is an armored lock chamber. Closing it is an immediate
physical cutoff; opening it energizes a directional conduit between operator
(`TÚ`) and remote server (`SERVIDOR`).

**OWN-WORLD.** Dual calibrated themes (`Sistema / Claro / Oscuro`) with WCAG AA
contrast (≥ 4.5:1 across all body, muted, and placeholder copy); hairlines at
two weights; magenta (`--channel`) reserved strictly for live channels; diagonal
hazard hatching for lost/failed state. One grotesque (`Archivo Variable`) for
language, one mono (`JetBrains Mono Variable`) for measurement.

**STORY.** The operator unlocks the local vault (with offline recovery key
support), sees which chambers are live, opens a bridge with kinetic gate
retraction and live conduit flow, copies the agent command or inspects MCP
wiring in one click, and can revoke one or all bridges immediately.

**FIRST VIEWPORT.** A collapsible profile rail (`304px` expanded / `64px`
compact, `⌘B`/`Ctrl+B`) with quick search (`⌘K`/`Ctrl+K`) and collapsible `Perfiles` and
`Llaves` sections; the selected profile rendered as a high-voltage plan-drawn
lock chamber; live status, uptime, and socket path beneath it; and collapsible
panels below (`Acceso para agentes`, `Detalles técnicos`, `Integración MCP`,
`Zona de peligro`).

**FORM.** Position 3 of seven grounded directions; `seed:393e95fc38d4134d`,
extended for dual light/dark operation and kinetic energy telemetry.

**LANGUAGE.** 100% Spanish UI copy across every view, dialog, state, and
translated backend error.

## Color

### Light (`[data-theme="light"]`)
| Token | Value | Role |
| --- | --- | --- |
| `--paper` | `#eff1ec` | Ground. Cool chart paper. |
| `--paper-raised` | `#f8f9f5` | Title bar, dialogs, selection. |
| `--paper-sunk` | `#e4e7de` | Code blocks, pressed controls. |
| `--ink` | `#141817` | Primary text, primary button, gates. |
| `--ink-2` | `#414b47` | Secondary text, gate machinery. |
| `--ink-3` | `#5d6761` | Tertiary text, soundings. ≥4.7:1 on paper. |
| `--rule` | `#d5dad2` | Hairline dividers. |
| `--rule-strong` | `#a0aba2` | Input borders, section rules. |
| `--channel` | `#c4125b` | Live energized channel. |
| `--channel-strong` | `#9c0d48` | Magenta text on light paper. ≥5.3:1. |
| `--channel-wash` | `#f7e2eb` | Selected text, energized chamber wash. |
| `--danger` | `#96231a` | Failure text, kill switch hover. |
| `--warn` | `#7d5409` | Degraded / stale state. |

### Dark (`[data-theme="dark"]`)
| Token | Value | Role |
| --- | --- | --- |
| `--paper` | `#101312` | Ground. Industrial obsidian graphite. |
| `--paper-raised` | `#161a19` | Title bar, dialogs, selection. |
| `--paper-sunk` | `#0b0d0c` | Code blocks, sunken wells. |
| `--ink` | `#eef1ed` | Primary text, primary button, gates. |
| `--ink-2` | `#b3bcb7` | Secondary text, gate machinery. |
| `--ink-3` | `#8a958f` | Tertiary text, soundings. ≥5.0:1 on ground. |
| `--rule` | `#252b29` | Hairline dividers. |
| `--rule-strong` | `#39423e` | Input borders, section rules. |
| `--channel` | `#f02e7a` | High-voltage live channel conduit. |
| `--channel-strong` | `#ff699f` | Live channel text on dark surface. ≥6.0:1. |
| `--channel-wash` | `rgba(240, 46, 122, 0.14)` | Energized chamber core wash. |
| `--danger` | `#ff7a70` | Failure text and severance markers. |
| `--warn` | `#f0b24b` | Degraded / stale state. |

Magenta is strictly semantic: it never becomes a focus ring or decorative chrome.

## Typography

- **Language:** Archivo Variable, 400/500/600.
- **Measurement:** JetBrains Mono Variable, 400/500 (`tabular-nums`). Used for
  hosts, ports, socket paths, fingerprints, recovery keys, and commands.

## Motion

- **LockChamber ignition & flow:** Armored gates retract on open (`280ms
  cubic-bezier(0.16, 1, 0.3, 1)`). In `opening`, an induction sweep pulses
  across the chamber. In `open`, directional current dashes, harmonic arc
  filaments, and energy packets travel continuously from `TÚ` to `SERVIDOR`.
- **Collapsible sections & rail:** Smooth grid-row and width transitions
  (`200ms cubic-bezier(0.16, 1, 0.3, 1)`).
- **`prefers-reduced-motion`:** Collapses all animations and transitions while
  preserving clear static state geometry.

## Refused

Gradient text; glass/blur decoration; eyebrow kickers above headings; section
numbers; emoji icons; centered hero metric templates; monospace as decoration
instead of measurement.
