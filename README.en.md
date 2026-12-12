# Riot Fix

[Русский](README.md) · Original author: [Lizhy](https://github.com/L1zhy).

An unofficial Windows utility for read-only VALORANT diagnostics. **If VALORANT launches and the problem is gone, leave it alone.** Riot Fix does not install Vanguard or modify Windows, network, or Riot Client settings. It does not undo changes made by previous versions.

- **Launch & updates:** check the official Riot service status under Connection or follow Riot's own [repair instructions](https://support.riotgames.com/en-us/riot/connectivity/riot-client-full-repair-tool) if there is an actual problem.
- **Connection:** one anonymous HTTPS request to Riot Client Config. A positive result does not test sign-in, match servers, latency, or download speed.
- **Voice chat:** use the in-game [Loopback Test](https://support.riotgames.com/en-us/valorant/gameplay/valorant-voice-chat-troubleshooting). The optional summary reads recent events locally, not audio. No raw log data is uploaded or shown. CLI status 0 only means a summary was obtained.
- **Vanguard:** the optional local file version never determines whether an update is needed. Use Riot Client and [official VAN error help](https://support.riotgames.com/en-us/riot/performance/vanguard-error-codes).

Run the portable x64 `riot-fix.exe` with ordinary user privileges. `--help`, `--check`, `--voice-log`, and `--lang ru|en` are available. Settings-changing legacy arguments no longer execute.

The app checks [its stable GitHub Releases](https://github.com/L1zhy/ValorantRussiaFix/releases) separately from the game. Offered downloads are checked against GitHub's SHA-256 digest (not a publisher signature) and saved separately; they are not executed or applied automatically. Start a downloaded version yourself.

Build with `cargo test --locked` and `cargo build --locked --release --target x86_64-pc-windows-msvc`. For each release, use the matching `vX.Y.Z` tag and upload the tested `riot-fix.exe` to that GitHub Release (stable, Windows x64). The Windows workflow builds and hashes the executable without publishing it.
