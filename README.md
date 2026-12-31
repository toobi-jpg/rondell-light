<p align="center"><img src="assets/light/rondell-light.png" alt="Rondell logo: a ring of pills" width="104"></p>

<h1 align="center">Rondell Light</h1>

<p align="center"><b>A ring of tools at your cursor.</b><br>The light version of <a href="https://github.com/toobi-jpg/rondell">Rondell</a>, for the file manager <a href="https://github.com/gelenmedya/rustyfiles">RustyFiles</a>.</p>

Select text or files, hold a key, and a ring of actions opens at your cursor. Move toward one and let go. Rondell Light can rewrite or translate the text where it stands, ask an AI about it, rename the files, or run a series of steps you built yourself. AI is optional.

<p align="center"><picture><source media="(prefers-color-scheme: dark)" srcset="docs/images/ring-dark.webp"><img src="docs/images/ring-light.webp" alt="Rondell Light's Settings window: a ring of pills, and a list of ready-made pills to add on the right" width="814"></picture></p>

## What is left out

RustyFiles already finds your files. So Rondell Light has no file search, no app launcher and no list of Windows settings pages, and nothing indexes your files in the background. Everything else of Rondell is here: AI pills, the chat panel, notes, clipboard history, dictation, text from the screen, bookmarks, music, volume, brightness, and your own pills and rings.

It follows RustyFiles' theme, colors, font, text size and glass. It has its own settings, so you can have Rondell on the same PC. If both run, give one of them another hotkey.

## Install

In RustyFiles, open **Settings > Add-ons > Add-on store**, and install Rondell Light. RustyFiles also updates and removes it.

It runs on Windows 10 and 11, and needs Microsoft's WebView2 Runtime, which Windows 11 has.

## Choose your AI

| Option | What you need | Where your text goes |
| :--- | :--- | :--- |
| Built-in model | A download in Settings: Qwen3.5 in three sizes | Stays on your PC |
| Ollama or LM Studio | One of them running, with a model | To the server you set, by default on your PC |
| Your own API key | A key from Anthropic, Google Gemini, OpenAI, DeepSeek, Mistral, xAI, Groq or another provider on the list | Straight to that provider, which bills you directly |
| Antigravity CLI | Google's program, installed and signed in | To Google, under your own sign-in |

## Privacy

There is no account, no tracking and no analytics. Your settings, answers and notes stay on your PC.

Your text leaves your PC only when you use something that sends it:

- A cloud AI pill sends it straight to the provider you chose.
- The pill builder sends your description, the open pill, your rings with their keys, rules and pill names, and your list of models to Google, with your own key or through the Antigravity CLI.
- A ring rule that asks an online AI model sends your selection when you press the ring's key.

[What Rondell can see](https://rondell.app/trust) lists every other call Rondell makes. Rondell Light makes no update check of its own.

## Build from source

You need Windows 10 or 11, [Git](https://git-scm.com/downloads/win) and [Rust](https://rustup.rs) with Microsoft's [C++ build tools](https://rust-lang.github.io/rustup/installation/windows-msvc.html). Then run this in PowerShell:

```powershell
git clone https://github.com/toobi-jpg/rondell-light
cd rondell-light
cargo build --release
```

[Rondell Light](docs/rondell-light.md) says how it differs from Rondell, and the [developer docs](docs/README.md) how both work inside.

## License

Rondell Light is free software under the [GNU General Public License 3.0](LICENSE). The libraries, fonts, icons and models it uses keep [their own licenses](assets/Rondell.notices.txt). The license covers the logo files too, but it gives no trademark rights: you may share unchanged copies as Rondell Light, and a changed version needs a name and a logo of its own.

<p align="center"><sub>© the Rondell authors</sub></p>
