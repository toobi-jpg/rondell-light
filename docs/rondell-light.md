# Rondell Light

Rondell Light is Rondell without file search, the app launcher and the list of Windows settings pages. It is an add-on for RustyFiles, which finds files itself. The other pages here describe Rondell; this one says what differs.

## Key files
- `Cargo.toml` — the feature `light`, on by default. `--no-default-features` builds Rondell
- `src/brand.rs` — `LIGHT`, and the names of each build
- `src/store.rs` — `fit_build` (stock rings), `normalize` (file search stays off)
- `src/core/engine/mod.rs` — `step_missing`, `pill_missing`
- `settings/shell.js` — `fitLight`, which takes file search out of the pages
- `assets/light/` — its app icon and the word "light", made by `tools/brand.js`
- `tools/installer.ps1`, `.github/workflows/release.yml` — build the ZIP and the draft release

## How it works
- **Files stay unread.** `files.on` loads as `false` whatever the settings file says, so no index is made, nothing watches the folders, and no model for it downloads. `launcher::start` does nothing. Settings' app pickers still list the installed apps when they open.
- **Find files is gone** from the stock rings, the Add pill list, the action list, the pill builder and the welcome window. A ring that comes from Rondell can still have such a pill: a pill made only of Find files isn't shown, and one with more actions says "Rondell Light has no file search" and ends.
- **Its own names.** Its folders are `%APPDATA%\Rondell Light` and `%LOCALAPPDATA%\Rondell Light`, its link is `rondell-light://`, and its add-on id is `rondell-light`. A Rondell on the same PC keeps its own files. Both use `Ctrl + Space` until one gets another hotkey.
- **Its own logo colour.** The app icon is the ring in ember (`#ff6a1a` to `#ffd2a6`) on a near-black tile. In Settings and the welcome window, `fitLight` gives the ring in the wordmark the same ember. Settings also has a small "light" beside the wordmark, in the same Lora (`assets/light/word.svg`, inlined in `index.html`). A save shows only its check there. The words and the tray icon stay as in Rondell.
- **No updates of its own.** RustyFiles updates it ([rustyfiles](rustyfiles.md)). There is no installer.

## Make a release
1. Set the version in `Cargo.toml` and `Cargo.lock`, and write its part of `CHANGELOG.md`.
2. Push the commit, then the tag `v<version>`. The workflow runs the checks, builds `rondell-light-<version>-x64.zip` and makes a draft release.
3. Try the draft's ZIP in RustyFiles, then publish it.
4. Send the new version, size and SHA-256 to RustyFiles' add-on list.

## Rules
- **N138** Rondell Light never reads or writes Rondell's files, registry keys or shortcuts: every such name comes from `src/brand.rs`.

## Related
- [rustyfiles](rustyfiles.md) · [find-files](find-files.md) · [releasing](releasing.md)
