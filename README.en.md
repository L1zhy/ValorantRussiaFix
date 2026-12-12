# Riot Fix

[Русский](README.md) · Original author: [Lizhy](https://github.com/L1zhy).

An unofficial Windows utility for read-only diagnostics and explicit, scoped VALORANT connection repairs. If the game works, don't apply anything. No network or game settings are changed at startup.

- **Connection:** one anonymous HTTPS request to Riot Client Config. It does not test sign-in, match servers, latency, or download speed. You can explicitly flush the Windows DNS cache or remove only old Riot Fix-owned connection overrides after preview.
- **Zapret profile:** select your installed local folder. Preview and optionally remove only the known exact Riot exclusions from that existing profile, as in the older release; all unrelated settings, scripts, services, filters, and IP sets stay untouched. Restart your own profile manually after the game is closed. The selected folder or eligible entries do not prove which profile is running.
- **Voice chat:** use the in-game [Loopback Test](https://support.riotgames.com/en-us/valorant/gameplay/valorant-voice-chat-troubleshooting). The optional summary reads recent events locally, not audio. If an old Riot Fix-managed voice address override is present, you can remove it and return to normal DNS resolution; no new IP is pinned. Manual entries and connection overrides remain.
- **Launch / Vanguard:** local service state and the file version are informational. A stopped service can be normal when On-Demand is configured. For [VAN 5001](https://support.riotgames.com/en-us/riot/performance/error-van-5001), check the connection, exit and relaunch the game/client, and use Riot's service guidance if it keeps happening. For damaged files, use [Riot's repair instructions](https://support.riotgames.com/en-us/riot/connectivity/riot-client-full-repair-tool). Riot Fix does not install Vanguard or close the game for you.

Run the portable x64 `riot-fix.exe` as an ordinary user. Repairs have their own confirmation and Windows may ask for permission for system changes. A file backup is made before committing a repair; undo rejects changes that would overwrite later edits. Retired CLI write commands stay disabled. `--help`, `--check`, `--voice-log`, and `--lang ru|en` are available. Voice log exit code 0 means the summary was read, not that voice works.

The app checks [its stable GitHub Releases](https://github.com/L1zhy/ValorantRussiaFix/releases) separately from the game. Offered downloads are checked against GitHub's SHA-256 digest (not a publisher signature) and saved separately; they are not executed or applied automatically.

Build with `cargo test --locked` and `cargo build --release --locked --target x86_64-pc-windows-msvc`. For each release, use the matching `vX.Y.Z` tag and publish the tested `riot-fix.exe` as a separate asset. The workflow builds and hashes the executable without publishing it.
