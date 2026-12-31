# RustyDream

[![CI](https://github.com/AMARAN-THINE/rustydream/actions/workflows/ci.yml/badge.svg)](https://github.com/AMARAN-THINE/rustydream/actions/workflows/ci.yml)
[![Licence: MIT](https://img.shields.io/badge/licence-MIT-blue.svg)](LICENSE)

A free, native client for **Space Station 13**, written from scratch in Rust. It speaks the network protocol of BYOND 516, so it joins
existing servers as they are: nothing to change on the server, and no BYOND software, Windows or Wine on your side. For Linux and Android.

![A round of Goonstation on Linux](docs/images/desktop.webp)

> [!WARNING]
> **Goonstation does not permit this client on its servers.** [Their rules](https://wiki.ss13.co/Rules) forbid modified clients, and their admins have confirmed that this
> one counts (31 December 2026). RustyDream therefore refuses to connect there; please use BYOND's own client. A Goonstation you run yourself works.
> Elsewhere, read the server's rules and ask its admins before you join with an unofficial client.

**Status: playable, and not actively developed** since 31 December 2026. It works as described here; don't count on updates. Forks are welcome, and so are questions about the protocol notes.

Whole rounds of Goonstation have been played with it on a private server, by two players at once, and on a public one.

## What works

- **The world**: map, lighting, shadows, line of sight, filters, animations and smooth walking, drawn with Vulkan, OpenGL or the processor alone
- **The interface**: chat, status panel, the game's menu, tgui windows, the PDA, prompts and the server's own keyboard layouts
- **Playing**: clicking, dragging, hovering, a list of everything on a tile, inventory, vehicles
- **Sound**: effects, music and reverb
- **Accounts**: as a guest, or signed in with a BYOND account
- **Speed**: a picture takes about 2 ms on a mid-range graphics card (RX 6650 XT, median over a round)

### Not yet

- Codebases other than Goonstation
- Windows with a GRID control, and some of the game's display settings (icon size, stretching, fullscreen)
- Weapons and cargo of vehicles are not tried
- Windows and macOS

## Build and run

Needs Rust 1.87, GTK 4.14 and WebKitGTK 6.0, or later. Sound needs libsndfile, libopenmpt and libpulse-simple (PipeWire has one) when it runs; without them it is silent.

```sh
# Arch Linux
sudo pacman -S gtk4 webkitgtk-6.0 libsndfile libopenmpt libpulse
# Ubuntu 24.04
sudo apt install libgtk-4-dev libwebkitgtk-6.0-dev libsndfile1 libopenmpt0t64 libpulse0

cargo build --release                 # --profile small for old laptops
target/release/ss13-client --play HOST:PORT
```

You join as a guest, like BYOND's own client without an account. `--sign-in` asks for a BYOND name and password and keeps the key it gets in
`~/.local/share/ss13-client/account`, which only you can read; `--sign-out` removes it. **BYOND's sign-in is not encrypted**, in any client:
use a password that you use nowhere else.

## Android

![The same game in the Android app](docs/images/android.webp)

The same core with a screen made for touch: a stick to walk, buttons for the usual keys, tap to click, a long press for everything on a tile.
Android 11 or later. **It is new**: it plays on a Pixel 6 at about 55 pictures a second, and has been on no other phone yet.

```sh
rustup target add aarch64-linux-android
crates/ss13-android/build.sh          # needs the Android SDK (platform 34, build-tools 34.0.0), its NDK and a JDK
adb install target/android/rustydream.apk
```

It joins as a guest only, and has no tracker music.

## How it is put together

```mermaid
flowchart LR
  server([Game server]) <-- "encrypted TCP" --> protocol[byond-protocol]
  protocol --> core[ss13-core<br/>picture, light, sound]
  skin[byond-skin<br/>interface files] --> gtk & android
  icons[byond-icons<br/>.dmi] --> core
  core --> draw[ss13-draw<br/>graphics chip] --> gtk[ss13-client<br/>Linux, GTK4]
  core --> gtk & android[ss13-android<br/>Android]
```

| Crate | |
|---|---|
| `byond-protocol` | the connection, the messages, accounts and the state of the world; no window |
| `byond-icons`, `byond-skin`, `byond-map`, `byond-dm` | readers for .dmi, .dmf, .dmm and DM source |
| `ss13-core` | what every client shares: the picture, light, sight, text on the map, sound |
| `ss13-draw` | drawing by the graphics chip |
| `ss13-client` | the window on Linux |
| `ss13-android` | the Android app |

**[docs/PROTOCOL.md](docs/PROTOCOL.md) is what we know of BYOND's protocol, and how we know it**: a lab notebook, corrected as it goes.
If you write a tool, a server or another client, start there. `testworlds` has the small worlds that the live tests run.

## Contributing

Protocol findings and patches are welcome, though an answer may take a while: see [CONTRIBUTING.md](CONTRIBUTING.md).

## Related projects

[Fugue](https://github.com/toomykins/fugue) and DMRun have the same aim as this one, and we learned much from Fugue.
[OpenDream](https://github.com/OpenDreamProject/OpenDream) reimplements the whole engine, server included; [Space Station 14](https://spacestation14.com) is a new game.

## How it was made

Largely by AI models (Claude and a local Qwen), directed and played by a human. Facts about the protocol come from watching our own servers, from
reading BYOND's programs, and from Fugue's published notes.

## Licence

MIT, see [LICENSE](LICENSE). What comes from others is in [THIRD-PARTY.md](THIRD-PARTY.md). There is no BYOND code and no game content in the source; the
pictures above show [Goonstation](https://github.com/goonstation/goonstation)'s art and are [CC BY-NC-SA 3.0 US](https://creativecommons.org/licenses/by-nc-sa/3.0/us/).

BYOND is a trademark of BYOND Software. This project is neither theirs nor Goonstation's, and not endorsed by either.
