# Risso Agent

旧称は Orca です。既存のインストールは初回起動時に移行できます。[Orca からの移行](#orca-からの移行)を参照してください。

Risso Agent は、ターミナル向けの DeepSeek ネイティブなコーディングエージェントです。

Risso Agent にタスクを渡すと、コードの読み取り、ファイルの編集、コマンドの実行、
結果の検証を行い、完了するか判断が必要になるまで作業を続けます。
対話的な作業には TUI、スクリプトや CI には `risso exec` を使用できます。
Risso は Rust 製で、ローカルで動作し、MIT ライセンスで提供されます。

[English](README.md) · [简体中文](README.zh-CN.md) · [日本語](README.ja-JP.md) · [Tiếng Việt](README.vi.md) · [한국어](README.ko-KR.md) · [Español](README.es-419.md) · [Português](README.pt-BR.md)

> **命名について。** Risso Agent は、「Orca」という名前の他のプロジェクトとは一切関係ありません。これには stablyai/orca のデスクトップエージェントオーケストレーター、Plotly の `orca` パッケージ、GNOME Orca スクリーンリーダーが含まれます。このリポジトリは [rissoagent.dev](https://rissoagent.dev/) にある DeepSeek ネイティブのターミナル向けコーディングエージェントです。

[Web サイト](https://rissoagent.dev/) · [変更履歴](https://rissoagent.dev/changelog/) · [リリース](https://github.com/echoVic/risso/releases/latest) · [npm](https://www.npmjs.com/package/@blade-ai/risso)

## インストール

```bash
npm i -g @blade-ai/risso
```

ネイティブバイナリを直接インストールすることもできます。

```bash
curl -fsSL https://rissoagent.dev/install.sh | sh
```

Windows PowerShell の場合：

```powershell
irm https://rissoagent.dev/install.ps1 | iex
```

プロジェクトディレクトリで、制限付きサンドボックスを構成します。

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

npm パッケージは macOS、Linux、Windows の ARM64 / x64 に対応しています。
ビルド済みアーカイブは [GitHub Releases](https://github.com/echoVic/risso/releases/latest) からも入手できます。

## Orca からの移行

更新後の初回の対話起動で移行の案内が表示されたら、**Migrate now** を選んでください。Risso は既定のデータディレクトリを `~/.orca` から `~/.risso` へ移し、設定、認証情報、セッション、履歴、タスク、目標、メモリを引き継ぎます。`~/.orca` には互換用のリンクが残ります。`RISSO_HOME` または `ORCA_HOME` を指定している場合は、そのディレクトリを引き続き使います。

`risso migrate` で手動移行、中断した移行の再開、移行済みディレクトリの修復ができます。`risso migrate --dry-run` で変更を確認し、`risso migrate --rollback` で既定のディレクトリを元の場所へ戻せます。

If you still have the npm bridge, only `orca` is available until you switch packages, so run `orca migrate`. After `--rollback`, the startup offer does not return. To go back to the 0.5.x npm package, install `@blade-ai/orca@0.5` because `@blade-ai/orca@latest` is now the bridge. If both homes exist, close Risso, rename `~/.risso` (for example to `~/.risso.bak`), run `risso migrate`, then copy back anything you need.

- 0.6.x では `RISSO_*` を優先し、未設定なら `ORCA_*` も読み込みます。
- プロジェクトの状態には `.risso/` を使います。互換性のため `.orca/` も読み込まれます。
- ネイティブインストーラーと npm の移行用パッケージが提供する `orca` エイリアスは 0.6.x の間使えます。新しいスクリプトでは `risso` を使ってください。
- npm パッケージを手動で切り替える場合は、新しいパッケージを先にインストールします。移行用パッケージを削除すると、その `orca` エイリアスも削除されます。

```sh
npm install -g @blade-ai/risso@0.6 && npm uninstall -g @blade-ai/orca
```

## 使い方

```bash
export DEEPSEEK_API_KEY=sk-...

risso                                      # TUI を開く
risso exec "失敗しているテストを修正"        # ヘッドレスで実行
risso exec --verifier "cargo test" "修正する" # 完了前に検証
risso --mode=acp                           # ACP クライアントを接続
```

Windows PowerShell では `$env:DEEPSEEK_API_KEY = "sk-..."` でキーを設定します。
以降の `risso` コマンドは同じです。

TUI では `@` でファイル、Skills、Plugins、MCP Resources を検索できます。
`/plan` は読み取り専用の計画、`/goal` は永続的な目標、`/tasks` はバックグラウンド作業を
表示するタスク dock、`/agents` は Agent Workspace、`/recap` はセッションの要約です。
承認が必要なツール呼び出しは入力欄の位置に表示され、`Shift+Tab` で承認モードを切り替えます。
`/trust` はプロジェクトの設定と指示を読み込むかどうかを決めるもので、OS サンドボックスは変更しません。
画面とキー操作の詳細は [Terminal UI ガイド](https://rissoagent.dev/docs/#terminal-ui)（英語・中国語）を参照してください。

### Pilion Browser から Risso を使う

[Pilion Browser](https://github.com/echoVic/pilion-browser) は ACP クライアントとして動作するデスクトップブラウザーです。プリセットは `DEEPSEEK_API_KEY` を転送し、自身のタブを MCP ツール（`browser_snapshot`、`browser_screenshot`、ナビゲート、クリック、入力）として Risso に公開します。操作前の承認と人間による引き継ぎに対応しています。macOS、Windows、Linux のインストーラーは [Pilion のリリースページ](https://github.com/echoVic/pilion-browser/releases) にあります。

組み込みの **Orca** プリセットは引き続き `orca --mode=acp` を実行します。`orca` コマンドが必要で、ネイティブインストーラーはこのエイリアスを作成します。`@blade-ai/risso` がインストールするのは `risso` のみで、上の npm 切り替え手順では移行用の `@blade-ai/orca` パッケージが削除されます。切り替え後は、Pilion の Agent 設定で `risso --mode=acp` をカスタムローカルコマンドとして追加してください。コマンドには `risso`（またはその絶対パス）、引数には `["--mode=acp"]` を指定します。 Without an `orca` command, Pilion's Orca preset installs and runs its own pinned `@blade-ai/orca@0.4.31`, an older Orca that uses `~/.orca`. After switching, use a custom command that runs `risso`. A custom command gets Pilion's environment allowlist, not the API key. Keep the key in `<home>/auth.json`, or set it in the command's env field.

## 主な機能

- DeepSeek の推論とツール利用のセマンティクスに直接対応し、SSE ストリーミング、
  プレフィックスキャッシュに適したプロンプト、自動コンテキスト管理、再試行を提供します。
- コードの読み取り、検索、編集、書き込み、シェルコマンドの実行、指定コマンドでの検証を行います。
- `suggest`、サンドボックス内の `auto-edit`、フルアクセスの `full-auto`、
  読み取り専用の `plan` とフォルダー単位の信頼設定でリスクを制御します。
- ローカルの会話履歴を保存し、再開、フォーク、検索、名前変更、アーカイブ、圧縮に対応します。
- 固定ターン上限のない永続的な目標、サブエージェント、JavaScript ワークフローで長時間のタスクを処理します。
- 信頼済みワークスペースから指示、Skills、Plugins、カスタムツール、MCP ツールとリソースを読み込みます。
- エディター、ハーネス、CI 向けに安定した JSONL、app-server、Agent Client
  Protocol（ACP）の契約を提供します。

設定の優先順位は、CLI 引数、環境変数、設定ファイル、既定値です。
完全なコマンド一覧は `risso --help` または `risso exec --help` で確認できます。
ユーザー設定は `~/.risso/config.toml` にあり、信頼済みプロジェクトでは
`.risso/config.toml`、`AGENTS.md`、ルール、Skills、ワークフローも利用できます。

詳細:

- [Persistent Goal Mode](docs/goal-mode.md)
- [Harness と app-server の契約](docs/harness-contract.md)
- [動的ワークフロー設計](docs/claude-code-workflow-parity.md)
- [プロダクションロードマップ](docs/production-roadmap.md)

## コミュニティ

- QQ グループ: `472309526`
- [Telegram](https://t.me/+11No1w5ZbTMyZTQ1)

## コントリビューション

コントリビューションの前に [CONTRIBUTING.md](CONTRIBUTING.md) をお読みください。
大規模または互換性に影響する変更は、先に Issue を作成してください。

- [バグを報告](https://github.com/echoVic/risso/issues/new?template=bug_report.yml)
- [機能を提案](https://github.com/echoVic/risso/issues/new?template=feature_request.yml)
- [サポートを受ける](SUPPORT.md)
- [脆弱性を報告](SECURITY.md)

## ライセンス

[MIT](LICENSE)
