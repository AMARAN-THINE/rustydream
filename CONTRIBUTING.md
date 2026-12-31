# Contributing

## Tests

`cargo test --release` needs nothing else. The tests called `live_*` start BYOND's own server from `~/ss13re/byond-linux` with a world from
`~/ss13re/testworld` or `~/ss13re/rscworld`, and pass without testing anything if those are missing.

**Do not test against other people's servers.** Run your own; Goonstation's source is public. This client does not pretend to be BYOND's:
servers see 613 in the client's computer number (`identity.rs`). Please keep it that way.

Goonstation does not permit this client, so it refuses their servers (`barred.rs`). Patches that remove or get around that will not be taken.

## Finding out what went wrong

| | |
|---|---|
| `SS13_TIMES=1` | what takes how long |
| `SS13_RECORD=FILE` | writes the session down; `ss13-client --live replay FILE` draws it again |
| `SS13_DRAW=vulkan\|gl\|cpu` | who draws |
| `SS13_SOUND=file:/dev/null` | no sound |

**A recording holds everything you saw and said.** Look at it before you attach it to an issue.

## Protocol findings

They go into `docs/PROTOCOL.md`, with how you know: the bytes, the world that made the server send them, or where it is in the program. Say what is a guess.
Please do not paste BYOND's code, decompiled or not, and add no game files: icons, sounds and fonts belong to their games.

## Patches

Small ones, with a test where one is possible, and a sentence on what a player notices. Code from other projects: name it, with its licence, in `THIRD-PARTY.md`.
