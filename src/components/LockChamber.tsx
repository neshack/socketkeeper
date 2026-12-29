import { useId } from "react";
import type { BridgePhase } from "../lib/types";

interface LockChamberProps {
  phase: BridgePhase;
  host?: string;
  port?: number;
  compact?: boolean;
}

const phaseDescriptions: Record<BridgePhase, string> = {
  closed: "Cámara de esclusa cerrada",
  opening: "Cámara de esclusa energizando conexión",
  open: "Cámara de esclusa abierta con flujo de paquetes activo entre TÚ y SERVIDOR",
  stale: "Cámara de esclusa desconectada",
  failed: "Cámara de esclusa con fallo",
};

const phaseBadgeText: Record<BridgePhase, string> = {
  closed: "CÁMARA SELLADA",
  opening: "ENERGIZANDO",
  open: "PUERTA ACTIVA",
  stale: "CONEXIÓN PERDIDA",
  failed: "ENLACE FALLIDO",
};

function truncateHost(host: string, max = 21): string {
  return host.length > max ? `${host.slice(0, max - 1)}…` : host;
}

/**
 * Cámara de esclusa cifrada estilo Cyber-Ops (Opción 1).
 * - Cerrada: compuertas cerradas en centro, conducto inerte.
 * - Abriendo: barrido de inducción en ámbar y compuertas en apertura.
 * - Abierta: compuertas abiertas con pulso armónico y paquetes menta/cian viajando
 *   de TÚ (bóveda local, sin llaves expuestas) hacia SERVIDOR.
 * - Perdida/Error: conducto seccionado en carmesí con alerta de corte.
 */
export function LockChamber({
  phase,
  host = "servidor.remoto",
  port = 22,
  compact = false,
}: LockChamberProps) {
  const id = useId();
  const conduitGradId = `${id}-conduit-grad`;
  const glowId = `${id}-glow`;
  const hatchId = `${id}-hatch`;

  const isOpen = phase === "open";
  const isOpening = phase === "opening";
  const isBroken = phase === "stale" || phase === "failed";

  const accentStroke = isOpen
    ? "var(--channel)"
    : isOpening
      ? "var(--warn)"
      : isBroken
        ? "var(--danger)"
        : "var(--rule-strong)";

  const badgeFill = isOpen
    ? "var(--channel-wash)"
    : isOpening
      ? "var(--warn-wash)"
      : isBroken
        ? "var(--danger-wash)"
        : "var(--paper-sunk)";

  const badgeTextColor = isOpen
    ? "var(--channel-strong)"
    : isOpening
      ? "var(--warn)"
      : isBroken
        ? "var(--danger)"
        : "var(--ink-3)";

  const badgeStroke = isOpen
    ? "var(--channel-border)"
    : isOpening
      ? "var(--warn-border)"
      : isBroken
        ? "var(--danger-border)"
        : "var(--rule)";

  return (
    <svg
      viewBox="0 0 680 144"
      role="img"
      aria-label={phaseDescriptions[phase]}
      className="cyber-chamber-svg"
      style={compact ? { maxHeight: 132 } : undefined}
    >
      <defs>
        <linearGradient
          id={conduitGradId}
          gradientUnits="userSpaceOnUse"
          x1="176"
          y1="73"
          x2="504"
          y2="73"
        >
          <stop offset="0%" stopColor="var(--channel)" stopOpacity="0.35" />
          <stop offset="50%" stopColor="var(--telemetry)" stopOpacity="0.95" />
          <stop offset="100%" stopColor="var(--channel)" stopOpacity="0.35" />
        </linearGradient>

        <filter id={glowId} x="-15%" y="-60%" width="130%" height="220%">
          <feGaussianBlur stdDeviation="2.8" result="blur" />
          <feMerge>
            <feMergeNode in="blur" />
            <feMergeNode in="SourceGraphic" />
          </feMerge>
        </filter>

        <pattern
          id={hatchId}
          width="8"
          height="8"
          patternUnits="userSpaceOnUse"
          patternTransform="rotate(45)"
        >
          <line x1="0" y1="0" x2="0" y2="8" stroke="var(--danger)" strokeWidth="1.2" />
        </pattern>
      </defs>

      {/* Conducto central blindado */}
      <rect
        x="166"
        y="52"
        width="348"
        height="42"
        rx="8"
        fill={isBroken ? `url(#${hatchId})` : "var(--chamber-track)"}
        fillOpacity={isBroken ? 0.14 : 1}
        stroke={isOpen ? "var(--channel-border)" : isBroken ? "var(--danger-border)" : "var(--rule)"}
        strokeWidth="1.1"
      />

      {/* Marcas de calibración técnicas */}
      <g stroke="var(--rule)" strokeWidth="1" opacity="0.7">
        <line x1="210" y1="52" x2="210" y2="57" />
        <line x1="275" y1="52" x2="275" y2="57" />
        <line x1="340" y1="52" x2="340" y2="58" />
        <line x1="405" y1="52" x2="405" y2="57" />
        <line x1="470" y1="52" x2="470" y2="57" />
        <line x1="210" y1="89" x2="210" y2="94" />
        <line x1="275" y1="89" x2="275" y2="94" />
        <line x1="340" y1="88" x2="340" y2="94" />
        <line x1="405" y1="89" x2="405" y2="94" />
        <line x1="470" y1="89" x2="470" y2="94" />
      </g>

      {/* Estado cerrado: línea inactiva y sello central */}
      {phase === "closed" && (
        <g>
          <line
            x1="178"
            y1="73"
            x2="502"
            y2="73"
            stroke="var(--rule-strong)"
            strokeWidth="1.3"
            strokeDasharray="4 6"
            opacity="0.55"
          />
          <g stroke="var(--ink-3)" strokeWidth="2" strokeLinecap="round" strokeLinejoin="round">
            <path d="M324 58 L336 73 L324 88" fill="none" />
            <path d="M356 58 L344 73 L356 88" fill="none" />
          </g>
        </g>
      )}

      {/* Estado abriendo: pulso de ignición en ámbar */}
      {isOpening && (
        <g className="energy-ignition-sweep">
          <line
            x1="178"
            y1="73"
            x2="502"
            y2="73"
            stroke="var(--warn)"
            strokeWidth="2"
            strokeDasharray="8 6"
            className="cyber-dash"
          />
          <path
            d="M276 58 L286 73 L276 88"
            fill="none"
            stroke="var(--warn)"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
          <path
            d="M404 58 L394 73 L404 88"
            fill="none"
            stroke="var(--warn)"
            strokeWidth="2"
            strokeLinecap="round"
            strokeLinejoin="round"
          />
        </g>
      )}

      {/* Estado abierto: conducto energizado, compuertas abiertas y paquetes en tránsito */}
      {isOpen && (
        <g>
          <line
            x1="176"
            y1="73"
            x2="504"
            y2="73"
            stroke={`url(#${conduitGradId})`}
            strokeWidth="4.5"
            opacity="0.22"
            filter={`url(#${glowId})`}
          />
          <line
            x1="176"
            y1="73"
            x2="504"
            y2="73"
            stroke={`url(#${conduitGradId})`}
            strokeWidth="2"
            strokeDasharray="6 6"
            className="cyber-dash"
          />
          <g className="cyber-gate-pulse">
            <path
              d="M244 56 L255 73 L244 90"
              fill="none"
              stroke="var(--channel)"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
            <path
              d="M436 56 L425 73 L436 90"
              fill="none"
              stroke="var(--channel)"
              strokeWidth="2.1"
              strokeLinecap="round"
              strokeLinejoin="round"
            />
          </g>
          <g>
            <rect
              x="178"
              y="68"
              width="16"
              height="10"
              rx="5"
              fill="var(--channel)"
              className="cyber-packet packet-1"
            />
            <rect
              x="178"
              y="69"
              width="12"
              height="8"
              rx="4"
              fill="var(--telemetry)"
              className="cyber-packet packet-2"
            />
            <rect
              x="178"
              y="68"
              width="16"
              height="10"
              rx="5"
              fill="var(--channel)"
              className="cyber-packet packet-3"
            />
          </g>
        </g>
      )}

      {/* Estado perdido o fallido: conducto seccionado */}
      {isBroken && (
        <g>
          <line
            x1="178"
            y1="73"
            x2="306"
            y2="73"
            stroke="var(--danger)"
            strokeWidth="1.6"
            strokeDasharray="5 5"
          />
          <line
            x1="374"
            y1="73"
            x2="502"
            y2="73"
            stroke="var(--danger)"
            strokeWidth="1.6"
            strokeDasharray="5 5"
          />
          <path
            d="M302 64 L312 82 M368 82 L378 64"
            stroke="var(--danger)"
            strokeWidth="2"
            strokeLinecap="round"
          />
          <text
            x="340"
            y="77"
            textAnchor="middle"
            fill="var(--danger)"
            fontFamily="var(--mono)"
            fontSize="10.5"
            fontWeight="600"
            letterSpacing="0.08em"
          >
            CORTE
          </text>
        </g>
      )}

      {/* Etiqueta flotante de estado de esclusa */}
      <rect
        x="274"
        y="22"
        width="132"
        height="22"
        rx="11"
        fill={badgeFill}
        stroke={badgeStroke}
        strokeWidth="1"
      />
      <text
        x="340"
        y="36.5"
        textAnchor="middle"
        fill={badgeTextColor}
        fontFamily="var(--mono)"
        fontSize="10"
        fontWeight="600"
        letterSpacing="0.07em"
      >
        {phaseBadgeText[phase]}
      </text>

      {/* Nodo TÚ (bóveda local) */}
      <g transform="translate(8, 30)">
        <rect
          x="0"
          y="0"
          width="150"
          height="86"
          rx="10"
          fill="var(--chamber-node)"
          stroke={isOpen ? "var(--channel)" : accentStroke}
          strokeWidth={isOpen ? "1.5" : "1.2"}
        />
        <text
          x="75"
          y="31"
          textAnchor="middle"
          fill={isOpen ? "var(--channel-strong)" : "var(--ink)"}
          fontFamily="var(--sans)"
          fontSize="14"
          fontWeight="700"
          letterSpacing="0.04em"
        >
          TÚ
        </text>
        <text
          x="75"
          y="50"
          textAnchor="middle"
          fill="var(--ink)"
          fontFamily="var(--sans)"
          fontSize="11.5"
          fontWeight="600"
        >
          Bóveda local
        </text>
        <text
          x="75"
          y="69"
          textAnchor="middle"
          fill="var(--ink-3)"
          fontFamily="var(--mono)"
          fontSize="9.8"
        >
          Sin llaves expuestas
        </text>
      </g>

      {/* Nodo SERVIDOR */}
      <g transform="translate(522, 30)">
        <rect
          x="0"
          y="0"
          width="150"
          height="86"
          rx="10"
          fill="var(--chamber-node)"
          stroke={isOpen ? "var(--telemetry)" : isBroken ? "var(--danger)" : "var(--rule-strong)"}
          strokeWidth={isOpen ? "1.5" : "1.2"}
        />
        <text
          x="75"
          y="31"
          textAnchor="middle"
          fill={isOpen ? "var(--telemetry)" : isBroken ? "var(--danger)" : "var(--ink)"}
          fontFamily="var(--sans)"
          fontSize="14"
          fontWeight="700"
          letterSpacing="0.04em"
        >
          SERVIDOR
        </text>
        <text
          x="75"
          y="50"
          textAnchor="middle"
          fill="var(--ink)"
          fontFamily="var(--mono)"
          fontSize="10.2"
        >
          {truncateHost(host)}
        </text>
        <text
          x="75"
          y="69"
          textAnchor="middle"
          fill="var(--ink-3)"
          fontFamily="var(--mono)"
          fontSize="10"
        >
          Puerto :{port}
        </text>
      </g>
    </svg>
  );
}
