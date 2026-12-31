//! What leaves the game's window: pictures of the map, and web links.
use gtk4::{gdk, gio, glib, prelude::*};
use std::cell::Cell;
use std::path::{Path, PathBuf};

/// `.screenshot auto`: a new file in the player's pictures. `.screenshot`: ask where.
pub fn screenshot(window: &gtk4::Window, picture: Option<gdk::Texture>, auto: bool, say: impl Fn(String) + 'static) {
    let Some(picture) = picture else { return say("There is no picture of the map yet.".into()) };
    // Now: the next step may be a moment later than the key.
    let mut d = gdk::TextureDownloader::new(&picture);
    d.set_format(gdk::MemoryFormat::R8g8b8a8);
    let (rgba, stride) = d.download_bytes();
    let (w, h) = (picture.width() as u32, picture.height() as u32);
    let save = move |to: PathBuf| {
        glib::spawn_future_local(async move {
            let shown = to.display().to_string();
            // Packing takes a while; the game goes on.
            match gio::spawn_blocking(move || write(&to, &rgba, stride, w, h)).await {
                Ok(Ok(())) => say(format!("Saved {shown}")),
                Ok(Err(e)) => say(format!("{shown} could not be saved: {e}")),
                Err(_) => say(format!("{shown} could not be saved.")),
            }
        });
    };
    let name = glib::DateTime::now_local().and_then(|t| t.format("%Y-%m-%d %H.%M.%S")).map_or("map".into(), |t| t.to_string());
    // In a sandbox the launcher says where: nothing else gets out of it.
    let folder = std::env::var_os("SS13_PICTURES").map_or_else(|| glib::user_special_dir(glib::UserDirectory::Pictures).unwrap_or_else(glib::home_dir).join("ss13"), PathBuf::from);
    if auto {
        return save(unused(&folder, &name));
    }
    let dialog = gtk4::FileDialog::builder().title("Save screenshot").initial_name(format!("{name}.png")).initial_folder(&gio::File::for_path(&folder)).build();
    dialog.save(Some(window), gio::Cancellable::NONE, move |to| {
        if let Some(to) = to.ok().and_then(|f| f.path()) {
            save(to);
        }
    });
}

/// Two in one second are two files.
fn unused(folder: &Path, name: &str) -> PathBuf {
    (1..).map(|n| folder.join(if n == 1 { format!("{name}.png") } else { format!("{name} ({n}).png") })).find(|p| !p.exists()).expect("some number is free")
}

fn write(to: &Path, rgba: &[u8], stride: usize, w: u32, h: u32) -> Result<(), Box<dyn std::error::Error + Send + Sync>> {
    if let Some(folder) = to.parent() {
        std::fs::create_dir_all(folder)?;
    }
    // The map covers all there is behind it.
    let rgb: Vec<u8> = rgba.chunks(stride).take(h as usize).flat_map(|row| row[..w as usize * 4].chunks_exact(4).flat_map(|p| [p[0], p[1], p[2]])).collect();
    let mut png = png::Encoder::new(std::io::BufWriter::new(std::fs::File::create(to)?), w, h);
    png.set_color(png::ColorType::Rgb);
    png.set_depth(png::BitDepth::Eight);
    let mut out = png.write_header()?;
    out.write_image_data(&rgb)?;
    Ok(out.finish()?)
}

/// Only web pages; not files, programs or other servers.
fn is_web(url: &str) -> bool {
    let l = url.to_ascii_lowercase();
    (l.starts_with("https://") || l.starts_with("http://")) && url.len() < 2000 && !url.chars().any(|c| c.is_control() || c.is_whitespace())
}

thread_local! {
    static ASKING: Cell<bool> = const { Cell::new(false) };
}

/// The server can send these by itself, so the player is asked, one at a time.
pub fn link(window: &gtk4::Window, url: &str) {
    if !is_web(url) || ASKING.replace(true) {
        return eprintln!("link not opened: {url:.200}");
    }
    let dialog = gtk4::AlertDialog::builder().modal(true).message("Open this page in your browser?").detail(url).buttons(["Cancel", "Open"]).cancel_button(0).default_button(1).build();
    let (parent, url) = (window.clone(), url.to_string());
    dialog.choose(Some(window), gio::Cancellable::NONE, move |answer| {
        ASKING.set(false);
        if answer != Ok(1) {
            return;
        }
        // A sandboxed game can not start a browser: it hands the address to its launcher.
        if let Some(to) = std::env::var_os("SS13_LINKS") {
            use std::io::Write;
            let sent = std::fs::OpenOptions::new().append(true).open(to).and_then(|mut f| writeln!(f, "{url}"));
            sent.unwrap_or_else(|e| eprintln!("link: {e}"));
        } else {
            gtk4::UriLauncher::new(&url).launch(Some(&parent), gio::Cancellable::NONE, |r| {
                if let Err(e) = r {
                    eprintln!("link: {e}");
                }
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_web_pages_are_links() {
        assert!(is_web("https://wiki.ss13.co/Pods") && is_web("HTTP://a.b/?x=1&y=2"));
        for bad in ["byond://1.2.3.4:5", "file:///etc/passwd", "javascript:alert(1)", "https://a b", "https://a\nb", ""] {
            assert!(!is_web(bad), "{bad}");
        }
    }

    #[test]
    fn a_picture_is_written_without_the_padding() {
        let to = std::env::temp_dir().join(format!("ss13-shot-{}", std::process::id()));
        let file = to.join("a.png");
        // 2x2, with 4 bytes of padding a line.
        let px = [1, 2, 3, 255, 4, 5, 6, 255, 9, 9, 9, 9, 7, 8, 9, 0, 10, 11, 12, 255, 9, 9, 9, 9];
        write(&file, &px, 12, 2, 2).unwrap();
        let mut r = png::Decoder::new(std::io::BufReader::new(std::fs::File::open(&file).unwrap())).read_info().unwrap();
        let mut got = vec![0; 12];
        r.next_frame(&mut got).unwrap();
        assert_eq!(got, [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]);
        assert_eq!(unused(&to, "a"), to.join("a (2).png"));
        std::fs::remove_dir_all(to).unwrap();
    }
}
