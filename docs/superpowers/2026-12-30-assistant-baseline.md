# Baseline before the assistant work (Phase 0)

Measured 2026-12-30 on Windows 11 (Ryzen 7 7700, 32 GB RAM), version 5.0.1 release build with the GitLab startup fix.
Fresh profile, no accounts connected, so syncing and cached data are not included. Median of 5 runs after one uncounted warm-up.

| Modules on | Launch to first content | Private memory (all processes) | JavaScript loaded at startup |
| --- | --- | --- | --- |
| Owner's set (13) | 376 ms | 267 MB | 3,797 KB in 1 file |
| Google Tasks only | 368 ms | 243 MB | 3,797 KB in 1 file |

One of the five runs with the owner's set used 385 MB with an extra process; the other four were 265-270 MB.

Turning modules off does not reduce the JavaScript loaded. Phase 1 should.

## After Phase 1a (screens load only when needed)

Same computer and method, nothing connected. Main content appeared together with the first content.

| Modules on | Launch to main content | Private memory | JavaScript loaded at startup |
| --- | --- | --- | --- |
| Owner's set (13) | 361 ms | 231 MB | 762 KB in 8 files |
| Google Tasks only | 358 ms | 216 MB | 762 KB in 8 files |

The time difference is too small to call an improvement; the memory and code savings are clear.

## Baseline checks

Tests: 821 frontend and 770 Rust passed (3 Rust tests ignored).

## Repeat it

1. Build a copy with its own data: `npx tauri build --no-bundle --config bench.json -- --locked`, where `bench.json` is
   `{"identifier":"com.orion.astryn.bench","productName":"AstrynBench"}`.
2. Start it once and choose the modules. Owner's set: `google-calendar`, `linear`, `jira`, `gmail`, `google-chat`,
   `google-drive`, `docs`, `github`, `gitlab`, `google-tasks`, `whatsapp`, `link-previews`, `llm`. Then quit it, tray icon included.
3. Run `node scripts/measure-startup.mjs <path to astryn.exe> 5` (Windows only).
