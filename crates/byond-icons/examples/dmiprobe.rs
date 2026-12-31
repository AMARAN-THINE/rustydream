//! dmiprobe PATH...: load .dmi files and print what the loader made of them —
//! has_metadata, state count, state names, frame of (state, dir) — so a sheet
//! that arrives wrong (e.g. one anonymous state over the whole sheet) is seen
//! at a glance. Usage: cargo run -p byond-icons --example dmiprobe -- F.dmi ...
use byond_icons::Icon;

fn main() {
    for arg in std::env::args().skip(1) {
        let icon = match Icon::load(&arg) {
            Ok(i) => i,
            Err(e) => {
                println!("{arg}: LOAD ERROR {e}");
                continue;
            }
        };
        println!(
            "{arg}: {}x{} sheet, metadata={}, {} state(s): {}",
            icon.sheet_width,
            icon.sheet_height,
            icon.has_metadata,
            icon.states.len(),
            icon
                .states
                .iter()
                .map(|s| format!("{}(dirs {}, frames {})", s.name, s.dirs, s.frames))
                .collect::<Vec<_>>()
                .join(", ")
                .chars()
                .take(220)
                .collect::<String>()
        );
        if let Some(s) = icon.state("truck") {
            for dir in 0..8u32 {
                let f = icon.frame(s, dir, 0);
                println!("   dir {dir:>3} -> frame at ({}, {}) {}x{}", f.x, f.y, f.width, f.height);
            }
        }
    }
}
