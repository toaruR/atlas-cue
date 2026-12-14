# atlas-cue

[日本語](README.ja.md)

A local ledger app for keeping track of the projects you work on with Codex and Claude Code. It registers projects automatically from your recent work history and lets you record each project's purpose, current state, and next step. Agents can read what you record through MCP or a JSON file.

Built with Tauri, React, Rust, and SQLite.

![atlas-cue project list](docs/assets/screenshot.png)

## Launching

On Windows, launch `target/release/atlas-cue.exe`. The WebView2 runtime is required.

## Registering projects

### Automatic registration

On startup and when you press **Rescan**, atlas-cue registers projects from the last 7 days of local history.

- A working folder qualifies if it, or one of its direct child folders, contains a Git repository. Submodules don't count.
- Work inside Git is grouped by repository. If a parent folder that groups repositories directly beneath it appears in the history or is already registered, the work is grouped under that parent folder instead.
- Items that no longer meet the Git conditions stay in the ledger but are hidden from the list and the export.
- You can narrow the detection scope in **Auto-registration settings**.

### Adding a project manually

In **Add new**, enter a name and a folder. If the folder itself or a direct child already contains a Git repository, it is registered as is.

You can also initialize Git or run commands of your choice when you add a project (linked commands).

1. In **Linked command settings**, register each command's name, executable, working folder, and arguments.
   - Enter one argument per line.
   - `{projectDir}` is replaced with the absolute path of the folder being added.
   - If you leave the working folder empty, the command runs in the folder being added.
2. In **Add new**, choose the folder and select the commands to run. Optionally select "Initialize a Git repository if none exists".
3. Press **Save and run**. If you chose Git initialization, the project is registered after it succeeds. The selected commands then run in the order they appear in the settings.

If a command fails partway, the registration and completed steps are kept. You can retry the remaining steps from the results screen.

## Recording project details

The detail screen lets you edit the purpose, goal, current state, next step, resources/deliverables, and status.

There are five statuses: Not started, In progress, Waiting, On hold, and Completed. Auto-registered projects start with no status. The list supports filtering and sorting.

## Where data is stored

The ledger is stored as `atlas-cue.sqlite3` in the app's data folder (under `%LOCALAPPDATA%` on Windows).

atlas-cue also writes `projects.json` for agent integration to the same folder, on startup and after a project is registered or updated. **Export JSON** lets you re-run the export manually and check the output location.

From your history, auto-registration stores only the folder, the detection source, and the last activity time. Conversation contents from Codex and Claude Code are never stored in the ledger or the JSON.

## Agent integration (MCP)

`atlas-cue.exe` also runs as a local stdio MCP server. The app window doesn't need to be open. Choose one of two modes:

| Mode | Arguments | Reads from | Available tools |
|---|---|---|---|
| Read-only | `--mcp <absolute path to projects.json>` | The last exported `projects.json` | `get_project_context` |
| Update and fill | `--mcp-enrich <absolute path to atlas-cue.sqlite3>` | The ledger (SQLite) | `get_project_context` / `update_project` / `get_project_evidence` / `fill_project_context` |

| Tool | What it does |
|---|---|
| `get_project_context` | Returns project information: all projects with no arguments, or one project when given a `projectId`. |
| `update_project` | Updates only the fields you specify. `expectedUpdatedAt` detects conflicts with other updates. |
| `get_project_evidence` | Returns evidence for filling empty fields: excerpts from the README, from `docs`, and from recent sessions. |
| `fill_project_context` | Fills only empty fields, together with the IDs of the supporting evidence. Filled fields are labeled "AI 補完" (AI-filled) on the detail screen. |

Example client configuration. Replace the paths with your actual locations.

```json
{
  "mcpServers": {
    "atlas-cue": {
      "command": "C:/path/to/atlas-cue.exe",
      "args": ["--mcp-enrich", "C:/Users/your-name/AppData/Local/<app-data-folder>/atlas-cue.sqlite3"]
    }
  }
}
```

Agents can also read `projects.json` directly without MCP. For the full specification and example instructions for agents, see [Sharing project context with agents](docs/spec/project-context-sharing.md) (Japanese).

## Development

Install Node.js, Rust, the MSVC C++ build tools, the Windows SDK, and WebView2.

```powershell
npm ci
npm run tauri dev                    # run in development mode
npm run tauri build -- --no-bundle   # build target/release/atlas-cue.exe
```

Set the `ATLAS_CUE_DATA_DIR` environment variable to an absolute path to run with data separate from your normal ledger.

History ingestion uses `lens-core` from [Agent Session Lens](https://github.com/toaruR/agent-session-lens), bundled in this repository. See [vendor/lens-core/UPSTREAM.md](vendor/lens-core/UPSTREAM.md) for its source and license.

## License

[MIT](LICENSE)
