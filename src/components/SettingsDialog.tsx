import { useEffect, useRef, useState } from "react";
import { copyText, errorText } from "../lib/api";
import { downloadRecoveryKit } from "../lib/recovery";
import type { AutoLockMinutes, ThemePreference, VaultStatus } from "../lib/types";
import { Icon } from "./Icon";

interface SettingsDialogProps {
  status: VaultStatus;
  theme: ThemePreference;
  autoLockMinutes: AutoLockMinutes;
  onThemeChange: (theme: ThemePreference) => void;
  onAutoLockChange: (minutes: AutoLockMinutes) => void;
  onChangePassword: (currentPassword: string, newPassword: string) => Promise<void>;
  onRegenerateRecoveryKey: (currentPassword: string) => Promise<string>;
  onClose: () => void;
}

export function SettingsDialog({
  status,
  theme,
  autoLockMinutes,
  onThemeChange,
  onAutoLockChange,
  onChangePassword,
  onRegenerateRecoveryKey,
  onClose,
}: SettingsDialogProps) {
  const [recoveryPass, setRecoveryPass] = useState("");
  const [generatedKey, setGeneratedKey] = useState<string | null>(null);
  const [copiedRec, setCopiedRec] = useState(false);
  const [copyRecError, setCopyRecError] = useState<string | null>(null);
  const [recoveryBusy, setRecoveryBusy] = useState(false);
  const [recoveryError, setRecoveryError] = useState<string | null>(null);
  const copyTimerRef = useRef<number | null>(null);

  useEffect(() => {
    return () => {
      if (copyTimerRef.current !== null) {
        window.clearTimeout(copyTimerRef.current);
      }
    };
  }, []);

  const [currPass, setCurrPass] = useState("");
  const [nextPass, setNextPass] = useState("");
  const [confirmPass, setConfirmPass] = useState("");
  const [passBusy, setPassBusy] = useState(false);
  const [passError, setPassError] = useState<string | null>(null);
  const [passSuccess, setPassSuccess] = useState(false);

  const busy = recoveryBusy || passBusy;

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onClose();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onClose]);

  async function handleGenerateRecovery(e: React.FormEvent) {
    e.preventDefault();
    if (!recoveryPass || recoveryBusy) return;
    setRecoveryBusy(true);
    setRecoveryError(null);
    try {
      const key = await onRegenerateRecoveryKey(recoveryPass);
      setGeneratedKey(key);
      setRecoveryPass("");
    } catch (err) {
      setRecoveryError(errorText(err));
    } finally {
      setRecoveryBusy(false);
    }
  }

  async function handleChangePassword(e: React.FormEvent) {
    e.preventDefault();
    if (!currPass || nextPass.length < 8 || nextPass !== confirmPass || passBusy) return;
    setPassBusy(true);
    setPassError(null);
    setPassSuccess(false);
    try {
      await onChangePassword(currPass, nextPass);
      setCurrPass("");
      setNextPass("");
      setConfirmPass("");
      setPassSuccess(true);
    } catch (err) {
      setPassError(errorText(err));
    } finally {
      setPassBusy(false);
    }
  }

  const canChangePass =
    currPass.length > 0 && nextPass.length >= 8 && nextPass === confirmPass && !passBusy;

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onClose();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="settings-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <div className="dialog-head">
          <div>
            <h2 id="settings-dialog-title">Ajustes de bóveda e interfaz</h2>
            <p className="sub">
              Configura el tema visual, el bloqueo automático por inactividad y los respaldos de
              acceso de tu bóveda local.
            </p>
          </div>
          <button
            type="button"
            className="icon-btn"
            aria-label="Cerrar ajustes"
            onClick={onClose}
            disabled={busy}
          >
            <Icon name="close" size={16} />
          </button>
        </div>

        <div className="settings-group">
          <div className="settings-group-head">
            <h3>Apariencia</h3>
          </div>
          <div className="segmented" role="group" aria-label="Tema de interfaz">
            <button
              type="button"
              aria-pressed={theme === "system"}
              onClick={() => onThemeChange("system")}
            >
              <Icon name="monitor" size={14} />
              Sistema
            </button>
            <button
              type="button"
              aria-pressed={theme === "light"}
              onClick={() => onThemeChange("light")}
            >
              <Icon name="sun" size={14} />
              Claro
            </button>
            <button
              type="button"
              aria-pressed={theme === "dark"}
              onClick={() => onThemeChange("dark")}
            >
              <Icon name="moon" size={14} />
              Oscuro
            </button>
          </div>
        </div>

        <div className="settings-group">
          <div className="settings-group-head">
            <h3>Auto-bloqueo por inactividad</h3>
          </div>
          <div className="segmented" role="group" aria-label="Tiempo de auto-bloqueo">
            {([5, 15, 30, 0] as AutoLockMinutes[]).map((minutes) => (
              <button
                key={minutes}
                type="button"
                aria-pressed={autoLockMinutes === minutes}
                onClick={() => onAutoLockChange(minutes)}
              >
                {minutes === 0 ? "Nunca" : `${minutes} min`}
              </button>
            ))}
          </div>
        </div>

        <div className="settings-group">
          <div className="settings-group-head">
            <h3>Clave de recuperación</h3>
            {status.hasRecoveryKey ? (
              <span className="status-ok">Configurada</span>
            ) : (
              <span className="status-warn">Sin configurar</span>
            )}
          </div>

          {generatedKey ? (
            <div className="recovery-box">
              <div className="recovery-code">{generatedKey}</div>
              <div className="recovery-actions">
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={async () => {
                    if (await copyText(generatedKey)) {
                      setCopiedRec(true);
                      setCopyRecError(null);
                      if (copyTimerRef.current !== null) {
                        window.clearTimeout(copyTimerRef.current);
                      }
                      copyTimerRef.current = window.setTimeout(() => {
                        setCopiedRec(false);
                        copyTimerRef.current = null;
                      }, 1800);
                    } else {
                      setCopyRecError(
                        "No se pudo copiar al portapapeles. Selecciónala manualmente o descarga el kit.",
                      );
                    }
                  }}
                >
                  <Icon name={copiedRec ? "check" : "copy"} size={14} />
                  {copiedRec ? "Copiada" : "Copiar clave"}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => downloadRecoveryKit(generatedKey)}
                >
                  <Icon name="download" size={14} />
                  Descargar kit (.txt)
                </button>
              </div>
              {copyRecError && (
                <div className="alert" role="alert" style={{ marginTop: 10, marginBottom: 0 }}>
                  <span>{copyRecError}</span>
                </div>
              )}
              <p className="hint" style={{ marginTop: 8, marginBottom: 0 }}>
                Guarda esta clave ahora. La clave anterior (si existía) dejó de ser válida.
              </p>
            </div>
          ) : (
            <form onSubmit={handleGenerateRecovery}>
              {recoveryError && (
                <div className="alert" role="alert">
                  <span>{recoveryError}</span>
                </div>
              )}
              <div className="field">
                <label htmlFor="s-rec-pass">Contraseña maestra actual</label>
                <div className="row">
                  <input
                    id="s-rec-pass"
                    className="input"
                    type="password"
                    autoComplete="current-password"
                    value={recoveryPass}
                    onChange={(e) => setRecoveryPass(e.target.value)}
                    placeholder="Confirma tu contraseña"
                    style={{ flex: 2 }}
                  />
                  <button
                    type="submit"
                    className="btn btn-secondary"
                    disabled={!recoveryPass || recoveryBusy}
                    style={{ flex: 1 }}
                  >
                    {recoveryBusy ? <Icon name="loader" /> : <Icon name="refresh" size={14} />}
                    {status.hasRecoveryKey ? "Rotar clave" : "Generar clave"}
                  </button>
                </div>
                <span className="hint">
                  Permite restablecer el acceso a la bóveda si olvidas la contraseña maestra.
                </span>
              </div>
            </form>
          )}
        </div>

        <div className="settings-group">
          <div className="settings-group-head">
            <h3>Cambiar contraseña maestra</h3>
          </div>
          <form onSubmit={handleChangePassword}>
            {passError && (
              <div className="alert" role="alert">
                <span>{passError}</span>
              </div>
            )}
            {passSuccess && (
              <div className="status-ok" style={{ marginBottom: 12 }}>
                <Icon name="check" size={13} />
                Contraseña maestra actualizada
              </div>
            )}
            <div className="field">
              <label htmlFor="s-curr-pass">Contraseña actual</label>
              <input
                id="s-curr-pass"
                className="input"
                type="password"
                autoComplete="current-password"
                value={currPass}
                onChange={(e) => setCurrPass(e.target.value)}
              />
            </div>
            <div className="row">
              <div className="field">
                <label htmlFor="s-next-pass">Nueva contraseña</label>
                <input
                  id="s-next-pass"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={nextPass}
                  onChange={(e) => setNextPass(e.target.value)}
                  placeholder="Mínimo 8 caracteres"
                />
              </div>
              <div className="field">
                <label htmlFor="s-conf-pass">Repetir nueva</label>
                <input
                  id="s-conf-pass"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={confirmPass}
                  onChange={(e) => setConfirmPass(e.target.value)}
                />
              </div>
            </div>
            <div style={{ display: "flex", justifyContent: "flex-end" }}>
              <button type="submit" className="btn btn-primary" disabled={!canChangePass}>
                {passBusy && <Icon name="loader" />}
                {passBusy ? "Actualizando…" : "Actualizar contraseña"}
              </button>
            </div>
          </form>
        </div>

        <div className="dialog-foot">
          <button type="button" className="btn btn-secondary" onClick={onClose} disabled={busy}>
            Cerrar
          </button>
        </div>
      </div>
    </div>
  );
}
