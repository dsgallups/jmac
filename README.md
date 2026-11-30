# jmac

jmac plays Windows games on an Apple Silicon Mac. It sets up what Windows games need (Wine, from open-source projects, plus a choice of graphics translators), shows your Steam library, downloads and starts your games, and works to make them feel like Mac games: Game Mode, controllers, the Dock and fullscreen.

jmac is free software (GPL-3.0-or-later). It is in early testing with a few testers, so expect rough edges, and please report them (see [Reporting a bug](#reporting-a-bug)).

**What jmac is not, or not yet:**

- Not for Intel Macs: it needs Apple Silicon.
- Not for games that only have a Linux version. They are out of scope.
- Not for games whose anti-cheat runs in the Windows kernel. A game's page says when its anti-cheat blocks it.
- Not a sandbox. Windows programs run as you and can reach your files, the way any app you run can. Only run games and installers you trust.
- Not yet: exporting a game as its own Mac app, and a built-in "Uninstall jmac". Both are planned for later versions. jmac also doesn't update itself: you download each new version (see [Updating](#updating)).

## Requirements

- A Mac with Apple Silicon (M1 or later).
- macOS 15 (Sequoia) or later. jmac has been tested on macOS 26 and 27; macOS 15 should work but is untested.
- Rosetta 2, Apple's translator for Intel apps. jmac offers to install it (see [Rosetta](#rosetta)).
- Your home folder on an APFS disk (the format of a Mac's built-in disk).
- An internet connection: for the first setup, which downloads about 500 MB, and for Steam.
- Free disk space: jmac always leaves 5 GB free and won't start a download below that, and its check warns below 20 GB. Your games need space on top of that, and games marked **Needs Steam** also need Steam's Windows app, about 2.5 GB.
- For Steam games: a Steam account, and the Steam Mobile app on your phone to sign in with.
- Only for Apple's D3DMetal (optional): a free Apple Account, to download Apple's Game Porting Toolkit.

## Install

Download jmac only from its GitHub Releases page: **https://github.com/dsgallups/jmac/releases**. There is no other official download. A copy from anywhere else may not be jmac.

1. On the releases page, download `jmac-<version>-arm64.zip` and `SHA256SUMS` from the newest release.
2. Check the download (optional, recommended). In Terminal, go to the folder that holds both files (usually `cd ~/Downloads`) and run `shasum -a 256 -c SHA256SUMS`. It must print `jmac-<version>-arm64.zip: OK`. Safari may unzip downloads by itself ("Open safe files after downloading" in Safari's settings), which leaves no zip to check: turn that off before you download, or use another browser.
3. Double-click the zip to unzip it. You get `jmac.app`.
4. In Finder, drag `jmac.app` into your **Applications** folder, then open it from there. Moving it with Finder before the first start should keep macOS from running it from a temporary place (see below). If your Mac account isn't an administrator, Finder asks for an administrator's password; you can instead make a folder named `Applications` in your home folder and drag jmac there.

## Opening jmac the first time

jmac is not notarized by Apple (that needs a paid Apple Developer membership), so macOS blocks it the first time. You let it through once, in System Settings:

1. Double-click `jmac.app` in Applications. macOS says it could not verify that jmac is free of malware. Click **Done**. Do not click Move to Trash.
2. Open **System Settings ▸ Privacy & Security** and scroll down to **Security**. Next to the message that jmac was blocked, click **Open Anyway**. The button is there for about an hour after step 1.
3. macOS asks again. Click **Open Anyway**, then enter your login password (or use Touch ID).

The exact wording differs between macOS versions. Apple describes these steps in [Open a Mac app from an unknown developer](https://support.apple.com/guide/mac-help/open-a-mac-app-from-an-unknown-developer-mh40616/mac).

**If jmac says "Drag jmac to Applications"**, it was opened without being dragged into Applications first, for example straight from Downloads, and macOS is running it from a temporary place. jmac can't work properly from there, so do what the note says: quit jmac, drag `jmac.app` into your Applications folder in Finder, then open it from there. **Show in Finder** shows where the copy is now. jmac never moves itself: only a move you make in Finder ends this.

If jmac is already in Applications and the note still shows, quit jmac, drag `jmac.app` out of Applications into another folder such as Downloads, drag it back into Applications, then open it.

## Setting up (Get Started)

The first window, **Get Started**, walks you through setup. It takes a few minutes, once.

1. **Check this Mac.** jmac checks the macOS version, Rosetta, the disk format and free space. Each problem comes with a button that fixes it or says what to do.
2. **Install the game engine.** Click **Install**. jmac downloads Wine and the graphics translators (about 500 MB) from their open-source projects. Every file is checked against a fingerprint built into jmac before it is used, and a download that stops picks up where it left off.
3. **Check graphics.** A few small test windows flash while jmac checks that graphics work.
4. **Sign in to Steam** (optional). See [Steam](#steam).
5. **Add Apple's D3DMetal** (optional). See [D3DMetal](#d3dmetal-optional).
6. Click **Start Playing**. macOS may ask whether jmac can send notifications: they tell you when a game is ready to play or needs you.

## Rosetta

Windows games run through Rosetta. A new Mac doesn't have it until something asks for it. If it is missing, Get Started shows **Rosetta is needed**:

1. Click **Install Rosetta**. macOS opens its own window that offers to install Rosetta.
2. Follow that window's steps, and agree to Apple's licence. jmac never installs Rosetta or agrees to the licence for you.
3. Come back to jmac. It checks again by itself.

If no macOS window appears, jmac shows a Terminal command to use instead (`softwareupdate --install-rosetta`), with a **Copy Command** button. The **Diagnostics** page offers the same while Rosetta is missing.

## Steam

Signing in is optional: games you add yourself work without Steam.

1. Install the Steam Mobile app on your phone (App Store or Google Play) and sign in to it.
2. In jmac, click **Show Code** in Get Started (or **Sign In** on the **Steam** page).
3. In the Steam app on your phone, tap the shield, then scan the code. Your Steam games appear in the **Library**.
4. Select a game and click **Get** to download it. Downloads show on the **Downloads** page.

Some games need Steam's own Windows app (the library marks them **Needs Steam**). The first time you play one, jmac sets that app up, which takes a few minutes and about 2.5 GB of disk space. The Windows Steam app then asks you to sign in once, in Valve's own window, apart from the code you scanned:

1. On the game's page, click **Sign In to Steam**. Valve's window can take a minute to appear.
2. Sign in there.
3. Press **Play** again.

jmac has no password field, and it never asks for, reads or stores your Steam password. Its own Steam sign-in is kept only in your Mac's Keychain.

If a Steam game has a Mac version, jmac says so and offers to play it in Steam for Mac instead.

To sign out, use **Sign Out…** on the Steam page. To also remove this Mac from your Steam account, open Steam Guard in the Steam Mobile app, then Authorized devices.

## Other games

To add a game you already have, use **Add Game…** (pick the game's `.exe` file) or **Run Installer…** (pick a game's installer, such as a setup file from GOG). Both are in the empty library and in the **File** menu.

jmac picks the graphics for each game and tries another option if one fails. A game's **Why?** shows what it picked. **Remove from Library…** and **Uninstall…** on the game's page take a game away again.

## D3DMetal (optional)

D3DMetal is Apple's graphics translator from the Game Porting Toolkit. A few newer games run best with it; most games don't need it. jmac never downloads or bundles it: you download it from Apple yourself, and jmac only imports your copy.

1. In Get Started (or on the **Engines** page), click **Open Apple's Page**.
2. On Apple's page, download the newest "Evaluation environment for Windows games" disk image (a `.dmg` file). Sign in with your Apple Account when Apple asks; a free one works.
3. Back in jmac, click **Look in Downloads** and then **Import** (macOS may ask whether jmac can see your Downloads folder), or click **Choose Disk Image…** and pick the file yourself.

jmac opens the disk image read-only, checks that Apple signed it, and copies D3DMetal and Apple's licence unchanged.

## Updating

jmac doesn't update itself yet. It checks jmac's GitHub Releases at most once a day, and when you click **Check Now** in **Settings ▸ Updates**. When there is a newer version it shows "jmac \<version\> is available" with a button that opens the download page. The check sends nothing about you or your Mac, and you can turn it off in Settings.

To update:

1. Quit jmac (⌘Q).
2. Download, check and unzip the new release as in [Install](#install).
3. In Finder, drag the new `jmac.app` into Applications and choose **Replace**.
4. Open it. macOS will most likely ask you to **Open Anyway** again, as in [Opening jmac the first time](#opening-jmac-the-first-time), because it is a new download.
5. The first time the new copy uses your Steam sign-in, macOS may ask whether jmac may use it from your Keychain. Click **Always Allow** (macOS asks for your login password). If you deny it, jmac asks you to allow it or to sign in again.

Your games, settings and Steam sign-in are kept in jmac's data folder and the Keychain, not in the app, so they stay.

## Uninstalling

There is no built-in "Uninstall jmac" yet. To remove jmac by hand:

1. If you signed in to Steam, click **Sign Out…** on the Steam page first. That removes jmac's Steam sign-in from your Keychain. You can also tick "Also remove the Windows Steam app".
2. Quit jmac.
3. Remove the per-game launchers from macOS's list of apps (optional). In Terminal:
   ```sh
   LSREG=/System/Library/Frameworks/CoreServices.framework/Frameworks/LaunchServices.framework/Support/lsregister
   for app in "$HOME/Library/Application Support/jmac/shims/"*.app; do "$LSREG" -u "$app"; done
   ```
4. Move these to the Trash (in Finder, **Go ▸ Go to Folder…** opens each path):
   - the app: `/Applications/jmac.app` (or `~/Applications/jmac.app`);
   - jmac's data: `~/Library/Application Support/jmac`. It holds the engines, the Steam games jmac downloaded to its default library, the games you installed with Run Installer…, and the settings and saves jmac kept for each game. Saves in Steam Cloud stay with Steam;
   - jmac's logs: `~/Library/Logs/jmac`;
   - what macOS keeps for jmac's window: `~/Library/Application Support/io.github.dsgallups.jmac`, `~/Library/Caches/io.github.dsgallups.jmac` and `~/Library/WebKit/io.github.dsgallups.jmac`, and, if they exist, `~/Library/Preferences/io.github.dsgallups.jmac.plist`, `~/Library/HTTPStorages/io.github.dsgallups.jmac` and `~/Library/Saved Application State/io.github.dsgallups.jmac.savedState`. None of these holds games or saves;
   - the Terminal command, if Settings added it: `~/.local/bin/jmac` (and the `PATH` line you pasted into your shell's startup file, if you did). If Settings said another jmac command was already there, that file is not jmac's: leave it.

   Or delete them all at once in Terminal (this skips the Trash). The first line removes `~/.local/bin/jmac` only if it is jmac's own link:
   ```sh
   [ "$(readlink "$HOME/.local/bin/jmac")" = "$HOME/Library/Application Support/jmac/bin/jmac" ] && rm "$HOME/.local/bin/jmac"
   rm -rf /Applications/jmac.app "$HOME/Applications/jmac.app" \
     "$HOME/Library/Application Support/jmac" "$HOME/Library/Logs/jmac" \
     "$HOME/Library/Application Support/io.github.dsgallups.jmac" \
     "$HOME/Library/Caches/io.github.dsgallups.jmac" "$HOME/Library/WebKit/io.github.dsgallups.jmac" \
     "$HOME/Library/Preferences/io.github.dsgallups.jmac.plist" "$HOME/Library/HTTPStorages/io.github.dsgallups.jmac" \
     "$HOME/Library/Saved Application State/io.github.dsgallups.jmac.savedState"
   ```
   Optionally, `tccutil reset All io.github.dsgallups.jmac` also makes macOS forget the answers you gave jmac's privacy prompts, such as access to your Downloads folder.
5. If you didn't sign out first, delete jmac's Steam sign-in from the Keychain. In Terminal, run `security delete-generic-password -s io.github.dsgallups.jmac.steam` until it says the item could not be found (there can be two items). It removes only items of exactly that service. In Keychain Access instead, delete only the items whose **Where** is exactly `io.github.dsgallups.jmac.steam`, not by their name: a copy built from source can make items with the same name for a scratch data folder, whose Where ends in `.dev-` and eight characters.

Games you added with Add Game… stay where they were. So does any extra library folder you added on the Steam page (**Add Folder…** or **Add Existing Steam Library…**), with the games jmac downloaded there and its `.wintomac-library` marker file: delete the folder yourself, or only that marker file if it is a Steam library you still use elsewhere. If you built jmac from source, its debug builds kept their own data in `~/Library/Application Support/wintomac-dev` (see [Building from source](#building-from-source)).

## Troubleshooting

- **The Diagnostics page.** Its system check lists what is wrong, each with a button that fixes it or takes you there: Check Again, Install Rosetta, Open Storage, Open Engines, Open Steam, Stop Leftover Programs (Windows programs a game left running), Rebuild Index (jmac reads its engines and games again from disk) and Run Graphics Check. It also lists recent games with how each ended, their log and their frame times.
- **A game doesn't start or runs badly.** Open its page: its log shows the game's output while it runs, and **Why?** shows the graphics jmac tries, in order, and why it leaves others out. Under **Advanced** are the game's settings, where you can change that order, and **Restore Last Good**, **Reset Settings (Keep Saves)** and **Show Game Files**. A game that plays in the Windows Steam app has no Reset Settings of its own: repair the Windows Steam app on the Steam page instead. For a Steam game, **Verify Files** checks its files and downloads only what is damaged.
- **Prompts you may see.**
  - Local Network, the first time a game starts: either answer is fine for single-player games. You can change it later in System Settings ▸ Privacy & Security ▸ Local Network.
  - Downloads folder: only when you click Look in Downloads for D3DMetal.
  - Notifications: when you click Start Playing.
  - Whether a game may accept incoming network connections: only if the macOS firewall is on (System Settings ▸ Network ▸ Firewall) and a game listens on the network, for example to host a multiplayer game. Allow lets other players reach it; Deny is fine for single-player games.
  - The Keychain, after an update: click Always Allow (see [Updating](#updating)).
  - "Support Ending for Intel-based Apps": macOS shows this about jmac's hidden per-game launchers, because Windows games run through Rosetta. Nothing is broken. The Diagnostics page says more about Rosetta.
- **"Drag jmac to Applications".** macOS is running jmac from a temporary place because it wasn't dragged into Applications in Finder. See [Opening jmac the first time](#opening-jmac-the-first-time).
- **A game didn't come to the front.** Click its icon in the Dock.
- **"wintomac" in a few places.** It is jmac's old name, and it still shows where a name is not just text: the `wintomac-app` process in Activity Monitor and crash reports, the `--- wintomac:` lines in a game's log, file names such as `.wintomac-library` and `wintomac-prefix.toml`, and the `wintomac =` key in game recipes. Your copy is still jmac.
- **Logs** are in `~/Library/Logs/jmac`: `app.log`, a folder per game session under `sessions`, and crash reports under `crash`. Turn on **Detailed logs** in Settings for more.
- **jmac in Terminal** (optional; nothing in the app needs it). In **Settings ▸ Use jmac in Terminal**, click **Add jmac to Terminal**. That links `~/.local/bin/jmac`; if Terminal doesn't look in `~/.local/bin` yet, Settings shows the one line to paste. Then `jmac --help` lists the commands. The command is made only once jmac runs from your Applications folder, not from macOS's temporary place.

## Reporting a bug

Bugs go to the issue tracker, **https://github.com/dsgallups/jmac/issues** (you need a GitHub account).

1. On the **Diagnostics** page, click **Create Diagnostics Bundle**. For one game, use the same button under **Advanced** on the game's page.
2. In Finder, choose **Go ▸ Go to Folder…** and enter `~/Library/Application Support/jmac/diag/bundles`. The newest pair is `<date>.zip` and `<date>-ISSUE.md`.
3. Open the `ISSUE.md` file. It has a title and text filled in for you, and says where to send them.
4. Open a new issue, paste that text, add what you did and what you saw, and attach the zip.

**Help ▸ Copy Diagnostics** copies a short text with jmac's version, and the **Copy diagnostics** button of an error message also copies what went wrong. Paste either into the issue too, after reading it.

**What the bundle holds:** the system check, the last graphics check, the newest 5 crash reports, the end of `app.log`, and for the last 5 game sessions what jmac planned and how the game ended, its Game Mode timeline, its frame times and the end of its Wine log. It never holds Steam's settings or account files, your Keychain or tokens. Every file in it is redacted on your Mac: your home folder, account name, full name and computer names, your Steam name and IDs, tokens and serial numbers are replaced. jmac sends nothing anywhere: you choose what to share, so look inside the zip first.

## What jmac sends over the internet

- Downloads of Wine, the graphics translators and other parts from their own projects (mostly on GitHub), and of Windows components from Microsoft and other vendors (such as NVIDIA and OpenAL) when a game needs them, each checked against a built-in fingerprint.
- Steam: your sign-in, your library, game downloads and store details, to Valve.
- The update check, to GitHub's public API, with no identifiers.
- How a game plays on Linux, from ProtonDB: when you open a Steam game's page, jmac sends that game's Steam ID to protondb.com. You can turn this off in Settings ("Ask ProtonDB how a game plays on Linux").

## Building from source

This section is for contributors. You need an Apple Silicon Mac with:

- the Xcode Command Line Tools (`xcode-select --install`);
- Rust through [rustup](https://rustup.rs); the pinned toolchain in `rust-toolchain.toml` installs itself;
- Node.js 22 or later;
- Homebrew's `mingw-w64`, `vulkan-headers` and `mono`, which build the small Windows test programs the app ships (`testapps/`);
- `cargo-nextest` and `cargo-deny` (`cargo install --locked cargo-nextest cargo-deny`; `cargo xtask check` needs cargo-deny).

```sh
cargo build                     # the core and the dev CLI (target/debug/wintomac); no Node needed
cargo nextest run               # the tests
cargo xtask check               # format, lints and the repository's own checks (offline)
cargo xtask testapps            # the Windows test programs the app bundles (needs mingw-w64)
npm --prefix app ci
npm --prefix app run tauri build -- --bundles app   # target/release/bundle/macos/jmac.app
```

- The code still uses the project's old name in places: the crates are `wintomac-*` and `wtm-*`, the dev CLI is `target/debug/wintomac`, and the environment variables start with `WINTOMAC_`.
- Debug builds use their own data folder, `~/Library/Application Support/wintomac-dev/home`, so they never see an installed jmac's library. They reach the Keychain only through a helper you build once with `cargo xtask keyhelper`. `WINTOMAC_HOME=<folder>` points any build at a scratch data folder of its own, with its own Keychain service (`io.github.dsgallups.wintomac.steam.dev-` and eight characters), so it never touches an installed jmac's Steam sign-in.
- A release build of the app (the last command) uses the same data folder as a downloaded jmac, `~/Library/Application Support/jmac`. To use the CLI on that library, use the app's own command from Settings.
- Build only `--bundles app`, never a DMG. A copy you build yourself is never quarantined, so it never shows Open Anyway or the "Drag jmac to Applications" note.
- `cargo xtask release` packages a release (the zip and `SHA256SUMS`). The steps around it are in [`docs/design/release-runbook.md`](docs/design/release-runbook.md).

Contributor notes are in [`CLAUDE.md`](CLAUDE.md), the user's decisions in [`docs/DECISIONS.md`](docs/DECISIONS.md), the design in [`docs/ARCHITECTURE.md`](docs/ARCHITECTURE.md) and the plan in [`docs/MILESTONES.md`](docs/MILESTONES.md).

## Licence

jmac is licensed under GPL-3.0-or-later ([`LICENSE`](LICENSE)). The app carries that licence and the notices of the software built into it, in `jmac.app/Contents/Resources/LICENSE` and `THIRD-PARTY-NOTICES.txt`. Wine and the graphics translators are downloaded from their own projects under their own licences, which the **Engines** page shows. Apple's D3DMetal stays under Apple's licence, which jmac copies with it.
