<p align="center">
  <img src="https://capsule-render.vercel.app/api?type=waving&color=gradient&height=200&section=header&text=SOSU&fontSize=80&fontAlignY=35&animation=twinkling&fontColor=gradient"/>
</p>

# 📝 Description

**SOSU** is a desktop music player for local osu! beatmap libraries. Built with Tauri, Rust, and React, it scans osu!stable and osu!lazer libraries and lets you play, search, filter, and organize their songs.

## 🌟 Features

### 🎵 Library & discovery
- Detect and scan supported local osu!stable Songs folders and osu!lazer libraries.
- Cache scan results, show scan progress, and optionally include beatmaps without a beatmap ID.
- Search by title, artist, folder, and difficulty, with suggestions and search history.
- Sort by title, artist, duration, game mode, or osu! source.
- Filter by minimum duration, hidden artists, or title terms (contains, starts with, or ends with).
- Group songs with the same title, inspect duplicate counts and difficulty variants.
- Browse the Library, Favorites, Recently Played, and Most Played views, with listening history and play counts.
- Open song details, its local folder, or its online beatmap page when available.
- Open the beatmap preview player for supported maps.

### 🎚️ Playback
- Play, pause, skip, seek, mute, and adjust volume.
- Shuffle, repeat, autoplay, and crossfade between tracks.
- Set playback speed from 0.5× to 2×.
- Adjust audio with a 15-band equalizer and built-in presets.
- View a real-time VU meter or open the always-on-top mini player.
- Use operating-system media controls.

### 📚 Playlists & data
- Create and rename playlists, add or remove songs, and delete playlists; each playlist is stored separately.
- Import and export playlists as JSON.
- Import osu!stable `collection.db` collections as playlists.
- Save and switch settings profiles; export or import a backup of settings and playlists.
- Automatically save settings, playlists, favorites, playback state, and listening history.

### 🌐 Integrations
- Show the current song with Discord Rich Presence.
- Run a local HTTP and WebSocket server for now-playing data and OBS/browser-source widgets.
- Browse, install, and manage widget themes from GitHub.
- Run the separate, tosu!-compatible osu! overlay server.
- Open beatmap links directly on osu.ppy.sh.

### 🎨 Appearance & settings
- Choose an accent color or a preset, and adjust album-art background blur.
- Toggle song-list badges and the audio visualizer; collapse the sidebar and set songs per page.
- Configure scan behavior, filters, and crossfade; confirm before closing or minimize to the system tray.
- Clear the song cache and rescan, remove downloaded widgets or overlays, reset settings, or perform a full reset.
- Review application and renderer logs in the user data folder.

> **Note:** Settings profiles do not include tray behavior.

## 📋 Requirements
- [osu!](https://osu.ppy.sh/) with a local osu!stable Songs folder and/or osu!lazer library.
- SOSU reads songs from the detected local libraries; it does not download beatmaps.

# 🚀 Installation

### Windows Users
- Download the Windows NSIS installer (`*-setup.exe`) from the [latest release](https://github.com/Adivise/sosu/releases/latest).
- The installer adds **sosu!** and **sosu! overlay** shortcuts to the Desktop.

### macOS Users
> **Note:** The macOS build is currently in **beta test**. There may be bugs or missing features. Please report any issues you encounter.
- Download the DMG from the [latest release](https://github.com/Adivise/sosu/releases/latest) and drag the app into Applications.
- On first launch, the app adds **sosu!** and **sosu! overlay** launchers to the Desktop.
- You may need to right-click and choose "Open" on first launch if the app is not notarized.

### Linux Users
> **Note:** The Linux build is currently in **beta test**. There may be bugs or missing features. Please report any issues you encounter.
- Choose the AppImage, Debian package, or RPM package from the [latest release](https://github.com/Adivise/sosu/releases/latest).
- Debian and RPM installs add the **sosu! overlay** launcher to the applications menu. On first launch, the app also creates **sosu!** and **sosu! overlay** Desktop launchers when a Desktop folder is available.

> **Note:** `.sig` and `latest.json` files are used by the auto-updater. Download the installer or package for your platform.

# 👥 Contributors

<p align="center">
  <a href="https://github.com/Adivise/sosu/graphs/contributors">
    <img src="https://contributors-img.web.app/image?repo=Adivise/sosu" alt="Project Contributors"/>
  </a>
</p>

# 📄 License

This project is licensed under the Apache-2.0 License - see the [LICENSE](LICENSE) file for details.

<p align="center">
  Made with ❤️ by <a href="https://github.com/Adivise">Adivise</a> for the osu! community
</p>
