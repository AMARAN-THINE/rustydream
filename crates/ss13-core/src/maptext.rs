//! `maptext`: a little HTML on the map (speech, timers, numbers on buttons), painted at game
//! pixels. The styles are those of Goonstation's skin (`interface/skin.dmf`, the map's `style`).
//!
//! Font sizes in px come out as points, 4/3 as large: only then do the pixel fonts of the game
//! (`6px` Press Start 2P, `12px` VGA) fall on whole pixels.
use ab_glyph_rasterizer::{point, Point, Rasterizer};
use std::path::PathBuf;
use std::sync::OnceLock;

/// Unmultiplied RGBA.
pub struct Picture {
    pub w: u32,
    pub h: u32,
    pub rgba: Vec<u8>,
}

/// Longer texts are cut: a server could send megabytes.
const MAX_CHARS: usize = 4000;
const MAX_SIDE: i16 = 2048;

#[derive(Clone, Copy, PartialEq, Debug)]
enum Face {
    /// Windows' Small Fonts, or rather Wine's free copy; XFont where that is missing.
    Small,
    /// XFont 6x9
    X,
    Vga,
    Press,
    Sans,
}

#[derive(Clone, Copy, PartialEq, Debug)]
enum Align {
    Start,
    Middle,
    End,
}

#[derive(Clone, Copy, PartialEq, Debug)]
struct Style {
    face: Face,
    /// px of the style sheet
    size: f32,
    color: [u8; 4],
    outline: Option<[u8; 4]>,
    shadow: Option<[u8; 4]>,
    bold: bool,
    underline: bool,
    align: Align,
    vertical: Align,
}

const PLAIN: Style =
    Style { face: Face::Sans, size: 7.0, color: [255; 4], outline: None, shadow: None, bold: false, underline: false, align: Align::Start, vertical: Align::End };
const BLACK: [u8; 4] = [0, 0, 0, 255];

impl Style {
    fn class(&mut self, name: &str) {
        match name {
            "vga" => (self.face, self.size) = (Face::Vga, 12.0),
            "ps2p" => (self.face, self.size) = (Face::Press, 6.0),
            "pixel" => (self.face, self.size) = (Face::Small, 7.0),
            "xfont" => (self.face, self.size) = (Face::X, 6.0),
            "ol" => self.outline = Some(BLACK),
            "sh" => self.shadow = Some(BLACK),
            "l" => self.align = Align::Start,
            "c" => self.align = Align::Middle,
            "r" => self.align = Align::End,
            "vt" => self.vertical = Align::Start,
            "vm" => self.vertical = Align::Middle,
            "vb" => self.vertical = Align::End,
            _ => {}
        }
    }

    fn css(&mut self, name: &str, value: &str) {
        match name {
            "color" => self.color = color(value).unwrap_or(self.color),
            "font-size" => {
                let v = value.to_ascii_lowercase();
                let n = |unit: &str| v.strip_suffix(unit).and_then(|n| n.trim().parse::<f32>().ok());
                let size = n("px").or(n("pt")).or(n("%").map(|p| self.size * p / 100.0)).or(n("em").map(|e| self.size * e));
                self.size = size.filter(|s| (1.0..=100.0).contains(s)).unwrap_or(self.size);
            }
            "font-family" => self.face(value),
            "font-weight" => self.bold = value == "bold" || value.parse().is_ok_and(|w: u32| w >= 600),
            "text-decoration" => self.underline = value.contains("underline"),
            "text-align" | "vertical-align" => {
                let a = match value {
                    "left" | "top" => Align::Start,
                    "center" | "middle" => Align::Middle,
                    "right" | "bottom" => Align::End,
                    _ => return,
                };
                *(if name == "text-align" { &mut self.align } else { &mut self.vertical }) = a;
            }
            "-dm-text-outline" => self.outline = shade(value),
            "text-shadow" => self.shadow = shade(value),
            _ => {}
        }
    }

    fn face(&mut self, names: &str) {
        let n = names.to_ascii_lowercase();
        self.face = if n.contains("small fonts") {
            Face::Small
        } else if n.contains("xfont") {
            Face::X
        } else if n.contains("vga") {
            Face::Vga
        } else if n.contains("press start") {
            Face::Press
        } else {
            Face::Sans
        };
    }
}

/// The colour in `1px black` or `1px 1px 0 #000`; `none` or 0 wide: nothing.
fn shade(v: &str) -> Option<[u8; 4]> {
    if v == "none" || v.starts_with('0') {
        return None;
    }
    Some(v.split_whitespace().rev().find_map(color).unwrap_or(BLACK))
}

/// `#rgb`, `#rgba`, `#rrggbb`, `#rrggbbaa`, `rgb(r, g, b)` or a name of BYOND's table.
fn color(v: &str) -> Option<[u8; 4]> {
    let v = v.trim().to_ascii_lowercase();
    if let Some(h) = v.strip_prefix('#') {
        let d: Vec<u8> = h.chars().map(|c| c.to_digit(16).map(|d| d as u8)).collect::<Option<_>>()?;
        let b: Vec<u8> = match d.len() {
            3 | 4 => d.iter().map(|d| d * 17).collect(),
            6 | 8 => d.chunks(2).map(|p| p[0] * 16 + p[1]).collect(),
            _ => return None,
        };
        return Some([b[0], b[1], b[2], b.get(3).copied().unwrap_or(255)]);
    }
    if let Some(l) = v.strip_prefix("rgb(").and_then(|r| r.strip_suffix(')')) {
        let n: Vec<u8> = l.split(',').map(|n| n.trim().parse().ok()).collect::<Option<_>>()?;
        return (n.len() == 3).then(|| [n[0], n[1], n[2], 255]);
    }
    let rgb: u32 = match v.as_str() {
        "black" => 0,
        "silver" => 0xc0c0c0,
        "gray" | "grey" => 0x808080,
        "white" => 0xffffff,
        "maroon" => 0x800000,
        "red" => 0xff0000,
        "purple" => 0x800080,
        "fuchsia" | "magenta" => 0xff00ff,
        "green" => 0x00c000,
        "lime" => 0x00ff00,
        "olive" | "gold" => 0x808000,
        "yellow" => 0xffff00,
        "navy" => 0x000080,
        "blue" => 0x0000ff,
        "teal" => 0x008080,
        "aqua" | "cyan" => 0x00ffff,
        "orange" => 0xffa500,
        _ => return None,
    };
    Some([(rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8, 255])
}

/// The text as characters with their style; `\n` is a line break.
fn read(html: &str) -> Vec<(char, Style)> {
    let mut out: Vec<(char, Style)> = vec![];
    let mut open: Vec<(String, Style)> = vec![];
    let mut style = PLAIN;
    let mut rest = html;
    while let Some(c) = rest.chars().next() {
        if out.len() >= MAX_CHARS {
            break;
        }
        if c == '<' {
            if let Some(end) = tag_end(rest) {
                let tag = rest[1..end].trim();
                rest = &rest[end + 1..];
                if let Some(name) = tag.strip_prefix('/') {
                    // Closes what was opened inside it as well; one that was never opened: nothing.
                    if let Some(i) = open.iter().rposition(|(n, _)| n.eq_ignore_ascii_case(name.trim())) {
                        style = open[i].1;
                        open.truncate(i);
                        if matches!(name.trim().to_ascii_lowercase().as_str(), "div" | "p") {
                            out.push(('\n', style));
                        }
                    }
                    continue;
                }
                let name = tag.split(|c: char| c.is_whitespace() || c == '/').next().unwrap_or("").to_ascii_lowercase();
                if name == "br" {
                    out.push(('\n', style));
                    continue;
                }
                if open.len() < 64 {
                    open.push((name.clone(), style));
                }
                match name.as_str() {
                    "b" | "strong" => style.bold = true,
                    "u" => style.underline = true,
                    "a" => style.underline = true,
                    "center" => style.align = Align::Middle,
                    _ => {}
                }
                for (key, value) in attributes(&tag[name.len()..]) {
                    match key.as_str() {
                        "class" => value.split_whitespace().for_each(|c| style.class(&c.to_ascii_lowercase())),
                        "style" => value.split(';').filter_map(|p| p.split_once(':')).for_each(|(k, v)| style.css(&k.trim().to_ascii_lowercase(), v.trim())),
                        "color" => style.css("color", &value),
                        "face" => style.face(&value),
                        "align" => style.css("text-align", &value),
                        _ => {}
                    }
                }
                continue;
            }
        }
        if c == '&' {
            if let Some((c, len)) = entity(rest) {
                out.push((c, style));
                rest = &rest[len..];
                continue;
            }
        }
        rest = &rest[c.len_utf8()..];
        match c {
            '\n' => out.push(('\n', style)),
            '\t' => out.push((' ', style)),
            c if c.is_control() => {}
            c => out.push((c, style)),
        }
    }
    out
}

/// The text for a label of GTK: colours, bold and underlined; nothing else of its style.
pub fn markup(html: &str) -> String {
    let mut out = String::new();
    for run in read(html).chunk_by(|a, b| a.1 == b.1) {
        let s = run[0].1;
        let text = run.iter().map(|c| c.0).collect::<String>().replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;").replace('"', "&quot;");
        let mut span = String::new();
        if s.color != PLAIN.color {
            // Meant for white paper: dark ones are made lighter for our dark one.
            let [r, g, b] = [s.color[0], s.color[1], s.color[2]].map(f32::from);
            let light = 0.3 * r + 0.59 * g + 0.11 * b;
            let mix = ((110.0 - light) / (255.0 - light)).max(0.0);
            let [r, g, b] = [r, g, b].map(|c| (c + (255.0 - c) * mix) as u8);
            span += &format!(" color=\"#{r:02x}{g:02x}{b:02x}\"");
        }
        if s.bold {
            span += " weight=\"bold\"";
        }
        if s.underline {
            span += " underline=\"single\"";
        }
        out += &if span.is_empty() { text } else { format!("<span{span}>{text}</span>") };
    }
    out
}

/// Where the tag at the start of `s` ends; a `>` in quotes does not count. `None`: just a `<`.
fn tag_end(s: &str) -> Option<usize> {
    let next = s[1..].chars().next()?;
    if !next.is_ascii_alphabetic() && next != '/' && next != '!' {
        return None;
    }
    let mut quote = None;
    for (i, c) in s.char_indices().skip(1) {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, '"' | '\'') => quote = Some(c),
            (None, '>') => return Some(i),
            _ => {}
        }
    }
    None
}

/// `a=b c='d e'`
fn attributes(mut s: &str) -> Vec<(String, String)> {
    let mut out = vec![];
    while let Some((key, rest)) = s.split_once('=') {
        let key = key.split_whitespace().last().unwrap_or("").to_ascii_lowercase();
        let rest = rest.trim_start();
        let quoted = rest.chars().next().filter(|c| matches!(c, '"' | '\''));
        let (value, after) = match quoted {
            Some(q) => rest[1..].split_once(q).unwrap_or((&rest[1..], "")),
            None => rest.split_once(char::is_whitespace).unwrap_or((rest, "")),
        };
        out.push((key, value.to_string()));
        s = after;
    }
    out
}

/// The character an entity stands for, and the entity's length.
fn entity(s: &str) -> Option<(char, usize)> {
    let end = s.bytes().take(12).position(|b| b == b';')?;
    let name = &s[1..end];
    let c = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => '\u{a0}',
        _ => {
            let n = name.strip_prefix('#')?;
            let code = n.strip_prefix(['x', 'X']).map_or_else(|| n.parse().ok(), |h| u32::from_str_radix(h, 16).ok())?;
            char::from_u32(code).filter(|c| !c.is_control())?
        }
    };
    Some((c, end + 1))
}

type Font = ttf_parser::Face<'static>;

/// A bitmap font of old Windows: the first font of a `.fon` file, format 3.0.
struct Bitmap {
    data: Vec<u8>,
    /// Where the font begins in `data`.
    at: usize,
    ascent: u32,
    height: u32,
    /// Empty rows on top (internal leading).
    leading: u32,
    points: f32,
}

impl Bitmap {
    fn read(data: Vec<u8>) -> Option<Bitmap> {
        let u16at = |i: usize| Some(u16::from_le_bytes(data.get(i..i + 2)?.try_into().ok()?) as usize);
        let ne = u16at(0x3c)?;
        (data.get(ne..ne + 2)? == b"NE").then_some(())?;
        let table = ne + u16at(ne + 0x24)?;
        let shift = u16at(table)?;
        let mut p = table + 2;
        // Resource types, each with its count of entries; 8008 is a font.
        let at = loop {
            match (u16at(p)?, u16at(p + 2)?) {
                (0, _) => return None,
                (0x8008, _) => break u16at(p + 8)?.checked_shl(shift as u32)?,
                (_, n) => p += 8 + 12 * n,
            }
        };
        let v = |o: usize| u16at(at + o).map(|v| v as u32);
        let (version, points, ascent, leading, height) = (v(0)?, v(68)?, v(74)?, v(76)?, v(88)?);
        if version != 0x300 || points == 0 || !(1..=64).contains(&height) || leading >= height {
            return None;
        }
        Some(Bitmap { at, ascent, height, leading, points: points as f32, data })
    }

    /// Width and where its bits are.
    fn letter(&self, c: char) -> Option<(u32, usize)> {
        let (first, last) = (*self.data.get(self.at + 95)?, *self.data.get(self.at + 96)?);
        let c = u8::try_from(c).ok().filter(|c| (first..=last).contains(c))?;
        let e = self.data.get(self.at + 148 + 6 * (c - first) as usize..)?.first_chunk::<6>()?;
        let offset = u32::from_le_bytes([e[2], e[3], e[4], e[5]]) as usize;
        Some((u16::from_le_bytes([e[0], e[1]]) as u32, self.at.checked_add(offset)?))
    }

    /// One bit per pixel, in columns of a byte, each from top to bottom.
    fn pixels(&self, c: char, mut ink: impl FnMut(i32, i32)) {
        let Some((w, bits)) = self.letter(c) else { return };
        for (x, y) in (0..w.min(64)).flat_map(|x| (0..self.height).map(move |y| (x, y))) {
            let byte = self.data.get(bits + (x / 8 * self.height + y) as usize).copied().unwrap_or(0);
            if byte & 0x80 >> (x % 8) != 0 {
                ink(x as i32, y as i32 - self.ascent as i32);
            }
        }
    }
}

struct Fonts {
    small: Option<Bitmap>,
    game: [Option<Font>; 3],
    sans: Option<Font>,
}

/// The game's fonts come with it (`interface/fonts`): `SS13_FONTS` names the folder.
fn fonts() -> &'static Fonts {
    static FONTS: OnceLock<Fonts> = OnceLock::new();
    FONTS.get_or_init(|| {
        let load = |p: PathBuf| std::fs::read(p).ok().and_then(|b| Font::parse(b.leak(), 0).ok()); // four at most, kept to the end
        let dirs: Vec<PathBuf> = std::env::var_os("SS13_FONTS").map(PathBuf::from).into_iter().chain([PathBuf::from("goonstation/interface/fonts"), PathBuf::from("../goonstation/interface/fonts")]).collect();
        let game = ["xfont.ttf", "ibmvga9.ttf", "pressstart2p.ttf"].map(|f| dirs.iter().find_map(|d| load(d.join(f))));
        let sans = ["TTF/DejaVuSans.ttf", "dejavu/DejaVuSans.ttf", "truetype/dejavu/DejaVuSans.ttf", "liberation/LiberationSans-Regular.ttf", "truetype/liberation/LiberationSans-Regular.ttf"];
        let small = dirs.iter().cloned().chain([PathBuf::from("/usr/share/wine/fonts")]).find_map(|d| Bitmap::read(std::fs::read(d.join("smalle.fon")).ok()?));
        let fonts = Fonts { small, game, sans: sans.iter().find_map(|f| load(PathBuf::from("/usr/share/fonts").join(f))) };
        if fonts.game.iter().any(Option::is_none) {
            eprintln!("maptext: fonts of the game not found, set SS13_FONTS to its interface/fonts");
        }
        fonts
    })
}

impl Fonts {
    fn get(&self, f: Face) -> Option<&Font> {
        let any = || self.sans.as_ref().or(self.game.iter().flatten().next());
        match f {
            Face::Small | Face::X => self.game[0].as_ref(),
            Face::Vga => self.game[1].as_ref(),
            Face::Press => self.game[2].as_ref(),
            Face::Sans => None,
        }
        .or_else(any)
    }
}

#[derive(Clone, Copy)]
enum Letter<'a> {
    /// `scale` is pixels per font unit.
    Outline { font: &'a Font, glyph: ttf_parser::GlyphId, scale: f32 },
    /// Each pixel becomes `scale` x `scale`.
    Bits { font: &'a Bitmap, c: char, scale: i32 },
}

struct Placed<'a> {
    letter: Letter<'a>,
    width: f32,
    style: Style,
    space: bool,
}

/// Feeds a glyph to the rasterizer, whose y grows downward; `left` and `top` in pixels.
struct Pen {
    r: Rasterizer,
    scale: f32,
    left: f32,
    top: f32,
    start: Point,
    at: Point,
}

impl Pen {
    fn to(&self, x: f32, y: f32) -> Point {
        point(x * self.scale - self.left, self.top - y * self.scale)
    }
}

impl ttf_parser::OutlineBuilder for Pen {
    fn move_to(&mut self, x: f32, y: f32) {
        self.at = self.to(x, y);
        self.start = self.at;
    }
    fn line_to(&mut self, x: f32, y: f32) {
        let p = self.to(x, y);
        self.r.draw_line(self.at, p);
        self.at = p;
    }
    fn quad_to(&mut self, x1: f32, y1: f32, x: f32, y: f32) {
        let p = self.to(x, y);
        self.r.draw_quad(self.at, self.to(x1, y1), p);
        self.at = p;
    }
    fn curve_to(&mut self, x1: f32, y1: f32, x2: f32, y2: f32, x: f32, y: f32) {
        let p = self.to(x, y);
        self.r.draw_cubic(self.at, self.to(x1, y1), self.to(x2, y2), p);
        self.at = p;
    }
    fn close(&mut self) {
        self.r.draw_line(self.at, self.start);
        self.at = self.start;
    }
}

impl<'a> Letter<'a> {
    fn new(fonts: &'a Fonts, c: char, style: &Style) -> Option<(Letter<'a>, f32)> {
        if let (Face::Small, Some(font)) = (style.face, &fonts.small) {
            if let Some((w, _)) = font.letter(c) {
                let scale = (style.size / font.points).round().max(1.0) as i32;
                return Some((Letter::Bits { font, c, scale }, (w as i32 * scale) as f32));
            }
        }
        let font = fonts.get(style.face)?;
        let scale = style.size * 4.0 / 3.0 / font.units_per_em() as f32;
        let glyph = font.glyph_index(c).unwrap_or_default();
        Some((Letter::Outline { font, glyph, scale }, font.glyph_hor_advance(glyph).unwrap_or(0) as f32 * scale))
    }

    fn ascent(&self) -> f32 {
        match *self {
            Letter::Outline { font, scale, .. } => font.ascender() as f32 * scale,
            Letter::Bits { font, scale, .. } => (font.ascent as i32 - font.leading as i32) as f32 * scale as f32,
        }
    }

    fn height(&self) -> f32 {
        match *self {
            Letter::Outline { font, scale, .. } => font.height() as f32 * scale,
            Letter::Bits { font, scale, .. } => (font.height - font.leading) as f32 * scale as f32,
        }
    }

    /// Calls `ink` for every pixel, relative to the origin on the base line.
    fn pixels(&self, mut ink: impl FnMut(i32, i32)) {
        let (font, glyph, scale) = match *self {
            Letter::Outline { font, glyph, scale } => (font, glyph, scale),
            Letter::Bits { font, c, scale } => {
                return font.pixels(c, |x, y| (0..scale * scale).for_each(|i| ink(x * scale + i % scale, y * scale + i / scale)));
            }
        };
        let Some(b) = font.glyph_bounding_box(glyph) else { return };
        let (left, top) = ((b.x_min as f32 * scale).floor(), (b.y_max as f32 * scale).ceil());
        let size = |a: f32| (a as usize).clamp(1, 512) + 1;
        let (w, h) = (size((b.x_max as f32 * scale).ceil() - left), size(top - (b.y_min as f32 * scale).floor()));
        let mut pen = Pen { r: Rasterizer::new(w, h), scale, left, top, start: point(0.0, 0.0), at: point(0.0, 0.0) };
        font.outline_glyph(glyph, &mut pen);
        pen.r.for_each_pixel_2d(|x, y, cover| {
            if cover >= 0.5 {
                ink(left as i32 + x as i32, y as i32 - top as i32);
            }
        });
    }
}

/// Lines of at most `width`, broken at spaces; a longer word is cut where it must be.
fn lines<'a>(text: &[(char, Style)], width: f32, fonts: &'a Fonts) -> Vec<Vec<Placed<'a>>> {
    let mut lines: Vec<Vec<Placed>> = vec![vec![]];
    let mut x = 0.0;
    for &(c, style) in text {
        if c == '\n' {
            lines.push(vec![]);
            x = 0.0;
            continue;
        }
        let Some((letter, w)) = Letter::new(fonts, c, &style) else { continue };
        let line = lines.last_mut().unwrap();
        if x + w > width && !line.is_empty() && c != ' ' {
            let word = line.iter().rposition(|p| p.space).map_or(line.len(), |i| i + 1);
            let carried = if word == 0 { vec![] } else { line.split_off(word) };
            x = carried.iter().map(|p| p.width).sum();
            lines.push(carried);
        }
        lines.last_mut().unwrap().push(Placed { letter, width: w, style, space: c == ' ' });
        x += w;
    }
    for l in &mut lines {
        while l.last().is_some_and(|p| p.space) {
            l.pop();
        }
    }
    // A closing </div> or trailing break makes no line of its own.
    while lines.len() > 1 && lines.last().is_some_and(Vec::is_empty) {
        lines.pop();
    }
    lines
}

/// Paint `html` into a box of `w` x `h`; what does not fit is cut off.
pub fn paint(html: &str, w: i16, h: i16) -> Option<Picture> {
    if w <= 0 || h <= 0 {
        return None;
    }
    let (w, h) = (w.min(MAX_SIDE) as u32, h.min(MAX_SIDE) as u32);
    let text = read(html);
    let vertical = text.first()?.1.vertical;
    let lines = lines(&text, w as f32, fonts());
    let metrics: Vec<(f32, f32)> = lines
        .iter()
        .map(|l| {
            let of = |p: &Placed| (p.letter.ascent(), p.letter.height());
            l.iter().map(of).fold((0.0, 0.0), |a: (f32, f32), b| (a.0.max(b.0), a.1.max(b.1)))
        })
        .collect();
    // An empty line is as high as the first line with text.
    let usual = metrics.iter().find(|m| m.1 > 0.0).copied()?;
    let metrics: Vec<_> = metrics.into_iter().map(|m| if m.1 > 0.0 { m } else { usual }).collect();
    let total: f32 = metrics.iter().map(|m| m.1).sum();
    let mut y = match vertical {
        Align::Start => 0.0,
        Align::Middle => ((h as f32 - total) / 2.0).round(),
        Align::End => h as f32 - total,
    };
    // Shadows and outlines first, or they would cover the letters next to them.
    let mut under = vec![[0u8; 4]; (w * h) as usize];
    let mut over = under.clone();
    let dot = |to: &mut Vec<[u8; 4]>, x: i32, y: i32, c: [u8; 4]| {
        if x >= 0 && y >= 0 && x < w as i32 && y < h as i32 {
            to[(y as u32 * w + x as u32) as usize] = c;
        }
    };
    for (line, (ascent, height)) in lines.iter().zip(&metrics) {
        let width: f32 = line.iter().map(|p| p.width).sum();
        let mut x = match line.first().map_or(Align::Start, |p| p.style.align) {
            Align::Start => 0.0,
            Align::Middle => ((w as f32 - width) / 2.0).round(),
            Align::End => w as f32 - width,
        };
        let base = (y + ascent).round();
        for p in line {
            let mut ink = |px: i32, py: i32| {
                for step in 0..=p.style.bold as i32 {
                    dot(&mut over, px + step, py, p.style.color);
                    if let Some(c) = p.style.shadow {
                        dot(&mut under, px + step + 1, py + 1, c);
                    }
                    if let Some(c) = p.style.outline {
                        (-1..=1).for_each(|dy| (-1..=1).for_each(|dx| dot(&mut under, px + step + dx, py + dy, c)));
                    }
                }
            };
            p.letter.pixels(|gx, gy| ink(x.round() as i32 + gx, base as i32 + gy));
            if p.style.underline {
                (x.round() as i32..(x + p.width).round() as i32).for_each(|px| ink(px, base as i32 + 1));
            }
            x += p.width;
        }
        y += height;
    }
    let rgba = over.iter().zip(&under).flat_map(|(o, u)| if o[3] > 0 { *o } else { *u }).collect();
    Some(Picture { w, h, rgba })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn plain(html: &str) -> String {
        read(html).iter().map(|c| c.0).collect()
    }

    /// As sent by Goonstation when somebody speaks, 2026-12-30.
    const SPEECH: &str = "<span class='pixel c ol' style=\"color: #cdc4f5; \">hello again</span>";

    #[test]
    fn markup_for_labels() {
        assert_eq!(markup("<span style='color: green;'>179</span>"), "<span color=\"#00c000\">179</span>");
        assert_eq!(markup("a &lt;b&gt; <b>c & d</b>"), "a &lt;b&gt; <span weight=\"bold\">c &amp; d</span>");
        // Too dark for a dark panel.
        assert_eq!(markup("<font color=#000000>x</font>"), "<span color=\"#6e6e6e\">x</span>");
    }

    #[test]
    fn styles_of_speech() {
        let t = read(SPEECH);
        assert_eq!(t.iter().map(|c| c.0).collect::<String>(), "hello again");
        let s = t[0].1;
        assert_eq!((s.face, s.color, s.align, s.outline, s.vertical), (Face::Small, [0xcd, 0xc4, 0xf5, 255], Align::Middle, Some(BLACK), Align::End));
    }

    #[test]
    fn html_of_the_server_and_of_players() {
        assert_eq!(plain("a &lt;b&gt; &amp;amp; &#39;c&#39; &bogus; 1 < 2 <3"), "a <b> &amp; 'c' &bogus; 1 < 2 <3");
        assert_eq!(plain("<b>x<i>y</b>z</nope><br>w<img src='a>b'>v"), "xyz\nwv");
        let t = read("a<font color=red>b<span style='color:#0f08;font-size:16px'>c</span>d</font>e");
        assert_eq!(t.iter().map(|c| c.1.color).collect::<Vec<_>>(), [[255; 4], [255, 0, 0, 255], [0, 255, 0, 0x88], [255, 0, 0, 255], [255; 4]]);
        assert_eq!((t[2].1.size, t[3].1.size), (16.0, 7.0));
        for odd in ["", "<", "<a", "<a href='", "&", "&#;", "&#xffffffff;", "<span class=>x", "é<", "<é>"] {
            read(odd);
        }
        assert_eq!(read(&"x".repeat(1_000_000)).len(), MAX_CHARS);
    }

    #[test]
    fn colors() {
        assert_eq!([color("#fff"), color("RED"), color("rgb(1, 2,3)"), color("#12345"), color("#é1")], [Some([255; 4]), Some([255, 0, 0, 255]), Some([1, 2, 3, 255]), None, None]);
        assert_eq!((shade("1px black"), shade("1px 1px 0 #f00"), shade("none"), shade("0 0 0 black")), (Some(BLACK), Some([255, 0, 0, 255]), None, None));
    }

    /// Needs the game's fonts, which are next to the client in the project folder.
    #[test]
    fn paints_speech() {
        std::env::set_var("SS13_FONTS", concat!(env!("CARGO_MANIFEST_DIR"), "/../../../goonstation/interface/fonts"));
        let p = paint(SPEECH, 160, 48).unwrap();
        let rows: Vec<u32> = (0..48).filter(|y| (0..160).any(|x| p.rgba[(y * 160 + x) * 4 + 3] > 0)).map(|y| y as u32).collect();
        let cols: Vec<u32> = (0..160).filter(|x| (0..48).any(|y| p.rgba[(y * 160 + x) * 4 + 3] > 0)).map(|x| x as u32).collect();
        // One line at the bottom, in the middle.
        assert!(rows[0] >= 34 && rows.len() <= 14, "{rows:?}");
        let (l, r) = (cols[0], 159 - cols[cols.len() - 1]);
        assert!(l.abs_diff(r) <= 3 && (45..=62).contains(&l), "{l} {r}");
        // Too long for one line: broken at a space, two lines.
        let long = paint(&SPEECH.replace("hello again", "the quick brown fox jumps over the dog again"), 160, 48).unwrap();
        let first = (0..48).find(|y| (0..160).any(|x| long.rgba[(y * 160 + x) * 4 + 3] > 0)).unwrap();
        assert!((22..34).contains(&first), "{first}");
        assert!(paint("", 10, 10).is_none() && paint("x", 0, 5).is_none() && paint("x", -5, 5).is_none());
        paint(&"W".repeat(500), 1, 1);
    }

    #[test]
    fn damaged_bitmap_fonts() {
        let Ok(f) = std::fs::read("/usr/share/wine/fonts/smalle.fon") else { return };
        let whole = Bitmap::read(f.clone()).unwrap();
        assert_eq!((whole.height, whole.ascent, whole.points, whole.letter('H').unwrap().0), (11, 9, 7.0, 7));
        for n in (0..f.len()).step_by(7) {
            if let Some(b) = Bitmap::read(f[..n].to_vec()) {
                (' '..='\u{17f}').for_each(|c| b.pixels(c, |_, _| {}));
            }
        }
    }
}
