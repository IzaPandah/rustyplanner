# RustyPlanner

Local, single-file planner for software projects: a native Windows app plus an MCP server, so AI agents can work on the same plan under your control. Rust, Slint, SQLite. No account, no telemetry. The only network access is the optional update check.

![RustyPlanner](assets/screenshot.png)

## Features

- Task tree up to 100 levels: status, priority, due date, assignee, tags, type, notes, dependencies, file attachments
- Progress rolled up from leaf tasks; Overview and Dashboard views; full-text search and filters
- Undo/redo and a change history, for your edits and the agents'
- Attachment viewer/editor for Markdown and source code
- Markdown and JSON export, manual and automatic backups
- Custom themes, configurable columns and shortcuts, English and Italian UI

## Install

Windows 10/11 x64. Download the installer from [Releases](https://github.com/IzaPandah/rustyplanner/releases), or build from source.

- The installer has no Windows code-signing certificate, so SmartScreen may warn.
- Everything lives in the folder you choose; data goes in its `data` subfolder. Uninstalling keeps your data unless you say otherwise.
- Installer and UI start in English. Italian: **Settings > General > Language**.
- Closing the window hides it in the tray. To quit: right-click the tray icon > Exit.

### Updates

On first start the app asks whether it may check for updates; the default is off. If you accept, it asks the GitHub API for the latest release once a day, sending nothing about your projects. Nothing is downloaded or installed until you click. Change it in **Settings > About**.

Each release ships a `.minisig` file. The app refuses an installer whose [minisign](https://jedisct1.github.io/minisign/) signature or version does not match. The public key is in `crates/app/src/update.rs`; to check by hand:

```powershell
minisign -Vm RustyPlanner-Setup-0.1.1.exe -P RWR7SAXBV9M/fazAcb4NVxemqP726FlVzaEYYWzsSVE6AwGR9EZb82bj
```

Updates back up your data first, then restart the app. Version 0.1.0 has no update check: install the next version over it once. Copies not placed by the installer only open the download page. Forks should change the repository and key in `update.rs`.

## Build

Requires Rust 1.95+ (MSVC toolchain) and the Visual Studio C++ Build Tools.

```powershell
git clone https://github.com/IzaPandah/rustyplanner
cd rustyplanner
cargo build --release
```

Produces `planner.exe` and `planner-mcp.exe` in `target\release`. Keep them in the same folder. The CRT is linked statically.

Tests. Slint allows one platform per process, so UI tests run one at a time:

```powershell
$env:SLINT_EMIT_DEBUG_INFO = 1   # set it before the first test build
cargo test --profile fast -p planner-core -p planner-mcp
cargo test --profile fast -p planner --lib
cargo test --profile fast -p planner --test ui -- settings_work   # one test name from crates/app/tests/ui.rs
```

Installer: `powershell -File build.ps1`, requires [Inno Setup 6](https://jrsoftware.org/isinfo.php). Output in `dist`.

Only Windows is supported and tested.

## Data

| Location | Used when |
|---|---|
| `--db <file>` | passed to either executable |
| `data\planner.db` next to the executables | the `data` folder exists (installed or portable) |
| `%USERPROFILE%\LocalPlanner\planner.db` | otherwise |

For a portable copy, create an empty `data` folder next to the executables. The app reopens the last workspace you used. Per-machine settings are in `settings.json` beside the default database; AI permissions are stored in the database itself.

Data created by 0.1.0 keeps its old names (`dati`, `impostazioni.json`) and is used where it is.

SQLite runs in WAL mode: quit the app before copying the file by hand, or use **File > Backup**.

## MCP server

`planner-mcp.exe` speaks MCP over stdio and is started by the client. Copy the ready-made config from **Settings > AI and access**, or write it yourself:

```json
{
  "mcpServers": {
    "planner": {
      "command": "C:\\Program Files\\RustyPlanner\\planner-mcp.exe",
      "args": ["--db", "C:\\Program Files\\RustyPlanner\\data\\planner.db"]
    }
  }
}
```

| Tool | Purpose |
|---|---|
| `overview` | list projects, or summarize one: revision, progress, overdue and blocked tasks |
| `search` | full-text search, status and due date filters |
| `read` | read a subtree, or only what changed since a revision |
| `apply` | edit the plan: one operation per line, all or nothing |

Extra flags: `--project P1` restricts the server to one project, `--read-only` removes `apply`.

```
add root "Parser" as $p prio=high
add $p "Tokenizer" status=doing due=2027-02-01
set n12 status=done
mv n14 parent=n12 pos=0
dep n15 +n12
del n16
```

**Permissions.** Agents add tasks directly, up to 50 per call by default. Changing or deleting existing tasks, larger additions, adding under finished work and creating projects become a proposal: nothing is written until you approve it in the app. This cannot be turned off. You can also make agents read-only, hide projects or block access.

**Concurrency.** Every write carries the revision it was based on; stale writes are rejected and the agent is told what to re-read. Output is compact text, to save tokens.

## Layout

| Path | Contents |
|---|---|
| `crates/core` | database, rules, operation parser, text output for agents |
| `crates/mcp` | MCP server |
| `crates/app` | Slint UI |
| `lang` | English translation (source strings are Italian) |
| `installer` | Inno Setup script |

Code comments are in Italian.

## License

[GPL-3.0](LICENSE). Icons: Google Material Icons, [Apache 2.0](crates/app/ui/icons/LICENSE.txt). UI built with [Slint](https://slint.dev). Not affiliated with the Rust Foundation.
