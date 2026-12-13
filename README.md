# atlas-cue

Codex と Claude Code で作業するプロジェクトのローカル台帳。Tauri、React、Rust、SQLite で動作します。

## Windows で使う

`target/release/atlas-cue.exe` を起動します。WebView2 ランタイムが必要です。

- 起動時と「再スキャン」で、直近7日分のローカル履歴から自動登録します。作業フォルダー自身か直下の子フォルダーに Git リポジトリがあれば対象になります。サブモジュールは判定から除きます。「自動登録の設定」から検出範囲を絞れます。
- Git 内の作業はリポジトリに集約します。履歴に現れたか登録済みの親フォルダーが直下のリポジトリをまとめている場合は、親フォルダーに集約します。Git 条件を満たさなくなった項目は台帳に保持し、一覧と書き出しから外します。
- 「新規追加」で名前とフォルダーを指定します。詳細画面で目的、目標、現在地、次の一手、リソース・成果物とステータスを編集できます。ステータスは未着手・進行中・対応待ち・保留・完了の5種類で、自動登録時は未設定です。一覧で絞り込みや並び替えができます。
- 起動時とプロジェクトの登録・更新後に、エージェント連携用の `projects.json` を台帳と同じフォルダーに書き出します。「JSON 書き出し」では再実行と保存先の確認ができます。[ファイル連携と読み取り専用 MCP の設定](docs/spec/project-context-sharing.md)
- `--mcp-enrich` を設定したエージェントは、`update_project` でユーザーが指定した項目を台帳に保存できます。文書と最近のセッションを参照した空欄補完もできます。[更新用 MCP の設定](docs/spec/project-context-sharing.md#接続エージェントによる台帳の更新)

### 新規追加時の連動処理

「連動コマンドの設定」で、名前、実行ファイル、作業フォルダー、引数を登録します。引数は1行に1つ入力します。`{projectDir}` は追加先フォルダーの絶対パスに置き換わり、空欄の作業フォルダーも追加先になります。

`D:\vagrant\harnesses\simple\install_kit.py` がある環境では、初回に次の設定を登録します。設定画面で変更・削除できます。

| 項目 | 設定値 |
|---|---|
| 名前 | Knowledge Kit ＋ verification-promote |
| 作業フォルダー | `D:\vagrant\harnesses\simple` |
| 実行ファイル | `python` |
| 引数（各1行） | `install_kit.py` / `--enable-verification-promote` / `{projectDir}` |

新規追加でフォルダーを指定し、必要なコマンドと「Git リポジトリがなければ初期化する」を選んで「保存して実行」を押します。フォルダー自身または直下に既存のリポジトリがあれば、そのまま登録できます。Git 初期化を選んだ場合は、成功後に登録します。その後、連動コマンドを設定の並び順で実行します。連動コマンドが途中で失敗した場合は、登録と完了済みの処理を保持し、結果画面から未完了の処理を再試行できます。

台帳は通常 `%LOCALAPPDATA%\dev.toarur.atlas-cue\atlas-cue.sqlite3` に保存します。自動登録が台帳に保存する履歴由来の情報はフォルダー、検出元、最終活動日時です。Codex と Claude Code の会話本文は台帳や JSON に保存しません。

## 開発

Node.js、Rust、MSVC の C++ ビルドツール、Windows SDK、WebView2 を用意します。

```powershell
npm ci
npm run tauri dev
npm run tauri build -- --no-bundle
```

`ATLAS_CUE_DATA_DIR` に絶対パスを指定すると、開発時に通常の台帳とは別のデータを使用できます。

取り込みには [Agent Session Lens](https://github.com/toaruR/agent-session-lens) の `lens-core` を同梱しています。出典とライセンスは [vendor/lens-core/UPSTREAM.md](vendor/lens-core/UPSTREAM.md) を参照してください。
