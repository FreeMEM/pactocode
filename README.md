# PactoCode

**Understand and run software projects without reading their code.**

*[Léelo en español](LEEME.md) · [Download](https://github.com/FreeMEM/pactocode/releases)*

AI agents write more code than a person can read. PactoCode shows you the *what*: which pieces a system has, how they
talk to each other, what a change would break, and what is waiting for your decision. Every fact points to its
`file:line`, so you can check it.

![PactoCode showing its own map: the pieces by layer, and a walkthrough step by step](modelos/capturas/pactocode-mapa.png)

> PactoCode is young and changes often. Its interface is in Spanish, and the packages are for Linux x86-64.

## What it does

**Understand a system**

- A map by layers, with levels of detail.
- Animated walkthroughs: choose something that happens and watch it travel through the system.
- The blast radius of a change: what depends on a piece, and what breaks if you touch it.
- Questions with exact answers, and automatic checks of the code.
- Pull requests told on the map: which pieces, tables, routes and services they touch.

**Work on many projects at once**

- Consoles for [Claude Code](https://claude.com/claude-code), Codex CLI and Gemini CLI, in the folder of each project.
  They survive a restart of PactoCode.
- Tasks, each with its own branch and folder, so that several agents work without treading on each other.
- One place for what needs you: agents that are waiting, pull requests to merge and work left half done.
- An MCP server, so that the agents read the same map you see and can point at things on your screen.

The person decides. PactoCode does not grant permissions to the agents for you.

## Where the map comes from

- A program in [Pacto](https://github.com/FreeMEM/pacto), the language written by an AI and reviewed by a person, gives
  its exact map.
- For other languages, the map comes from analysing the code (there is an extractor for Django), from traces and access
  logs, or from a person or an agent who writes it.

The models are JSON files; the format is in [FORMATO.md](FORMATO.md) (in Spanish).

## Install

Every version is in [Releases](https://github.com/FreeMEM/pactocode/releases), with three packages:

- **Arch, CachyOS, Manjaro:** `sudo pacman -U pactocode-X.Y.Z-1-x86_64.pkg.tar.zst`
- **Debian, Ubuntu (22.04 or later):** `sudo apt install ./pactocode_X.Y.Z_amd64.deb`
- **Other distributions:** the AppImage: `chmod +x PactoCode_X.Y.Z_amd64.AppImage` and run it.

Then run `pactocode`. The consoles need the agent you want to use already installed.

## Build

It is Rust and [Tauri](https://tauri.app), in `app/`:

```sh
cd app
cargo build --release
target/release/pactocode              # opens the window
target/release/pactocode --servidor   # only serves http://127.0.0.1:8940/
target/release/pactocode --mcp        # MCP server for AI agents
cargo test -p pactocode-nucleo
```

## Licence

[MIT](LICENSE-MIT) or [Apache 2.0](LICENSE-APACHE), at your choice. `app/escritorio/vendor/` includes xterm.js and its
WebGL addon, under their own MIT licence ([LICENSE-xterm](app/escritorio/vendor/LICENSE-xterm),
[LICENSE-xterm-webgl](app/escritorio/vendor/LICENSE-xterm-webgl)).
