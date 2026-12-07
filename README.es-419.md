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

Desde el directorio de un proyecto, configura su sandbox restringido con:

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

El paquete npm es compatible con macOS, Linux y Windows en ARM64 y x64. También hay
archivos precompilados en [GitHub Releases](https://github.com/echoVic/risso/releases/latest).

## Migrar desde Orca

En el primer inicio interactivo tras actualizar, elige **Migrate now** cuando aparezca el aviso. Risso mueve el directorio de datos predeterminado `~/.orca` a `~/.risso`, con la configuración, las credenciales, las sesiones, el historial, las tareas, los objetivos y la memoria. `~/.orca` queda como enlace de compatibilidad. Si defines `RISSO_HOME` u `ORCA_HOME`, se sigue usando el directorio indicado.

Ejecuta `risso migrate` para iniciar la migración manualmente, continuar una migración interrumpida o reparar un directorio ya migrado. Usa `risso migrate --dry-run` para previsualizar los cambios y `risso migrate --rollback` para devolver el directorio predeterminado a su ubicación anterior.

If you still have the npm bridge, only `orca` is available until you switch packages, so run `orca migrate`. After `--rollback`, the startup offer does not return. To go back to the 0.5.x npm package, install `@blade-ai/orca@0.5` because `@blade-ai/orca@latest` is now the bridge. If both homes exist, close Risso, rename `~/.risso` (for example to `~/.risso.bak`), run `risso migrate`, then copy back anything you need.

- En 0.6.x, las variables `RISSO_*` tienen prioridad y las `ORCA_*` se siguen leyendo como alternativa.
- Usa `.risso/` para el estado del proyecto. Risso sigue leyendo `.orca/` por compatibilidad.
- El alias `orca` de los instaladores nativos y del paquete puente de npm funciona durante toda la serie 0.6.x. Para scripts nuevos, usa `risso`.
- Para cambiar de paquete de npm manualmente, instala primero el nuevo. Al quitar el paquete puente también se elimina el alias `orca` que proporciona.

```sh
npm install -g @blade-ai/risso@0.6 && npm uninstall -g @blade-ai/orca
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

[Pilion Browser](https://github.com/echoVic/pilion-browser) es un navegador de escritorio que funciona como cliente ACP. El preajuste reenvía `DEEPSEEK_API_KEY` y expone sus propias pestañas a Risso como herramientas MCP (`browser_snapshot`, `browser_screenshot`, navegar, hacer clic, escribir), con aprobación previa a cada acción y control humano. Los instaladores para macOS, Windows y Linux están en la [página de versiones de Pilion](https://github.com/echoVic/pilion-browser/releases).

El preajuste **Orca** sigue ejecutando `orca --mode=acp`. Requiere el comando `orca`, que los instaladores nativos crean como alias. El paquete `@blade-ai/risso` solo instala `risso`, y el cambio de paquete con npm descrito arriba elimina el puente `@blade-ai/orca`. Después del cambio, agrega un comando local personalizado para `risso --mode=acp` en la configuración de Agent de Pilion. Escribe `risso` (o su ruta absoluta) como comando y `["--mode=acp"]` como argumentos. Without an `orca` command, Pilion's Orca preset installs and runs its own pinned `@blade-ai/orca@0.4.31`, an older Orca that uses `~/.orca`. After switching, use a custom command that runs `risso`. A custom command gets Pilion's environment allowlist, not the API key. Keep the key in `<home>/auth.json`, or set it in the command's env field.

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
está en `~/.risso/config.toml`; los proyectos de confianza también pueden incluir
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
