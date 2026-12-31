# How Rondell is built

Docs for people who change the code. If you only want to use Rondell, read the [manual](manual.md).

Start with [architecture](architecture.md) and [build and test](build-and-test.md). Then read the page of the part you change, and for anything you can see also [design core](design-core.md).

## The short version

Rondell is one Windows program, `rondell.exe`, written in Rust. Hold a hotkey over a selection and a ring of **pills** opens at the cursor. A pill runs its **steps**, which users see as actions.

- The UI thread runs `App` (`src/app.rs`: the ring, the prompt bar, the windows) and `Core` (`src/core/mod.rs`: hotkeys, rings, runs).
- Everything slow runs on a worker (`core::spawn_job`). Workers and the hook thread reach the UI thread only through messages: `core::send` to the core, `core::emit` from the app.
- The ring and the bar are Slint over Windows Composition glass. Settings, the chat panel and the notes are WebView2 pages (`settings/`, `QuickSearch/`) that talk to Rust with JSON messages.
- `src/store.rs` owns the settings file. `Rondell.defaults.json` holds what a new user gets.

A press goes like this: hook thread → `Core::on_hook` → a worker copies the selection → `Core::on_captured` → a rule picks the ring → `App` shows it → the chosen pill → `engine::run_pill` on a worker, step by step.

## Folders

| Folder | What it holds |
| :--- | :--- |
| `src/` | the program; `src/core/` is all that is no window |
| `ui/` | the Slint markup of the ring, the bar and the status pill |
| `settings/` | the pages of Settings, the notes and the welcome window |
| `QuickSearch/` | the page of the chat panel, with the libraries it uses |
| `tests/` | page tests (Node and Playwright) and the fixtures the Rust tests read |
| `tools/` | the checks, and the generators of icons, sounds and language models |
| `assets/` | what is built into the exe beside the pages: logo and icons, the ring's sounds, the model catalog, the licence texts, the exe's manifest |
| `docs/images/` | the README's pictures, and RustyFiles' store's (`store-*`) |
| `vendor/` | the language detector's models, cut to size |

## Parts

| Part | Main files | Page |
| :--- | :--- | :--- |
| Modules, threads, messages, start and exit | `src/main.rs`, `src/app.rs`, `src/core/mod.rs` | [architecture](architecture.md) |
| Building, tests, trying a change | `tools/check.sh`, `tools/live.ps1`, `tests/run.js` | [build-and-test](build-and-test.md) |
| The installer, making a release | `tools/installer.ps1`, `.github/workflows/release.yml`, `src/update.rs` | [releasing](releasing.md) |
| What Rondell Light leaves out, and its names | `src/brand.rs`, `tools/installer.ps1` | [rondell-light](rondell-light.md) |
| The add-on for RustyFiles | `src/rustyfiles.rs`, `src/look.rs` | [rustyfiles](rustyfiles.md) |
| Settings file: defaults, migration, keys, export | `src/store.rs`, `Rondell.defaults.json` | [settings-and-store](settings-and-store.md) |
| Settings window and welcome | `src/settings.rs`, `settings/shell.js`, `settings/welcome.js` | [settings-window](settings-window.md) |
| Colours, spacing, shared controls | `settings/settings.css`, `settings/controls.js`, `ui/tokens.slint` | [design-core](design-core.md) |
| Ring, prompt bar, status pill, glass, themes | `src/app.rs`, `src/comp.rs`, `ui/overlay.slint` | [native-ui](native-ui.md) |
| Hotkeys, copying the selection, gestures | `src/core/hook.rs`, `src/core/capture.rs`, `src/core/gesture.rs` | [hotkeys-and-gestures](hotkeys-and-gestures.md) |
| Which ring opens, pill fields, icons, dials | `src/core/rings.rs`, `src/core/route/`, `src/core/dial.rs` | [rings-and-pills](rings-and-pills.md) |
| Rings page | `settings/rings.js`, `settings/pills.js` | [ring-editor](ring-editor.md) |
| Pill editor | `settings/editor.js`, `settings/steps.js` | [pill-editor](pill-editor.md) |
| Steps: fields, engine, Try it | `src/core/engine/mod.rs`, `settings/steps.js` | [steps](steps.md) |
| What a step takes and gives | `src/core/engine/mod.rs`, `settings/base.js` | [data-flow](data-flow.md) |
| Record and replay | `src/core/actions.rs` | [actions-step](actions-step.md) |
| Model providers, built-in models | `src/core/provider.rs`, `src/core/engine/model.rs`, `src/core/builtin/`, `src/core/antigravity.rs` | [models-and-providers](models-and-providers.md) |
| Jev, screenshots, Find on screen | `src/core/jev.rs`, `src/core/screen.rs`, `src/mark.rs` | [jev-and-find-on-screen](jev-and-find-on-screen.md) |
| Chat panel | `src/answer.rs`, `src/panel.rs`, `QuickSearch/lib/qs-page.js` | [answer-panel](answer-panel.md) |
| Cards, tables and charts in answers | `src/core/answers/turn.rs`, `QuickSearch/lib/qs-page.js` | [rich-answers](rich-answers.md) |
| Saved answers, imports | `src/core/answers/` | [answer-history](answer-history.md) |
| Notes | `src/notes.rs`, `src/notes_files.rs`, `settings/notes.js` | [notes](notes.md) |
| File search: the index | `src/core/files/` | [file-index](file-index.md) |
| Find files bar, apps and settings pages | `src/core/files/query.rs`, `src/core/launcher/` | [find-files](find-files.md) |
| Clipboard history | `src/core/clipboard/`, `src/clip_panel.rs` | [clipboard](clipboard.md) |
| Bookmarks pill | `src/core/bookmarks/` | [bookmarks](bookmarks.md) |
| Volume, music, brightness | `src/core/media.rs`, `src/core/brightness.rs` | [media](media.md) |
| Voice input | `src/core/voice/` | [voice](voice.md) |
| Build with agent | `settings/agent.js`, `settings/builder.js`, `agent_build` in `src/core/engine/mod.rs` | [pill-builder-agent](pill-builder-agent.md) |
| What Paste and Import say about a shared pill | `settings/agent.js`, `settings/pills.js` | [share-review](share-review.md) |

## Common changes

- **A new step type:** `STEPS` and `STEP_GROUPS` in `settings/steps.js`, `run_step` in `src/core/engine/mod.rs`, `SPECS` and `riskOf` in `settings/agent.js`, both `AUTO_ICONS`, and the step table in the manual ([steps](steps.md), N29).
- **A new setting:** `Rondell.defaults.json`, `FALLBACK_DEFAULTS` in `settings/state.js`, and `store.rs` when it needs a range or a migration ([settings-and-store](settings-and-store.md), N8).
- **A new message from Settings:** `page_message` in `src/settings.rs`, `onHost` in the page, and a reply in `settings/mock.js` ([settings-window](settings-window.md), N13).
- **A new model provider:** `src/core/provider.rs` and `src/core/engine/model.rs` ([models-and-providers](models-and-providers.md)).
- **A colour, a gap, a control:** the tokens and the shared controls, never a second version ([design-core](design-core.md), N79, N82).
- **How the ring moves or where it opens:** `src/pure.rs`, with its twins in `settings/rings.js` and `settings/look.js` ([native-ui](native-ui.md), N17).

## Rules with numbers

Comments in the code name rules by number, for example `(N18)`. Each rule stands once in these docs, under **Rules** on the page of its part: search `docs/` for the number.

- **N** rules keep the app safe and working: never break one.
- **T** rules are traps, things that look right and are not.
- **P** rules are about speed and memory.
- **B** rules are workarounds that look odd but have a reason.

## Keeping the docs right

- Change the page of a part in the same commit as its behaviour. Change the [manual](manual.md) when users will notice.
- Write what is true now, not what changed. Git has the history.
- A new rule takes the next free number of its letter.
- `node tools/check-docs.js` checks that every path exists, that every page is linked here, and that each rule number in the code is defined once.
