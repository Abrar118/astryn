# Astryn — Design & Handoff Doc

**Product:** Astryn — a local-first Linear power client (Phase 1) and Slack catch-up board (Phase 2, iteration 1)
**Audience:** coding agents (Claude Code, Codex) — see `AGENTS.md` for repository working rules
**Owner:** Abrar
**Status (v5.0.1):** Phase 1 milestones M0–M6 shipped (F9 per-task doc links landed 2026-10-29), plus a dashboard, a documentation browser, and LLM-assisted report generators beyond the original plan. Phase 2 iteration 1 (Slack catch-up board) is also shipped.
**Last updated:** 2026-10-29

---

## Implementation status

**Shipped**

- **M0 — Scaffold.** Tauri v2 + React 19 + Tailwind v4 + shadcn/ui, SQLite migrations, OS-keychain secret storage, the Rust Linear GraphQL proxy, the Home dual clock (Dhaka + Germany), and the Settings key-entry/connection flow.
- **M1 — Calendar + Drawer + Drag (F1–F3).** Month/week calendar with filters and the unscheduled rail, drag-to-reschedule, the shared issue detail (drawer **and** full-page tab) with inline editing, and a Milkdown markdown editor (GFM, Mermaid, code blocks, proxied images, issue mentions).
- **M2 — Activity timeline (F4).** Per-issue chronological activity in the issue drawer, built from live Linear history, with semantic, color-coded event icons. (The viewer-wide feed and `activity` cache table described in §9 F4 / §5 are not built.)
- **M3 — This Week agenda (F5 + F6). Removed.** Removed on 2026-12-31 at the owner's request; the assistant covers it (get_week, reschedule_task).
- **M4 — GitHub PR workspace (F7).** Three actionable viewer queues (needs-my-review / mine / assigned), favorite-repository views, row actions, a read-only live PR detail drawer, the real GitHub contribution heatmap, classic-PAT auth, and an offline-first per-scope cache. The involved bucket remains a backend compatibility cache but is not exposed in the page UI.
- **M5 — Dependency graph (F8). Removed.** Removed on 2026-12-31 at the owner's request.
- **M6 — Doc links (F9).** A "Docs & links" section in the task drawer and tab for every tracker (Linear issues and local tasks): web links or documents from any docs source, with title, note and tags, stored locally in `doc_links` (migration 0040) and owned by the Docs module. See `docs/superpowers/specs/2026-10-29-f9-doc-links-design.md`.

**Delivered beyond the original M0/M1 scope**

- **Issue list & board views** — grouping, persisted display options, and `@dnd-kit` board drag (cards → columns).
- **Linear-style comments** — threads, reactions, `@`-mentions, and mention hover-cards (reused on calendar chips).
- **Sub-issue parity** and a **label search/create** dropdown.
- **Two-pane split view** — independent tab groups, resizable divider (pointer + keyboard), pane swap, drag-to-split, and `@dnd-kit` tab drag (reorder + cross-pane move); persisted layout with migration.
- **Inbox (removed on 2027-01-01).** The desktop Inbox pages (Linear notifications, Slack, Teams, Google Chat, Gmail) were removed. Those accounts stay connected and keep syncing in the background; the local assistant reads them (`list_chats`, `get_chat`, `list_linear_inbox`, `list_mail`, `list_unanswered_mail`, `search_mail`, `get_mail_thread`), and Rust (`assistant/notices.rs`) sends desktop and content-free phone wake-up notices.
- **Command palette & global shortcuts** — go-to navigation, create, resync/full-resync, open-in-right-split, with `⌘/Ctrl`+`K`/`T`/`[`/`R` bindings.
- **Slack catch-up board** (Phase 2 iteration 1) — see §4 Slack and §11.
- **Dashboard** — the default destination: an action-first command center (ranked attention queue plus compact workload charts) over cached Linear, GitHub, Slack, Inbox, and Docs data; it never starts provider syncs of its own. See `docs/superpowers/specs/2026-07-26-app-dashboard-design.md`.
- **Documentation browser** — read-only, offline-cached markdown from one or more GitHub repositories (`docs_sources`), synced lazily per source with the GitHub token. Repository-wide, **not** the per-issue links of F9. See `docs/superpowers/specs/2026-06-24-docs-viewer-design.md`. **Local folders** are a second source kind: Markdown, plain text and PDF files read in place (never cached), rescanned on demand, PDFs rendered with pdf.js; Docs no longer needs GitHub. See `docs/superpowers/specs/2026-10-28-local-folder-docs-design.md`. **ClickUp Docs** are a third kind, through a new `clickup` provider module (token in the keychain, Rust client, pages cached for offline reading); live verification against ClickUp is pending. See `docs/superpowers/specs/2026-10-28-clickup-docs-design.md`. Docs search can optionally run BGE-base-en-v1.5 (`model-f16.gguf`) on the graphics card via a temporary, loopback-only `llama-server` process started only while embeddings are needed, falling back to the in-process model on error. Each source row in Settings → Documentation also offers a sync button that syncs (or rescans), re-indexes, and embeds that source.
- **Module system (spec 1).** Every integration (Linear, GitHub, Slack, AI/LLM) and feature (Docs, Reports, link previews) can be turned on or off in Settings → Modules. Enforcement is in Rust (`modules/`, a `require` guard on every command), and a first-run module picker sets the initial choice. Disabling keeps tokens and cache; "Remove module data" deletes them. Tickets can also be switched off per integration (Settings → Modules and the picker); a screen is hidden only when every active owner integration has it off, and Dashboard and Calendar always stay on.
- **Bitbucket Cloud code host (module spec 2a).** A `bitbucket` provider module (`code-host`) with its own PR workspace view ("Bitbucket PRs": My PRs, Needs My Review derived from favorite repositories, favorite-repository scopes, cached-first Overview/Diff drawer). The PR workspace components are provider-neutral (`features/prs/codeHost.ts`); GitHub behavior is unchanged. Auth is an Atlassian API token + account email in the keychain. Live verification against a Bitbucket account is pending. See `docs/superpowers/specs/2026-10-28-bitbucket-code-host-design.md`.
- **Microsoft Teams chat provider (module spec 2, chat part).** A `teams` module (provides `chat`) with its own catch-up board for unread Teams chats and @mentions, rendered by the provider-neutral `features/chat/` board that Slack now also uses. Microsoft Graph via a device-code sign-in (§4 Microsoft Teams). Live verification against a real tenant is pending. See `docs/superpowers/specs/2026-10-28-teams-chat-provider-design.md`.
- **Reports** — Daily Scrum and Weekly Review generators. Rust (`generators/facts.rs`) builds a deterministic fact sheet from the local cache (Linear issues + GitHub PRs); when the assistant is on and configured, the local `llama.cpp` model (`generators/llm.rs`, streamed) turns it into prose, with the fact sheet as the offline/off fallback. AI provider choice with the built-in report model: Removed on 2026-12-31 at the owner's request.

- **Live updates and notifications.** The app shell keeps GitHub, GitLab, Google Chat, Google Calendar, Gmail, Slack, Teams (and Jira/Linear) syncing while the app runs. Rust (`assistant/notices.rs`) raises desktop and content-free phone wake-up notifications every minute for rule-based items (even when the assistant is off) and, optionally via `checkMinutes` (0/15/30/60), checks new mail and chat with the local model (`replace: false`). No server, so no push from providers.
- **Jira tickets linked to code.** A Jira key in a branch name or title links GitHub, GitLab and Bitbucket pull requests to synced tickets. Matching happens when lists are read (`db/code_host.rs`), so nothing is stored. GitLab also keeps the owner's 50 latest merged MRs.
- **Dashboard memory.** "Needs you" puts what is new since the last look first and lets items be dismissed until they change (`needsMemory.ts`, stored on this computer). "My tickets" lists assigned Jira and Linear tickets with their merge request.
- **Tray.** `[CHOICE]` Closing the main window keeps the app running behind a tray icon (Settings → Appearance; off by default on Linux). Release builds allow one running copy.
- **Agent access (MCP).** Removed on 2026-12-31 at the owner's request.
- **WhatsApp module.** Removed on 2027-01-01 at the owner's request.
- **Several Google accounts (Phase 2a).** Multiple Google accounts share one user-supplied OAuth client (`google_client_id`, keychain `google_client_secret`) while each account keeps its own refresh token (`google_refresh_token` for migrated `default`, `google_refresh_token.<id>` for added accounts), granted scopes, service assignments (`google_accounts`, `google_account_services`, `google_account_sync`, migration 0080), and per-account access-token handle. Gmail, Calendar and Drive accept any number of accounts; Chat and Tasks accept one account (moving either wipes its old cache). Sync runs account by account so one failing account never stops or wipes the others, and Google links use `authuser=<email>`.
- **Gmail text, read and sent mail (Phase 2b).** `[CHOICE]` Gmail stays read-only (`gmail.readonly`), but the plain text of the last 30 days of inbox and sent mail is stored on this computer, unencrypted in the app database (never spam or trash; at most 500 messages per account on a full read, 20,000 characters each; no attachments or remote content; migration 0081). Signing out, turning Gmail off for an account and "Remove data" delete it. The assistant reads it with `list_mail`, `list_unanswered_mail`, `search_mail`, and `get_mail_thread` (including read mail): a cached-only query lists unanswered threads — newest message from someone else, addressed to the owner, not list or automated mail, older than 24 hours. **Changing Gmail** (added 2027-01-02) is off by default: "Let the assistant change Gmail" asks for `gmail.modify` in place of read-only (each account signs in again), and offers `send_mail` and `reply_mail`, which always wait for approval with every recipient and the full text on the card, take reply addresses from headers only, and are never retried after an unclear failure. `list_mail_attachments` and `read_mail_attachment` read text, CSV, HTML and PDF files up to 10 MB.
- **Google Classroom (read-only assistant access) and Google Slides (Drive sync).** A `google-classroom` provider module (no screen, no cache, four read-only Classroom scopes) gives the local assistant `list_classroom` and `get_classroom_course` live tools across any number of Google accounts. Google Drive sync also exports Google Slides presentations as plain text (no pictures) alongside Google Docs, Markdown and text files.
- **News.** A `news` feature module fetches public feeds from listed outlets and Google News every 30 minutes, groups stories locally with the bundled embedding model (regardless of the docs semantic search switch), caches article images under `<app data dir>/news-images/`, exposes `list_news` / `get_news_story` read-only assistant tools, phone API routes (`/api/news*`), a Rust-appended brief section for recent multi-outlet stories, and on-demand neutral summaries from the local model.
- **News pages.** Desktop adds a **News** sidebar place (after Calendar) with topic chips, Saved, search, refresh/source status, lazy cached thumbnails, and a responsive list-and-reader layout (collapsing to a single pane with a Back button below 900 px). The phone companion adds a **News** tab (after Today, hidden when the module is off) with full-screen snap-scrolling story cards, nearby-only image loading, pull-to-refresh, `New stories` pill on live updates, Listen (speech synthesis), Save, Share, and a neutral-summary bottom sheet with HTTPS-only source links.
- **Gmail batched catch-up sync.** Reads at most 80 messages per account per sync (staying under Google's 6,000 quota units/minute limit at 60 units per `format=full` read), saves unfinished ids and the starting history id in `google_account_sync` under `gmail_catch_up` (wiped alongside `gmail_history_id`), syncs accounts concurrently, keeps partial progress on rate limits and errors without error toasts for rate limits, polls every 65 seconds while catching up, and shows a quiet status line on GmailPage.
- **Files.** A `files` feature module (added 2027-01-02) opens Markdown, text, LaTeX and PDF files in folders the owner picks (`src-tauri/src/files/`, migration 0088). Every path is resolved and checked to stay inside its folder before each read and write; saves are refused when the file changed on disk, keep line endings, and replace the file atomically. A chat message can be about the open file: that turn gets only `list_files`, `read_file`, `edit_file`, `create_file`, the knowledge pages, skills and chat search, and 16 tool rounds (`build_latex` too). LaTeX builds use the latexmk or pdflatex already on a Mac or Linux PC, with shell escape off, latexmkrc files ignored, file access limited to the project folder, a 2 minute limit and a temporary build folder (migration 0089 records the PDFs Astryn made). Word and PDF files, slide decks, diagrams and scripts run in the `astryn-tools` container (`tools-image/`, built from Settings → AI): no network, 1 GB, 2 CPUs, 256 processes, read-only, not root, 2 minutes; only named results are copied back, with undo, and a file changed since Astryn made it is never rebuilt over. Mermaid is drawn by the app window. Adding a Python package to the container waits for approval. Web search (a SearXNG container on 127.0.0.1) and page reading (`src-tauri/src/web/`) are off until turned on in Settings, are offered only in file chats, and open only addresses the owner typed or a search in that chat returned, refusing private addresses on every redirect. Edits are written at once and can be accepted or undone; undo never overwrites a change made by hand.
- **Assistant panel resizing.** A subtle left-edge drag handle (hidden below 640 px) resizes the Assistant drawer between 320 px and `min(900 px, 70% of window)` with pointer capture, keyboard controls (`ArrowLeft`/`ArrowRight` by 20 px, `Home`/`End`), double-click reset to 420 px, resize re-clamping, and persisted width in `localStorage["astryn.assistantWidth"]`.
- **Docs search relevance and file-name matching.** Semantic hits require cosine similarity `>= 0.55`, keyword search omits common English stop words (when another word remains) and ranks all-word matches ahead of partial matches without duplicates, and file-name/path matches (including unindexed local PDFs) appear first (up to 8, marked `nameMatch`) with folder path snippets before deduplicated text hits.
- **Assistant task, comment, reminder, and docs-sync tools.** Adds read tools (`find_tasks`, `get_task`, `task_options`, `list_docs_sources`), serialized `sync_docs` (reusing `resync_docs_source` without awaiting background embedding), and approval-gated write tools (`create_task`, `edit_task`, `delete_task_item`, `comment_on_linear_issue`, `set_reminder`, `complete_reminder`, `reopen_reminder`, `delete_reminder`) backed by existing commands, team-scoped validation, plain-word summaries, and shared approval-kind labels on desktop and phone (`src/lib/approvalLabels.ts`).

**Planned:** multiple color themes (§3 UI direction).

---

## 0. How to read this doc

Tag legend (used throughout):

- `[REQ]` — a hard requirement. Do not change without asking.
- `[CHOICE]` — a decision made for you with a default. You may swap it if you have a concrete reason, but state the reason in your commit/PR. Defaults are chosen to minimize risk.
- `[EXT]` — explicitly out of scope for now / future extension. Do **not** build these yet; just don't architect in a way that blocks them.

When the Linear or GitHub API shape in this doc disagrees with reality, **the live API wins** — introspect the Linear GraphQL schema before writing queries and adjust. The queries here are accurate to the best of our knowledge but should be verified, not trusted blindly.

---

## 1. Goal & context

**Astryn** is a local-first desktop app that acts as a **power client for Linear** — covering workflows Linear's own UI and existing third-party tools (LinCal, Morgen, Reclaim) don't. It is Phase 1 of a larger personal "command center". Phase 2 iteration 1 ships a read-only Slack catch-up board (unread mentions, DMs, threads, and channels for one workspace). The data layer does not assume Linear is the only source forever.

The user already lives in Linear for issue tracking at work. The point of this app is a faster, richer, single-pane view: a real calendar, inline detail editing, and GitHub PR status tied to issues.

---

## 2. Scope

### In scope (Phase 1) `[REQ]`

1. **Calendar view** of issues by due date.
2. **Side-drawer issue details** (ClickUp-style) opened on click, with inline editing.
3. **Draggable calendar tasks** — drag an issue to a new day to reschedule its due date.
4. **"My activity" timeline** — a chronological feed of the user's own actions/changes.
5. ~~"This Week" agenda~~ — removed on 2026-12-31 at the owner's request; the assistant covers it (get_week, reschedule_task).
6. **GitHub PR workspace** — a standalone view of My PRs, Assigned to Me, Needs My Review, and all open PRs in locally favorited repositories, with a read-only on-demand detail drawer.
8. **Related docs & link storage** per issue (local-first).

### In scope (Phase 2, iteration 1) `[REQ]`

9. **Slack catch-up board** — read-only unread mentions/DMs/threads/channels for one workspace. Surfaces what needs attention since last session, with Linear issue chips on relevant messages and an "Open in Slack" deep link. Auth is session-token auto-extraction on macOS or a pasted `xoxp` user token (see §4); no OAuth server required.

### In scope (Phase 3): personal assistant `[REQ]`

Owner decision, 2026-12-30. Built in this order; each step must build and run on its own before the next starts.

10. **Lighter app, simpler navigation** — a disabled module loads no screen code, opens no provider connection and runs no timer or sync (its compiled Rust code stays in the binary). A sidebar with Today, Inbox, Work, Calendar, Docs and Settings replaces the dock.
11. **Several Google accounts** — sign-in, scopes and sync state per account, with the owner choosing which account serves Gmail, Calendar, Drive, Chat and Tasks (**Phase 2a shipped**, migration 0080; **Phase 2b**, Gmail text, read and sent mail for unanswered-thread triage, shipped, migration 0081; live verification pending).
12. **Assistant** — a local model (Qwen4 through the owner's llama.cpp router) triages new items and offers a morning brief, chat, memory and an approval queue. Without a model, the fixed ranking still works.
13. **Phone companion** — a small web app for the brief, chat, approvals and notifications, reached only over the owner's private network (Tailscale) with its own login.
14. **Actions** — calendar events, Jira comments and transitions, starting Claude Code or Antigravity in an allowlisted project folder, pushing a branch and opening a PR or MR.

Assistant rules:

- Without approval it may only read and summarize. Every other action, setting a reminder included, needs the owner's explicit approval (changed on 2027-01-02: every create waits).
- The step that reads mail, chat or ticket text has no tools, because that text is untrusted.
- It never pushes to a default branch.

### Out of scope `[EXT]`

- Slack huddles (live socket), reply/compose, mark-as-read, multi-workspace Slack, and Slack/Discord OAuth.
- Discord integration.
- Multi-user / team sharing. This is a single-user personal tool.
- Posting agenda/standup text to Slack/Discord (in-app only).
- OAuth-based Linear auth (Phase 1 uses a personal API key — see §4).

---

## 3. Tech stack

- **Shell:** Tauri v2 `[REQ]` (cross-platform desktop, matches existing tooling).
- **Backend (Tauri core):** Rust. Owns all secrets and all outbound API calls. `[REQ]`
- **Frontend:** React + TypeScript + Vite `[REQ]` (resolved — not Svelte/Solid; this also keeps `goey-toast`, which is React-only, valid).
- **Styling:** Tailwind CSS **v4** + **shadcn/ui** `[REQ]`. Note Tailwind v4 specifics: CSS-first config via `@theme` in the stylesheet (no `tailwind.config.js` by default), `@import "tailwindcss"`, and the new Vite plugin `@tailwindcss/vite`. Use the shadcn CLI's Tailwind-v4-compatible setup. Define each theme's palette (see §3 UI direction) as CSS-variable tokens so shadcn components inherit it.
- **Server-state/cache layer:** TanStack Query against Tauri commands `[CHOICE]`.
- **Local DB:** SQLite via `sqlx` (Rust side) `[REQ]`. The frontend never touches SQLite directly — it goes through Tauri commands.
- **Secret storage:** OS keychain via the `keyring` crate (or Tauri's secure store plugin) `[REQ]`. **No tokens in SQLite, env files, or the webview.**
- **Calendar UI:** FullCalendar (React adapter) `[CHOICE]` — has drag-and-drop and day/week/month out of the box.
- **HTTP/GraphQL (Rust):** `reqwest` + hand-written GraphQL request bodies, or `graphql-client` if you want typed queries `[CHOICE]`.
- **Toasts/notifications (in-app):** `goey-toast` `[REQ]` — https://goey-toast.vercel.app/ . The npm package is `goey-toast`; it exports `GooeyToaster` / `gooeyToast` and needs `goey-toast/styles.css`. React-only morphing toast library with promise tracking; use it for all in-app feedback (sync status, errors, optimistic-write rollbacks, promise toasts for in-flight mutations). Follow the install + API on that site; do not substitute another toast library.
- **UI design skill:** `impeccable` `[CHOICE]` (installed per project in `.claude/skills/` and `.agents/skills/`) — use it for all UI/UX work: `shape` before building a screen, `critique`/`audit`/`polish`/`harden` on existing ones. It reads `PRODUCT.md` (product truth) and `DESIGN.md` (visual system) at the repo root; keep both current. `ui-ux-pro-max` remains available as a reference for palettes, UX guidelines, and stack-specific patterns. Swapped from `ui-ux-pro-max` on 2026-10-27 by the owner's decision, alongside the design-direction change below.

### Hard architectural rule `[REQ]`

All Linear, GitHub, Slack, documentation-source, LLM, image-proxy, and link-preview requests happen in **Rust**, not the webview. The Rust core holds the tokens, executes GraphQL/REST, writes results to SQLite, and exposes typed Tauri commands to the frontend. The webview is a pure consumer of local data + command results. This keeps tokens out of the renderer and makes the cache authoritative.

### UI & design direction `[REQ]`

*Revised 2026-10-27.* Astryn is its own product, not a Linear skin. Linear is a **reference, not a mandate**: where a surface represents Linear data (issue rows, drawer, states, comments), its UX should stay familiar to Linear users; everywhere else, better UX wins over matching Linear. Product truth lives in `PRODUCT.md`; the visual system is recorded in `DESIGN.md`. Target this character:

- **Sober and matte.** No gradients, glows, neon, or "AI-style" color washes (purple-to-blue, glassy accents). Flat surfaces separated by hairline borders and quiet tonal steps, not heavy cards or shadows.
- **Multiple selectable color themes** `[REQ]`, each sober and meeting WCAG 2.2 AA contrast. Dark remains the default.
- **Dense but calm:** tight vertical rhythm, built for all-day use beside other tools.
- **Typography:** Geist `[CHOICE]` (swapped from the original Inter suggestion in M0 because it is the shadcn/ui default and ships via `@fontsource-variable/geist`), small base size (~13–14px), medium weight for labels, high legibility. No decorative fonts.
- **Snappy and keyboard-driven:** instant transitions (no slow animations), hover affordances, and a **Cmd/Ctrl+K command palette** as a first-class navigation primitive `[CHOICE but strongly encouraged]`.
- **Motion is minimal and functional** — the one place expressive motion is welcome is `goey-toast` notifications. Everything else stays quick and understated.
- Component patterns to mirror: the right-side **issue detail panel** (matches F2's drawer), compact list rows with state dots, inline editable fields, and quiet empty states.

- **Accessibility:** keyboard-first (every flow operable without a pointer) and WCAG 2.2 AA contrast in every theme `[REQ]`.

Use the `impeccable` skill to execute this direction; this section is the *intent*, the skill is the *how*. When in doubt about a Linear-data component, match how Linear does it; otherwise follow `DESIGN.md`.

### Module architecture `[REQ]` — specs 1 (registry + enable/disable), 2a (Bitbucket code host), the spec 2 chat provider (Teams) and 3 (swappable tracker) shipped

*Added 2026-10-27.* Astryn becomes a **module-based** app. Every integration is a module the owner can enable, disable, or add as their tool stack changes — including the **issue tracker** itself (Linear today; Jira or another tracker could replace it). Examples: turn Slack off, add Microsoft Teams, add Bitbucket alongside or instead of GitHub.

Requirements to design for (details undecided; brainstorm a spec in `docs/superpowers/specs/` before building):

- A disabled module disappears from navigation, the sidebar, the command palette, Today, and Settings sections, and stops all of its sync/polling; the rest of the app keeps working.
- Cross-cutting surfaces (Dashboard, Calendar, Reports, Linear chips on PRs/messages) consume **capabilities** (tracker, code host, chat, docs source, LLM) rather than a hard-coded provider.
- Each module owns its Rust client, credential provider, keychain accounts, migrations/tables, Tauri commands, and frontend feature folder. Defined behavior is needed for credentials and cached data when a module is disabled or removed.
- The existing seams (`*CredentialProvider` traits, per-provider `commands/` and `db/` modules, `src/features/<feature>/`) are the starting point; the Rust-only network rule and keychain-only secrets still apply to every module.
- Single-user only; modules are compiled into the app, not third-party plugins, unless the owner decides otherwise.

### Assets (icons & favicons) `[REQ]`

The app icon is drawn in **`src-tauri/icons/source/`** (`app-icon.svg` for the desktop, `phone-icon.svg` full square for the phone). To change it, render `app-icon.svg` to a 1024px PNG and run `npx tauri icon <png>`; export `phone-icon.svg` to `phone-icon-256.png` and `phone-icon-512.png`; copy `128x128.png` to `public/icons/astryn-128.png`, the favicon. If a needed icon is missing from the folder, ask before pulling in an external icon library.

### Time, locale & clock `[REQ]`

- **Base timezone is `Asia/Dhaka` (UTC+6).** All date/time logic — due-date bucketing and activity-feed grouping ("Today/Yesterday") — is computed in Bangladesh local time, not UTC and not the machine's locale.
- **Week starts on Sunday** (drives report windows and any calendar week view).
- ~~**Home view shows a live dual clock**~~ — *removed 2026-10-27 by the owner's decision* (the Dhaka/Germany badges in the tab strip and Dashboard header are gone). If a Germany time display returns, use the `Europe/Berlin` IANA zone, never a fixed offset.

---

## 4. Authentication

### Linear `[CHOICE: personal API key]`

Phase 1 uses a **Linear personal API key** (user generates it at Linear → Settings → Security & access → Personal API keys). It's the fastest path for a single-user tool and avoids running an OAuth callback server.

- Store the key in the OS keychain on first run via a settings screen.
- Send it as the `Authorization` header (the raw key, no `Bearer` prefix — Linear personal keys are sent as-is; verify against current docs).
- Endpoint: `https://api.linear.app/graphql`.
- `[EXT]` OAuth2 flow for multi-account later. Don't build it now, but keep the auth module behind a trait/interface so a second provider can slot in.

### Slack `[CHOICE: session-token auto-extraction (macOS); xoxp manual fallback]`

Phase 2 iteration 1 uses **two complementary auth modes**:

**Primary — session-token (xoxc/xoxd) auto-extraction (macOS)** `[REQ]`

On macOS the app can extract credentials automatically from the locally installed Slack desktop app without any manual token entry:

- **`xoxc`** — the session token, stored in Slack's Chromium-based local storage (LevelDB files under `~/Library/Application Support/Slack/Local Storage/leveldb/`). The `slack/extract.rs` module scans `.ldb`/`.log` files for the first `xoxc-…` match.
- **`xoxd`** — the `d` session cookie, stored encrypted in `~/Library/Application Support/Slack/Cookies` (a Chromium SQLite DB). The cookie is AES-128-CBC decrypted using the "Slack Safe Storage" key from the macOS login keychain (PBKDF2-HMAC-SHA1, salt `saltysalt`, 1003 iterations, 16-byte key, IV = 16×`0x20`).
- Both values are stored in the OS keychain: `xoxc` under account `slack_user_token`, `xoxd` under account `slack_cookie_d` (same service `com.orion.astryn`).
- All Slack Web API calls send **both**: `Authorization: Bearer <xoxc>` header **and** `Cookie: d=<xoxd>` header (required by the internal API that underpins the desktop app; the `d` cookie carries the session context without which the bearer token is rejected).
- **`SlackAuth { authorization, cookie }`** is the credential struct passed from `SlackCredentialProvider` to `SlackClient`; `PersonalTokenProvider::new(store, token_acct, cookie_acct)` is the concrete provider.
- **Self-healing rotation:** the `detect_slack_credentials` Tauri command (called from the Settings "Detect from Slack app" button, and can be re-invoked on rotation) re-extracts and overwrites the stored values. If a Slack API call returns HTTP 401, the app surfaces a "reconnect" toast rather than silently failing.
- **ToS/employer caveat** `[REQ]`: auto-extraction reads files the user owns on their local machine but Slack's Terms of Service do not officially support this access pattern — this is a power-user tool for a personal desktop client. Users should be aware their employer's Slack policies may also apply. The caveat is noted here; the app does not gate or warn at runtime.

**Alternate — `xoxp` manual token (installable-workspace mode)** `[CHOICE]`

If the user has an installable Slack app and an `xoxp-…` user token with the required scopes, they can paste it into Settings as the `slack_user_token` (no `slack_cookie_d` required). In this mode the `d` cookie field is empty and the client sends only `Authorization: Bearer <xoxp>`. Required scopes: `channels:history`, `channels:read`, `groups:history`, `groups:read`, `im:history`, `im:read`, `mpim:history`, `mpim:read`, `users:read` (optional; name/avatar enrichment), `team:read`.

**Common rules (both modes)**

- `SlackCredentialProvider` is the auth seam (mirrors `LinearCredentialProvider` / `GithubCredentialProvider`): it reads credentials from `SecretStore` and surfaces them to `SlackClient`. This is the OAuth-later seam — a future implementation can swap in without changing call sites. `[EXT]` Full Slack OAuth2 flow; multi-workspace support.
- Credentials **never** reach the webview, are never persisted in SQLite or logs, and Settings clears inputs immediately after saving — the same rules as §4 Linear / GitHub.
- The app degrades gracefully if no credentials are set (the Slack inbox tab shows a "Connect Slack" prompt).

`[EXT]` Windows/Linux auto-extraction (those platforms use a different key-derivation path); huddles (live socket). The manual `xoxp` fallback covers Windows/Linux users today.

### Microsoft Teams `[CHOICE: OAuth device-code flow, user-supplied app registration]`

- The user registers a public-client app in Microsoft Entra ID ("Allow public client flows" on) and enters its Application (client) ID, plus an optional tenant (default `organizations`), in Settings → Teams. Client ID and tenant are config in `settings` (`teams_client_id`, `teams_tenant`), validated before use.
- Sign-in is the OAuth 2.0 device authorization grant against `login.microsoftonline.com` (v2): Rust requests a code, the user enters it at `https://microsoft.com/devicelogin`, Rust polls the token endpoint. The `device_code` never leaves Rust. Delegated scopes: `offline_access User.Read Chat.Read` (no admin consent).
- Only the refresh token is stored, in the OS keychain, split into ≤1,000-char chunks under `teams_refresh_token.0` … `.7` (Windows Credential Manager caps a secret at 1,280 UTF-16 chars). Access tokens live in memory for one request batch and are never persisted. `TeamsCredentialProvider` is the auth seam.
- v1 reads **chats only** (1:1, group, meeting): Graph has no per-user read marker for channel messages, and `ChannelMessage.Read.All` needs admin consent. Read-only; no reply or mark-as-read.

### GitHub `[CHOICE: OAuth device flow or classic PAT]`

The primary sign-in uses GitHub's OAuth 2.0 device flow (`repo` scope) with the user's own GitHub OAuth App client ID (no client secret; saved as setting `github_client_id`). The `device_code` stays in memory in Rust only, and the resulting access token is verified with `viewer { login }` before replacing the stored token and cache. A **classic personal access token** with `repo` scope remains as a fallback (add `read:org` only if org/team membership is queried or testing proves it is required). Stored in the keychain (account `github_token`) and sent as `Authorization: Bearer <token>`. Optional — the app degrades gracefully if no token is set (the dashboard shows a "Connect GitHub" prompt). Classic (not fine-grained) is chosen because fine-grained tokens cannot reliably cover arbitrary collaborations; document the broad-access trade-off and the SAML-SSO authorization requirement. The same token also backs the documentation browser.

### Bitbucket Cloud `[CHOICE: Atlassian API token]`

An Atlassian API token with the Bitbucket scopes `read:user`, `read:workspace`, `read:repository`, and `read:pullrequest`, sent as HTTP Basic with the Atlassian account email (a legacy app password works the same way with the Bitbucket username). Both parts live in the keychain (accounts `bitbucket_email`, `bitbucket_token`) behind `BitbucketCredentialProvider`; neither reaches the webview. All calls go to `https://api.bitbucket.org/2.0`, and pagination links outside it are rejected. Optional — with no credentials the Bitbucket PR view shows a "Connect Bitbucket" prompt.

### Assistant model (llama.cpp on this computer) `[CHOICE: loopback llama.cpp server]`

Optional. Address (default `http://127.0.0.1:8080`) and model name (default `qwen4-35b-a3b`) are app settings; the optional API key is stored in the keychain (account `llm_api_key`) and never returned to the webview. Astryn can start and stop `llama-server` directly (no terminal needed) and load or unload models from Settings → Assistant or the assistant header popover; the chosen `llama_server_path` is shared with docs search GPU indexing (gated by `docs_gpu`). On Windows the server and its model children run inside a Job Object with `KILL_ON_JOB_CLOSE` (process group on Unix). Powers both the local assistant and optional Report write-ups. When the assistant is off or unconfigured, Reports show plain facts only. AI provider choice with the built-in report model: Removed on 2026-12-31 at the owner's request.

---

## 5. Data model (SQLite)

The local DB is a **cache + a small amount of app-owned data**. Linear is the source of truth for issues; the app owns doc links, sync cursors, and settings.

This is the target schema, not a migration listing — `src-tauri/migrations/` is authoritative. `comments` and `activity` are **not created yet** (both are read live in the drawer). `doc_links` (M6, migration 0040) is keyed by `tracker` + `task_id` and has a `kind` (`url` | `doc`) with `source_id` / `doc_path` for documents in a docs source; see the F9 spec. Created tables not shown below: `pending_issue_deletes` (offline delete queue) and the documentation browser's `docs_sources`, `docs_files` (keyed by `source_id, path`), and `docs_sync_meta` (one row per source).

```sql
-- Cached Linear issues
CREATE TABLE issues (
  id           TEXT PRIMARY KEY,      -- Linear issue id (UUID)
  identifier   TEXT NOT NULL,         -- e.g. "ENG-123"
  title        TEXT NOT NULL,
  description  TEXT,                  -- markdown
  due_date     TEXT,                  -- ISO date or NULL
  priority     INTEGER,               -- 0..4
  estimate     REAL,
  url          TEXT NOT NULL,
  state_id     TEXT,
  state_name   TEXT,
  state_type   TEXT,                  -- backlog|unstarted|started|completed|canceled
  state_color  TEXT,
  assignee_id  TEXT,
  assignee_name TEXT,
  team_id      TEXT,
  team_key     TEXT,
  project_id   TEXT,
  project_name TEXT,
  cycle_id     TEXT,
  parent_id    TEXT,                  -- for hierarchy
  created_at   TEXT NOT NULL,
  updated_at   TEXT NOT NULL,         -- used as sync cursor
  synced_at    TEXT NOT NULL,
  raw_json     TEXT                   -- full node, for fields not yet modeled
);
CREATE INDEX idx_issues_due ON issues(due_date);
CREATE INDEX idx_issues_assignee ON issues(assignee_id);
CREATE INDEX idx_issues_parent ON issues(parent_id);
CREATE INDEX idx_issues_updated ON issues(updated_at);

CREATE TABLE labels (
  issue_id TEXT NOT NULL,
  label_id TEXT NOT NULL,
  name     TEXT,
  color    TEXT,
  PRIMARY KEY (issue_id, label_id)
);

-- blocks / blocked_by / related / duplicate (denormalized for agenda rendering; added M3)
CREATE TABLE relations (
  issue_id              TEXT NOT NULL,
  related_issue_id      TEXT NOT NULL,
  type                  TEXT NOT NULL,   -- blocks | blocked_by | related | duplicate
  related_identifier    TEXT,
  related_title         TEXT,
  related_state_name    TEXT,
  related_state_type    TEXT,
  related_state_color   TEXT,
  PRIMARY KEY (issue_id, related_issue_id, type)
);
CREATE INDEX idx_relations_issue ON relations(issue_id);

CREATE TABLE comments (
  id         TEXT PRIMARY KEY,
  issue_id   TEXT NOT NULL,
  body       TEXT,
  user_id    TEXT,
  user_name  TEXT,
  created_at TEXT NOT NULL
);

-- Normalized activity feed (feature 4). Built from issue history + comments.
CREATE TABLE activity (
  id         TEXT PRIMARY KEY,
  issue_id   TEXT NOT NULL,
  type       TEXT NOT NULL,          -- state_change|assigned|comment|created|due_changed|...
  actor_id   TEXT,
  actor_name TEXT,
  summary    TEXT,                   -- human-readable, pre-rendered
  from_value TEXT,
  to_value   TEXT,
  created_at TEXT NOT NULL
);
CREATE INDEX idx_activity_created ON activity(created_at);

-- App-owned: docs & links per issue (feature 9). Local-only, richer than Linear attachments.
CREATE TABLE doc_links (
  id         TEXT PRIMARY KEY,        -- app-generated UUID
  issue_id   TEXT NOT NULL,
  url        TEXT NOT NULL,
  title      TEXT,
  note       TEXT,
  tags       TEXT,                    -- comma-separated or JSON array
  created_at TEXT NOT NULL
);
CREATE INDEX idx_doclinks_issue ON doc_links(issue_id);

-- GitHub PRs — viewer and favorite-repository scopes (feature 7, M4)
CREATE TABLE github_prs (
  id                TEXT NOT NULL,     -- "owner/repo#number"
  bucket            TEXT NOT NULL,     -- needs_review | mine | assigned | involved | repo:<lowercase owner/name>
  repo              TEXT NOT NULL,     -- "owner/name"
  number            INTEGER NOT NULL,
  title             TEXT,
  draft             INTEGER,           -- bool (every cached row is an OPEN PR; see note)
  mergeable         TEXT,              -- mergeable | conflicting | unknown
  ci_status         TEXT,              -- success | failure | pending | none
  review_decision   TEXT,             -- approved | changes_requested | review_required | NULL (overall PR review status)
  author_login      TEXT,
  author_avatar     TEXT,
  comment_count     INTEGER,
  branch            TEXT,              -- headRefName
  url               TEXT,
  linear_identifier TEXT,             -- normalized uppercase id extracted from branch/title (e.g. "ENG-123"), nullable
  updated_at        TEXT,             -- PR updatedAt (ISO)
  synced_at         TEXT NOT NULL,
  PRIMARY KEY (id, bucket)
);
CREATE INDEX idx_github_prs_bucket ON github_prs(bucket);
CREATE INDEX idx_github_prs_linear_identifier ON github_prs(linear_identifier);

-- Per-bucket sync metadata so truncation/staleness survive restart.
CREATE TABLE github_sync_meta (
  bucket         TEXT PRIMARY KEY,     -- viewer bucket or repo:<lowercase owner/name>
  fetched_count  INTEGER NOT NULL,
  truncated      INTEGER NOT NULL,     -- bool: cap (300) was hit
  last_synced_at TEXT
);

-- Slack catch-up board (Phase 2, iteration 1)
CREATE TABLE slack_conversations (
  id               TEXT PRIMARY KEY,     -- Slack channel/DM/group-DM id
  kind             TEXT NOT NULL,        -- channel | dm | group_dm
  name             TEXT,                 -- channel name or NULL for DMs
  partner_user_id  TEXT,                 -- for DMs: the other user's id
  is_member        INTEGER NOT NULL,     -- bool
  last_read        TEXT,                 -- Slack ts watermark
  unread_count     INTEGER,              -- display count from conversations.info
  synced_at        TEXT NOT NULL
);

CREATE TABLE slack_messages (
  ts              TEXT NOT NULL,
  conversation_id TEXT NOT NULL,
  user_id         TEXT,
  user_name       TEXT,                  -- NULL until iteration-2 users.info enrichment
  user_avatar     TEXT,                  -- NULL until iteration-2
  text            TEXT NOT NULL,
  thread_ts       TEXT,
  reply_count     INTEGER,
  latest_reply    TEXT,                  -- ts of the most recent reply
  has_mention     INTEGER NOT NULL,      -- bool: viewer is @-mentioned or broadcast
  linear_id       TEXT,                  -- normalized Linear identifier, e.g. "ENG-123"
  synced_at       TEXT NOT NULL,
  PRIMARY KEY (ts, conversation_id)
);
CREATE INDEX idx_slack_messages_conv ON slack_messages(conversation_id);
CREATE INDEX idx_slack_messages_thread ON slack_messages(thread_ts);
CREATE INDEX idx_slack_messages_linear ON slack_messages(linear_id);

CREATE TABLE slack_users (
  id        TEXT PRIMARY KEY,
  name      TEXT,                        -- display_name preferred, real_name fallback
  avatar    TEXT                         -- image_48 URL
);

-- Per-workspace sync metadata (workspace = one token for now)
CREATE TABLE slack_sync_meta (
  key        TEXT PRIMARY KEY,           -- e.g. "last_synced_at", "viewer_id", "workspace_name"
  value      TEXT
);

-- Sync bookkeeping
CREATE TABLE sync_cursors (
  source TEXT NOT NULL,               -- "linear_issues" | "github" | ...
  key    TEXT NOT NULL,               -- e.g. "last_updated_at"
  value  TEXT,
  PRIMARY KEY (source, key)
);

CREATE TABLE settings (
  key   TEXT PRIMARY KEY,
  value TEXT
);
```

`[REQ]` Secrets are **never** stored in these tables. Keychain only.

> **Slack keychain accounts (no new tables):** the session-token auth uses two keychain entries under service `com.orion.astryn`: `slack_user_token` (the `xoxc-…` session token) and `slack_cookie_d` (the AES-decrypted `xoxd-…` cookie value). Neither is cached in SQLite; the existing `slack_sync_meta` / `slack_conversations` / `slack_messages` / `slack_users` tables cover sync state only.

---

## 6. Sync strategy

- **Initial sync:** pull **all issues across all teams in the `GAM Health Solutions` workspace** (resolved scope — not limited to the user's teams or their own assignments). Page through `issues` 100 at a time, upsert into `issues`/`labels`/`relations`/`comments`. If the personal API key has access to more than one organization, filter to GAM Health Solutions; if it's the only workspace, no filter is needed.
- **Incremental sync:** store the max `updatedAt` seen in `sync_cursors`. On refresh, query `issues(filter: { updatedAt: { gt: $cursor } })` and upsert. This keeps refreshes cheap.
- **Trigger:** manual "refresh" button + a configurable interval poll (default 5 min) `[CHOICE]`. `[EXT]` Linear webhooks via a relay later — not now.
- **GitHub sync:** background refresh on the PR workspace opening + a 5-minute poll while open. Each viewer bucket and favorite-repository scope is fetched to completion (cap 300, `sort:updated-desc`) and committed independently in one transaction (delete+insert+meta), so a partial/failed fetch never empties a scope. Favorite repositories use `repo:owner/name is:pr is:open sort:updated-desc`; favorite names are app-owned settings and their cached scope is deleted when unfavorited. Rate limits: parse GraphQL `errors` on HTTP 200 and treat throttled 403 as rate-limited.
- **Rate limits:** Linear uses complexity-based rate limiting — keep query depth modest, request only needed fields, and back off on `429`. Surface a non-blocking toast if throttled.
- **Slack sync (Phase 2 iter 1):** triggered on catch-up board open and by a 5-minute background poll while the board is visible. The sync runs `replace_catchup`: paginate `conversations.list` → for each member conversation call `conversations.info` (unread count + `last_read`) → for conversations with unreads fetch `conversations.history` since `last_read` → assemble mentions/threads. The entire result is written in one SQLite transaction (delete-then-insert across the 3 cache tables — `slack_conversations`, `slack_messages`, `slack_users` — plus an upsert of `slack_sync_meta`) so a partial/failed sync never leaves the board in a half-updated state. `auth.test` is called first; if it fails the board shows a "Connect Slack" prompt rather than an error. Rate limits: Slack Tier-2/3 methods; back off on 429 with the `Retry-After` header. Offline-first: the board reads the cache and shows data even without network.

---

## 7. Linear GraphQL reference

> Verify field names against live introspection before relying on these. Representative, not authoritative.

**Identify the current user (for "me" filters and activity):**
```graphql
query { viewer { id name email } }
```

**Issue list (paged), with everything the cache needs:**
```graphql
query Issues($after: String, $filter: IssueFilter) {
  issues(first: 100, after: $after, filter: $filter) {
    pageInfo { hasNextPage endCursor }
    nodes {
      id identifier title description dueDate priority estimate url
      createdAt updatedAt
      state { id name type color }
      assignee { id name }
      team { id key }
      project { id name }
      cycle { id }
      parent { id }
      labels { nodes { id name color } }
      relations { nodes { type relatedIssue { id identifier } } }
      attachments { nodes { id title subtitle url sourceType metadata } }
    }
  }
}
```

**Calendar query (feature 1):** reuse the above with
`filter: { dueDate: { gte: $monthStart, lte: $monthEnd } }`
(plus optional `assignee`, `team`, `project` filters from the UI).

**"My" issues (features 5, 6, "my activity"):**
`filter: { assignee: { isMe: { eq: true } } }`

**Single issue detail with comments + history (feature 2, 4):**
```graphql
query Issue($id: String!) {
  issue(id: $id) {
    id identifier title description dueDate priority estimate url
    state { id name type color } assignee { id name }
    parent { id identifier title }
    children { nodes { id identifier title state { name type } } }
    relations { nodes { type relatedIssue { id identifier title state { type } } } }
    comments { nodes { id body createdAt user { id name } } }
    history {
      nodes {
        id createdAt
        actor { id name }
        fromState { name } toState { name }
        fromAssignee { name } toAssignee { name }
        # introspect for the full set of from*/to* fields available
      }
    }
    attachments { nodes { id title subtitle url sourceType metadata } }
  }
}
```

**Reschedule (feature 3) & inline edits (feature 2):**
```graphql
mutation UpdateIssue($id: String!, $input: IssueUpdateInput!) {
  issueUpdate(id: $id, input: $input) {
    success
    issue { id dueDate updatedAt state { id name } assignee { id name } }
  }
}
```
- Drag-to-reschedule → `input: { dueDate: "YYYY-MM-DD" }`.
- Drawer edits → `stateId`, `assigneeId`, `priority`, `title`, `description`, etc.

`[REQ]` After any mutation, upsert the returned issue into SQLite so the cache stays consistent without a full resync.

---

## 8. GitHub PR workspace (feature 7)

The PR workspace opens on one focused queue at a time. Its page siderail exposes three actionable viewer buckets in this order: **My PRs**, **Assigned to Me**, and **Needs My Review**. The existing `involved` bucket remains synced for compatibility and viewer metrics but is not rendered as a page section.

| Bucket | Search query |
| --- | --- |
| Needs my review | `is:pr is:open review-requested:@me sort:updated-desc` |
| My open PRs | `is:pr is:open author:@me sort:updated-desc` |
| Assigned to me | `is:pr is:open assignee:@me sort:updated-desc` |
| Hidden compatibility bucket | `is:pr is:open involves:@me -author:@me -assignee:@me -review-requested:@me sort:updated-desc` |

Each bucket is capped at the 300 most recently updated PRs. The hidden `involved` bucket is the remainder after the other three; overlap among the three visible viewer buckets is intentional and allowed.

**Favorite repositories.** The siderail picker lists repositories owned by the authenticated viewer plus repositories accessible through organization membership, using GitHub's paginated authenticated-user repository endpoint with `affiliation=owner,organization_member`. The live catalog is session-cached only, generation-guarded across every page, deduplicated case-insensitively, and merged with repositories already known from cached PR rows so the picker remains useful after a catalog fetch failure. Existing favorites are excluded from the picker. Clicking outside the popup closes it; Escape closes it and restores focus to the trigger. Every PR row can also favorite/unfavorite its repository.

Favorite names are stored as a JSON array in the existing SQLite `settings` table under `github_favorite_repos`; repository inputs are strictly validated as `owner/name` and deduplicated case-insensitively. Each favorite syncs all of its open PRs into a normalized `repo:<lowercase owner/name>` cache scope with the same 300-item, transactional-replacement, stale-cache, rate-limit, and generation-guard behavior as viewer buckets. Removing a favorite deletes only its re-fetchable repository scope. Setting or clearing the GitHub token clears favorites, the session repository catalog, and all GitHub cache state so private repository names cannot leak across account changes.

**List interaction.** Every scope uses the same dense PR rows and All / Conflicts / CI-failing filters, Recent / Oldest / Largest sorting, and repository grouping. Grouping defaults on and persists an explicit override in `localStorage["astryn:prs:group-by-repo:v1"]`. Right-click, the Context Menu key / Shift+F10, and the row ellipsis expose Copy link, Copy PR title, Open PR, and Favorite/Unfavorite repository. The whole row is a keyboard-focusable drawer target; its Linear issue chip remains an independent action.

**Read-only detail drawer.** Clicking or pressing Enter on a row opens a resizable right drawer. Its width defaults to 70 vw, clamps to 680–1180 px and 96 vw, and persists in `localStorage["astryn:prs:drawer-width:v1"]`. The cached row renders immediately. Rust then fetches bounded live detail through `get_github_pr_detail`: summary and Markdown body, comments (100), reviews (100), recent commits (50), changed files (100), and checks (100), with explicit truncation flags. The Linear-style Overview uses a compact breadcrumb/action bar plus pill tabs, renders safe GitHub-flavored Markdown and chronological activity on a flat main surface, and places status, related issue, reviewers, checks, and changed-file metadata in a right rail.

The Diff tab has a separate lazy `get_github_pr_diff` command and TanStack Query cache so opening a PR never downloads patch data. Rust paginates GitHub's pull-request-files endpoint at 100 files per page, up to GitHub's 3,000-file ceiling, and preserves credential-generation guards across every page. The webview renders available unified patches as stacked file panels with semantic old/new line-number gutters, hunk, context, addition, deletion, and metadata rows. Files for which GitHub omits `patch` (including binary or oversized changes) retain their metadata and an external GitHub fallback. Diff patches are session-cached only and are never persisted to SQLite. The drawer remains read-only—reviewing, commenting, merging, marking files reviewed, and inline review threads remain on GitHub.

**Linear correlation** is demoted to an optional convenience chip: when a PR's `headRefName` or `title` contains a Linear issue identifier (matched case-insensitively with `\b[A-Z][A-Z0-9]*-\d+\b`, then normalized to uppercase), the row shows a chip that opens that issue's tab inside Astryn. The identifier is extracted at sync time and stored in `github_prs.linear_identifier`; the join to `issues.identifier` happens at read time in `list_github_prs`, so it automatically follows Linear cache rebuilds. If no GitHub token: the dashboard shows a "Connect GitHub" prompt; no error state.

**Activity heatmap.** The compact page band renders the viewer's real GitHub **contribution calendar** (`viewer.contributionsCollection.contributionCalendar` — `totalContributions` + per-day counts for the last year), as a GitHub-style grid in the app's indigo palette, beside Open / Needs-review / Changes-requested / Conflict metrics. Repository-specific scopes are excluded from these personal metrics. The calendar is fetched in Rust (`sync_github_contributions`) and cached as a JSON blob in `settings` (offline-first), wiped on token set/clear alongside the login.

---

## 9. Feature specs

Each feature lists **data source → behavior → acceptance criteria (AC)**.

### F1 — Calendar view `[REQ]`
- **Data:** `issues` table filtered by `due_date` within the visible range.
- **Behavior:** month/week views (FullCalendar). Issues without a due date go in an "Unscheduled" side rail. Color by `state_type` or priority (toggle). Filters: team, assignee (default = me), project. Overdue + unscheduled visually flagged.
- **AC:** opening the app shows the current month populated from cache within ~100ms; switching month triggers a scoped fetch only if that range isn't cached; filters update the view without a full reload.

### F2 — Issue detail drawer `[REQ]`
- **Data:** `issue(id)` query (live) + cached fallback.
- **Behavior:** clicking any issue (calendar, list) opens a right-side drawer (ClickUp-style, non-modal — calendar stays interactive). Shows title, description (rendered markdown), state, assignee, priority, labels, project/cycle, sub-issues, relations, comments, linked PRs (F7), doc links (F9). Inline-editable: state, assignee, priority, due date, title, description. Edits call `issueUpdate` and optimistically update cache.
- **AC:** drawer opens over cached data instantly, then hydrates from the live query; editing a field persists to Linear and the change survives a refresh; closing/reopening shows the updated value.

### F3 — Draggable calendar tasks `[REQ]`
- **Behavior:** drag an event to another day → `issueUpdate { dueDate }`. Drag from "Unscheduled" rail onto a day to set a due date. Optimistic move with rollback on API failure (toast on error).
- **AC:** dropped issue's due date updates in Linear; on simulated API failure the event snaps back and an error toast shows.

### F4 — My activity timeline `[REQ]`
- **Data:** `activity` table, built by transforming `issue.history` + `comments` for issues where actor = viewer, ordered by `created_at` desc.
- **Behavior:** chronological feed grouped by day ("Today / Yesterday / earlier"), each entry deep-links to the issue (opens F2 drawer). Entry types: created, state change, reassigned, due date changed, commented, completed.
- **AC:** the feed reflects actions the user took in Linear (verify with a real state change), newest first, grouped by day; clicking an entry opens that issue.

### F5 + F6 — "This Week" agenda `[REQ]` Removed
Removed on 2026-12-31 at the owner's request; the assistant covers it (get_week, reschedule_task).

### F7 — GitHub PR workspace `[REQ]` ✅ Done (M4)
- A standalone master-detail view with My PRs, Assigned to Me, Needs My Review, and favorite-repository scopes. Each row shows title, #number, author, comments, repo, updated time, branch/diff information, status/CI/conflict/review badges, and a Linear chip when the branch/title identifier matches a cached issue. The compact header band shows the viewer's real GitHub contribution heatmap (last year) plus Open / Needs-review / Changes-requested / Conflict metrics (see §8).
- **AC:** My PRs is the default and Involved is not visible; primary/favorite selection shows one scope; the favorite picker searches owned and organization-member repositories, merges cached fallback repositories, and closes on outside click or Escape; grouping defaults on and persists; row pointer/keyboard actions copy/open/favorite; selecting a row opens a cached-first read-only Linear-style Overview/Diff drawer; the Diff query stays disabled until selected and renders available unified patches in-app; favorite and viewer sync failures preserve the prior per-scope cache; with no token, a connect prompt shows without errors; setting/clearing the token clears GitHub favorites/cache and never disturbs the Linear cache.

### F8 — Issue web / hierarchy viz `[REQ]` Removed
Removed on 2026-12-31 at the owner's request.

### F9 — Related docs & link storage `[REQ]` ✅ Done (M6)
- **Data:** `doc_links` table (app-owned, local).
- **Behavior:** in the drawer, an "Docs & links" section to add a URL with optional title, note, and tags; list/edit/delete. Local-first (survives offline). `[CHOICE]` optional "also push to Linear as an attachment" toggle via `attachmentCreate`.
- **AC:** links persist across restarts; editing/deleting works; they're scoped to the correct issue.

### Assistant (Phase 3) `[REQ]`
- **Ownership:** owned by the `Llm` module; all commands require `ModuleId::Llm`. Turning `Llm` off or removing its data bumps the assistant generation and calls `engine::shut_down` (unloading only a model Astryn loaded itself). On exit (`RunEvent::Exit`), shutdown runs with a 5-second timeout.
- **Model lifecycle:** talks only to a local loopback `llama.cpp` router (`http://127.0.0.1` / `localhost` / `[::1]`). `assistant/server.rs` manages an optional app-owned `llama-server` (`llama_server_path`, `llama_models`, `llama_autostart`; `ChildJob` terminates the process tree on stop/drop/exit; `LLAMA_API_KEY` passed only via env; random key generated when missing; 60 s failure cooldown on background autostart; `outside` servers are never stopped). `with_model_timed` autostarts when enabled and down; status and idle unload never start it. User `load`/`unload` calls do not mark the model as owned by Astryn, and `stop`/`unload` refuse while `assistant.busy` is held. `assistant_status` returns `off` without a request when disabled. `OtherModelLoaded` errors keep the model's name so the UI can offer Replace.
- **Triage & brief:** `list_attention` collects ranked items across enabled modules and works while the assistant is off (fixed order, no request). Labels record the current item version computed in Rust; unknown keys return `InvalidInput`. Two background timers (`assistant/schedule.rs`, every 30 s) return immediately when `Llm` or the assistant is off. One claims due reminders (`Reminder` notification). The other runs any due brief slot (no brief times are set by default; turning the assistant on or changing the times never runs a slot that already passed) (up to 4 hours late, crossing midnight, never with `replace: true`, never retried; emits `assistant-brief-changed` and notifies `Your brief is ready` without content), and unloads idle owned models. If the router is down, another model is loaded, or generation fails, a deterministic Rust fallback brief is saved (a brief the owner asks for instead reports the other model, so the UI can offer Replace) with `byModel: false` and a one-line reason.
- **Chat, tools & approvals:** chat exposes the assistant read tools (plus `list_attention`, `list_reminders`, `propose_memory`; `set_reminder`, `complete_reminder`, `reopen_reminder` and `delete_reminder` wait for approval, and their cards also show in the chat under the answer; excludes `generate_report`) and streams via a Tauri `Channel<String>`. Chat supports up to 20 channels (`Main`, id 1, always exists and can change its purpose but cannot be renamed or deleted; migration 0085): each channel keeps its own message history, unread tracking, and optional purpose injected into the system prompt, while memory, approvals, and tools stay shared. Untrusted data in triage and brief prompts sits inside `<item>` tags with no tools. Write tools and `propose_memory` create pending approvals digested by `(kind, payload)`. At startup, `fail_running` marks any interrupted `running` approval as `failed`.
- **Coding sessions & pull requests (`[REQ]`):** assistant-only, always behind explicit approval digested by `(kind, payload)`. Coding sessions (`assistant/sessions.rs`) start native `claude` or `agy` executables only inside allowlisted project folders re-checked with `projects::check`, with no permission-skip flags and no shell (on Linux in the installed terminal; on a Mac through one fixed script that Terminal opens and that reads its values from files, `assistant/sessions_unix.rs`); prompts are 1–4,000 chars without leading `-` or non-newline control chars, `ASTRYN_*` env vars are stripped, and startup marks any `running` row `unknown` without trusting stored PIDs. Pull requests (`assistant/pull_request.rs`, `open_pull_request`) snapshot branch, full HEAD oid, credential-free remote, resolved base, up to 20 commit titles, changed-files summary, and uncommitted-changes warning into the approved payload; refuse detached HEAD, remote default / `main` / `master` / `develop` / `trunk` / `production` / `release/*`, unknown default branch, no commits ahead, invalid refs or leading `-`, non-https/ssh remotes, and non-GitHub/GitLab hosts; re-check branch/HEAD/base/remote on approval (`"The branch changed. Ask again."`); return existing open PR/MR links before pushing; push exact `<HEAD>:refs/heads/<branch>` with no force/tags/delete/`--no-verify`, `GIT_TERMINAL_PROMPT=0`, 2-minute timeout, 64 KB output cap, and credentials stripped from every message; then call `gh pr create` (with `--body-file -` over stdin) for GitHub or the GitLab REST API (`POST projects/<encoded>/merge_requests`) for GitLab. If push succeeds but PR creation fails, report `"Pushed <branch>, but opening the pull request failed: <short reason>"`.

### Phone companion (Phase 3) `[REQ]`
- **Ownership & lifecycle:** owned by the `Llm` module; all commands require `ModuleId::Llm`. Runs only when `Llm`, the assistant, and phone access are enabled with a valid `*.ts.net` host, listening on `127.0.0.1:47822` behind `tailscale serve --bg 47822`. Disabling `Llm` or the assistant stops the server; "Remove data" for `Llm` stops the server, wipes paired sessions and push subscriptions, and deletes `phone_vapid_key` from the keychain.
- **Settings & pairing:** `get_phone_status` reports `{enabled, host, running, problem, command, url}` where `problem` is `null | "assistant_off" | "no_host" | "port_in_use"`. `set_phone_access` trims, lowercases, strips a single leading `https://` and trailing `/`, validates with `valid_host` (else `InvalidInput`), and wipes all sessions if the host changes (cookies belong to the old host). `start_phone_pairing` issues a 300-second 8-digit one-time code only while running; `cancel_phone_pairing` clears it. Removing a phone closes its open SSE streams. `phone-changed` (no payload) is emitted after pairing, logout, removal, and host-change session wipes. Desktop settings (`PhonePanel.tsx`, labelled "Phone and other computers", under `AssistantPanel`) use query key `["assistant", "phone"]`, refresh on `phone-changed`, keep the switch disableable even without a saved host, require two clicks for Remove / Remove all, show the exact `tailscale serve --bg 47822` command with Copy, note that the PC must be on and awake, and hold the pairing code only in memory until Cancel, pairing, or expiry (never clipboard, toast, or storage).
- **Computer layout & copy:** at `min-width: 900px` (`useWide()`), the web app shows three columns (260px channels + Reminders and settings, centred max-760px conversation, 340px approvals waiting then Today; between 900 and 1180px the right column toggles from a header "Today" button with pending count), opens Main by default, turns `backdrop-filter` off using `--glass-solid`, renders sheets as centred max-480px dialogs, keeps the same App state across resizes, loads/refreshes all sections together, marks the open channel read while visible, and enables desktop keyboard shortcuts (Enter to send except while IME-composing, Shift+Enter newline, Alt+Up/Down channels, Ctrl/Cmd+1–9 in standalone only, Esc closes sheets). Below 900px the phone layout stays unchanged. Non-iPhone devices say "this device", default pairing names to "Mac", "Linux PC", or "Computer", pair directly in a tab (optional Add to Dock / Install Astryn hints), and may enable notifications without installing where supported.
- **Security & push:** PWA only (no native app). Every route rejects `Tailscale-Funnel-Request`, wrong/duplicate `Host`, missing/wrong `Origin` and non-JSON `Content-Type` on non-GET requests, and missing/invalid `__Host-astryn` cookies on `/api/*` (except `POST /api/pair`). Responses carry a strict CSP, `nosniff`, `no-referrer`, and `no-store` on `/api/*`. Chat rejects `replace: true`; `/api/channels` manages assistant channels, `/api/chat` scopes history and sends by `?channel=` / `channelId` (default 1), and chat SSE events include `channelId`. Web Push sends content-free wake-ups only to validated `web.push.apple.com`, `*.push.apple.com`, `fcm.googleapis.com`, or `updates.push.services.mozilla.com` HTTPS endpoints (exact match for FCM and Mozilla) using a keychain P-256 VAPID key.

---

## 10. Project structure

```
src-tauri/
  src/
    lib.rs           # AppState setup + command registry (generate_handler!)
    commands/        # Tauri command handlers (thin) — mod.rs plus github/slack/docs/reports
    linear/          # GraphQL client, queries, types, sync
    github/          # REST/GraphQL client, PR buckets, detail/diff, repositories, contributions, docs source
    slack/           # Slack Web API client, catch-up sync (replace_catchup), parsers, credential provider; extract.rs (macOS auto-extraction: LevelDB xoxc scan + Chromium cookie decrypt)
    teams/           # Microsoft Graph client, device-code OAuth (oauth.rs), chat read model (catchup.rs), chunked keychain credential provider
    db/              # sqlx repositories (issues, github, slack, docs)
    secrets/         # keychain wrapper (trait-backed for future providers)
    generators/      # report fact sheets (facts.rs) + local llama.cpp streaming client (llm.rs)
    link_preview/    # bounded, SSRF-aware link-preview fetching + cache
    # activity/      # future: history->activity transformer for a viewer-wide F4 feed
  migrations/
src/                 # React frontend
  features/
    dashboard/  calendar/  issues/  drawer/
    prs/  slack/  docs/  reports/  inbox/  command/  settings/  home/
  lib/               # commands.ts (typed IPC), queries.ts (TanStack hooks), date/workweek helpers
  components/        # shared shell, panes, tabs; ui/ = shadcn primitives
```

---

## 11. Milestones (ship in this order)

- **M0 — Scaffold. ✅ Done.** Tauri v2 + React + Tailwind v4 + shadcn/ui + SQLite migrations + keychain + Linear GraphQL proxy in Rust. App shell/home view with the Dhaka + Germany dual clock. App/web icons wired from `public/icons/`. Smoke test: `viewer` query returns the user's name in the UI. Settings screen to enter/store the Linear key.
- **M1 — Calendar + Drawer + Drag (F1–F3). ✅ Done.** The core loop: see issues, open details, edit, reschedule. Shipped with extensions: list/board views, the full-page issue tab, the two-pane split workspace, the command palette + shortcuts, the inbox, sub-issues, and label create (see *Implementation status* near the top).
- **M2 — Activity timeline (F4). ✅ Done.**
- **M3 — This Week agenda (F5 + F6). Removed.** Removed on 2026-12-31 at the owner's request; the assistant covers it (get_week, reschedule_task).
- **M4 — GitHub PR workspace (F7). ✅ Done.** Three visible `@me` queues, favorite-repository scopes, default grouping, row actions, a cached-first read-only Linear-style Overview/Diff drawer with lazy in-app unified patches, status/CI/conflict/review badges, the real GitHub contribution heatmap + viewer metrics, and the optional Linear chip; classic-PAT auth; offline-first per-scope cache. See `docs/superpowers/specs/2026-07-26-github-pr-page-revamp-design.md` and `docs/superpowers/specs/2026-07-26-github-pr-linear-drawer-diff-design.md`.
- **M5 — Dependency graph (F8). Removed.** Removed on 2026-12-31 at the owner's request.
- **M6 — Doc links (F9). ✅ Done.** Per-task "Docs & links" for every tracker; web links and documents from GitHub, local-folder and ClickUp sources; local only (the optional Linear attachment push is not built). See `docs/superpowers/specs/2026-10-29-f9-doc-links-design.md`.
- **Dashboard. ✅ Done.** See `docs/superpowers/specs/2026-07-26-app-dashboard-design.md`.
- **Documentation browser. ✅ Done.** Multi-source GitHub markdown browser (`docs_sources` / `docs_files` / `docs_sync_meta`, migrations 0014 + 0016), lazy per-source sync, offline reads. See `docs/superpowers/specs/2026-06-24-docs-viewer-design.md`.
- **Reports (Daily Scrum + Weekly Review). ✅ Done.** Deterministic fact sheet from the cache plus an optional streamed local `llama.cpp` assistant pass with a generation guard; `issues.completed_at` added in migration 0015. AI provider choice with the built-in report model: Removed on 2026-12-31 at the owner's request.
- **Slack catch-up board (Phase 2 iter 1). ✅ Done.** Read-only unread board: mentions, DMs, threads, and channels for one workspace. Rust `slack/` module (client, parsers, `replace_catchup` sync, credential provider, `SlackCredentialProvider` seam); four SQLite tables (`slack_conversations`, `slack_messages`, `slack_users`, `slack_sync_meta`); React `SlackPage` with stacked sections (Mentions / DMs / Threads / Channels) rendered via a `Section` component and a `SlackReader` message pane, Linear chip, "Open in Slack" deep links, and Settings token entry + connection test; on-open + 5-min poll; offline-first cache reads; credential isolation.
- **Bitbucket code host (module spec 2a). ✅ Done (live verification pending).** `bitbucket` module, migration 0030 (`bitbucket_prs`, `bitbucket_sync_meta`), provider-neutral PR workspace. See `docs/superpowers/specs/2026-10-28-bitbucket-code-host-design.md`.
- **Module system (spec 1). ✅ Done.** Module registry plus enable/disable in Settings → Modules, with Rust-enforced guards on every command. See `docs/superpowers/specs/2026-10-27-module-system-design.md` and `docs/superpowers/plans/2026-10-27-module-system.md`.
- **Module system (spec 3) — swappable tracker. ✅ Done.** Calendar, Dependencies, the task drawer/tab, Reports and the Dashboard read a tracker-neutral task model (`src/lib/tracker.ts`, merged hooks in `src/lib/taskQueries.ts`, per-tracker report fact sources) that merges every active tracker; Linear is the first `tracker` provider. See `docs/superpowers/specs/2026-10-28-swappable-tracker-design.md`.
- **Local tasks (backlog item 3). ✅ Done.** A `local-tasks` provider module (SQLite is the source of truth, migration 0020): spaces → lists → tasks with subtasks, custom workflows per space with per-list overrides, sprints, labels, checklists, dependencies, comments and links; List/Board/Table/Calendar/Timeline views; daily automatic JSON backups (14 kept) plus export/restore; one-way Linear team import. Projects, file attachments and the ClickUp provider are deferred. See `docs/superpowers/specs/2026-10-28-local-tasks-design.md`.
- **Slack session-token auth (local-app auto-extraction, macOS). ✅ Done.** `SlackAuth { authorization, cookie }` credential struct + `PersonalTokenProvider` with two keychain accounts (`slack_user_token` / `slack_cookie_d`); `slack/extract.rs` (LevelDB `xoxc` scan + Chromium AES-128-CBC `xoxd` cookie decryption using "Slack Safe Storage" keychain key); `detect_slack_credentials` Tauri command with self-healing rotation; Settings "Detect from Slack app" button; dual-header transport (`Authorization: Bearer <xoxc>` + `Cookie: d=<xoxd>`). macOS real-app smoke (live cookie decryption + xoxc transport) deferred to user.
- **Microsoft Teams chat provider + provider-neutral chat board (module spec 2, chat part). ✅ Built; live tenant verification pending.** `teams` module, `teams/` Rust module, migration 0035 (`teams_chats`, `teams_messages`), `features/chat/` board shared with Slack, Settings → Teams device-code sign-in. See `docs/superpowers/specs/2026-10-28-teams-chat-provider-design.md`.

Each milestone must be independently runnable and demoable. Don't start a milestone until the previous one builds and runs.

---

## 12. Cross-cutting requirements `[REQ]`

- **Offline-first:** the app opens and shows cached data with no network. Network is for sync/edits only.
- **Optimistic writes with rollback:** every mutation updates the UI immediately and reverts on failure with a visible error.
- **No secrets in the renderer, DB, logs, or commits.** Keychain only.
- **Errors are surfaced, not swallowed:** non-blocking `goey-toast` notifications for sync/rate-limit/API errors and optimistic-write rollbacks.
- **Typed boundary:** Tauri commands have explicit input/output types shared with the frontend (generate or hand-maintain TS types).

---

## 13. Decisions

Resolved (locked):

1. **Sync scope:** entire **`GAM Health Solutions`** workspace — all teams, all issues. ✅
2. **Frontend:** React + TypeScript + Vite, Tailwind v4, shadcn/ui. ✅
3. **Week start:** Sunday. ✅
4. **Base timezone:** `Asia/Dhaka` for all date/time logic. ✅ (The live `Europe/Berlin` clock was removed on 2026-10-27.)
5. **F5/F6 output (M3 revision):** the original standup/weekly markdown generators and the no-op `polish` seam were dropped in M3, and the replacement "This Week" screen was removed on 2026-12-31 at the owner's request; the assistant covers it (`get_week`, `reschedule_task`).
6. **Local LLM polish:** dropped along with the markdown generators in M3 — no `polish` seam exists in the shipped design. ✅ *Superseded in v0.4.0:* the separate **Reports** feature reintroduced daily/weekly text output with an optional LLM pass. The AI provider choice with the built-in report model was removed on 2026-12-31 at the owner's request; Reports now uses the local `llama.cpp` assistant model when turned on and configured (§4 Assistant model).

Resolved during build:

7. **Linear key header format:** the personal API key is sent **raw** in the `Authorization` header (no `Bearer` prefix). ✅

---

## 14. Non-goals restated `[EXT]`

The following remain out of scope: **Slack huddles** (live socket), **reply/compose** in Slack from within Astryn, **mark-as-read** write-back, **multi-workspace** Slack, **Slack/Discord OAuth** (the Phase 2 iter 1 flow uses session-token auto-extraction on macOS or a user-pasted `xoxp` token), **Windows/Linux Slack auto-extraction** (different DPAPI/libsecret key-derivation path; the manual `xoxp` fallback covers these platforms today), **Discord integration**, **multi-user / team sharing**, and **OAuth-based Linear auth**. Leave clean seams (provider trait for auth, source-agnostic `activity` table, `SlackCredentialProvider` for a future OAuth swap) but implement none of the above yet. LLM use covers the optional Reports prose pass (§13 item 6) and the Phase 3 assistant (§2); other LLM features remain out of scope.
