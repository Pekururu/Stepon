# Stepon

Builds, signs, publishes and manages Arma 3 modsets, `.stepoff-repo/` repositories, and
dedicated servers on Windows, Linux and macOS — the server-side companion to **Stepoff**.
Written in Rust with egui (`glow` on Linux, `wgpu` on Windows/macOS).

## Installation

Download Stepon from the [latest release](https://github.com/Pekururu/Stepon/releases/latest).

- **Windows:** unpack `stepon-windows-x86_64.zip` in a folder of your own, such as `Documents\Stepon`,
  and start `stepon.exe`. It is not signed, so Windows may show a SmartScreen warning: choose
  **More info > Run anyway**.
- **Linux:** unpack `stepon-linux-x86_64.tar.gz` and put `stepon` in `~/.local/bin`.
- **macOS:** build it yourself, as below.

When there is a new version, **Update** appears at the bottom of the window. It downloads the
program, checks it, replaces the old one and restarts Stepon. Game servers keep running. Stepon asks
GitHub once each time it opens; switch that off under **Settings → Notifications**.

To build it yourself, install [Rust](https://rustup.rs) and run:

    cargo run --release
    cargo test

## Using Stepon

### First server

On first launch choose **Create a new server** or **Manage an existing server**.
Stepon also offers a repository-only workspace and **Skip setup**. Existing configurations open on **Overview**. To add another
profile, use **Servers → New**. To try the welcome screen separately,
run `stepon --config-dir <new-absolute-directory>`.

1. Review the workspace and executable paths. Check storage before downloading.
   On Linux and Windows, **Install SteamCMD** uses curl and tar to unpack Valve’s
   installer into a new SteamCMD directory. You can also browse to an existing
   installation. **Install / update server** targets the executable’s parent folder.
2. Choose a port, name, player limit, difficulty and optional passwords. Stepon
   stores passwords in the generated file as plain text. Protect the whole config
   directory, including old versions in `servers/<port>/`. Each save creates a
   separate file. External configs stay intact. Under **Missions**, import a
   `MissionName.Map.pbo` and select its place in the rotation.
3. Start with **Vanilla** or choose Workshop items, built modsets or an event.
   Include required Workshop items yourself. For Steam Guard, sign in once using
   SteamCMD in a terminal and enter only your username in Stepon.
4. **Save profile** keeps an incomplete setup for later. **Save and start** checks
   files, mods and local UDP ports. Review public keys under **Servers → ⋯ → Server keys** before
   inviting players. **Status** shows process and query state. Check **Console**
   for mission startup and test a direct connection from another network.

For distribution, create a modset in **Mods** and a repository under **Repositories**. Tick the
modset under **Contents**, then click **Release**. It can update Workshop mods, then builds what
changed, updates folders and server keys, publishes, and checks every published file. New files
are prepared and hashed first, so they go live only moments before the manifest that describes
them.

### Finding your way

Every screen works the same way: pick something in the list on the left, or make one with **New**.
The one main button is at the bottom right (**Build**, **Release**, **Start Server**). The **⋯**
menu at the top right holds everything you don't need every day. The search at the top (Ctrl+K)
goes straight to any mod, modset, repository, event, server or setting. **Settings** is the gear.

**Overview** shows mods, repositories and servers in the order the work goes. Its main button is
the next step, such as **Build it** or **Review release**.

### Repositories

- **Contents** has the folders players get, and **Waiting to go out** lists what the next release
  changes. Ticks wait for that release, because removing a folder at once would break downloads
  for players on the current revision. They are forgotten when Stepon closes.
- **Events** says which mods a game night needs. Its **Groups** are sets that events can share.
- **Player settings** has the public address, access, game servers and launch options.
- **Share** copies the link for players or saves a `.sorepo` or `.stepoff` file.
- **⋯** has **Publish only** (a release without building), **Check files again**, **All links**
  (changes there take effect at once), **Rescan**, **Open folder** and **Remove repository**.
- Removing a repository moves its folder to `<repositories>/.removed`; nothing is deleted. To bring
  it back, move the folder back and use **Undo**, or enter its events and settings again.

### Adding mods

- **Add mods** lists Workshop downloads and your own mods. Choose several and add them at once,
  merged into one pack or each as its own `@mod`. **Add by link or folder** takes any other mod.
- **New → Import launcher preset** makes a modset from a list exported by the Arma 3 Launcher.
- The **⋯** on a folder builds only that folder, or keeps it server-only.
- **⋯ → Check required mods** asks Steam which other Workshop mods yours need. This is the only thing
  that contacts Steam's website, and only when you click it. It needs `curl`.
- Drag mods to reorder them. **Undo** (Ctrl+Z) takes back changes to settings and modsets,
  but not files on disk.

### Old folders

A folder that no modset builds any more stays live until it is moved away. Stepon asks after
a build and lists such folders on **Overview**. Moving them also removes their links from
repositories, and keeps the files in `<output>/.previous/.removed` until
**Mods → Builds → ⋯ → Clean backups**.

### Running servers

**Start Server** and **Restart** save changes under **Configuration** and **Missions** first. A
`server.cfg` that Stepon didn't make is never replaced that way.

Servers keep running when Stepon closes with **Leave Running**, and are found again next time
(`running.json` in the config folder). A server that keeps crashing restarts after 3, 10, 30,
60 and 120 seconds, then stays down. With an RCon password set, Stepon writes `RConPassword`
and `RConPort` to BattlEye's `BEServer_x64.cfg` (`beserver_x64.cfg` on Linux) at each start
and leaves its other lines alone.

### Headless CLI

    stepon --release Main --build My_Mods --update-mods --note "Weekly update"
    stepon --build My_Mods --sync-keys --publish Main --note "Weekly update"
    stepon --build-all --skip-missing
    stepon --check-repo Main
    stepon --build-all --remove-leftovers
    stepon --version

### Architecture

- `src/setup.rs` finds the usual folders for a new config. The GUI saves `config.toml` in `%LOCALAPPDATA%\stepon`
  (Windows), `~/Library/Application Support/stepon` (macOS), or `~/.config/stepon` (Linux).
- `src/sign.rs` provides a built-in, streaming BI v3 PBO signer (`.biprivatekey` → `.bisign`)
  so signing works across all platforms without `DSSignFile.exe`. An external signer path can
  still be configured in **Settings**.
- `src/engine.rs` checks, builds and restores in parallel. Public outputs stage in
  `<output>/.staging` (reusing unchanged large files from live and using Copy-on-Write
  reflinks where supported); `server_only` outputs stage and swap inside `paths.server_mods`.
- `src/release.rs` runs a whole release as one job, for both the window and the CLI.
- `src/server.rs` handles repository symlinks, client server keys (skipping server-only mods),
  and Workshop scanning.
- `src/repo.rs` publishes and verifies `.stepoff-repo/` repositories (full Arma3Sync-style
  `autoconfig.json`, exportable `.sorepo` & Stepoff v0.8.1 `.stepoff` unit onboarding bundles,
  BLAKE3 manifest + gzip, FastCDC-2020 binary chunk maps for HTTP Range deltas, Addon Groups,
  Events with auto-selected default-on optional mods, changelogs, and optional Ed25519 signing).
  See `docs/stepoff-repo-format.md`.
- `src/arma_server.rs` & `src/a2s.rs` manage multiple Arma 3 Dedicated Server profiles with
  separated `-mod=` (linked to Repo Events/Groups) and `-serverMod=`, Start/Stop/Restart,
  live Steam `A2S_INFO` player/mission status with occupied-server stop/restart confirmation,
  crash auto-restart, and live `.rpt` log tailing.
- `src/updates.rs` finds, verifies and installs new versions of Stepon.
- `src/proc.rs` finds server processes again after a restart of Stepon.
- `src/preset.rs` reads launcher presets, `src/depends.rs` the required items on Workshop pages.
- `src/steamcmd.rs` runs batched SteamCMD Workshop updates (app 107410) and Arma 3 Dedicated
  Server updates (app 233780).
- `src/ui/kit.rs` comes from Stepoff.
- `STEPON_SHOTS=<folder> cargo test` also writes UI screenshots.

On Windows, making repository links needs the app to run as administrator (or Developer Mode).

## License

[GNU Affero General Public License v3.0](LICENSE). Stepon is not affiliated with Bohemia Interactive.
The fonts have [their own licenses](assets/fonts).
