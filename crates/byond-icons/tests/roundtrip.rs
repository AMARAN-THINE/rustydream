//! Round-trip test: synthesize a multi-state .dmi-style PNG, parse it back.
use byond_icons::Icon;

#[test]
fn parses_synthetic_dmi() {
    let dir = std::env::temp_dir().join("byond-icons-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("test.dmi");

    // 3 frames of 16x16 -> sheet 48x16, red/green/blue.
    let (w, h) = (48u32, 16u32);
    let mut pixels = vec![0u8; (w * h * 4) as usize];
    for (i, color) in [[255, 0, 0], [0, 255, 0], [0, 0, 255]].into_iter().enumerate() {
        for y in 0..h {
            for x in 0..16 {
                let p = ((y * w + (x + i as u32 * 16)) as usize) * 4;
                pixels[p..p + 4].copy_from_slice(&[color[0], color[1], color[2], 255]);
            }
        }
    }
    let meta = "\
# BEGIN DMI
version = 4.0
\twidth = 16
\theight = 16
state = \"thing\"
\tdirs = 1
\tframes = 3
# END DMI";
    let file = std::fs::File::create(&path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    encoder.add_text_chunk("Description".into(), meta.into()).unwrap();
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();

    let icon = Icon::load(&path).unwrap();
    assert!(icon.has_metadata);
    assert_eq!((icon.width, icon.height), (16, 16));
    assert_eq!(icon.sheet_width, w);
    let s = icon.state("thing").expect("state");
    assert_eq!(s.total_frames(), 3);
    let f0 = icon.frame(s, 0, 0);
    let f2 = icon.frame(s, 0, 2);
    assert_eq!((f0.x, f0.y), (0, 0));
    assert_eq!((f2.x, f2.y), (32, 0));
    let crop = icon.crop(&f0);
    assert_eq!(&crop[0..4], &[255, 0, 0, 255]);
    let crop2 = icon.crop(&f2);
    assert_eq!(&crop2[0..4], &[0, 0, 255, 255]);
}

#[test]
fn metadata_less_png_is_single_state() {
    let dir = std::env::temp_dir().join("byond-icons-test");
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("plain.dmi");
    let (w, h) = (4u32, 4u32);
    let pixels = vec![128u8; (w * h * 4) as usize];
    let file = std::fs::File::create(&path).unwrap();
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer.write_image_data(&pixels).unwrap();
    writer.finish().unwrap();

    let icon = Icon::load(&path).unwrap();
    assert!(!icon.has_metadata);
    assert_eq!(icon.states.len(), 1);
    assert_eq!(icon.states[0].name, "");
    let f = icon.frame(&icon.states[0], 0, 0);
    assert_eq!((f.x, f.y, f.width, f.height), (0, 0, 4, 4));
}
