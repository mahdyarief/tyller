# Releasing Tyller

A release is a `v*` tag. `.github/workflows/release.yml` does the rest: it
builds, signs, publishes the GitHub release and then the npm package.

## Steps

1. Set the same version (first one: `1.0.0`) in `package.json`,
   `src-tauri/Cargo.toml` (twice) and `src-tauri/tauri.conf.json`; run
   `cargo check` in `src-tauri` so `Cargo.lock` follows. Commit on `dydev`.
2. Tag and push: `git tag v1.0.0 && git push origin v1.0.0`. The tag must be
   `v` plus that version, or the release stops before it is published.
3. Watch the `Release` run. It has three jobs:
   - `build`, once per platform (macOS arm64 and x64, Linux x64 and arm64,
     Windows x64): builds the packages, signs the updater files with the
     updater key, and uploads them to a draft release with `latest.json`. It
     also uploads `tyller-<target>.tar.gz` (the two programs alone) and its
     `.sha256` for npm. On Windows, when SignPath is set up, the installers
     are signed there and their updater signatures are made again. A person
     must approve the request in SignPath; the job waits up to an hour.
   - `finish-release`: puts the final signatures into `latest.json`, publishes
     the release as the latest one, and starts `Update Nix sources`.
   - `publish-npm`: writes the five checksums into `npm/checksums.json` and
     publishes `tyller@<version>` with npm trusted publishing.
4. Check: the release has `latest.json`; an installed older Tyller offers the
   update; `npm view tyller version` shows the new version.

A manual run of the workflow (no tag) only builds the Linux packages as
workflow artifacts and publishes nothing.

## What an install gets from the updater

| Install | Updater |
|---|---|
| Windows installer, macOS app, Linux AppImage | offers the update, downloads, verifies and installs it |
| `.deb`, `.rpm` | says that one exists and shows the command |
| npm | says that one exists and shows `npm install -g tyller@<version>` |
| a program copied by hand, also the headless service | says that one exists, with a link to the release |

`/app` shows the same notice as the desktop window; only the desktop window
can start an install.

## Secrets and settings of `mahdyarief/tyller`

| Name | Kind | State |
|---|---|---|
| `TAURI_SIGNING_PRIVATE_KEY`, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD` | secrets | set; the public half is `plugins.updater.pubkey` in `src-tauri/tauri.conf.json` |
| `SIGNPATH_API_TOKEN` | secret | not set |
| `SIGNPATH_ORGANIZATION_ID` | variable | not set |

Losing the updater key means installed copies can no longer update: keep a
copy outside GitHub.

## What the owner still has to do

- **SignPath** (Windows code signing, free for open source): apply at
  signpath.org for `mahdyarief/tyller`. In the project, name the project
  `tyller`, the signing policies `release-signing` and `test-signing`, and the
  artifact configuration `initial`; it must take a ZIP holding
  `tyller-setup.exe` and `tyller.msi`. Then add the secret
  `SIGNPATH_API_TOKEN` and the variable `SIGNPATH_ORGANIZATION_ID`. Until both
  exist the release works and the Windows installers are unsigned (Windows
  shows a SmartScreen warning). `SignPath Test Sign` tries the set-up without
  a release.
- **npm, once by hand.** A trusted publisher is set in the settings of a
  package that already exists, so the first `tyller` must be published by a
  person: after the `v1.0.0` release is published (the `publish-npm` job of
  that run fails; that is expected), run in `npm/`:
  `gh release download v1.0.0 -p 'tyller-*.tar.gz.sha256' -D sums && cat sums/* | jq -Rn '[inputs | split("  ") | {(.[1]): .[0]}] | add' > checksums.json && rm -r sums && npm publish --access public`.
- **npm trusted publisher**, right after: npmjs.com → package `tyller` →
  Settings → Trusted publishing → GitHub Actions: user `mahdyarief`,
  repository `tyller`, workflow `release.yml`, no environment, and allow
  `npm publish`. A new configuration expires if no release uses it within two
  days, so make it shortly before the next release. Needs npm 11.5.1 and
  Node 22.14 or later, which the job installs.
- No Apple signing: the macOS app carries an ad-hoc signature. A person who
  downloads the `.dmg` must allow it once in System Settings → Privacy &
  Security.
