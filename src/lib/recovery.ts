export function downloadRecoveryKit(recoveryKey: string) {
  const content = [
    "SOCKETKEEPER — KIT DE RECUPERACIÓN DE BÓVEDA",
    "============================================",
    "",
    "Guarda este archivo fuera de esta computadora (gestor de contraseñas,",
    "unidad cifrada o copia impresa segura).",
    "",
    `Clave de recuperación: ${recoveryKey}`,
    "",
    "Con esta clave puedes restablecer tu contraseña maestra sin perder tus",
    "perfiles ni tus llaves privadas almacenadas localmente.",
    "",
  ].join("\n");
  const blob = new Blob([content], { type: "text/plain;charset=utf-8" });
  const url = URL.createObjectURL(blob);
  const link = document.createElement("a");
  link.href = url;
  link.download = "socketkeeper-recuperacion.txt";
  document.body.appendChild(link);
  link.click();
  document.body.removeChild(link);
  window.setTimeout(() => URL.revokeObjectURL(url), 10_000);
}
