<p align="center"><img src="https://rissoagent.dev/risso-mark.svg" alt="Risso, a friendly blue dolphin" width="120" height="120"></p>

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

ネイティブインストーラーで既存の Orca を更新すると、Risso を起動する `orca` コマンドが引き継がれます。別名の作成を省くには、インストーラーを実行する前に `RISSO_NO_ORCA_ALIAS=1` を設定してください。

プロジェクトディレクトリで、制限付きサンドボックスを構成します。

```powershell
& ([scriptblock]::Create((irm https://rissoagent.dev/install.ps1))) -SetupSandbox
```

npm パッケージは macOS、Linux、Windows の ARM64 / x64 に対応しています。
ビルド済みアーカイブは [GitHub Releases](https://github.com/echoVic/risso/releases/latest) からも入手できます。

## Orca からの移行

更新後の初回の対話起動で移行の案内が表示されたら、**Migrate now** を選んでください。Risso は既定のデータディレクトリを `~/.orca` から `~/.risso` へ移し、設定、認証情報、セッション、履歴、タスク、目標、メモリを引き継ぎます。`~/.orca` には互換用のリンクが残ります。`RISSO_HOME` または `ORCA_HOME` を指定している場合は、そのディレクトリを引き続き使います。

`risso migrate` で手動移行、中断した移行の再開、移行済みディレクトリの修復ができます。`risso migrate --dry-run` で変更を確認し、`risso migrate --rollback` で既定のディレクトリを元の場所へ戻せます。スクリプトから移行する場合は `risso migrate --yes` を使ってください。

明示的な指定がなければ、`<home>` は Risso が作成または移行した `~/.risso` です。それ以外では、`~/.orca` が `~/.risso` と同じ場所を指す互換リンクではなく、ディレクトリとして解決できる場合は `~/.orca` を使い、そうでなければ `~/.risso` を使います。`RISSO_HOME` が未設定の場合だけ `ORCA_HOME` を参照し、空白の指定では既定の場所を使います。

未登録の `~/.risso` にファイルがあれば、移行で Orca のホームに統合してから移動します。`~/.risso` がすでに Risso のホームで、旧版 Orca が実ディレクトリ `~/.orca` を作った場合は、Orca のデータを Risso のホームに統合します。同じパスでは使用中のホームの内容を優先し、競合する相対パスを一つずつ表示し、競合した内容は `<home>/merge-backups/<YYYYMMDD-HHMMSS>[-N]` に保存します。ロールバックでもバックアップは残ります。Risso を終了してから、`~/.risso` を塞ぐファイルや未対応リンクを安全な場所に移してください。ディレクトリを読めない場合は権限を修正し、移行を再実行してください。

npm の移行用パッケージを使用中の場合は、`orca migrate` を実行してください。`--rollback` は案内を非表示にする設定を記録します。npm で 0.5.x に戻すには、まず利用できる方の `orca migrate --rollback` または `risso migrate --rollback` を実行します。その後に `npm install -g @blade-ai/orca@0.5` を実行してください。0.5.x で移行用パッケージへの更新案内を止めるには、`~/.orca/config.toml` に `update_check = false` を設定してください。

npm の移行用パッケージから起動して **Migrate now** を選ぶと、移行が成功した後にパッケージの切り替えが始まります。macOS と Linux では、切り替えが完了してから「Done. Start Risso with `risso`.」と表示して終了します。Windows では「Upgrade started.」と表示し、Risso の終了後に同じウィンドウでインストーラーが処理を完了します。npm が結果を表示するまでウィンドウを開いたままにし、その後 `risso` を実行してください。`orca migrate` で移行した場合、npm パッケージはそのままです。手動で切り替えるには、下記の 2 つのコマンドを順に実行してください。

Windows でスタンドアロンインストーラーを使って Orca 0.5.x をインストールした場合は、PowerShell で `irm https://rissoagent.dev/install.ps1 | iex` を実行して更新してください。Orca 0.5.x 内で案内される更新では、新しいインストーラーが起動しない場合があります。

npm で Orca 0.5.x をインストールした場合は、下記の切り替えコマンドで更新してください。残っている 0.5.x のバイナリは互換リンクを通じて引き続き動作するため、更新後に削除してください。

プロジェクトに `.orca/` だけがある場合、新しいプロジェクトファイルもそこに書き込まれます。切り替えるにはフォルダー名を `.risso/` に変更してください。

- 0.6.x では `RISSO_*` を優先し、未設定なら `ORCA_*` も読み込みます。
- プロジェクトの状態には `.risso/` を使います。互換性のため `.orca/` も読み込まれます。
- ネイティブインストーラーと npm の移行用パッケージが提供する `orca` エイリアスは 0.6.x の間使えます。新しいスクリプトでは `risso` を使ってください。
- npm パッケージを手動で切り替える場合は、新しいパッケージを先にインストールします。移行用パッケージを削除すると、その `orca` エイリアスも削除されます。

```sh
npm install -g @blade-ai/risso@0.6
npm uninstall -g @blade-ai/orca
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

[Pilion Browser](https://github.com/echoVic/pilion-browser) は ACP クライアントとして動作するデスクトップブラウザーです。組み込みの **Orca** プリセットは `DEEPSEEK_API_KEY` を転送し、自身のタブを MCP ツール（`browser_snapshot`、`browser_screenshot`、ナビゲート、クリック、入力）として Risso に公開します。操作前の承認と人間による引き継ぎに対応しています。macOS、Windows、Linux のインストーラーは [Pilion のリリースページ](https://github.com/echoVic/pilion-browser/releases) にあります。

`orca` が利用できる場合、組み込みの **Orca** プリセットは `orca --mode=acp` を実行します。Orca をネイティブインストーラーで更新すると、このエイリアスを引き継げます。`@blade-ai/risso` がインストールするのは `risso` のみで、上の npm 切り替え手順では移行用の `@blade-ai/orca` パッケージが削除されます。切り替え後は、Pilion の Agent 設定で `risso --mode=acp` をカスタムローカルコマンドとして追加してください。コマンドには `risso`（またはその絶対パス）、引数には `["--mode=acp"]` を指定します。

`orca` が見つからない場合、Pilion の Orca プリセットは `~/.orca` を使う旧版の `@blade-ai/orca@0.4.31` をインストールして実行します。切り替え後は上記のカスタムコマンドで `risso` を実行してください。カスタムコマンドに渡される環境変数は Pilion の許可リストに含まれるものだけで、API キーは含まれません。キーは `<home>/auth.json` に保存するか、コマンドの env フィールドで指定してください。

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
ユーザー設定は `<home>/config.toml` にあり、信頼済みプロジェクトでは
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
