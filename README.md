# atlas-cue

Codex と Claude Code で作業するプロジェクトのローカル台帳。Tauri、React、Rust、SQLite で動作します。

## Windows で使う

`target/release/atlas-cue.exe` を起動します。WebView2 ランタイムが必要です。

- 起動時と「再スキャン」で、自動登録します。直近7日分のローカル履歴を対象に、実在するフォルダーを調べます。「自動登録の設定」から検出範囲を絞れます。
- 同じフォルダーは1件に集約し、使われた検出元を表示します。Git 内で作業した場合は Git のルートに集約します。検出範囲を変更しても、登録済みの項目は台帳に残ります。
- 「新規追加」では名前だけでも保存できます。行を開くと、目的、目標、現在地、次の一手、リソース・成果物を編集できます。
- 「JSON 書き出し」は、管理エージェントが読める `projects.json` をローカルに作成し、保存先を表示します。日時は Unix 時刻のミリ秒です。

### 新規追加時の連動処理

「連動コマンドの設定」で、名前、実行ファイル、作業フォルダー、引数を登録します。引数は1行に1つ入力します。`{projectDir}` は追加先フォルダーの絶対パスに置き換わり、空欄の作業フォルダーも追加先になります。

`D:\vagrant\harnesses\simple\install_kit.py` がある環境では、初回に次の設定を登録します。設定画面で変更・削除できます。

| 項目 | 設定値 |
|---|---|
| 名前 | Knowledge Kit ＋ verification-promote |
| 作業フォルダー | `D:\vagrant\harnesses\simple` |
| 実行ファイル | `python` |
| 引数（各1行） | `install_kit.py` / `--enable-verification-promote` / `{projectDir}` |

新規追加でフォルダーを指定し、必要なコマンドと「Git リポジトリがなければ初期化する」を選んで「保存して実行」を押します。Git の確認・初期化を先に行い、既存リポジトリ内のサブフォルダーや worktree は初期化済みとして扱います。その後、連動コマンドを設定の並び順で実行します。途中で失敗した場合、台帳への登録と完了済みの処理は保持され、結果画面から未完了の処理を再試行できます。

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
