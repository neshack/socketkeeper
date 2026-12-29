import { useEffect, useRef, useState } from "react";
import { api } from "../lib/api";
import type {
  SecretRequest,
  SecretRequestAction,
  SecretSource,
  SecretSummary,
} from "../lib/types";
import { Icon } from "./Icon";

interface SecretPromptDialogProps {
  request: SecretRequest;
  busy: boolean;
  error: string | null;
  onAnswer: (action: SecretRequestAction, source: SecretSource, value?: string) => void;
  onExpire: () => void;
}

/**
 * El origen de un "Denegar" es indiferente para el backend: solo lo usa para
 * validar que un "Permitir" tipado lleve valor. Denegar nunca manda valor.
 */
const DENY_SOURCE: SecretSource = "profile-password";

function secondsLeft(expiresAt: number): number {
  return Math.max(0, Math.ceil((expiresAt - Date.now()) / 1000));
}

export function SecretPromptDialog({
  request,
  busy,
  error,
  onAnswer,
  onExpire,
}: SecretPromptDialogProps) {
  const [source, setSource] = useState<SecretSource>("profile-password");
  const [value, setValue] = useState("");
  const [remaining, setRemaining] = useState(() => secondsLeft(request.expiresAt));
  // null = la lista no está disponible (bóveda bloqueada): la opción se oculta.
  const [storedSecrets, setStoredSecrets] = useState<SecretSummary[] | null>(null);
  const [secretId, setSecretId] = useState("");
  const dialogRef = useRef<HTMLDivElement | null>(null);
  const typedRef = useRef<HTMLInputElement | null>(null);
  const storedRef = useRef<HTMLSelectElement | null>(null);

  // Los secretos se piden al abrir el diálogo. Si la bóveda está bloqueada la
  // llamada falla y el diálogo conserva sus dos orígenes de siempre.
  useEffect(() => {
    let cancelled = false;
    api
      .listSecrets()
      .then((list) => {
        if (cancelled) return;
        setStoredSecrets(list);
        setSecretId((current) => current || list[0]?.id || "");
      })
      .catch(() => {
        if (!cancelled) setStoredSecrets(null);
      });
    return () => {
      cancelled = true;
    };
  }, []);

  // Devuelve el foco a donde estaba cuando el diálogo se va.
  useEffect(() => {
    const previous = document.activeElement;
    dialogRef.current?.focus();
    return () => {
      if (previous instanceof HTMLElement) previous.focus();
    };
  }, []);

  // La cuenta atrás se apaga sola: al llegar a cero la app retira la solicitud.
  useEffect(() => {
    let expired = false;
    const tick = () => {
      const next = secondsLeft(request.expiresAt);
      setRemaining(next);
      if (next === 0 && !expired) {
        expired = true;
        onExpire();
      }
    };
    tick();
    const timer = window.setInterval(tick, 1000);
    return () => window.clearInterval(timer);
  }, [request.expiresAt, onExpire]);

  useEffect(() => {
    if (source === "typed") typedRef.current?.focus();
    if (source === "stored-secret") storedRef.current?.focus();
  }, [source]);

  function deny() {
    if (busy) return;
    onAnswer("deny", DENY_SOURCE);
  }

  // Escape deniega, igual que en los demás diálogos. Se escucha en window para
  // que funcione aunque el foco se haya perdido dentro del modal.
  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape") {
        event.preventDefault();
        if (!busy) onAnswer("deny", DENY_SOURCE);
      }
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onAnswer]);

  const canApprove =
    !busy &&
    (source === "profile-password" ||
      (source === "typed" ? value.length > 0 : secretId.length > 0));

  function approve(event: React.FormEvent) {
    event.preventDefault();
    if (!canApprove) return;
    if (source === "typed") onAnswer("approve", "typed", value);
    else if (source === "stored-secret") onAnswer("approve", "stored-secret", secretId);
    else onAnswer("approve", "profile-password");
  }

  // Trampa de foco: Tab y Shift+Tab se quedan dentro del modal.
  function trapFocus(event: React.KeyboardEvent<HTMLDivElement>) {
    if (event.key !== "Tab") return;
    const root = dialogRef.current;
    if (!root) return;
    const focusable = Array.from(
      root.querySelectorAll<HTMLElement>(
        'button:not([disabled]), input:not([disabled]), select:not([disabled]), textarea:not([disabled]), [href], [tabindex]:not([tabindex="-1"])',
      ),
    );
    if (focusable.length === 0) {
      event.preventDefault();
      return;
    }
    const first = focusable[0];
    const last = focusable[focusable.length - 1];
    const active = document.activeElement;
    if (event.shiftKey && (active === root || active === first)) {
      event.preventDefault();
      last.focus();
    } else if (!event.shiftKey && active === last) {
      event.preventDefault();
      first.focus();
    }
  }

  return (
    <div className="overlay secret-overlay" role="presentation" onMouseDown={deny}>
      <div
        className="dialog secret-dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="secret-dialog-title"
        aria-describedby="secret-dialog-sub"
        tabIndex={-1}
        ref={dialogRef}
        onMouseDown={(event) => event.stopPropagation()}
        onKeyDown={trapFocus}
      >
        <div className="dialog-head">
          <div>
            <h2 id="secret-dialog-title">Solicitud de secreto</h2>
            <p className="sub" id="secret-dialog-sub">
              <strong>{request.label}</strong> pidió una contraseña dentro de una sesión del agente.
              La sesión quedó en pausa hasta que respondas.
            </p>
          </div>
          <span
            className="secret-countdown"
            role="timer"
            aria-live="off"
            data-urgent={remaining <= 10 ? "true" : "false"}
          >
            {remaining} s
          </span>
        </div>

        <form onSubmit={approve}>
          <div className="secret-block">
            <span className="secret-eyebrow">Prompt detectado</span>
            <div className="secret-prompt selectable">
              {request.prompt.trim() || "El servidor pidió una contraseña."}
            </div>
          </div>

          <div className="secret-block">
            <span className="secret-eyebrow">Salida reciente del comando</span>
            {request.preview.trim() ? (
              <pre className="secret-preview">{request.preview}</pre>
            ) : (
              <p className="secret-preview secret-preview-empty">Sin salida reciente.</p>
            )}
          </div>

          <div className="field">
            <label>Origen del secreto</label>
            <div className="segmented" role="group" aria-label="Origen del secreto">
              <button
                type="button"
                aria-pressed={source === "profile-password"}
                onClick={() => {
                  setSource("profile-password");
                  setValue("");
                }}
                disabled={busy}
              >
                <Icon name="key" size={13} />
                Contraseña del perfil (bóveda)
              </button>
              <button
                type="button"
                aria-pressed={source === "typed"}
                onClick={() => setSource("typed")}
                disabled={busy}
              >
                <Icon name="terminal" size={13} />
                Valor de un solo uso
              </button>
              {storedSecrets !== null && storedSecrets.length > 0 && (
                <button
                  type="button"
                  aria-pressed={source === "stored-secret"}
                  onClick={() => {
                    setSource("stored-secret");
                    setValue("");
                  }}
                  disabled={busy}
                >
                  <Icon name="shield" size={13} />
                  Secreto guardado (bóveda)
                </button>
              )}
            </div>
          </div>

          {source === "stored-secret" && (
            <div className="field">
              <label htmlFor="secret-stored">Secreto guardado</label>
              <select
                id="secret-stored"
                ref={storedRef}
                className="input"
                value={secretId}
                onChange={(event) => setSecretId(event.target.value)}
                disabled={busy}
              >
                {storedSecrets?.map((secret) => (
                  <option key={secret.id} value={secret.id}>
                    {secret.label}
                  </option>
                ))}
              </select>
              <span className="hint">
                El valor se lee de la bóveda y se escribe en la sesión; nunca se muestra aquí.
              </span>
            </div>
          )}

          {source === "typed" && (
            <div className="field">
              <label htmlFor="secret-typed">Valor de un solo uso</label>
              <input
                id="secret-typed"
                ref={typedRef}
                className="input"
                type="password"
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                value={value}
                onChange={(event) => setValue(event.target.value)}
                maxLength={1024}
                placeholder="Escríbelo aquí: no se muestra ni se guarda"
              />
              <span className="hint">
                Se escribe una vez en la sesión SSH y desaparece al cerrar esta ventana.
              </span>
            </div>
          )}

          <p className="secret-assurance">
            <Icon name="shield" size={14} />
            <span>
              El agente nunca verá el secreto: la app lo escribe directamente en el canal SSH,
              fuera del socket y fuera de cualquier registro.
            </span>
          </p>

          {error && (
            <div className="alert" role="alert">
              <span>{error}</span>
            </div>
          )}

          <div className="dialog-foot">
            <button type="button" className="btn btn-secondary" onClick={deny} disabled={busy}>
              Denegar
            </button>
            <button type="submit" className="btn btn-primary" disabled={!canApprove}>
              {busy && <Icon name="loader" />}
              {busy ? "Enviando…" : "Permitir"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
