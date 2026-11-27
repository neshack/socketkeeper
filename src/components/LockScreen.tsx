import { useState } from "react";
import { copyText } from "../lib/api";
import { downloadRecoveryKit } from "../lib/recovery";
import type { ThemePreference } from "../lib/types";
import { Icon } from "./Icon";
import { LockChamber } from "./LockChamber";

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
}

const themeLabels: Record<ThemePreference, string> = {
  system: "Sistema",
  light: "Claro",
  dark: "Oscuro",
};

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
}: LockScreenProps) {
  const [password, setPassword] = useState("");
  const [confirm, setConfirm] = useState("");
  const [recoveryMode, setRecoveryMode] = useState(false);
  const [recoveryInput, setRecoveryInput] = useState("");
  const [newPassword, setNewPassword] = useState("");
  const [confirmNewPassword, setConfirmNewPassword] = useState("");
  const [copiedRecovery, setCopiedRecovery] = useState(false);
  const [savedChecked, setSavedChecked] = useState(false);

  const themeIcon = theme === "dark" ? "moon" : theme === "light" ? "sun" : "monitor";

  if (pendingRecoveryKey) {
    return (
      <div className="lock-shell">
        <div className="drag-strip" data-tauri-drag-region>
          <button
            type="button"
            className="icon-btn"
            onClick={onCycleTheme}
            title={`Tema: ${themeLabels[theme]}`}
          >
            <Icon name={themeIcon} size={14} />
            <span>{themeLabels[theme]}</span>
          </button>
        </div>
        <div className="lock">
          <div className="lock-card">
            <div className="drawing">
              <LockChamber phase="open" compact />
            </div>

            <h1>Guarda tu clave de recuperación</h1>
            <p className="sub">
              Esta clave te permite restablecer la contraseña maestra si alguna vez la olvidas. Se
              muestra una sola vez al crear la bóveda.
            </p>

            <div className="recovery-box">
              <div className="recovery-code">{pendingRecoveryKey}</div>
              <div className="recovery-actions">
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={async () => {
                    if (await copyText(pendingRecoveryKey)) {
                      setCopiedRecovery(true);
                      window.setTimeout(() => setCopiedRecovery(false), 1800);
                    }
                  }}
                >
                  <Icon name={copiedRecovery ? "check" : "copy"} size={14} />
                  {copiedRecovery ? "Copiada" : "Copiar clave"}
                </button>
                <button
                  type="button"
                  className="btn btn-secondary"
                  onClick={() => downloadRecoveryKit(pendingRecoveryKey)}
                >
                  <Icon name="download" size={14} />
                  Descargar kit (.txt)
                </button>
              </div>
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
              Entrar a Socketkeeper
            </button>
          </div>
        </div>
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
      <div className="lock-shell">
        <div className="drag-strip" data-tauri-drag-region>
          <button
            type="button"
            className="icon-btn"
            onClick={onCycleTheme}
            title={`Tema: ${themeLabels[theme]}`}
          >
            <Icon name={themeIcon} size={14} />
            <span>{themeLabels[theme]}</span>
          </button>
        </div>
        <div className="lock">
          <div className="lock-card">
            <div className="drawing">
              <LockChamber phase="opening" compact />
            </div>

            <h1>Recuperar acceso a la bóveda</h1>
            <p className="sub">
              Ingresa tu clave de recuperación (<span className="mono">SK-…</span>) y define una
              nueva contraseña maestra. Tus perfiles y llaves permanecerán intactos.
            </p>

            <form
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
                {busy && <Icon name="loader" />}
                {busy ? "Restableciendo…" : "Restablecer contraseña y abrir"}
              </button>
            </form>

            <div className="lock-links">
              <button
                type="button"
                className="link"
                onClick={() => setRecoveryMode(false)}
                disabled={busy}
              >
                Volver al desbloqueo
              </button>
            </div>
            <div className="lock-meta">{vaultPath}</div>
          </div>
        </div>
      </div>
    );
  }

  const mismatch = absent && confirm.length > 0 && password !== confirm;
  const longEnough = absent ? password.length >= 8 : password.length > 0;
  const canSubmit = longEnough && !mismatch && !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSubmit) return;
    if (absent) onCreate(password);
    else onUnlock(password);
  }

  return (
    <div className="lock-shell">
      <div className="drag-strip" data-tauri-drag-region>
        <button
          type="button"
          className="icon-btn"
          onClick={onCycleTheme}
          title={`Tema: ${themeLabels[theme]}`}
        >
          <Icon name={themeIcon} size={14} />
          <span>{themeLabels[theme]}</span>
        </button>
      </div>
      <div className="lock">
        <div className="lock-card">
          <div className="drawing">
            <LockChamber phase="closed" compact />
          </div>

          <h1>{absent ? "Crear la bóveda" : "Desbloquear la bóveda"}</h1>
          <p className="sub">
            {absent
              ? "Perfiles, llaves y contraseñas se cifran localmente con una clave derivada de esta contraseña. Al crearla recibirás una clave de recuperación."
              : "Tu contraseña maestra descifra la bóveda local. Ningún secreto sale de este equipo."}
          </p>

          <form onSubmit={submit}>
            {error && (
              <div className="alert" role="alert">
                <span>{error}</span>
              </div>
            )}

            <div className="field">
              <label htmlFor="master">
                {absent ? "Contraseña maestra" : "Contraseña"}
              </label>
              <input
                id="master"
                className="input"
                type="password"
                autoFocus
                autoComplete={absent ? "new-password" : "current-password"}
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                placeholder={absent ? "Mínimo 8 caracteres" : ""}
              />
            </div>

            {absent && (
              <div className="field">
                <label htmlFor="confirm">Repetir contraseña</label>
                <input
                  id="confirm"
                  className="input"
                  type="password"
                  autoComplete="new-password"
                  value={confirm}
                  onChange={(e) => setConfirm(e.target.value)}
                />
                <span className="hint">
                  {mismatch ? "Las dos entradas no coinciden." : "Ambas entradas deben coincidir."}
                </span>
              </div>
            )}

            <button className="btn btn-primary btn-block" type="submit" disabled={!canSubmit}>
              {busy && <Icon name="loader" />}
              {busy ? "Procesando…" : absent ? "Crear bóveda" : "Desbloquear"}
            </button>
          </form>

          {!absent && (
            <div className="lock-links">
              {hasRecoveryKey ? (
                <button
                  type="button"
                  className="link"
                  onClick={() => setRecoveryMode(true)}
                  disabled={busy}
                >
                  ¿Olvidaste tu contraseña? Recuperar acceso
                </button>
              ) : (
                <span className="hint">
                  Bóveda heredada sin clave de recuperación. Desbloquea y genérala en Ajustes.
                </span>
              )}
            </div>
          )}

          <div className="lock-meta">{vaultPath}</div>
        </div>
      </div>
    </div>
  );
}
