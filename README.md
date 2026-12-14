# atlas-cue

[日本語](README.ja.md)

A local ledger for projects you work on with Codex and Claude Code. Built with Tauri, React, Rust, and SQLite.

![atlas-cue project list](docs/assets/screenshot.png)

## Using it on Windows

Launch `target/release/atlas-cue.exe`. The WebView2 runtime is required.

- On startup and on **Rescan**, projects are registered automatically from the last 7 days of local history. A working folder qualifies if it, or one of its direct child folders, contains a Git repository. Submodules are ignored. You can narrow the detection scope in **Auto-registration settings**.
- Work inside Git is grouped by repository. If a parent folder that appears in the history, or is already registered, groups repositories directly beneath it, the work is grouped under that parent folder. Items that no longer meet the Git conditions stay in the ledger but are hidden from the list and the export.
- **Add new** takes a name and a folder. The detail screen lets you edit purpose, goal, current state, next step, resources/deliverables, and status. There are five statuses: Not started, In progress, Waiting, On hold, and Completed; auto-registered projects start with no status. The list supports filtering and sorting.
- On startup and after a project is registered or updated, `projects.json` for agent integration is written to the same folder as the ledger. **Export JSON** lets you re-run the export and check the output location. See [File integration and read-only MCP setup](docs/spec/project-context-sharing.md).
- Agents configured with `--mcp-enrich` can save user-specified fields to the ledger via `update_project`. They can also fill empty fields by referring to documents and recent sessions. See [MCP setup for updates](docs/spec/project-context-sharing.md#接続エージェントによる台帳の更新).

### Commands run on add

In **Linked command settings**, register a name, executable, working folder, and arguments. Enter one argument per line. `{projectDir}` is replaced with the absolute path of the folder being added; an empty working folder also defaults to that folder.

Example (running a script that installs a toolkit into the project):

| Field | Value |
|---|---|
| Name | Install toolkit |
| Working folder | `C:\tools\my-kit` |
| Executable | `python` |
| Arguments (one per line) | `install.py` / `{projectDir}` |

In **Add new**, choose a folder, select which of the configured linked commands to run and, optionally, "Initialize a Git repository if none exists", then press **Save and run**. If the folder itself or a direct child already has a repository, it is registered as is. If you chose Git initialization, the project is registered after it succeeds. The linked commands then run in the order they appear in the settings. If a linked command fails partway, the registration and completed steps are kept, and you can retry the remaining steps from the results screen.

The ledger is stored as `atlas-cue.sqlite3` in the app's data folder (under `%LOCALAPPDATA%` on Windows). The only history-derived information auto-registration stores is the folder, the detection source, and the last activity time. Conversation contents from Codex and Claude Code are never stored in the ledger or the JSON.

## Development

Install Node.js, Rust, the MSVC C++ build tools, the Windows SDK, and WebView2.

```powershell
npm ci
npm run tauri dev
npm run tauri build -- --no-bundle
```

Set `ATLAS_CUE_DATA_DIR` to an absolute path to use data separate from your normal ledger during development.

Ingestion uses `lens-core` from [Agent Session Lens](https://github.com/toaruR/agent-session-lens), bundled in this repository. See [vendor/lens-core/UPSTREAM.md](vendor/lens-core/UPSTREAM.md) for its source and license.

## License

[MIT](LICENSE)
