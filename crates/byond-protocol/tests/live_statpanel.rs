//! Live check of the status panel: a small world shows random rows, new ones on every tick, and
//! says what they are; our panel must show the same. Then other tabs, and clicks on rows.
//! Skips without BYOND under ~/ss13re/byond-linux.

use byond_protocol::command::kind;
use byond_protocol::driver::{Event, GameSession};
use byond_protocol::statpanel::{number, verb_tabs, Panel, Value, SELECT};
use std::collections::HashMap;
use std::process::{Child, Command, Stdio};
use std::time::{Duration, Instant};

const PORT: u16 = 53042;
const STATES: usize = 40;
const DM: &str = r##"
world/maxx = 5
world/maxy = 5
world/fps = 20
world/mob = /mob
var/state = 0
var/obj/thing/O = new
obj/thing
    name = "Thing"
turf
    name = "floor"
atom/Click(location, control, params)
    world << "R click [src] loc=[location] control=[control] [params]"
atom/DblClick(location, control, params)
    world << "R double [src] loc=[location] control=[control] [params]"
mob/Login()
    loc = locate(3,3,1)
client/verb/plain()
    world << "R verb plain"
client/verb/sorted()
    set category = "Things"
client/verb/secret()
    set hidden = 1
client/verb/nowhere()
    set category = null
mob/Stat()
    if(statpanel("Rows"))
        state++
        var/list/said = list("state=[state]")
        stat("state", state)
        for(var/i in 1 to rand(0, 9))
            var/n = pick("", "a", "b", "c", "d")
            var/v = pick(1, 2.5, "x", "y")
            stat(n, v)
            said += "[n]=[v]"
        src << "R rows [jointext(said, "|")]"
    if(statpanel("Atoms"))
        stat("obj", O)
        stat("mob", src)
        stat("turf", loc)
        stat("area", loc.loc)
        stat(null, O)
        stat("number", 1234567)
        world << "R statpanel [client.statpanel]"
"##;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

struct Game {
    gs: GameSession,
    panel: Panel,
    said: Vec<String>,
    names: HashMap<u32, String>,
}

impl Game {
    /// Look at what comes in until `done`, at most `secs`.
    fn until(&mut self, secs: u64, mut done: impl FnMut(&Game) -> bool) -> bool {
        let end = Instant::now() + Duration::from_secs(secs);
        while Instant::now() < end {
            for e in self.gs.poll() {
                match e {
                    Event::Output(s) => self.said.extend(s.strip_prefix("R ").map(|s| s.trim_end().to_string())),
                    Event::Datum(d) => drop(self.names.insert(d.reference, d.name.clone())),
                    Event::Stat(f) => drop(self.panel.apply(&f)),
                    _ => continue,
                }
                if done(self) {
                    return true;
                }
            }
            std::thread::sleep(Duration::from_millis(2));
        }
        false
    }

    fn rows(&self) -> String {
        let value = |v: &Value| match v {
            Value::Text(t) => t.clone(),
            Value::Num(n) => number(*n),
            v => format!("{v:?}"),
        };
        self.panel.rows.iter().map(|r| format!("{}={}", r.name, value(&r.value))).collect::<Vec<_>>().join("|")
    }
}

#[test]
fn the_panel_shows_what_stat_said() {
    let bin = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("ss13re/byond-linux/byond/bin");
    if !bin.join("DreamMaker").is_file() {
        eprintln!("BYOND missing; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("live_statpanel_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("t.dme"), DM).unwrap();
    let run = |exe: &str, args: &[&str]| {
        let mut c = Command::new(bin.join(exe));
        c.args(args).current_dir(&dir).env("LD_LIBRARY_PATH", &bin).stdout(Stdio::null()).stderr(Stdio::null());
        c.spawn().unwrap()
    };
    assert!(run("DreamMaker", &["t.dme"]).wait().unwrap().success());
    let _server = Server(run("DreamDaemon", &["t.dmb", "-port", &PORT.to_string(), "-trusted"]));
    std::thread::sleep(Duration::from_secs(2));

    let mut gs = GameSession::connect(([127, 0, 0, 1], PORT).into(), b"").unwrap();
    gs.ready().unwrap();
    let first = gs.post_ready_handshake(100);
    let mut g = Game { gs, panel: Panel::default(), said: vec![], names: HashMap::new() };
    for e in first {
        match e {
            Event::Stat(f) => drop(g.panel.apply(&f)),
            Event::Output(s) => g.said.extend(s.strip_prefix("R ").map(|s| s.trim_end().to_string())),
            Event::Datum(d) => drop(g.names.insert(d.reference, d.name.clone())),
            _ => {}
        }
    }

    // What the server said and what we show carry the same number.
    let mut shown: HashMap<String, String> = HashMap::new();
    g.until(60, |g| {
        let rows = g.rows();
        shown.insert(rows.split('|').next().unwrap_or("").to_string(), rows);
        shown.len() > STATES
    });
    let said: HashMap<&str, &str> = g.said.iter().filter_map(|l| l.strip_prefix("rows ")).map(|l| (l.split('|').next().unwrap(), l)).collect();
    let both: Vec<_> = shown.iter().filter_map(|(n, s)| Some((*said.get(n.as_str())?, s.as_str()))).collect();
    println!("{} states compared", both.len());
    assert!(both.len() >= STATES - 5, "{} of {STATES}: {:?} {shown:?}", both.len(), g.said);
    both.iter().for_each(|(said, shown)| assert_eq!(said, shown));

    // Another tab.
    assert_eq!(g.panel.tabs, ["Rows", "Atoms"]);
    let ask = g.panel.select(1);
    g.gs.send_raw(SELECT, &ask).unwrap();
    assert!(g.until(10, |g| g.panel.rows.len() == 6 && g.said.iter().any(|l| l == "statpanel Atoms")), "{:?} {:?}", g.panel, g.said);
    assert_eq!(g.panel.rows[5].value, Value::Num(1234567.0));
    let names: Vec<_> = g.panel.rows.iter().filter_map(|r| if let Value::Atom { appearance, .. } = r.value { g.names.get(&appearance).cloned() } else { None }).collect();
    println!("{names:?} {:?}", g.panel.rows);
    let clicks: Vec<_> = (0..6).map(|i| g.panel.click(i, if i == 4 { kind::DBL_CLICK } else { kind::CLICK }, "infowindow.info", "left=1;button=left")).collect();
    assert_eq!(clicks.iter().map(Option::is_some).collect::<Vec<_>>(), [true, true, true, false, true, false]);
    clicks.iter().flatten().for_each(|c| g.gs.send_command(c).unwrap());
    g.until(5, |g| g.said.iter().any(|l| l.starts_with("double")));
    let clicked: Vec<_> = g.said.iter().filter(|l| l.starts_with("click") || l.starts_with("double")).collect();
    println!("{clicked:#?}");
    let tail = "loc=Atoms control=infowindow.info left=1;button=left";
    assert_eq!(*clicked[0], format!("click Thing {tail}"));
    assert!(clicked[1].starts_with("click Guest-") && clicked[1].ends_with(tail), "{clicked:?}");
    assert_eq!(*clicked[2], format!("click the floor {tail}"));
    assert_eq!(*clicked[3], format!("double Thing {tail}"));
    assert_eq!(names, ["Thing", clicked[1].split(' ').nth(1).unwrap(), "floor", "area", "Thing"]);

    // Verbs have tabs of ours after those; the server leaves us there, and lets us come back.
    let tabs: Vec<_> = verb_tabs(&g.gs.my_verbs()).into_iter().map(|(t, v)| (t, v.iter().map(|v| v.name.clone()).collect::<Vec<_>>())).collect();
    assert_eq!(tabs, [("Commands".to_string(), vec!["plain".to_string()]), ("Things".to_string(), vec!["sorted".to_string()])]);
    let ask = g.panel.select(2);
    g.gs.send_raw(SELECT, &ask).unwrap();
    g.until(2, |_| false);
    assert!(g.panel.on_verbs() && g.panel.rows.is_empty(), "{:?}", g.panel);
    let ask = g.panel.select(0);
    g.gs.send_raw(SELECT, &ask).unwrap();
    assert!(g.until(10, |g| g.panel.rows.first().is_some_and(|r| r.name == "state")), "{:?}", g.panel);
    let _ = std::fs::remove_dir_all(&dir);
}
