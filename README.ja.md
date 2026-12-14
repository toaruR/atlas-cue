# atlas-cue

[English](README.md)

Codex と Claude Code で作業しているプロジェクトを、手元で一覧管理するための台帳アプリです。直近の作業履歴からプロジェクトを自動で登録し、目的や現在地、次の一手を記録できます。記録した内容は、MCP や JSON ファイルを通じてエージェントと共有できます。

Tauri、React、Rust、SQLite で動作します。

![atlas-cue のプロジェクト一覧](docs/assets/screenshot.png)

## 起動する

Windows で `target/release/atlas-cue.exe` を起動します。WebView2 ランタイムが必要です。

## プロジェクトの登録

### 自動登録

起動時と「再スキャン」を押したときに、直近7日分のローカル履歴からプロジェクトを登録します。

- 作業フォルダー自身か、直下の子フォルダーに Git リポジトリがあるものが対象です。サブモジュールは対象外です。
- Git 内の作業は、リポジトリ単位にまとめます。直下のリポジトリをまとめる親フォルダーが履歴に現れたか登録済みの場合は、その親フォルダーにまとめます。
- Git の条件を満たさなくなった項目は、台帳には残したまま、一覧と書き出しから外します。
- 検出範囲は「自動登録の設定」で絞り込めます。

### 手動で追加する

「新規追加」で名前とフォルダーを指定します。フォルダー自身か直下に Git リポジトリがあれば、そのまま登録できます。

追加と同時に、Git の初期化や任意のコマンドを実行できます（連動処理）。

1. 「連動コマンドの設定」で、実行するコマンドの名前、実行ファイル、作業フォルダー、引数を登録します。
   - 引数は1行に1つ入力します。
   - `{projectDir}` は、追加するフォルダーの絶対パスに置き換わります。
   - 作業フォルダーを空欄にすると、追加するフォルダーで実行します。
2. 「新規追加」でフォルダーを指定し、実行するコマンドを選びます。必要なら「Git リポジトリがなければ初期化する」も選びます。
3. 「保存して実行」を押します。Git の初期化を選んだ場合は、初期化に成功してから登録します。その後、選んだコマンドを設定画面の並び順で実行します。

コマンドが途中で失敗しても、登録と完了済みの処理はそのまま残ります。未完了の処理は結果画面から再試行できます。

## プロジェクトの記録

詳細画面で、目的、目標、現在地、次の一手、リソース・成果物、ステータスを編集できます。

ステータスは「未着手」「進行中」「対応待ち」「保留」「完了」の5種類です。自動登録したプロジェクトは未設定から始まります。一覧ではステータスなどで絞り込みや並び替えができます。

## データの保存先

台帳は、アプリのデータフォルダー（Windows では `%LOCALAPPDATA%` 配下）に `atlas-cue.sqlite3` として保存します。

同じフォルダーに、エージェント連携用の `projects.json` も書き出します。書き出すのは、起動時と、プロジェクトの登録・更新の後です。「JSON 書き出し」から、手動での再実行と保存先の確認ができます。

自動登録で履歴から保存する情報は、フォルダー、検出元、最終活動日時だけです。Codex と Claude Code の会話本文は、台帳にも JSON にも保存しません。

## エージェントとの連携（MCP）

`atlas-cue.exe` は、ローカル stdio MCP サーバーとしても動きます。アプリの画面を開いていなくても使えます。用途に応じて、次の2つのモードから選びます。

| モード | 引数 | 読む対象 | 使えるツール |
|---|---|---|---|
| 読み取り専用 | `--mcp <projects.json の絶対パス>` | 最後に書き出した `projects.json` | `get_project_context` |
| 更新・補完 | `--mcp-enrich <atlas-cue.sqlite3 の絶対パス>` | 台帳（SQLite） | `get_project_context` / `update_project` / `get_project_evidence` / `fill_project_context` |

| ツール | できること |
|---|---|
| `get_project_context` | プロジェクトの情報を返します。引数なしなら全件、`projectId` を指定すると1件です。 |
| `update_project` | 指定した項目だけを更新します。`expectedUpdatedAt` で、ほかの更新との競合を検出します。 |
| `get_project_evidence` | 空欄を埋める根拠として、README や `docs` の抜粋、直近のセッションの抜粋を返します。 |
| `fill_project_context` | 空欄の項目だけを、根拠の ID とともに埋めます。埋めた項目は、詳細画面に「AI 補完」と表示されます。 |

クライアントの設定例です。パスは実際の保存先に置き換えてください。

```json
{
  "mcpServers": {
    "atlas-cue": {
      "command": "C:/path/to/atlas-cue.exe",
      "args": ["--mcp-enrich", "C:/Users/your-name/AppData/Local/<アプリのデータフォルダー>/atlas-cue.sqlite3"]
    }
  }
}
```

MCP を使わずに、`projects.json` を直接読ませることもできます。詳しい仕様とエージェントへの指示の例は、[エージェントへのプロジェクト状況共有](docs/spec/project-context-sharing.md) を参照してください。

## 開発

Node.js、Rust、MSVC の C++ ビルドツール、Windows SDK、WebView2 を用意します。

```powershell
npm ci
npm run tauri dev                    # 開発モードで起動
npm run tauri build -- --no-bundle   # target/release/atlas-cue.exe をビルド
```

環境変数 `ATLAS_CUE_DATA_DIR` に絶対パスを指定すると、普段の台帳とは別のデータで動かせます。

履歴の取り込みには、[Agent Session Lens](https://github.com/toaruR/agent-session-lens) の `lens-core` を同梱して使っています。出典とライセンスは [vendor/lens-core/UPSTREAM.md](vendor/lens-core/UPSTREAM.md) を参照してください。

## ライセンス

[MIT](LICENSE)
