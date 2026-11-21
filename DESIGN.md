# Design — Socketkeeper

<!-- impeccable:design-schema 1 -->

## World

A nautical chart of a lock canal. The app is a working instrument drawn to chart
convention: paper ground, ink hairlines, soundings in the approach waters, and
magenta reserved for the navigable channel. A bridge is not a tunnel; it is a
chamber with two gates, a level, and a state you can read at a glance.

The world lends four things only: type, palette, density, and one signature move.
Navigation and controls stay standard.

## Direction contract

**THESIS.** A bridge is a lock chamber, not a tunnel. The screen refuses the
near-black terminal costume every security tool wears, and the chart-paper
editorial costume too.

**OWN-WORLD.** Cool chart paper; ink hairlines at two weights; magenta for the
live channel; hatching for unknown state. One grotesque for language, one mono
for measurement. No gradients, no glow, no glass.

**STORY.** The operator sees which gates are open, what would close them, and
what the agent was handed. They open one bridge, copy one line, and know that
closing it is revocation.

**FIRST VIEWPORT.** A 304px profile rail; the selected profile as a plan-drawn
lock chamber spanning the main column; state and socket path beneath it; two
panels below: Agent access (the command) and Details.

**FORM.** Position 3 of seven grounded directions; `seed:393e95fc38d4134d`.

**FINISH.** Unreviewed and undocumented is unfinished; this build ends with the
finish review, the verdict, DESIGN.md, and every shipping raster carrying its
provenance.

## Color

| Token | Value | Role |
| --- | --- | --- |
| `--paper` | `#eff1ec` | Ground. Cool chart paper, not cream. |
| `--paper-raised` | `#f8f9f5` | Title bar, dialogs, selection. |
| `--paper-sunk` | `#e6e8e0` | Code blocks, pressed controls. |
| `--ink` | `#141817` | Primary text, primary button, gates. |
| `--ink-2` | `#4a5450` | Secondary text, gate machinery. |
| `--ink-3` | `#6c766f` | Tertiary text, soundings. ≥4.5:1 on paper. |
| `--rule` | `#d5dad2` | Hairline dividers. |
| `--rule-strong` | `#a8b1a9` | Input borders, section rules. |
| `--channel` | `#c4125b` | The live channel. Charts use magenta for the fairway, never for chrome. |
| `--channel-strong` | `#9c0d48` | Magenta text on paper. 5.3:1. |
| `--channel-wash` | `#f7e2eb` | Selected text, filled chamber. |
| `--shoal` | `#155f6e` | Reserved for forwarded surfaces (not used in v1). |
| `--danger` | `#96231a` | Failure text and its marker. |
| `--warn` | `#7d5409` | Degraded state. |

Magenta is semantic. It never becomes a focus ring, a button, or a decorative
accent. If magenta appears, the channel is open.

## Typography

- **Language:** Archivo Variable, 400/500/600. Grotesque with tight apertures;
  chosen for a technical, drafted character that is not the interface default.
- **Measurement:** JetBrains Mono Variable, 400/500. Used only for data: hosts,
  ports, socket paths, fingerprints, commands. Its `0/O` and `1/l/I`
  disambiguation is a functional requirement for fingerprints.
- **Scale:** 27/19/15/13.5/12.5/11.5. Body 15px at 1.5. No uppercase tracking,
  no eyebrow labels above headings.
- Tabular numerals on every measurement.

## Space and shape

- 4px base; rail 304px; title bar 46px.
- Panels separated by a 1px `--rule-strong` rule, not by cards.
- Radius 3px on controls, 4px on dialogs. Near-square, like drawn frames.
- One shadow in the whole app: the dialog, offset and blurred.

## Motion

One authored moment: the chamber fill. `260ms cubic-bezier(0.16, 1, 0.3, 1)` on
fill and opacity when a bridge opens or closes. The dialog enters with a 180ms
rise. Everything else changes on `transition-colors 140ms` or instantly.
`prefers-reduced-motion` collapses all of it.

## Components

- **Primary button:** ink fill, paper text. One per screen state.
- **Secondary button:** transparent, `--rule-strong` border.
- **Quiet button:** text only, paper-sunk on hover.
- **Inputs:** paper-raised, strong hairline, ink focus halo (neutral, not magenta).
- **Segmented control:** three-way auth selector, ink fill for the active segment.
- **Code block:** sunken panel, horizontal scroll for commands, wrapping for prose.
- **Lock chamber:** the signature move. Closed = two mitre gates forming a V with
  open water between. Open = leaves folded against the walls, chamber flooded
  magenta, dashed fairway down the middle. Stale = the chamber hatched, the way a
  chart marks unsurveyed water.

## States

`closed`, `opening`, `open`, `stale`, `failed`, plus vault `absent`, `locked`,
`unlocked`. Every state has a word, not only a colour. The rail repeats the state
as a dot: filled magenta for open, hollow for closed, hatched for stale.

## Refused

Gradient text; glass and blur as decoration; coloured left borders; card grids of
icon + heading + text; the hero-metric template; eyebrow labels; section numbers;
emoji as icons; near-black with a neon accent; cream with a high-contrast serif
and a terracotta accent; monospace as a costume for "technical" instead of for
measurement.
