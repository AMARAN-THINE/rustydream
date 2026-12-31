//! The interface as a model, without widgets: the server's skin and what it sets, shows and asks.
use byond_protocol::ui::{winget_reply, Frame};
use byond_skin::{
    dmf::{Dmf, Set, SetKind},
    macros::{Keys, Mods},
    skin::{Ctx, Effect, Skin},
};
use gtk4::gdk;

#[derive(Default)]
pub struct Interface {
    pub skin: Option<Skin>,
    keys: Keys,
}

impl Interface {
    /// Apply one frame. Returns what to send back, for `GameSession::send_raw`: servers wait for
    /// the answer to winget() and winexists(), so there always is one.
    pub fn absorb(&mut self, f: &Frame) -> Option<(u16, Vec<u8>)> {
        if let Frame::Skin { dmf, .. } = f {
            match Dmf::parse(dmf) {
                Ok(d) => self.skin = Some(Skin::new(d)),
                Err(e) => eprintln!("skin: {e:?}"),
            }
            return None;
        }
        let skin = self.skin.as_mut();
        match f {
            Frame::Winget { control, params, id } => return Some(winget_reply(*id, &skin.map_or(String::new(), |s| s.winget(control, params)))),
            Frame::Winexists { control, id } => return Some(winget_reply(*id, skin.as_ref().map_or("", |s| s.winexists(control)))),
            Frame::Winset { control, params } => {
                if let Some(s) = skin {
                    for c in control.split(';') {
                        s.winset(c, params);
                    }
                }
            }
            Frame::Winclone { template, clone } => drop(skin.map(|s| s.winclone(template, clone))),
            Frame::Winshow { window, show } => drop(skin.map(|s| s.set(window, "is-visible", if *show { "true" } else { "false" }))),
            _ => {}
        }
        None
    }

    /// A key went down (or repeats) or up: the command lines to run, by the server's macros.
    pub fn key(&mut self, key: &str, mods: Mods, down: bool) -> Vec<String> {
        let Some(skin) = &mut self.skin else { return vec![] };
        let Some(set) = macros(skin) else { return vec![] };
        let commands = if down { self.keys.press(set, key, mods) } else { self.keys.release(set, key, mods) };
        run(skin, commands)
    }

    /// The window lost the keyboard: let go of every key, or the character walks on.
    pub fn focus_lost(&mut self) -> Vec<String> {
        let Some(skin) = &mut self.skin else { return vec![] };
        let Some(set) = macros(skin) else { return vec![] };
        let commands = self.keys.focus_lost(set);
        run(skin, commands)
    }
}

/// The main window's macros; test worlds without that window have just one set.
fn macros(skin: &Skin) -> Option<&Set> {
    skin.macro_set("mainwindow").or_else(|| skin.sets.iter().find(|s| s.kind == SetKind::Macro))
}

fn run(skin: &mut Skin, commands: Vec<String>) -> Vec<String> {
    let effects = commands.iter().flat_map(|c| skin.run(c, &Ctx::default())).collect::<Vec<_>>();
    effects.into_iter().filter_map(|e| if let Effect::ServerVerb(line) = e { Some(line) } else { None }).collect()
}

/// BYOND's name for a key, whatever the modifiers made of it.
pub fn key_name(key: gdk::Key) -> Option<String> {
    use gdk::Key as K;
    Some(match key {
        K::Up => "North",
        K::Down => "South",
        K::Left => "West",
        K::Right => "East",
        K::Home => "Northwest",
        K::End => "Southwest",
        K::Page_Up => "Northeast",
        K::Page_Down => "Southeast",
        K::Return | K::KP_Enter => "Return",
        K::Escape => "Escape",
        K::Tab | K::ISO_Left_Tab => "Tab",
        K::BackSpace => "Back",
        K::Insert => "Insert",
        K::Delete => "Delete",
        K::space => "Space",
        K::Shift_L | K::Shift_R => "Shift",
        K::Control_L | K::Control_R => "Ctrl",
        K::Alt_L | K::Alt_R | K::Meta_L | K::Meta_R => "Alt",
        K::KP_Add => "Add",
        K::KP_Subtract => "Subtract",
        K::KP_Multiply => "Multiply",
        K::KP_Divide => "Divide",
        K::KP_Decimal => "Decimal",
        _ => {
            let name = key.name()?;
            if let Some(n) = name.strip_prefix("KP_").filter(|n| n.len() == 1) {
                return Some(format!("Numpad{n}"));
            }
            if name.starts_with('F') && name[1..].parse::<u8>().is_ok() {
                return Some(name.to_string());
            }
            return key.to_unicode().filter(|c| !c.is_control()).map(|c| c.to_uppercase().collect());
        }
    }
    .to_string())
}

pub fn mods(state: gdk::ModifierType) -> Mods {
    Mods {
        shift: state.contains(gdk::ModifierType::SHIFT_MASK),
        ctrl: state.contains(gdk::ModifierType::CONTROL_MASK),
        alt: state.contains(gdk::ModifierType::ALT_MASK),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    #[test]
    fn keys_by_the_servers_macros() {
        let mut i = Interface::default();
        assert!(i.key("W", Mods::default(), true).is_empty(), "no skin yet");
        let dmf = "macro \"m\"\n\telem\n\t\tname = \"Any\"\n\t\tcommand = \".keydown [[*]]\"\n\telem\n\t\tname = \"Any+UP\"\n\t\tcommand = \".keyup [[*]]\"\nwindow \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\t\tis-default = true\n\t\tmacro = \"m\"\n";
        assert_eq!(i.absorb(&Frame::Skin { dmf: dmf.into(), hub: String::new(), unknown: 0 }), None);
        let down = i.key("W", Mods::default(), true);
        assert_eq!((down.len(), down[0].to_uppercase()), (1, ".KEYDOWN \"W\"".into()));
        assert_eq!(i.focus_lost().len(), 1, "a held key is let go");
        assert!(i.focus_lost().is_empty());
        assert_eq!(key_name(gdk::Key::w).as_deref(), Some("W"));
        assert_eq!(key_name(gdk::Key::Up).as_deref(), Some("North"));
        assert_eq!(key_name(gdk::Key::KP_5).as_deref(), Some("Numpad5"));
        assert_eq!(key_name(gdk::Key::F3).as_deref(), Some("F3"));
    }

    // s2c 0xaf skin frame captured 2026-12-31 from the re/keyworld
    // DreamDaemon on port 51862 (capdump, /tmp/cap_key.txt): 188 bytes =
    // the world's interface/skin.dmf as NUL-terminated text, an empty hub
    // (00), then the trailing u16 (0).
    const SKIN_P0: &str = "6d 61 63 72 6f 20 22 6b 65 79 73 22 0a 09 65 6c 65 6d 0a 09 09 6e 61 6d 65 20 3d 20 22 41 6e 79 22 0a 09 09 63 6f 6d 6d 61 6e 64 20 3d 20 22 2e 6b 65 79 64 6f 77 6e 20 5b 5b 2a 5d 5d 22 0a 09";
    const SKIN_P1: &str = "65 6c 65 6d 0a 09 09 6e 61 6d 65 20 3d 20 22 41 6e 79 2b 55 50 22 0a 09 09 63 6f 6d 6d 61 6e 64 20 3d 20 22 2e 6b 65 79 75 70 20 5b 5b 2a 5d 5d 22 0a 77 69 6e 64 6f 77 20 22 6d 61 69 6e 77 69";
    const SKIN_P2: &str = "6e 64 6f 77 22 0a 09 65 6c 65 6d 20 22 6d 61 69 6e 77 69 6e 64 6f 77 22 0a 09 09 74 79 70 65 20 3d 20 4d 41 49 4e 0a 09 09 6d 61 63 72 6f 20 3d 20 22 6b 65 79 73 22 0a 00 00 00 00";

    #[test]
    fn captured_skin_frame_drives_the_keys() {
        let payload = hex(&format!("{SKIN_P0} {SKIN_P1} {SKIN_P2}"));
        assert_eq!(payload.len(), 188);
        let mut i = Interface::default();
        assert_eq!(i.absorb(&Frame::parse(0xaf, &payload).expect("0xaf parses")), None);
        assert_eq!(i.key("w", Mods::default(), true), [".keydown \"w\""]);
        assert_eq!(i.key("w", Mods::default(), false), [".keyup \"w\""]);
    }

    #[test]
    fn worlds_without_a_main_window() {
        let skin = |dmf: &str| {
            let mut i = Interface::default();
            i.absorb(&Frame::Skin { dmf: dmf.into(), hub: String::new(), unknown: 0 });
            assert!(i.skin.is_some(), "{dmf:?} parses");
            i
        };
        let mut i = skin("macro \"k\"\n\telem\n\t\tname = \"Any\"\n\t\tcommand = \".x [[*]]\"\n");
        assert_eq!(i.key("q", Mods::default(), true), [".x \"q\""]);
        // No macros at all: keys do nothing.
        for dmf in ["", "window \"w\"\n\telem \"e\"\n\t\ttype = MAIN\n"] {
            assert!(skin(dmf).key("q", Mods::default(), true).is_empty());
        }
    }

    #[test]
    fn modifiers() {
        use gdk::ModifierType as M;
        let m = |s| { let m = mods(s); (m.shift, m.ctrl, m.alt) };
        assert_eq!(m(M::empty()), (false, false, false));
        assert_eq!(m(M::SHIFT_MASK), (true, false, false));
        assert_eq!(m(M::SHIFT_MASK | M::CONTROL_MASK), (true, true, false));
        assert_eq!(m(M::SHIFT_MASK | M::CONTROL_MASK | M::ALT_MASK), (true, true, true));
    }
}
