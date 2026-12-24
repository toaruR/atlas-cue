<!-- knowledge-kit:begin section=usage-guide version=1.22.0 -->
# 知見記録キットの使い方

このプロジェクトには、知見記録キットにより「知見の自動記録 → 定期整理 → コミット」の
サイクルと、エージェント用の分離実行環境(サンドボックス)が導入されています。

## 記録サイクル

3つの層が連携して動きます。

1. **日々の作業中(自動追記)** — `CLAUDE.md` の「知見の記録ルール」により、Claude が作業中に
   発見した知見を指示待ちせず記録します。記録先は3種類:
   - また踏むバグ・罠 → `CLAUDE.md` の「ハマりポイント」(1項目1箇条書き)
   - 仕様・設計の理解 → `docs/` の該当ファイル
   - 一時的な作業メモ → Claude の memory(project タイプ)
2. **定期整理(`/spec-doc`)** — git 差分から仕様を `docs/spec/specification.md` に反映し、あわせて
   「ハマりポイント」の重複統合・陳腐化検出・docs への分割・簡潔化を行います。
   前回どこまで確認したかは `docs/spec/specification.md` 先頭の HTML コメントマーカーで管理します。
3. **コミット(`/smart-commit`)** — staged 差分を分析して
   シークレットチェック付きでコミットメッセージを生成します。`/spec-doc` はコミットしない設計
   なので、整理後にこちらでコミットします。

ポイントは「追記は摩擦ゼロ(都度・自動)、整理は別コマンドでまとめて」という分担です。
知見を見つけたら Claude が都度 `CLAUDE.md` の「ハマりポイント」に自動で追記するので、
開発者が明示的に何かをする必要はありません。作業がまとまったタイミングで
`/spec-doc` → `/smart-commit` の順に実行してください。

## Skills

キットが提供する機能は Skill(`SKILL.md`)として `.claude/skills/`・`.agents/skills/` に
配置されており、Claude Code・Codex CLI のどちらからも同じ `/名前` 形式で呼び出せます。

- `/spec-doc` — たまった知見・git 差分を整理し、`docs/spec/specification.md` を更新する。
  肥大化した `CLAUDE.md` のハマりポイントの整理もここで行う。定期的に(区切りの良い
  タイミングで)実行する。
- `/smart-commit` — staged 差分からコミットメッセージを生成してコミットする。
  シークレット混入チェック付き。`/spec-doc` の後に実行する。
- `/bm25-search` — BM25 コード検索 MCP ツールを使ってコードベースを高速・省トークンに探索する。
- `/session-recall` — 過去の Claude Code・Codex・Antigravity・Cursor セッションを検索し、以前の判断や
  調査結果を原文で確かめる(入力元は既定の保存領域を自動で使う。詳細は `mcp-server-bm25-code-search/docs/guides/session-recall.md`)。
  Claude Code では、セッション開始時の直近セッション表示・プロンプトに関連する過去セッションの注入・
  Bash/PowerShell 失敗時の同じエラーの過去事例の表示を、`.claude/settings.json` のフックで自動で行う。
- `/docs-tidy` — `docs/` を配置ポリシー(spec/decisions/research/guides/plans/assets/exports)に沿って
  再配置する。既存 docs の初回移行や、終わった計画の archive・日付付き複製の掃除に使う。
  分類は Claude が判断し、移動・削除・リンク書き換えは `.knowledge-kit/docs/docs_apply.py` が
  承認済みの manifest どおりに実行する(コミットはしない)。
- `/update-kit` — このプロジェクトに入っているキットを更新元から最新版へ更新する。
- `sandbox-vet` — GitHub・Hugging Face などの外部配布物を sandbox-kit 内で取得し、実行経路を静的に確認してから試す。隔離条件を確認できない場合は静的確認まで行う。

### Skill の表示・挙動を個人的に変更する(Claude Code)

キット管理下の Skill を編集せずに、個人設定として表示・呼び出され方を変更できます。
`/skills` メニューで対象の Skill にカーソルを合わせて `Space` を押すと
`"on"` → `"name-only"` → `"user-invocable-only"` → `"off"` の4段階を順に切り替えられ、
`Enter` で確定すると `.claude/settings.local.json` の `skillOverrides` に自動で
書き込まれます(手動で JSON を編集してもかまいません)。この設定はプロジェクト共有の
Skill 本体には影響せず、`.claude/settings.local.json` は個人設定用ファイル
(通常 `.gitignore` 対象)のため、`/install-kit`・`install_kit.py` はここへ書き込みません。

## サンドボックス(エージェントの分離実行)

自動承認モードでエージェントを走らせたい場合は、`.sandbox-kit/` に同梱された
WSL2 分離ディストロ(`agent-sandbox`)を使えます。

```
python .sandbox-kit/setup_sandbox.py           # 初回セットアップ(このマシンで一度だけ)
python .sandbox-kit/open_in_sandbox.py <パス>  # プロジェクトを搬入して IDE で開く(--ide code/cursor/agy 等)
```

⚠️ `agent-sandbox` ディストロは**マシンに1つ**の共用環境です。複数プロジェクトに
`.sandbox-kit/` 一式がコピーされていても、どのプロジェクトの `setup_sandbox.py` を実行しても
同じディストロに対して冪等に作用するだけで、プロジェクトごとに別ディストロが
作られるわけではありません。

詳しい使い方・注意点(成果物の回収方法・キット更新の反映方法・破棄手順など)は
`.sandbox-kit/README.md` を参照してください。

## GitHub Release の自動作成(任意)

キット導入時に `--enable-release-workflow` を付けると、`.github/workflows/kit-release.yml` が
配置されます。版を上げて push するだけで、タグと GitHub Release が作られます。
このファイルはキットが管理し、キット更新時に上書きされます(手で直した内容は
`.knowledge-kit/backup/` に退避されます)。設定は `.github/kit-release.json` で変えてください。

| 作り方 | 操作 |
|---|---|
| 版を上げて push(おすすめ) | 版ファイルの版を変えて default ブランチへ push |
| タグを打つ | `git tag v1.3.0 && git push origin v1.3.0` |
| 手動実行 | Actions → kit-release → Run workflow(`version` / `draft` / `prerelease` を指定可) |

- 版ファイルは `package.json` → `pyproject.toml` → `Cargo.toml` → `VERSION` → `*.version` の順に自動検出します。
- 版に `-` が含まれる(例: `1.3.0-rc.1`)とプレリリースになります。
- Latest になるのは、正式版のタグの中で一番新しい版の Release だけです(過去版の Release を後から作っても Latest は動きません)。
- Release が既にあれば何もしません。導入直後の push では Release は作られず、次に版を上げたときから作られます。
- ノートは GitHub の自動生成ノート(`.github/release.yml` のカテゴリ設定があれば使われます)に、
  前回のタグからのコミット一覧とサブモジュールの変更を足したものです。

`.github/kit-release.json`(任意。無ければ既定値):

```json
{
  "version_file": "src/mypkg/__init__.py",
  "tag_prefix": "v",
  "draft": false,
  "commit_log": true,
  "submodule_log": true
}
```

| 症状 | 対処 |
|---|---|
| 版を上げたのに Release ができない | Actions ログの `detected version file` を確認し、違えば `version_file` を指定する |
| `403 Resource not accessible` | Settings → Actions → General → Workflow permissions で書き込みを許可する |
| やり直したい | `git push --delete origin vX.Y.Z` でタグを消してから Run workflow |

やめるときは、キットのディレクトリで `python install_kit.py <このプロジェクト> --disable-release-workflow` を
実行し、削除をコミットします。

## このキット自体の更新

このドキュメント・記録ルール・コマンド・サンドボックス一式はすべて知見記録キットの
管理下にあります。更新方法は2通りで、どちらでも結果は同じです。

- **このプロジェクト側から**: `/update-kit`(`python .knowledge-kit/update_kit.py`)を実行する。
  更新元のパスは `.knowledge-kit/source.json` に記録されています。
- **キット提供元から**: `/install-kit <このプロジェクトのパス>` または
  `python install_kit.py <このプロジェクトのパス>` を実行する。

「ハマりポイント」に蓄積した知見と `docs/spec/specification.md` は更新時も保持されます。
手動編集した Skill・サブエージェント定義は上書きされずスキップされます
(上書きしたい場合は `--force`)。

`.knowledge-kit/source.json` はマシンごとに変わるため git 管理外です。クローンした
直後や別マシンでは記録が無いため、一度キット提供元からインストールを実行すると
再作成されます。
<!-- knowledge-kit:end section=usage-guide -->
