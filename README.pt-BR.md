<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

# Risso Agent

Antes chamado Orca. As instalações existentes podem ser migradas na primeira execução. Veja [Migrar do Orca](#migrar-do-orca).

O Risso Agent é um agente de programação nativo para DeepSeek, feito para o seu terminal.

Dê uma tarefa ao Risso Agent e ele lerá o código, editará arquivos, executará comandos,
verificará o resultado e continuará trabalhando até concluir ou precisar da sua
decisão. Use a TUI para trabalho interativo ou `risso exec` para scripts e CI.
O Risso é escrito em Rust, executa localmente e usa a licença MIT.

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **Nome.** O Risso Agent não tem relação com outros projetos chamados "Orca", incluindo o orquestrador de agentes de desktop stablyai/orca, o pacote `orca` da Plotly e o leitor de tela GNOME Orca. Este repositório é o agente de programação de terminal nativo para DeepSeek em [rissoagent.dev](https://rissoagent.dev/).

[Site](https://rissoagent.dev/) · [Alterações](https://rissoagent.dev/changelog/) · [Versões](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

## Instalação

```bash
npm i -g @blade-ai/risso
```

Você também pode instalar o binário nativo diretamente:

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

No Windows PowerShell:

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

Ao atualizar uma instalação existente do Orca com um instalador nativo, o comando `orca` continua disponível para executar o Risso. Para pular a criação do alias, defina `RISSO_NO_ORCA_ALIAS=1` antes de executar o instalador.

No diretório de um projeto, configure o sandbox restrito com:

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

O pacote npm oferece suporte a macOS, Linux e Windows em ARM64 e x64. Arquivos
pré-compilados também estão disponíveis no [GitHub Releases](https://github.com/echoVic/risso/releases/latest).

## Migrar do Orca

Na primeira execução interativa após a atualização, escolha **Migrate now** quando a opção aparecer. O Risso move o diretório de dados padrão de `~/.orca` para `~/.risso`, incluindo configurações, credenciais, sessões, histórico, tarefas, metas e memória. `~/.orca` permanece como um link de compatibilidade. Se você definiu `RISSO_HOME` ou `ORCA_HOME`, o diretório indicado continua em uso.

Execute `risso migrate` para migrar manualmente, retomar uma migração interrompida ou reparar um diretório já migrado. Use `risso migrate --dry-run` para ver as mudanças e `risso migrate --rollback` para devolver o diretório padrão ao local anterior. Use `risso migrate --yes` para migrar em um script.

Sem um caminho explícito, `<home>` é `~/.risso` assim que o Risso o cria ou migra. Caso contrário, usa `~/.orca` enquanto resolver para um diretório diferente do link de compatibilidade do Risso e `~/.risso` quando isso não ocorrer. O Risso só consulta `ORCA_HOME` se `RISSO_HOME` não estiver definida. Um valor em branco seleciona o caminho padrão.

Se `~/.risso` contiver arquivos sem ainda ser o diretório do Risso, a migração os incorpora ao diretório do Orca antes de movê-lo. Se `~/.risso` já for o diretório do Risso e um Orca antigo tiver criado um diretório real em `~/.orca`, os dados do Orca são incorporados ao Risso. Em cada conflito, vale a versão do diretório em uso. O comando lista cada caminho relativo em conflito e guarda os itens em `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`, e a reversão preserva o backup. Se um arquivo ou link incompatível bloquear `~/.risso`, feche o Risso e mova arquivos ou links que bloqueiam o caminho para um local seguro. Se não for possível ler o diretório, corrija as permissões antes de tentar novamente.

Se você ainda usa o pacote de transição do npm, execute `orca migrate`. `--rollback` registra que você dispensou o aviso de migração na inicialização. Para voltar à série 0.5.x no npm, primeiro execute `orca migrate --rollback` ou `risso migrate --rollback`, conforme o comando disponível. Depois execute `npm install -g @blade-ai/orca@0.5`. Para que a série 0.5.x deixe de oferecer a atualização para o pacote de transição, defina `update_check = false` em `~/.orca/config.toml`.

Se você iniciar pelo pacote de transição do npm e escolher **Migrate now**, o Risso inicia a troca de pacote quando a migração termina com sucesso. No macOS e no Linux, depois da troca, ele exibe “Done. Start Risso with `risso`.” e encerra. No Windows, ele exibe “Upgrade started.” e o instalador termina na mesma janela depois que o Risso encerra. Mantenha a janela aberta até o npm exibir o resultado e depois execute `risso`. `orca migrate` mantém o pacote npm atual. Para trocá-lo manualmente, execute os dois comandos abaixo em ordem.

Se você instalou o Orca 0.5.x no Windows com o instalador independente, execute `irm https://rissoagent.dev/install.ps1 | iex` no PowerShell para atualizar. A atualização oferecida pelo Orca 0.5.x pode não iniciar o novo instalador.

Se você instalou o Orca 0.5.x pelo npm, use os comandos de troca de pacote abaixo para atualizar. Um binário 0.5.x que ficou instalado ainda pode ser executado pelo link de compatibilidade. Remova-o após a atualização.

Se o projeto só tem `.orca/`, os novos arquivos do projeto continuam sendo gravados nessa pasta. Para mudar, renomeie a pasta para `.risso/`.

- Na série 0.6.x, as variáveis `RISSO_*` têm prioridade e as `ORCA_*` continuam sendo lidas como alternativa.
- Use `.risso/` para o estado do projeto. O Risso continua lendo `.orca/` por compatibilidade.
- O alias `orca` dos instaladores nativos e do pacote de transição do npm funciona em toda a série 0.6.x. Em scripts novos, use `risso`.
- Para trocar de pacote npm manualmente, instale primeiro o novo. Remover o pacote de transição também remove o alias `orca` que ele fornece.

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
```

## Uso

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # abrir a TUI
risso exec "corrija o teste com falha"      # executar sem interface
risso exec --verifier "cargo test" "corrija" # verificar antes de concluir
risso --mode=acp                           # conectar um cliente ACP
```

No Windows PowerShell, defina a chave com
`$env:DEEPSEEK_API_KEY = "sk-..."`; os comandos `risso` são os mesmos.

Na TUI, `@` pesquisa arquivos, Skills, Plugins e MCP Resources. Use `/plan`
para planejamento somente leitura, `/goal` para um objetivo persistente, `/tasks`
para mostrar o dock de tarefas com o trabalho em segundo plano, `/agents` para abrir
o Agent Workspace e `/recap` para resumir a sessão. Chamadas de ferramenta que
precisam de aprovação aparecem no lugar do campo de entrada, e `Shift+Tab` alterna
o modo de aprovação. `/trust` decide se o Risso carrega a configuração e as
instruções do projeto; ele não altera o sandbox do sistema operacional. Veja o
[guia da Terminal UI](https://rissoagent.dev/docs/#terminal-ui) (em inglês e chinês)
para a tela e todas as teclas.

### Usar o Risso a partir do Pilion Browser

[Pilion Browser](https://github.com/echoVic/pilion-browser) é um navegador de desktop que funciona como cliente ACP. A predefinição integrada **Orca** encaminha `DEEPSEEK_API_KEY` e expõe as próprias abas ao Risso como ferramentas MCP (`browser_snapshot`, `browser_screenshot`, navegar, clicar, digitar), com aprovação antes de cada ação e transferência para o humano. Os instaladores para macOS, Windows e Linux estão na [página de versões do Pilion](https://github.com/echoVic/pilion-browser/releases).

Quando `orca` está disponível, a predefinição **Orca** executa `orca --mode=acp`. Uma atualização do Orca pelo instalador nativo pode manter esse alias. O pacote `@blade-ai/risso` instala apenas `risso`, e a troca de pacote npm descrita acima remove o pacote de transição `@blade-ai/orca`. Depois da troca, adicione um comando local personalizado para `risso --mode=acp` nas configurações de Agent do Pilion. Use `risso` (ou seu caminho absoluto) como comando e `["--mode=acp"]` como argumentos.

Se o comando `orca` não estiver disponível, a predefinição instala e executa sua própria versão fixa `@blade-ai/orca@0.4.31`, uma versão antiga que usa `~/.orca`. Depois da troca, execute `risso` com o comando personalizado acima. O comando personalizado recebe apenas as variáveis de ambiente permitidas pelo Pilion, sem a chave de API. Guarde a chave de API em `<home>/auth.json` ou defina-a no campo env do comando.

## Principais recursos

- Usa diretamente a semântica de raciocínio e ferramentas do DeepSeek, com
  streaming SSE, prompts compatíveis com cache de prefixo, gerenciamento
  automático de contexto e novas tentativas.
- Lê, pesquisa, edita e escreve código; executa comandos shell e verifica o
  resultado com um comando escolhido por você.
- Controla ações de risco com `suggest`, `auto-edit` dentro do sandbox,
  `full-auto` com acesso total, `plan` somente leitura e confiança por pasta.
- Salva o histórico local com retomada, bifurcação, pesquisa, renomeação,
  arquivamento e compactação.
- Executa objetivos persistentes sem limite fixo de turnos, subagentes e
  workflows JavaScript para tarefas que exigem continuidade ou trabalho paralelo.
- Carrega instruções, Skills, Plugins, ferramentas personalizadas e recursos MCP
  depois que o workspace é considerado confiável.
- Fornece contratos JSONL, app-server e Agent Client Protocol (ACP) estáveis
  para editores, harnesses e CI.

A prioridade de configuração é: argumentos da CLI, variáveis de ambiente,
arquivos de configuração e valores padrão. Execute `risso --help` ou
`risso exec --help` para ver todos os comandos. A configuração do usuário fica
em `<home>/config.toml`; projetos confiáveis também podem fornecer
`.risso/config.toml`, `AGENTS.md`, regras, Skills e workflows.

Mais detalhes:

- [Persistent Goal Mode](docs/goal-mode.md)
- [Contrato do harness e app-server](docs/harness-contract.md)
- [Design de workflows dinâmicos](docs/claude-code-workflow-parity.md)
- [Roadmap de produção](docs/production-roadmap.md)

## Comunidade

- Grupo QQ: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## Como contribuir

Leia [CONTRIBUTING.md](CONTRIBUTING.md) antes de contribuir. Abra primeiro uma
Issue para alterações grandes ou que possam afetar a compatibilidade.

- [Relatar um bug](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [Sugerir um recurso](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [Obter ajuda](SUPPORT.md)
- [Relatar uma vulnerabilidade](SECURITY.md)

## Licença

[MIT](LICENSE)
