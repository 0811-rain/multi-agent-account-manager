# Clean build notes

Upstream: https://github.com/ldjx7/multi-agent-account-manager
Base: upstream v0.9.10 merged into clean branch (2026-12-21)
License: Apache-2.0 (see LICENSE). This is an unofficial self-build.

## Audit summary (targeted, not line-by-line)

- Telemetry existed and defaulted ON (feature counts + persistent install id,
  platform/version/locale, flushed every 120s), but only sent anything when an
  author server URL was injected at compile time (`DIEHAO_SERVER_URL`).
  The open-source tree contains no such value, no `.env.local`, and no closed
  Pro extension overlay (`src-tauri/src/extensions_local` is absent).
- Official release builds inject `DIEHAO_SERVER_URL`, `MAAM_RELAY_URL`, and
  `DIEHAO_PRO_PUBLIC_KEY_B64` from CI secrets, plus a private Pro overlay.
  None of that is present here.
- Auto-update silently checked GitHub Releases on startup, every 30 minutes,
  and on focus/online/visibility changes. This worked even in self-builds.
- Community QR / special-thanks were fetched from the upstream repo at runtime;
  sponsors/lottery ("welfare") refreshed automatically every 5 minutes
  (inert without an author server, but still removed).
- No path was found that sends account cookies/tokens to a third party.
  Outbound hosts are the AI providers themselves, user-configured
  sync/WebDAV/proxy/relay endpoints, and connectivity/IP probes used by the
  proxy features. Dependencies were not individually audited.
- Computer Use can run shell commands by design; default approval mode asks
  before shell/file writes and `auto_approve` defaults off.
- The sing-box sidecar binary is downloaded at build time from the official
  SagerNet GitHub release (v1.12.24) by `scripts/fetch-sing-box.mjs`.

## Changes in this branch

1. Telemetry hard-disabled: default off, stored config cannot re-enable it,
   `record_feature` is a no-op in the frontend, flushing never sends.
2. Diagnostic report upload disabled; local export still works.
3. Consent-based updates: one GitHub-Releases check shortly after startup
   (toggleable in Settings > Appearance and in the update dialog) plus
   manual check. On a new version the dialog shows the changelog and asks
   first (update / later / ignore this version); nothing downloads without
   explicit consent. In-app install only accepts the fork clean-build
   package (`0811-rain/...` release URL, enforced in backend); upstream
   packages are refused so telemetry/author server/closed Pro cannot
   return via an update. If upstream is newer but no clean build exists
   yet, the dialog says so and offers no install.
4. Author-server constants (`DIEHAO_SERVER_URL`, `MAAM_RELAY_URL`,
   `DIEHAO_PRO_PUBLIC_KEY_B64`) hard-coded empty; the `build.rs` injection
   logic that read them from the environment / `pro.env` / `.env.local`
   was removed.
5. Community QR and special-thanks use local fallback data only.
6. Sponsors/lottery ("welfare") fetching disabled entirely, including its
   automatic refresh timers.
7. User-configured features are unchanged: self-hosted sync server, WebDAV,
   user-supplied relay Worker, GitHub Gist sync, proxy pools, providers.

Not included (not in the open-source tree): the closed Pro extension
(task cards, local API gateway, group automation, remote computer control
via the official sync service, Pro licensing).

## Open creative studio extension (self-developed)

The closed Pro creative studio (infinite-canvas workflows) is replaced by a
clean-room open implementation written for this fork:

- Backend: `src-tauri/src/open_studio/` (plugin name `open-studio`),
  wired through the upstream extension points in `extensions.rs` /
  `build.rs`. Projects are JSON under
  `<app_data_dir>/open_studio/projects/`, assets/outputs alongside.
  Implements the `diehao_studio_*` MCP tools and the chat
  "generate to studio / generate and run" buttons.
- Frontend: `src/extensions/local/` registers an "open-studio" desktop
  tab with a React Flow canvas (drag, connect, auto-layout, node
  editing, run status polling, output preview).
- Run engine: topological execution of text/asset/ai_write/ai_image/
  pick_image/ai_video/export nodes. AI nodes go through the existing
  Muse account protocol (`send_studio_muse_request`); no other network
  access, no shell execution.
- Boundaries unchanged: remote control, group automation, the local API
  gateway, and Pro licensing remain unimplemented safe stubs; telemetry and author-server connections stay disabled; updates are
  consent-based and clean-build-only (see above). Workflow
  JSON is treated as untrusted input (kind whitelist, size caps,
  acyclic edges, assets copied into the project directory, exports
  confined to the project output directory).

## Muse approval matching fix

Group-chat turns repeatedly stalled with "approval not exposed to the
native approval interface": `fetch_matching_pending_approval` in
`protocol_muse.rs` only accepted approvals whose `conversation_id`
exactly matched the turn's session (or was empty), so approvals created
mid-turn by sub-tasks/tools under another conversation were excluded.
Fix: priority exact conversation match > empty conversation (non-
baseline) > any non-baseline new approval (baseline already excludes
pre-existing approvals; ignored and studio-manual approvals stay
excluded, and with auto-approve off the user still decides in the UI).
Approval fetch retries extended to 350/650/1200/2500 ms, plus a final
fetch before the stream declares an unmatched approval.

## Build

`.github/workflows/clean-windows-build.yml` builds the Windows x64 NSIS
installer on GitHub Actions with no secrets and publishes it as a
`clean-v0.9.8-r<N>` release with a SHA-256 checksum file.
The installer is unsigned, so Windows SmartScreen may warn on first run.


## Split workspace + creative studio (r5)

- The host split-workspace framework is open source; in the official
  build the right pane is the closed social/Pro extension. Here the
  right pane is our open creative studio: left AI chats + right studio
  canvas side by side (top-bar split control, on by default, toggle in
  Settings > Appearance as 多屏工作台). The studio tab itself is
  labelled 创作工作台 and remains available full-width.
- The official creative studio remains closed-source and is not
  included; the self-developed open studio above is the replacement.
