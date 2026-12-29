import { useEffect, useState } from "react";
import type { AuthRef, KeySummary, Profile, ProfileInput } from "../lib/types";
import { Icon } from "./Icon";

interface ProfileDialogProps {
  profile: Profile | null;
  keys: KeySummary[];
  busy: boolean;
  error: string | null;
  onCancel: () => void;
  onSave: (input: ProfileInput) => void;
}

type AuthKind = AuthRef["kind"];

export function ProfileDialog({
  profile,
  keys,
  busy,
  error,
  onCancel,
  onSave,
}: ProfileDialogProps) {
  const [label, setLabel] = useState(profile?.label ?? "");
  const [host, setHost] = useState(profile?.host ?? "");
  const [port, setPort] = useState(String(profile?.port ?? 22));
  const [user, setUser] = useState(profile?.user ?? "");
  const [kind, setKind] = useState<AuthKind>(profile?.auth.kind ?? (keys.length ? "key" : "agent"));
  const [keyId, setKeyId] = useState(
    profile?.auth.kind === "key" ? profile.auth.keyId : (keys[0]?.id ?? ""),
  );
  const [password, setPassword] = useState("");
  const [clearPassword, setClearPassword] = useState(false);

  useEffect(() => {
    function onKey(event: KeyboardEvent) {
      if (event.key === "Escape" && !busy) onCancel();
    }
    window.addEventListener("keydown", onKey);
    return () => window.removeEventListener("keydown", onKey);
  }, [busy, onCancel]);

  const portNumber = Number(port);
  const portValid = Number.isInteger(portNumber) && portNumber > 0 && portNumber < 65536;
  const needsKey = kind === "key" && keys.length === 0;
  const keepsStoredPassword = Boolean(profile?.hasPassword) && !clearPassword;
  const needsPassword = kind === "password" && !password && !keepsStoredPassword;
  const canSave =
    host.trim().length > 0 &&
    user.trim().length > 0 &&
    portValid &&
    !needsKey &&
    !needsPassword &&
    !(kind === "key" && !keyId) &&
    !busy;

  function submit(event: React.FormEvent) {
    event.preventDefault();
    if (!canSave) return;
    const auth: AuthRef =
      kind === "key"
        ? { kind: "key", keyId }
        : kind === "password"
          ? { kind: "password" }
          : { kind: "agent" };
    onSave({
      id: profile?.id,
      label: label.trim(),
      host: host.trim(),
      port: portNumber,
      user: user.trim(),
      auth,
      // Un campo vacío significa "conservar la contraseña actual en la bóveda".
      password: password || null,
      clearPassword: kind === "agent" ? false : clearPassword,
    });
  }

  return (
    <div
      className="overlay"
      role="presentation"
      onMouseDown={(event) => {
        if (!busy && event.target === event.currentTarget) onCancel();
      }}
    >
      <div
        className="dialog"
        role="dialog"
        aria-modal="true"
        aria-labelledby="profile-dialog-title"
        onMouseDown={(e) => e.stopPropagation()}
      >
        <h2 id="profile-dialog-title">{profile ? "Editar perfil" : "Nuevo perfil"}</h2>
        <p className="sub">
          Un perfil representa un servidor al que ya tienes acceso. La bóveda resguarda las
          credenciales; el agente nunca recibe copia alguna.
        </p>

        {error && (
          <div className="alert" role="alert">
            <span>{error}</span>
          </div>
        )}

        <form onSubmit={submit}>
          <div className="field">
            <label htmlFor="p-label">Etiqueta</label>
            <input
              id="p-label"
              className="input"
              value={label}
              onChange={(e) => setLabel(e.target.value)}
              placeholder="Servidor staging"
            />
          </div>

          <div className="row">
            <div className="field" style={{ flex: 2 }}>
              <label htmlFor="p-host">Host, IP o subdominio</label>
              <input
                id="p-host"
                className="input mono"
                value={host}
                onChange={(e) => setHost(e.target.value)}
                placeholder="servidor.ejemplo.mx"
                autoCapitalize="none"
                spellCheck={false}
              />
            </div>
            <div className="field" style={{ flex: 1 }}>
              <label htmlFor="p-port">Puerto</label>
              <input
                id="p-port"
                className="input mono"
                value={port}
                onChange={(e) => setPort(e.target.value.replace(/[^0-9]/g, ""))}
                inputMode="numeric"
              />
            </div>
          </div>

          <div className="field">
            <label htmlFor="p-user">Usuario</label>
            <input
              id="p-user"
              className="input mono"
              value={user}
              onChange={(e) => setUser(e.target.value)}
              placeholder="operador"
              autoCapitalize="none"
              spellCheck={false}
            />
          </div>

          <div className="field">
            <label>Autenticación</label>
            <div className="segmented">
              <button
                type="button"
                aria-pressed={kind === "key"}
                onClick={() => setKind("key")}
              >
                Llave
              </button>
              <button
                type="button"
                aria-pressed={kind === "password"}
                onClick={() => setKind("password")}
              >
                Contraseña
              </button>
              <button
                type="button"
                aria-pressed={kind === "agent"}
                onClick={() => setKind("agent")}
              >
                Agente SSH
              </button>
            </div>
          </div>

          {kind === "key" && (
            <div className="field">
              <label htmlFor="p-key">Llave almacenada</label>
              {keys.length === 0 ? (
                <span className="hint">
                  Aún no hay llaves en la bóveda. Importa primero un archivo .ppk o OpenSSH.
                </span>
              ) : (
                <select
                  id="p-key"
                  className="input"
                  value={keyId}
                  onChange={(e) => setKeyId(e.target.value)}
                >
                  {keys.map((key) => (
                    <option key={key.id} value={key.id}>
                      {key.label} · {key.algorithm}
                    </option>
                  ))}
                </select>
              )}
            </div>
          )}

          {kind !== "agent" && (
            <div className="field">
              <label htmlFor="p-password">
                {kind === "password" ? "Contraseña" : "Contraseña del usuario (opcional)"}
              </label>
              <input
                id="p-password"
                className="input"
                type="password"
                value={password}
                onChange={(e) => setPassword(e.target.value)}
                disabled={clearPassword}
                autoComplete="new-password"
                placeholder={
                  profile?.hasPassword && !clearPassword
                    ? "Déjalo vacío para conservar la guardada"
                    : ""
                }
              />
              <span className="hint">
                {kind === "password"
                  ? "Se guarda cifrada en la bóveda y se pasa a ssh mediante un helper temporal que se elimina tras la conexión."
                  : "Se usa solo si el servidor pide contraseña además de la llave. Permanece cifrada y nunca llega al agente."}
              </span>
              {profile?.hasPassword && (
                <span className="hint">
                  {clearPassword ? (
                    <>
                      La contraseña guardada se eliminará al guardar.{" "}
                      <button
                        type="button"
                        className="link"
                        onClick={() => {
                          setClearPassword(false);
                          setPassword("");
                        }}
                      >
                        Conservarla
                      </button>
                    </>
                  ) : (
                    <>
                      Hay una contraseña guardada.{" "}
                      <button
                        type="button"
                        className="link"
                        onClick={() => {
                          setClearPassword(true);
                          setPassword("");
                        }}
                      >
                        Quitarla
                      </button>
                    </>
                  )}
                </span>
              )}
            </div>
          )}

          <div className="dialog-foot">
            <button type="button" className="btn btn-secondary" onClick={onCancel} disabled={busy}>
              Cancelar
            </button>
            <button type="submit" className="btn btn-primary" disabled={!canSave}>
              {busy && <Icon name="loader" />}
              {busy ? "Guardando…" : profile ? "Guardar cambios" : "Agregar perfil"}
            </button>
          </div>
        </form>
      </div>
    </div>
  );
}
