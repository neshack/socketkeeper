/**
 * Traduce los mensajes de error emitidos por Rust/IPC a español técnico y claro,
 * conservando intacto cualquier detalle operativo (como salidas de ssh).
 */
export function translateError(raw: string): string {
  const exact: Record<string, string> = {
    "the vault is locked": "La bóveda está bloqueada.",
    "a vault already exists at this location": "Ya existe una bóveda en esta ubicación.",
    "no vault found": "No se encontró ninguna bóveda local.",
    "wrong master password or damaged vault":
      "Contraseña maestra incorrecta o bóveda dañada.",
    "invalid recovery key or recovery is not configured":
      "Clave de recuperación inválida o recuperación no configurada en esta bóveda.",
    "that key format is not supported yet":
      "Ese formato de llave aún no es compatible (usa .ppk o OpenSSH).",
    "profile not found": "No se encontró el perfil.",
    "key not found": "No se encontró la llave en la bóveda.",
    "the master password needs at least 8 characters":
      "La contraseña maestra necesita al menos 8 caracteres.",
    "host and user are required": "El host y el usuario son obligatorios.",
    "port must be between 1 and 65535": "El puerto debe estar entre 1 y 65535.",
    "the host contains characters that are not valid in a hostname":
      "El host contiene caracteres que no son válidos para un nombre de host.",
    "the user contains characters that are not valid in a user name":
      "El usuario contiene caracteres que no son válidos.",
    "this profile needs a password to connect":
      "Este perfil necesita una contraseña para conectarse.",
    "the file is too large to be a key":
      "El archivo es demasiado grande para ser una llave privada.",
    "the key file is not text": "El archivo de llave no contiene texto válido.",
    "a profile still uses this key; change it first":
      "Un perfil todavía usa esta llave; cámbiala primero en el perfil.",
    "this PuTTY key is encrypted and needs its passphrase":
      "Esta llave PuTTY está cifrada y necesita su passphrase.",
    "this OpenSSH key is encrypted and needs its passphrase":
      "Esta llave OpenSSH está cifrada y necesita su passphrase.",
    "the file does not look like a private key":
      "El archivo no parece una llave privada SSH válida.",
    "stored vault data is corrupted":
      "Los datos guardados en la bóveda están dañados.",
    "the bridge runtime is unavailable":
      "El runtime del puente no está disponible.",
    "agent authentication is not supported on this transport; use a stored key or password for this profile":
      "La autenticación por agente SSH no está disponible en este transporte; usa una llave o contraseña guardada para este perfil.",
    "vault lock poisoned":
      "El estado interno de la bóveda quedó bloqueado.",
    "encryption failed":
      "Error de cifrado en la bóveda.",
    "bad nonce length":
      "Longitud de nonce inválida.",
    "this profile's key is missing from the vault":
      "Falta la llave de este perfil en la bóveda.",
    "this profile's password is missing from the vault":
      "Falta la contraseña de este perfil en la bóveda.",
    "the server did not answer in time":
      "El servidor no respondió a tiempo al establecer el puente.",
    "the master is not answering": "El proceso maestro dejó de responder.",
    "bridge state is unavailable": "El estado del puente no está disponible.",
    "this system's socket path limit is too small for a bridge":
      "La ruta del socket excede el límite permitido por el sistema.",
    "this profile has no stored password to use; type one instead":
      "Este perfil no tiene contraseña guardada; escribe una para este envío.",
    "a value is required to approve": "Escribe el valor antes de permitir el envío.",
    "the secret request expired": "La solicitud del secreto expiró antes de que respondieras.",
    "the secret request is no longer pending": "La solicitud del secreto ya no está pendiente.",
    "the secret label is required": "La etiqueta del secreto es obligatoria.",
    "the secret value is required": "El valor del secreto es obligatorio.",
    "the secret is no longer stored": "El secreto ya no está guardado.",
    "file error: the command log could not be read":
      "No se pudo leer el registro de actividad.",
    "file error: the command log could not be cleared":
      "No se pudo limpiar el registro de actividad.",
    "file error: the activity report could not be written":
      "No se pudo escribir el reporte de actividad.",
  };

  const trimmed = raw.trim();
  const direct = exact[trimmed];
  if (direct) return direct;

  if (trimmed.startsWith("that key could not be read: ")) {
    const rest = trimmed.slice("that key could not be read: ".length);
    const mappedRest = exact[rest];
    if (mappedRest) return `No se pudo leer esa llave: ${mappedRest}`;
    return `No se pudo leer esa llave: ${rest}`;
  }
  if (trimmed.startsWith("bridge failed: ")) {
    const rest = trimmed.slice("bridge failed: ".length);
    const mappedRest = exact[rest];
    if (mappedRest) return `Error en el puente: ${mappedRest}`;
    if (rest.startsWith("could not start ssh: ")) {
      return `No se pudo iniciar ssh: ${rest.slice("could not start ssh: ".length)}`;
    }
    return `Error en el puente: ${rest}`;
  }
  if (trimmed.startsWith("vault error: ")) {
    const rest = trimmed.slice("vault error: ".length);
    return exact[rest] ?? `Error de bóveda: ${rest}`;
  }
  if (trimmed.startsWith("file error: ")) {
    return `Error de archivo: ${trimmed.slice("file error: ".length)}`;
  }
  if (trimmed.startsWith("cryptography error: ")) {
    return `Error criptográfico: ${trimmed.slice("cryptography error: ".length)}`;
  }

  return trimmed;
}
