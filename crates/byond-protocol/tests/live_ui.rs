//! Live check of the interface replies: a small world asks, our client answers
//! with the builders of `ui`, and the DM code prints the value it received.
//! Skips without BYOND under ~/ss13re/byond-linux.

use byond_protocol::command::accepts;
use byond_protocol::driver::{Event, GameSession};
use byond_protocol::rsc::{rsc_ack, RscAnnounce, RscData};
use byond_protocol::ui::{self, Frame, Value};
use std::process::{Child, Command, Stdio};
use std::time::Duration;

const PORT: u16 = 53020;
const DM: &str = r##"
world/maxx = 5
world/maxy = 5
world/maxz = 1
world/mob = /mob
var/mob/M
mob/Login()
    loc = locate(3,3,1)
    M = src
    spawn(15) script()
mob/Move()
    . = ..()
    world << "R moved [x],[y]"
client/Topic(href, list/L, hsrc)
    world << "R client topic [href]"
    ..()
obj/thing/Topic(href, list/L)
    world << "R obj topic [L["a"]] [L["b"]] [usr == M]"
proc/T(w, x)
    world << "R [w]=[x]:[isnum(x) ? "num" : istext(x) ? "text" : isnull(x) ? "null" : ismob(x) ? "mob" : isturf(x) ? "turf" : "other"]"
proc/script()
    var/list/L = list("one", M, 2.5, locate(2,2,1), "two")
    T("winget", winget(M, "mainwindow", "pos"))
    var/list/P = params2list(winget(M, "mainwindow", "pos;size"))
    T("winget list", P["size"])
    T("winexists", winexists(M, "mainwindow"))
    T("alert", alert(M, "m", "t", "A", "B"))
    T("text", input(M, "m", "t", "d") as text)
    T("num", input(M, "m", "t", 5) as num)
    T("message", input(M, "m", "t") as message)
    T("cancel", input(M, "m", "t") as null|text)
    for(var/i in 1 to 5)
        T("choice [i]", input(M, "m", "t") as null|anything in L)
    var/obj/thing/O = new
    M << link("byond://?src=\ref[O];a=x%20y%26;b=2")
    M << browse_rsc('a.txt', "named.txt")
    M << browse_rsc('b.txt', "second.txt")
    sleep(20)
    world << "R go"
"##;

struct Server(Child);
impl Drop for Server {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

#[test]
fn the_server_gets_our_answers() {
    let bin = std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join("ss13re/byond-linux/byond/bin");
    if !bin.join("DreamMaker").is_file() {
        eprintln!("BYOND missing; skipping");
        return;
    }
    let dir = std::env::temp_dir().join(format!("live_ui_{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    for (name, text) in [("t.dme", "#include \"t.dm\"\n"), ("t.dm", DM), ("a.txt", "file a"), ("b.txt", "file number b")] {
        std::fs::write(dir.join(name), text).unwrap();
    }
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
    let mut events = gs.drain(400);
    events.extend(gs.post_ready_handshake(300));
    let (mut got, mut files, mut wanted) = (vec![], vec![], vec![]);
    let mut names: Vec<String> = vec![];
    let mut prompt = 0;
    for _ in 0..100 {
        for e in std::mem::take(&mut events) {
            let mut answers = vec![];
            match e {
                Event::Output(s) => got.extend(s.strip_prefix("R ").map(|s| s.trim_end().to_string())),
                Event::Ui(Frame::Winget { params, id, .. }) => answers.push(ui::winget_reply(id, if params == "pos" { "1,2" } else { "pos=1%2c2;size=640x480" })),
                Event::Ui(Frame::Winexists { id, .. }) => answers.push(ui::winget_reply(id, "MAIN")),
                Event::Ui(Frame::Alert(a)) => answers.push(ui::alert_reply(a.id, &a.buttons[1])),
                Event::Ui(Frame::Prompt(p)) => {
                    prompt = p.id;
                    let typed = if p.accepts(accepts::NUM) { Some("2.5") } else { Some("a \"b\"\nc é").filter(|_| !p.accepts(accepts::NULL)) };
                    if !p.is_list() {
                        answers.push(p.answer(typed).unwrap());
                    } else if names.is_empty() {
                        answers.push(ui::choices_request(p.id, "", 0));
                    } else {
                        answers.push(ui::choice_lookup(p.id, &names.remove(0)));
                    }
                }
                Event::Ui(Frame::Choices(c)) => {
                    assert_eq!((c.len(), c[0].as_str(), c[4].as_str()), (5, "one", "two"));
                    names = c;
                    answers.push(ui::choice_lookup(prompt, &names.remove(0)));
                }
                Event::Ui(Frame::Choice(v, _)) => {
                    assert_ne!(v, Value::Null);
                    answers.push(ui::prompt_reply(prompt, &v));
                }
                Event::Ui(Frame::Link(url)) => answers.push(ui::topic(ui::topic_query(&url).unwrap())),
                Event::Ui(Frame::Resource { id, name }) => {
                    if wanted.is_empty() && files.is_empty() {
                        answers.push(ui::resource_request(id));
                    }
                    wanted.push((id, name));
                }
                Event::Unknown { type_: 0x9f, payload } => {
                    if let Some(a) = RscAnnounce::parse(&payload) {
                        assert_eq!(ui::file_is_plain(&payload), Some(true));
                        assert_eq!(ui::FileAction::parse(a.action), Some(ui::FileAction::Load));
                        answers.push((0x9f, rsc_ack(a.key)));
                    } else {
                        files.push(String::from_utf8_lossy(RscData::parse(&payload).unwrap().payload).into_owned());
                        wanted.remove(0);
                        answers.extend(wanted.first().map(|w| ui::resource_request(w.0)));
                    }
                }
                _ => {}
            }
            for (t, p) in answers {
                gs.send_raw(t, &p).unwrap();
            }
        }
        if got.last().is_some_and(|l| l == "go") {
            gs.send_move(1).unwrap();
        }
        if got.last().is_some_and(|l| l.starts_with("moved") && got.contains(&"go".to_string())) {
            break;
        }
        events = gs.drain(150);
    }
    println!("{got:#?}\n{files:?}");
    let _ = std::fs::remove_dir_all(&dir);
    let want = [
        "winget=1,2:text", "winget list=640x480:text", "winexists=MAIN:text", "alert=B:text", "text=a \"b\"\nc é:text", "num=2.5:num",
        "message=a \"b\"\nc é:text", "cancel=:null", "choice 1=one:text",
    ];
    assert_eq!(got[..9], want);
    assert!(got[9].starts_with("choice 2=Guest-") && got[9].ends_with(":mob"));
    assert_eq!(got[10..13], ["choice 3=2.5:num", "choice 4=the turf:turf", "choice 5=two:text"]);
    assert!(got[13].starts_with("client topic src=[0x2") && got[13].ends_with("];a=x%20y%26;b=2"));
    assert_eq!(got[14], "obj topic x y& 2 1");
    assert_eq!(files, ["file a", "file number b"]);
    // Fetching a resource by id leaves movement working.
    assert_eq!(got.last().unwrap(), "moved 3,4");
}
