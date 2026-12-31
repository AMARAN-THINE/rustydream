//! Keyboard macros, ref: `{skin}/macros`. Key names are BYOND's: `W`, `5`,
//! `;`, `North` (up arrow), `Northeast` (Page Up), `Return`, `Space`, `F1`,
//! `Numpad0`, `Shift`, `Ctrl`, `Alt`. Case does not matter; Goonstation's
//! `.keydown` upper-cases them (input.dm:19) and knows its modifiers as ALT,
//! SHIFT and CTRL (:22-30).

use crate::command::{expand, Kind};
use crate::dmf::{Elem, Set};

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Mods {
    pub shift: bool,
    pub ctrl: bool,
    pub alt: bool,
}

impl Mods {
    fn flag(&mut self, name: &str) -> Option<&mut bool> {
        match name.to_ascii_lowercase().as_str() {
            "shift" => Some(&mut self.shift),
            "ctrl" => Some(&mut self.ctrl),
            "alt" => Some(&mut self.alt),
            _ => None,
        }
    }
}

/// A macro's name taken apart, e.g. `CTRL+T`, `Any+UP`, `North+REP`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Combo {
    /// Lower case; `any` for the Any macro.
    pub key: String,
    pub mods: Mods,
    pub up: bool,
    pub rep: bool,
}

impl Combo {
    /// Modifiers may stand in any place. A space counts as `+`: a server winset
    /// may turn one into the other (keymap.dm:44 sends `name=CTRL+T` bare).
    pub fn parse(name: &str) -> Option<Combo> {
        let mut c = Combo { key: String::new(), mods: Mods::default(), up: false, rep: false };
        let mut s = name.trim();
        loop {
            let sep = ['+', ' '];
            if let Some((flag, rest)) = s.split_once(sep).and_then(|(m, r)| Some((c.mods.flag(m)?, r))).filter(|(_, r)| !r.is_empty()) {
                (*flag, s) = (true, rest);
                continue;
            }
            let Some((rest, m)) = s.rsplit_once(sep).filter(|(r, _)| !r.is_empty()) else { break };
            match (c.mods.flag(m), m.to_ascii_lowercase().as_str()) {
                (Some(flag), _) => *flag = true,
                (_, "up") => c.up = true,
                (_, "rep") => c.rep = true,
                _ => break,
            }
            s = rest;
        }
        c.key = s.to_ascii_lowercase();
        (!s.is_empty()).then_some(c)
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Phase {
    Press,
    Repeat,
    Release,
}

/// Which keys are down, and which commands an event leads to. The macro set is
/// passed in each time, so renames by the server count at once (keymap.dm:44).
#[derive(Debug, Clone, Default)]
pub struct Keys {
    held: Vec<String>,
    /// Run `Any` as well when a key has a macro of its own. The reference does
    /// not say; off, as remembered from BYOND, not verified here.
    pub any_with_specific: bool,
}

impl Keys {
    /// A key went down, or repeats: a key already held is a repeat, and then
    /// only `+REP` macros run. `+REP` macros run on the first press too.
    pub fn press(&mut self, set: &Set, key: &str, mods: Mods) -> Vec<String> {
        let repeat = self.held.iter().any(|k| k.eq_ignore_ascii_case(key));
        if !repeat {
            self.held.push(key.to_string());
        }
        self.run(set, key, mods, if repeat { Phase::Repeat } else { Phase::Press })
    }

    /// A key went up. This runs even if its press was never seen here:
    /// skin_input_box.dm:15-17 relies on `Return+UP` after a Return that the
    /// text box swallowed.
    pub fn release(&mut self, set: &Set, key: &str, mods: Mods) -> Vec<String> {
        self.held.retain(|k| !k.eq_ignore_ascii_case(key));
        self.run(set, key, mods, Phase::Release)
    }

    /// The window lost focus, or another macro set takes over: release all held
    /// keys, in the order they went down. `set` is the one that was active.
    /// Our choice, so that no key sticks on the server; input.dm:295-297 has a
    /// workaround for just that, so BYOND itself may not do it.
    pub fn focus_lost(&mut self, set: &Set) -> Vec<String> {
        let held = std::mem::take(&mut self.held);
        held.iter().flat_map(|k| self.run(set, k, Mods::default(), Phase::Release)).collect()
    }

    pub fn held(&self) -> &[String] {
        &self.held
    }

    fn run(&self, set: &Set, key: &str, mut mods: Mods, phase: Phase) -> Vec<String> {
        // Whether a toolkit counts Shift itself as "Shift held" varies.
        if let Some(own) = mods.flag(key) {
            *own = false;
        }
        let hits = |key: &str, mods: Mods| -> Vec<&Elem> {
            let fits = |c: Combo| c.key.eq_ignore_ascii_case(key) && c.mods == mods && c.up == (phase == Phase::Release) && (c.rep || phase != Phase::Repeat);
            set.elems.iter().filter(|e| !e.is_disabled() && Combo::parse(e.name()).is_some_and(fits)).collect()
        };
        // Modifiers must match exactly: from memory of BYOND, not verified here.
        let mut found = hits(key, mods);
        if found.is_empty() || self.any_with_specific {
            // `Any` takes no modifiers and fires whatever is held (ref).
            found.extend(hits("any", Mods::default()));
        }
        let star = |name: &str| (name == "*").then(|| (key.to_string(), Kind::Text));
        found.iter().map(|e| expand(e.command(), star)).filter(|c| !c.is_empty()).collect()
    }
}
