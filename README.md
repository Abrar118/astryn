# Astryn

[![Version](https://img.shields.io/badge/release-v6.0.0-E8794B?style=flat-square)](https://github.com/Abrar118/astryn/releases/latest)
[![Tauri](https://img.shields.io/badge/Tauri-2-24C8DB?style=flat-square&logo=tauri&logoColor=white)](https://tauri.app/)
[![React](https://img.shields.io/badge/React-19-149ECA?style=flat-square&logo=react&logoColor=white)](https://react.dev/)
[![TypeScript](https://img.shields.io/badge/TypeScript-5.8-3178C6?style=flat-square&logo=typescript&logoColor=white)](https://www.typescriptlang.org/)
[![License](https://img.shields.io/badge/license-Apache--2.0-78B83E?style=flat-square)](LICENSE)

**A local-first desktop command center for your work, built for planning instead of managing browser tabs.**

Astryn started as a power client for Linear and has grown into a single fast desktop workspace for the surfaces a day actually touches: **Linear** issues and **local tasks** on one calendar, **GitHub** and **Bitbucket** pull requests, a **local assistant** that reads your mail and chat and answers from them, **News**, a phone web app, a **documentation** browser, and **generated standup and weekly reports**. Every integration is an optional module, cached data stays readable offline, credentials live in the OS keychain, and the whole workspace tabs and splits into two independent panes.

> Astryn is an independent project and is not affiliated with or endorsed by Linear, GitHub, Atlassian, Slack, Microsoft, or ClickUp.

![The Today page: counts, the assistant's brief, what needs you and your tickets](docs/screenshots/dashboard.png)

## Screenshots

![The phone web app: Today, Work, the assistant chat and News](docs/screenshots/phone.png)

| | |
| --- | --- |
| ![The assistant panel answering beside the Today page](docs/screenshots/assistant.png) **Assistant:** answers from your own data with a local model | ![News stories with topic filters and a reading pane](docs/screenshots/news.png) **News:** tech and research first, with neutral summaries |
| ![Tickets grouped by status](docs/screenshots/issues.png) **Tickets:** grouped and filtered your way | ![Month calendar with tasks on their due dates](docs/screenshots/calendar.png) **Calendar:** month and week views |
| ![Pull request workspace with review queues and activity](docs/screenshots/pull-requests.png) **Pull requests:** review queues, CI and conflicts | ![The theme picker in Settings](docs/screenshots/themes.png) **Themes:** 29 light and dark themes |
| ![The Today page in the Gruvbox Light theme](docs/screenshots/dashboard-light.png) **Light themes** | |

Screenshots show fictional sample data.

## Install

Download the installer from the [latest release](https://github.com/Abrar118/astryn/releases/latest).

- **Windows (x64):** run `Astryn_6.0.0_x64-setup.exe`. It installs per-user and needs no admin rights. The installer is unsigned, so Windows SmartScreen may warn when you run it.
- **macOS and Linux:** v6.0.0 has no prebuilt installer yet. [Build from source](#building-installers) on the target OS.

On first run, a picker lets you choose which modules and screens to turn on.

## Features

### Dashboard

- **Landing view** that opens on launch with at-a-glance readouts, one line of counts, the assistant's brief, a ranked **attention queue** across your active sources, your tickets, and an agenda for the week.
- **Source problems** show in the header and link to their settings.
- **Reads the cache only** — the Dashboard never starts provider syncs of its own; the app shell keeps the cache fresh.
- **Needs-you queue** also covers GitLab merge requests, failed pipelines, Google Chat mentions and direct messages, and meetings about to start.
- **New since you last looked** — items that arrived or changed since your last visit come first. Dismiss one with `x`; it comes back when it changes.
- **My tickets** — your in-progress and next Jira and Linear tickets, each with its merge request and pipeline.

### Live updates and notifications

- **Background sync while the app runs** — Google Chat every minute; GitHub, GitLab and Jira every two; Linear, Slack, Teams, Gmail (every 65 s while catching up), and Google Calendar every five. Astryn has no server, so this is polling, not push.
- **Desktop and phone notifications** from Rust for new review requests, changes requested, failed pipelines, Chat/Slack/Teams mentions and direct messages, newly assigned Jira or Linear tickets, meetings starting within ten minutes, and (when enabled in Assistant settings) mail or messages ranked urgent by the local model. Nothing is sent while the app is not running.
- **Tray icon** — closing the window keeps Astryn syncing and notifying; open or quit it from the tray. Settings → Appearance changes this (off by default on Linux, where not every desktop has a tray).
- **Jira tickets linked to code** — a ticket key in a branch name or title links the merge request, its pipeline and the ticket, both ways.
- **Agent access (MCP)** — Removed on 2026-12-31 at the owner's request.
- **Coding sessions and pull requests** — after your explicit approval, the local assistant can start an interactive Claude Code or Antigravity session in an allowlisted project folder, or push a non-protected branch by its exact HEAD commit and open a GitHub pull request or GitLab merge request.
- **Tasks, reminders and docs sync in the assistant** — the local assistant can search/read Linear issues and Google Tasks (`find_tasks`, `get_task`, `task_options`), propose approved creates/edits/deletes, Linear comments, and reminder complete/delete actions, and list or refresh local documentation copies (`list_docs_sources`, `sync_docs`).
- **See what the assistant is doing** — both chats show the model's thinking and each tool call above the answer (folded away once it is written), and how full the context is under the message box.
- **Google Classroom** — the local assistant can read your active classes, open work and due dates, recent grades, announcements and materials live (read-only, nothing cached).
- **News** — fetches public RSS/Atom feeds from selected news outlets and Google News every 30 minutes, groups matching stories locally using the bundled embedding model, caches story images on disk, and writes optional neutral summaries with your local model. The desktop **News** page offers a two-column reader with topic filters, search, saved stories, and source coverage details; on the phone companion, the **News** tab provides a full-screen vertical swipe feed with listen, save, share, and a neutral-summary sheet.

### Phone and other computers

Reach your local assistant's brief, chat, approvals, and reminders, plus a read-only Work page, from your iPhone, Mac, or Linux PC over your private Tailscale network (requires the Assistant module and the assistant to be turned on). Your PC must be on and awake with Astryn running.

**On your PC:**

1. Install [Tailscale](https://tailscale.com/download) and sign in.
2. In the Tailscale admin console under **DNS**, turn on **MagicDNS** and **HTTPS certificates**.
3. Copy your PC's Tailscale name (for example `my-pc.tail1234.ts.net`).
4. In Astryn, open **Settings → Assistant**, turn on the assistant, enter your PC's Tailscale name under **Phone and other computers**, click **Save**, and turn on **Allow phone and other computers**.
5. Under **HTTPS access through Tailscale**, click **Turn on** (or run `tailscale serve --bg 47822` in a terminal). **Never use `tailscale funnel`** — your assistant must stay on your private tailnet, and Astryn rejects Funnel requests.

**On your iPhone:**

1. Install Tailscale from the App Store and sign in with the **same Tailscale account**.
2. Keep Tailscale connected and open `https://<your-pc-name>` in Safari.
3. In Safari, tap **Share → Add to Home Screen**, then open Astryn from the Home Screen. It has its own sign-in, and notifications only work there.
4. On your PC, click **Pair a phone or computer** in **Settings → Assistant → Phone and other computers**, then enter the 8-digit code on your iPhone (the code expires after 5 minutes).

**On a Mac or Linux PC:**

1. Keep Tailscale connected (signed in with the same account) and open `https://<your-pc-name>` in your browser.
2. Pairing works directly in the browser tab, and notifications can be turned on without installing where supported (Apple, FCM, and Mozilla push services).
3. Installing is optional: in Safari on a Mac choose **File → Add to Dock**; in Chrome or Chromium click **Install Astryn** in the address bar.
4. At widths of 900px and wider, Astryn switches to a three-column layout (channels, conversation, approvals and Today); below 1180px the right column toggles from the **Today** button in the header.

### Using the desktop's model from a Mac or Linux PC

A Mac or Linux PC can run the full Astryn app and have its chat answered by the
model on your desktop. The desktop only runs the model: every tool, file and
account stays on the computer you are using.

1. On the desktop, set up **Phone and other computers** as above.
2. On the other computer, install or build Astryn (`npm run fetch-model`, then
   `npm run tauri build`).
3. There, open **Settings → Assistant**, choose **Another computer**, enter the
   desktop's Tailscale name and the 8-digit pairing code from the desktop.

The chat shows **Desktop offline**, **Desktop busy** or **Pair again** when the
desktop can't answer. The brief, mail checks and news summaries stay on the
desktop.

### Files

Turn on the **Files** module, open **Files** and add a folder. Markdown, text,
LaTeX and PDF files in it open there. Astryn only reaches folders you pick,
never hidden files or links that lead outside, and it never overwrites a file
that another program changed.

With a file open, the assistant panel asks about that file. Highlight a part,
say what to change, then accept or undo the marked changes. Notes on
highlighted text are sent with your next message about the file.

**Build** turns a `.tex` file into a PDF beside it, using the LaTeX already on
your Mac or Linux PC (TeX Live or MacTeX). Packages that need shell escape
don't build.

Word files, slide decks and diagrams are made in a container that has no
network. Install Docker or OrbStack, then press **Build** under **Settings → AI
→ File tools** once (it downloads a few hundred megabytes).

Web search and page reading for file chats are off until you turn them on in
the same panel.

### Local tasks

- **A tracker that doesn't need Linear** — tasks live in SQLite as the source of truth, and can run alongside Linear or on their own.
- **Spaces → lists → tasks** with subtasks, custom workflows per space (with per-list overrides), sprints, labels, checklists, dependencies, comments, and links.
- **List, Board, Table, Calendar, and Timeline views.**
- **Combined planning** — tasks assigned to you with a due date appear on Calendar next to Linear issues. The Calendar, Dependencies, Reports, and Dashboard screens also merge every active tracker.
- **Backups** — daily automatic JSON backups (14 kept), plus manual export and restore.
- **One-way Linear import** — copy a Linear team's issues into local tasks.

### Calendar & scheduling

- **Month and week views** (FullCalendar) computed in `Asia/Dhaka` with weeks starting Sunday.
- **Drag-to-reschedule** — drag an event to another day to update its due date, with optimistic updates and rollback on failure.
- **Unscheduled rail** — issues without a due date sit in a side rail; drag one onto a day to schedule it.
- **Configurable workdays** — choose which days count as work days; non-workdays are hidden from the calendar.
- **Color by state or priority**, filters for team / assignee / project, and clear overdue flagging.
- **Rich issue hover-card** on event chips and a full **right-click issue menu** for inline edits.

### Issue workspace

- **List view** grouped by status, assignee, priority, or project, with display controls (ordering, completed-issue handling, sub-issue visibility, per-column toggles) that persist across launches.
- **Board view** — a Kanban grouped by status / assignee / priority; drag cards between columns to apply the implied change.
- **Create issues** from a modal or the command palette, with team, state, priority, due date, assignee, labels, project, cycle, and estimate.
- **Right-click context menu** on any issue for fast edits, copy actions, "open in Linear", "open in full page", and "open in right split".

### Issue details

- **Shared detail view** rendered either as a side drawer (non-modal — the calendar stays interactive) or as a full-page workspace tab.
- **Inline-editable properties**: state, assignee, priority, due date, title, labels, project, cycle, estimate, and team.
- **Markdown description editor** (Milkdown) with GitHub-flavored Markdown, Mermaid diagrams, fenced code blocks, images (proxied through Rust), and issue mentions with hover previews.
- **Comments** — Linear-style threads with replies, emoji reactions, `@`-mentions, and mention hover-cards; create, edit, and delete.
- **Sub-issues, relations, attachments**, and a per-issue **activity timeline** with semantic, color-coded event icons.

### Planning & overview

- **Plan my week** — ask the assistant for your week across all trackers and calendars, and let it move tasks to another day after you approve.

### Pull requests

#### GitHub

- **Master-detail PR workspace** with three `@me` queues — **My open PRs**, **Assigned to me**, and **Needs my review** — resolved server-side and deduped per queue.
- **Favorite repositories as scopes** — star a repo to get a scope containing all of its open PRs, backed by a searchable catalog of every repository you can reach. Group-by-repository is on by default and remembered.
- **Read-only PR drawer** with an **Overview** tab (cached-first, then live detail) and a **Diff** tab rendering unified file patches.
- **Per-PR badges** — open/draft, CI status, merge-conflict, and review decision, alongside author + avatar, comment count, repo, and relative update time.
- **GitHub contribution heatmap** — your real contribution calendar for the last year, beside Open / Needs-review / Changes-requested / Conflict metric tiles.
- **Linear chip** — a PR whose branch or title carries an issue identifier (e.g. `ENG-123`) links straight to that issue's tab in Astryn.
- **Device-flow sign-in (or classic PAT fallback)** stored in the OS keychain; degrades to a quiet "Connect GitHub" prompt when no token is set. Offline-first per-bucket cache with background sync.

#### Bitbucket Cloud

- **Its own PR workspace** with **My PRs**, **Needs My Review** (derived from favorite repositories), and favorite-repository scopes.
- **Cached-first Overview and Diff drawer**, shared with the GitHub workspace.
- **Atlassian API token and account email** stored in the OS keychain. Not yet verified against a live Bitbucket account.

### Chat and mail (read by the assistant)

Slack, Microsoft Teams, Google Chat, Gmail, and Linear notifications stay connected and sync in the background. There are no desktop Inbox pages; the local assistant reads these sources and notifications alert you to what needs attention.

#### Slack

- **Credential auto-detection** from a local Slack install where supported, or paste them manually; stored in the OS keychain with an explicit connected / unverified / not-configured status.

#### Microsoft Teams

- **Device-code sign-in** through Microsoft Graph, using your own app registration's client ID. Not yet verified against a live tenant.

### Langfuse traces (optional)

Off by default. Turn on **Settings → Assistant → Langfuse** to send a trace of each chat answer, daily brief, mail triage and notices check to your Langfuse server. It sends the full prompts (chat history, memories, mail and messages), the model's thinking and answers, and every tool call's arguments and result, including Google Classroom and Linear inbox results that Astryn otherwise does not store. Recognised credentials (private keys, bearer tokens, common key prefixes, `password=`, `api_key=`, `token=`) are masked first, which is not a guarantee. The keys are kept in your operating system's secure storage.

### Documentation browser

- **Three source types** that can be used together:
  - **GitHub repositories** — add any repo by URL or `owner/repo[/tree/branch]`. Files are cached for offline reading, and your GitHub token is reused.
  - **Local folders** — Markdown, plain text, and PDF files read in place, never copied, and rescanned on demand. PDFs render as real pages.
  - **ClickUp Docs** — pages cached for offline reading, with a ClickUp token in the OS keychain. Not yet verified against a live ClickUp account.
  - **Google Drive** — Google Docs, Slides (text only, no pictures), Markdown and text files in the folders or shared drives you pick, cached for offline reading.
- **Source switcher** in the page header, remembered as the default for new tabs — and because a doc is a tab, two split panes can read two different sources side by side.
- **Per-task "Docs & links"** — attach web links or documents from any source to a Linear issue or local task, with a title, note, and tags. Links are stored locally.
- **Hybrid search** — combines keyword search with local BGE-base-en-v1.5 embeddings (`npm run fetch-model`, ~660 MB including the +219 MB `model-f16.gguf` copy). Once you choose `llama-server` in **Settings → Assistant** (or from **Settings → Documentation**), a **Use the graphics card** switch lets indexing run in a temporary private process on your GPU, falling back to the processor if it cannot start. Each source also has a sync button to refresh and re-index it in place.

### Reports

- **Daily scrum and weekly review generators** over a `Asia/Dhaka` window that respects your configured workdays.
- **Deterministic fact sheet first** — the Markdown summary of what actually moved is always produced from your cached data, with no model involved.
- **Optional assistant write-up pass** on top, streamed token by token from your local `llama.cpp` server configured in **Settings → Assistant**. Reasoning-model `<think>` spans are stripped from the output. The AI provider choice with the built-in report model was removed on 2026-12-31 at the owner's request.
- When the assistant is off or unconfigured the fact sheet still generates; a failed model pass surfaces a sanitized reason and never loses the deterministic half.

### Inbox

Removed on 2027-01-01: Linear notifications, chat (Slack, Teams, Google Chat), and Gmail stay connected and keep syncing in the background; the assistant reads them and Rust sends desktop/phone notices instead.

### Workspace & navigation

- **Slim left sidebar** with five places — **Today** (Today + Reports), **Work** (Tickets, Google Tasks, GitHub PRs, GitLab MRs, Bitbucket PRs), **Calendar**, **News**, **Docs**, and **Settings** (beside Refresh in the footer). Places with no active screens are hidden; clicking a place reopens its last-used screen, and a compact tab row at the top of the pane switches between screens when a place has more than one active. The sidebar collapses to icons with tooltips (remembered) and auto-collapses in narrow windows.
- **On-demand workspace tabs and two-pane split view** — the workspace tab strip stays hidden while there is one pane with one tab, and appears as soon as you open extra tabs (`⌘/Ctrl + T`, right-click "Open in new tab", command palette) or split into two independent panes with a resizable divider (pointer and keyboard), pane swapping, and drag-to-split.
- **Ways to fill the right pane**: right-click a sidebar place, group tab, or workspace tab to open in right split, drag a tab across, or use the issue context menu / command palette ("Split pane right" or "Open issue in right split").
- **Drag-and-drop on @dnd-kit** for both tabs (reorder, move across panes, drag-to-split) and board cards — pointer **and** keyboard accessible.
- **Command palette** (`⌘/Ctrl + K`) for issue search, creation, go-to navigation across every view, resync actions, and opening a selected issue directly in the right split.
- **Keyboard shortcuts**: `⌘/Ctrl + T` new tab, `⌘/Ctrl + W` close tab, `⌘/Ctrl + [` back, `⌘/Ctrl + R` resync, `⌘/Ctrl + Shift + R` full resync, and `C` to create an issue.
- **Appearance controls** — four finishes (Graphite and Charcoal dark, Paper and Stone light), plus independent app zoom, icon scale, and editor text scale.
- **Modules and screen switches** — turn any integration or feature on or off in Settings → Modules, or switch off Tickets per integration (a screen disappears only when every active integration that owns it has it off). Disabling keeps tokens and cache; "Remove module data" deletes them.

### Foundation

- **Local-first data layer** backed by SQLite for fast cache reads and resilient, persisted workspace state.
- **Secure authentication** — provider and LLM credentials stored in the operating-system keychain, never in SQLite or returned to the webview.
- **All external API calls run in Rust**, exposed to the renderer as typed Tauri commands; the webview never receives a token.
- **Optimistic updates and background sync** with rollback handling, and all sync / error / rate-limit feedback through `goey-toast`.

## Premise

Remote providers such as Linear remain the source of truth for their data, and Astryn is the focused desktop workspace around them. Local tasks are the exception: they exist only in Astryn's SQLite database, which is why they have backups. The Rust core owns credentials, API access, synchronization, and SQLite persistence. The React renderer consumes typed Tauri commands and never receives API secrets.

This boundary lets the interface read from the local cache while each remote service stays its own canonical system.

## Architecture

| Layer | Responsibility |
| --- | --- |
| Tauri 2 | Desktop shell, command boundary, packaging |
| Rust | Provider and LLM access, keychain integration, sync, SQLite |
| React 19 + TypeScript | Workspace, calendar, task editing, command palette |
| TanStack Query | Renderer-side server-state coordination and optimistic updates |
| SQLite | Offline provider cache, sync state, app-owned metadata, and local tasks |

All outbound requests run in Rust. Tokens are stored through the OS keychain and are not written to local storage, SQLite, or frontend environment files.

## Requirements

To build from source:

- Node.js 20 or newer
- Rust stable toolchain
- [Tauri 2 platform prerequisites](https://v2.tauri.app/start/prerequisites/) for your operating system

Each integration is optional, and only needs its credentials if you turn it on. Add them in Settings:

- **Linear:** a personal API key
- **GitHub:** your own GitHub OAuth app's client ID (device flow, `repo` scope) or a **classic** personal access token (`repo` scope), for pull requests and documentation repositories
- **Bitbucket Cloud:** an Atlassian API token with the Bitbucket scopes `read:user`, `read:workspace`, `read:repository`, and `read:pullrequest`, plus your account email
- **Slack:** credentials auto-detected from a local Slack install where possible, or pasted manually
- **Microsoft Teams:** your own Microsoft app registration's client ID, and optionally a tenant
- **ClickUp:** an API token
- **Assistant:** a local `llama.cpp` server on this computer, for the assistant and optional report write-ups. Pick `llama-server` and your models list (`.ini`) or folder in **Settings → Assistant** to start, stop, and load or unload models without a terminal.

## Development

```bash
npm install
npm run tauri dev
```

`npm run tauri dev` is the primary loop: it launches the desktop app and runs Vite for you, so the Rust commands, SQLite cache, and keychain integration are all available. (`npm run dev` starts only the web frontend and cannot reach the Rust backend.)

The assistant reads Google Chat live when you ask about it, including direct messages; those results are not stored with the chat. Answers written without any lookup are marked **No lookup made**. A question that mentions mail, chats, tasks, the calendar or files must be looked up before it is answered.

## Building installers

Astryn packages to native installers for each platform via Tauri.

```bash
# Production desktop build for the current OS
npm run tauri build
```

After a Windows build, check that the app starts and can answer a chat message:

```bash
npm run check:launch
```

It opens the app for a few seconds on empty test data, with a fake model server.

Output lands in `src-tauri/target/release/bundle/`. The bundle `targets` is set to `all`, so each OS produces its native formats:

- **macOS** — `.app` and `.dmg`
- **Windows** — `.msi` and NSIS `.exe` (requires WebView2 + the MSVC toolchain)
- **Linux** — `.deb` and `.AppImage` (requires `libwebkit2gtk-4.1-dev`, `build-essential`, `libssl-dev`, `libayatana-appindicator3-dev`, `librsvg2-dev`, and a running Secret Service daemon such as `gnome-keyring`)

Tauri does not cross-compile desktop bundles — build each target on its own operating system.

## Quality checks

```bash
npm test                                                  # frontend tests (Vitest)
npm run build                                             # tsc typecheck + Vite build (frontend only)
cargo test  --manifest-path src-tauri/Cargo.toml          # Rust unit tests
cargo clippy --manifest-path src-tauri/Cargo.toml         # Rust lints
cargo fmt   --manifest-path src-tauri/Cargo.toml -- --check # Rust formatting
```

## Current scope

Astryn targets a single-user workflow and currently delivers the dashboard, local tasks, calendar, issue workspace, detail editing, activity timeline, the GitHub and Bitbucket pull-request workspaces, the local assistant, News, the phone web app, the documentation browser with per-task doc links, the daily and weekly report generators, the inbox, the command palette, and the two-pane split workspace. See [`requirements.md`](requirements.md) for the full plan.

## Privacy

Astryn has no server and no tracking; your data stays on your computer except where you connect a service. See the [privacy policy](PRIVACY.md).

## License

Licensed under the [Apache License 2.0](LICENSE).

Copyright 2026 Abrar Mahir Esam - ME.
