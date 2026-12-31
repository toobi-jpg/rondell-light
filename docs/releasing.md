# Releasing

This page is Rondell's. Rondell Light has no installer: see [rondell-light](rondell-light.md).

How a version of Rondell becomes the installer on the Releases page, and how installed copies get it. GitHub builds a release when a version tag is pushed. A person tries it and publishes it.

## Key files
- `.github/workflows/release.yml` — runs on a pushed tag `v<version>`: the checks, the installer, a draft release
- `tools/installer.ps1` — builds the installer, the update package and the ZIP, on GitHub and on your own PC
- `CHANGELOG.md` — a release's text is its part of this file
- `src/update.rs` — how an installed copy finds, checks and applies an update ([architecture](architecture.md))

## How it works

### Make a release
1. Set the new `version` in `Cargo.toml` and run `cargo check`, which puts it into `Cargo.lock` too.
2. Write the version's part in `CHANGELOG.md` under `## <version> (<year>-<month>-<day>)`.
3. Get both into `main` and wait until its checks pass.
4. Push the tag: `git tag v<version>`, then `git push origin v<version>`.
5. Wait for the **Release** workflow. It stops when the tag is not the version in `Cargo.toml`, when `CHANGELOG.md` has no dated part for it, when a check of `.github/workflows/check.yml` fails, or when an installed copy, of this version or of the oldest one, would refuse the package or not find it in the feed.
6. Open the draft on the Releases page. Download its `RondellApp-win-Setup.exe`, install it over the version before and try it.
7. Try the ZIP too ([rustyfiles](rustyfiles.md)), then publish the draft as the latest release. Installed copies look once a day, so they have it within a day or two.
8. Bring the new ZIP into RustyFiles' add-on list.
9. Check that an installed copy of an older version takes the update: start it, wait until `%LOCALAPPDATA%\Rondell\rondell.log` says `update: <version> ready for the next start`, and start it again. A copy that has looked today looks again tomorrow: to try it at once, exit it and delete `%LOCALAPPDATA%\Rondell\update.json` first.

A release with a fault: publish a fixed one with a new number, or delete the release, and the one before is the latest again. A copy that has the faulty package but hasn't started with it yet drops it at its next daily look. A copy whose last run ended badly looks as soon as it starts.

### What a release holds
| File | For |
| :--- | :--- |
| `RondellApp-win-Setup.exe` | people: the installer |
| `RondellApp-<version>-full.nupkg` | installed copies: the package they update themselves with |
| `releases.win.json` | installed copies: the feed. It names the package, its size and its SHA-256 |
| `rondell-<version>-x64.zip` | RustyFiles' add-on store ([rustyfiles](rustyfiles.md)) |

Installed copies ask for `releases.win.json` at `releases/latest/download/` of the repository that built them, and for the package beside it. So the latest release needs these three files under these names.

### The installer
- `tools/installer.ps1` builds `rondell.exe` with the `release` profile and packs it with Velopack's `vpk`, in the version of the `velopack` crate. It installs for one Windows user into `%LOCALAPPDATA%\RondellApp`, without admin rights, and takes the place of the version that is there. When a PC lacks Microsoft's WebView2 Runtime or Visual C++ runtime, it gets them from Microsoft. The second is for the built-in models only: `rondell.exe` has it linked in.
- Nothing is signed. Windows warns about the installer, and Smart App Control can block it. The release's text says what to click.
- To make one yourself: `powershell -ExecutionPolicy Bypass -File tools/installer.ps1`. It needs the .NET SDK and Visual Studio's C++ redistributable files besides what a build needs, and puts the files into `target\installer`. Without a `services.json` ([build-and-test](build-and-test.md)) the copy it installs never updates itself.
- `the_real_package_passes_the_walk` in `src/update.rs` checks a package, and `releases.win.json` beside it, as an installed copy does. The workflow runs it from the oldest version's tag too, because installed copies keep the rules they came with. `the_real_feed_has_a_package_that_passes` does it with a published release. Both are ignored tests, and the comment above each one has its command.

### The repository's settings
- The workflow writes `services.json` itself: the feed is the repository's own Releases page, so a fork's copies update from the fork. There are no secrets.
- Nothing is signed, so whoever can publish a release can change every installed copy. Give that right to few people, with two-factor sign-in, let only them push `v*` tags, and turn on immutable releases.
- Never rename or delete the GitHub account or the repository. Installed copies ask at that address for good, so whoever gets the name after you can update every one of them.

## Rules
- **N133** The pack id is `RondellApp`, never `Rondell`: an uninstall deletes `%LOCALAPPDATA%\<pack id>`, and `%LOCALAPPDATA%\Rondell` holds the user's notes. Installed copies only take a package with this id.
- **N134** The app folder holds `rondell.exe` and nothing else. An installed copy refuses a package with any other file in it, and fetches it again only after a week.
- **N135** A published version's files never change. A fix gets a new number.

## Related
- [architecture](architecture.md) — the update check and its rules (N104)
- [build-and-test](build-and-test.md) — what a build needs, `services.json`, what uninstall deletes (N102)
