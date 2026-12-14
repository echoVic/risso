<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

# Risso Agent

Antes Orca. Las instalaciones existentes se pueden migrar en el primer inicio. Consulta [Migrar desde Orca](#migrar-desde-orca).

Risso Agent es un agente de programación nativo para DeepSeek, diseñado para tu terminal.

Dale una tarea a Risso Agent y leerá el código, editará archivos, ejecutará comandos,
verificará el resultado y seguirá trabajando hasta terminar o necesitar tu decisión.
Usa la TUI para trabajo interactivo o `risso exec` para scripts y CI. Risso está
escrito en Rust, se ejecuta localmente y usa la licencia MIT.

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **Nombre.** Risso Agent no está relacionado con otros proyectos llamados "Orca", incluidos el orquestador de agentes de escritorio stablyai/orca, el paquete `orca` de Plotly y el lector de pantalla GNOME Orca. Este repositorio es el agente de programación de terminal nativo para DeepSeek en [rissoagent.dev](https://rissoagent.dev/).

[Sitio web](https://rissoagent.dev/) · [Cambios](https://rissoagent.dev/changelog/) · [Versiones](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

## Instalación

```bash
npm i -g @blade-ai/risso
```

También puedes instalar directamente el binario nativo:

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

En Windows PowerShell:

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

Al actualizar una instalación existente de Orca con un instalador nativo, se conserva el comando `orca` para ejecutar Risso. Para omitir el alias, configura `RISSO_NO_ORCA_ALIAS=1` antes de ejecutar el instalador.

Desde el directorio de un proyecto, configura su sandbox restringido con:

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

El paquete npm es compatible con macOS, Linux y Windows en ARM64 y x64. También hay
archivos precompilados en [GitHub Releases](https://github.com/echoVic/risso/releases/latest).

## Migrar desde Orca

En el primer inicio interactivo tras actualizar, elige **Migrate now** cuando aparezca el aviso. Risso mueve el directorio de datos predeterminado `~/.orca` a `~/.risso`, con la configuración, las credenciales, las sesiones, el historial, las tareas, los objetivos y la memoria. `~/.orca` queda como enlace de compatibilidad. Si defines `RISSO_HOME` u `ORCA_HOME`, se sigue usando el directorio indicado.

Ejecuta `risso migrate` para iniciar la migración manualmente, continuar una migración interrumpida o reparar un directorio ya migrado. Usa `risso migrate --dry-run` para previsualizar los cambios y `risso migrate --rollback` para devolver el directorio predeterminado a su ubicación anterior. Usa `risso migrate --yes` para migrar desde un script.

Sin una ruta explícita, `<home>` es `~/.risso` una vez que Risso lo haya creado o migrado. En los demás casos, se usa `~/.orca` mientras resuelva a un directorio distinto del enlace de compatibilidad de Risso, y luego `~/.risso`. `RISSO_HOME` tiene prioridad sobre `ORCA_HOME`, que solo se consulta si la primera variable no está definida. Un valor en blanco selecciona la ruta predeterminada.

Si `~/.risso` contiene archivos pero todavía no es el directorio de Risso, la migración los integra en el directorio de Orca antes de moverlo. Si `~/.risso` ya es el directorio de Risso y un Orca antiguo creó un directorio real en `~/.orca`, los datos de Orca se integran en el de Risso. Para cada ruta en conflicto se conserva la versión que ya estaba en uso y se indica dónde quedó la otra en `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`. La reversión conserva esa copia. Si un archivo o un enlace no compatible bloquea `~/.risso`, cierra Risso y mueve a un lugar seguro los archivos o enlaces que bloquean la ruta. Si el directorio no se puede leer, corrige sus permisos antes de reintentar.

Si todavía tienes el paquete puente de npm, ejecuta `orca migrate`. `--rollback` registra que descartaste el aviso de migración al iniciar. Para volver a la versión 0.5.x en npm, ejecuta primero `orca migrate --rollback` o `risso migrate --rollback`, según el comando que tengas disponible. Luego ejecuta `npm install -g @blade-ai/orca@0.5`. Si quieres evitar que 0.5.x vuelva a ofrecer la actualización al puente, configura `update_check = false` en `~/.orca/config.toml`.

Si eliges **Migrate now** al iniciar con el puente de npm, Risso inicia el cambio de paquete cuando termina la migración. En macOS y Linux, al completar el cambio, muestra «Done. Start Risso with `risso`.» y sale. En Windows, muestra «Upgrade started.» y el instalador termina en la misma ventana después de que Risso sale. Mantén abierta la ventana hasta que npm muestre el resultado y luego ejecuta `risso`. `orca migrate` conserva el paquete npm. Para cambiarlo manualmente, ejecuta los dos comandos de abajo en orden.

Si instalaste Orca 0.5.x en Windows con el instalador independiente, ejecuta `irm https://rissoagent.dev/install.ps1 | iex` en PowerShell para actualizar. La actualización que ofrece Orca 0.5.x podría no iniciar el nuevo instalador.

Si instalaste Orca 0.5.x con npm, usa los comandos de cambio de paquete de abajo para actualizar. Si queda un binario de 0.5.x, aún puede ejecutarse a través del enlace de compatibilidad. Elimínalo después de actualizar.

Si tu proyecto solo tiene `.orca/`, los nuevos archivos del proyecto se siguen guardando ahí. Renombra la carpeta a `.risso/` para cambiar.

- En 0.6.x, las variables `RISSO_*` tienen prioridad y las `ORCA_*` se siguen leyendo como alternativa.
- Usa `.risso/` para el estado del proyecto. Risso sigue leyendo `.orca/` por compatibilidad.
- El alias `orca` de los instaladores nativos y del paquete puente de npm funciona durante toda la serie 0.6.x. Para scripts nuevos, usa `risso`.
- Para cambiar de paquete de npm manualmente, instala primero el nuevo. Al quitar el paquete puente también se elimina el alias `orca` que proporciona.

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
```

## Uso

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # abrir la TUI
risso exec "corrige la prueba que falla"   # ejecutar sin interfaz
risso exec --verifier "cargo test" "corrígelo" # verificar antes de terminar
risso --mode=acp                           # conectar un cliente ACP
```

En Windows PowerShell, configura la clave con
`$env:DEEPSEEK_API_KEY = "sk-..."`; los comandos `risso` son los mismos.

En la TUI, `@` busca archivos, Skills, Plugins y MCP Resources. Usa `/plan`
para planificación de solo lectura, `/goal` para un objetivo persistente, `/tasks`
para mostrar el dock de tareas con el trabajo en segundo plano, `/agents` para abrir
el Agent Workspace y `/recap` para resumir la sesión. Las llamadas a herramientas
que requieren aprobación aparecen en el lugar del campo de entrada, y `Shift+Tab`
cambia el modo de aprobación. `/trust` decide si Risso carga la configuración y las
instrucciones del proyecto; no cambia el sandbox del sistema operativo. Consulta la
[guía de la Terminal UI](https://rissoagent.dev/docs/#terminal-ui) (en inglés y chino)
para ver la pantalla y todas las teclas.

### Usar Risso desde Pilion Browser

[Pilion Browser](https://github.com/echoVic/pilion-browser) es un navegador de escritorio que funciona como cliente ACP. El preajuste integrado **Orca** reenvía `DEEPSEEK_API_KEY` y expone sus propias pestañas a Risso como herramientas MCP (`browser_snapshot`, `browser_screenshot`, navegar, hacer clic, escribir), con aprobación previa a cada acción y control humano. Los instaladores para macOS, Windows y Linux están en la [página de versiones de Pilion](https://github.com/echoVic/pilion-browser/releases).

Si `orca` está disponible, el preajuste **Orca** ejecuta `orca --mode=acp`. Puedes conservar ese alias al actualizar Orca con un instalador nativo. El paquete `@blade-ai/risso` solo instala `risso`, y el cambio de paquete con npm descrito arriba elimina el puente `@blade-ai/orca`. Después del cambio, agrega un comando local personalizado para `risso --mode=acp` en la configuración de Agent de Pilion. Escribe `risso` (o su ruta absoluta) como comando y `["--mode=acp"]` como argumentos.

Si no encuentra `orca`, el preajuste instala y ejecuta su propia versión fija `@blade-ai/orca@0.4.31`, una versión anterior que usa `~/.orca`. Después del cambio, usa el comando personalizado de arriba para ejecutar `risso`. El comando personalizado recibe solo las variables de entorno que Pilion permite, sin la clave de API. Guarda la clave de API en `<home>/auth.json` o configúrala en el campo env del comando.

## Funciones principales

- Usa directamente la semántica de razonamiento y herramientas de DeepSeek, con
  streaming SSE, prompts compatibles con caché de prefijos, gestión automática
  del contexto y reintentos.
- Lee, busca, edita y escribe código; ejecuta comandos de shell y verifica el
  resultado con el comando que elijas.
- Controla acciones de riesgo con `suggest`, `auto-edit` dentro del sandbox,
  `full-auto` con acceso total, `plan` de solo lectura y confianza por carpeta.
- Guarda el historial local con reanudación, bifurcación, búsqueda, cambio de
  nombre, archivo y compresión.
- Ejecuta objetivos persistentes sin un límite fijo de turnos, subagentes y
  workflows de JavaScript para tareas que requieren continuidad o trabajo paralelo.
- Carga instrucciones, Skills, Plugins, herramientas personalizadas y recursos
  MCP después de confiar en el workspace.
- Ofrece contratos JSONL, app-server y Agent Client Protocol (ACP) estables
  para editores, harnesses y CI.

La prioridad de configuración es: argumentos de CLI, variables de entorno,
archivos de configuración y valores predeterminados. Ejecuta `risso --help` o
`risso exec --help` para ver todos los comandos. La configuración del usuario
está en `<home>/config.toml`; los proyectos de confianza también pueden incluir
`.risso/config.toml`, `AGENTS.md`, reglas, Skills y workflows.

Más información:

- [Persistent Goal Mode](docs/goal-mode.md)
- [Contrato del harness y app-server](docs/harness-contract.md)
- [Diseño de workflows dinámicos](docs/claude-code-workflow-parity.md)
- [Hoja de ruta de producción](docs/production-roadmap.md)

## Comunidad

- Grupo de QQ: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## Contribuciones

Lee [CONTRIBUTING.md](CONTRIBUTING.md) antes de contribuir. Abre primero un Issue
para cambios grandes o que puedan afectar la compatibilidad.

- [Reportar un error](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [Proponer una función](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [Obtener ayuda](SUPPORT.md)
- [Reportar una vulnerabilidad](SECURITY.md)

## Licencia

[MIT](LICENSE)
