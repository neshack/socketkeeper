# Runbook de Socketkeeper

**English:** [RUNBOOK.md](RUNBOOK.md)

**Una idea para recordar:** el humano abre y es dueño de cada puente. El agente solo recibe
siempre una puerta (un socket, un named pipe o una entrada de relé), nunca una clave, una
contraseña ni una frase de paso. Cerrar el puente destruye la puerta, así que todo lo que el
agente haya copiado deja de funcionar.

Este runbook cubre los dos únicos escenarios de ejecución admitidos:

| Escenario | Dónde vive el master del puente | Cómo llega el agente hasta él | Ir a |
|---|---|---|---|
| **A — Directo** | En tu propia máquina (macOS, Windows o Linux) | Socket local / named pipe vía el servidor MCP | [Escenario A](#escenario-a--ejecución-directa-en-tu-máquina) |
| **B — Relé de invitado en VM** | Dentro de una VM invitada de Windows en VMware | Carpeta compartida (`\\vmware-host\Shared Folders\…`) vía el watcher `socketkeeper-guest` | [Escenario B](#escenario-b--ejecución-a-través-de-una-máquina-virtual-vmware) |

```mermaid
flowchart TD
    Q{¿Dónde ejecutas<br/>Socketkeeper?} -->|En la misma máquina<br/>que tu agente| A[Escenario A<br/>Directo]
    Q -->|Dentro de una VM<br/>invitada Windows, el agente<br/>se queda en el host| B[Escenario B<br/>Relé de invitado]
    A --> A1[Abrir el puente en la app<br/>MCP lee bridges.json]
    B --> B1[Abrir el puente en la app<br/>del invitado<br/>El watcher publica en la carpeta compartida]
    A1 --> C{Cerrar el puente}
    B1 --> C
    C -->|Master eliminado, endpoint borrado| D[Revocado<br/>las llamadas del agente<br/>fallan de forma segura]
    classDef a fill:#1E6F5C,stroke:#0B3D31,stroke-width:2px,color:#FFFFFF
    classDef b fill:#7A5AF8,stroke:#3D2A8C,stroke-width:2px,color:#FFFFFF
    classDef end fill:#B42318,stroke:#6E130D,stroke-width:2px,color:#FFFFFF
    class A,A1 a
    class B,B1 b
    class D end
```

---

## Antes de empezar (ambos escenarios)

### Requisitos previos

| Requisito | Directo (A) | Relé de invitado en VM (B) |
|---|---|---|
| App de Socketkeeper compilada o instalada | ✅ host | ✅ host **y** invitado (copia portable, sin instalar nada en el invitado) |
| Binario `socketkeeper-mcp` | ✅ host | ✅ host |
| Cliente `socketkeeper-ssh` | Compilado para el host y colocado junto a la app (macOS: `Socketkeeper.app/Contents/MacOS/`) | ✅ invitado (lo acciona el watcher) |
| Watcher `socketkeeper-guest` | — | ✅ solo invitado |
| VMware Tools + carpeta compartida HGFS montada en ambos sentidos | — | ✅ |
| OpenSSH de Unix con ControlMaster | No hace falta: los puentes usan el transporte `russh` mantenido por la app | No hace falta en el host (el relé usa la carpeta compartida) |
| Ruta de red invitado → servidor SSH (p. ej. VPN del invitado) | — | ✅ el invitado debe poder llegar al servidor |

### Los cuatro binarios portables

El bundle portable (`portable/Socketkeeper/`) se ensambla a partir de tres compilaciones.
Actualízalo después de cualquier cambio en la app, el cliente o el watcher:

```powershell
npm run tauri build -- --no-bundle
cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh --bin socketkeeper-guest
cargo build --release --manifest-path mcp/Cargo.toml
```

Copia estos cuatro archivos dentro de `portable/Socketkeeper/`:

| Archivo | Compilado por | Función |
|---|---|---|
| `socketkeeper.exe` | CLI de Tauri | La app de escritorio (vault + master del puente) |
| `socketkeeper-ssh.exe` | `cargo build --bin socketkeeper-ssh` | Cliente que habla con un endpoint de puente `russh` (el mismo binario se compila para hosts macOS/Linux y se coloca junto a la app) |
| `socketkeeper-guest.exe` | `cargo build --bin socketkeeper-guest` | Watcher del invitado que publica el registro del relé |
| `socketkeeper-mcp.exe` | crate MCP | Servidor MCP por stdio con el que habla el agente |

> ⚠️ Un simple `cargo build --release` **no** basta para el binario de la app: el CLI de Tauri es
> quien selecciona el contexto de producción. Un binario solo-cargo abre `localhost:5173` en
> producción y falla cuando Vite no está en ejecución. Usa siempre
> `npm run tauri build -- --no-bundle` para la app portable.
>
> Los archivos `.exe` son artefactos de compilación y **no** se incluyen en Git a propósito
> (`portable/` está ignorado). Reconstrúyelos con los comandos anteriores.

Líneas de ayuda de los binarios (comprueba que tienes el build correcto):

```text
socketkeeper-guest --help
  usage: socketkeeper-guest --relay-dir <dir> --registry <bridges.json> [--poll-ms <n>] [--client <socketkeeper-ssh>]

socketkeeper-ssh (sin flag --help; las opciones erróneas imprimen el uso por stderr)
  usage: socketkeeper-ssh --endpoint <endpoint> [--ping | --command <string> | --shell | [--] [command words...]]
```

---

## Escenario A — ejecución directa en tu máquina

El master del puente, el servidor MCP y el agente viven todos en la misma máquina.

```mermaid
flowchart LR
    subgraph HOST["Tu máquina"]
        APP["App de Socketkeeper<br/>vault + master del puente"]
        MCP["socketkeeper-mcp<br/>servidor MCP por stdio"]
        REG[("bridges.json<br/>registro no secreto")]
        AGENT["Agente<br/>OpenCode / cualquier cliente MCP"]
        APP -->|"republica al<br/>abrir / cerrar"| REG
        REG --> MCP
        MCP -->|"list_bridges"| AGENT
        MCP -->|"run_command"| AGENT
        APP -.->|"socket / named pipe<br/>(la puerta)"| MCP
    end
    APP -->|"Sesión SSH<br/>(autenticada una vez, por ti)"| SRV["Servidor remoto<br/>deploy@host:2222"]
    classDef host fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#0B2E23
    classDef srv fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    class APP,MCP,REG,AGENT host
    class SRV srv
```

### A1. Crea o desbloquea el vault

1. Lanza la app (`socketkeeper.exe`, o `npm run tauri dev` mientras desarrollas).
2. Primera vez: crea el vault con una contraseña maestra. **Guarda la clave de recuperación**
   que se muestra una sola vez: si pierdes tanto la contraseña como la clave de recuperación,
   los datos desaparecen (no hay servidor, ni cuenta, ni depósito).
3. En ejecuciones posteriores: desbloquea con la contraseña maestra (o con la clave de
   recuperación para restablecerla).

### A2. Añade un perfil y una clave

1. Importa la clave: `.ppk` de PuTTY v2/v3 (cifrado o no) o una clave OpenSSH. El formato
   PEM/PKCS#1 se rechaza expresamente: conviértelo primero con `ssh-keygen -p` / PuTTYgen
   fuera de Socketkeeper.
2. Comprueba la huella SHA-256 que se muestra antes de usar la clave.
3. Opcional: guarda una contraseña junto a la clave (campo de tres estados: vacío conserva el
   secreto guardado, un valor lo reemplaza, `clearPassword: true` lo elimina).
4. Crea el perfil: etiqueta, host, puerto, usuario, autenticación (clave y/o contraseña).

### A3. Abre el puente

1. En la app, abre el puente para ese perfil.
2. La app se autentica **una vez**, como tú, y mantiene la sesión SSH:
   - Windows: el transporte `russh` mantenido por la app detrás del named pipe
     `\\.\pipe\socketkeeper-<id>`, alcanzado mediante `socketkeeper-ssh`.
   - macOS/Linux: el mismo transporte `russh` mantenido por la app detrás de un socket de dominio
     Unix (`<temp>/socketkeeper/<id>.sock`), alcanzado mediante `socketkeeper-ssh`.
3. La app vuelve a publicar `bridges.json` (id de perfil, etiqueta, host, puerto, usuario,
   `socketPath`, `transport` opcional, momento de apertura). No contiene **ningún secreto**.
4. Copia el comando para el agente que muestra la app, o deja que el servidor MCP use el
   registro directamente.

### A4. Conecta el servidor MCP a tu agente

Apunta tu cliente MCP al binario release (escenario directo, valores predeterminados de la
plataforma):

```json
{
  "mcpServers": {
    "socketkeeper": {
      "command": "/absolute/path/to/socketkeeper/mcp/target/release/socketkeeper-mcp"
    }
  }
}
```

Variables de entorno opcionales:

| Variable | Efecto |
|---|---|
| `SOCKETKEEPER_REGISTRY` | Leer un `bridges.json` diferente (gana sobre todo lo demás) |
| `SOCKETKEEPER_DATA_DIR` | Modo portable: registro en `<dir>/bridges.json` (sin definir/vacío = predeterminado de la plataforma) |
| `SOCKETKEEPER_SSH` | Usar otro binario `ssh` de Unix (solo entradas mux antiguas) |
| `SOCKETKEEPER_CLIENT` | Usar otro cliente `socketkeeper-ssh` |
| `SOCKETKEEPER_RELAY_DIR` | Activar el relé de invitado (escenario B) |

### A5. Verifica (resultados esperados)

```mermaid
sequenceDiagram
    participant You as Tú (humano)
    participant App as App de Socketkeeper
    participant MCP as socketkeeper-mcp
    participant Agent as Agente
    participant Srv as Servidor remoto
    You->>App: Desbloquear vault, abrir puente
    App->>Srv: Autenticarse una vez (clave/contraseña)
    App->>App: Convertirse en master de la sesión
    App->>MCP: Publicar bridges.json
    Agent->>MCP: list_bridges
    MCP-->>Agent: [ { label, host, user, transport, ... } ]
    Agent->>MCP: run_command { profile: "<etiqueta>", command: "hostname" }
    MCP->>App: Reutilizar el master vía socket / named pipe
    App->>Srv: hostname
    Srv-->>Agent: exitCode 0 + stdout
    You->>App: Cerrar el puente
    App->>App: Eliminar master, borrar endpoint
    Agent->>MCP: run_command { profile: "<etiqueta>", command: "hostname" }
    MCP-->>Agent: Error — puente cerrado / no encontrado (fail closed)
```

- [ ] `list_bridges` devuelve exactamente los puentes que abriste, ni uno más.
- [ ] `run_command` con `hostname` devuelve código de salida `0` y el hostname del servidor.
- [ ] Después de cerrar el puente en la app, el mismo `run_command` **falla de forma segura**.
- [ ] El comando copiable para el agente también deja de funcionar en una terminal.

El servidor MCP expone exactamente dos herramientas: `list_bridges` y `run_command`. No existe
**ninguna herramienta que abra un puente**, y no puede leer el vault.

---

## Escenario B — ejecución a través de una máquina virtual VMware

Usa este escenario cuando el master del puente debe vivir dentro de una VM invitada de Windows
(por ejemplo, porque solo el invitado tiene la ruta VPN hacia el servidor) mientras tu agente
se ejecuta en el host. **No se instala nada en el invitado**: los binarios portables se ejecutan
desde una copia local y el vault nunca sale del invitado.

![Diagrama de despliegue del relé de invitado en VM (fuente editable draw.io: diagrams/runbook-vm-scenarios.drawio; etiquetas en inglés)](diagrams/runbook-vm-scenarios.drawio.svg)

```mermaid
flowchart TB
    subgraph HOST["Máquina host"]
        HAGENT["Agente (OpenCode)"]
        HMCP["socketkeeper-mcp<br/>env: SOCKETKEEPER_RELAY_DIR"]
        HAGENT --> HMCP
    end
    subgraph SHARE["Carpeta compartida HGFS<br/>= la frontera de confianza"]
        REGR[("registry.json<br/>heartbeat ≤ 2 s")]
        REQD[("requests/req-‹id›.json")]
        RESD[("results/res-‹id›.json")]
    end
    subgraph GUEST["VM invitada Windows en VMware"]
        GAPP["App de Socketkeeper (portable)<br/>el vault se queda en el invitado"]
        GWATCH["socketkeeper-guest.exe<br/>watcher (lanzamiento manual)"]
        GSSH["socketkeeper-ssh.exe<br/>cliente local"]
        GREG[("bridges.json<br/>local del invitado")]
        GAPP --> GREG
        GWATCH -->|"lee"| GREG
        GWATCH -->|"publica / heartbeat"| REGR
        GWATCH -->|"sondea requests/"| REQD
        GWATCH -->|"escribe results/"| RESD
        GWATCH -->|"ejecuta solo a través<br/>del puente ya abierto"| GSSH
        GSSH --> GAPP
    end
    HMCP -->|"publicaciones frescas (≤ 10 s)<br/>fusionadas en list_bridges"| REGR
    HMCP -->|"run_command:<br/>escritura atómica de solicitud"| REQD
    HMCP -->|"sondea el resultado"| RESD
    GAPP -->|"SSH por la VPN del invitado"| SRV["Servidor remoto"]
    classDef share fill:#FEF3C7,stroke:#92400E,stroke-width:2px,color:#451A03
    classDef guest fill:#EDE9FE,stroke:#5B21B6,stroke-width:2px,color:#2E1065
    classDef host fill:#E6F4EA,stroke:#1E6F5C,stroke-width:2px,color:#052E16
    class REGR,REQD,RESD share
    class GAPP,GWATCH,GSSH,GREG guest
    class HAGENT,HMCP host
```

### B1. Prepara la carpeta compartida (lado host, una sola vez)

1. En VMware, comparte una carpeta (por ejemplo `socketkeeper-relay`) con el invitado, con
   lectura y escritura en ambos sentidos. Permanece montada mientras trabajas:
   `Está montada mientras trabajo con la virtual`.
2. Crea tres elementos dentro de ella (el watcher también tolera crearlos, pero crearlos
   antes evita carreras en el primer arranque):

```text
\\vmware-host\Shared Folders\socketkeeper-relay\
├── registry.json        (lo publica el watcher)
├── requests\            (el MCP del host escribe ahí req-<id>.json)
└── results\             (el watcher del invitado escribe ahí res-<id>.json)
```

### B2. Copia el bundle portable dentro del invitado (sin instalar)

1. Copia `portable/Socketkeeper/` (los cuatro archivos `.exe`) a una carpeta **local** dentro
   del invitado, por ejemplo `C:\Socketkeeper\`. Ejecuta desde la copia local, nunca desde la
   propia carpeta compartida, y nunca pongas el vault en la carpeta compartida.
2. Confirma que el invitado puede alcanzar la carpeta compartida en ambos sentidos y que puede
   llegar al servidor SSH (directamente o a través de su VPN).

### B3. En el invitado: desbloquea, crea perfiles y abre el puente

1. Lanza `C:\Socketkeeper\socketkeeper.exe` en el invitado.
2. Crea/desbloquea el vault **del invitado** (los perfiles se crean por separado en el vault
   del invitado; no se sincronizan desde el host).
3. Importa la clave / define el perfil y luego abre el puente. La app del invitado vuelve a
   publicar su `bridges.json` local:

| Modo de lanzamiento del invitado | Ruta del registro del invitado |
|---|---|
| Predeterminado (datos de la plataforma) | `%APPDATA%\com.socketkeeper.app\bridges.json` |
| Portable (`SOCKETKEEPER_DATA_DIR` definida) | `<data dir>\bridges.json` |

### B4. En el invitado: lanza el watcher (a mano, en cada sesión)

```powershell
cd C:\Socketkeeper
.\socketkeeper-guest.exe `
  --relay-dir "\\vmware-host\Shared Folders\socketkeeper-relay" `
  --registry "$env:APPDATA\com.socketkeeper.app\bridges.json"
```

| Flag | Obligatorio | Significado |
|---|---|---|
| `--relay-dir <dir>` | ✅ | Directorio de relé compartido (`registry.json`, `requests/`, `results/`) |
| `--registry <path>` | ✅ | `bridges.json` del invitado publicado por la app del invitado |
| `--poll-ms <n>` | opcional | Intervalo de sondeo en ms (predeterminado `250`) |
| `--client <path>` | opcional | Binario `socketkeeper-ssh` (predeterminado: junto al exe del watcher) |

Si la app del invitado se ejecuta en modo portable, pasa `--registry "<data dir>\bridges.json"`
en su lugar. El watcher vuelve a publicar la lista de puentes del invitado como heartbeat al
menos cada 2 segundos y **falla de forma segura en cuanto desaparece el registro del invitado**
(por ejemplo tras `purge_stale()` al iniciar la app): el acceso del host queda revocado hasta
que se abra un puente de nuevo.

### B5. En el host: apunta el servidor MCP al relé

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

| Variable | Efecto |
|---|---|
| `SOCKETKEEPER_RELAY_DIR` | Fusionar los puentes `guest-relay` en `list_bridges`; enrutar su `run_command` a través de la carpeta compartida |
| `SOCKETKEEPER_DATA_DIR` | Modo portable del host: registro local en `<dir>/bridges.json` (`SOCKETKEEPER_REGISTRY` sigue ganando) |

### B6. Verifica (resultados esperados)

```mermaid
sequenceDiagram
    participant Agent as Agente (host)
    participant MCP as socketkeeper-mcp (host)
    participant Share as Carpeta compartida
    participant Watch as socketkeeper-guest (invitado)
    participant GApp as App de Socketkeeper (invitado)
    participant Srv as Servidor remoto
    Note over GApp,Watch: Invitado: desbloquear, abrir puente, lanzar watcher
    Watch->>Share: registry.json (heartbeat ≤ 2 s)
    Agent->>MCP: list_bridges
    MCP-->>Agent: Puentes del host + puentes del invitado (transport: guest-relay)
    Agent->>MCP: run_command { profile: "Guest staging", command: "hostname" }
    MCP->>Share: Escribir atómicamente requests/req-<id>.json
    Watch->>Share: Sondear requests/ (predeterminado 250 ms)
    Watch->>GApp: Ejecutar vía socketkeeper-ssh local<br/>(solo a través del puente ya abierto)
    GApp->>Srv: hostname
    Srv-->>Watch: exitCode + stdout/stderr (≤ 100 000 bytes)
    Watch->>Share: Escribir results/res-<id>.json, borrar solicitud
    MCP->>Share: Sondear results/
    MCP-->>Agent: exitCode 0 + stdout
    Note over GApp: Tú cierras el puente en el invitado
    GApp->>GApp: Eliminar master, borrar endpoint, el registro se reduce
    Watch->>Share: Republicar (puente ausente) o detener el heartbeat
    Agent->>MCP: run_command { profile: "Guest staging", command: "hostname" }
    MCP-->>Agent: Error fail-closed (sin secretos)
```

- [ ] El `list_bridges` del host incluye el puente del invitado con `transport: "guest-relay"`.
- [ ] Solo se listan las publicaciones del relé **frescas** (publicadas dentro de los últimos 10 segundos).
- [ ] `run_command hostname` devuelve código de salida `0` y el hostname remoto.
- [ ] Los archivos de solicitud/resultado se borran tras completarse; los restos se purgan al iniciar el watcher.
- [ ] Cerrar el puente **en el invitado** hace que la siguiente llamada del host falle de forma segura.
- [ ] Ningún secreto entra nunca en la carpeta compartida: las solicitudes y los resultados solo transportan comando + salida.

Checklist manual completa (completada por el usuario en la VM real, log de la feature L10):
copiar bundle → desbloquear/abrir en el invitado por su VPN → lanzar el watcher → definir
`SOCKETKEEPER_RELAY_DIR` en el host → `list_bridges` → `run_command hostname` → cerrar en el
invitado → confirmar fail-closed.

---

## Revocación (ambos escenarios)

```mermaid
flowchart TD
    Close{Cierras el puente<br/>en la app} --> Kill[Master eliminado]
    Kill --> Del[Socket / named pipe borrado]
    Del --> Repub[bridges.json republicado<br/>puente eliminado]
    Repub --> Fail{El agente llama<br/>a run_command}
    Fail -->|Directo| F1[Error: puente no encontrado / cerrado]
    Fail -->|Relé de invitado| F2[El watcher republica sin él<br/>o el heartbeat se detiene → obsoleto → oculto]
    F2 --> F3[Error: fail-closed, sin secretos]
    classDef stop fill:#B42318,stroke:#6E130D,stroke-width:2px,color:#FFFFFF
    class F1,F3 stop
```

Cerrar es revocar. Un comando copiado, un resultado obsoleto de `list_bridges` o un archivo de
solicitud residual no pueden resucitar el acceso: el master ha desaparecido y el endpoint está
borrado.

---

## Referencia de variables de entorno

| Variable | Usada por | Precedencia / predeterminado |
|---|---|---|
| `SOCKETKEEPER_REGISTRY` | App + MCP | Gana sobre `SOCKETKEEPER_DATA_DIR` |
| `SOCKETKEEPER_DATA_DIR` | App + MCP | Directorio de datos portable; sin definir/vacía/solo espacios conserva el predeterminado de la plataforma |
| `SOCKETKEEPER_RELAY_DIR` | MCP del host | Activa la fusión del transporte `guest-relay` |
| `SOCKETKEEPER_SSH` | MCP (entradas mux antiguas) | Sustituye al cliente OpenSSH de Unix |
| `SOCKETKEEPER_CLIENT` | App / MCP (ruta russh) | Sustituye a `socketkeeper-ssh` |

Constantes del protocolo de relé: heartbeat del registro ≤ 2 s, ventana de frescura del host
10 s, sondeo del watcher predeterminado 250 ms, límite de captura de salida 100 000 bytes, las
solicitudes llevan caducidad (`expiresAtMs`) e id de sesión; las solicitudes ajenas, caducadas y
duplicadas se rechazan.

---

## Resolución de problemas

| Síntoma | Causa probable | Solución |
|---|---|---|
| El canal/puente nunca aparece en `list_bridges` | El MCP lee el registro equivocado | Comprueba la precedencia: `SOCKETKEEPER_REGISTRY` > `SOCKETKEEPER_DATA_DIR` > predeterminado de la plataforma; reinicia el servidor MCP tras cambiar el entorno |
| Falta el puente del invitado en el host | Publicación del relé obsoleta (> 10 s) o watcher caído | Confirma que `socketkeeper-guest` está en ejecución en el invitado y que el mtime de `registry.json` es fresco; revisa la ortografía de la ruta `SOCKETKEEPER_RELAY_DIR` (`\\vmware-host\Shared Folders\…`) |
| `run_command` expira en modo relé | El watcher no está sondeando, o el resultado se perdió | Verifica que el invitado puede escribir en `results\`; que el `--relay-dir` del invitado coincide exactamente con el entorno del host; subir `--poll-ms` **no** es la solución: busca un watcher muerto |
| Una llamada del host tiene éxito cuando debería estar revocada | El puente sigue abierto en la app del invitado | Ciérralo en la app del **invitado** (allí vive el master); la configuración del host no puede revocarlo |
| El watcher sigue publicando 0 puentes | Desapareció el registro del invitado (`purge_stale()` al iniciar la app del invitado) | Es fail-closed por diseño: vuelve a abrir el puente en la app del invitado; el watcher lo detecta en un heartbeat |
| La app portable abre `ERR_CONNECTION_REFUSED` / `localhost:5173` | El binario de la app se compiló con un simple `cargo build --release` | Recompila con `npm run tauri build -- --no-bundle` y vuelve a copiar `socketkeeper.exe` |
| Windows: `getsockname failed: Not a socket` | El OpenSSH nativo de Win32 no puede multiplexar | Los builds de Windows usan el transporte `russh` mantenido por la app detrás de un named pipe; la ruta mux ya no se usa en producción |
| El comando del agente falla porque no encuentra `socketkeeper-ssh` | El binario cliente no está junto a la app ni al MCP | Compílalo (`cargo build --release --manifest-path src-tauri/Cargo.toml --bin socketkeeper-ssh`), cópialo junto a la app (macOS: `Socketkeeper.app/Contents/MacOS/`) o al MCP, o define `SOCKETKEEPER_CLIENT` |
| Abrir falla con `agent authentication is not supported on this transport` | El perfil usa autenticación por agente SSH | Usa un perfil con llave o contraseña guardada; el transporte russh no admite autenticación por agente |
| `socketkeeper-ssh --help` da error | El cliente no tiene flag `--help` | Es lo esperado: imprime el uso por stderr. Usa `--endpoint <endpoint> --ping` para sondear un puente |
| La carpeta compartida funciona en un solo sentido | El montaje HGFS no está habilitado en ambos sentidos en los ajustes de VMware | Habilita el recurso compartido con lectura/escritura tanto en los ajustes de la VM como en VMware Tools del invitado |
| Quedan `req-*.json` tras un timeout | El MCP expiró antes de que respondiera el watcher | Inofensivo pero ruidoso: el watcher purga los restos al iniciar y rechaza ids caducados/duplicados; borra los archivos obsoletos manualmente si hace falta |

---

## Orden de apagado

| Paso | Directo (A) | Relé de invitado en VM (B) |
|---|---|---|
| 1 | Cierra los puentes en la app (o bloquea el vault: bloquear cierra todos los puentes) | Cierra los puentes en la app del **invitado** |
| 2 | Detén la sesión del agente / el servidor MCP | Detén el watcher del invitado (`Ctrl+C` en su consola) |
| 3 | Confirma que `run_command` falla de forma segura | Confirma que el `list_bridges` del host ya no muestra el puente del invitado, luego detén el servidor MCP |
| 4 | — | Desmonta/deshabilita la carpeta compartida solo después de detener el watcher |

## Siguientes pasos

- Internos detallados (criptografía del vault, transportes, protocolos de red, invariantes de
  seguridad): [ARCHITECTURE-AND-OPERATIONS.es.md](ARCHITECTURE-AND-OPERATIONS.es.md)
- Convenciones del repositorio y trampas ya pagadas: `AGENTS.md` en la raíz del repositorio.
