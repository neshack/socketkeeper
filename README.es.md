# Socketkeeper

**English:** [README.md](README.md)

Una aplicación de escritorio para macOS y Windows que convierte una sesión SSH autenticada en un
socket con nombre y revocable al instante que un agente puede usar, sin que el agente tenga nunca
una contraseña, una clave privada ni una frase de paso.

## La idea

La mayoría de las formas de dar acceso a un servidor a un agente entregan un secreto: un archivo
de clave en el repositorio, una contraseña en `.env`, un proxy en el que hay que confiar para cada
comando. Socketkeeper entrega una puerta.

Tú te conectas una vez. La aplicación abre un ControlMaster de OpenSSH, conserva el socket y te
entrega una línea:

```
ssh -S "/Users/you/Library/Application Support/com.socketkeeper.app/bridges/<id>/control.sock" -p 2222 deploy@host
```

Esa línea no contiene ningún secreto. Cerrar el puente hace salir al master, borra el socket y esa
línea deja de funcionar para cualquiera que haya guardado una copia.

## Claves

Los archivos `.ppk` de PuTTY (v2 y v3, cifrados o no) se convierten a OpenSSH dentro del proceso
usando [`ssh-key`](https://crates.io/crates/ssh-key). Sin `puttygen`, sin binario externo, sin
ningún archivo temporal fuera del vault. La huella SHA-256 se muestra antes de usar la clave.

También se admiten claves en formato OpenSSH. El formato PEM/PKCS#1 clásico se rechaza con un
mensaje claro en lugar de interpretarse a medias.

## El vault

Los perfiles, las claves y las contraseñas viven en un solo archivo:

```
~/Library/Application Support/com.socketkeeper.app/vault.json
```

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

- No actúa como proxy, no inspecciona ni registra los comandos del agente. La aplicación concede
  el transporte; lo que ocurre sobre el socket queda entre el agente y el servidor.
- No oculta el mecanismo. La ruta del socket es la credencial, y la interfaz lo dice así.
- Todavía no afirma soporte para Linux. macOS y Windows x64 están compilados y verificados; en
  Windows el transporte del puente necesita el OpenSSH MSYS que incluye Git for Windows, porque el
  OpenSSH nativo de Win32 no puede multiplexar un ControlMaster. La aplicación, el vault y el
  servidor MCP funcionan de forma nativa en Windows.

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
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp"
    }
  }
}
```

Existen dos variables de entorno para pruebas y configuraciones inusuales: `SOCKETKEEPER_REGISTRY`
apunta a un archivo `bridges.json` diferente, y `SOCKETKEEPER_SSH` a un binario `ssh` diferente.

`SOCKETKEEPER_DATA_DIR` hace que tanto la aplicación como este servidor usen un directorio de datos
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
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp",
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

## Desarrollo

```bash
npm install
npm run tauri dev      # app with hot reload
cargo test --manifest-path src-tauri/Cargo.toml
npm run build          # typecheck + frontend bundle
npm run tauri build    # .app bundle
```

Requiere Rust 1.90+, Node 20+ y el cliente OpenSSH del sistema. En Windows, los puentes requieren
además [Git for Windows](https://git-scm.com/download/win) (su `usr\bin\ssh.exe` es el único
OpenSSH allí que admite ControlMaster); define `SOCKETKEEPER_SSH` para apuntar a otro.
`npm run tauri build` produce los instaladores `.msi` y `.exe` NSIS en Windows.

## Licencia

MIT. Consulta [LICENSE](LICENSE).
