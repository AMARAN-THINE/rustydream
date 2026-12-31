//! Live check of browser pages: a small world shows pages in the real client,
//! and the DM code logs what their scripts send back. Skips without BYOND under
//! ~/ss13re/byond-linux or without Xvfb.

use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PORT: u16 = 53040;
const DM: &str = r##"
world/mob = /mob
var/mob/M
mob/Login()
    M = src
    spawn(15) script()
mob/verb/dotted(t as text)
    set name = ".dotted"
    world.log << "R verb [t]"
client/Topic(href, list/L, hsrc)
    world.log << "R [hsrc ? "obj" : "client"] [L["n"]]: [L["v"]]"
var/obj/O = new
proc/script()
    M << browse_rsc('sub/pic.png', "sub/Pic.png")
    M << browse_rsc('sub/late.js', "late.js")
    M << browse_rsc('sub/late.js', "../../escape.js")
    M << browse(replacetext(file2text("control.html"), "@REF@", "\ref[O]"), "window=page")
    winset(M, "page;popup", "is-visible=true")
    M << output(list2params(list("a b&c", "<\"é")), "page:from_dm")
    sleep(80) // a file nobody named is waited for 5 s
    M << browse(replacetext(file2text("popup.html"), "@REF@", "\ref[O]"), "window=pop;size=320x200")
    M << output("early", "pop.browser:from_dm")
    winset(M, "pop", "on-close=\".dotted closed\"")
    sleep(30)
    world.log << "R exists [winexists(M, "pop.browser")]"
    M << browse(null, "window=pop")
    sleep(5)
    world.log << "R gone [winexists(M, "pop")]"
    // As Goonstation's PDA: a window of the skin, copied.
    winclone(M, "pda", "pda_1")
    winset(M, "pda_1", "title=\"An assistant\"")
    M << browse("<html><body><a id='a' href='byond://?src=\ref[O];n=pda;v=pressed'>x</a><script>requestAnimationFrame(() => document.getElementById('a').click())</script></body></html>", "window=pda_1.texto")
    sleep(10)
    world.log << "R pda before [winget(M, "pda_1", "is-visible")]"
    winshow(M, "pda_1", 1)
    sleep(20)
    world.log << "R pda shown [winget(M, "pda_1", "is-visible")] [winget(M, "pda_1.texto", "size")]"
    M << browse(null, "window=pda_1")
    sleep(5)
    world.log << "R pda gone [winexists(M, "pda_1")]"
    world.log << "R end"
"##;
const DMF: &str = "window \"mainwindow\"\n\telem \"mainwindow\"\n\t\ttype = MAIN\n\t\tis-default = true\n\telem \"pregameBrowser\"\n\t\ttype = BROWSER\n\telem \"page\"\n\t\ttype = BROWSER\n\t\tis-visible = false\nwindow \"pda\"\n\telem \"pda\"\n\t\ttype = MAIN\n\t\tis-visible = false\n\t\tsize = 408x424\n\telem \"texto\"\n\t\ttype = BROWSER\n";

/// Reports go as `byond://?src=..;n=name;v=value`.
const CONTROL: &str = r##"<html><body><img id="i" src="pic.png"><script src="late.js"></script><script>
const tell = (n, v) => { location = 'byond://?src=@REF@;n=' + n + ';v=' + encodeURIComponent(v); };
function from_dm(a, b) { tell('output', a + '|' + b); }
tell('one', 1); tell('two', 2);
onload = async () => {
    tell('image', document.getElementById('i').naturalWidth);
    tell('script', window.late);
    location = 'byond://winset?command=' + encodeURIComponent('.dotted "from page"');
    location = 'byond://winset?id=page&text=' + encodeURIComponent('a;b "c"');
    tell('winget', (await BYOND.winget('page', 'text')).text);
    location = '?src=@REF@;n=relative;v=1';
    fetch('?src=@REF@;n=xhr;v=2');
    BYOND.topic({src: '@REF@', n: 'topic', v: 'x y'});
    const l = document.head.appendChild(document.createElement('link'));
    l.rel = 'preconnect'; l.href = 'http://127.0.0.1:LISTEN/';
    for (const u of ['http://127.0.0.1:LISTEN/', 'file:///etc/passwd', 'escape.js', 'etc/passwd'])
        tell('fetch ' + u.slice(0, 5), await fetch(u).then(r => r.text()).then(t => 'got ' + t.length, () => 'no'));
    new Image().src = 'http://127.0.0.1:LISTEN/i.png';
    try { new WebSocket('ws://127.0.0.1:LISTEN/'); } catch (e) {}
    location = 'http://127.0.0.1:LISTEN/top';
    location = 'file:///etc/passwd';
    setTimeout(() => tell('still', 'here'), 500);
};
</script></body></html>"##;
const POPUP: &str = r##"<html><head><title>Popup</title></head><body>
<form action="byond://"><input name="src" value="@REF@"><input name="n" value="form"><input name="v" value="a&b c"></form>
<script>function from_dm(a) { document.forms[0].submit(); location = 'byond://?src=@REF@;n=popup;v=' + a; }</script></body></html>"##;

struct Started(Child);
impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn pages_talk_to_the_server_and_to_nobody_else() {
    let bin = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("ss13re/byond-linux/byond/bin");
    if !bin.join("DreamMaker").is_file() || Command::new("Xvfb").arg("-help").stderr(Stdio::null()).status().is_err() {
        eprintln!("BYOND or Xvfb missing; skipping");
        return;
    }
    let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    listener.set_nonblocking(true).unwrap();
    let listen = listener.local_addr().unwrap().port().to_string();
    let dir = std::env::temp_dir().join(format!("live_browser_{}", std::process::id()));
    std::fs::create_dir_all(dir.join("sub")).unwrap();
    let control = CONTROL.replace("LISTEN", &listen);
    let files = [("t.dme", "#include \"t.dm\"\n#include \"s.dmf\"\n"), ("t.dm", DM), ("s.dmf", DMF), ("control.html", &control), ("popup.html", POPUP), ("sub/late.js", "window.late = 'ran';")];
    for (name, text) in files {
        std::fs::write(dir.join(name), text).unwrap();
    }
    let mut png = png::Encoder::new(std::fs::File::create(dir.join("sub/pic.png")).unwrap(), 5, 1);
    png.set_color(png::ColorType::Rgb);
    png.write_header().unwrap().write_image_data(&[9; 15]).unwrap();

    let byond = |exe: &str, args: &[&str]| {
        let mut c = Command::new(bin.join(exe));
        c.current_dir(&dir).args(args).env("LD_LIBRARY_PATH", &bin);
        c
    };
    let made = byond("DreamMaker", &["t.dme"]).output().unwrap();
    assert!(dir.join("t.dmb").is_file(), "{}", String::from_utf8_lossy(&made.stdout));
    let log = std::fs::File::create(dir.join("log")).unwrap();
    let _server = Started(byond("DreamDaemon", &["t.dmb", "-port", &PORT.to_string(), "-trusted"]).stdout(log.try_clone().unwrap()).stderr(log).spawn().unwrap());
    let _x = Started(Command::new("Xvfb").args([":93", "-screen", "0", "1000x800x24", "-nolisten", "tcp"]).stderr(Stdio::null()).spawn().unwrap());
    std::thread::sleep(Duration::from_secs(3));
    let mut client = Command::new(env!("CARGO_BIN_EXE_ss13-client"));
    client.args(["--join", &PORT.to_string()]).env("DISPLAY", ":93").env("GDK_BACKEND", "x11").env("GSK_RENDERER", "cairo").env("TMPDIR", &dir);
    let client = Started(client.stderr(Stdio::null()).spawn().unwrap());

    let start = Instant::now();
    let mut text = String::new();
    while start.elapsed() < Duration::from_secs(40) && !text.contains("R end") {
        std::thread::sleep(Duration::from_millis(300));
        text = String::from_utf8_lossy(&std::fs::read(dir.join("log")).unwrap()).into_owned();
    }
    drop(client);
    let got: Vec<&str> = text.lines().filter_map(|l| l.split_once("R ")).map(|l| l.1).collect();
    println!("{got:#?}");
    let expected = [
        "obj one: 1", "obj two: 2", "obj output: a b&c|<\"é", "obj image: 5", "obj script: ran", "verb from page", "obj winget: a;b \"c\"", "obj topic: x y", "obj relative: 1", "obj xhr: 2",
        "obj fetch http:: no", "obj fetch file:: no", "obj fetch escap: got 20", "obj fetch etc/p: no", "obj still: here",
        "obj form: a&b c", "obj popup: early", "exists BROWSER", "gone ", "pda before false", "obj pda: pressed", "pda shown true 408x424", "pda gone ", "end",
    ];
    for e in expected {
        assert!(got.contains(&e), "missing {e:?} in\n{text}");
    }
    let at = |s: &str| got.iter().position(|g| *g == s);
    assert!(at("obj one: 1") < at("obj two: 2"));
    assert!(listener.accept().is_err(), "a page reached the network");
    let _ = std::fs::remove_dir_all(&dir);
}
