//! Icons made at run time, against DreamDaemon's own GetPixel().
//! tests/recipes/: x.dmi (6x5) and y.dmi (4x7) with pixels at random, s.dmi (6x6); ops.txt has
//! `OP name width height recipe-in-hex` and then `PX state|dir|frame|moving|pixels from the lower left`.
use byond_icons::{recipe::Recipe, Icon};
use std::path::Path;

#[test]
fn as_the_server_says() {
    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/recipes");
    let files = ["x.dmi", "s.dmi", "y.dmi"].map(|f| Icon::load(dir.join(f)).unwrap());
    let ops = std::fs::read_to_string(dir.join("ops.txt")).unwrap();
    let mut icon: Option<(String, Icon)> = None;
    let (mut bad, mut seen) = (std::collections::BTreeMap::<String, (u32, u32, String)>::new(), 0);
    for l in ops.lines() {
        let (kind, rest) = l.split_once(' ').unwrap();
        if kind == "OP" {
            let p: Vec<_> = rest.split(' ').collect();
            let b: Vec<u8> = (0..p[3].len()).step_by(2).map(|i| u8::from_str_radix(&p[3][i..i + 2], 16).unwrap()).collect();
            let made = Recipe::read(&b).expect(p[0]).unwrap_or_else(|c| panic!("{}: step {c:#x}", p[0])).cook(|f| files.get(f as usize)).unwrap_or_else(|| panic!("{} makes nothing", p[0]));
            assert_eq!((made.width.to_string().as_str(), made.height.to_string().as_str()), (p[1], p[2]), "{}", p[0]);
            icon = Some((p[0].into(), made));
            continue;
        }
        let (name, icon) = icon.as_ref().unwrap();
        let p: Vec<_> = rest.split('|').collect();
        let (dir, frame, moving): (u32, u32, u32) = (p[1].parse().unwrap(), p[2].parse().unwrap(), p[3].parse().unwrap());
        let Some(state) = icon.states.iter().find(|s| s.name == p[0] && s.movement == (moving == 1)).or_else(|| icon.state(p[0])) else {
            bad.entry(name.clone()).or_default().2 = format!("no state {:?}", p[0]);
            continue;
        };
        let at = icon.frame(state, [0, 1, 0, 0, 2, 0, 0, 0, 3][dir as usize], frame - 1);
        let px = icon.crop(&at);
        for (i, want) in p[4].split(',').enumerate() {
            let (x, y) = (i as u32 % icon.width, icon.height - 1 - i as u32 / icon.width);
            let got = &px[((y * icon.width + x) * 4) as usize..][..4];
            let want: Vec<u8> = if want == "-" { vec![0; 4] } else { (1..9).step_by(2).map(|i| u8::from_str_radix(&want[i..i + 2], 16).unwrap()).collect() };
            seen += 1;
            // Rounding may differ by one.
            if !(want[3] == 0 && got[3] == 0) && got.iter().zip(&want).any(|(a, b)| a.abs_diff(*b) > 1) {
                let e = bad.entry(name.clone()).or_default();
                e.0 += 1;
                if e.0 == 1 {
                    e.2 = format!("{} at {x},{} is {got:02x?}, not {want:02x?}", &l[..l.len().min(14)], icon.height - 1 - y);
                }
            }
        }
        bad.entry(name.clone()).or_default().1 += 1;
    }
    // Turned by other than a right angle, a few pixels on the edge between two go the other way.
    bad.retain(|n, b| b.0 > if matches!(n.as_str(), "turn30" | "turn45") { 36 * b.1 / 4 } else { 0 } || (b.0 == 0 && !b.2.is_empty()));
    assert!(bad.is_empty(), "{bad:#?}");
    assert!(seen > 10_000);
}
