# atlas-cue

[日本語](README.ja.md)

A local ledger app for keeping track of the projects you work on with Codex, Claude Code, Antigravity, and Cursor. It registers projects automatically from your recent work history and lets you record each project's purpose, current state, and next step. Agents can read what you record through MCP or a JSON file.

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
- Projects seen in multiple tools appear once with all their sources. Select a source in the sidebar to filter the list.

### Adding a project manually

In **Add new**, enter a name and a folder. If the folder itself or a direct child already contains a Git repository, it is registered as is.

For WSL, enter a path Windows can open, such as `\\wsl.localhost\Ubuntu\home\dev\app`. The equivalent `\\wsl$\Ubuntu\home\dev\app` path identifies the same folder. Automatic registration also recognizes both forms in local history. If a parent and child are independent Git repositories, you can register each as a separate project.

You can also initialize Git or run commands of your choice when you add a project (linked commands).

1. In **Linked command settings**, register each command's name, executable, working folder, and arguments.
   - Enter one argument per line.
   - `{projectDir}` is replaced with the absolute path of the folder being added.
   - If you leave the working folder empty, the command runs in the folder being added.
2. In **Add new**, choose the folder and select the commands to run. Optionally select "Initialize a Git repository if none exists".
3. Press **Save and run**. If you chose Git initialization, the project is registered after it succeeds. The selected commands then run in the order they appear in the settings.

If a command fails partway, the registration and completed steps are kept. You can retry the remaining steps from the results screen.

### Removing a project from the ledger

Open the project details, choose **台帳から削除** (Remove from ledger), and confirm the name and folder. The source files, Git history, and separately registered child repositories stay intact.

Deleting the entry permanently removes its notes, tasks, and handoffs. The ledger keeps a path key to prevent automatic registration on later scans. Add the folder manually to register it again and clear the exclusion.

## Recording project details

The detail screen lets you edit the purpose, goal, current state, next step, resources/deliverables, and status.

Set a project priority to rank projects independently of their tasks. Click the Priority column header to show rank 1 first, then click again to reverse the order. Both directions are also available in the sort menu. Unranked projects always appear last.

Under Remaining tasks, add a task and optionally set its importance (high, medium, low) and priority (1 goes first). Saving sorts tasks by priority, using higher importance to break ties. The project list shows the count and first task. Search matches all task titles.

There are five statuses: Not started, In progress, Waiting, On hold, and Completed. Auto-registered projects start with no status. The list supports filtering and sorting.

## Where data is stored

The ledger is stored as `atlas-cue.sqlite3` in the app's data folder (under `%LOCALAPPDATA%` on Windows).

atlas-cue also writes `projects.json` for agent integration to the same folder, on startup and after a project is registered or updated. **Export JSON** lets you re-run the export manually and check the output location.

Auto-registration stores only the folder, detection source, and last activity time from session history. It keeps conversation text out of the ledger and JSON.

## Agent integration (MCP)

`atlas-cue.exe` also runs as a local stdio MCP server. The app window doesn't need to be open. Choose one of two modes:

| Mode | Arguments | Reads from | Available tools |
|---|---|---|---|
| Read-only | `--mcp <absolute path to projects.json>` | The last exported `projects.json` | `get_project_briefing` / `get_project_context` / `notify_desktop` |
| Update, fill and exchange handoffs | `--mcp-enrich <absolute path to atlas-cue.sqlite3>` | The ledger (SQLite) | All tools below |

| Tool | What it does |
|---|---|
| `get_project_briefing` | Lists goals, progress, next steps, the top remaining task and missing fields, most recent changes first. Use `{"sort":"priority"}` to rank projects by priority. SQLite mode also shows the latest handoff. |
| `get_project_context` | Returns project information: all projects with no arguments, or one project when given a `projectId`. Add `{"view":"tasks"}` to get only what is needed to match folders and work with remaining tasks, without progress text or completion history. |
| `get_project_handoffs` | Reads a project's reports, questions and replies, newest first. |
| `append_project_handoff` | Records a summary, verification, blocker, next step, question or reply while preserving the project's fields. |
| `create_project` | Registers a folder you ask to add. It must already contain a Git repository, directly or in a direct child. It does not initialize Git or run linked commands, and it refuses folders you removed from the ledger. |
| `update_project` | Updates only the fields you specify. `expectedUpdatedAt` detects conflicts with other updates. |
| `delete_project` | Removes one project you ask to remove, with its notes, tasks and handoffs. This cannot be undone. It requires the matching name and `expectedUpdatedAt`. Your files and Git history stay intact, and only you can add the folder again in the app. |
| `get_project_evidence` | Returns excerpts from the README, `docs` and recent sessions. Set `includeWhenComplete` to `true` to review projects with no empty fields. |
| `fill_project_context` | Fills only empty fields, together with the IDs of the supporting evidence. Filled fields are labeled "AI 補完" (AI-filled) on the detail screen. |
| `notify_desktop` | Shows a Windows desktop notification, for example when a long task finishes or a decision is needed. Available in both modes. |

Try asking your agent to check active and waiting projects with `get_project_briefing`, read recent handoffs and list questions that need an answer. Agents connected to the same SQLite ledger can exchange handoffs. The JSON export excludes them.

Ask your agent to "notify me with `notify_desktop` when you finish" to get a desktop notification when a task completes or needs a decision. Without the installer, the first notification registers atlas-cue as a notification sender under `HKCU`. If nothing appears, check Windows notification settings and Focus.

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
