import { useId } from "react";
import type { BridgePhase } from "../lib/types";

interface LockChamberProps {
  phase: BridgePhase;
  compact?: boolean;
}

/**
 * The signature move: a bridge drawn as a lock chamber in plan. The two mitre
 * gates are the mechanism — closed they form the V that holds the water, open
 * they fold back against the walls and the channel runs magenta.
 */
export function LockChamber({ phase, compact = false }: LockChamberProps) {
  const hatchId = useId();
  const isOpen = phase === "open";
  const isStale = phase === "stale" || phase === "failed";
  const isOpening = phase === "opening";
  const gatesOpen = isOpen || isOpening;

  const gateColor = isOpen ? "var(--channel)" : "var(--ink)";
  const gateWidth = isOpen ? 2.6 : 3.2;

  return (
    <svg
      viewBox="0 0 720 190"
      role="img"
      aria-label={`Bridge chamber: ${phase}`}
      style={compact ? { maxHeight: 148 } : undefined}
    >
      <defs>
        <pattern
          id={hatchId}
          width="7"
          height="7"
          patternUnits="userSpaceOnUse"
          patternTransform="rotate(45)"
        >
          <line x1="0" y1="0" x2="0" y2="7" stroke="var(--ink)" strokeWidth="1.3" />
        </pattern>
        <pattern id={`${hatchId}-water`} width="20" height="10" patternUnits="userSpaceOnUse">
          <path
            d="M0 7c3.4 0 3.4-3 6.8-3s3.4 3 6.8 3 3.4-3 6.4-3"
            fill="none"
            stroke="var(--channel)"
            strokeWidth="1"
            opacity="0.42"
          />
        </pattern>
      </defs>

      {/* approach channels: the surveyed water either side */}
      <line x1="0" y1="64" x2="160" y2="64" stroke="var(--rule-strong)" strokeWidth="1" />
      <line x1="0" y1="126" x2="160" y2="126" stroke="var(--rule-strong)" strokeWidth="1" />
      <line x1="560" y1="64" x2="720" y2="64" stroke="var(--rule-strong)" strokeWidth="1" />
      <line x1="560" y1="126" x2="720" y2="126" stroke="var(--rule-strong)" strokeWidth="1" />

      {/* soundings */}
      <g fill="var(--ink-3)" fontFamily="var(--mono)" fontSize="9">
        <text x="34" y="99">14</text>
        <text x="78" y="88">8</text>
        <text x="112" y="106">11</text>
        <text x="602" y="99">12</text>
        <text x="642" y="86">6</text>
        <text x="674" y="105">9</text>
      </g>

      {/* chamber */}
      <rect
        x="160"
        y="52"
        width="400"
        height="86"
        fill={isOpen ? "var(--channel-wash)" : isStale ? `url(#${hatchId})` : "transparent"}
        className="chamber-fill"
        opacity={isStale ? 0.18 : 1}
      />
      {isOpen && (
        <rect x="160" y="94" width="400" height="44" fill={`url(#${hatchId}-water)`} />
      )}

      {/* chamber walls */}
      <line x1="160" y1="52" x2="560" y2="52" stroke="var(--ink)" strokeWidth="1.6" />
      <line x1="160" y1="138" x2="560" y2="138" stroke="var(--ink)" strokeWidth="1.6" />

      {/* the gates: mitre leaves when closed, folded back when open */}
      {gatesOpen ? (
        <>
          <path
            d="M164 52 L244 57"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinecap="butt"
            opacity={isOpening ? 0.55 : 1}
          />
          <path
            d="M164 138 L244 133"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinecap="butt"
            opacity={isOpening ? 0.55 : 1}
          />
          <path
            d="M556 52 L476 57"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinecap="butt"
            opacity={isOpening ? 0.55 : 1}
          />
          <path
            d="M556 138 L476 133"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinecap="butt"
            opacity={isOpening ? 0.55 : 1}
          />
        </>
      ) : (
        <>
          <path
            d="M164 52 L246 95 L164 138"
            fill="none"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinejoin="miter"
          />
          <path
            d="M556 52 L474 95 L556 138"
            fill="none"
            stroke={gateColor}
            strokeWidth={gateWidth}
            strokeLinejoin="miter"
          />
        </>
      )}

      {/* gate machinery posts */}
      <rect x="156" y="46" width="7" height="98" fill="var(--ink-2)" />
      <rect x="557" y="46" width="7" height="98" fill="var(--ink-2)" />

      {/* the channel, drawn as the chart draws a fairway */}
      {isOpen && (
        <line
          x1="180"
          y1="95"
          x2="540"
          y2="95"
          stroke="var(--channel)"
          strokeWidth="1.2"
          strokeDasharray="7 5"
          opacity="0.75"
        />
      )}

      <g fill="var(--ink-3)" fontFamily="var(--mono)" fontSize="9.5" letterSpacing="0.04em">
        <text x="14" y="170">YOU</text>
        <text x="655" y="170">SERVER</text>
      </g>

      {/* where the socket lives */}
      <line x1="360" y1="42" x2="360" y2="30" stroke="var(--rule-strong)" strokeWidth="1" />
      <rect x="354" y="24" width="12" height="6" fill="var(--paper)" stroke="var(--rule-strong)" />
      <text
        x="360"
        y="19"
        textAnchor="middle"
        fill={isOpen ? "var(--channel-strong)" : "var(--ink-3)"}
        fontFamily="var(--mono)"
        fontSize="9.5"
      >
        control.sock
      </text>
    </svg>
  );
}
