<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

# Risso Agent

이전 이름은 Orca입니다. 기존 설치는 처음 실행할 때 이전할 수 있습니다. [Orca에서 마이그레이션](#orca에서-마이그레이션)을 참고하세요.

Risso Agent는 터미널을 위한 DeepSeek 네이티브 코딩 에이전트입니다.

Risso Agent에 작업을 주면 코드를 읽고, 파일을 수정하고, 명령을 실행하고, 결과를 검증한 뒤
작업이 끝나거나 사용자의 판단이 필요할 때까지 계속 진행합니다. 대화형 작업에는 TUI를,
스크립트와 CI에는 `risso exec`를 사용할 수 있습니다. Risso는 Rust로 작성되었으며
로컬에서 실행되고 MIT 라이선스로 제공됩니다.

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **이름에 관하여.** Risso Agent는 "Orca"라는 이름의 다른 프로젝트와 무관합니다. 여기에는 stablyai/orca 데스크톱 에이전트 오케스트레이터, Plotly의 `orca` 패키지, GNOME Orca 화면 낭독기가 포함됩니다. 이 저장소는 [rissoagent.dev](https://rissoagent.dev/)의 DeepSeek 네이티브 터미널 코딩 에이전트입니다.

[웹사이트](https://rissoagent.dev/) · [변경 기록](https://rissoagent.dev/changelog/) · [릴리스](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

## 설치

```bash
npm i -g @blade-ai/risso
```

네이티브 바이너리를 직접 설치할 수도 있습니다.

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

Windows PowerShell에서는 다음을 사용합니다.

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

네이티브 설치 프로그램으로 기존 Orca를 업그레이드하면 Risso를 실행하는 `orca` 명령이 유지됩니다. 별칭을 만들지 않으려면 설치 프로그램을 실행하기 전에 `RISSO_NO_ORCA_ALIAS=1`을 설정하세요.

프로젝트 디렉터리에서 제한된 샌드박스 capability를 설정합니다.

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

npm 패키지는 macOS, Linux, Windows의 ARM64 및 x64를 지원합니다. 미리 빌드된 파일은
[GitHub Releases](https://github.com/echoVic/risso/releases/latest)에서도 받을 수 있습니다.

## Orca에서 마이그레이션

업데이트 후 처음 대화형으로 실행할 때 안내가 표시되면 **Migrate now**를 선택하세요. Risso는 설정, 자격 증명, 세션, 기록, 작업, 목표, 메모리가 들어 있는 기본 데이터 디렉터리를 `~/.orca`에서 `~/.risso`로 옮깁니다. `~/.orca`는 호환 링크로 남습니다. `RISSO_HOME`이나 `ORCA_HOME`을 명시했다면 지정한 디렉터리를 계속 사용합니다.

`risso migrate`로 수동 이전을 시작하거나, 중단된 이전을 계속하거나, 이전된 디렉터리를 복구할 수 있습니다. `risso migrate --dry-run`으로 변경 사항을 미리 확인하고 `risso migrate --rollback`으로 기본 디렉터리를 원래 위치로 되돌릴 수 있습니다. 스크립트에서 마이그레이션할 때는 `risso migrate --yes`를 사용하세요.

별도 지정이 없으면 `<home>`은 Risso가 생성하거나 이전한 `~/.risso`, Risso 호환 링크가 아닌 디렉터리로 해석되는 `~/.orca`, 마지막으로 `~/.risso` 순으로 정해집니다. `RISSO_HOME`이 설정되지 않은 경우에만 `ORCA_HOME`을 확인하며 값이 공백이면 기본 경로를 사용합니다.

표시가 없는 `~/.risso`에 파일이 있으면 이전 과정에서 먼저 Orca 홈으로 병합한 뒤 옮깁니다. `~/.risso`가 이미 Risso 홈이고 이전 버전 Orca가 `~/.orca`에 실제 디렉터리를 만들었다면 Orca 데이터를 Risso 홈으로 병합합니다. 경로가 겹치면 사용 중인 홈의 파일을 유지하고, 충돌한 상대 경로를 하나씩 출력하고, 충돌한 항목은 `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]`에 보관합니다. 롤백해도 백업은 남습니다. 파일이나 지원되지 않는 링크가 `~/.risso`를 가로막으면 Risso를 종료하고 해당 항목을 안전한 위치로 옮기세요. 디렉터리를 읽을 수 없다면 권한을 수정한 뒤 다시 시도하세요.

npm 브리지 패키지를 사용 중이라면 `orca migrate`를 실행하세요. `--rollback`은 시작 시 마이그레이션 안내를 다시 표시하지 않도록 기록합니다. npm에서 0.5.x로 돌아가려면 먼저 `orca migrate --rollback` 또는 `risso migrate --rollback` 중 현재 쓸 수 있는 명령을 실행하세요. 그런 다음 `npm install -g @blade-ai/orca@0.5`를 실행하세요. 0.5.x에서 브리지로 다시 업데이트하라는 안내를 끄려면 `~/.orca/config.toml`에 `update_check = false`를 설정하세요.

npm 브리지로 실행한 뒤 **Migrate now**를 선택하면 마이그레이션이 성공한 후 패키지 전환을 시작합니다. macOS와 Linux에서는 전환이 끝나면 “Done. Start Risso with `risso`.”를 표시하고 종료합니다. Windows에서는 “Upgrade started.”가 표시되며, Risso가 종료된 뒤에도 같은 창에서 설치 프로그램이 전환을 완료합니다. npm이 결과를 출력할 때까지 창을 열어 두고, 그다음 `risso`를 실행하세요. `orca migrate`를 실행하면 npm 패키지는 그대로 유지됩니다. 직접 전환하려면 아래 명령 두 개를 순서대로 실행하세요.

Windows에서 독립 실행형 설치 프로그램으로 Orca 0.5.x를 설치했다면 PowerShell에서 `irm https://rissoagent.dev/install.ps1 | iex`를 실행해 업그레이드하세요. Orca 0.5.x에서 제공하는 업데이트는 새 설치 프로그램을 시작하지 못할 수 있습니다.

npm으로 Orca 0.5.x를 설치했다면 아래의 전환 명령으로 업그레이드하세요. 남아 있는 0.5.x 바이너리는 호환 링크를 통해 계속 실행될 수 있으므로 업그레이드 후 제거하세요.

프로젝트에 `.orca/`만 있으면 새 프로젝트 파일도 그곳에 저장됩니다. 전환하려면 폴더 이름을 `.risso/`로 바꾸세요.

- 0.6.x에서는 `RISSO_*` 환경 변수가 우선하며, 설정되지 않은 경우 `ORCA_*`도 읽습니다.
- 프로젝트 상태에는 `.risso/`를 사용하세요. 호환성을 위해 `.orca/`도 계속 읽습니다.
- 네이티브 설치 프로그램과 npm 브리지 패키지가 제공하는 `orca` 별칭은 0.6.x 동안 사용할 수 있습니다. 새 스크립트에는 `risso`를 사용하세요.
- npm 패키지를 수동으로 바꾸려면 새 패키지를 먼저 설치하세요. 브리지 패키지를 제거하면 해당 `orca` 별칭도 제거됩니다.

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
```

## 사용법

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # TUI 열기
risso exec "실패한 테스트 수정"              # 헤드리스 실행
risso exec --verifier "cargo test" "수정하기" # 완료 전 검증
risso --mode=acp                           # ACP 클라이언트 연결
```

Windows PowerShell에서는 `$env:DEEPSEEK_API_KEY = "sk-..."`로 키를 설정합니다.
이후 `risso` 명령은 동일합니다.

TUI에서 `@`로 파일, Skills, Plugins, MCP Resources를 검색할 수 있습니다.
`/plan`은 읽기 전용 계획, `/goal`은 지속 목표, `/tasks`는 백그라운드 작업을 보여 주는
작업 dock, `/agents`는 Agent Workspace, `/recap`은 세션 요약입니다. 승인이 필요한 도구
호출은 입력창 자리에 표시되며, `Shift+Tab`으로 승인 모드를 전환합니다. `/trust`는
프로젝트 설정과 지침을 불러올지 결정하며 OS 샌드박스는 바꾸지 않습니다. 화면과 키 조작은
[Terminal UI 가이드](https://rissoagent.dev/docs/#terminal-ui)(영어·중국어)를 참고하세요.

### Pilion Browser에서 Risso 사용하기

[Pilion Browser](https://github.com/echoVic/pilion-browser)는 ACP 클라이언트로 동작하는 데스크톱 브라우저입니다. 기본 제공 **Orca** 프리셋은 `DEEPSEEK_API_KEY`를 전달하며, 자신의 탭을 MCP 도구(`browser_snapshot`, `browser_screenshot`, 이동, 클릭, 입력)로 Risso에 노출합니다. 실행 전 승인과 사람 인계도 지원합니다. macOS, Windows, Linux 설치 파일은 [Pilion 릴리스 페이지](https://github.com/echoVic/pilion-browser/releases)에서 받을 수 있습니다.

`orca` 명령을 사용할 수 있으면 기본 **Orca** 프리셋은 `orca --mode=acp`를 실행합니다. 네이티브 설치 프로그램으로 Orca를 업그레이드하면 이 별칭을 유지할 수 있습니다. `@blade-ai/risso` 패키지는 `risso`만 설치하며, 위의 npm 전환 명령은 `@blade-ai/orca` 브리지 패키지를 제거합니다. 전환한 뒤에는 Pilion의 Agent 설정에서 `risso --mode=acp`를 사용자 지정 로컬 명령으로 추가하세요. 명령은 `risso`(또는 절대 경로), 인수는 `["--mode=acp"]`로 지정하세요.

`orca`를 찾을 수 없으면 Pilion의 Orca 프리셋은 `~/.orca`를 사용하는 이전 버전 `@blade-ai/orca@0.4.31`을 설치해 실행합니다. 전환한 뒤에는 위의 사용자 지정 명령으로 `risso`를 실행하세요. 사용자 지정 명령에는 Pilion이 허용한 환경 변수만 전달되며 API 키는 포함되지 않습니다. 키를 `<home>/auth.json`에 저장하거나 명령의 env 필드에 설정하세요.

## 주요 기능

- DeepSeek의 추론 및 도구 사용 의미 체계를 직접 지원하며 SSE 스트리밍,
  프리픽스 캐시 친화적 프롬프트, 자동 컨텍스트 관리와 재시도를 제공합니다.
- 코드를 읽고, 검색하고, 수정하고, 작성하며 셸 명령과 지정한 검증 명령을 실행합니다.
- `suggest`, 샌드박스 내 `auto-edit`, 전체 접근 `full-auto`, 읽기 전용 `plan`
  모드와 폴더별 신뢰 설정으로 위험한 작업을 제어합니다.
- 로컬 대화 기록의 재개, 포크, 검색, 이름 변경, 보관 및 압축을 지원합니다.
- 고정 턴 제한이 없는 지속 목표, 서브에이전트, JavaScript 워크플로로 장기 작업을 처리합니다.
- 신뢰된 워크스페이스에서 프로젝트 지침, Skills, Plugins, 사용자 도구,
  MCP 도구와 리소스를 불러옵니다.
- 편집기, 하네스, CI를 위한 안정적인 JSONL, app-server 및 Agent Client
  Protocol(ACP) 계약을 제공합니다.

설정 우선순위는 CLI 인수, 환경 변수, 설정 파일, 기본값 순서입니다.
전체 명령은 `risso --help` 또는 `risso exec --help`에서 확인할 수 있습니다.
사용자 설정은 `<home>/config.toml`에 있으며, 신뢰된 프로젝트는
`.risso/config.toml`, `AGENTS.md`, 규칙, Skills, 워크플로도 제공할 수 있습니다.

자세한 문서:

- [Persistent Goal Mode](docs/goal-mode.md)
- [하네스 및 app-server 계약](docs/harness-contract.md)
- [동적 워크플로 설계](docs/claude-code-workflow-parity.md)
- [프로덕션 로드맵](docs/production-roadmap.md)

## 커뮤니티

- QQ 그룹: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## 기여

기여하기 전에 [CONTRIBUTING.md](CONTRIBUTING.md)를 읽어 주세요. 규모가 크거나
호환성에 영향을 주는 변경은 먼저 Issue를 열어 주세요.

- [버그 신고](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [기능 제안](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [도움 받기](SUPPORT.md)
- [보안 취약점 신고](SECURITY.md)

## 라이선스

[MIT](LICENSE)
