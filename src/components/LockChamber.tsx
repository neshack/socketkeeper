import { useId } from "react";
import type { BridgePhase } from "../lib/types";

interface LockChamberProps {
  phase: BridgePhase;
  compact?: boolean;
}

const phaseDescriptions: Record<BridgePhase, string> = {
  closed: "Cámara de esclusa cerrada",
  opening: "Cámara de esclusa energizando conexión",
  open: "Cámara de esclusa abierta con flujo de energía activo",
  stale: "Cámara de esclusa desconectada",
  failed: "Cámara de esclusa con fallo",
};

/**
 * Cámara de esclusa blindada con flujo energético de alta tensión.
 * Cerrada: compuertas en V sellando el paso.
 * Abriendo: compuertas en retracción con pulso de ignición.
 * Abierta: compuertas retraídas, canal energizado y corriente direccional de TÚ a SERVIDOR.
 * Perdida/Error: conducto seccionado con trama de advertencia.
 */
export function LockChamber({ phase, compact = false }: LockChamberProps) {
  const id = useId();
  const hatchId = `${id}-hatch`;
  const glowId = `${id}-glow`;
  const coreGradId = `${id}-core-grad`;

  const isOpen = phase === "open";
  const isOpening = phase === "opening";
  const isStale = phase === "stale" || phase === "failed";
  const gatesOpen = isOpen || isOpening;

  const gateColor = isOpen ? "var(--channel)" : isOpening ? "var(--warn)" : "var(--ink)";
  const gateWidth = isOpen ? 3 : 3.4;

  return (
    <svg
      viewBox="0 0 720 200"
      role="img"
      aria-label={phaseDescriptions[phase]}
      style={compact ? { maxHeight: 152 } : undefined}
    >
      <defs>
        <pattern
          id={hatchId}
          width="8"
          height="8"
          patternUnits="userSpaceOnUse"
          patternTransform="rotate(45)"
        >
          <line x1="0" y1="0" x2="0" y2="8" stroke="var(--danger)" strokeWidth="1.4" />
        </pattern>

        <linearGradient id={coreGradId} x1="0%" y1="0%" x2="100%" y2="0%">
          <stop offset="0%" stopColor="var(--channel)" stopOpacity="0.04" />
          <stop offset="50%" stopColor="var(--channel)" stopOpacity="0.22" />
          <stop offset="100%" stopColor="var(--channel)" stopOpacity="0.04" />
        </linearGradient>

        <filter id={glowId} x="-10%" y="-80%" width="120%" height="260%">
          <feGaussianBlur stdDeviation="3.2" result="blur" />
          <feMerge>
            <feMergeNode in="blur" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>
      </defs>

      {/* Conductos de aproximación */}
      <line x1="0" y1="64" x2="156" y2="64" stroke="var(--rule-strong)" strokeWidth="1.2" />
      <line x1="0" y1="136" x2="156" y2="136" stroke="var(--rule-strong)" strokeWidth="1.2" />
      <line x1="564" y1="64" x2="720" y2="64" stroke="var(--rule-strong)" strokeWidth="1.2" />
      <line x1="564" y1="136" x2="720" y2="136" stroke="var(--rule-strong)" strokeWidth="1.2" />

      {/* Rieles guía en reposo */}
      <line
        x1="28"
        y1="100"
        x2="154"
        y2="100"
        stroke={isOpen ? "var(--channel)" : "var(--rule)"}
        strokeWidth={isOpen ? "1.6" : "1"}
        strokeDasharray={isOpen ? undefined : "4 4"}
        opacity={isOpen ? 0.55 : 0.8}
      />
      <line
        x1="566"
        y1="100"
        x2="692"
        y2="100"
        stroke={isOpen ? "var(--channel)" : "var(--rule)"}
        strokeWidth={isOpen ? "1.6" : "1"}
        strokeDasharray={isOpen ? undefined : "4 4"}
        opacity={isOpen ? 0.55 : 0.8}
      />

      {/* Marcas de calibración en cámara */}
      <g stroke="var(--rule-strong)" strokeWidth="1">
        <line x1="200" y1="52" x2="200" y2="57" />
        <line x1="280" y1="52" x2="280" y2="57" />
        <line x1="360" y1="52" x2="360" y2="59" />
        <line x1="440" y1="52" x2="440" y2="57" />
        <line x1="520" y1="52" x2="520" y2="57" />
        <line x1="200" y1="143" x2="200" y2="148" />
        <line x1="280" y1="143" x2="280" y2="148" />
        <line x1="360" y1="141" x2="360" y2="148" />
        <line x1="440" y1="143" x2="440" y2="148" />
        <line x1="520" y1="143" x2="520" y2="148" />
      </g>

      {/* Fondo de la cámara */}
      <rect
        x="158"
        y="52"
        width="404"
        height="96"
        fill={
          isOpen
            ? `url(#${coreGradId})`
            : isOpening
              ? "var(--warn-wash)"
              : isStale
                ? `url(#${hatchId})`
                : "transparent"
        }
        className="chamber-fill"
        opacity={isStale ? 0.22 : 1}
      />

      {/* Muros blindados superior e inferior */}
      <line x1="158" y1="52" x2="562" y2="52" stroke="var(--ink)" strokeWidth="2" />
      <line x1="158" y1="148" x2="562" y2="148" stroke="var(--ink)" strokeWidth="2" />

      {/* Estado abriendo: pulso de ignición */}
      {isOpening && (
        <g className="energy-ignition-sweep">
          <line
            x1="172"
            y1="100"
            x2="548"
            y2="100"
            stroke="var(--warn)"
            strokeWidth="2"
            strokeDasharray="10 8"
          />
          <circle cx="360" cy="100" r="14" fill="none" stroke="var(--warn)" strokeWidth="1.5" />
        </g>
      )}

      {/* Estado abierto: flujo energético de alta tensión */}
      {isOpen && (
        <g>
          {/* Halo de energía central */}
          <line
            x1="108"
            y1="100"
            x2="612"
            y2="100"
            stroke="var(--channel)"
            strokeWidth="5"
            opacity="0.28"
            filter={`url(#${glowId})`}
          />
          {/* Núcleo principal */}
          <line
            x1="108"
            y1="100"
            x2="612"
            y2="100"
            stroke="var(--channel)"
            strokeWidth="2.2"
            filter={`url(#${glowId})`}
          />
          {/* Corriente direccional rápida */}
          <line
            x1="122"
            y1="100"
            x2="598"
            y2="100"
            stroke="var(--channel-strong)"
            strokeWidth="3.2"
            strokeLinecap="round"
            className="energy-flow-stream"
          />
          {/* Filamento armónico superior e inferior */}
          <path
            d="M 162 100 Q 212 83 262 100 T 362 100 T 462 100 T 558 100"
            fill="none"
            stroke="var(--channel-strong)"
            strokeWidth="1.35"
            opacity="0.82"
            className="energy-arc-filament"
          />
          <path
            d="M 162 100 Q 212 117 262 100 T 362 100 T 462 100 T 558 100"
            fill="none"
            stroke="var(--channel)"
            strokeWidth="1.15"
            opacity="0.6"
            className="energy-arc-filament"
          />
          {/* Paquetes energéticos viajando hacia el servidor */}
          <g className="energy-packet" filter={`url(#${glowId})`}>
            <rect x="116" y="96.5" width="14" height="7" rx="3.5" fill="var(--channel-strong)" />
          </g>
          <g className="energy-packet delay-1" filter={`url(#${glowId})`}>
            <rect x="116" y="96.5" width="14" height="7" rx="3.5" fill="var(--channel-strong)" />
          </g>
          <g className="energy-packet delay-2" filter={`url(#${glowId})`}>
            <rect x="116" y="96.5" width="14" height="7" rx="3.5" fill="var(--channel-strong)" />
          </g>
        </g>
      )}

      {/* Estado perdido / fallo: conducto seccionado */}
      {isStale && (
        <g>
          <line
            x1="176"
            y1="100"
            x2="322"
            y2="100"
            stroke="var(--danger)"
            strokeWidth="1.6"
            strokeDasharray="6 5"
          />
          <line
            x1="398"
            y1="100"
            x2="544"
            y2="100"
            stroke="var(--danger)"
            strokeWidth="1.6"
            strokeDasharray="6 5"
          />
          <path d="M318 90 L330 110 M390 110 L402 90" stroke="var(--danger)" strokeWidth="2" />
          <text
            x="360"
            y="104"
            textAnchor="middle"
            fill="var(--danger)"
            fontFamily="var(--mono)"
            fontSize="10"
            fontWeight="600"
            letterSpacing="0.08em"
          >
            CORTE
          </text>
        </g>
      )}

      {/* Compuertas blindadas articuladas */}
      <g transform="translate(162, 52)">
        <line
          x1="0"
          y1="0"
          x2="94"
          y2="0"
          stroke={gateColor}
          strokeWidth={gateWidth}
          strokeLinecap="square"
          className="lock-gate-leaf"
          style={{ transform: gatesOpen ? "rotate(3deg)" : "rotate(30deg)" }}
        />
      </g>
      <g transform="translate(162, 148)">
        <line
          x1="0"
          y1="0"
          x2="94"
          y2="0"
          stroke={gateColor}
          strokeWidth={gateWidth}
          strokeLinecap="square"
          className="lock-gate-leaf"
          style={{ transform: gatesOpen ? "rotate(-3deg)" : "rotate(-30deg)" }}
        />
      </g>
      <g transform="translate(558, 52)">
        <line
          x1="0"
          y1="0"
          x2="-94"
          y2="0"
          stroke={gateColor}
          strokeWidth={gateWidth}
          strokeLinecap="square"
          className="lock-gate-leaf"
          style={{ transform: gatesOpen ? "rotate(-3deg)" : "rotate(-30deg)" }}
        />
      </g>
      <g transform="translate(558, 148)">
        <line
          x1="0"
          y1="0"
          x2="-94"
          y2="0"
          stroke={gateColor}
          strokeWidth={gateWidth}
          strokeLinecap="square"
          className="lock-gate-leaf"
          style={{ transform: gatesOpen ? "rotate(3deg)" : "rotate(30deg)" }}
        />
      </g>

      {/* Postes hidráulicos de compuerta */}
      <rect x="154" y="45" width="8" height="110" fill="var(--ink-2)" />
      <rect x="558" y="45" width="8" height="110" fill="var(--ink-2)" />

      {/* Nodos terminales TÚ y SERVIDOR */}
      <circle
        cx="108"
        cy="100"
        r="5.5"
        fill={isOpen ? "var(--channel)" : "var(--paper-raised)"}
        stroke={isOpen ? "var(--channel-strong)" : "var(--ink-2)"}
        strokeWidth="1.8"
        className={isOpen ? "node-beacon" : undefined}
      />
      <circle
        cx="612"
        cy="100"
        r="5.5"
        fill={isOpen ? "var(--channel)" : "var(--paper-raised)"}
        stroke={isOpen ? "var(--channel-strong)" : "var(--ink-2)"}
        strokeWidth="1.8"
        className={isOpen ? "node-beacon" : undefined}
      />

      <g fill="var(--ink-3)" fontFamily="var(--mono)" fontSize="10" letterSpacing="0.06em">
        <text x="16" y="178">
          TÚ
        </text>
        <text x="704" y="178" textAnchor="end">
          SERVIDOR
        </text>
      </g>

      {/* Toma del socket */}
      <line
        x1="360"
        y1="52"
        x2="360"
        y2="31"
        stroke={isOpen ? "var(--channel)" : "var(--rule-strong)"}
        strokeWidth={isOpen ? "1.6" : "1"}
      />
      <rect
        x="353"
        y="25"
        width="14"
        height="7"
        fill={isOpen ? "var(--channel)" : "var(--paper)"}
        stroke={isOpen ? "var(--channel-strong)" : "var(--rule-strong)"}
      />
      <text
        x="360"
        y="19"
        textAnchor="middle"
        fill={isOpen ? "var(--channel-strong)" : "var(--ink-3)"}
        fontFamily="var(--mono)"
        fontSize="10"
        fontWeight={isOpen ? "600" : "400"}
      >
        control.sock
      </text>
    </svg>
  );
}
