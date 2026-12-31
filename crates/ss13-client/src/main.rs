//! SS13 Rust/GTK client — phase 1: DMI icon viewer / tile renderer skeleton.
//!
//! Usage:
//!   ss13-client [path.dmi]     open the interactive viewer
//!   ss13-client --dump <in.dmi> <out.png>
//!                              headless: copy the sheet, outlining each
//!                              state's first frame in red (layout check)
//!   ss13-client --map <in.dmm> <out.png> [--icons <goonstation-root>]
//!                              headless: render the first z-level of a map
//!   ss13-client --map <in.dmm> [--icons <root>]
//!                              interactive map viewer
//!   ss13-client --live PORT [--out file.png] [--secs N]
//!                              connect to DreamDaemon, fetch rsc per-file,
//!                              render world from 0x08 burst + 0x26 datums

use std::cell::RefCell;
use std::path::PathBuf;
use std::rc::Rc;

use std::collections::HashMap;
use gtk4::cairo::{self, ImageSurface};
use gtk4::prelude::*;
use byond_icons::{Frame, Icon};
use byond_map::Map;
use byond_dm::IconIndex;

const BG: (f64, f64, f64) = (0.11, 0.11, 0.13);
const CELL_PAD: f64 = 12.0;
const COLS: usize = 6;

#[derive(Debug)]
struct View {
    zoom: f64,
    offset_x: f64,
    offset_y: f64,
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();

    if args.first().map(|s| s == "--dump").unwrap_or(false) {
        let dmi = args.get(1).cloned().expect("--dump needs an input .dmi");
        let out = args.get(2).cloned().expect("--dump needs an output .png");
        dump(&dmi, &out).expect("dump failed");
        println!("wrote {out}");
        return;
    }

    if args.first().map(|s| s == "--render-all").unwrap_or(false) {
        let dir = args.get(1).cloned().expect("--render-all needs a maps directory");
        let out_dir = args.get(2).cloned().expect("--render-all needs an output directory");
        let mut icons_root = PathBuf::from("../goonstation");
        let mut it = args.iter().skip(3);
        while let Some(a) = it.next() {
            if a == "--icons" {
                if let Some(r) = it.next() {
                    icons_root = PathBuf::from(r);
                }
            }
        }
        render_all(&dir, &out_dir, icons_root.as_path());
        return;
    }

    if args.first().map(|s| s == "--map").unwrap_or(false) {
        let dmm = args.get(1).cloned().expect("--map needs a .dmm");
        let mut icons_root = PathBuf::from("../goonstation");
        let mut positional: Vec<String> = Vec::new();
        let mut it = args.iter().skip(2);
        while let Some(a) = it.next() {
            if a == "--icons" {
                if let Some(r) = it.next() {
                    icons_root = PathBuf::from(r);
                }
            } else {
                positional.push(a.clone());
            }
        }
        if let Some(out) = positional.first() {
            dump_map(&dmm, out, icons_root.as_path()).expect("map dump failed");
            println!("wrote {out}");
            return;
        }
        let dmm_pb = PathBuf::from(dmm);
        let icons_pb = icons_root;
        run_window(move |main_loop| build_map_ui(main_loop, &dmm_pb, icons_pb.as_path()));
        return;
    }

    if account::main(&args) || browser::main(&args) || play::main(&args) {
        return;
    }

    if args.first().is_some_and(|s| s == "--sound") {
        return sound::check(&args[1..]);
    }

    // --keep-files DIR FILE.rsc...: takes in all files of a game at once.
    if let Some(("--keep-files", [dir, games @ ..])) = args.split_first().map(|(a, b)| (a.as_str(), b)) {
        let s = byond_protocol::store::Store::open(dir).expect("folder");
        for g in games {
            println!("{g}: {} files", std::fs::read(g).map_or(0, |b| s.add_rsc(&b)));
        }
        return;
    }
    if args.first().map(|s| s == "--live").unwrap_or(false) {
        live_mode(&args);
        return;
    }

    let dmi = PathBuf::from(
        args.first()
            .cloned()
            .unwrap_or_else(|| "../goonstation/icons/Testing/newicons/obj/NEWdoors/NEWDoor1.dmi".into()),
    );

    let dmi2 = dmi.clone();
    run_window(move |main_loop| build_ui(main_loop, &dmi2));
}

/// Run a simple GTK main loop; the window is built by `f` and quits the loop
/// when closed.
fn run_window(f: impl FnOnce(&gtk4::glib::MainLoop)) {
    gtk4::init().expect("GTK init failed");
    let main_loop = gtk4::glib::MainLoop::new(None, false);
    f(&main_loop);
    main_loop.run();
}

/// Append text to the chat log and keep it scrolled to the bottom. A
/// trailing newline is added when missing so every append is one entry.
fn log_line(view: &gtk4::TextView, s: &str) {
    let buf = view.buffer();
    let mut end = buf.end_iter();
    buf.insert(&mut end, s);
    if !s.ends_with('\n') {
        let mut end2 = buf.end_iter();
        buf.insert(&mut end2, "\n");
    }
    let mut end3 = buf.end_iter();
    view.scroll_to_iter(&mut end3, 0.0, false, 0.0, 0.0);
}

/// Our name for the window manager, which can have rules for it. Without it every program like ours is "GTK Application".
/// (`GtkApplication` would set it, but only if there is a session bus.)
fn name_window(window: &gtk4::Window) {
    unsafe extern "C" {
        fn gdk_wayland_toplevel_set_application_id(toplevel: *mut std::ffi::c_void, id: *const std::ffi::c_char);
    }
    // Not sooner: it is lost on a window that the compositor does not know yet. The rules look when there is a picture.
    window.connect_map(|w| {
        let Some(s) = w.surface().filter(|s| s.type_().name() == "GdkWaylandToplevel") else { return };
        // SAFETY: it is such a surface, and GTK copies the name.
        unsafe { gdk_wayland_toplevel_set_application_id(s.as_ptr().cast(), c"ss13re.Client".as_ptr()) }
    });
}

/// Wire a window's close signal to quitting the loop.
fn quit_on_close(window: &gtk4::Window, main_loop: &gtk4::glib::MainLoop) {
    let l = main_loop.clone();
    window.connect_close_request(move |_| {
        l.quit();
        gtk4::glib::Propagation::Proceed
    });
}

fn dump(dmi_path: &str, out_path: &str) -> Result<(), Box<dyn std::error::Error>> {
    let icon = Icon::load(dmi_path)?;
    let (w, h) = (icon.sheet_width, icon.sheet_height);
    let mut pixels = icon.pixels().to_vec();
    for state in &icon.states {
        let f = icon.frame(state, 0, 0);
        outline(&mut pixels, w, &f);
    }
    let file = std::fs::File::create(out_path)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&pixels)?;
    writer.finish()?;
    Ok(())
}

fn outline(pixels: &mut [u8], sheet_w: u32, f: &Frame) {
    let set = |x: u32, y: u32, pixels: &mut [u8]| {
        let p = (y as usize * sheet_w as usize + x as usize) * 4;
        if p + 4 <= pixels.len() {
            pixels[p..p + 4].copy_from_slice(&[255, 40, 40, 255]);
        }
    };
    for x in f.x..f.x + f.width {
        set(x, f.y, pixels);
        set(x, f.y + f.height - 1, pixels);
    }
    for y in f.y..f.y + f.height {
        set(f.x, y, pixels);
        set(f.x + f.width - 1, y, pixels);
    }
}

fn build_ui(main_loop: &gtk4::glib::MainLoop, dmi: &PathBuf) {
    let icon = match Icon::load(dmi) {
        Ok(icon) => icon,
        Err(e) => {
            eprintln!("failed to load {}: {e}", dmi.display());
            std::process::exit(1);
        }
    };

    let window = gtk4::Window::builder()
        .title(format!("SS13 Rust client — {}", dmi.display()))
        .default_width(1024)
        .default_height(768)
        .build();
    quit_on_close(&window, main_loop);

    let area = gtk4::DrawingArea::new();

    let view = Rc::new(RefCell::new(View { zoom: 2.0, offset_x: 40.0, offset_y: 40.0 }));

    // Pre-build one cairo surface per state (frame 0), laid out on a grid.
    let (list, names) = {
        let mut list = Vec::new();
        let mut names = Vec::new();
        let mut max_w = 0f64;
        for (i, state) in icon.states.iter().enumerate() {
            let f = icon.frame(state, 0, 0);
            let crop = icon.crop(&f);
            let surf = rgba_surface(&crop, f.width, f.height);
            let cx = (i as f64 % COLS as f64) * (32.0 + CELL_PAD * 2.0);
            let cy = (i as f64 / COLS as f64) * (32.0 + CELL_PAD * 2.0);
            max_w = max_w.max(f.width as f64);
            list.push((surf, cx, cy));
            names.push(state.name.clone());
        }
        (list, names)
    };
    let surfaces: Rc<Vec<(ImageSurface, f64, f64)>> = Rc::new(list);
    let labels: Rc<Vec<String>> = Rc::new(names);
    let cell_size = Rc::new(32.0f64 + CELL_PAD * 2.0);

    {
        let view = view.clone();
        let surfaces = surfaces.clone();
        let labels = labels.clone();
        let cell_size = cell_size.clone();
        area.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(BG.0, BG.1, BG.2);
            cr.paint().unwrap();
            let v = view.borrow();
            let cell = *cell_size;
            cr.save().unwrap();
            cr.translate(v.offset_x, v.offset_y);
            cr.scale(v.zoom, v.zoom);
            for (surf, cx, cy) in surfaces.iter() {
                cr.set_source_surface(surf, *cx + CELL_PAD, *cy + CELL_PAD).unwrap();
                cr.paint().unwrap();
            }
            cr.restore().unwrap();
            // State name labels (screen space).
            cr.select_font_face("monospace", cairo::FontSlant::Normal, cairo::FontWeight::Normal);
            cr.set_font_size(11.0);
            cr.set_source_rgb(0.7, 0.7, 0.75);
            for (i, name) in labels.iter().enumerate() {
                let sx = v.offset_x + ((i as f64 % COLS as f64) * cell) * v.zoom;
                let sy = v.offset_y + ((i as f64 / COLS as f64) * cell + cell - 6.0) * v.zoom;
                cr.move_to(sx, sy);
                cr.show_text(name).unwrap();
            }
        });
    }

    {
        let view = view.clone();
        let area = area.clone();
        let controller = gtk4::EventControllerKey::new();
        controller.connect_key_pressed(move |_, key, _code, _mods| {
            let mut v = view.borrow_mut();
            let mut zoomed = false;
            match key {
                gtk4::gdk::Key::plus | gtk4::gdk::Key::KP_Add => {
                    v.zoom = (v.zoom * 1.25).min(16.0);
                    zoomed = true;
                }
                gtk4::gdk::Key::minus | gtk4::gdk::Key::KP_Subtract => {
                    v.zoom = (v.zoom / 1.25).max(0.1);
                    zoomed = true;
                }
                gtk4::gdk::Key::Left => v.offset_x += 32.0,
                gtk4::gdk::Key::Up => v.offset_y += 32.0,
                gtk4::gdk::Key::Right => v.offset_x -= 32.0,
                gtk4::gdk::Key::Down => v.offset_y -= 32.0,
                _ => {
                    drop(v);
                    return gtk4::glib::Propagation::Proceed;
                }
            }
            drop(v);
            if zoomed {
                area.queue_allocate();
            }
            area.queue_draw();
            gtk4::glib::Propagation::Proceed
        });
        window.add_controller(controller);
    }

    window.set_child(Some(&area));
    window.present();
}

/// Convert RGBA8 pixels into a cairo ARGB32 surface (byte-swapped R/B).
fn rgba_surface(pixels: &[u8], w: u32, h: u32) -> ImageSurface {
    let mut surf = ImageSurface::create(cairo::Format::ARgb32, w as i32, h as i32)
        .expect("cairo surface");
    let stride = surf.stride() as usize;
    {
        let mut data = surf.data().expect("surface data");
        let dst = data.as_mut();
        for (row, out) in pixels.chunks_exact(w as usize * 4).zip(dst.chunks_mut(stride)).take(h as usize) {
            for (p, o) in row.chunks_exact(4).zip(out.chunks_exact_mut(4)) {
                o.copy_from_slice(&[p[2], p[1], p[0], p[3]]); // cairo: B, G, R, A
            }
        }
    }
    surf
}

// ---------------------------------------------------------------------------
// Map rendering
// ---------------------------------------------------------------------------

/// Cache of loaded DMI icons keyed by path.
struct IconCache {
    root: PathBuf,
    icons: HashMap<PathBuf, Option<Icon>>,
}

impl IconCache {
    fn new(root: PathBuf) -> IconCache {
        IconCache { root, icons: HashMap::new() }
    }

    fn get(&mut self, dmi_rel: &str) -> Option<&Icon> {
        let path = self.root.join(dmi_rel.trim_matches('\''));
        if !self.icons.contains_key(&path) {
            let icon = Icon::load(&path).ok();
            self.icons.insert(path.clone(), icon);
        }
        self.icons.get(&path)?.as_ref()
    }
}

/// Deterministic color for a type path (for tiles without renderable icons).
fn path_color(path: &str) -> [u8; 4] {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in path.bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    let is_turf = path.contains("/turf");
    let light: u8 = if is_turf { 70 } else { 140 };
    [
        (light + h as u8 % 60),
        (light + (h >> 8) as u8 % 60),
        (light + (h >> 16) as u8 % 60),
        255,
    ]
}

/// Compose one z-level of a map into an RGBA buffer.
/// Returns (buffer, width, height, drawn_tiles, total_tiles).
/// `missing`, when given, accumulates why tiles could not be icon-rendered.
fn render_map_layer(
    map: &Map,
    z: i32,
    icons: &mut IconCache,
    dm: &IconIndex,
    tile: u32,
    mut missing: Option<&mut std::collections::BTreeMap<String, u64>>,
) -> Option<(Vec<u8>, u32, u32, u64, u64)> {
    // Merge all layers of this z into a grid by world coords.
    let layers: Vec<&byond_map::Layer> = map.layers.iter().filter(|l| l.z == z).collect();
    if layers.is_empty() {
        return None;
    }
    let min_x = layers.iter().map(|l| l.x).min().unwrap();
    let min_y = layers.iter().map(|l| l.y).min().unwrap();
    let max_x = layers.iter().map(|l| l.x + l.width() as i32 - 1).max().unwrap();
    let max_y = layers.iter().map(|l| l.y + l.height() as i32 - 1).max().unwrap();
    let w = (max_x - min_x + 1) as usize;
    let h = (max_y - min_y + 1) as usize;
    let mut buf = vec![0u8; w * h * tile as usize * tile as usize * 4];
    let mut drawn = 0u64;
    let mut total_tiles = 0u64;
    // Dark space background.
    for px in buf.chunks_exact_mut(4) {
        px.copy_from_slice(&[16, 16, 24, 255]);
    }

    for layer in layers {
        for (row, row_tiles) in layer.rows.iter().enumerate() {
            for (col, key) in row_tiles.iter().enumerate() {
                let Some(tmpl) = map.template(key) else { continue };
                let dst_x = (layer.x + col as i32 - min_x) as usize;
                let dst_y = (layer.y + row as i32 - min_y) as usize;
                if dst_x >= w || dst_y >= h {
                    continue;
                }
                total_tiles += 1;
                // Base color from the first (turf) type.
                let color = tmpl.turf().map(|t| path_color(&t.path)).unwrap_or([0, 0, 0, 255]);
                let mut painted_icon = false;

                // Resolve (icon, icon_state): inline template vars first,
                // then the DM type index walking up ancestors.
                let mut icon_path: Option<&str> = tmpl.var("icon").and_then(|v| v.as_str());
                let mut state_name: Option<&str> = tmpl.var("icon_state").and_then(|v| v.as_str());
                if state_name.is_none() || icon_path.is_none() {
                    let turf_path = tmpl.turf().map(|t| t.path.as_str()).unwrap_or("");
                    if icon_path.is_none() {
                        icon_path = dm.resolve_field(turf_path, true);
                    }
                    if state_name.is_none() {
                        state_name = dm.resolve_field(turf_path, false);
                    }
                }
                if let (Some(ip), Some(sn)) = (icon_path, state_name) {
                    if let Some(icon) = icons.get(ip) {
                        if let Some(state) = icon.state(sn) {
                            let f = icon.frame(state, 0, 0);
                            let crop = icon.crop(&f);
                            painted_icon = blit_scaled(
                                &mut buf, w, h, tile, dst_x, dst_y, &crop, f.width, f.height,
                            );
                        }
                    }
                }

                if painted_icon {
                    drawn += 1;
                } else {
                    if let Some(m) = missing.as_deref_mut() {
                        let turf_path = tmpl.turf().map(|t| t.path.as_str()).unwrap_or("?");
                        let key = match (&icon_path, &state_name) {
                            (None, _) | (_, None) => {
                                format!("no icon/icon_state for {turf_path}")
                            }
                            (Some(ip), Some(sn)) => {
                                if icons.get(ip).is_none() {
                                    format!("missing icon file {ip}")
                                } else {
                                    format!("missing icon_state '{sn}' in {ip}")
                                }
                            }
                        };
                        *m.entry(key).or_insert(0) += 1;
                    }
                    fill_tile(&mut buf, w, h, tile, dst_x, dst_y, color);
                }
            }
        }
    }
    Some((buf, (w as u32 * tile), (h as u32 * tile), drawn, total_tiles))
}

fn fill_tile(buf: &mut [u8], w: usize, _h: usize, tile: u32, tx: usize, ty: usize, color: [u8; 4]) {
    for y in 0..tile as usize {
        let base = ((ty * tile as usize + y) * w * tile as usize + tx * tile as usize) * 4;
        for x in 0..tile as usize {
            let p = base + x * 4;
            if p + 4 <= buf.len() {
                buf[p..p + 4].copy_from_slice(&color);
            }
        }
    }
}

/// Nearest-neighbor blit of an RGBA source scaled to `tile`x`tile`.
#[allow(clippy::too_many_arguments)]
fn blit_scaled(
    buf: &mut [u8],
    w: usize,
    _h: usize,
    tile: u32,
    tx: usize,
    ty: usize,
    src: &[u8],
    src_w: u32,
    src_h: u32,
) -> bool {
    if src_w == 0 || src_h == 0 {
        return false;
    }
    for y in 0..tile as usize {
        let sy = (y as u32 * src_h / tile) as usize;
        let base = ((ty * tile as usize + y) * w * tile as usize + tx * tile as usize) * 4;
        for x in 0..tile as usize {
            let sx = (x as u32 * src_w / tile) as usize;
            let sp = (sy * src_w as usize + sx) * 4;
            let dp = base + x * 4;
            if sp + 4 > src.len() || dp + 4 > buf.len() {
                continue;
            }
            let a = src[sp + 3];
            if a == 0 {
                continue; // leave whatever is underneath
            }
            if a == 255 {
                buf[dp..dp + 4].copy_from_slice(&src[sp..sp + 4]);
            } else {
                // Simple alpha blend over existing pixel.
                let inv = 255u32 - a as u32;
                for c in 0..3 {
                    buf[dp + c] =
                        (src[sp + c] as u32 * a as u32 + buf[dp + c] as u32 * inv / 255) as u8;
                }
                buf[dp + 3] = 255;
            }
        }
    }
    true
}

fn dump_map(dmm: &str, out: &str, icons_root: &std::path::Path) -> Result<(), Box<dyn std::error::Error>> {
    let map = byond_map::load(dmm).map_err(|e| format!("{dmm}: {e}"))?;
    let z = map.layers.iter().map(|l| l.z).min().unwrap_or(1);
    let mut cache = IconCache::new(icons_root.to_path_buf());
    let dm = byond_dm::index_dir(&icons_root.join("code"))
        .unwrap_or_default();
    eprintln!("DM icon index: {} types", dm.len());
    let (buf, w, h, _, _) = render_map_layer(&map, z, &mut cache, &dm, 32, None)
        .ok_or_else(|| format!("map has no z-level {z}"))?;
    let file = std::fs::File::create(out)?;
    let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    encoder.set_color(png::ColorType::Rgba);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header()?;
    writer.write_image_data(&buf)?;
    writer.finish()?;
    Ok(())
}

/// Batch-render every .dmm under `dir` into `out_dir`, printing a coverage
/// report. Used to validate the render pipeline end-to-end.
fn render_all(dir: &str, out_dir: &str, icons_root: &std::path::Path) {
    let mut maps: Vec<PathBuf> = Vec::new();
    fn walk(root: &std::path::Path, maps: &mut Vec<PathBuf>) {
        if let Ok(entries) = std::fs::read_dir(root) {
            for e in entries.flatten() {
                let p = e.path();
                if p.is_dir() {
                    walk(&p, maps);
                } else if p.extension().map(|x| x == "dmm").unwrap_or(false) {
                    maps.push(p);
                }
            }
        }
    }
    walk(std::path::Path::new(dir), &mut maps);
    maps.sort();
    std::fs::create_dir_all(out_dir).expect("create output dir");

    let mut cache = IconCache::new(icons_root.to_path_buf());
    let dm = byond_dm::index_dir(&icons_root.join("code")).unwrap_or_default();
    eprintln!("DM icon index: {} types, {} maps queued", dm.len(), maps.len());

    let mut missing: std::collections::BTreeMap<String, u64> = std::collections::BTreeMap::new();
    let mut ok = 0usize;
    let mut failed = 0usize;
    let mut total_drawn = 0u64;
    let mut total_tiles = 0u64;
    let mut failures: Vec<String> = Vec::new();
    for m in &maps {
        let flat_name = m
            .strip_prefix(icons_root.join("assets/maps"))
            .or_else(|_e| m.strip_prefix(icons_root.join("maps")))
            .unwrap_or(m.as_path())
            .to_string_lossy()
            .replace('/', "__");
        let out = std::path::Path::new(out_dir).join(format!("{}.png", flat_name));
        let map = match byond_map::load(m) {
            Ok(map) => map,
            Err(e) => {
                failed += 1;
                failures.push(format!("{}: parse: {e}", m.display()));
                continue;
            }
        };
        let z = map.layers.iter().map(|l| l.z).min().unwrap_or(1);
        let rendered = render_map_layer(&map, z, &mut cache, &dm, 32, Some(&mut missing));
        let Some((buf, w, h, drawn, tiles)) = rendered else {
            failed += 1;
            failures.push(format!("{}: no z-level {z}", m.display()));
            continue;
        };
        total_drawn += drawn;
        total_tiles += tiles;
        let encoder_res = (|| -> Result<(), Box<dyn std::error::Error>> {
            let file = std::fs::File::create(&out)?;
            let mut encoder = png::Encoder::new(std::io::BufWriter::new(file), w, h);
            encoder.set_color(png::ColorType::Rgba);
            encoder.set_depth(png::BitDepth::Eight);
            let mut writer = encoder.write_header()?;
            writer.write_image_data(&buf)?;
            writer.finish()?;
            Ok(())
        })();
        match encoder_res {
            Ok(()) => ok += 1,
            Err(e) => {
                failed += 1;
                failures.push(format!("{}: png: {e}", m.display()));
            }
        }
    }
    println!("rendered {ok}/{} maps ({} failed)", maps.len(), failed);
    if total_tiles > 0 {
        println!(
            "icon coverage: {:.1}% of {} tiles drawn from real icons",
            total_drawn as f64 * 100.0 / total_tiles as f64,
            total_tiles
        );
    }
    let mut reasons: Vec<(&String, &u64)> = missing.iter().collect();
    reasons.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("top missing-icon reasons:");
    for (k, n) in reasons.iter().take(15) {
        println!("  {n:>8}  {k}");
    }
    for f in &failures {
        eprintln!("FAIL {f}");
    }
}

fn build_map_ui(main_loop: &gtk4::glib::MainLoop, dmm: &PathBuf, icons_root: &std::path::Path) {
    let map = match byond_map::load(dmm) {
        Ok(m) => m,
        Err(e) => {
            eprintln!("failed to load {}: {e}", dmm.display());
            std::process::exit(1);
        }
    };
    let z_levels: Vec<i32> = {
        let mut zs: Vec<i32> = map.layers.iter().map(|l| l.z).collect();
        zs.sort_unstable();
        zs.dedup();
        if zs.is_empty() { vec![1] } else { zs }
    };
    let map = Rc::new(map);
    let cache = Rc::new(RefCell::new(IconCache::new(icons_root.to_path_buf())));
    let dm = Rc::new(byond_dm::index_dir(&icons_root.join("code")).unwrap_or_default());
    eprintln!("DM icon index: {} types", dm.len());

    let z_idx = Rc::new(RefCell::new(0usize));
    let (buf, w, h, _, _) = match render_map_layer(&map, z_levels[0], &mut cache.borrow_mut(), &dm, 32, None) {
        Some(r) => r,
        None => {
            eprintln!("map has no z-level {}", z_levels[0]);
            std::process::exit(1);
        }
    };

    let window = gtk4::Window::builder()
        .title(format!("SS13 Rust client \u{2014} {} (z{})", dmm.display(), z_levels[0]))
        .default_width(1024)
        .default_height(768)
        .build();
    quit_on_close(&window, main_loop);
    let area = gtk4::DrawingArea::new();
    let view = Rc::new(RefCell::new(View { zoom: 1.0, offset_x: 20.0, offset_y: 20.0 }));
    let surface = Rc::new(RefCell::new(rgba_surface(&buf, w, h)));

    {
        let view = view.clone();
        let surface = surface.clone();
        area.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(BG.0, BG.1, BG.2);
            cr.paint().unwrap();
            let v = view.borrow();
            let surf = surface.borrow();
            cr.save().unwrap();
            cr.translate(v.offset_x, v.offset_y);
            cr.scale(v.zoom, v.zoom);
            cr.set_source_surface(surf.as_ref(), 0.0, 0.0).unwrap();
            cr.paint().unwrap();
            cr.restore().unwrap();
        });
    }
    {
        let view = view.clone();
        let surface = surface.clone();
        let cache = cache.clone();
        let dm = dm.clone();
        let z_idx = z_idx.clone();
        let map = map.clone();
        let area = area.clone();
        let win = window.clone();
        let z_levels = z_levels.clone();
        let controller = gtk4::EventControllerKey::new();
        controller.connect_key_pressed(move |_, key, _, _| {
            // PageUp/PageDown cycle z-levels by re-rendering the buffer.
            if matches!(key, gtk4::gdk::Key::Page_Up | gtk4::gdk::Key::Page_Down) {
                let cur = *z_idx.borrow();
                let next = if key == gtk4::gdk::Key::Page_Up {
                    (cur + 1).min(z_levels.len() - 1)
                } else {
                    cur.saturating_sub(1)
                };
                if next != cur {
                    let rendered = render_map_layer(
                        &map,
                        z_levels[next],
                        &mut cache.borrow_mut(),
                        &dm,
                        32,
                        None,
                    );
                    if let Some((buf, w, h, _, _)) = rendered {
                        *surface.borrow_mut() = rgba_surface(&buf, w, h);
                        *z_idx.borrow_mut() = next;
                        win.set_title(Some(&format!(
                            "SS13 Rust client \u{2014} z{} (PageUp/Down)",
                            z_levels[next]
                        )));
                    }
                }
                area.queue_draw();
                return gtk4::glib::Propagation::Proceed;
            }
            let mut v = view.borrow_mut();
            match key {
                gtk4::gdk::Key::plus | gtk4::gdk::Key::KP_Add => v.zoom = (v.zoom * 1.25).min(8.0),
                gtk4::gdk::Key::minus | gtk4::gdk::Key::KP_Subtract => v.zoom = (v.zoom / 1.25).max(0.05),
                gtk4::gdk::Key::Left => v.offset_x += 32.0,
                gtk4::gdk::Key::Up => v.offset_y += 32.0,
                gtk4::gdk::Key::Right => v.offset_x -= 32.0,
                gtk4::gdk::Key::Down => v.offset_y -= 32.0,
                _ => {
                    drop(v);
                    return gtk4::glib::Propagation::Proceed;
                }
            }
            drop(v);
            area.queue_draw();
            gtk4::glib::Propagation::Proceed
        });
        window.add_controller(controller);
    }
    window.set_child(Some(&area));
    window.present();
}

// ---------------------------------------------------------------------------
// Live mode (--live PORT): connect to a DreamDaemon and render the world
// from the 0x08 render-burst positions + 0x26 datum frames.
// ---------------------------------------------------------------------------

mod account;
mod affine;
mod browser;
mod interface;
mod filters;
mod glide;
mod link;
mod live;
mod maptext;
mod mapview;
mod play;
mod prompt;
mod reverb;
mod screen_loc;
mod sight;
mod sound;
mod statpanel;
mod menubar;
mod talk;
mod tilemenu;
use live::{render_live, LiveModel};
use std::net::SocketAddr;

use byond_protocol::command::VerbDef;
use byond_protocol::driver::{Event, GameSession};
use byond_protocol::postlogin::dir;
use byond_protocol::ui;

/// Group verbs for the panel: hidden verbs dropped, one entry per category
/// (the empty category becomes "Misc" and sorts last), verbs in definition
/// order within a category, categories otherwise alphabetical. The value is
/// the indices into `defs`. Shared with the game window (play.rs).
pub(crate) fn verb_groups(defs: &[VerbDef]) -> Vec<(String, Vec<usize>)> {
    const MISC: &str = "Misc";
    let mut named: Vec<(String, Vec<usize>)> = Vec::new();
    let mut misc: Vec<usize> = Vec::new();
    for (i, v) in defs.iter().enumerate() {
        if v.hidden() {
            continue;
        }
        if v.category.is_empty() {
            misc.push(i);
        } else if let Some(g) = named.iter_mut().find(|(c, _)| *c == v.category) {
            g.1.push(i);
        } else {
            named.push((v.category.clone(), vec![i]));
        }
    }
    named.sort_by(|a, b| a.0.cmp(&b.0));
    if !misc.is_empty() {
        named.push((MISC.to_string(), misc));
    }
    named
}

/// One chat-log line describing an interface frame we only record, not act on.
/// The skin frame carries the whole .dmf, so it is reduced to its size.
fn ui_summary(f: &ui::Frame) -> String {
    match f {
        ui::Frame::Skin { dmf, hub, unknown } => format!(
            "skin: {} bytes of .dmf, hub {hub:?}, trailing {unknown}",
            dmf.len()
        ),
        ui::Frame::Winset { control, params } => format!("winset {control:?} {params:?}"),
        ui::Frame::Winclone { template, clone } => format!("winclone {template:?} -> {clone:?}"),
        ui::Frame::Winshow { window, show } => format!("winshow {window:?} show={show}"),
        ui::Frame::Output { control, text } => format!("output to {control:?}: {text}"),
        ui::Frame::OutputClear { control } => format!("output cleared on {control:?}"),
        ui::Frame::OutputAtom { control, kind, reference, datum } => format!(
            "output of atom kind {kind} ref {reference} datum {datum} to {control:?}"
        ),
        ui::Frame::Browse(b) => format!(
            "browse{} ({} bytes of html, {})",
            if b.close { " (close)" } else { "" },
            b.html.len(),
            b.options
        ),
        ui::Frame::Resource { id, name } => format!("browse_rsc id {id} name {name:?}"),
        ui::Frame::Link(url) => format!("link {url:?}"),
        ui::Frame::Choices(c) => format!("choices: {} names", c.len()),
        ui::Frame::Choice(v, n) => format!("choice {v:?} {n}"),
        ui::Frame::Prompt(p) => format!("input prompt {:?} (id {})", p.title, p.id),
        ui::Frame::Alert(a) => format!("alert {:?} (id {})", a.title, a.id),
        ui::Frame::Winget { control, params, id } => format!("winget {control:?} {params:?} id {id}"),
        ui::Frame::Winexists { control, id } => format!("winexists {control:?} id {id}"),
    }
}

/// An `input()` prompt as a small window: message, a box prefilled with the
/// default, OK and Cancel. The reply goes out as the 0x62 frame built by
/// [`ui::Prompt::answer`] (proved live, PROTOCOL.md "Interface frames");
/// closing the window counts as Cancel.
#[allow(clippy::too_many_arguments)]
fn show_prompt_dialog(
    parent: &gtk4::Window,
    gs: &Rc<RefCell<Option<GameSession>>>,
    log: &gtk4::TextView,
    p: ui::Prompt,
) {
    let win = gtk4::Window::builder()
        .title(if p.title.is_empty() { "Input" } else { p.title.as_str() })
        .default_width(400)
        .default_height(180)
        .build();
    win.set_transient_for(Some(parent));
    let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    box_.set_margin_start(12);
    box_.set_margin_end(12);
    box_.set_margin_top(12);
    box_.set_margin_bottom(12);
    let msg = gtk4::Label::new(Some(&p.message));
    msg.set_wrap(true);
    msg.set_xalign(0.0);
    box_.append(&msg);
    let entry = gtk4::Entry::new();
    entry.set_text(&p.default);
    if p.accepts(ui::ACCEPTS_PASSWORD) {
        entry.set_visibility(false);
    }
    box_.append(&entry);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    row.set_halign(gtk4::Align::End);
    let cancel = gtk4::Button::with_label("Cancel");
    let ok = gtk4::Button::with_label("OK");
    row.append(&cancel);
    row.append(&ok);
    box_.append(&row);
    win.set_child(Some(&box_));

    let reply = {
        let gs = gs.clone();
        let win = win.clone();
        let log = log.clone();
        Rc::new(move |answer: Option<(u16, Vec<u8>)>| {
            match answer {
                Some((t, payload)) => {
                    let mut sent = false;
                    if let Some(g) = gs.borrow_mut().as_mut() {
                        sent = g.send_raw(t, &payload).is_ok();
                    }
                    if !sent {
                        log_line(&log, "[client] could not send the prompt reply\n");
                    }
                }
                None => log_line(&log, "[client] this prompt cannot be answered here\n"),
            }
            win.close();
        })
    };
    ok.connect_clicked({
        let reply = reply.clone();
        let entry = entry.clone();
        move |_| {
            let text = entry.text().to_string();
            reply(p.answer(Some(&text)));
        }
    });
    {
        let reply = reply.clone();
        cancel.connect_clicked(move |_| reply(None));
    }
    {
        let reply = reply.clone();
        win.connect_close_request(move |_| {
            reply(None);
            gtk4::glib::Propagation::Proceed
        });
    }
    win.present();
}

/// An `alert()` as a window with the DM's own buttons; clicking one sends the
/// 0x92 reply naming it (layout proved live, PROTOCOL.md "Interface frames").
fn show_alert_dialog(
    parent: &gtk4::Window,
    gs: &Rc<RefCell<Option<GameSession>>>,
    log: &gtk4::TextView,
    a: ui::Alert,
) {
    let win = gtk4::Window::builder()
        .title(if a.title.is_empty() { "Alert" } else { a.title.as_str() })
        .default_width(360)
        .default_height(160)
        .build();
    win.set_transient_for(Some(parent));
    let box_ = gtk4::Box::new(gtk4::Orientation::Vertical, 12);
    box_.set_margin_start(12);
    box_.set_margin_end(12);
    box_.set_margin_top(12);
    box_.set_margin_bottom(12);
    let msg = gtk4::Label::new(Some(&a.message));
    msg.set_wrap(true);
    msg.set_xalign(0.0);
    box_.append(&msg);
    let row = gtk4::Box::new(gtk4::Orientation::Horizontal, 6);
    row.set_halign(gtk4::Align::End);
    box_.append(&row);
    win.set_child(Some(&box_));
    for button in &a.buttons {
        let b = gtk4::Button::with_label(button);
        b.connect_clicked({
            let gs = gs.clone();
            let win = win.clone();
            let log = log.clone();
            let id = a.id;
            let text = button.clone();
            move |_| {
                let (t, payload) = ui::alert_reply(id, &text);
                let mut sent = false;
                if let Some(g) = gs.borrow_mut().as_mut() {
                    sent = g.send_raw(t, &payload).is_ok();
                }
                if !sent {
                    log_line(&log, "[client] could not send the alert reply\n");
                }
                win.close();
            }
        });
        row.append(&b);
    }
    {
        let log = log.clone();
        let id = a.id;
        // Closing without a click answers nothing; log that we do not know
        // what the real client sends here (PROTOCOL.md: unproven).
        win.connect_close_request(move |_| {
            log_line(&log, &format!("[client] alert {id} closed without a button\n"));
            gtk4::glib::Propagation::Proceed
        });
    }
    win.present();
}

/// Record or act on one interface frame the server sent (PROTOCOL.md "Interface frames").
fn handle_ui_frame(
    window: &gtk4::Window,
    gs: &Rc<RefCell<Option<GameSession>>>,
    log: &gtk4::TextView,
    f: ui::Frame,
) {
    match f {
        ui::Frame::Prompt(p) => show_prompt_dialog(window, gs, log, p),
        ui::Frame::Alert(a) => show_alert_dialog(window, gs, log, a),
        // We track no window state, so a winget/winexists can only honestly
        // say "no value" — empty string, the same shape the real client uses
        // for a control that does not exist yet.
        ui::Frame::Winget { id, .. } | ui::Frame::Winexists { id, .. } => {
            let (t, payload) = ui::winget_reply(id, "");
            if let Some(g) = gs.borrow_mut().as_mut() {
                if let Err(e) = g.send_raw(t, &payload) {
                    log_line(log, &format!("[client] winget reply failed: {e:?}\n"));
                }
            }
        }
        other => log_line(log, &format!("[ui] {}\n", ui_summary(&other))),
    }
}

/// The place of BYOND direction `raw` (north 1, south 2, east 4, west 8) in an icon with `dirs`
/// directions. Icons lie south, north, east, west, southeast, southwest, northeast, northwest.
fn dmi_dir(raw: u8, dirs: u32) -> u32 {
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
fn pick_state<'a>(icon: &'a Icon, name: &str) -> Option<&'a byond_icons::State> {
    // As BYOND: a state that is not there falls back to the unnamed one, else nothing is drawn.
    icon.state(name).or_else(|| icon.state(""))
}

/// Draw the last state of a session saved with `--record`.
fn replay(file: &str, out: &str) {
    let (mut model, mut view) = (LiveModel::default(), byond_protocol::view::View::default());
    model.frozen = std::env::var_os("SS13_FROZEN").is_some();
    // SS13_EDGES: how much of the picture changes at the moment of each step (it should not).
    let edges = std::env::var_os("SS13_EDGES").is_some();
    if edges {
        model.absorb(&Event::Fps(1000));
    }
    let mut check = live::EdgeCheck::default();
    let mut wide = false;
    for l in std::fs::read_to_string(file).expect("recording").lines() {
        wide |= l.trim() == "# wide";
        let Some((t, h)) = l.split_once(' ') else { continue };
        let (Ok(t), true) = (u16::from_str_radix(t, 16), h.is_ascii()) else { continue };
        let b: Vec<u8> = (0..h.len() / 2).filter_map(|i| u8::from_str_radix(&h[2 * i..2 * i + 2], 16).ok()).collect();
        match t {
            7 | 8 if edges => {
                if view.apply(t, &b).is_ok() && !view.more {
                    check.view(&mut model, &view, |m| (0..2).for_each(|_| m.missing_files().into_iter().for_each(|id| m.absorb(&Event::File { id, data: std::fs::read(format!("{file}.d/{id}")).ok() }))));
                }
            }
            7 | 8 | 0x76 => drop(view.apply(t, &b)),
            0x71 => drop(view.apply(t, &b)),
            0x33..=0x35 | 0xd8 | 0xf0 => match byond_protocol::effects::parse(t, &b) {
                Some(byond_protocol::effects::Effect::Vis(v)) => view.apply_vis(&v),
                Some(e) => {
                    // The model ends the animations of atoms it does not see.
                    model.view = view.clone();
                    model.absorb(&Event::Effect(e));
                }
                None => {}
            },
            0x26 => drop(byond_protocol::datum::parse_as(&b, wide).map(|d| model.absorb(&Event::Datum(d)))),
            _ if edges => {
                let mut g = model.grid.clone();
                if g.apply(t, &b).is_some() {
                    model.absorb(&Event::Tiles(g));
                }
            }
            _ => drop(model.grid.apply(t, &b)),
        }
    }
    model.view = view; // not as an event: nothing shall glide
    // SS13_SIGHT=off: as if nothing were out of sight.
    if std::env::var("SS13_SIGHT").is_ok_and(|v| v == "off") {
        model.view.sight = None;
    }
    // Twice: described icons ask for more files.
    for _ in 0..2 {
        for id in model.missing_files() {
            model.absorb(&Event::File { id, data: std::fs::read(format!("{file}.d/{id}")).ok() });
        }
    }
    if std::env::var_os("SS13_DRAW").is_some() {
        println!("drawn by {}", model.use_gpu());
    }
    let (buf, w, h, n) = render_live(&model, 32);
    write_png(out, &buf, w, h);
    // SS13_BENCH=N: draw it N times.
    if let Some(n) = std::env::var("SS13_BENCH").ok().and_then(|n| n.parse::<u32>().ok()) {
        live::PARTS.take();
        // SS13_SHOWN=WIDTHxHEIGHT: as in a window that size.
        if let Some((w, h)) = std::env::var("SS13_SHOWN").ok().as_deref().and_then(|s| s.split_once('x')).and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?))) {
            model.show_as(Some((w, h)));
        }
        if std::env::var("SS13_SHARE").is_ok_and(|v| v == "on") {
            println!("  pictures stay on the chip: {}", model.share());
        }
        ss13_draw::SPENT.iter().for_each(|s| s.store(0, std::sync::atomic::Ordering::Relaxed));
        model.later.set(true);
        let mut times: Vec<f64> = (0..n.max(1)).map(|_| {
            let start = std::time::Instant::now();
            // As in play: the next is begun while the chip still draws.
            while model.painting() {
                drop(model.painted());
            }
            drop(std::hint::black_box(render_live(&model, 32)));
            start.elapsed().as_secs_f64() * 1000.0
        }).collect();
        for (what, took) in live::PARTS.take() {
            println!("  {what}: {:.2} ms", took.as_secs_f64() * 1e3 / n as f64);
        }
        let ms = |i: usize| ss13_draw::SPENT[i].load(std::sync::atomic::Ordering::Relaxed) as f64 / 1e6 / n as f64;
        println!("  telling the chip: {:.2} ms, waiting for it: {:.2} ms, copying: {:.2} ms", ms(0), ms(1), ms(2));
        times.sort_by(f64::total_cmp);
        println!("{:.2} ms per picture, the fastest tenth {:.2}", times.iter().sum::<f64>() / times.len() as f64, times[times.len() / 10]);
    }
    println!("{n} sprites, {w}x{h}");
    // What a click would hit, on a coarse grid.
    let mut hits = std::collections::BTreeMap::<String, u32>::new();
    for (x, y) in (0..h).step_by(20).flat_map(|y| (0..w).step_by(20).map(move |x| (x, y))) {
        let what = live::pick(&model, x, y, 32).map_or("nothing".into(), |t| format!("{} {:?}", t.name, t.src).split('(').next().unwrap().to_string());
        *hits.entry(what).or_default() += 1;
    }
    let mut hits: Vec<_> = hits.into_iter().collect();
    hits.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    println!("clicks: {:?}", &hits[..hits.len().min(40)]);
    let mut bad = std::collections::BTreeMap::new();
    for d in model.datums.values() {
        let why = match d.icon_file.map(|i| (i, &model.icons[&i])) {
            None => continue,
            Some((i, None)) => format!("file {i} cannot be read"),
            Some((i, Some(ic))) if ic.state(&d.icon_state).is_none() => format!("file {i} has no state {:?}, default {}", d.icon_state, ic.state("").is_some()),
            _ => continue,
        };
        *bad.entry(why).or_insert(0) += 1;
    }
    bad.iter().for_each(|(k, n)| println!("{n} x {k}"));
}

/// `--live PORT [--out file.png] [--secs N]`
///
/// Fetches every rsc file over a separate connection, then connects, sends
/// ready, drains the world-init burst, then either writes a PNG headless
/// (--out) or opens the GTK viewer with live updates.
fn live_mode(args: &[String]) {
    // `--live replay FILE OUT.png`: draw the end of a recorded session, without a server.
    if let [_, r, file, out] = args {
        if r == "replay" {
            return replay(file, out);
        }
    }
    let port: u16 = args
        .get(1)
        .and_then(|s| s.parse().ok())
        .unwrap_or(52000);
    let mut out: Option<String> = None;
    let mut secs: f64 = 4.0;
    let mut move_dir: Option<u16> = None;
    let mut commands: Vec<(f64, String)> = Vec::new();
    let mut every: Option<f64> = None;
    let mut record: Option<std::fs::File> = None;
    let mut files_dir = String::new();
    let mut it = args.iter().skip(2);
    while let Some(a) = it.next() {
        match a.as_str() {
            "--out" => out = it.next().cloned(),
            "--secs" => secs = it.next().and_then(|s| s.parse().ok()).unwrap_or(4.0),
            // send one c2s 0x02 move after world-init settles, then keep
            // draining: the 0x07 move echo relocates the viewer atom
            "--move" => move_dir = it.next().and_then(|s| match s.to_ascii_lowercase().as_str() {
                "n" => Some(dir::NORTH),
                "s" => Some(dir::SOUTH),
                "e" => Some(dir::EAST),
                "w" => Some(dir::WEST),
                other => {
                    eprintln!("live: bad --move dir {other}");
                    None
                }
            }),
            // `--cmd 12:.ready`: run a command line 12 s after start-up
            "--cmd" => commands.extend(it.next().and_then(|s| s.split_once(':')).and_then(|(t, c)| Some((t.parse::<f64>().ok()?, c.to_string())))),
            // a picture every N s as well: file.png.NNN.png
            // every frame to FILE and every resource file to FILE.d/, for --replay
            "--record" => {
                let p = it.next().cloned().unwrap_or_default();
                files_dir = format!("{p}.d");
                let _ = std::fs::create_dir_all(&files_dir);
                record = std::fs::File::create(p).ok();
            }
            "--every" => every = it.next().and_then(|s| s.parse().ok()),
            other => eprintln!("live: ignoring arg {other}"),
        }
    }

    // The GTK viewer owns its own session; don't open a second one here
    // (it would log in twice and run the world's Login() twice).
    if out.is_none() {
        run_window(move |ml| build_live_ui(ml, port, commands.clone()));
        return;
    }

    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut gs = match GameSession::connect(addr, b"") {
        Ok(g) => g,
        Err(e) => {
            eprintln!("live: connect failed: {e:?}");
            std::process::exit(1);
        }
    };
    // ready FIRST: a "nothing missing" rsc query before READY poisons the
    // session (DD acks 0x00 and never answers READY — see PROTOCOL.md).
    gs.record = record;
    gs.ready().expect("ready");
    let mut model = LiveModel::default();
    let mut interface = interface::Interface::default();
    // The official client's 0x0b/0x0d/0x19/0x0b handshake is only served by
    // DD while/at the end of world-init — send it immediately after READY.
    // World-init frames (datum defs, bursts, 0x07) ride this same window and
    // MUST be absorbed, not just printed.
    // World-init frames (datums, burst, deletes) can arrive inside this
    // window — BYOND spawn(n) is n DECISECONDS, so DM code can mutate world
    // state before init even finishes. Absorb everything; print the notable.
    for ev in gs.post_ready_handshake(500) {
        match &ev {
            Event::Unknown { type_, payload } => {
                eprintln!("handshake resp {type_:02x}: {:02x?}", &payload[..payload.len().min(12)]);
            }
            Event::View(v) => eprintln!("view: eye {:?}, {} objs, {} mobs", v.eye, v.objs.len(), v.mobs.len()),
            Event::Datum(d) => eprintln!(
                "datum: ref={} name={:?} state={:?} icon_file={:?}",
                d.reference, d.name, d.icon_state, d.icon_file
            ),
            _ => {}
        }
        if let Event::Ui(f) = &ev {
            if let Some((t, p)) = interface.absorb(f) {
                let _ = gs.send_raw(t, &p);
            }
        }
        model.absorb(&ev);
    }
    if let Some(d) = move_dir {
        // let the world-init burst settle before the move (per-IP throttle
        // and move gating both favour a settled connection)
        std::thread::sleep(std::time::Duration::from_millis(400));
        eprintln!("live: sending move dir={d}");
        gs.send_move(d).expect("send_move");
    }
    let start = std::time::Instant::now();
    let mut shot = 1;
    let deadline = start + std::time::Duration::from_secs_f64(secs);
    let mut quiet_left = std::time::Duration::from_millis(700);
    while std::time::Instant::now() < deadline {
        let quiet = quiet_left.as_millis() as u64;
        quiet_left = std::time::Duration::from_millis(50);
        for ev in gs.drain(quiet) {
            match &ev {
                Event::Output(s) => eprint!("chat: {s}"),
                Event::WorldInfo(w) => eprintln!("world: {:?}", w.name),
                Event::View(v) => eprintln!("view: eye {:?}, {} objs, {} mobs", v.eye, v.objs.len(), v.mobs.len()),
                Event::Datum(d) => eprintln!(
                    "datum: ref={} name={:?} state={:?}",
                    d.reference, d.name, d.icon_state
                ),
                Event::Unknown { type_, .. } => eprintln!("unknown frame {type_:02x}"),
                Event::File { id, data } => {
                    eprintln!("file {id}: {:?} bytes", data.as_ref().map(Vec::len));
                    if let (Some(d), false) = (data, files_dir.is_empty()) {
                        let _ = std::fs::write(format!("{files_dir}/{id}"), d);
                    }
                }
                other => eprintln!("{other:?}"),
            }
            if let Event::Ui(f) = &ev {
            if let Some((t, p)) = interface.absorb(f) {
                let _ = gs.send_raw(t, &p);
            }
        }
        model.absorb(&ev);
        }
        model.motion();
            gs.request_files(model.missing_files());
        let now = start.elapsed().as_secs_f64();
        for (_, line) in commands.extract_if(.., |(t, _)| *t <= now) {
            // `click X,Y` clicks that pixel of the picture; anything else is a command line.
            let at = line.strip_prefix("click ").and_then(|p| p.split_once(',')).and_then(|(x, y)| Some((x.parse().ok()?, y.parse().ok()?)));
            if let Some((x, y)) = at {
                let hit = live::pick(&model, x, y, 32);
                eprintln!("{now:.0} s: {line} -> {hit:?}");
                if let Some(h) = hit {
                    let _ = gs.send_click(h.src, h.location, "mapwindow.map", &format!("{};left=1;button=left", h.params));
                }
                continue;
            }
            eprintln!("{now:.0} s: {line} -> {:?}", gs.run_command(&line));
        }
        if let (Some(n), Some(path)) = (every, &out) {
            if now >= n * shot as f64 {
                let (buf, w, h, _) = render_live(&model, 32);
                write_png(&format!("{path}.{:03.0}.png", now), &buf, w, h);
                shot += 1;
            }
        }
    }
    eprintln!("live: {} datums, {} frames not understood", model.datums.len(), gs.view_errors.len());
    for (kind, atoms) in [("obj", &model.view.objs), ("mob", &model.view.mobs)] {
        for (slot, a) in atoms {
            let name = model.datums.get(&a.datum).map_or("?", |d| d.name.as_str());
            eprintln!("{kind} {slot} {name:?} at ({},{}) dir {} px {:?}", a.x, a.y, a.dir, a.pixel);
        }
    }

    if let Some(path) = out {
        let (buf, w, h, drawn) = render_live(&model, 32);
        write_png(&path, &buf, w, h);
        println!("wrote {path} ({w}x{h}, {drawn} sprites)");
    }
}

fn write_png(path: &str, pixels: &[u8], w: u32, h: u32) {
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

/// GTK live viewer: reconnects a session, fetches, renders, and refreshes
/// from a 100 ms timeout draining the socket.
/// Keep the interface model current and send the replies the server waits for.
fn answer(gs: &mut GameSession, interface: &RefCell<interface::Interface>, ev: &Event) {
    if let Event::Ui(f) = ev {
        if let Some((t, p)) = interface.borrow_mut().absorb(f) {
            let _ = gs.send_raw(t, &p);
        }
    }
}

fn build_live_ui(main_loop: &gtk4::glib::MainLoop, port: u16, commands: Vec<(f64, String)>) {
    let addr = SocketAddr::from(([127, 0, 0, 1], port));
    let mut gs = match GameSession::connect(addr, b"") {
        Ok(g) => g,
        Err(e) => {
            eprintln!("live: connect failed: {e:?}");
            main_loop.quit();
            return;
        }
    };
    gs.ready().expect("ready");
    let mut model = LiveModel::default();
    let interface = Rc::new(RefCell::new(interface::Interface::default()));
    // Official-client handshake must go out during/at end of world-init;
    // DD ignores these frames if sent later. World-init frames (burst,
    // atomlist, deletes) ride this same window — absorb, don't drop.
    // Output lines ride along too; the chat log is built after, so keep them.
    let mut early_output: Vec<String> = Vec::new();
    for ev in gs.post_ready_handshake(300) {
        if let Event::Output(s) = &ev {
            early_output.push(s.clone());
        }
        answer(&mut gs, &interface, &ev);
        model.absorb(&ev);
    }
    let window = gtk4::Window::builder()
        .title(format!("SS13 Rust client — live :{port}"))
        .default_width(1024)
        .default_height(768)
        .build();
    quit_on_close(&window, main_loop);
    let area = gtk4::DrawingArea::new();
    let view = Rc::new(RefCell::new(View { zoom: 1.0, offset_x: 20.0, offset_y: 20.0 }));
    let model_rc = Rc::new(RefCell::new(model));
    // Render what world-init already delivered; later redraws are event-driven.
    let (buf, w, h, _) = render_live(&model_rc.borrow(), 32);
    let initial = if w > 0 {
        rgba_surface(&buf, w, h)
    } else {
        rgba_surface(&[16, 16, 24, 255], 1, 1)
    };
    let surface = Rc::new(RefCell::new(initial));

    {
        let view = view.clone();
        let surface = surface.clone();
        area.set_draw_func(move |_, cr, _, _| {
            cr.set_source_rgb(BG.0, BG.1, BG.2);
            cr.paint().unwrap();
            let v = view.borrow();
            let surf = surface.borrow();
            cr.save().unwrap();
            cr.translate(v.offset_x, v.offset_y);
            cr.scale(v.zoom, v.zoom);
            cr.set_source_surface(surf.as_ref(), 0.0, 0.0).unwrap();
            cr.paint().unwrap();
            cr.restore().unwrap();
        });
    }
    // Initial drain + periodic refresh.
    let surface_clone = surface.clone();
    let area_clone = area.clone();
    let gs = Rc::new(RefCell::new(Some(gs)));
    let window2 = window.clone();
    {
        let view = view.clone();
        let area = area.clone();
        let gs = gs.clone();
        let gs_keys = gs.clone();
        let controller = gtk4::EventControllerKey::new();
        // Keys go through the server's macros. Without a skin the arrows walk, as in BYOND.
        // Ctrl with + and - zooms.
        let interface2 = interface.clone();
        controller.connect_key_pressed(move |c, key, _, state| {
            // Typing in the command bar is not playing.
            let typing = c.widget().and_downcast::<gtk4::Window>().and_then(|w| gtk4::prelude::GtkWindowExt::focus(&w)).is_some_and(|f| f.is::<gtk4::Text>());
            if typing {
                return gtk4::glib::Propagation::Proceed;
            }
            if state.contains(gtk4::gdk::ModifierType::CONTROL_MASK) {
                let factor = match key {
                    gtk4::gdk::Key::plus | gtk4::gdk::Key::equal | gtk4::gdk::Key::KP_Add => 1.25,
                    gtk4::gdk::Key::minus | gtk4::gdk::Key::KP_Subtract => 0.8,
                    _ => 1.0,
                };
                if factor != 1.0 {
                    let mut v = view.borrow_mut();
                    v.zoom = (v.zoom * factor).clamp(0.05, 8.0);
                    area.queue_draw();
                    return gtk4::glib::Propagation::Stop;
                }
            }
            let mut gs = gs.borrow_mut();
            let Some(g) = gs.as_mut() else { return gtk4::glib::Propagation::Proceed };
            if interface2.borrow().skin.is_some() {
                let Some(name) = interface::key_name(key) else { return gtk4::glib::Propagation::Proceed };
                for line in interface2.borrow_mut().key(&name, interface::mods(state), true) {
                    let _ = g.run_command(&line);
                }
                return gtk4::glib::Propagation::Stop;
            }
            let d = match key {
                gtk4::gdk::Key::Up => byond_protocol::postlogin::dir::NORTH,
                gtk4::gdk::Key::Down => byond_protocol::postlogin::dir::SOUTH,
                gtk4::gdk::Key::Right => byond_protocol::postlogin::dir::EAST,
                gtk4::gdk::Key::Left => byond_protocol::postlogin::dir::WEST,
                _ => return gtk4::glib::Propagation::Proceed,
            };
            let _ = g.send_move(d);
            gtk4::glib::Propagation::Stop
        });
        let (interface2, gs2) = (interface.clone(), gs_keys.clone());
        controller.connect_key_released(move |_, key, _, state| {
            let Some(name) = interface::key_name(key) else { return };
            let lines = interface2.borrow_mut().key(&name, interface::mods(state), false);
            if let Some(g) = gs2.borrow_mut().as_mut() {
                lines.iter().for_each(|l| drop(g.run_command(l)));
            }
        });
        let (interface2, gs2) = (interface.clone(), gs_keys);
        window.connect_is_active_notify(move |w| {
            if !w.is_active() {
                let lines = interface2.borrow_mut().focus_lost();
                if let Some(g) = gs2.borrow_mut().as_mut() {
                    lines.iter().for_each(|l| drop(g.run_command(l)));
                }
            }
        });
        // Before GTK's own use of Tab, arrows and Space.
        controller.set_propagation_phase(gtk4::PropagationPhase::Capture);
        window.add_controller(controller);
    }
    // Chat panel: scrollable output log on top, input bar below (BYOND's
    // input box sends a command line like `say "hi` on Enter).
    let log_view = gtk4::TextView::new();
    log_view.set_editable(false);
    log_view.set_cursor_visible(false);
    log_view.set_wrap_mode(gtk4::WrapMode::WordChar);
    log_view.set_monospace(true);
    let log_scroll = gtk4::ScrolledWindow::new();
    log_scroll.set_child(Some(&log_view));
    log_scroll.set_size_request(-1, 160);
    let entry = gtk4::Entry::new();
    entry.set_placeholder_text(Some("Command, e.g. say \"hi  (Enter sends)"));
    let chat_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    chat_box.append(&log_scroll);
    chat_box.append(&entry);
    // Verb panel: category headers with one button per verb (0x11 defs as
    // they arrive); clicking sends the verb as a c2s 0x02 kind-2 frame.
    let verb_box = gtk4::Box::new(gtk4::Orientation::Vertical, 2);
    verb_box.set_margin_start(6);
    verb_box.set_margin_end(6);
    verb_box.set_margin_top(6);
    verb_box.set_margin_bottom(6);
    let verb_scroll = gtk4::ScrolledWindow::new();
    verb_scroll.set_child(Some(&verb_box));
    verb_scroll.set_size_request(180, -1);

    let left = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    area.set_vexpand(true);
    // The map column may shrink; the verb panel keeps its 180px. Without
    // this the Box can hand everything to `left` and push the panel out of
    // the window (seen 2026-12-30: panel rendered outside 1024px).
    left.set_hexpand(true);
    left.set_hexpand_set(true);
    verb_scroll.set_hexpand(false);
    verb_scroll.set_hexpand_set(true);
    left.append(&area);
    left.append(&chat_box);
    let root = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    root.append(&left);
    root.append(&verb_scroll);
    window.set_child(Some(&root));

    // (Re)build the verb panel from everything the session knows: one button
    // per visible verb under its category header. Clicking sends the verb as
    // a kind-2 frame with the src `my_verbs` pairs it with (client datum ->
    // Ref::Client, own mob -> Ref::Mob). Verbs with arguments point at the
    // command bar instead of guessing.
    let rebuild_verbs: Rc<dyn Fn()> = {
        let verb_box = verb_box.clone();
        let gs = gs.clone();
        let log_view = log_view.clone();
        Rc::new(move || {
            while let Some(child) = verb_box.first_child() {
                verb_box.remove(&child);
            }
            let defs: Vec<VerbDef> = match gs.borrow().as_ref() {
                Some(g) => {
                    let mut seen = std::collections::HashSet::new();
                    g.my_verbs()
                        .into_iter()
                        .map(|(_, v)| v.clone())
                        .filter(|v| seen.insert(v.id))
                        .collect()
                }
                None => return,
            };
            for (cat, idxs) in verb_groups(&defs) {
                let head = gtk4::Label::new(Some(&cat));
                head.set_xalign(0.0);
                head.set_margin_top(6);
                verb_box.append(&head);
                for i in idxs {
                    let v = &defs[i];
                    let button = gtk4::Button::with_label(&v.name);
                    if !v.desc.is_empty() {
                        button.set_tooltip_text(Some(&v.desc));
                    }
                    button.connect_clicked({
                        let gs = gs.clone();
                        let log_view = log_view.clone();
                        let id = v.id;
                        move |_| {
                            let mut held = gs.borrow_mut();
                            let Some(g) = held.as_mut() else {
                                log_line(&log_view, "[client] not connected\n");
                                return;
                            };
                            let Some((src, def)) = g
                                .my_verbs()
                                .into_iter()
                                .find(|(_, d)| d.id == id)
                                .map(|(r, d)| (r, d.clone()))
                            else {
                                log_line(&log_view, "[client] that verb is gone\n");
                                return;
                            };
                            if !def.args.is_empty() {
                                log_line(
                                    &log_view,
                                    &format!("[client] {} takes arguments — type it in the command bar\n", def.name),
                                );
                                return;
                            }
                            if let Err(e) =
                                g.send_command(&byond_protocol::command::verb(def.id, src, &[]))
                            {
                                log_line(&log_view, &format!("[client] verb send failed: {e}\n"));
                            }
                        }
                    });
                    verb_box.append(&button);
                }
            }
        })
    };

    for line in &early_output {
        log_line(&log_view, line);
    }
    {
        let verbs: Vec<String> = gs
            .borrow()
            .as_ref()
            .map(|g| g.my_verbs().iter().map(|(_, v)| v.name.clone()).collect())
            .unwrap_or_default();
        log_line(
            &log_view,
            &format!("[client] connected; verbs: {}\n", verbs.join(", ")),
        );
    }
    // Input bar: Enter runs the line as a BYOND command (same path as
    // examples/say.rs); errors show up in the log instead of vanishing.
    {
        let entry = entry.clone();
        let log_view = log_view.clone();
        let gs = gs.clone();
        entry.connect_activate(move |e| {
            let line = e.text().trim().to_string();
            e.set_text("");
            if line.is_empty() {
                return;
            }
            log_line(&log_view, &format!("> {line}\n"));
            match gs.borrow_mut().as_mut() {
                Some(g) => {
                    if let Err(err) = g.run_command(&line) {
                        log_line(&log_view, &format!("[client] {err}\n"));
                    }
                }
                None => log_line(&log_view, "[client] not connected\n"),
            }
        });
    }
    // Mouse: a press on the map sends a kind-3 Click frame at the atom under
    // the cursor (mob over obj over packed turf ref). Frame layout and the
    // [location, control, params] argument order were proved against DD on
    // 2026-12-30 (re/chatworld CLICKLOG/OBJCLICK/TURFCLICK); control/params
    // contents are ours to choose, the server passes them through untouched.
    {
        let gesture = gtk4::GestureClick::new();
        let view2 = view.clone();
        let model_rc2 = model_rc.clone();
        let gs2 = gs.clone();
        let log_view2 = log_view.clone();
        area.set_focusable(true);
        gesture.connect_pressed(move |g, _n, x, y| {
            // Back from the command bar to the game.
            if let Some(a) = g.widget() {
                a.grab_focus();
            }
            let (sx, sy) = {
                let v = view2.borrow();
                ((x - v.offset_x) / v.zoom, (y - v.offset_y) / v.zoom)
            };
            if !(sx.is_finite() && sy.is_finite()) || sx < 0.0 || sy < 0.0 {
                return;
            }
            let Some(hit) = live::pick(&model_rc2.borrow(), sx as u32, sy as u32, 32) else {
                return;
            };
            log_line(&log_view2, &format!("[client] click {}\n", hit.name));
            match gs2.borrow_mut().as_mut() {
                Some(g) => {
                    if let Err(e) = g.send_click(hit.src, hit.location, "mapwindow.map", &format!("{};left=1;button=left", hit.params)) {
                        log_line(&log_view2, &format!("[client] click send failed: {e:?}\n"));
                    }
                }
                None => log_line(&log_view2, "[client] not connected\n"),
            }
        });
        area.add_controller(gesture);
    }
    // `--cmd T:line` works here too, e.g. to get ready in the lobby.
    for (t, line) in commands {
        let gs = gs.clone();
        gtk4::glib::timeout_add_local_once(std::time::Duration::from_secs_f64(t.clamp(0.0, 3600.0)), move || {
            if let Some(g) = gs.borrow_mut().as_mut() {
                let _ = g.run_command(&line);
            }
        });
    }
    window.present();
    rebuild_verbs();
    {
        let gs = gs.clone();
        let model_clone2 = model_rc.clone();
        let surface2 = surface_clone.clone();
        let area2 = area_clone.clone();
        let log_view = log_view.clone();
        let window2 = window2.clone();
        let rebuild_verbs = rebuild_verbs.clone();
        gtk4::glib::timeout_add_local(std::time::Duration::from_millis(100), move || {
            // drain with a tiny quiet window so the UI stays responsive
            let events = if let Some(g) = gs.borrow_mut().as_mut() {
                g.drain(10)
            } else {
                return gtk4::glib::ControlFlow::Continue;
            };
            let mut dirty = false;
            let mut verbs_dirty = false;
            for ev in events {
                // 0x27 output lines go to the chat log; interface frames open
                // dialogs or get recorded; verb definitions refresh the panel;
                // everything else that can change what renders marks it dirty.
                if let Event::Output(s) = &ev {
                    log_line(&log_view, s);
                    continue;
                }
                if let Event::Ui(f) = &ev {
                    handle_ui_frame(&window2, &gs, &log_view, f.clone());
                    continue;
                }
                if let Event::Verb(_) = &ev {
                    verbs_dirty = true;
                    continue;
                }
                if let Event::View(v) = &ev {
                    // Diagnostic for walk tests: the eye and what came with it.
                    eprintln!(
                        "[client] view: eye {:?} origin {:?} {} objs {} mobs",
                        v.eye,
                        v.origin,
                        v.objs.len(),
                        v.mobs.len()
                    );
                }
                if !matches!(ev, Event::Unknown { .. } | Event::Fps(_)) {
                    dirty = true;
                }
                if let Some(g) = gs.borrow_mut().as_mut() {
                    answer(g, &interface, &ev);
                }
                model_clone2.borrow_mut().absorb(&ev);
            }
            if verbs_dirty {
                rebuild_verbs();
            }
            if let Some(g) = gs.borrow_mut().as_mut() {
                g.request_files(model_clone2.borrow_mut().missing_files());
            }
            if dirty {
                let (buf, w, h, _) = render_live(&model_clone2.borrow(), 32);
                if w > 0 {
                    *surface2.borrow_mut() = rgba_surface(&buf, w, h);
                    area2.queue_draw();
                }
            }
            gtk4::glib::ControlFlow::Continue
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    // s2c 0x11 verb-definition frames captured from DreamDaemon 516.1694 on
    // 2026-12-30 — the same bytes the byond-protocol command.rs tests use.
    const SAY: &str = "05 00 73 61 79 00 00 00 ff 00 04 01 04 00 00 00 7d 01";
    const KEYDOWN: &str = "08 00 2e 6b 65 79 64 6f 77 6e 00 00 00 ff 00 80 84 02 00 00 00 01 04 00 00 00 7d 01";
    const V_CAT: &str = "0c 00 76 20 63 61 74 00 44 6f 65 73 20 61 20 74 68 69 6e 67 00 41 64 6d 69 6e 00 ff 00 04 00";
    const V_HIDDEN: &str = "0b 00 76 20 68 69 64 64 65 6e 00 00 00 ff 00 05 00";
    const SETNUM: &str = "0a 00 73 65 74 6e 75 6d 00 00 00 ff 00 04 02 08 00 00 00 7d 01 04 00 00 00 7d 01";
    const O_OVIEW: &str = "03 00 6f 20 6f 76 69 65 77 00 00 00 05 02 04 00";
    const V_MOB: &str = "11 00 76 20 6d 6f 62 00 00 00 ff 00 04 01 01 00 00 00 7f 10";

    fn defs() -> Vec<VerbDef> {
        [SAY, KEYDOWN, V_CAT, V_HIDDEN, SETNUM, O_OVIEW, V_MOB]
            .iter()
            .map(|s| VerbDef::parse(&hex(s)).expect("captured 0x11 frame"))
            .collect()
    }

    #[test]
    fn verb_panel_groups_the_captured_verbs() {
        let defs = defs();
        let groups = verb_groups(&defs);
        let names: Vec<(&str, Vec<&str>)> = groups
            .iter()
            .map(|(c, ix)| {
                let names: Vec<&str> = ix.iter().map(|&i| defs[i].name.as_str()).collect();
                (c.as_str(), names)
            })
            .collect();
        // "Admin" sorts first; the categoryless verbs (say, .keydown, setnum,
        // o oview, v mob — definition order) land in "Misc" last; the hidden
        // "v hidden" never appears.
        assert_eq!(
            names,
            vec![
                ("Admin", vec!["v cat"]),
                ("Misc", vec!["say", ".keydown", "setnum", "o oview", "v mob"]),
            ]
        );
    }

    #[test]
    fn all_hidden_leaves_no_panel() {
        let defs = vec![VerbDef::parse(&hex(V_HIDDEN)).unwrap()];
        assert!(verb_groups(&defs).is_empty());
    }
}
