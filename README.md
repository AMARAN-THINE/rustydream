# ss13-client

A free client for Space Station 13, written from scratch in Rust and GTK4. It speaks the network protocol of BYOND 516, so it joins the
servers there are: no change to the server, no BYOND software and no Windows on your side.

It is not a new game and not a server. [Space Station 14](https://spacestation14.com) and [OpenDream](https://github.com/OpenDreamProject/OpenDream)
are different projects with different aims; [Fugue](https://github.com/toomykins/fugue) and DMRun have the same aim as this one, and we learned much from them.

**State: early, playable.** Rounds of Goonstation have been played on a private server, by two players at once, and on a public one.

| Works | Does not, or is not known |
|---|---|
| Map, light, shadows, animations, smooth walking | Vehicles: a small pod can be boarded, steered and its dashboard used; space flight, submarines and tanks are not tried |
| Chat, status panel, tgui windows that can be moved, the PDA, prompts, the game's menu | Windows with a GRID control |
| Clicking, dragging, hover, a list of what is on a tile | Codebases other than Goonstation |
| Sound and music | Some display settings of the game's menu (icon size, stretching, fullscreen), and taking screenshots |
| Signing in with a BYOND account, and playing on a public Goonstation server (one server, one evening so far) | Other public servers and other games: not tried |
| Drawing by the graphics chip (Vulkan, OpenGL) or the processor | Anything but Linux |

## Build

Rust 1.87 or later, GTK 4.14 or later and WebKitGTK 6.0. For sound also libsndfile, libopenmpt and libpulse-simple (PipeWire has one); without them it is silent.

```sh
# Arch: pacman -S gtk4 webkitgtk-6.0 libsndfile libopenmpt libpulse
cargo build --release                 # --profile small for old laptops
target/release/ss13-client --play HOST:PORT
```

You join as a guest, like BYOND's own client without an account. `--sign-in` asks for a BYOND name and password and keeps the key it gets in
`~/.local/share/ss13-client/account`, which only you can read; `--sign-out` removes it. **BYOND's sign-in is not encrypted**, in any client:
use a password that you use nowhere else.

**Do not use this on Goonstation's servers for now.** [Their rules](https://wiki.ss13.co/Rules) forbid modified clients. We've asked whether this one is allowed; until they answer, don't use it there.

Elsewhere too: read the server's rules and ask its admins before you join with an unofficial client. This one does not pretend to be BYOND's: servers see 613 in the client's computer number (`identity.rs`).

## Where things are

| | |
|---|---|
| `crates/byond-protocol` | the connection, the messages, accounts, the state of the world; no window |
| `crates/byond-icons`, `byond-map`, `byond-skin`, `byond-dm` | .dmi, .dmm, .dmf and DM source |
| `crates/ss13-draw` | drawing by the graphics chip |
| `crates/ss13-client` | the window |
| `docs/PROTOCOL.md` | what we know of the protocol, and how we know it; a lab notebook, corrected as it goes |
| `testworlds` | small worlds that the live tests run |

## Tests

`cargo test --release` needs nothing. The tests called `live_*` start BYOND's own server from `~/ss13re/byond-linux` with a world from `~/ss13re/testworld` or
`~/ss13re/rscworld`, and pass without testing anything if those are missing. Do not test against other people's servers.

Useful: `SS13_TIMES=1` (what takes how long), `SS13_RECORD=FILE` (write the session down; `--live replay FILE` draws it again), `SS13_DRAW=vulkan|gl|cpu`,
`SS13_SOUND=file:/dev/null`. **A recording holds everything you saw and said**: look at it before you attach it to an issue.

## How it was made

Largely by AI models (Claude and a local Qwen), directed and played by a human. Facts about the protocol come from watching our own servers, from
reading BYOND's programs, and from Fugue's published notes. There is no BYOND code and no game content in here.

BYOND is a trademark of BYOND Software; this project is not theirs and not endorsed by them. Nor is it a project of Goonstation.

## Licence

MIT, see `LICENSE`. What comes from others is in `THIRD-PARTY.md`.
