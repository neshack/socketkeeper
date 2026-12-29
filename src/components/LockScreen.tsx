import { useEffect, useRef, useState } from "react";
import { copyText } from "../lib/api";
import { downloadRecoveryKit } from "../lib/recovery";
import type { ThemePreference } from "../lib/types";
import { Icon } from "./Icon";

interface LockScreenProps {
  absent: boolean;
  hasRecoveryKey: boolean;
  pendingRecoveryKey: string | null;
  busy: boolean;
  error: string | null;
  vaultPath: string;
  theme: ThemePreference;
  onCycleTheme: () => void;
  onCreate: (password: string) => void;
  onConfirmRecoverySaved: () => void;
  onUnlock: (password: string) => void;
  onRecover: (recoveryKey: string, newPassword: string) => void;
  onClearError?: () => void;
}

const themeLabels: Record<ThemePreference, string> = {
  system: "Sistema",
  light: "Claro",
  dark: "Oscuro",
};

function SealedVaultEmblem({ tone = "sealed" }: { tone?: "sealed" | "open" | "recover" }) {
  const ringColor =
    tone === "open" ? "var(--channel)" : tone === "recover" ? "var(--telemetry)" : "var(--warn)";
  const coreColor = tone === "recover" ? "var(--telemetry)" : "var(--channel)";

  return (
    <div className="vault-emblem" data-tone={tone}>
      <svg
        viewBox="0 0 120 120"
        className="vault-emblem-svg"
        role="img"
        aria-label={
          tone === "open"
            ? "Cámara criptográfica creada"
            : tone === "recover"
              ? "Cámara criptográfica en recuperación"
              : "Cámara criptográfica sellada"
        }
      >
        <circle cx="60" cy="60" r="52" fill="var(--chamber-node)" stroke="var(--rule)" strokeWidth="1" />
        <circle
          cx="60"
          cy="60"
          r="44"
          fill="none"
          stroke={ringColor}
          strokeOpacity="0.7"
          strokeWidth="1.5"
          strokeDasharray="18 10"
          className="vault-ring"
        />
        <circle
          cx="60"
          cy="60"
          r="30"
          fill="var(--chamber-track)"
          stroke={coreColor}
          strokeOpacity="0.4"
          strokeWidth="1"
          className="vault-core"
        />
        <line
          x1="34"
          y1="60"
          x2="86"
          y2="60"
          stroke={ringColor}
          strokeWidth="1.5"
          className="vault-scan"
        />
        <rect
          x="49"
          y="56"
          width="22"
          height="17"
          rx="3"
          fill="none"
          stroke={ringColor}
          strokeWidth="1.8"
        />
        <path
          d={tone === "open" ? "M53 56 V50 a7 7 0 0 1 13 -3" : "M53 56 V50 a7 7 0 0 1 14 0 V56"}
          fill="none"
          stroke={ringColor}
          strokeWidth="1.8"
          strokeLinecap="round"
        />
      </svg>
    </div>
  );
}

export function LockScreen({
  absent,
  hasRecoveryKey,
  pendingRecoveryKey,
  busy,
  error,
  vaultPath,
  theme,
  onCycleTheme,
  onCreate,
  onConfirmRecoverySaved,
  onUnlock,
  onRecover,
  onClearError,
}: LockScreenProps) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [showPassword, setShowPassword] = useState(false);
  const [recoveryMode, setRecoveryMode] = useState(false);
  const [recoveryInput, setRecoveryInput] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmNewPassword, setConfirmNewPassword] = useState("");
  const [copiedRecovery, setCopiedRecovery] = useState(false);
  const [copyError, setCopyError] = useState<string | null>(null);
  const [savedChecked, setSavedChecked] = useState(false);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const themeIcon = theme === "dark" ? "moon" : theme === "light" ? "sun" : "monitor";
  const statusLabel = pendingRecoveryKey
    ? "Clave de respaldo"
    : absent
      ? "Nueva bóveda"
      : recoveryMode
        ? "Recuperación"
        : "Bóveda sellada";
  const statusTone = pendingRecoveryKey ? "live" : recoveryMode ? "telemetry" : "warn";

  function renderHeader() {
    return (
      <header className="drag-strip" data-tauri-drag-region>
        <div className="lock-brand">
          <span className="brand-badge" data-tone={statusTone} aria-hidden="true">
            <Icon name="shieldLock" size={16} />
          </span>
          <strong>Socketkeeper</strong>
        </div>
        <div className="lock-header-tools">
          <span className="lock-status-pill" data-tone={statusTone} role="status">
            <span className="lock-status-dot" aria-hidden="true" />
            {statusLabel}
          </span>
          <button
            type="button"
            className="icon-btn"
            onClick={onCycleTheme}
            title={`Tema: ${themeLabels[theme]}`}
            aria-label={`Cambiar tema (${themeLabels[theme]})`}
          >
            <Icon name={themeIcon} size={14} />
          </button>
        </div>
      </header>
    );
  }

  if (pendingRecoveryKey) {
    return (
      <div className="lock-shell" data-mode="open">
        {renderHeader()}
        <main className="lock">
          <section className="lock-card">
            <SealedVaultEmblem tone="open" />

            <div className="lock-card-head">
              <h1>Guarda tu clave de recuperación</h1>
              <p className="sub">
                Esta clave te permite restablecer la contraseña maestra si alguna vez la olvidas. Se
                muestra una sola vez al crear la bóveda.
              </p>
            </div>

            <div className="recovery-box">
              <div className="recovery-code">{pendingRecoveryKey}</div>
              <div className="recovery-actions">
                <button
                  type="button"
                  className="btn btn-secondary btn-sm"
                  onClick={async () => {
                    if (await copyText(pendingRecoveryKey)) {
                      setCopiedRecovery(true);
                      setCopyError(null);
                      if (copyTimerRef.current !== null) {
                        window.clearTimeout(copyTimerRef.current);
                      }
                      copyTimerRef.current = window.setTimeout(() => {
                        setCopiedRecovery(false);
                        copyTimerRef.current = null;
                      }, 1800);
                    } else {
                      setCopyError(
                        "No se pudo copiar al portapapeles. Selecciónala manualmente o descarga el kit.",
                      );
                    }
                  }}
                >
                  <Icon name={copiedRecovery ? "check" : "copy"} size={14} />
                  {copiedRecovery ? "Copiada" : "Copiar clave"}
                </button>
                <button
                  type="button"
                  className="btn btn-telemetry btn-sm"
                  onClick={() => downloadRecoveryKit(pendingRecoveryKey)}
                >
                  <Icon name="download" size={14} />
                  Descargar kit (.txt)
                </button>
              </div>
              {copyError && (
                <div className="alert" role="alert" style={{ marginTop: 10, marginBottom: 0 }}>
                  <span>{copyError}</span>
                </div>
              )}
            </div>

            <label className="check-row">
              <input
                type="checkbox"
                checked={savedChecked}
                onChange={(e) => setSavedChecked(e.target.checked)}
              />
              <span>
                He guardado esta clave de recuperación en un lugar seguro fuera de esta ventana.
              </span>
            </label>

            <button
              type="button"
              className="btn btn-primary btn-block"
              disabled={!savedChecked}
              onClick={onConfirmRecoverySaved}
            >
              <Icon name="unlock" size={15} />
              Entrar a Socketkeeper
            </button>
          </section>
        </main>
      </div>
    );
  }

  if (!absent && recoveryMode) {
    const mismatch = confirmNewPassword.length > 0 && newPassword !== confirmNewPassword;
    const canRecover =
      recoveryInput.trim().length >= 16 &&
      newPassword.length >= 8 &&
      newPassword === confirmNewPassword &&
      !busy;

    return (
      <div className="lock-shell" data-mode="recover">
        {renderHeader()}
        <main className="lock">
          <section className="lock-card">
            <SealedVaultEmblem tone="recover" />

            <div className="lock-card-head">
              <h1>Recuperar acceso a la bóveda</h1>
              <p className="sub">
                Ingresa tu clave de recuperación (<span className="mono">SK-…</span>) y define una
                nueva contraseña maestra. Tus perfiles y llaves permanecerán intactos.
              </p>
            </div>

            <form
              className="lock-form"
              onSubmit={(event) => {
                event.preventDefault();
                if (canRecover) onRecover(recoveryInput.trim(), newPassword);
              }}
            >
              {error && (
                <div className="alert" role="alert">
                  <span>{error}</span>
                </div>
              )}

              <div className="field">
                <label htmlFor="rec-key">Clave de recuperación</label>
                <input
                  id="rec-key"
                  className="input mono"
                  autoFocus
                  autoComplete="off"
                  spellCheck={false}
                  value={recoveryInput}
                  onChange={(e) => setRecoveryInput(e.target.value)}
                  placeholder="SK-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX-XXXX"
                />
              </div>

              <div className="field">
                <label htmlFor="rec-new-pass">Nueva contraseña maestra</label>
                <input
                  id="rec-new-pass"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={newPassword}
                  onChange={(e) => setNewPassword(e.target.value)}
                  placeholder="Mínimo 8 caracteres"
                />
              </div>

              <div className="field">
                <label htmlFor="rec-confirm-pass">Repetir nueva contraseña</label>
                <input
                  id="rec-confirm-pass"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={confirmNewPassword}
                  onChange={(e) => setConfirmNewPassword(e.target.value)}
                />
                <span className="hint">
                  {mismatch ? "Las contraseñas no coinciden." : "Ambas entradas deben coincidir."}
                </span>
              </div>

              <button className="btn btn-primary btn-block" type="submit" disabled={!canRecover}>
                {busy ? <Icon name="loader" size={15} /> : <Icon name="unlock" size={15} />}
                {busy ? "Restableciendo…" : "Restablecer contraseña y abrir"}
              </button>
            </form>

            <div className="lock-footer">
              <button
                type="button"
                className="link link-telemetry"
                onClick={() => {
                  setRecoveryInput("");
                  setNewPassword("");
                  setConfirmNewPassword("");
                  onClearError?.();
                  setRecoveryMode(false);
                }}
                disabled={busy}
              >
                Volver al desbloqueo
              </button>
              <div className="lock-meta" title={vaultPath}>
                {vaultPath}
              </div>
            </div>
          </section>
        </main>
      </div>
    );
  }

  const mismatch = absent && confirm.length > 0 && password !== confirm;
  const confirmValid = !absent || (confirm.length > 0 && password === confirm);
  const longEnough = absent ? password.length >= 8 : password.length > 0;
  const canSubmit = longEnough && confirmValid && !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSubmit) return;
    const submitted = password;
    setPassword("");
    setConfirm("");
    if (absent) onCreate(submitted);
    else onUnlock(submitted);
  }

  return (
    <div className="lock-shell" data-mode="sealed">
      {renderHeader()}
      <main className="lock">
        <section className="lock-card">
          <SealedVaultEmblem tone="sealed" />

          <div className="lock-card-head">
            <h1>{absent ? "Crear bóveda local" : "Desbloquear bóveda"}</h1>
            <p className="sub">
              {absent
                ? "Perfiles, llaves y secretos se cifran localmente con una clave derivada de esta contraseña. Al crearla recibirás una clave de recuperación."
                : "Tu bóveda local cifra llaves SSH, perfiles y secretos en este dispositivo. Ingresa tu contraseña maestra para habilitar el gestor de puentes."}
            </p>
          </div>

          <form className="lock-form" onSubmit={submit}>
            {error && (
              <div className="alert" role="alert">
                <span>{error}</span>
              </div>
            )}

            <div className="field">
              <label htmlFor="master">Contraseña maestra</label>
              <div className="input-password-wrap">
                <input
                  id="master"
                  className="input mono"
                  type={showPassword ? "text" : "password"}
                  autoFocus
                  autoComplete={absent ? "new-password" : "current-password"}
                  value={password}
                  onChange={(e) => setPassword(e.target.value)}
                  placeholder={absent ? "Mínimo 8 caracteres" : "••••••••••••••••"}
                />
                <button
                  type="button"
                  className="input-eye-btn"
                  aria-label={showPassword ? "Ocultar contraseña maestra" : "Mostrar contraseña maestra"}
                  onClick={() => setShowPassword((prev) => !prev)}
                >
                  <Icon name={showPassword ? "eyeOff" : "eye"} size={16} />
                </button>
              </div>
            </div>

            {absent && (
              <div className="field">
                <label htmlFor="confirm">Repetir contraseña</label>
                <input
                  id="confirm"
                  className="input mono"
                  type={showPassword ? "text" : "password"}
                  autoComplete="new-password"
                  value={confirm}
                  onChange={(e) => setConfirm(e.target.value)}
                  placeholder="••••••••••••••••"
                />
                <span className="hint">
                  {mismatch ? "Las dos entradas no coinciden." : "Ambas entradas deben coincidir."}
                </span>
              </div>
            )}

            <button className="btn btn-primary btn-block" type="submit" disabled={!canSubmit}>
              {busy ? <Icon name="loader" size={15} /> : <Icon name="unlock" size={15} />}
              {busy ? "Procesando…" : absent ? "Crear bóveda" : "Desbloquear"}
            </button>
          </form>

          <div className="lock-footer">
            {!absent &&
              (hasRecoveryKey ? (
                <button
                  type="button"
                  className="link link-telemetry"
                  onClick={() => {
                    setPassword("");
                    setConfirm("");
                    onClearError?.();
                    setRecoveryMode(true);
                  }}
                  disabled={busy}
                >
                  Usar clave de recuperación
                </button>
              ) : (
                <span className="hint">
                  Bóveda heredada sin clave de recuperación. Desbloquea y genérala en Ajustes.
                </span>
              ))}

            <div className="lock-meta" title={vaultPath}>
              {vaultPath}
            </div>
          </div>
        </section>
      </main>
    </div>
  );
}
