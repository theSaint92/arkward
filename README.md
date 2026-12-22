# Arkward

Home of [arkward.lol](https://arkward.lol), a toolbox for Lost Ark players, and of **Arkward Companion**,
its Windows tray app.

Arkward Companion sits in the Windows tray. When you log in to a character, it reads your achievement list from
the traffic between [LOA Logs](https://github.com/snoww/loa-logs) and its capture process (nineveh) on your
own PC, and syncs it to arkward.lol, so you never tick achievements by hand.

**Read-only by design:** Arkward Companion only listens. It captures, with Npcap, the local loopback
traffic nineveh sends to LOA Logs. It never connects to nineveh, LOA Logs or the game, never sends
anything to them, and never changes, delays or drops game packets. Neither LOA Logs nor the game can
notice it.

> Status: early development. The tray app reads your achievement list at character login and, once
> you connect this PC to your arkward.lol account, uploads it for the rosters you choose.

**You decide what is uploaded.** Nothing is sent until you connect the PC to arkward.lol (you log in
with Discord and approve a code the app shows), and then nothing of a roster until you answer
*Connect* when the app asks about it. Until then only that roster's newest login is kept on your PC.
You can stop uploading a roster at any time, or stop and delete everything arkward.lol has about it.
An upload holds the login's achievement messages, your characters' names, and the game's message
about the character you logged in with and its roster's character list (name, class, levels). Those
two are only stored, to tell your rosters on different servers apart; they're never shown.

## Download

Download [`arkward-companion-setup.exe`](../../releases/latest/download/arkward-companion-setup.exe) from the
[latest release](../../releases/latest) and run it. It installs per user (no admin rights needed) and
keeps itself up to date.

Arkward needs [Npcap](https://npcap.com/#download), a free capture driver (Wireshark uses it too). Install
it once with the default options; "Support loopback traffic" must stay ticked. If it's missing, the app
says so and links to the download.

`SHA256SUMS.txt` in each release lists the installer's checksum. The app isn't code-signed yet, so Windows
SmartScreen may warn on first start ("More info" → "Run anyway").

## Layout

| Path | What |
|---|---|
| `crates/arkward-core` | Platform-independent Rust core: stream rebuilding from captured packets, nineveh IPC framing, achievement detection by shape, login snapshots, capture replay tool |
| `companion/` | Arkward Companion, a Tauri 2 app: Svelte + TypeScript windows (`src/`) and the Rust tray app (`src-tauri/`) |
| `docs/protocol.md` | The message layouts the app and the website rely on |

## Requirements

- Windows 10/11 x64 with WebView2 (preinstalled on Windows 11 and current Windows 10)
- LOA Logs, started before the game
- [Npcap](https://npcap.com/#download) with loopback support (the default)
- To build: [Rust](https://rustup.rs) (stable, MSVC toolchain), Node.js 22+, and the
  [Tauri prerequisites for Windows](https://tauri.app/start/prerequisites/) (Visual Studio Build Tools with "Desktop development with C++")

## Build and run (Windows)

```powershell
cd companion
npm install
npm run tauri dev      # run with hot reload
npm run tauri build    # target/release/arkward-companion.exe and the installer in target/release/bundle/nsis/
```

The app starts in the tray (look for the Arkward logo: two gold blades with a gem). The icon is grey until Arkward is connected to
LOA Logs and gold while it is; the tray menu and tooltip say the same. Click it to open the Arkward
window. It stays open like a normal window: drag it by its header, use **–** to minimise it back
to the tray, or **✕** to quit (also in the tray menu). If something doesn't work, the window's More
menu has **Open log folder**; the log holds only states and counters, no game data.

## Core development (any OS)

```sh
cargo test                                   # unit tests of the core
cargo clippy --all-targets -- -D warnings

# Replay a Wireshark loopback capture (tcp.port == 6971) through the detection pipeline:
cargo run -p arkward-core --features replay --bin arkward-replay -- capture.pcapng
cargo run -p arkward-core --features replay --bin arkward-replay -- capture.pcapng --json
```

Real captures contain a player's private game data, so they must **never** be committed (`*.pcapng` is
git-ignored). Tests that need one read it from outside the repo:

```sh
ARKWARD_TEST_CAPTURE=/path/to/capture.pcapng \
ARKWARD_TEST_EXPECT=/path/to/expect.json \
cargo test -p arkward-core --features replay --test capture -- --nocapture
```

See the top of `crates/arkward-core/tests/capture.rs` for the `expect.json` format.

## Releasing the companion

1. Bump `version` in `companion/src-tauri/Cargo.toml` (the only place the app version is set).
2. Push a tag `companion-v<version>`, e.g. `git tag companion-v0.1.0 && git push origin companion-v0.1.0`.
3. GitHub Actions (`.github/workflows/companion-release.yml`) builds on Windows and creates a **draft**
   release with `arkward-companion-setup.exe`, its updater signature, `latest.json` and `SHA256SUMS.txt`.
4. Check the draft on GitHub and press **Publish**. The download link above then points to it, and
   installed apps pick the update up from the release's `latest.json` within a few hours (or at
   their next start).

The build is signed for the auto-updater with a private key kept outside the repo, given to GitHub
Actions as the repository secrets `TAURI_SIGNING_PRIVATE_KEY` and `TAURI_SIGNING_PRIVATE_KEY_PASSWORD`.
Installed apps only accept updates signed with that key; if it's lost, existing installs can't
be updated any more.

To test a build without releasing, run the workflow by hand from the Actions tab; the files are attached
to the run.

## License

GPL-3.0. See [LICENSE](LICENSE).
