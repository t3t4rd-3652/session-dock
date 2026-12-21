# Session Dock

**Find, reopen and resume your Claude Code conversations in VS Code (or Zed) — on Windows.**

Session Dock is a small desktop app (Rust + egui) that lists every Claude Code conversation found on
your disk, grouped by project, and brings the right one back in the right VS Code window with one click.
A companion VS Code extension tells it which windows are idle, so it can also close a window **without
losing anything**.

![Session Dock, light theme](docs/screenshots/main-light.png)

> The user interface is currently in French. Session Dock is an independent project, not affiliated
> with or endorsed by Anthropic or Microsoft.

## Features

- **All your conversations in one place**: projects on the left (pinned first), conversations on the
  right with title, last activity, state and the planned deletion date of the transcript.
- **Resume in the right window**: the VS Code button reopens the project folder if needed, sends the
  `vscode://anthropic.claude-code/open` link to the window of that folder, then checks that the
  conversation really came back (never a silent new conversation).
- **Or in Zed**: each conversation also has a Zed button, and the project menu has *Ouvrir dans Zed*
  (see [Zed](#zed) for what Zed allows today). Before opening a folder, Session Dock puts in Zed's
  threads sidebar the Claude Code conversations that were open in VS Code for that folder, and only
  those, the way VS Code reopens its tabs.
- **Never two copies of one session**: a conversation already open somewhere is brought to the front
  instead of being opened again.
- **Safe closing**: with the companion extension, each VS Code window reports *idle*, *busy* or
  *unknown* (unsaved documents, running terminals, tasks, debugging, busy Claude sessions…). A window is
  closed only when everything says *idle*, and the extension checks again just before closing.
- **Search and filters**: accent- and case-insensitive search over titles, projects and messages;
  filters *All*, *Open*, *At risk* (transcript about to be deleted); sort by recent or by name.
- **Desktop app polish**: icon, tray icon (closing the window keeps it in the notification area),
  optional start with Windows (optionally minimized to the tray), four colour themes in light and dark
  mode, keyboard shortcuts.
- **Read-only on your data**: Session Dock never modifies Claude Code or VS Code files. It never reads
  `~/.claude/.credentials.json`, `ide/*.lock`, `auth.json` or `settings.json`.

| Dark theme | Settings |
| --- | --- |
| ![Dark theme](docs/screenshots/main-dark.png) | ![Settings menu](docs/screenshots/settings-dark.png) |

## Requirements

- Windows 10 or 11 (x64).
- VS Code with the Claude Code extension; transcripts in `%USERPROFILE%\.claude`.
- Optional: [Zed](https://zed.dev) with its *Claude Agent* (detected at
  `%LOCALAPPDATA%\Programs\Zed\bin\zed.exe` or `zed.exe` on the `PATH`; without it, the Zed buttons are
  disabled).
- To build: Rust (stable, MSVC toolchain, with the Windows SDK for `rc.exe`) and Node.js 24 (the CI version) for the
  companion extension.

## Install

### From source

```powershell
git clone https://github.com/t3t4rd-3652/session-dock.git
cd session-dock
cargo build --release --locked
New-Item -ItemType Directory -Force dist | Out-Null
cd compagnon; npm ci; npm run compile; npx vsce package --no-dependencies -o ..\dist\session-dock-companion-0.1.0.vsix; cd ..
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1 -Exe target\release\session-dock.exe -Vsix dist\session-dock-companion-0.1.0.vsix -Executer
```

### From the CI artifacts

Every green run of the workflows publishes `session-dock-exe` and `session-dock-companion-vsix`.
With the GitHub CLI signed in (`gh auth login`), the installer downloads the latest green ones:

```powershell
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1            # dry run: shows what would change
powershell -NoProfile -ExecutionPolicy Bypass -File scripts\installer.ps1 -Executer  # install or update
```

The installer works per user (no administrator rights), is idempotent, and never stops a running
Session Dock (quit it first: right-click its tray icon, *Quitter*).

| Item | Location |
| --- | --- |
| executable | `%LOCALAPPDATA%\Programs\session-dock\session-dock.exe` |
| shortcuts | Start menu and Desktop, “Session Dock” |
| companion | VS Code extension `t3t4rd.session-dock-companion` (`code --install-extension`) |
| install manifest | `%LOCALAPPDATA%\Programs\session-dock\installation.json` (SHA-256 and sources) |
| data (catalogue, action log) | `%LOCALAPPDATA%\session-dock\donnees\` |
| companion exchange folder | `%LOCALAPPDATA%\session-dock\compagnon\` |

Uninstall: `scripts\installer.ps1 -Desinstaller -Executer` removes the executable, both shortcuts, the
start-with-Windows entry and the extension; your data folder is kept.

## Usage

- **Left**: *Toutes les sessions* (all conversations), pinned projects, then recent ones (right-click:
  open in VS Code or in Zed, pin, copy path, hide). At the bottom, the state of open VS Code windows.
- **Right**: the conversations of the chosen project, with two buttons side by side: the VS Code logo
  (resume, or show when the conversation is already open) and the Zed logo; each shows its own
  progress, success or failure. Below, a detail card (first and last message, planned deletion, VS Code
  window, *Fermer la fenêtre*).
- **Top**: search, filters, sort and settings (colours, light/dark mode, show hidden sessions, start with
  Windows, export, about).
- **Keyboard**: ↑/↓ select, Enter resume in VS Code (or double-click), Ctrl+↑/↓ change project, Ctrl+F
  search, Esc clear, F5 refresh.
- **Tray**: closing the window keeps Session Dock next to the clock; click the icon (or launch it again)
  to show it; right-click › *Quitter* to exit.

Sessions created by `claude -p` or an SDK, sub-agents and conversations in temporary folders are hidden
by default (*Tout afficher* shows them).

### Zed

Zed 1.33 cannot be told, from outside, to open one given agent conversation: its `zed://agent` link
only takes a `prompt` and starts a new thread, and its command line has no agent or session option.
So the Zed button opens the **folder** of the conversation in Zed (`zed --existing <folder>`, then
waits for Zed to confirm), and the conversation itself is reopened from Zed's thread history, with its
whole history:

1. In Zed, open the thread history (clock icon, *Show Thread History*, at the bottom of the threads
   sidebar).
2. The first time, and again for conversations started since: *Import Threads* (download icon), keep
   *Claude Agent* checked, *Import Threads*. Zed imports the Claude Code conversations of **all**
   projects; they appear in the history.
3. Click the conversation (the success message repeats its title): Zed reloads it in the *Claude Agent*
   panel.

Session Dock passes `--existing` on purpose: without an explicit flag, Zed would write
`cli_default_open_behavior` into your Zed `settings.json` the first time.

#### Same conversations as in VS Code (Zed sync)

*Import Threads* brings **every** Claude Code conversation into Zed, archived. VS Code instead reopens,
for each folder, the Claude Code tabs that were open in it. Just before opening a folder in Zed (Zed
button of a conversation, *Ouvrir dans Zed*, or `session-dock synchro-zed`), Session Dock does the same
in Zed's threads sidebar:

- **What was open in VS Code**: the Claude Code tabs VS Code would reopen for that folder (VS Code's
  workspace state, `%APPDATA%\Code\User\workspaceStorage\<hash>\state.vscdb`, read only), plus the
  sessions running in open VS Code windows. Multi-root workspaces and remote folders are not read.
- **Shown in Zed**: each of those conversations is unarchived in Zed; one missing from Zed (started
  after your last import) is added the way *Import Threads* adds it.
- **Put back**: a conversation that Session Dock itself showed, and that is no longer open in VS Code,
  is archived again (still in Zed's history; nothing is ever deleted). This happens only when VS Code's
  state for that folder was found and read: if it is unreadable, locked, or missing, nothing is put
  back and the message says so (*non rangée(s) : état de VS Code illisible ou introuvable*).
- **Which folders**: the folder being opened, plus every folder whose threads Session Dock already
  manages (Zed may reopen them in the same threads sidebar). Other folders that Zed restores by itself
  are not synced.
- **Yours stay yours**: threads you unarchived yourself are never touched; a thread you used in Zed
  (sent a message) and then archived is never unarchived; a thread Session Dock showed and that you
  then archived, deleted or used in Zed is never touched again; threads of other agents or of other
  folders are never touched. Session Dock records what it did in
  `%LOCALAPPDATA%\session-dock\donnees\zed-synchro.json`.

This writes into Zed's internal database (`%LOCALAPPDATA%\Zed\db\0-stable\db.sqlite`, table
`sidebar_threads`): Zed has no official way to do it. Safeguards:

- **Only while Zed is closed.** Zed loads that table once at start-up and rewrites rows from memory, so
  a change made while it runs would be lost. If any Zed process is running, or if the list of running
  programs cannot be read, nothing is written: the folder still opens, and the message says the
  conversations were not synced (close Zed, then open the folder again from Session Dock).
- The table layout must be exactly the one of Zed 1.33 (columns and migration number); otherwise nothing
  is written (*synchro Zed refusée*). The whole table is also read the way Zed reads it: if any row
  (of any folder) is already unreadable for Zed, Zed's threads sidebar cannot show anything, and nothing
  is written either.
- Before each write, `db.sqlite` (and its `-wal`, `-shm`) is copied to
  `%LOCALAPPDATA%\session-dock\donnees\sauvegardes-zed\<date>\` (the very first copy, taken before the
  first sync, and the 8 latest are kept). To undo, close Zed and copy those files back into
  `%LOCALAPPDATA%\Zed\db\0-stable\`.
- One sync at a time (a lock file next to the record, `zed-synchro.verrou`); one transaction; every
  written row is read back and checked the way Zed reads it, otherwise nothing is written. Running the
  sync twice changes nothing the second time.

`session-dock synchro-zed --simulation [--dossier D]` shows what would change, without writing.

A conversation still running in VS Code (or a terminal) is shown in Zed too, and the message counts it
(*encore ouverte(s) ailleurs*): close it there before clicking it in Zed, otherwise two programs would
write the same conversation (Zed also reopens at start-up the last active thread of a folder). An
archived thread that was never used in Zed looks the same whether *Import Threads* archived it or you
did (*Import Threads* never records a use): if you archived such a thread yourself, it is shown again
while its tab stays open in VS Code. A thread you used in Zed before archiving it is left archived.

Limits:

- The sync runs only when Session Dock opens the folder (its Zed buttons, `ouvrir --zed`, `reprendre
  --zed`) or on `session-dock synchro-zed`; opening the folder from Zed itself syncs nothing.
- Zed shows the threads of a folder only while its threads sidebar is open and the folder's group is
  expanded (a collapsed group loads no threads): if the sidebar is closed, open it (threads icon, bottom
  left).
- The Zed button is disabled while the conversation is open elsewhere (VS Code, a terminal): Zed's
  *Claude Agent* would otherwise write the same conversation as the other program.
- Projects in WSL are not supported in Zed (Zed's *Claude Agent* reads the Windows `~/.claude`).
- Deleting an imported thread from Zed's history is forwarded to *Claude Agent*, which may delete the
  conversation itself: archive it instead if you want to keep it.

### Save the desktop and restart

Right-click the Session Dock icon next to the clock (notification area) and choose *Sauvegarder l'état
et redémarrer* (save the state and restart).

1. It records every visible window: position, size, maximized state, program and its command line; for
   VS Code, the open folder and the Claude Code sessions of each window; for the Explorer, the folder
   shown.
2. It writes a snapshot to `%LOCALAPPDATA%\session-dock\donnees\etat-bureau.json`. This file contains
   command lines of other programs: it stays on your disk and is never shown (outputs and the action log
   only give counts and program names).
3. It asks **once** for confirmation (counts only), then restarts Windows normally (`shutdown /r /t 0`,
   never forced): an application with unsaved changes can still hold the restart back.
4. At the next sign-in, a one-time `RunOnce` entry runs `session-dock restaurer-etat`: it waits for the
   desktop, reopens each window at the same place, then resumes the Claude Code sessions in the right
   VS Code windows. The snapshot is then renamed `etat-bureau.consomme.json`, so it is restored only
   once. If some windows could not be reopened or put back in place, a message box lists the counts
   and program names; a complete restore only writes to the action log.
5. If the restart was cancelled or blocked, the `RunOnce` entry stays; a snapshot taken more than two
   hours before Windows started is then considered stale: nothing is reopened and it is set aside.

Limits: windows of elevated (administrator) programs and Store (UWP) apps are not saved; windows on
other virtual desktops are not saved (they are counted as left out in the confirmation); consoles reopen without the commands that were running in them;
only the active tab of each Explorer window is reopened; network drives may not be reconnected yet when
the desktop is restored, so folders on them can fail to reopen.

From a terminal: `session-dock sauver-etat --sans-redemarrer` only writes the snapshot (no prompt, no
`RunOnce`, no restart), and `session-dock restaurer-etat --a-blanc` shows what would be reopened, without
launching anything.

### Command line

The same executable works from a terminal (it writes to the console that started it). In PowerShell, pipe it
to capture its output (`session-dock liste --json | Out-String`): PowerShell does not wait for a windowed
program whose output goes straight into a variable.

```text
session-dock liste [--json] [--tout-afficher]   projects and conversations (no titles or messages)
session-dock fenetres                           VS Code windows, idle verdict and its causes
session-dock reprendre <uuid> [--json] [--zed]  resume a conversation (checked within 30 s);
                                                --zed: open its folder in Zed instead
session-dock ouvrir <folder> [--zed]            open a folder in VS Code (in Zed with --zed)
session-dock synchro-zed [--dossier D] [--simulation] [--json]
                                                Zed sync of one folder (all folders without
                                                --dossier); --simulation: plan only
session-dock fermer <extension host pid>        ask the companion to close ONE idle window
session-dock exporter                           readable JSON copy of the catalogue
session-dock sauver-et-redemarrer               save the desktop, confirm, restart (the menu entry)
session-dock sauver-etat [--sans-redemarrer]    same; with the option, write the snapshot only
session-dock restaurer-etat [--a-blanc]         reopen the saved windows (run once by RunOnce);
                                                --a-blanc: show the plan only
session-dock version
```

GUI options: `--theme clair|sombre|systeme`, `--palette cuivre|cobalt|jardin|graphite`, `--reduit`
(start hidden in the tray), `--tout-afficher`, `--filtre TEXT`. Every location can be overridden with
`--racine-claude`, `--donnees`, `--compagnon`, `--logs-vscode`, `--code-exe`, `--zed-exe`,
`--zed-donnees` (Zed's data folder, for its database), `--stockage-vscode` (VS Code's
`workspaceStorage`) or the matching `SESSION_DOCK_*` environment variables (see `src/config.rs`);
`--code-arg` and `--zed-arg` add an argument to every VS Code or Zed call (an isolated instance for
tests; their `--user-data-dir` also moves the VS Code state and the Zed database that are read). For screenshots only: `--pointeur X,Y`
(simulated hover) and `--clic X,Y` (simulated click).

### Settings stored in the catalogue

`donnees\catalogue.json` → `reglages`:

- `fermeture_automatique` (default `false`): when `true`, adds the bulk action *Fermer les fenêtres au
  repos* (close all idle windows, one at a time, each one checked).
- `delai_fenetre_neuve_s` (default 15, 2–60): how long *Reprendre* waits for a newly opened VS Code
  window before falling back to the focused window. The fallback link is sent only if the focused
  window is verified to be the right one; otherwise nothing is sent and the reason is shown.
- `retention_jours` / `alerte_jours`: Claude Code transcript retention (`cleanupPeriodDays`) and how
  early the *At risk* warning appears.

## How it works

- **Session Dock** (`src/`) reads `~/.claude/projects/*/*.jsonl` (title, folder, first and last
  message, truncated), `~/.claude/sessions/<pid>.json` (live sessions) and the VS Code logs to map each
  window to its extension host. The formats it reads are undocumented; they are isolated in
  `src/formats_claude.rs`, and a transcript it cannot parse is shown as such, never guessed.
- **The companion** (`compagnon/`, TypeScript) runs in every VS Code window, publishes the window state
  in the exchange folder and closes its own window only on a valid request, after a last check. No
  network access, no telemetry, no runtime dependency.
- The contract between the two is [`docs/PROTOCOLE-COMPAGNON.md`](docs/PROTOCOLE-COMPAGNON.md).

### Optional integrations

Both are read only if they exist; Session Dock works fully without them.

- **Session heartbeat**: a Claude Code hook of your own may write `~/.claude/fleet/<sessionId>.json`
  with `agents_en_cours` (running sub-agents), `taches_fond` (background tasks), `phase_plan` (free
  text) and `etat`. A window whose session reports running agents or background tasks, or an unreadable
  heartbeat, is never closed; `phase_plan` is shown in the detail card (*Phase de plan*).
- **Resume notes**: the name of the most recent `reprise-*.md` file in the `memory` folder of a
  project's transcript folder is shown next to that project.

## Working without Session Dock

Session Dock changes nothing in Claude Code or VS Code (in Zed, only the archived state of Claude
threads, see [Zed sync](#same-conversations-as-in-vs-code-zed-sync)), so you can stop using it at any
time:

1. Reopen a project: VS Code › File › Open Recent (`Ctrl+R`), or `code <folder>`.
2. Resume a conversation: from the Claude Code history panel in that window, or `claude --resume <id>`
   in a terminal opened in the session's original folder.
3. Find a conversation id: `session-dock exporter`, or the transcripts in
   `%USERPROFILE%\.claude\projects\<encoded folder>\<id>.jsonl`.
4. Close a window by hand only after *File › Save All* and after stopping terminal commands.

## Development

```powershell
cargo fmt --all -- --check
cargo clippy --all-targets --all-features --locked -- -D warnings
cargo test --all-features --locked
cd compagnon; npm ci; npm test; npm run test:integration   # integration: downloads an isolated VS Code
```

- Demo data for screenshots (fictional projects only): `py -I scripts/jeu-demo.py creer demo`, then
  `session-dock --racine-claude demo\claude --donnees demo\donnees --compagnon demo\compagnon --logs-vscode demo\logs --code-exe demo\absent\Code.exe --capture shot.png --taille 1180x760`.
- Icon: `py -I scripts/generer-icone.py` (`--verifier` compares with `assets/`).
- CI: `.github/workflows/session-dock.yml` (Rust, exe artifact) and `companion.yml` (unit and
  integration tests, `.vsix` artifact), on GitHub-hosted Windows runners.

## Français

Session Dock retrouve, rouvre et reprend vos conversations Claude Code dans VS Code, sous Windows ; le
bouton Zed de chaque conversation ouvre son dossier dans Zed, où elle se rouvre depuis l'historique des
fils (*Show Thread History*, puis *Import Threads* la première fois). Avant d'ouvrir un dossier dans
Zed, Session Dock range dans la barre des fils de Zed les conversations qui étaient ouvertes dans VS Code
pour ce dossier, et seulement elles (comme VS Code rouvre ses onglets) : il écrit pour cela dans la base
interne de Zed, seulement Zed fermé, après une sauvegarde, sans jamais toucher aux fils que vous gérez
dans Zed (`session-dock synchro-zed --simulation` montre le plan sans rien écrire). La synchro ne passe
que si Session Dock ouvre le dossier, et Zed n'affiche les fils que si sa barre des fils est ouverte (icône
en bas à gauche) et le groupe du dossier déplié. L'interface est en
français. Installation : `scripts\installer.ps1` (simulation par défaut, `-Executer` pour agir). Le
compagnon VS Code publie l'état de repos de chaque fenêtre et ne la ferme que sur demande vérifiée.
Aucune donnée de Claude ni de VS Code n'est modifiée.

## License

[MIT](LICENSE)
