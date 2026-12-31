//! BYOND skins without a GUI: the `.dmf` parser, keyboard macros, client-side
//! commands and winset/winget state. No GTK, no network, no I/O.
//!
//! # Using it from the window code
//! ```
//! use byond_skin::{dmf::Dmf, macros::{Keys, Mods}, skin::{Ctx, Effect, Skin}};
//! # let text = "macro \"m\"\n\telem\n\t\tname = \"Any\"\n\t\tcommand = \".keydown [[*]]\"\n\telem\n\t\tname = \"Any+UP\"\n\t\tcommand = \".keyup [[*]]\"\nwindow \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\t\tmacro = \"m\"\n";
//! let mut skin = Skin::new(Dmf::parse(text).unwrap()); // text of skin.dmf
//! let mut keys = Keys::default();
//! let mut sent = Vec::new();
//! for down in [true, true, false] { // press, auto-repeat, release
//!     let Some(set) = skin.macro_set("mainwindow") else { break };
//!     // `press` knows a repeat by the key being held already.
//!     let commands = if down { keys.press(set, "W", Mods::default()) } else { keys.release(set, "W", Mods::default()) };
//!     for c in commands {
//!         for effect in skin.run(&c, &Ctx::default()) {
//!             match effect {
//!                 Effect::ServerVerb(line) => sent.push(line), // game_session.run_command(&line)
//!                 Effect::Set { .. } => {}                     // update that widget
//!                 _ => {}                                      // Client(Quit), Client(Output{..}), ...
//!             }
//!         }
//!     }
//! }
//! assert_eq!(sent, [".keydown \"W\"", ".keyup \"W\""]);
//! ```
//! When a window loses keyboard focus call `keys.focus_lost(set)` and run what
//! it returns. Buttons, menu items and `on-*` events go through [`skin::Skin::run`]
//! too, with [`skin::Ctx`] naming the control and the value of `[[*]]`. Keep the
//! model current (`skin.set("mainwindow.input", "text", ..)`, `focus`, `size`):
//! conditions and `[[id.param]]` read it.
//!
//! # Sources
//! "ref:" means the DM Reference shipped in `byond-win/byond/help/ref/info.html`,
//! by anchor. Goonstation is cited by file and line. The rest is marked.
//!
//! # Open questions (chosen behaviour in brackets)
//! 1. Does `Any` also fire for a key with its own macro? [no; [`macros::Keys::any_with_specific`]]
//! 2. Does macro `T` fire while Shift is held? [no, it goes to `Any`]
//! 3. Is a `[[..]]` nested in `.winset "command=..."` filled in before or after
//!    the winset is taken apart? [after; see [`skin::Skin::run`]]
//! 4. Does BYOND run `+UP` macros when a window loses focus? [we do]
//! 5. Are quoted values in a server winset URL-decoded too? [no, only bare ones]
//! 6. Are control ids case-sensitive? [no]
//! 7. Does `;` separate commands in a command string? [no, only newline: `;` is a key name]

pub mod command;
pub mod dmf;
pub mod macros;
pub mod skin;
