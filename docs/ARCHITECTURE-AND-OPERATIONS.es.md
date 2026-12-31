# Socketkeeper — documentación detallada

**English:** [ARCHITECTURE-AND-OPERATIONS.md](ARCHITECTURE-AND-OPERATIONS.md)

Socketkeeper convierte una sesión SSH autenticada en un endpoint local con nombre y revocable al
instante que un agente puede usar, sin que el agente tenga nunca una contraseña, una clave
privada ni una frase de paso. Los pasos orientados al operador están en el
[Runbook](RUNBOOK.es.md); este documento explica de qué está hecho el sistema, cómo funciona cada
pieza y qué invariantes no deben relajarse nunca.

```mermaid
flowchart TB
    subgraph Trust["Frontera de confianza: la(s) máquina(s) del humano"]
        UI["UI React/TypeScript<br/>src/ (textos en español, doble tema)"]
        subgraph Core["Núcleo Rust (src-tauri)"]
            CMD["commands.rs<br/>superficie IPC — la única puerta<br/>desde el frontend"]
            VAULT["vault.rs + crypto.rs<br/>Argon2id + XChaCha20-Poly1305<br/>cifrado por sobres"]
            KEYS["keys.rs<br/>importación PPK v2/v3 + OpenSSH"]
            BRIDGE["bridge.rs<br/>ciclo de vida del puente + publicación<br/>del registro"]
            RUSSH["russh_bridge.rs + bridge_ipc.rs<br/>transporte russh mantenido por la app + IPC"]
            LOG["command_log.rs<br/>registro de actividad"]
        end
        UI <-->|"IPC de Tauri<br/>(camelCase → snake_case)"| CMD
    end
    MCP["socketkeeper-mcp (mcp/)<br/>MCP por stdio: list_bridges + run_command<br/>lee bridges.json, nunca abre un puente"]
    GUEST["socketkeeper-guest (solo invitado)<br/>publica el registro del relé en la carpeta compartida"]
    SSHCLI["socketkeeper-ssh<br/>cliente para endpoints de puentes russh"]
    SRV["Servidor SSH remoto"]
    CMD --> VAULT & KEYS & BRIDGE
    BRIDGE --> RUSSH
    BRIDGE -->|"sesión russh"| SRV
    MCP -->|"lee bridges.json"| BRIDGE
    MCP -->|"run_command vía endpoint"| BRIDGE
    MCP -->|"guest-relay: solicitudes/resultados"| GUEST
    GUEST -->|"ejecuta vía socketkeeper-ssh local"| SSHCLI
    SSHCLI --> RUSSH
    classDef trust fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#052E16
    classDef ext fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    class UI,CMD,VAULT,KEYS,BRIDGE,RUSSH,LOG trust
    class MCP,GUEST,SSHCLI,SRV ext
```

## 1. Invariantes del producto (estructurales)

Son el producto, no detalles de implementación. Cambiar cualquiera de ellos requiere registrar
el motivo primero en el log de la feature (`odd/tasks/`).

1. **El agente recibe una puerta, nunca una llave.** Nada que llegue a un agente puede contener
   una clave privada, una frase de paso, una contraseña de cuenta ni una clave derivada del vault.
2. **El MCP no puede conceder acceso.** `mcp/src/main.rs` expone exactamente dos herramientas:
   `list_bridges` y `run_command`. Nunca abre un puente y nunca lee el vault. Lee `bridges.json`,
   un registro no secreto que la aplicación republica cada vez que un puente se abre o se cierra.
3. **Cerrar es revocar.** Cerrar un puente desconecta la sesión russh mantenida por la app, cierra
   su endpoint y borra el archivo de socket Unix o la named pipe, así que un comando copiado deja
   de funcionar.
4. **Los secretos nunca tocan el disco.** Todas las plataformas usan el transporte russh mantenido
   por la app: las claves y contraseñas viven en memoria y no se escriben archivos de identidad ni
   helpers askpass.
5. **Una caída no debe dejar secretos atrás.** `BridgeManager::purge_stale()` limpia la raíz de
   puentes al iniciar. Conserva ese comportamiento: el watcher del invitado depende de él para
   fallar de forma segura.
6. **Los errores nunca interpolan secretos.** `src-tauri/src/error.rs` está escrito para eso. Una
   variante que formatee material de clave sería un defecto aunque compilara.

El magenta (`--channel` en `src/styles.css`) es semántico: significa que el canal está vivo.
Nunca es decoración, nunca un anillo de foco, nunca un acento decorativo.

## 2. Estructura del repositorio

| Ruta | Qué vive allí |
|---|---|
| `src/` | Frontend React/TypeScript (textos de UI en español) |
| `src/components/` | LockChamber (visual firma), Rail, ActivityPanel, SecretsSection, diálogos |
| `src/styles.css` | Cada token de diseño. Sin framework CSS, a propósito |
| `src/lib/mock.ts` | Mock de transporte solo para desarrollo (`?mock=absent\|locked\|empty\|stale`, `&theme=dark\|light`) |
| `src-tauri/src/crypto.rs` | Derivación de clave Argon2id, sellado/apertura XChaCha20-Poly1305, enlace AAD |
| `src-tauri/src/vault.rs` | Archivo vault, mutex de sesión, almacén, escrituras privadas atómicas |
| `src-tauri/src/keys.rs` | Importación PPK v2/v3 y OpenSSH, conversión, huella |
| `src-tauri/src/bridge.rs` | Ciclo de vida del puente, nombre del endpoint (named pipe / socket Unix), publicación del registro, higiene del directorio de trabajo |
| `src-tauri/src/russh_bridge.rs`, `bridge_ipc.rs` | Transporte russh mantenido por la app e IPC por frames en todas las plataformas |
| `src-tauri/src/command_log.rs` | Registro de actividad/comandos que respalda el panel Activity |
| `src-tauri/src/commands.rs` | La superficie IPC: el único lugar al que puede llegar el frontend |
| `src-tauri/src/model.rs` | Tipos almacenados y resúmenes orientados a IPC (solo `hasPassword`, nunca el valor) |
| `src-tauri/src/bin/socketkeeper-ssh.rs` | Binario cliente para endpoints de puentes `russh` (named pipe o socket Unix) |
| `src-tauri/src/bin/socketkeeper-guest.rs` | Binario watcher del relé de invitado |
| `mcp/src/main.rs` | Servidor MCP por stdio: JSON-RPC, dos herramientas, sin acceso al vault |
| `portable/Socketkeeper/` | Bundle portable ensamblado (salida de compilación, **no** incluido en Git) |
| `odd/tasks/` | Documentos de feature: specs S1…Sn, log de tareas, trampas ya pagadas |

## 3. El vault (en reposo)

Un archivo por instalación: `vault.json` bajo el directorio de datos de la aplicación de la
plataforma (`com.socketkeeper.app`), o bajo `SOCKETKEEPER_DATA_DIR` en modo portable.

| Propiedad | Valor |
|---|---|
| Clave maestra | Argon2id, 64 MiB, t=3, p=1, sal de 16 bytes |
| Sobre (v2) | El contenido se sella una sola vez con una clave de datos aleatoria de 32 bytes (XChaCha20-Poly1305, nonce fresco de 24 bytes por escritura, AAD `socketkeeper-vault-v2-payload`); la clave de datos se envuelve por separado para la contraseña maestra y para la clave de recuperación, cada una ligada a su propio AAD |
| Actualización | Un vault v1 se actualiza al sobre v2 en su primer desbloqueo: misma contraseña, mismos datos |
| Escrituras | Atómicas, `0600`, dentro de un directorio `0700` |
| Al bloquear | El material de clave se borra de memoria; bloqueo automático tras 15 min de inactividad; bloquear cierra todos los puentes |
| Recuperación | Clave `SK-XXXX-…` (160 bits, ocho grupos de cuatro caracteres). Restablece la contraseña maestra sin perder perfiles; rotar la contraseña maestra puede rotar la clave de recuperación |

La contraseña guardada (por perfil) es de **tres estados**: `password: null` conserva lo que
guarda el vault, un valor lo reemplaza, `clearPassword: true` lo elimina. Una cadena vacía nunca
debe significar "borrar": el diálogo empieza en blanco, así que eso borraría el secreto en
silencio. La UI solo conoce `hasPassword`, nunca el valor.

### Claves

- Los `.ppk` de PuTTY v2 y v3, cifrados o no, se convierten a OpenSSH dentro del proceso vía el
  crate `ssh-key` (las features `ed25519`, `rsa`, `p256`, `dsa` son opt-in: sin ellas un PPK
  válido se interpreta pero su material de clave falla con `unsupported algorithm`).
- Se admiten claves en formato OpenSSH. El PEM/PKCS#1 clásico se rechaza con un mensaje explícito
  en lugar de interpretarse a medias; admitirlo requiere una ruta PKCS#8 a través de `ssh-key`.
- La huella SHA-256 se muestra antes de usar una clave.
- En Windows, las rutas con secretos se protegen con una DACL (`private_fs`, `icacls` concedido
  al SID del usuario actual desde `whoami /user`), porque NTFS no tiene modos unix; los nombres
  de cuenta pueden no resolverse (Azure AD), así que se usa el SID. `ssh-keygen` en Windows
  aplica esa DACL.

## 4. Puentes y transportes

Un puente es una sesión SSH autenticada mantenida abierta por la app, expuesta como endpoint
local. La entrada del registro (`bridges.json`) indica qué transporte lo sirve:

| `transport` | Plataforma / escenario | Endpoint | Cliente |
|---|---|---|---|
| `russh` | Windows directo | Sesión russh mantenida por la app detrás de `\\.\pipe\socketkeeper-<id>` | `socketkeeper-ssh --endpoint …` |
| `russh` | macOS y Linux directo | Sesión russh mantenida por la app detrás de `<raíz-de-sockets>/<id-corto>.sock` (directorio privado `0700` bajo el temporal del sistema; macOS rechaza rutas AF_UNIX ≥ 104 bytes) | `socketkeeper-ssh --endpoint …` |
| `guest-relay` | Invitado Windows en VMware, agente en el host | Relé por carpeta compartida (ver §6) | MCP del host ↔ watcher del invitado ↔ `socketkeeper-ssh` del invitado |

Una entrada antigua del registro sin `transport` sigue leyéndose en el MCP como la ruta mux de
OpenSSH retirada; esta compilación escribe `russh` para cada puente que abre.

Por qué `russh` en todas las plataformas: en Windows, el OpenSSH nativo de Win32 no puede
multiplexar (`getsockname failed: Not a socket`), y las sesiones mux de OpenSSH
MSYS2/Git-for-Windows no pueden pasar descriptores de archivo (`mm_receive_fd: no message
header`): un ControlMaster parece sano (`-O check` pasa) pero cada sesión esclava muere; el
transporte russh mantenido por la app evita por completo el paso de descriptores. En Unix el mismo
transporte sustituye al ControlMaster para que la sesión mantenida vea el flujo de comandos (se
pide PTY, la salida pasa por el gate de secretos y se registra el historial) y para que las
claves y contraseñas vivan en memoria en lugar de un archivo de handshake. `SOCKETKEEPER_CLIENT`
sustituye al cliente `socketkeeper-ssh` usado por el MCP y la app; el comando copiable invoca ese
cliente con `--endpoint` y va entrecomillado para PowerShell en Windows y POSIX en Unix.
`SOCKETKEEPER_SSH` sustituye al binario `ssh` de Unix que el MCP usa para entradas mux antiguas.

Ciclo de vida del puente:

1. **Abrir**: autenticarse una vez en proceso desde el vault (llave o contraseña guardada; nada se
   escribe a disco), enlazar el endpoint por puente (named pipe o socket de dominio Unix), probar
   la disponibilidad con un ping y publicar el registro.
2. **Inspeccionar**: la UI muestra etiqueta/host/puerto/usuario/transporte y el comando copiable
   para el agente.
3. **Cerrar / bloquear / caída**: desconectar la sesión russh, cerrar el listener (el archivo de
   socket Unix se elimina), republicar el registro sin el puente. `purge_stale()` limpia la raíz
   de puentes y la raíz de sockets en cada arranque.

## 5. El servidor MCP (escenario directo)

`mcp/` es un pequeño servidor JSON-RPC por stdio con exactamente dos herramientas:

| Herramienta | Argumentos | Comportamiento |
|---|---|---|
| `list_bridges` | — | Devuelve los puentes que el humano tiene abiertos ahora mismo, fusionados desde el registro local y (si está configurado) el relé de invitado |
| `run_command` | `profile` (etiqueta o id), `command`, opcional `timeout_seconds` | Ejecuta un comando sobre un puente abierto; devuelve código de salida + stdout/stderr, con la salida limitada a 100 000 bytes |

Precedencia de la ubicación del registro: `SOCKETKEEPER_REGISTRY` gana, luego
`SOCKETKEEPER_DATA_DIR` (portable: `<dir>/bridges.json`), luego el predeterminado de datos de la
plataforma. Valores de `SOCKETKEEPER_DATA_DIR` no definidos, vacíos o solo con espacios conservan
el predeterminado (los valores se usan tal cual en caso contrario: el recorte solo sirve para el
chequeo de vacío).

Contrato fail-closed: un puente desconocido/cerrado, un registro ausente o una publicación de
relé obsoleta producen un error sin secretos, nunca un fallback a marcar directamente al
servidor. El servidor MCP no tiene herramienta para abrir un puente y no puede leer el vault.

## 6. Relé de invitado (escenario VM)

Cuando el master del puente debe vivir dentro de una VM invitada de Windows (sin `sshd` en el
invitado, sin instalaciones permitidas), el watcher portable `socketkeeper-guest` salva la
distancia sobre la carpeta compartida HGFS permanente. La carpeta compartida es la frontera de
confianza; el id de sesión solo evita solicitudes obsoletas o cruzadas.

```mermaid
sequenceDiagram
    participant MCP as MCP del host<br/>SOCKETKEEPER_RELAY_DIR
    participant Share as Carpeta compartida
    participant Watch as socketkeeper-guest<br/>(invitado, lanzamiento manual)
    participant GApp as App + puente del invitado
    participant Srv as Servidor remoto
    Note over Watch,GApp: El watcher lee bridges.json del invitado,<br/>republica heartbeat ≤ cada 2 s
    Watch->>Share: registry.json {version, publishedAtMs, bridges[]}
    Note over MCP: El host lista solo publicaciones<br/>frescas dentro de 10 s (RELAY_FRESHNESS_MS)
    MCP->>Share: Escribir atómicamente requests/req-‹id›.json<br/>{id, sessionId, profileId, command,<br/>timeoutSeconds, expiresAtMs}
    Watch->>Share: Sondear requests/ (predeterminado 250 ms)
    Watch->>Watch: Rechazar sesión ajena / caducada / duplicada
    Watch->>GApp: Ejecutar a través del puente ya abierto<br/>vía socketkeeper-ssh local
    GApp->>Srv: comando
    Srv-->>Watch: exitCode, stdout, stderr (≤ 100 000 bytes)
    Watch->>Share: Escribir atómicamente results/res-‹id›.json, borrar solicitud
    MCP->>Share: Sondear results/
    MCP-->>Agent: exitCode + salida
```

Hechos del protocolo (fuente única de verdad: `odd/tasks/socketkeeper-guest-relay.md`):

| Elemento | Regla |
|---|---|
| Estructura | `registry.json`, `requests/req-<id>.json`, `results/res-<id>.json` bajo el directorio de relé |
| Escrituras | Atómicas (archivo temporal + rename en el mismo directorio) en ambos lados |
| Heartbeat del registro | Se reescribe cuando cambia el conjunto de puentes, y como máximo cada 2 s |
| Frescura en el host | Solo se listan publicaciones dentro de ±10 s de ahora |
| Solicitudes | `{id, sessionId, profileId, command, timeoutSeconds, expiresAtMs}`; se rechazan las de sesión ajena, caducadas y duplicadas |
| Resultados | `{id, exitCode, stdout, stderr}`, o `{id, error}` con un mensaje fijo sin secretos cuando el puente ha desaparecido o no es usable; salida limitada a 100 000 bytes |
| Limpieza | Los archivos de solicitud/resultado se borran tras completarse; los restos se purgan al iniciar el watcher |
| Fail-closed | Si desaparece el registro del invitado (p. ej. `purge_stale()` al iniciar la app del invitado), el watcher limpia y deja de republicar puentes en lugar de ejecutar contra estado obsoleto (corregido tras el bloqueador B1 del verificador) |
| Secretos | Nunca entran en la carpeta compartida; el `socketPath` local del invitado en el registro del relé es solo informativo en el host |

Avisos conocidos (ninguno ejecuta más allá de la frontera de confianza documentada de la carpeta
compartida): redacción del límite de salida por stream, archivos duplicados/de sesión errónea
residuales hasta la purga, un posible resultado huérfano si el MCP del host expira primero, paso
literal de errores del relé y una ruta de id de solicitud sin validar. Detalles en el log de la
feature.

## 7. Modo portable

`SOCKETKEEPER_DATA_DIR` hace que la app, el MCP y el watcher compartan un directorio de datos
portable en lugar del directorio de datos de la plataforma. El bundle portable son cuatro binarios
(app, `socketkeeper-ssh`, `socketkeeper-guest`, `socketkeeper-mcp`) ensamblados como documenta el
[Runbook §Antes de empezar](RUNBOOK.es.md#antes-de-empezar-ambos-escenarios). Los binarios son
artefactos de compilación y no se incluyen en Git; `portable/` está ignorado. Recuerda la salvedad
del CLI de Tauri: solo `npm run tauri build -- --no-bundle` produce un binario de app con contexto
de producción.

## 8. Compilar, probar y verificar

| Comando | Resultado |
|---|---|
| `npm install` | Instala dependencias del frontend |
| `npm run tauri dev` | App con hot reload |
| `npm run dev` + `http://localhost:5173/?mock=1` | Iteración solo-UI sin Rust (`?mock=absent\|locked\|empty\|stale`, `&theme=dark\|light`) |
| `npm run build` | `tsc -b` + build de vite |
| `cargo test --manifest-path src-tauri/Cargo.toml` | Suite de la app (todas las plataformas; tests con servidor russh loopback) |
| `cargo test --manifest-path mcp/Cargo.toml` | Suite del MCP |
| `npm run tauri build` | Instaladores (`.app`/`.dmg`, Windows `.msi`/`.exe` NSIS, Linux `.deb`/AppImage) |
| `npm run tauri build -- --bundles appimage` | Solo AppImage de Linux |
| `npm run mcp:build` | Binario MCP release |

Convenciones: `cargo fmt` de Rust antes de commitear; sin `unwrap()` en rutas de comandos
(devolver `AppError`); Conventional Commits, sin `Co-Authored-By`; los tests y la documentación
viajan con el comportamiento; test-first cuando existe un test determinista y el resultado
esperado está claro.

Trampas ya pagadas (lista completa en `AGENTS.md`): `rename_all_fields` en enums IPC (los campos
de variante no los renombra `rename_all`); la contraseña guardada de tres estados; el límite de
104 bytes de ruta de socket en macOS; `GenericFilePath` de interprocess en Unix; aislamiento de
`known_hosts` en pruebas loopback; los límites de paso de descriptores de MSYS en Windows
(histórico); las rutas de Windows dentro de fixtures JSON necesitan escape;
las features de algoritmos de `ssh-key` son opt-in; nunca llamar un método que rebloquee el mutex
manteniendo su guard (deadlocks); `key` es una prop reservada de React; Tauri mapea argumentos JS
camelCase a parámetros Rust snake_case; un simple `cargo build --release` embebe el contexto dev;
un `.dmg` obsoleto rompe el bundle (`hdiutil: convert failed`).

## 9. Matriz de soporte de plataformas

| Plataforma | App + vault | Transporte del puente | Estado |
|---|---|---|---|
| macOS | ✅ | `russh` mantenido por la app sobre socket de dominio Unix vía `socketkeeper-ssh` | Compilado y verificado |
| Windows x64 | ✅ | Named pipe `russh` mantenido por la app vía `socketkeeper-ssh`; relé de invitado para VMs | Compilado y verificado |
| Linux x86_64 | ✅ | `russh` mantenido por la app sobre socket de dominio Unix vía `socketkeeper-ssh` | AppImage compilado y probado en Fedora 45; aún no publicado como asset de release |
| Invitado Windows (VMware) | ✅ portable, sin instalar | `russh` en el invitado + `guest-relay` hacia el host | Código + suites verificados; checklist E2E manual en vivo completada OK por el usuario (log L10) |

Aplazado / rechazado: el reenvío local de puertos para explorar una app web (aplazado, no
diseñado); las claves PEM/PKCS#1 clásicas (rechazadas explícitamente). La app no actúa como
proxy, no restringe los comandos del agente; concede el transporte, registra un historial de comandos sin
secretos y somete los secretos escritos a aprobación humana, y lo dice claramente.
