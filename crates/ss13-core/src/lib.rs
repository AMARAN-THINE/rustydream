//! The client without its windows. The desktop's `ss13-client` and the phone's `ss13-android` show it.
#[cfg(any(target_os = "android", test))]
mod android_sound;
pub mod affine;
pub mod filters;
pub mod glide;
pub mod link;
pub mod live;
pub mod maptext;
pub mod mouse;
pub mod reverb;
pub mod screen_loc;
pub mod sight;
pub mod sound;
pub mod web;

use byond_icons::Icon;

/// The place of BYOND direction `raw` (north 1, south 2, east 4, west 8) in an icon with `dirs`
/// directions. Icons lie south, north, east, west, southeast, southwest, northeast, northwest.
pub fn dmi_dir(raw: u8, dirs: u32) -> u32 {
    match (raw & 15, dirs) {
        (1, 4 | 8) => 1,
        (4, 4 | 8) => 2,
        (8, 4 | 8) => 3,
        (6, 8) => 4,
        (10, 8) => 5,
        (5, 8) => 6,
        (9, 8) => 7,
        // Icons with four show the side.
        (5 | 6, 4) => 2,
        (9 | 10, 4) => 3,
        _ => 0,
    }
}

/// Pick the icon state for a datum: exact name, else the first state.
pub fn pick_state<'a>(icon: &'a Icon, name: &str) -> Option<&'a byond_icons::State> {
    // As BYOND: a state that is not there falls back to the unnamed one, else nothing is drawn.
    icon.state(name).or_else(|| icon.state(""))
}

pub fn write_png(path: &str, pixels: &[u8], w: u32, h: u32) {
    if w == 0 || h == 0 {
        eprintln!("nothing to render");
        return;
    }
    let file = std::fs::File::create(path).expect("create png");
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().expect("png header");
    writer.write_image_data(pixels).expect("png data");
    writer.finish().expect("png finish");
}
