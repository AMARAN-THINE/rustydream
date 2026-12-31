//! What the server is told of the mouse, or of a finger.
use crate::live;
use byond_protocol::command::{self, Ref};

/// What the server was last told that the mouse is on.
#[derive(Default)]
pub struct Hover {
    on: Option<live::Hit>,
    /// It has to be told when the mouse leaves that.
    told: bool,
}

impl Hover {
    /// The mouse is on `on` now, which wants to hear of the mouse coming and going, and of its moves. What to send, if anything.
    pub fn now(&mut self, on: Option<live::Hit>, (comes, moves): (bool, bool)) -> Option<Vec<u8>> {
        let same = on.as_ref().map(|o| o.src) == self.on.as_ref().map(|o| o.src);
        let send = if same { moves && on != self.on } else { comes || self.told };
        if send {
            self.told = comes;
        }
        if send || !same {
            self.on = on;
        }
        send.then(|| command::hover(self.on.as_ref().map(|o| (o.src, o.location, "mapwindow.map", o.params.as_str()))))
    }

    /// Something was let go over `src`: for the server the mouse is now on that.
    pub fn dropped(&mut self, src: Ref) {
        *self = Hover { on: Some(live::Hit { src, name: String::new(), location: Ref::Null, params: String::new() }), told: true };
    }
}

/// What to send when `button` is let go over `over`, pressed over `from`.
pub fn mouse_frames(from: Option<&live::Hit>, over: Option<&live::Hit>, button: &str, keys: byond_skin::macros::Mods, twice: bool, void: Option<&str>) -> Vec<(&'static str, Vec<u8>)> {
    const MAP: &str = "mapwindow.map";
    let held = [(keys.shift, "shift"), (keys.ctrl, "ctrl"), (keys.alt, "alt")];
    let keys: String = held.iter().filter(|k| k.0).map(|k| format!(";{}=1", k.1)).collect();
    let params = |h: &live::Hit| format!("{};{button}=1;button={button}{keys}", h.params);
    match (from, over, void) {
        (Some(from), Some(over), _) => {
            let plain = |kind| command::click(kind, over.src, over.location, MAP, &params(over));
            let mut out = vec![("up", plain(command::kind::MOUSE_UP))];
            if from.src != over.src {
                out.push(("drop", command::mouse_drop(from.src, over.src, from.location, over.location, MAP, &params(over))));
            } else {
                // Goonstation looks at the double click first, then at the click that made it one.
                if twice {
                    out.push(("double", plain(command::kind::DBL_CLICK)));
                }
                out.push(("click", plain(command::kind::CLICK)));
            }
            out
        }
        // Pressed and let go over nothing: the one MouseUp naming nothing.
        (None, None, Some(v)) => vec![("up", command::mouse_none(command::kind::MOUSE_UP, MAP, &format!("{button}=1;button={button}{keys};{v}")))],
        // Let go over nothing: the drop over the void, with the press's icon pair.
        (Some(from), None, Some(v)) => {
            let icons = from.params.split_once(";screen-loc=").map_or("", |(icons, _)| icons);
            vec![("drop", command::mouse_drop_void(from.src, from.location, MAP, &format!("{icons};{button}=1;button={button}{keys};{v}")))]
        }
        // Off the picture, or pressed over nothing and let go over something
        // (stock's reading of that last one is not recorded here — open, see STATUS).
        _ => vec![],
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;

    /// The bytes of a space-separated hex spec, as the frame builders write them.
    fn bytes(spec: &str) -> Vec<u8> {
        spec.split_whitespace().flat_map(|b| u8::from_str_radix(b, 16)).collect()
    }

    /// Onto and off things: the server hears of it only if one of the two wants to.
    #[test]
    fn hovering() {
        use byond_protocol::command::Ref;
        let on = |n, x| Some(live::Hit { src: Ref::Obj(n), name: String::new(), location: Ref::Turf(0), params: format!("icon-x={x}") });
        let (deaf, item, busy) = ((false, false), (true, false), (true, true));
        let mut h = Hover::default();
        assert!(h.now(on(1, 1), deaf).is_none() && h.now(on(2, 1), item).is_some());
        assert!(h.now(on(2, 5), item).is_none(), "within it, nobody asked");
        assert!(h.now(on(1, 1), deaf).is_some(), "off the item");
        assert!(h.now(None, deaf).is_none());
        assert!(h.now(on(3, 1), busy).is_some() && h.now(on(3, 1), busy).is_none() && h.now(on(3, 2), busy).is_some());
        assert_eq!(h.now(None, deaf).unwrap(), bytes("08 00 ff ff 00 ff ff 00 00 03 00 00 ff ff 00 00 00 00 ff ff 00 00 04 00"));
        assert!(h.now(None, deaf).is_none());
        // Dropped on something: the server took the mouse to be there, whatever it was.
        h.dropped(Ref::Obj(1));
        assert!(h.now(on(1, 1), deaf).is_none() && h.now(None, deaf).is_some());
    }

    #[test]
    fn mouse_frames_over_nothing() {
        use byond_protocol::command::Ref;
        let mods = byond_skin::macros::Mods::default();
        let cell = "screen-loc=3:9,4:9";
        // Pressed and let go over an unrendered pixel: ONE MouseUp naming
        // nothing — the id is stock's 0xffff sentinel, source and location
        // null atoms, and the params carry the button and the cell but no
        // icon pair (the bytes are the layout command.rs pins from the
        // captured frames).
        let got = mouse_frames(None, None, "left", mods, false, Some(cell));
        assert_eq!(got.len(), 1, "stock sends only an UP over empty space");
        assert_eq!(got[0].0, "up");
        assert_eq!(
            got[0].1,
            bytes("05 00 ff ff 00 ff ff 00 00 03 00 00 ff ff 00 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 6c 65 66 74 3d 31 3b 62 75 74 74 6f 6e 3d 6c 65 66 74 3b 73 63 72 65 65 6e 2d 6c 6f 63 3d 33 3a 39 2c 34 3a 39 00")
        );
        // Let go over nothing with a press on an atom: the drop over the void —
        // over a null atom, over_location the EMPTY string, both controls the
        // map's, the press's icon pair and the release cell's screen-loc.
        let hit = live::Hit {
            src: Ref::Obj(1),
            name: "TESTOBJ".into(),
            location: Ref::Turf((2 << 16) | 3),
            params: "icon-x=5;icon-y=6;screen-loc=9:6,8:12".into(),
        };
        let got = mouse_frames(Some(&hit), None, "left", mods, false, Some(cell));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "drop");
        assert_eq!(
            got[0].1,
            bytes("07 00 92 00 00 ff ff 00 00 07 00 01 01 00 00 00 00 00 ff ff 00 00 00 03 03 00 02 00 04 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 69 63 6f 6e 2d 78 3d 35 3b 69 63 6f 6e 2d 79 3d 36 3b 6c 65 66 74 3d 31 3b 62 75 74 74 6f 6e 3d 6c 65 66 74 3b 73 63 72 65 65 6e 2d 6c 6f 63 3d 33 3a 39 2c 34 3a 39 00")
        );
        // Nothing at all off the picture (no cell known), and nothing for a
        // press over nothing let go over something (stock's reading of that
        // last one is not recorded — open, see STATUS).
        assert!(mouse_frames(None, None, "left", mods, false, None).is_empty());
        assert!(mouse_frames(None, Some(&hit), "left", mods, false, Some(cell)).is_empty());
        // And a normal click still sends UP + CLICK only (unchanged).
        let got = mouse_frames(Some(&hit), Some(&hit), "left", mods, false, Some(cell));
        assert_eq!(got.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec!["up", "click"]);
    }
}
