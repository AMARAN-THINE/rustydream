//! Checks against the real goonstation/interface/skin.dmf and the winsets the
//! Goonstation code sends. DM strings are written here as DM has them after
//! its own unescaping, `[id]` filled in.
use byond_skin::command::*;
use byond_skin::dmf::*;
use byond_skin::macros::{Combo, Keys, Mods};
use byond_skin::skin::{Ctx, Effect, Skin};

fn read(path: &str) -> String {
    let p = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../..").join(path);
    std::fs::read_to_string(&p).unwrap_or_else(|e| panic!("{}: {e}", p.display()))
}
fn text() -> String {
    read("goonstation/interface/skin.dmf")
}
fn skin() -> Skin {
    Skin::new(Dmf::parse(&text()).unwrap())
}
fn run(s: &mut Skin, c: &str) -> Vec<Effect> {
    s.run(c, &Ctx::default())
}
fn verb(s: &str) -> Effect {
    Effect::ServerVerb(s.into())
}
fn set(id: &str, attr: &str, value: &str) -> Effect {
    Effect::Set { id: id.into(), attr: attr.into(), value: value.into() }
}
const NONE: Mods = Mods { shift: false, ctrl: false, alt: false };
const CTRL: Mods = Mods { ctrl: true, ..NONE };
const SHIFT: Mods = Mods { shift: true, ..NONE };

/// Walk the file's lines and the parsed tree side by side: every line must be
/// accounted for, in order, and re-escaping a value must give the file's text.
fn account(text: &str) -> (usize, usize, usize) {
    let dmf = Dmf::parse(text).unwrap();
    let mut sets = dmf.sets.iter();
    let (mut elems, mut attrs) = ([].iter(), [].iter());
    let mut n = (0, 0, 0);
    for (i, l) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
        let at = i + 1;
        if let Some(a) = l.strip_prefix("\t\t") {
            let (name, raw) = a.split_once('=').unwrap();
            let (name, raw) = (name.trim(), raw.trim());
            let (got, value): &(String, String) = attrs.next().unwrap_or_else(|| panic!("line {at} lost"));
            assert_eq!(got, name, "line {at}");
            let again = match raw.as_bytes()[0] {
                b'"' => format!("\"{}\"", escape(value)),
                b'\'' => format!("'{}'", escape(value)),
                _ => value.clone(),
            };
            assert_eq!(again, raw, "line {at}");
            n.2 += 1;
        } else {
            assert_eq!(attrs.next(), None, "extra attribute before line {at}");
            let id = l.split('"').nth(1).unwrap_or("");
            if l.starts_with('\t') {
                let e: &Elem = elems.next().unwrap_or_else(|| panic!("line {at} lost"));
                assert_eq!((e.id.as_str(), e.line), (id, at));
                attrs = e.attrs.iter();
                n.1 += 1;
            } else {
                assert_eq!(elems.next(), None, "extra elem before line {at}");
                let s = sets.next().unwrap();
                assert_eq!(s.id, id, "line {at}");
                elems = s.elems.iter();
                n.0 += 1;
            }
        }
    }
    assert!(attrs.next().is_none() && elems.next().is_none() && sets.next().is_none());
    n
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn whole_files_without_loss() {
    let t = text();
    // Sets, elems, attributes and blank lines add up to the file (counts from grep).
    assert_eq!(account(&t), (19, 147, 1026));
    assert_eq!(19 + 147 + 1026 + t.lines().filter(|l| l.trim().is_empty()).count(), t.lines().count());
    account(&read("byond-win/byond/cfg/byond.dmf"));
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn typed_getters() {
    let s = skin();
    let m = s.elem("mainwindow").unwrap();
    assert_eq!((m.kind(), m.pos(), m.size()), (Some("MAIN"), Some((281, 0)), Some((640, 418))));
    assert!(m.is_default() && m.is_visible() && m.anchor1().is_none());
    assert_eq!(s.elem("say-input").unwrap().anchor2(), Some((96, 47)));
    assert_eq!(s.elem("joinmenu").unwrap().pos(), Some((281, -40)));
    assert_eq!(s.elem("rpanewindow").unwrap().num("splitter"), Some(23.0));
    assert_eq!(s.elem("browser").unwrap().color("background-color"), Some(Color::Rgb(255, 255, 255)));
    assert_eq!(s.elem("restart").unwrap().color("background-color"), Some(Color::Rgb(0xb8, 0x0e, 0x12)));
    assert_eq!(s.elem("blank-map").unwrap().color("background-color"), Some(Color::None));
    assert_eq!(s.elem("button_observe").unwrap().get("image"), Some("icons\\ui\\observe.png"));
    assert_eq!(s.elem(":map").unwrap().id, "map");
    assert_eq!(s.elem("menu.screenshot").unwrap().menu_label(), ("&Quick screenshot", Some("F2")));
    assert_eq!(s.elem("say-input").unwrap().command(), "");
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn keys_with_the_real_macros() {
    let s = skin();
    let m = s.macro_set("mainwindow").unwrap();
    let mut k = Keys::default();
    assert_eq!(k.press(m, "W", NONE), [".keydown \"W\""]);
    assert!(k.press(m, "w", NONE).is_empty() && k.press(m, "W", SHIFT).is_empty(), "auto-repeat");
    assert_eq!(k.press(m, "Shift", SHIFT), [".keydown \"Shift\""]);
    assert_eq!(k.press(m, "5", SHIFT), [".keydown \"5\""]);
    assert_eq!(k.release(m, "W", SHIFT), [".keyup \"W\""]);
    // Specific macros win over Any for the press; the release is Any+UP's.
    assert_eq!(k.press(m, "o", NONE), ["ooc"]);
    assert_eq!(k.release(m, "o", NONE), [".keyup \"o\""]);
    assert_eq!(k.press(m, "T", CTRL), ["asay"]);
    assert!(k.press(m, ";", NONE)[0].contains(".init_radiosay"));
    assert_eq!(k.held(), ["Shift", "5", "T", ";"]);
    assert_eq!(k.focus_lost(m), [".keyup \"Shift\"", ".keyup \"5\"", ".keyup \"T\"", ".keyup \";\""]);
    assert!(k.focus_lost(m).is_empty());
    assert_eq!(k.press(m, "W", NONE).len(), 1, "a new press after focus loss");
    k.any_with_specific = true;
    assert_eq!(k.press(m, "O", NONE), ["ooc", ".keydown \"O\""]);
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn macro_names_and_rep() {
    let c = |n: &str| Combo::parse(n).map(|c| (c.key, c.mods, c.up, c.rep));
    let f = false;
    assert_eq!(c("T"), Some(("t".into(), NONE, f, f)));
    assert_eq!(c("CTRL+T"), Some(("t".into(), CTRL, f, f)));
    assert_eq!(c("Return+UP"), Some(("return".into(), NONE, true, f)));
    assert_eq!(c("north+rep+ctrl"), Some(("north".into(), CTRL, f, true)));
    assert_eq!(c("Alt+Shift+F1").unwrap().1, Mods { shift: true, alt: true, ctrl: false });
    assert_eq!(c("Shift"), Some(("shift".into(), NONE, f, f)));
    assert_eq!((c("+").unwrap().0, c("CTRL++").unwrap().0), ("+".into(), "+".into()));
    assert_eq!(c("CTRL T"), c("CTRL+T"));
    assert!(c("").is_none() && c("  ").is_none());
    // The default skin moves with +REP macros.
    let d = Dmf::parse(&read("byond-win/byond/cfg/byond.dmf")).unwrap();
    let mut k = Keys::default();
    for _ in 0..3 {
        assert_eq!(k.press(&d.sets[0], "North", NONE), [".north"]);
    }
    assert!(k.release(&d.sets[0], "North", NONE).is_empty());
    assert_eq!(k.press(&d.sets[0], "F2", SHIFT), [".screenshot"]);
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn every_command_in_the_skin() {
    let s = skin();
    let (mut client, mut verbs, mut winsets) = (vec![], 0, 0);
    let mut unknown = vec![];
    for e in s.sets.iter().flat_map(|s| &s.elems) {
        for (_, v) in e.attrs.iter().filter(|(n, _)| n == "command" || n.starts_with("on-")) {
            for line in split(v) {
                match classify(line) {
                    Command::ServerVerb(_) => verbs += 1,
                    Command::Client(ClientCommand::Winset(a)) => {
                        winsets += 1;
                        let mut params = vec![];
                        for i in parse_winset(&a) {
                            match i {
                                Item::Set(p) => params.push(p),
                                Item::If { test, yes, no, .. } => params.extend([vec![test], yes, no].concat()),
                            }
                        }
                        // As many as the line has `name=`: nothing was skipped.
                        let eq = a.as_bytes().windows(2).filter(|w| w[1] == b'=' && w[0].is_ascii_alphabetic()).count();
                        assert_eq!(params.len(), eq, "{a}");
                        for p in params {
                            let control = p.key.rsplit_once('.').map(|k| k.0);
                            unknown.extend(control.filter(|c| s.elem(c).is_none()).map(str::to_string));
                        }
                    }
                    Command::Client(c) => client.push(c),
                }
            }
        }
    }
    println!("{winsets} .winset, {verbs} verbs, others {client:?}");
    let out = |t: &str| ClientCommand::Output { control: "browseroutput".into(), function: Some("output".into()), text: t.into() };
    use ClientCommand::*;
    assert_eq!(client, [Reconnect, out("Reconnecting..."), Screenshot { auto: true }, out("Screenshot taken"), Screenshot { auto: false }, Prompt, Quit]);
    assert_eq!(winsets, text().matches(".winset").count());
    // Controls skin.dmf names but does not have: made later by .init_say and
    // friends, except macrobutton, which exists nowhere.
    unknown.sort();
    unknown.dedup();
    assert_eq!(unknown, ["emotewindow", "emotewindow.say-input", "macrobutton", "radiosaywindow", "radiosaywindow.say-input", "saywindow", "saywindow.say-input", "whisperwindow", "whisperwindow.say-input"]);
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn winset_syntax() {
    let p = |k: &str, v: &str| Param { key: k.into(), value: v.into() };
    let s = skin();
    let Command::Client(ClientCommand::Winset(a)) = classify(s.elem("saybutton").unwrap().command()) else { panic!() };
    let test = p("saybutton.is-checked", "true");
    let yes = vec![p("input.command", "!say \""), p("macrobutton.is-checked", "false")];
    assert_eq!(parse_winset(&a), [Item::If { test, negated: false, yes, no: vec![p("input.command", "testverb")] }]);
    // The examples of the reference.
    let i = parse_winset(r#""b.is-checked!=false ? w.background-color=#f00 w.x=1 : w.background-color=none; q.y=2""#);
    let no = vec![p("w.background-color", "none")];
    assert_eq!(i, [Item::If { test: p("b.is-checked", "false"), negated: true, yes: vec![p("w.background-color", "#f00"), p("w.x", "1")], no }, Item::Set(p("q.y", "2"))]);
    // One properly escaped argument.
    assert_eq!(parse_winset(r#""a.text=\"x; \\\"y\\\"\";b.c=1""#), [Item::Set(p("a.text", "x; \"y\"")), Item::Set(p("b.c", "1"))]);
    // Server side: list2params text, `?` and `:` are plain, quotes and files.
    assert_eq!(parse_params("title=My+%22box%22&on-close=.x%3b&u=http://a?b"), [p("title", "My \"box\""), p("on-close", ".x;"), p("u", "http://a?b")]);
    assert_eq!(parse_params("a.menu='';b=\"1 + 1\""), [p("a.menu", ""), p("b", "1 + 1")]);
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn conditions_follow_the_state() {
    let mut s = skin();
    let tab = s.elem("base_macro.Tab").unwrap().command().to_string();
    assert_eq!(run(&mut s, &tab), [set("mainwindow.input", "focus", "true")]);
    assert_eq!(run(&mut s, &tab), [set("mainwindow.input", "focus", "false"), set("mapwindow.map", "focus", "true")]);
    assert_eq!(s.winget("", "focus"), "mapwindow.map");
    // infowindow on-hide, with the browser button hidden and then shown.
    let hide = s.elem("info").unwrap().get("on-hide").unwrap().to_string();
    let e = run(&mut s, &hide);
    assert_eq!(e.len(), 5, "{e:?}");
    assert_eq!(e[4], set("rpane.rpanewindow", "left", ""));
    s.set("rpane.browseb", "is-visible", "1");
    let e = run(&mut s, &hide);
    assert_eq!(e[1..], [set("rpane.textb", "is-checked", "false"), set("rpane.browseb", "is-checked", "true"), set("rpane.rpanewindow", "left", "browserwindow")]);
}

/// create_input_window("saywindow", ..), skin_input_box.dm:14-31, then using it.
#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn say_window_from_start_to_finish() {
    let mut s = skin();
    assert!(s.winclone("input_box_macro", "persist_saywindow_macro") && s.winclone("input_box", "saywindow"));
    s.winset("saywindow_macro_returnup", r#"parent=persist_saywindow_macro;name=Return+UP;command=".winset \"saywindow.is-visible=false""#);
    s.winset("saywindow", r#"title="say \"text\"";macro=persist_saywindow_macro"#);
    s.winset("saywindow.say-input", r#"command=".say \"""#);
    s.winset("saywindow.accept", r#"command=".winset \"command=\".say \\\"[[saywindow.say-input.text as escaped]]\";saywindow.is-visible=false;saywindow.say-input.text=\"\"""#);
    s.winset("saywindow_macro_escape", r#"parent=persist_saywindow_macro;name=Escape;command=".winset \"command=\".cancel_typing say\";saywindow.is-visible=false;saywindow.say-input.text=\"\"""#);
    assert_eq!(s.get("saywindow", "title"), Some("say \"text\""));
    assert_eq!(s.get("saywindow.say-input", "command"), Some(".say \""));

    let mut k = Keys::default();
    let t = k.press(s.macro_set("mainwindow").unwrap(), "T", NONE);
    let shown = [set("saywindow.saywindow", "is-visible", "true"), set("saywindow.say-input", "focus", "true")];
    assert_eq!(run(&mut s, &t[0]), [vec![verb(".start_typing say"), verb(".init_say")], shown.to_vec()].concat());

    s.set("saywindow.say-input", "text", r#"he said "hi" \o/"#);
    let ok = s.elem("saywindow.accept").unwrap().command().to_string();
    let closed = [set("saywindow.saywindow", "is-visible", "false"), set("saywindow.say-input", "text", "")];
    assert_eq!(run(&mut s, &ok), [vec![verb(r#".say "he said \"hi\" \\o/"#)], closed.to_vec()].concat());

    let set_ = s.macro_set("saywindow").unwrap();
    let (esc, ret) = (k.press(set_, "Escape", NONE), k.release(set_, "Return", NONE));
    assert_eq!(run(&mut s, &esc[0]), [vec![verb(".cancel_typing say")], closed.to_vec()].concat());
    assert_eq!(run(&mut s, &ret[0]), closed[..1]);
    s.winset("saywindow", "parent=none");
    assert!(s.elem("saywindow.accept").is_none() && s.elem("input_box.accept").is_some());
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn other_server_winsets() {
    let mut s = skin();
    // keymap.dm:44, bare `+` and all.
    s.winset("", "base_macro.asaymacro.name=CTRL+G;base_macro.startsay.name=Y");
    let m = s.macro_set("mainwindow").unwrap();
    assert_eq!(Keys::default().press(m, "G", CTRL), ["asay"]);
    assert_eq!(Keys::default().press(m, "T", NONE), [".keydown \"T\""]);
    // client_settings.dm:101, :163 and viewport.dm:44, goonhub.dm:178.
    let checked = s.winget("menu.*", "is-checked");
    assert!(checked.contains("menu.fps_smooth.is-checked=true;") && !checked.contains("menu.fps_chunky.is-checked=true"));
    let e = s.winset("menu.fps_chunky", "is-checked=true");
    assert_eq!(e, [set("menu.fps_smooth", "is-checked", "false"), set("menu.fps_chunky", "is-checked", "true")]);
    s.winset("", "mainwindow.menu='';menub.is-visible=true");
    assert_eq!((s.get("mainwindow", "menu"), s.get("rpane.menub", "is-visible")), (Some(""), Some("true")));
    assert!(s.winclone("blank-map", "viewport_0"));
    let e = s.winset("map_viewport_0", "type=map&pos=0,0&size=256,256&parent=viewport_0");
    assert_eq!(e[0], Effect::Created("viewport_0.map_viewport_0".into()));
    assert_eq!((s.winexists("map_viewport_0"), s.elem("viewport_0.map_viewport_0").unwrap().size()), ("map", Some((256, 256))));
    assert_eq!(s.winget("mainwindow", "pos;size;no-such"), "pos=281,0;size=640x418");
    assert_eq!(s.winset("", "command=\".screenshot auto\""), [Effect::Client(ClientCommand::Screenshot { auto: true })]);
    assert_eq!(s.winset("", "command=.profile"), [Effect::Client(ClientCommand::Other("profile".into(), "".into()))]);
    // action_associations.dm:121 through input.dm:293, quotes unbalanced as sent.
    let e = s.winset("", r#"command=".winset "mainwindow.input.focus=false;mapwindow.map.focus=true;mainwindow.input.text=""""#);
    assert_eq!(e, [set("mainwindow.input", "focus", "false"), set("mapwindow.map", "focus", "true"), set("mainwindow.input", "text", "")]);
    assert_eq!(s.winset("", "nowhere.text=1"), [Effect::Ignored("nowhere.text".into())]);
    assert_eq!(s.winset("", "reset=true"), [Effect::Reset]);
    assert_eq!(s.winexists("viewport_0"), "");
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn embedded_values() {
    let mut s = skin();
    let status = s.elem("mainwindow").unwrap().get("on-status").unwrap().to_string();
    let v = [("*", "a \"door\"; x=1", Kind::Text)];
    let e = s.run(&status, &Ctx { source: Some("mainwindow"), values: &v });
    assert_eq!(e, [set("mainwindow.hovertooltip", "text", "a \"door\"; x=1")]);
    let ctx = Ctx { source: Some("mainwindow.input"), values: &[("*", "640x480", Kind::Pair)] };
    let mut f = |c: &str| s.run(c, &ctx);
    assert_eq!(f("v [[*]] [[*.y]] \"[[*]]\" [[* as json]]"), [verb("v 640 480 480 \"640,480\" {\"x\":640,\"y\":480}")]);
    assert_eq!(f("v [[size]] [[parent.is-default]] [[parent.saybutton.text]] [[font-size]]"), [verb("v 600 18 1 \"Chat\" 10")]);
    assert_eq!(f("v [[mainwindow.input.size.x]] [[nope.text]] [[open"), [verb("v 600 \"\" [[open")]);
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn errors_have_line_numbers() {
    let line = |s: &str| Dmf::parse(s).unwrap_err().line;
    assert_eq!(line("macro \"m\"\n\tname = \"x\""), 2);
    assert_eq!(line("\n\telem \"x\""), 2);
    assert_eq!(line("window \"w\"\n\telem \"w\"\n\n\t\tgarbage"), 4);
    assert_eq!(line("window \"w\"\n\telem \"w\"\n\t\ta = \"open\n\t\tb = 1\n"), 3);
    assert_eq!(line("window \"w\"\n\telem \"w\"\n\t\ta = \"x\" y"), 3);
    assert_eq!(line("window"), 1);
    // CRLF, a byte order mark and a string over several lines.
    let d = Dmf::parse("\u{feff}window \"w\"\r\n\telem \"w\"\r\n\t\ta = \"1\r\n2\"\r\n\t\tb=3\r\n").unwrap();
    assert_eq!((d.sets[0].elems[0].get("a"), d.sets[0].elems[0].get("b")), (Some("1\n2"), Some("3")));
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn hostile_input_ends_without_panic() {
    let t = text();
    for n in (0..t.len()).step_by(37) {
        let _ = Dmf::parse(&t[..n]);
    }
    let base = skin();
    // Every command of the game cut anywhere, plus bytes put in and taken out.
    let mut seed = 1u32;
    for c in base.sets.iter().flat_map(|s| &s.elems).flat_map(|e| &e.attrs).filter(|a| a.1.contains(".winset")).map(|a| &a.1) {
        let (mut a, mut b) = (base.clone(), base.clone());
        for n in 0..c.len() {
            seed = seed.wrapping_mul(1664525).wrapping_add(1013904223);
            let junk = ["\"", "\\", "?", ":", ";", "[[", "]]", "=", "é", " "][(seed >> 16) as usize % 10];
            for s in [c[..n].to_string(), format!("{}{junk}{}", &c[..n], &c[n..]), format!("{}{}", &c[..n], &c[n + 1..])] {
                run(&mut a, &s);
                b.winset("mainwindow", &s);
                let _ = Combo::parse(&s);
            }
        }
    }
    // Commands that run themselves, and text that grows, stop at the limits.
    let mut s = skin();
    s.set("mainwindow.input", "text", ".winset \"command=[[mainwindow.input.text as raw]];command=[[mainwindow.input.text as raw]]\"");
    let e = run(&mut s, "[[mainwindow.input.text as raw]]\n.winset \"command=[[mainwindow.input.text as string]]\"");
    assert!(e.len() < 5000);
    s.set("mainwindow.input", "text", "xx");
    let double = ".winset \"mainwindow.input.text=[[mainwindow.input.text]][[mainwindow.input.text]]\"\n".repeat(500);
    run(&mut s, &double);
    assert!(s.get("mainwindow.input", "text").unwrap().len() <= MAX_EXPANDED);
    for junk in ["[[", "\"", "a=[[;", "?:", "\\", "a=1?", "=", "&"] {
        let long = junk.repeat(50_000);
        parse_winset(&long);
        parse_winset(&format!("\"{long}"));
        parse_params(&long);
        expand(&long, |_| None);
    }
}

#[test]
#[cfg_attr(no_goonstation, ignore = "needs Goonstation's files")]
fn winset_takes_a_list_of_controls() {
    let mut s = skin();
    let set = |id: &str, value: &str| Effect::Set { id: id.into(), attr: "is-visible".into(), value: value.into() };
    let both = [set("joinmenu.joinmenu", "true"), set("mapwindow.pregameBrowser", "true")];
    assert_eq!(s.winset("joinmenu;pregameBrowser;", "is-visible=true"), both);
    assert_eq!(s.find("pregameBrowser").as_deref(), Some("mapwindow.pregameBrowser"));
    assert!(s.winset(&"joinmenu;".repeat(100_000), &"a=b;".repeat(1000)).len() <= 2001);
}
