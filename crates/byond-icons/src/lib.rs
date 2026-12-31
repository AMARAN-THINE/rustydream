//! Parser for BYOND `.dmi` (DMIcon) files.
//!
//! A `.dmi` is a PNG whose metadata lives in a `tEXt`/`zTXt` chunk (keyword
//! `Description`, or `comments` in older exports) holding a block between
//! `# BEGIN DMI` / `# END DMI` markers:
//!
//! ```text
//! version = 4.0
//!     width = 32
//!     height = 32
//! state = "door0"
//!     dirs = 4
//!     frames = 3
//!     delay = 1,1,2
//!     loop = 1
//! ```
//!
//! Frames are packed left-to-right, wrapping at the sheet width, so a frame's
//! position is derived from its index, the per-frame size, and sheet width.

pub mod recipe;

use std::fs::File;
use std::path::Path;

use png::{Decoder, Transformations};

/// One icon state (e.g. `doorc0`), possibly with directional variants.
#[derive(Debug, Clone)]
pub struct State {
    pub name: String,
    /// Sheet index of this state's first frame: states are stored one after
    /// another, so this is the frame count of all earlier states.
    pub first: u32,
    /// Number of directional variants (1, 4 or 8).
    pub dirs: u32,
    /// Animation frames per direction.
    pub frames: u32,
    /// Per-frame delay in deciseconds, if specified.
    pub delay: Vec<f32>,
    /// How often it plays, then it stays on the last frame; 0 is for ever.
    pub loops: u32,
    /// Back and forth.
    pub rewind: bool,
    /// The variant for things that move.
    pub movement: bool,
}

impl State {
    /// Total frames across all directions: `dirs * frames`.
    pub fn total_frames(&self) -> u32 {
        self.dirs.max(1) * self.frames.max(1)
    }

    /// Sheet index of the frame for direction `dir`, animation frame `frame`.
    pub fn frame_index(&self, dir: u32, frame: u32) -> u32 {
        let dirs = self.dirs.max(1);
        let frames = self.frames.max(1);
        // All directions of the first frame, then all of the second.
        self.first + frame.min(frames - 1) * dirs + dir.min(dirs - 1)
    }

    /// Tenths of a second it plays, all its rounds; one round if it goes on for ever.
    pub fn length(&self) -> f32 {
        let delay = |f: u32| self.delay.get(f as usize).copied().unwrap_or(1.0).max(0.1);
        let there: f32 = (0..self.frames.max(1)).map(delay).sum();
        let back: f32 = if self.rewind { (1..self.frames.max(1) - 1).map(delay).sum() } else { 0.0 };
        (there + back) * self.loops.max(1) as f32
    }

    /// The frame `t` tenths of a second after the start, and how long it stays; `None` for good.
    pub fn frame_at(&self, t: f32) -> (u32, Option<f32>) {
        let n = self.frames.max(1);
        if n == 1 {
            return (0, None);
        }
        let delay = |f: u32| self.delay.get(f as usize).copied().unwrap_or(1.0).max(0.1);
        let order: Vec<u32> = if self.rewind { (0..n).chain((1..n - 1).rev()).collect() } else { (0..n).collect() };
        let round: f32 = order.iter().map(|&f| delay(f)).sum();
        if self.loops > 0 && t >= round * self.loops as f32 {
            return (*order.last().unwrap_or(&0), None);
        }
        let mut left = t.max(0.0) % round;
        for &f in &order {
            if left < delay(f) {
                return (f, Some(delay(f) - left));
            }
            left -= delay(f);
        }
        (order[0], Some(delay(order[0])))
    }
}

/// Position and size of one frame inside the master sheet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Frame {
    pub x: u32,
    pub y: u32,
    pub width: u32,
    pub height: u32,
}

/// A loaded `.dmi` icon.
#[derive(Debug)]
pub struct Icon {
    /// Default frame width from metadata (== sheet width if no metadata).
    pub width: u32,
    /// Default frame height from metadata (== sheet height if no metadata).
    pub height: u32,
    pub sheet_width: u32,
    pub sheet_height: u32,
    /// Whether the file carried `# BEGIN DMI` metadata.
    pub has_metadata: bool,
    pub states: Vec<State>,
    image: Vec<u8>, // RGBA8
    /// Which states have a name: the first that is for standing things, and the first for moving ones.
    names: std::sync::OnceLock<rustc_hash::FxHashMap<String, [Option<usize>; 2]>>,
}

impl Icon {
    /// Load and decode a `.dmi` file.
    pub fn load(path: impl AsRef<Path>) -> Result<Icon, Box<dyn std::error::Error>> {
        Icon::read(std::io::BufReader::new(File::open(path)?))
    }

    /// Decode a `.dmi` or `.png`, e.g. from `std::io::Cursor::new(bytes)`.
    pub fn read(from: impl std::io::BufRead + std::io::Seek) -> Result<Icon, Box<dyn std::error::Error>> {
        let mut decoder = Decoder::new(from);
        decoder.set_transformations(Transformations::EXPAND | Transformations::ALPHA);
        let mut reader = decoder.read_info()?;
        let mut image = vec![0u8; reader.output_buffer_size()];
        reader.next_frame(&mut image)?;
        // Greyscale files stay greyscale through EXPAND.
        if reader.output_color_type().0 == png::ColorType::GrayscaleAlpha {
            image = image.chunks_exact(2).flat_map(|p| [p[0], p[0], p[0], p[1]]).collect();
        }

        let info = reader.info();
        let sheet_width = info.width;
        let sheet_height = info.height;

        let meta = find_metadata(info);

        let has_metadata = meta.is_some();
        let (width, height, mut states) = match meta {
            Some(text) => {
                let (w, h, s) = parse_metadata(&text);
                (w, h, s)
            }
            None => (sheet_width, sheet_height, Vec::new()),
        };

        if states.is_empty() {
            // Single-image icon (no state metadata): one anonymous state
            // covering the whole sheet.
            states.push(State {
                name: String::new(),
                first: 0,
                dirs: 1,
                frames: 1,
                delay: Vec::new(),
                loops: 0,
                rewind: false,
                movement: false,
            });
        }

        Ok(Icon {
            width,
            height,
            sheet_width,
            sheet_height,
            has_metadata,
            states,
            image,
            names: Default::default(),
        })
    }

    /// Look up a state by name.
    pub fn state(&self, name: &str) -> Option<&State> {
        let [still, moving] = self.named(name);
        self.states.get(still.or(moving)?)
    }

    /// The one of that name for things on the move.
    pub fn moving_state(&self, name: &str) -> Option<&State> {
        self.states.get(self.named(name)[1]?)
    }

    fn named(&self, name: &str) -> [Option<usize>; 2] {
        let names = self.names.get_or_init(|| {
            let mut all = rustc_hash::FxHashMap::<String, [Option<usize>; 2]>::default();
            for (i, s) in self.states.iter().enumerate() {
                all.entry(s.name.clone()).or_default()[s.movement as usize].get_or_insert(i);
            }
            all
        });
        names.get(name).copied().unwrap_or_default()
    }

    /// Location of a frame in the sheet.
    pub fn frame(&self, state: &State, dir: u32, frame: u32) -> Frame {
        let idx = state.frame_index(dir, frame);
        let fw = self.width.max(1);
        let fh = self.height.max(1);
        let per_row = (self.sheet_width / fw).max(1);
        Frame {
            x: (idx % per_row) * fw,
            y: (idx / per_row) * fh,
            width: fw.min(self.sheet_width.saturating_sub((idx % per_row) * fw)),
            height: fh.min(self.sheet_height.saturating_sub((idx / per_row) * fh)),
        }
    }

    /// Raw RGBA8 pixels of the whole sheet.
    pub fn pixels(&self) -> &[u8] {
        &self.image
    }

    /// Crop one frame out of the sheet as RGBA8.
    pub fn crop(&self, f: &Frame) -> Vec<u8> {
        let mut out = vec![0u8; (f.width * f.height * 4) as usize];
        for row in 0..f.height {
            let src = ((f.y + row) * self.sheet_width + f.x) as usize * 4;
            let dst = (row * f.width) as usize * 4;
            let len = (f.width * 4) as usize;
            if src + len <= self.image.len() && dst + len <= out.len() {
                out[dst..dst + len].copy_from_slice(&self.image[src..src + len]);
            }
        }
        out
    }
}

/// Extract the DMI metadata block from PNG text chunks, if present.
fn find_metadata(info: &png::Info) -> Option<String> {
    let is_meta = |kw: &str, text: &str| {
        kw == "Description" || kw == "comments" || text.contains("# BEGIN DMI")
    };
    for chunk in &info.uncompressed_latin1_text {
        if is_meta(&chunk.keyword, &chunk.text) {
            return Some(chunk.text.clone());
        }
    }
    for chunk in &info.compressed_latin1_text {
        if chunk.keyword == "Description" || chunk.keyword == "comments" {
            if let Ok(text) = chunk.get_text() {
                return Some(text);
            }
        }
    }
    None
}

/// Parse the `# BEGIN DMI` metadata block.
fn parse_metadata(text: &str) -> (u32, u32, Vec<State>) {
    let mut width = 32;
    let mut height = 32;
    let mut states: Vec<State> = Vec::new();

    for line in text.lines() {
        let line = line.trim();
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        let Some((key, value)) = line.split_once('=') else {
            continue;
        };
        let key = key.trim();
        let value = value.trim();
        match key {
            "width" => width = value.parse().unwrap_or(32),
            "height" => height = value.parse().unwrap_or(32),
            "state" => states.push(State {
                name: value.trim_matches('"').to_string(),
                first: 0,
                dirs: 1,
                frames: 1,
                delay: Vec::new(),
                loops: 0,
                rewind: false,
                movement: false,
            }),
            "dirs" => {
                if let Some(s) = states.last_mut() {
                    s.dirs = value.parse().unwrap_or(1);
                }
            }
            "frames" => {
                if let Some(s) = states.last_mut() {
                    s.frames = value.parse().unwrap_or(1);
                }
            }
            "delay" => {
                if let Some(s) = states.last_mut() {
                    s.delay = value
                        .split(',')
                        .filter_map(|p| p.trim().parse().ok())
                        .collect();
                }
            }
            "loop" => {
                if let Some(s) = states.last_mut() {
                    s.loops = value.parse().unwrap_or(0);
                }
            }
            "rewind" | "movement" => {
                if let Some(s) = states.last_mut() {
                    *(if key == "rewind" { &mut s.rewind } else { &mut s.movement }) = value == "1";
                }
            }
            _ => {}
        }
    }
    let mut first = 0u32;
    for s in &mut states {
        s.first = first;
        first = first.saturating_add(s.dirs.max(1).saturating_mul(s.frames.max(1)));
    }
    (width, height, states)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_metadata_block() {
        let text = "\
# BEGIN DMI
version = 4.0
\twidth = 32
\theight = 48
state = \"doorc0\"
\tdirs = 4
\tframes = 6
\tdelay = 2,2,2,2,2,2
\tloop = 1
state = \"door0\"
\tframes = 1
# END DMI";
        let (w, h, states) = parse_metadata(text);
        assert_eq!((w, h), (32, 48));
        assert_eq!(states.len(), 2);
        assert_eq!(states[0].name, "doorc0");
        assert_eq!(states[0].dirs, 4);
        assert_eq!(states[0].frames, 6);
        assert_eq!(states[0].delay, vec![2.0; 6]);
        assert_eq!(states[0].loops, 1);
        assert_eq!(states[1].name, "door0");
        assert_eq!(states[1].frames, 1);
        assert_eq!(states[1].loops, 0);
    }

    #[test]
    fn later_states_start_after_earlier_ones() {
        // Before 2026-12-30 every state was drawn from the start of the sheet.
        let (_, _, s) = parse_metadata("state = \"a\"\ndirs = 4\nframes = 3\nstate = \"b\"\ndirs = 1\nframes = 2\nstate = \"c\"\n");
        assert_eq!(s.iter().map(|s| s.first).collect::<Vec<_>>(), [0, 12, 14]);
        assert_eq!(s[1].frame_index(0, 1), 13);
    }

    #[test]
    fn frame_layout_wraps_rows() {
        let icon = Icon {
            width: 32,
            height: 32,
            sheet_width: 96,
            sheet_height: 200,
            has_metadata: true,
            states: Vec::new(),
            image: Vec::new(),
            names: Default::default(),
        };
        let s = State {
            name: "x".into(),
            first: 0,
            dirs: 1,
            frames: 5,
            delay: vec![],
            loops: 0,
            rewind: false,
            movement: false,
        };
        // 3 per row: indices 0..4 -> (0,0)(32,0)(64,0)(0,32)(32,32)
        assert_eq!(icon.frame(&s, 0, 0), Frame { x: 0, y: 0, width: 32, height: 32 });
        assert_eq!(icon.frame(&s, 0, 2), Frame { x: 64, y: 0, width: 32, height: 32 });
        assert_eq!(icon.frame(&s, 0, 3), Frame { x: 0, y: 32, width: 32, height: 32 });
        assert_eq!(icon.frame(&s, 0, 4), Frame { x: 32, y: 32, width: 32, height: 32 });
    }

    #[test]
    fn frames_go_by() {
        let s = State { name: "m".into(), first: 0, dirs: 1, frames: 3, delay: vec![1.0, 0.5, 2.0], loops: 0, rewind: false, movement: false };
        let at = |s: &State, t: f32| s.frame_at(t).0;
        assert_eq!([0.0, 0.9, 1.1, 1.6, 3.4, 3.6].map(|t| at(&s, t)), [0, 0, 1, 2, 2, 0]);
        assert!((s.frame_at(1.6).1.unwrap() - 1.9).abs() < 0.01);
        let once = State { loops: 1, ..s.clone() };
        assert_eq!((once.frame_at(3.6), at(&once, 1.1)), ((2, None), 1));
        // 0 1 2 1, 0 1 2 1
        let r = State { rewind: true, ..s };
        assert_eq!([3.6, 4.1].map(|t| at(&r, t)), [1, 0]);
    }

    #[test]
    fn frame_index_orders_by_direction() {
        let s = State { name: "m".into(), first: 0, dirs: 4, frames: 3, delay: vec![], loops: 0, rewind: false, movement: false };
        assert_eq!(s.total_frames(), 12);
        assert_eq!(s.frame_index(0, 0), 0);
        assert_eq!(s.frame_index(1, 2), 9);
        assert_eq!(s.frame_index(3, 2), 11);
        // Out-of-range indices clamp.
        assert_eq!(s.frame_index(9, 9), 11);
    }
}
