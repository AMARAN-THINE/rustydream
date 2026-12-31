//! What pages (`browse()`) and the client say to each other, whatever shows them.
use byond_skin::command::{url_decode, Kind};
use byond_skin::dmf::{parse_pair, Color, Elem};
use byond_skin::skin::{kind_of, Skin};

/// `[0xc001a2b]`: a page wants a picture out of the icon file with that number.
pub fn icon_ref(name: &str) -> Option<u32> {
    let n = u32::from_str_radix(name.strip_prefix("[0x")?.strip_suffix(']')?, 16).ok()?;
    (n >> 24 == 0x0c).then_some(n & 0xff_ffff)
}

/// The picture `?state=..&dir=..&movement=..&frame=..` of an icon file, as PNG.
pub fn icon_picture(icon: &byond_icons::Icon, query: &str) -> Option<Vec<u8>> {
    let get = |name| take_param(query, name).0;
    let (name, moving) = (get("state"), get("movement") == "true");
    let state = icon.states.iter().find(|s| s.name == name && s.movement == moving).or_else(|| icon.state(&name)).or_else(|| icon.state(""))?;
    let dir = crate::dmi_dir(get("dir").parse().unwrap_or(2), state.dirs);
    let f = icon.frame(state, dir, get("frame").parse::<u32>().unwrap_or(1).saturating_sub(1));
    let mut out = vec![];
    let mut png = png::Encoder::new(&mut out, f.width, f.height);
    png.set_color(png::ColorType::Rgba);
    png.set_depth(png::BitDepth::Eight);
    png.write_header().ok()?.write_image_data(&icon.crop(&f)).ok()?;
    Some(out)
}

/// The base name of an announced or wanted file; `None` if it is not one.
pub fn base_name(name: &str) -> Option<String> {
    let base = name.rsplit(['/', '\\']).next()?;
    let bad = base.is_empty() || base.starts_with('.') || base.len() > 255 || base.chars().any(char::is_control);
    (!bad).then(|| base.to_lowercase())
}

pub fn mime(name: &str) -> &'static str {
    match name.rsplit_once('.').map_or("", |n| n.1) {
        "html" | "htm" => "text/html; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "js" => "text/javascript; charset=utf-8",
        "json" => "application/json",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "gif" => "image/gif",
        "jpg" | "jpeg" => "image/jpeg",
        "webp" => "image/webp",
        "ttf" => "font/ttf",
        "otf" => "font/otf",
        "woff" => "font/woff",
        "woff2" => "font/woff2",
        "ogg" => "audio/ogg",
        "mp3" => "audio/mpeg",
        "wav" => "audio/wav",
        "txt" => "text/plain; charset=utf-8",
        _ => "application/octet-stream",
    }
}

/// A string as JavaScript source.
pub fn js_str(s: &str) -> String {
    let mut o = String::from("\"");
    for c in s.chars() {
        match c {
            '"' | '\\' => o.extend(['\\', c]),
            c if (c as u32) < 32 || matches!(c, '\u{7f}' | '\u{2028}' | '\u{2029}') => o.push_str(&format!("\\u{:04x}", c as u32)),
            c => o.push(c),
        }
    }
    o + "\""
}

/// `output(list2params(args), "ctl:function")` as a call. Only a plain path,
/// `Byond.__callbacks__[3]`, is taken for a function.
pub fn js_call(function: &str, args: &[String]) -> Option<String> {
    let ok = |c: char| c.is_ascii_alphanumeric() || "_$.[]".contains(c);
    (!function.is_empty() && function.chars().all(ok)).then(|| format!("{function}({});", args.join(",")))
}

/// The arguments in `output()` text. A name before `=` goes: the reference says
/// only that arguments are parted by `&` or `;` and URL-coded.
pub fn js_args(text: &str) -> Vec<String> {
    if text.is_empty() {
        return vec![];
    }
    text.split(['&', ';']).map(|a| js_str(&url_decode(a.split_once('=').map_or(a, |v| v.1)))).collect()
}

/// An attribute as `byond://winget` gives it to a page, ref:
/// `{skin}/control/browser/winset`.
pub fn js_value(e: &Elem, attr: &str, value: &str) -> String {
    let attr = attr.to_ascii_lowercase();
    if attr.ends_with("color") {
        let v = js_str(value);
        return match e.color(&attr) {
            Some(Color::Rgb(r, g, b)) => format!("{{\"value\":{v},\"isDefault\":false,\"red\":{r},\"green\":{g},\"blue\":{b},\"alpha\":255,\"css\":\"#{r:02x}{g:02x}{b:02x}\"}}"),
            _ => format!("{{\"value\":{v},\"isDefault\":true}}"),
        };
    }
    match (kind_of(&attr), parse_pair(value), value.parse::<f64>()) {
        (Kind::Bool, ..) => (value == "true").to_string(),
        (Kind::Pair, Some((x, y)), _) => format!("{{\"x\":{x},\"y\":{y}}}"),
        (Kind::Num, _, Ok(n)) if n.is_finite() => n.to_string(),
        _ => js_str(value),
    }
}

/// The skin does not say. A place or size there always is, and tgui reads its
/// `.x` unasked; what we do not know is zero.
pub fn js_unset(attr: &str) -> String {
    if kind_of(attr) == Kind::Pair { "{\"x\":0,\"y\":0}" } else { "null" }.to_string()
}

/// The object for the callback of a `byond://winget`.
pub fn js_winget(skin: &Skin, ids: &str, props: &str) -> String {
    let ids: Vec<&str> = ids.split([',', ';']).collect();
    let mut out = vec![];
    for id in &ids {
        let dot = if ids.len() > 1 { format!("{id}.") } else { String::new() };
        let Some(e) = skin.elem(id) else {
            let global = props.split([',', ';']).filter(|_| id.is_empty()).map(|p| (p, skin.winget("", p)));
            out.extend(global.map(|(p, v)| format!("{}:{}", js_str(p), js_str(&v))));
            continue;
        };
        let every = || e.attrs.iter().map(|a| a.0.as_str()).collect();
        let list: Vec<&str> = if props == "*" { every() } else { props.split([',', ';']).collect() };
        for p in list {
            let v = if p.eq_ignore_ascii_case("id") { Some(e.id.as_str()) } else { skin.get(id, p) };
            out.push(format!("{}:{}", js_str(&format!("{dot}{p}")), v.map_or_else(|| js_unset(p), |v| js_value(e, p, v))));
        }
    }
    format!("{{{}}}", out.join(","))
}

/// `?a=b`, `winset?..` and `winget?..` without `byond://` mean the same: so
/// browserOutput.js:1372 and, for long messages, tgui call the client.
pub fn own_link(url: &str) -> Option<String> {
    // The desktop's pages have a scheme of their own, Android's cannot.
    let rest = url.strip_prefix("byondrsc://127.0.0.1/").or_else(|| url.strip_prefix("https://127.0.0.1/"))?;
    ["?", "winset?", "winget?"].iter().any(|p| rest.starts_with(p)).then(|| format!("byond://{rest}"))
}

/// `name` split from `a=b&c=d` text of a `byond://` link, still coded.
pub fn take_param(query: &str, name: &str) -> (String, String) {
    let is = |p: &&str| p.split_once('=').is_some_and(|(k, _)| k.eq_ignore_ascii_case(name));
    let value = query.split('&').find(is).map_or(String::new(), |p| url_decode(&p[name.len() + 1..]));
    (value, query.split('&').filter(|p| !is(p)).collect::<Vec<_>>().join("&"))
}

/// The browser control a name means: a control of the skin, a pop-up, or for
/// no name the default browser.
pub fn browser_id(skin: &Skin, name: &str) -> Option<String> {
    let is = |id: &str| skin.elem(id).is_some_and(|e| e.kind().is_some_and(|k| k.eq_ignore_ascii_case("browser")));
    if name.is_empty() {
        let own = |s: &byond_skin::dmf::Set| s.elems.iter().find(|e| e.is_default() && e.kind().is_some_and(|k| k.eq_ignore_ascii_case("browser"))).map(|e| format!("{}.{}", s.id, e.id));
        return skin.sets.iter().find_map(own);
    }
    [name.to_string(), format!("{name}.browser")].iter().find(|id| is(id)).and_then(|id| skin.find(id))
}

/// The window of its own that control `id` is in, if it is not part of the main
/// window: `pda2_1` for `pda2_1.texto`.
pub fn floating(skin: &Skin, id: &str) -> Option<String> {
    let set = skin.set_named(id.split_once('.')?.0)?;
    let main = set.elems.iter().find(|e| e.kind().is_some_and(|k| k.eq_ignore_ascii_case("main")))?;
    let inside = |e: &Elem| ["left", "right"].iter().any(|a| e.get(a).is_some_and(|v| v.eq_ignore_ascii_case(&set.id)));
    let part = main.is_default() || main.bool("is-pane") == Some(true) || skin.sets.iter().any(|s| s.elems.iter().any(inside));
    (!part).then(|| set.id.clone())
}

/// The pictures have no name on the wire; their file names say enough.
pub fn button_label(e: &Elem) -> String {
    let picture = e.get("image").and_then(base_name).unwrap_or_default();
    if !e.text().is_empty() {
        return e.text().to_string();
    }
    let words = picture.split('.').next().unwrap_or("").replace('-', " ");
    let words = words.trim_end_matches(" button");
    words[..1.min(words.len())].to_uppercase() + words.get(1..).unwrap_or("")
}
