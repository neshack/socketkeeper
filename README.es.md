# Socketkeeper

**English:** [README.md](README.md)

[![Última versión](https://img.shields.io/github/v/release/neshack/socketkeeper?style=flat-square&label=release)](https://github.com/neshack/socketkeeper/releases/latest)
[![Licencia: MIT](https://img.shields.io/badge/license-MIT-6effc3?style=flat-square)](LICENSE)
![Plataformas](https://img.shields.io/badge/platforms-macOS%20%7C%20Windows%20%7C%20Linux-7bd0ff?style=flat-square)
![Tauri v2 + Rust](https://img.shields.io/badge/Tauri%20v2-Rust-24c8db?style=flat-square&logo=tauri&logoColor=white)

<p align="center">
  <img src="docs/screenshots/socketkeeper-dark.png" width="100%" alt="Aplicación de escritorio Socketkeeper con un puente activo y el panel de Actividad por perfil">
</p>

<p align="center"><sub>Tema oscuro. <a href="docs/screenshots/socketkeeper-light.png">Captura del tema claro</a> · <a href="#descargar">Descargar</a> · <a href="#documentación">Documentación</a></sub></p>

Una aplicación de escritorio para macOS, Windows y Linux que convierte una sesión SSH autenticada en un
socket con nombre y revocable al instante que un agente puede usar, sin que el agente tenga nunca
una contraseña, una clave privada ni una frase de paso.

## La idea

La mayoría de las formas de dar acceso a un servidor a un agente entregan un secreto: un archivo
de clave en el repositorio, una contraseña en `.env`, un proxy en el que hay que confiar para cada
comando. Socketkeeper entrega una puerta.

Tú te conectas una vez. La aplicación mantiene tu sesión SSH y te entrega una línea que llega a
ella mediante el cliente `socketkeeper-ssh`. En macOS y Linux la línea nombra el socket Unix
local del puente:

```
'/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-ssh' --endpoint '<raíz-del-socket>/<id-de-16-caracteres>.sock'
```

En Windows el puente es una named pipe:

```
& 'C:\ruta\a\socketkeeper-ssh.exe' --endpoint '\\.\pipe\socketkeeper-<id>'
```

Ninguna de las dos líneas contiene secretos. Cerrar el puente detiene la sesión SSH mantenida por
la aplicación, cierra el endpoint (borra el archivo de socket o la named pipe), de modo que esa
línea deja de funcionar para cualquiera que haya guardado una copia.

Los secretos reutilizables con nombre se guardan en el vault y se inyectan en el canal SSH solo
después de que una persona apruebe la solicitud en el diálogo de aprobación; sus valores nunca
llegan al agente, a la interfaz, a argv, a los registros ni al registro de puentes.

## Puntos clave

- **El agente recibe una puerta, nunca una llave.** Las contraseñas, las claves privadas y las
  frases de paso permanecen en el vault cifrado y dentro de la sesión `russh` mantenida por la app.
- **Cerrar es revocar.** Una acción tira el puente, cierra su endpoint e invalida cualquier copia
  del comando.
- **Un mismo transporte en todas las plataformas.** macOS, Windows y Linux usan la sesión `russh`
  mantenida por la app sobre un socket de dominio Unix o una named pipe de Windows; el handshake no
  escribe nada en disco.
- **Inyección de secretos con aprobación humana.** Los secretos reutilizables solo se liberan en una
  sesión abierta después de que apruebas la solicitud en la app.
- **Actividad por perfil y reportes.** Cada comando, sesión interactiva y decisión de secreto queda
  registrada sin valores secretos; el panel de Actividad filtra por perfil y exporta un reporte
  Markdown con fecha/hora local y detalle.
- **Servidor MCP ciego al vault.** Exactamente dos herramientas, `list_bridges` y `run_command`;
  no puede abrir un puente ni leer el vault, y falla cerrado cuando un puente se cierra.
- **Modo portable y relé de invitado.** `SOCKETKEEPER_DATA_DIR` mantiene todo junto a la app;
  `socketkeeper-guest` retransmite puentes abiertos dentro de una VM VMware a través de una carpeta
  compartida.

## Descargar

| Plataforma | Última compilación | Assets |
| --- | --- | --- |
| macOS Apple Silicon | **v0.2.0** | [`Socketkeeper_0.2.0_aarch64.dmg`](https://github.com/neshack/socketkeeper/releases/download/v0.2.0/Socketkeeper_0.2.0_aarch64.dmg) · [ZIP portable](https://github.com/neshack/socketkeeper/releases/download/v0.2.0/socketkeeper-v0.2.0-macos-aarch64-portable.zip) |
| Windows x64 | v0.1.0 | [Instalador NSIS, MSI y ZIP portable](https://github.com/neshack/socketkeeper/releases/tag/v0.1.0) |
| Linux x86_64 | compilar desde código | `npm run tauri build -- --bundles appimage` (verificado en Fedora 45) |

La app de macOS incluye `socketkeeper`, `socketkeeper-ssh`, `socketkeeper-mcp` y
`socketkeeper-guest` dentro de `Socketkeeper.app/Contents/MacOS/`. Está firmada ad-hoc, no
notarizada por Apple: en el primer arranque usa clic derecho → **Abrir**, o limpia la cuarentena:

```bash
xattr -dr com.apple.quarantine /Applications/Socketkeeper.app
```

## Registro de actividad y reportes

Cada comando que el agente ejecuta sobre un puente, cada sesión de shell interactiva y cada
aprobación o denegación de secreto se añade a `command-log.jsonl` en el directorio de datos de la
app. Los valores de los secretos, el texto escrito y el de las peticiones nunca se registran.

El panel de Actividad sigue al perfil seleccionado (o muestra **Todos** los perfiles), muestra el
perfil, fecha y hora local absolutas, tipo, comando o decisión, código de salida y duración, y
exporta un reporte Markdown cronológico con el diálogo nativo de guardado. El reporte se escribe de
forma atómica con permisos privados. El log está acotado a 10 MiB; la rotación conserva las últimas
10 000 entradas, y la limpieza por perfil se coordina con las escrituras concurrentes de la app y
del MCP mediante un lock compartido.

<details>
<summary><strong>Tema claro</strong></summary>
<br>
<img src="docs/screenshots/socketkeeper-light.png" width="100%" alt="Tema claro de Socketkeeper">
</details>

## Claves

Los archivos `.ppk` de PuTTY (v2 y v3, cifrados o no) se convierten a OpenSSH dentro del proceso
usando [`ssh-key`](https://crates.io/crates/ssh-key). Sin `puttygen`, sin binario externo, sin
ningún archivo temporal fuera del vault. La huella SHA-256 se muestra antes de usar la clave.

También se admiten claves en formato OpenSSH. El formato PEM/PKCS#1 clásico se rechaza con un
mensaje claro en lugar de interpretarse a medias.

## El vault

Los perfiles, las claves, las contraseñas y los secretos reutilizables viven en un solo archivo
cifrado:

| Plataforma | Ubicación del vault |
| --- | --- |
| macOS | `~/Library/Application Support/com.socketkeeper.app/vault.json` |
| Windows | `%APPDATA%\com.socketkeeper.app\vault.json` |
| Linux | `${XDG_DATA_HOME:-$HOME/.local/share}/com.socketkeeper.app/vault.json` |

`SOCKETKEEPER_DATA_DIR` sustituye el directorio de la plataforma en instalaciones portables.

- Clave maestra: Argon2id, 64 MiB, t=3, p=1, sal de 16 bytes.
- Cifrado por sobres (v2): el contenido se sella una sola vez con una clave de datos aleatoria de
  32 bytes usando XChaCha20-Poly1305 y un nonce fresco de 24 bytes en cada escritura, ligado a
  `socketkeeper-vault-v2-payload`. Esa clave de datos se envuelve por separado para la contraseña
  maestra y, cuando existe, para la clave de recuperación, cada una ligada a su propio dato
  asociado.
- Un vault v1 se actualiza a este sobre en su primer desbloqueo: misma contraseña, mismos datos.
- Se escribe de forma atómica, `0600`, en un directorio `0700`.
- El material de clave se borra de memoria al bloquear; la clave derivada nunca sale del proceso.
- Bloqueo automático tras 15 minutos de inactividad. Bloquear cierra todos los puentes.

**Recuperación.** Al crear un vault se emite una clave de recuperación con forma `SK-XXXX-...`
(160 bits, ocho grupos de cuatro caracteres). Restablece la contraseña maestra sin perder los
perfiles, y cambiar la contraseña maestra puede rotarla. Si pierdes tanto la contraseña maestra
como la clave de recuperación, los datos desaparecen: no hay servidor, ni cuenta, ni depósito.

## Lo que no hace

- No actúa como proxy ni restringe los comandos del agente. La aplicación concede el transporte y
  la sesión russh mantenida debe ver el flujo de comandos para retransmitirlo y controlar los
  secretos escritos; todos los transportes registran un historial sin secretos
  (`command-log.jsonl`, visible en el panel de Actividad) con el comando, el código de salida y la
  duración. Los valores de los secretos y el texto de las peticiones nunca se registran.
- No oculta el mecanismo. La ruta del endpoint es la credencial, y la interfaz lo dice así.
- La autenticación por agente SSH no está soportada por el transporte russh: un perfil que pide la
  llave del agente se rechaza al abrir con un mensaje claro; usa una llave o contraseña guardada.
- macOS, Windows x64 y Linux x86_64 están compilados y verificados. Todas las plataformas usan el
  transporte russh mantenido por la aplicación: named pipe en Windows, socket de dominio Unix en
  macOS y Linux. La ruta mux de OpenSSH está retirada; el servidor MCP sigue leyendo como mux una
  entrada antigua del registro sin `transport`.

## Agentes: el servidor MCP

`mcp/` es un pequeño servidor MCP por stdio con dos herramientas:

- `list_bridges` — los puentes que el humano tiene abiertos ahora mismo, y nada más.
- `run_command` — un comando sobre uno de esos puentes, con código de salida y tiempo límite.

No tiene **ninguna herramienta que abra un puente**. No puede leer el vault y nunca ve una clave
ni una contraseña: lee un registro no secreto (`bridges.json`) que la aplicación reescribe cada
vez que un puente se abre o se cierra. Cerrar el puente en la aplicación hace que la herramienta
falle de forma segura (fail closed) en la siguiente llamada.

```bash
cargo build --release --manifest-path mcp/Cargo.toml
```

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-mcp"
    }
  }
}
```

Variables de entorno: `SOCKETKEEPER_REGISTRY` apunta a un archivo `bridges.json` diferente,
`SOCKETKEEPER_SSH` a un binario `ssh` de Unix diferente (solo para entradas antiguas del
registro sin `transport`), `SOCKETKEEPER_CLIENT` sustituye al cliente `socketkeeper-ssh`,
`SOCKETKEEPER_RELAY_DIR` activa el relé de invitado
descrito abajo y `SOCKETKEEPER_DATA_DIR` hace que tanto la aplicación como este servidor usen un
directorio de datos
portable: el registro se lee desde `<dir>/bridges.json` en lugar del directorio de datos de la
plataforma (`SOCKETKEEPER_REGISTRY` sigue ganando cuando está definida). Valores no definidos,
vacíos o solo con espacios conservan el valor predeterminado de la plataforma.

### Relé de invitado (puente dentro de una VM)

Cuando el master del puente vive dentro de una VM invitada de Windows, el watcher portable
`socketkeeper-guest` se ejecuta en el invitado y publica un registro de relé en una carpeta
compartida. Apunta el servidor MCP a esa carpeta con `SOCKETKEEPER_RELAY_DIR` y los puentes del
invitado aparecen en `list_bridges` como cualquier otro puente; `run_command` llega hasta ellos a
través de la carpeta compartida en lugar de un socket local:

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/Applications/Socketkeeper.app/Contents/MacOS/socketkeeper-mcp",
      "env": {
        "SOCKETKEEPER_DATA_DIR": "D:\\Portable\\Socketkeeper",
        "SOCKETKEEPER_RELAY_DIR": "\\\\vmware-host\\Shared Folders\\socketkeeper-relay"
      }
    }
  }
}
```

Solo se listan las publicaciones del relé recientes (dentro de los últimos 10 segundos), y cerrar
el puente en el invitado hace que la siguiente llamada falle de forma segura. Los secretos nunca
entran en la carpeta compartida: las solicitudes y los resultados solo transportan el comando y
su salida.

Dentro del invitado, copia la carpeta portable a un disco local, desbloquea el vault allí, abre el
puente y luego lanza el watcher a mano:

```powershell
.\socketkeeper-guest.exe `
  --relay-dir "\\vmware-host\Shared Folders\socketkeeper-relay" `
  --registry "$env:APPDATA\com.socketkeeper.app\bridges.json"
```

Pasa `--registry "<data dir>\bridges.json"` en su lugar cuando la aplicación del invitado se ejecuta
con `SOCKETKEEPER_DATA_DIR`. El watcher vuelve a publicar la lista de puentes del invitado cada
dos segundos y falla de forma segura en cuanto desaparece el registro del invitado, así que
reiniciar la aplicación del invitado revoca el acceso del host hasta que se abra un puente de nuevo.

La carpeta `portable/Socketkeeper` se ensambla a partir de tres compilaciones; actualízala después
de cambiar la aplicación, el cliente o el watcher:

```powershell
npm run tauri build -- --no-bundle
cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh --bin socketkeeper-guest
cargo build --release --manifest-path mcp/Cargo.toml
```

Copia `src-tauri\target\release\socketkeeper.exe`, `socketkeeper-ssh.exe`, `socketkeeper-guest.exe`
y `mcp\target\release\socketkeeper-mcp.exe` dentro de ella. Un simple `cargo build --release` no
basta para el binario de la aplicación: el CLI de Tauri es quien selecciona el contexto de
producción.

## Documentación

- [Runbook](docs/RUNBOOK.es.md) — paso a paso visual para el escenario directo y para el escenario
  de relé de invitado en VMware, con listas de verificación y resolución de problemas.
- [Arquitectura y operaciones](docs/ARCHITECTURE-AND-OPERATIONS.es.md) — criptografía del vault,
  transportes de puente, contrato MCP, protocolo de red del relé de invitado, modo portable y
  matriz de soporte de plataformas.
- Fuente editable del diagrama: [docs/diagrams/runbook-vm-scenarios.drawio](docs/diagrams/runbook-vm-scenarios.drawio).
- Versiones en inglés: [README.md](README.md), [docs/RUNBOOK.md](docs/RUNBOOK.md),
  [docs/ARCHITECTURE-AND-OPERATIONS.md](docs/ARCHITECTURE-AND-OPERATIONS.md).

## Desarrollo

```bash
npm install
npm run tauri dev      # app with hot reload
cargo test --manifest-path src-tauri/Cargo.toml
cargo test --manifest-path mcp/Cargo.toml
npm run build          # typecheck + frontend bundle
npm run tauri build                        # .app/.dmg, .msi/.exe NSIS o .deb/AppImage
npm run tauri build -- --bundles appimage   # solo AppImage de Linux
```

Requiere Rust 1.90+ y Node 20+. En Linux hacen falta los paquetes de desarrollo de WebKitGTK 4.1;
para ejecutar un AppImage se necesita `libfuse2` o `--appimage-extract-and-run`. Los puentes no
necesitan el cliente OpenSSH del sistema: todas las plataformas usan el transporte russh mantenido
por la aplicación y el cliente `socketkeeper-ssh`. Compílalo con
`cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh` y mantenlo
junto al ejecutable de la aplicación: el `.app` instalado en macOS lo busca en
`Socketkeeper.app/Contents/MacOS/`, el servidor MCP lo busca junto a sí mismo y
`SOCKETKEEPER_CLIENT` sustituye la ruta.

## Licencia

MIT. Consulta [LICENSE](LICENSE).
