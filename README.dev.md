# SOSU Developer Guide

SOSU is a desktop music player built with React, Vite, Rust, and Tauri v2.

## Requirements

- Node.js 20 or later and npm
- Rust stable toolchain
- Platform dependencies required by Tauri: [Tauri v2 prerequisites](https://v2.tauri.app/start/prerequisites/)

## Get started

```sh
git clone https://github.com/Adivise/sosu.git
cd sosu
npm ci
npm run dev
```

`npm run dev` starts the Vite development server and the Tauri application.

## Project layout

- `src/renderer/` — React application and Vite entry points
- `src/renderer/src/components/` — player, library, playlist, and settings UI
- `src/renderer/src/handlers/` — renderer-side actions and data handling
- `src-tauri/src/commands/` — Tauri commands exposed to the renderer
- `src-tauri/src/services/` — scanning, storage, integrations, and background services
- `src-tauri/src/protocol.rs` — local audio, image, and thumbnail protocol
- `src-tauri/src/state.rs` — shared application state and data paths
- `src-tauri/tauri.conf.json` — application, CSP, bundle, and updater configuration
- `resources/` — application and game-mode icons
- `.github/workflows/build.yml` — checks and tag-based release builds
- `dist-renderer/` and `src-tauri/target/` — generated build output; do not edit by hand

## Useful commands

| Command | Purpose |
| --- | --- |
| `npm run dev` | Run the Tauri app in development mode |
| `npm run lint` | Lint renderer JavaScript and JSX |
| `npm run build:web` | Build the renderer only |
| `cargo test --manifest-path src-tauri/Cargo.toml` | Run Rust tests |
| `npm run build` | Build the Tauri app for the current platform |
| `npm run build:win` | Build Windows NSIS and MSI bundles |
| `npm run build:mac` | Build macOS DMG and app bundles |
| `npm run build:linux` | Build Linux AppImage, Debian, and RPM bundles |

Tauri runs `npm run build:web` automatically as the before-build command.

## Release builds

The workflow runs lint and Rust tests before publishing a release when a `v*` tag is pushed. It publishes Windows NSIS (`.exe`) and MSI (`.msi`) installers, macOS DMGs and `.app` updater archives (`.app.tar.gz`) for Apple Silicon and Intel, and Linux AppImage, Debian (`.deb`), and RPM (`.rpm`) packages.

Updater artifacts require a signing key. Locally, set `TAURI_SIGNING_PRIVATE_KEY` and, when the key is password-protected, `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`. GitHub Actions reads repository secrets with those names. Keep the private key out of the repository, and ensure its public key matches `plugins.updater.pubkey` in `src-tauri/tauri.conf.json`.

## Development notes

- Keep renderer UI changes in `src/renderer/` and native/platform work in `src-tauri/`.
- The app reads local osu!stable and osu!lazer libraries; it does not download beatmaps.
- The Widget Server exposes local API documentation at `http://localhost:3737/docs` while running.
- Test changes with the narrowest relevant command, then run lint and Rust tests before submitting.
