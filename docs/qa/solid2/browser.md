# Solid 2 browser QA · CONDITIONAL PASS

**Automated gate PASS — 6/6 passed in 13.5 s, zero retries, exit 0.** On dydev `60bc4e18d676fc246bc969cc734aabe519ab8e67`, the paired app rendered under the original strict script policy. The monitor stayed connected. Release readiness remains conditional on live terminal and SSH workflows and physical-device testing. The fixture exposed no terminal tabs.

## Run

2026-12-15 10:26:24–10:26:50 UTC on Ubuntu 26.04.1 LTS, Node 22.23.2, pnpm 11.9.0, Playwright 1.62.1 and headless Chromium 151.0.7922.34. The release executable SHA-256 `5cfab817036676c0ca2c2288d825e6540c5a8742767dce86c70fac6439d4a0be` and all six dist hashes matched [packages.md](packages.md). Built index, settings and web-index HTML contained only external scripts. Only earlier QA evidence was present in the working tree.

Ran `node scripts/check-solid-profile.mjs --runtime`, `node scripts/qa/run-solid-remote.mjs --preflight` and `node scripts/qa/run-solid-remote.mjs`. Both preflights passed. The native release fixture ran under Xvfb on 127.0.0.1:18761 with qa-fixture-space. The runner checked 1520 and 1521 without launching Vite. HOME, XDG, temporary files and browser cache were isolated under a fresh .tools/profile/phase4 directory.

A temporary wrapper connected one Playwright worker to one loopback Chromium process. It masked inputs in screenshots, recorded events and timings, then captured supplemental views in the same browser. All contexts ran sequentially. Authenticated mobile views reused the desktop session in memory. No product, spec or runner edits.

## Results

| Case | Observed |
| --- | --- |
| 01 desktop pairing · PASS | Unpaired /api/me returned 401. Mixed-case normalization enabled Connect. Both inputs and the button were 44 px high. Pairing (`screenshots/01-pairing.png`, not kept in the repository) |
| 02 authenticated monitor · PASS | Pairing and authenticated /api/me returned 200. All four tab-stream connections across suite and supplemental checks returned 200. No reload loop. Desktop monitor (`screenshots/02-desktop-monitor.png`, not kept in the repository) |
| 03 desktop app · PASS | The first screenshot (`screenshots/03-desktop-app.png`, not kept in the repository) now contains the visible shell. The repeat navigation (`screenshots/desktop-app.png`, not kept in the repository) also rendered. /theme-boot.js and /app/remote-runtime.js returned 200 on all three authenticated app loads. Chromium reported the light theme and active remote runtime under `script-src 'self' 'wasm-unsafe-eval'`. |
| 04–05 mobile layout · PASS | Portrait (`screenshots/06-mobile-monitor.png`, not kept in the repository) 390×844 and landscape (`screenshots/08-mobile-landscape.png`, not kept in the repository) 844×390 showed 44 px pairing controls with zero horizontal overflow. |
| 06 mobile denial · PASS | The unpaired form (`screenshots/07-mobile-keys.png`, not kept in the repository) returned 401 for /api/me. Despite the filename, test 06 only asserts denial and pairing input height. |
| Supplemental access checks | Unpaired /app/ (`screenshots/mobile-denied.png`, not kept in the repository) displayed pairing. /api/me and /api/tabs returned 401. /app/remote-runtime.js and /app/remote-relay.html returned 403. |
| Supplemental authenticated touch views | Monitor (`screenshots/mobile-monitor.png`, not kept in the repository), reduced height (`screenshots/mobile-monitor-short.png`, not kept in the repository) and landscape (`screenshots/mobile-monitor-wide.png`, not kept in the repository) stayed connected. App (`screenshots/mobile-app.png`, not kept in the repository), 390×470 (`screenshots/mobile-app-short.png`, not kept in the repository) and 844×390 (`screenshots/mobile-app-wide.png`, not kept in the repository) showed an empty workspace. Some app buttons measured 24–32 px high. Check touch usability on hardware. |

## Browser performance

Seven expected unpaired 401 console messages, zero unexpected console errors, zero CSP violations, zero uncaught page errors and zero failed requests. All observed stylesheets returned 200. Document overflow was zero on both axes at every sample. Observed layout shift stayed below 0.0001 with no long tasks. These are brief loopback samples under Xvfb, which reported unavailable DRI acceleration.

| Navigation | DOMContentLoaded (ms) | First contentful paint (ms) |
| --- | ---: | ---: |
| Desktop pairing 1440×900 | 26 | 52 |
| Paired desktop monitor | 20 | 36 |
| Desktop app, first / repeat | 41 / 48 | 252 / 296 |
| Mobile pairing portrait / landscape | 22 / 24 | 36 / 28 |
| Paired mobile monitor | 29 | 44 |
| Paired mobile app | 55 | 280 |

## Remaining release evidence

1. The native log showed a PTY opening, but the authorized monitor reported no open tabs and no canvas appeared. Project a real terminal into the authorized fixture space and verify output, echo, quick keys, resize, editor save and preview. First output, editing and reconnect latency remain unmeasured.
2. Verify live SSH reconnect, session continuity, remote file operations, independent device grants and revocation. Exercise authenticated empty-scope denial directly. This run covered assigned scope and unpaired denial.
3. Check physical iOS and Android devices, actual soft keyboards, PWA installation, platform packaging and longer sessions. Viewport resizing alone cannot establish these results.

## Cleanup

Chromium PID 2698484 exited 0. The runner stopped fixture group 2698564 with SIGTERM. Listener 2698578 exited and the reaper counted zero remaining descendants. At 10:27:00 UTC no new Chromium, Playwright, Xvfb, WebKit, Vite or Tyller processes remained against baseline. Socket inspection showed no listeners and independent loopback bind/listen probes succeeded on 1520, 1521 and 18761. Removed the disposable profile and generated test results. Previous captures are separated in previous-* directories.
