//! `ss13-client --play PORT [--cmd T:line]`: the game in one window. The map (or the lobby page)
//! on the left; the lobby's buttons, the server's chat page and a command bar on the right.
use crate::browser::{self, Action, Browsers};
use crate::link::{self, Pinger};
use crate::live::{self, render_live, LiveModel, Motion};
use crate::mapview::{MapView, Zoom};
use crate::prompt::Questions;
use crate::statpanel::StatPanel;
use crate::tilemenu;
use crate::{interface, log_line, quit_on_close, run_window};
use byond_protocol::command::{self, Ref, VerbDef};
use byond_protocol::driver::{DriverError, Event, GameSession};
use byond_protocol::handshake::ConnectError;
use byond_skin::{command::ClientCommand, dmf::Elem, macros::Keys, skin::Effect};
use gtk4::{gdk, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};

/// Goonstation takes most of a minute to start; it drops or ignores us until then.
const SERVER_STARTS_WITHIN: Duration = Duration::from_secs(150);
/// Whoever was connected this long may try again as often as the first time.
const STAYED: Duration = Duration::from_secs(60);
/// How often the network is looked at.
const POLL: Duration = Duration::from_millis(2);
/// Not sooner than this is the map drawn anew: while somebody walks, for a change, for lights.
/// A picture that takes no longer than this can be ready for each of the screen's, at 60 a second.
const FITS: Duration = Duration::from_millis(14);
/// With a chip that paints, only after one that took longer than this is there a rest.
const TOO_LONG: Duration = Duration::from_millis(33);
const GLIDING: Duration = Duration::from_millis(8);
const CHANGED: Duration = Duration::from_millis(12);
const ANIMATED: Duration = Duration::from_millis(12);

pub fn main(args: &[String]) -> bool {
    let [a, target, rest @ ..] = args else { return false };
    if a != "--play" {
        return false;
    }
    let Some(target) = link::Target::parse(target) else {
        eprintln!("usage: ss13-client --play [HOST:]PORT [--guest] [--cmd SECONDS:LINE]...");
        std::process::exit(2);
    };
    // A name that is not known is a mistake in what was typed, not a server that is still starting.
    let addresses = target.resolve().unwrap_or_else(|e| {
        eprintln!("play: {e}");
        std::process::exit(1)
    });
    let commands = rest.windows(2).filter(|c| c[0] == "--cmd").filter_map(|c| c[1].split_once(':'));
    let commands: Vec<(f64, String)> = commands.filter_map(|(t, l)| Some((t.parse().ok()?, l.to_string()))).collect();
    let until = Instant::now() + SERVER_STARTS_WITHIN;
    // Who we are, kept from game to game; SS13_ID is the file.
    let id = std::env::var_os("SS13_ID").map(Into::into).unwrap_or_else(|| std::path::PathBuf::from(std::env::var_os("HOME").unwrap_or_default()).join(".local/share/ss13-client/id"));
    let who = byond_protocol::identity::Identity::load(&id).unwrap_or_else(|e| {
        eprintln!("play: {}: {e}", id.display());
        std::process::exit(1)
    });
    let account = Some(()).filter(|_| !rest.iter().any(|a| a == "--guest")).and_then(|_| crate::account::signed_in());
    if let Some(v) = &account {
        eprintln!("play: as {}", v.key.name);
    }
    let gs = loop {
        // A name can have several addresses, and the server may answer on one only.
        let connect = |a: &std::net::SocketAddr| match &account {
            Some(v) => GameSession::connect_account(*a, v, &who),
            None => GameSession::connect_as(*a, b"", &who),
        };
        let join = |a: &std::net::SocketAddr| connect(a).and_then(|mut gs| gs.ready().map(|_| gs));
        let (last, first) = addresses.split_last().expect("resolve gives at least one");
        match first.iter().find_map(|a| join(a).ok()).map_or_else(|| join(last), Ok) {
            Ok(gs) => break gs,
            // The hub or the server said no: they would say it again.
            Err(DriverError::Connect(ConnectError::Account(why))) => {
                eprintln!("play: signing in: {why}");
                std::process::exit(1);
            }
            Err(e) if Instant::now() > until => {
                eprintln!("play: no server on {}: {e}", target.label());
                std::process::exit(1);
            }
            Err(_) => std::thread::sleep(Duration::from_secs(1)),
        }
    };
    let mut gs = gs;
    // Files from earlier games; SS13_FILES is the folder, empty for none.
    let files = std::env::var_os("SS13_FILES").map(Into::into).or_else(|| Some(std::path::PathBuf::from(std::env::var_os("HOME")?).join(".cache/ss13-client")));
    gs.store = files.filter(|d| !d.as_os_str().is_empty()).and_then(|d| byond_protocol::store::Store::open(d).ok());
    run_window(move |l| window(l, gs, commands));
    true
}

/// Say how long things take?
fn times() -> bool {
    std::env::var_os("SS13_TIMES").is_some()
}

fn window(main_loop: &glib::MainLoop, mut gs: GameSession, commands: Vec<(f64, String)>) {
    if let Some(s) = gtk4::Settings::default() {
        s.set_gtk_application_prefer_dark_theme(true);
        if times() {
            eprintln!("font resolution was {}", s.gtk_xft_dpi());
        }
        // WebKit scales its pages by this. Without a settings daemon, as in our sandbox, it is not set.
        s.set_gtk_xft_dpi(96 * 1024);
    }
    let window = gtk4::Window::builder().title("Space Station 13").default_width(1360).default_height(800).build();
    crate::name_window(&window);
    quit_on_close(&window, main_loop);
    let area = MapView::new();
    let lobby = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    let left = gtk4::Stack::new();
    left.add_named(&area, Some("map"));
    // The lobby's buttons lie on its picture.
    let menu = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
    menu.set_halign(gtk4::Align::Center);
    menu.set_valign(gtk4::Align::End);
    menu.set_margin_bottom(56);
    let title = gtk4::Overlay::builder().child(&lobby).build();
    title.add_overlay(&menu);
    left.add_named(&title, Some("lobby"));
    let css = gtk4::CssProvider::new();
    css.load_from_string(".lobby { min-width: 220px; min-height: 40px; font-size: 17px; font-weight: bold; color: #f0f0f0; background: rgba(24, 28, 34, 0.88); border: 1px solid #6d7a8a; border-radius: 4px; } .lobby:hover { background: rgba(58, 74, 94, 0.95); } .lobby:disabled { color: #808890; } .status { color: #8a93a0; font-size: 11px; padding: 0 8px 3px 8px; }");
    gtk4::style_context_add_provider_for_display(&gtk4::prelude::WidgetExt::display(&window), &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
    tilemenu::style(&gtk4::prelude::WidgetExt::display(&window));
    let chat = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    chat.set_vexpand(true);
    let log = gtk4::TextView::builder().editable(false).cursor_visible(false).wrap_mode(gtk4::WrapMode::WordChar).build();
    // Only there once it has something to say; the chat page has the rest.
    let scroll = gtk4::ScrolledWindow::builder().child(&log).height_request(90).visible(false).build();
    let s = scroll.clone();
    log.buffer().connect_changed(move |_| s.set_visible(true));
    let entry = gtk4::Entry::builder().placeholder_text("Command (T to talk)").build();
    let right = gtk4::Box::new(gtk4::Orientation::Vertical, 4);
    right.set_width_request(380);
    [chat.upcast_ref::<gtk4::Widget>(), scroll.upcast_ref(), entry.upcast_ref()].iter().for_each(|w| right.append(*w));
    let todo: Rc<RefCell<Vec<Action>>> = Rc::default();
    let (queue, e) = (todo.clone(), entry.clone());
    let stat = StatPanel::new(move |a| queue.borrow_mut().push(a), move |start| {
        e.set_text(start);
        e.grab_focus_without_selecting();
        e.set_position(-1);
    });
    stat.widget().set_visible(false);
    let side = gtk4::Paned::builder().orientation(gtk4::Orientation::Vertical).start_child(stat.widget()).end_child(&right).position(236).resize_start_child(false).shrink_start_child(false).shrink_end_child(false).build();
    side.add_css_class("split");
    // The game's menu, above the status panel: there it takes nothing from the map.
    let beside = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    side.set_vexpand(true);
    beside.append(&side);
    // The box to talk in lies over the map.
    let over_map = gtk4::Overlay::builder().child(&left).build();
    let split = gtk4::Paned::builder().start_child(&over_map).end_child(&beside).position(960).resize_end_child(false).shrink_end_child(false).build();
    let status = gtk4::Label::builder().halign(gtk4::Align::End).css_classes(["status"]).build();
    right.append(&status);
    window.set_child(Some(&split));

    let model = Rc::new(RefCell::new(LiveModel::new()));
    eprintln!("play: drawn by {}", model.borrow().use_gpu());
    model.borrow().later.set(true);

    let queue = todo.clone();
    let browsers = Browsers::new(&window, move |a| queue.borrow_mut().push(a));
    let talk = crate::talk::Talk::new(&browsers, &area);
    over_map.add_overlay(talk.widget());
    let bar = crate::menubar::MenuBar::new(&browsers, &area);
    beside.prepend(bar.widget());
    let queue = todo.clone();
    let questions = Questions::new(&window, move |(t, p)| queue.borrow_mut().push(Action::Send(t, p)));
    let at_end = browsers.clone();
    window.connect_close_request(move |_| {
        at_end.close();
        glib::Propagation::Proceed
    });
    gs.record = std::env::var_os("SS13_RECORD").and_then(|p| std::fs::File::create(unused(p.into())).inspect_err(|e| eprintln!("no recording: {e}")).ok());
    if gs.sess.wide {
        gs.note("# wide", &[]);
    }
    let mut events = gs.post_ready_handshake(300);
    let mut keys_set = false;
    let mut looked = Instant::now();
    let gs = Rc::new(RefCell::new(gs));

    let (g, a) = (gs.clone(), area.clone());
    let l = log.clone();
    entry.connect_activate(move |e| {
        let line = e.text().trim().to_string();
        e.set_text("");
        if !line.is_empty() {
            if let Err(err) = g.borrow_mut().run_command(&line) {
                log_line(&l, &format!("{line}: {err}\n"));
            }
        }
        a.grab_focus();
    });

    // The mouse: a click counts when the button is let go on the same thing, else it is a drag.
    let mouse = gtk4::GestureClick::builder().button(0).build();
    let hit = {
        let (m, a) = (model.clone(), area.clone());
        move |x, y| a.pixel(x, y).and_then(|(x, y)| live::pick(&m.borrow(), x, y, 32))
    };
    // The cell under the pixel when nothing is drawn there: what a MouseUp or a
    // drop over an unrendered (dark) tile names it with (see live::pick_cell).
    let cell = {
        let (m, a) = (model.clone(), area.clone());
        move |x, y| a.pixel(x, y).and_then(|(x, y)| live::pick_cell(&m.borrow(), x, y, 32))
    };
    let down = Rc::new(RefCell::new(None::<live::Hit>));
    let hover = Rc::new(RefCell::new(Hover::default()));
    let pointer = Rc::new(Cell::new(None::<(f64, f64)>));
    let moves = gtk4::EventControllerMotion::new();
    let (p1, p2, p3) = (pointer.clone(), pointer.clone(), pointer.clone());
    moves.connect_enter(move |_, x, y| p1.set(Some((x, y))));
    moves.connect_motion(move |_, x, y| p2.set(Some((x, y))));
    moves.connect_leave(move |_| p3.set(None));
    area.add_controller(moves);
    let (h, d, g, m, last) = (hit.clone(), down.clone(), gs.clone(), model.clone(), hover.clone());
    let (mut before, mut idle) = (None, 0);
    // What is under a mouse at rest changes too, so look again now and then.
    glib::timeout_add_local(Duration::from_millis(50), move || {
        let at = pointer.get();
        idle = if at == before { idle + 1 } else { 0 };
        before = at;
        if idle % 6 == 0 && d.borrow().is_none() {
            let on = at.and_then(|(x, y)| h(x, y));
            let flags = on.as_ref().map_or((false, false), |o| m.borrow().hovers(o.src));
            if let Some(frame) = last.borrow_mut().now(on, flags) {
                let _ = g.borrow_mut().send_command(&frame);
            }
        }
        glib::ControlFlow::Continue
    });
    let (a, h, d) = (area.clone(), hit.clone(), down.clone());
    mouse.connect_pressed(move |_, _, x, y| {
        a.grab_focus();
        *d.borrow_mut() = h(x, y);
    });
    let list = {
        let (g, m, a, e) = (gs.clone(), model.clone(), area.clone(), entry.clone());
        move |over: &live::Hit, at| {
            let entries: Vec<tilemenu::Entry> = {
                let (g, m) = (g.borrow(), m.borrow());
                let verbs = |l: &live::Listed| m.spot(l.src, g.my_mob).map_or(vec![], |s| g.menu_verbs(l.datum, &s));
                live::on_tile(&m, over).into_iter().map(|thing| tilemenu::Entry { verbs: verbs(&thing), thing }).collect()
            };
            if entries.is_empty() {
                return;
            }
            let things: Vec<(Ref, Vec<(Option<Ref>, VerbDef)>)> = entries.iter().map(|e| (e.thing.src, e.verbs.clone())).collect();
            let (g, e, over) = (g.clone(), e.clone(), over.clone());
            tilemenu::open(&a, at, entries, move |n, k| {
                // On the thing itself: as if it lay on top and were clicked, so an item is picked up.
                let Some(k) = k else {
                    let it = live::Hit { src: things[n].0, ..over.clone() };
                    for (_, frame) in mouse_frames(Some(&it), Some(&it), "left", Default::default(), false, None) {
                        let _ = g.borrow_mut().send_command(&frame);
                    }
                    return;
                };
                let (thing, (by, v)) = (things[n].0, &things[n].1[k]);
                let given = by.is_some() as usize;
                if v.args.len() > given {
                    // The rest is typed. (Our command bar cannot name a thing, so only for the thing's own verbs.)
                    e.set_text(&format!("{} ", v.name.replace(' ', "-")));
                    e.grab_focus_without_selecting();
                    e.set_position(-1);
                    return;
                }
                let frame = match by {
                    Some(me) => command::verb(v.id, *me, &[command::Arg::Ref(thing)]),
                    None => command::verb(v.id, thing, &[]),
                };
                let _ = g.borrow_mut().send_command(&frame);
            });
        }
    };
    let g = gs.clone();
    mouse.connect_released(move |c, presses, x, y| {
        let (from, over, void) = (down.take(), hit(x, y), cell(x, y));
        let button = match c.current_button() {
            gdk::BUTTON_PRIMARY => "left",
            gdk::BUTTON_SECONDARY => "right",
            gdk::BUTTON_MIDDLE => "middle",
            _ => return,
        };
        let keys = interface::mods(c.current_event_state());
        if button == "right" && g.borrow().popup_menus() {
            if let Some(over) = &over {
                list(over, (x, y));
            }
            return;
        }
        if let (Some(from), Some(over)) = (&from, &over) {
            if from.src != over.src {
                hover.borrow_mut().dropped(over.src);
            }
        }
        let mut g = g.borrow_mut();
        for (kind, payload) in mouse_frames(from.as_ref(), over.as_ref(), button, keys, presses % 2 == 0, void.as_deref()) {
            if std::env::var_os("SS13_TIMES").is_some() {
                eprintln!("mouse: {kind}");
            }
            let _ = g.send_command(&payload);
        }
    });
    area.add_controller(mouse);

    // Keys, unless a text field or a page has the keyboard.
    let held = Rc::new(RefCell::new(Keys::default()));
    let press = {
        let (b, held) = (browsers.clone(), held.clone());
        move |key: Option<&str>, mods, down| {
            let commands = {
                let skin = b.skin();
                let Some(set) = skin.macro_set("mainwindow") else { return };
                let mut held = held.borrow_mut();
                match key {
                    None => held.focus_lost(set),
                    Some(k) if down => held.press(set, k, mods),
                    // Not of a key that went to a text field.
                    Some(k) if !held.held().iter().any(|h| h.eq_ignore_ascii_case(k)) => return,
                    Some(k) => held.release(set, k, mods),
                }
            };
            commands.iter().for_each(|c| b.run(c, None));
        }
    };
    let press = Rc::new(press);
    let keys = gtk4::EventControllerKey::new();
    keys.set_propagation_phase(gtk4::PropagationPhase::Capture);
    let (p, a, w, t) = (press.clone(), area.clone(), window.downgrade(), talk.clone());
    keys.connect_key_pressed(move |_, key, _, state| {
        let focus = w.upgrade().and_then(|w| gtk4::prelude::GtkWindowExt::focus(&w));
        // An open menu has its own keys.
        if focus.as_ref().is_some_and(|f| f.ancestor(gtk4::Popover::static_type()).is_some()) {
            return glib::Propagation::Proceed;
        }
        if focus.is_some_and(|f| f.is::<gtk4::Text>() || f.is::<webkit6::WebView>()) {
            if key == gdk::Key::Escape && !t.cancel() {
                a.grab_focus();
            }
            return glib::Propagation::Proceed;
        }
        let Some(name) = interface::key_name(key) else { return glib::Propagation::Proceed };
        p(Some(&name), interface::mods(state), true);
        glib::Propagation::Stop
    });
    let p = press.clone();
    keys.connect_key_released(move |_, key, _, state| {
        if let Some(name) = interface::key_name(key) {
            p(Some(&name), interface::mods(state), false);
        }
    });
    window.add_controller(keys);
    // Typing or leaving lets go of the keys, or the character walks on.
    let p = press.clone();
    window.connect_is_active_notify(move |w| {
        if !w.is_active() {
            p(None, Default::default(), false);
        }
    });
    let p = press;
    window.connect_focus_widget_notify(move |_| p(None, Default::default(), false));

    for (t, line) in commands {
        let g = gs.clone();
        glib::timeout_add_local_once(Duration::from_secs_f64(t.clamp(0.0, 3600.0)), move || {
            if let Err(e) = g.borrow_mut().run_command(&line) {
                eprintln!("play: {line}: {e}");
            }
        });
    }
    window.present();
    // Off with SS13_SHARE=off.
    if std::env::var_os("SS13_SHARE").is_none_or(|v| v != "off") && area.takes_shared() && model.borrow().share() {
        eprintln!("play: pictures stay on the chip");
    }
    area.grab_focus();

    let dirty = Rc::new(Cell::new(true));
    // Drawing goes with the pictures of the screen.
    let (m, d) = (model.clone(), dirty.clone());
    let (drawn, cost) = (Cell::new(Instant::now()), Cell::new(Duration::ZERO));
    let times = times();
    if times {
        // What GTK itself takes: laying out and painting the window, which includes our picture on its way to the screen.
        if let Some(clock) = area.frame_clock() {
            // When each began, if it did in this round.
            let began = Rc::new(Cell::new((None::<Instant>, None::<Instant>)));
            let (b1, b2, b3) = (began.clone(), began.clone(), began);
            clock.connect_before_paint(move |_| b1.set((None, None)));
            let l = b2.clone();
            clock.connect_layout(move |_| l.set((Some(Instant::now()), None)));
            clock.connect_paint(move |_| b2.set((b2.get().0, Some(Instant::now()))));
            let (w, size) = (area.clone(), Cell::new((0, 0)));
            clock.connect_after_paint(move |_| {
                let now = Instant::now();
                if let (l, Some(p)) = b3.get() {
                    eprintln!("gtk: {:.1} ms, then {:.1} ms", l.map_or(0.0, |l| (p - l).as_secs_f64() * 1e3), (now - p).as_secs_f64() * 1e3);
                }
                if size.replace((w.width(), w.height())) != (w.width(), w.height()) {
                    eprintln!("play: the map is {} by {}", w.width(), w.height());
                }
            });
        }
    }
    area.add_tick_callback(move |area, clock| {
        if let Some((px, w, h)) = m.borrow().painted() {
            area.show_scaled(px, w, h);
            if times {
                eprintln!("  picture: {}, frame {}", m.borrow().journey(), clock.frame_time() / 1000 % 100_000);
            }
        }
        if m.borrow().painting() {
            if times {
                eprintln!("  frame {}: the chip is busy: {}", clock.frame_time() / 1000 % 100_000, m.borrow().why_busy());
            }
            return glib::ControlFlow::Continue;
        }
        let motion = m.borrow_mut().motion();
        let wait = match motion {
            Motion::Gliding => GLIDING,
            _ if d.get() => CHANGED,
            Motion::Animated => ANIMATED,
            Motion::Still => return glib::ControlFlow::Continue,
        };
        // A slow computer gets fewer pictures, not a stuck window.
        // But one that fits between two pictures of the screen is not slow: waiting longer would skip every other one.
        // With a chip that paints, this is only the telling, and `painting` above keeps us from telling too much.
        let rest = match m.borrow().has_gpu() {
            _ if cost.get() <= FITS => Duration::ZERO,
            // The server is listened to before each picture, so there is nothing to make room for; at 14 to 17 ms a rest cost every other one.
            true if cost.get() <= TOO_LONG => Duration::ZERO,
            true => cost.get() * 5 / 4,
            false => cost.get() * 2,
        };
        if drawn.get().elapsed() < wait.max(rest) {
            return glib::ControlFlow::Continue;
        }
        let start = Instant::now();
        let gap = start - drawn.replace(start);
        // Drawing begins sooner or later after the screen's signal; steps are even only if counted from that.
        let late = Duration::from_micros((glib::monotonic_time() - clock.frame_time()).clamp(0, 100_000) as u64);
        m.borrow_mut().shown_at = start.checked_sub(late);
        {
            let m = m.borrow();
            let size = m.size(32);
            m.show_as(area.wanted(size));
        }
        let (buf, w, h, _) = render_live(&m.borrow(), 32);
        let where_ = m.borrow().center();
        m.borrow_mut().shown_at = None;
        if w > 0 {
            area.show(buf, w, h);
        }
        if times {
            eprintln!("{motion:?} drawn in {:.1} ms, {:.1} ms after the last, at {where_:?}, for {}, fetched in {:.1} ms", start.elapsed().as_secs_f64() * 1e3, gap.as_secs_f64() * 1e3, clock.frame_time(), m.borrow().fetching().as_secs_f64() * 1e3);
        }
        d.set(false);
        cost.set(start.elapsed());
        glib::ControlFlow::Continue
    });
    let (raw, incoming) = std::sync::mpsc::channel::<(u32, Option<Vec<u8>>)>();
    let (outgoing, loaded) = std::sync::mpsc::channel();
    std::thread::spawn(move || incoming.into_iter().try_for_each(|(id, data)| outgoing.send(live::Loaded::new(id, data.as_deref()))));
    let mut sounds = crate::sound::Sounds::new();
    let zoom = area.clone();
    let as_game = std::env::var("SS13_ZOOM").is_ok_and(|v| v == "game");
    let (mut waiting, mut refused, began) = (0, None, Instant::now());
    let mut ping = Pinger::new();
    // Before GTK draws (120), or a slow computer that always has something to draw never hears the server. A busy server
    // does not keep it from drawing: between two turns there are always a few milliseconds.
    glib::timeout_add_local_full(POLL, glib::Priority::from(110), move || {
        let start = Instant::now();
        let count = events.len();
        let mut came = false;
        for ev in std::mem::take(&mut events) {
            let one = Instant::now();
            let what = match &ev {
                _ if !times => String::new(),
                Event::File { id, data } => format!("file {id}, {} bytes", data.as_ref().map_or(0, Vec::len)),
                Event::Unknown { type_, payload } => format!("{type_:#x}, {} bytes", payload.len()),
                Event::Ui(byond_protocol::ui::Frame::Browse(b)) => format!("page, {} bytes", b.html.len()),
                Event::Ui(f) => format!("{f:?}").chars().take(90).collect(),
                _ => "map".into(),
            };
            match &ev {
                Event::Output(s) => log_line(&log, s),
                Event::Reboot => again(0),
                // It ends the session, and has a reason for it.
                Event::Unknown { type_: 0, payload } => refused = link::ends_session(payload).or(refused),
                // The server asks whether we live, and answers when we ask.
                Event::Unknown { type_: 0x8f, payload } => todo.borrow_mut().push(Action::Send(0x90, payload.clone())),
                Event::Unknown { type_: 0x90, payload } => drop(ping.echo(payload, Instant::now())),
                Event::Closed if refused.is_some() => log_line(&log, &format!("{}. Close this window and start the game again to rejoin.\n", link::kick_text(refused.unwrap()))),
                Event::Closed => {
                    let tries = std::env::var("SS13_TRIES").ok().and_then(|t| t.parse().ok()).filter(|_| began.elapsed() < STAYED).unwrap_or(0);
                    if tries < 5 {
                        log_line(&log, "The connection was lost. Joining again in 10 seconds.");
                        glib::timeout_add_local_once(Duration::from_secs(10), move || again(tries + 1));
                    } else {
                        log_line(&log, "The connection was lost, again and again. Close this window and start the game anew to try once more.");
                    }
                }
                Event::File { id, data } => browsers.file(*id, data.as_deref()),
                Event::Ui(f) => {
                    if !questions.frame(f) && !browsers.frame(f) {
                        log_line(&log, &format!("[not shown yet] {:.200}\n", format!("{f:?}")));
                    }
                }
                _ => {}
            }
            if matches!(ev, Event::Datum(_) | Event::Tiles(_) | Event::View(_) | Event::Effect(_)) {
                came = true;
                dirty.set(true);
            }
            sounds.absorb(&ev);
            stat.absorb(&ev);
            let before = one.elapsed();
            match ev {
                // Unpacking a big sheet takes longer than a picture may.
                Event::File { id, data } => drop(raw.send((id, data))),
                _ => model.borrow_mut().absorb(&ev),
            }
            if times && one.elapsed() > Duration::from_millis(4) {
                eprintln!("slow: {:.1} + {:.1} ms {:.90}", before.as_secs_f64() * 1e3, (one.elapsed() - before).as_secs_f64() * 1e3, what);
            }
        }
        for file in loaded.try_iter() {
            came = true;
            model.borrow_mut().add_file(file);
            dirty.set(true);
        }
        let mut gs = gs.borrow_mut();
        // Late is as good as never.
        sounds.missing_files().into_iter().for_each(|id| gs.request_file_first(id));
        stat.update(&gs);
        stat.missing_files().into_iter().for_each(|id| gs.request_file_first(id));
        for (t, p) in sounds.replies() {
            let _ = gs.send_raw(t, &p);
        }
        // It goes through all there is: when something is new, and now and then for what was thrown out.
        if came || looked.elapsed() > Duration::from_millis(100) {
            looked = Instant::now();
            model.borrow_mut().evict_icons();
            gs.request_files(model.borrow_mut().missing_files());
        }
        if let Some(body) = ping.probe(Instant::now()) {
            let _ = gs.send_raw(0x8f, &body);
            let m = model.borrow();
            status.set_text(&format!("{}   {}   {}", link::pos_text(m.view.eye), link::tick_text(m.tick_secs()), link::ping_text(ping.last)));
        }
        if times && gs.files_waiting() != waiting {
            waiting = gs.files_waiting();
            eprintln!("files: {waiting} to come, {:?} kept and fetched, {:.1} s after the start", gs.fetched, began.elapsed().as_secs_f64());
        }
        model.borrow_mut().client = gs.client_datum;
        for (t, e, p) in gs.view_errors.drain(..) {
            // What it said is lost: things may be missing from the picture until the next change.
            let hex: String = p.iter().take(400).map(|b| format!("{b:02x}")).collect();
            eprintln!("view: frame {t:#x} of {} bytes not understood, {e:?}: {hex}", p.len());
        }
        let mut layout = false;
        // Taken first: moving the focus below lets go of keys, which adds to `todo`.
        let actions = std::mem::take(&mut *todo.borrow_mut());
        for a in actions {
            match a {
                Action::Send(t, p) => drop(gs.send_raw(t, &p)),
                Action::Verb(v) => {
                    match gs.run_command(&v) {
                        // It wants to know more, as "Admin help" in the menu does: ask in the command bar.
                        Err(byond_protocol::command::CommandError::MissingArg(_)) => {
                            entry.set_text(&format!("{} \"", v.trim()));
                            entry.grab_focus_without_selecting();
                            entry.set_position(-1);
                        }
                        Err(e) => eprintln!("play: {v}: {e}"),
                        Ok(()) => {}
                    }
                }
                Action::Fetch(id) => gs.request_file_first(id),
                Action::Skin(e) => {
                    bar.follow(&e);
                    if e == Effect::Reset {
                        for (name, place) in [("pregameBrowser", &lobby), ("browseroutput", &chat)] {
                            if let Some(v) = browsers.view(name).filter(|v| v.parent().is_none()) {
                                v.set_vexpand(true);
                                v.set_hexpand(true);
                                place.append(&v);
                            }
                        }
                    }
                    if let Effect::Set { id, attr, value } = &e {
                        // Goonstation says at login how its switches stand. The player wants tg's keys where the game has them;
                        // only once, so that switching them off during a round works. SS13_KEYS=game leaves them alone.
                        if id.ends_with("tg_controls") && attr == "is-checked" && !keys_set {
                            keys_set = true;
                            if value != "true" && std::env::var("SS13_KEYS").as_deref() != Ok("game") {
                                eprintln!("play: switching to tg controls");
                                todo.borrow_mut().push(Action::Verb("client-setting tg_controls 1".into()));
                            }
                        }
                    }
                    talk.follow(&e);
                    layout = true;
                }
                Action::Client(ClientCommand::Quit) => window.close(),
                Action::Client(ClientCommand::Reconnect) => again(0),
                Action::Client(ClientCommand::Prompt) => drop(entry.grab_focus()),
                Action::Client(c) => log_line(&log, &format!("[not done yet] {c:?}\n")),
                Action::OpenUrl(u) => log_line(&log, &format!("[link] {u}\n")),
                Action::Refused(r) => eprintln!("refused: {r:.200}"),
            }
        }
        if layout {
            let shown = |id: &str| browsers.skin().elem(id).is_some_and(Elem::is_visible);
            left.set_visible_child_name(if shown("pregameBrowser") { "lobby" } else { "map" });
            buttons(&menu, &browsers);
            bar.update();
            // Goonstation puts it there at login (client.dm:412). Other games have no such pane.
            let skin = browsers.skin();
            // Goonstation asks for "distort" unless told otherwise, which ripples as one walks unless the window
            // has just the right size. The player did not like it: SS13_ZOOM=game does as the game says.
            let asked = Zoom::named(skin.elem("mapwindow.map").and_then(|e| e.get("zoom-mode")).unwrap_or(""));
            zoom.set_zoom(if asked == Zoom::Distort && !as_game { Zoom::Normal } else { asked });
            stat.widget().set_visible(skin.elem("rpanewindow").is_none_or(|e| e.get("left") == Some("infowindow")));
        }
        let handled = start.elapsed();
        events = gs.poll();
        if times && start.elapsed() > Duration::from_millis(8) {
            eprintln!("loop: {count} events took {:.1} ms, then {} came in {:.1} ms", handled.as_secs_f64() * 1e3, events.len(), (start.elapsed() - handled).as_secs_f64() * 1e3);
        }
        glib::ControlFlow::Continue
    });
}

/// After a lost connection (`tries` of them in a row), and for the next round, which is a new world in which nothing of the old one is left: begin anew, as a new program. It comes back
/// only if that fails.
fn again(tries: u32) {
    let args: Vec<_> = std::env::args_os().collect();
    eprintln!("play: joining again");
    // Without the commands: those were for the start. As the same person.
    let e = std::os::unix::process::CommandExt::exec(std::process::Command::new(&args[0]).args(args.iter().skip(1).take(2).chain(args.iter().filter(|a| *a == "--guest"))).env("SS13_TRIES", tries.to_string()));
    eprintln!("play: that failed: {e}");
}

/// `p`, or if there is such a file `p` with a number: each round has its own recording.
fn unused(p: std::path::PathBuf) -> std::path::PathBuf {
    let name = |n: u32| p.with_file_name(format!("{}-{n}.{}", p.file_stem().unwrap_or_default().to_string_lossy(), p.extension().unwrap_or_default().to_string_lossy()));
    std::iter::once(p.clone()).chain((2..).map(name)).find(|p| !p.exists()).unwrap()
}

/// What the server was last told that the mouse is on.
#[derive(Default)]
struct Hover {
    on: Option<live::Hit>,
    /// It has to be told when the mouse leaves that.
    told: bool,
}

impl Hover {
    /// The mouse is on `on` now, which wants to hear of the mouse coming and going, and of its moves. What to send, if anything.
    fn now(&mut self, on: Option<live::Hit>, (comes, moves): (bool, bool)) -> Option<Vec<u8>> {
        let same = on.as_ref().map(|o| o.src) == self.on.as_ref().map(|o| o.src);
        let send = if same { moves && on != self.on } else { comes || self.told };
        if send {
            self.told = comes;
        }
        if send || !same {
            self.on = on;
        }
        send.then(|| command::hover(self.on.as_ref().map(|o| (o.src, o.location, "mapwindow.map", o.params.as_str()))))
    }

    /// Something was let go over `src`: for the server the mouse is now on that.
    fn dropped(&mut self, src: Ref) {
        *self = Hover { on: Some(live::Hit { src, name: String::new(), location: Ref::Null, params: String::new() }), told: true };
    }
}

/// What to send when `button` is let go over `over`, pressed over `from`.
fn mouse_frames(from: Option<&live::Hit>, over: Option<&live::Hit>, button: &str, keys: byond_skin::macros::Mods, twice: bool, void: Option<&str>) -> Vec<(&'static str, Vec<u8>)> {
    const MAP: &str = "mapwindow.map";
    let held = [(keys.shift, "shift"), (keys.ctrl, "ctrl"), (keys.alt, "alt")];
    let keys: String = held.iter().filter(|k| k.0).map(|k| format!(";{}=1", k.1)).collect();
    let params = |h: &live::Hit| format!("{};{button}=1;button={button}{keys}", h.params);
    match (from, over, void) {
        (Some(from), Some(over), _) => {
            let plain = |kind| command::click(kind, over.src, over.location, MAP, &params(over));
            let mut out = vec![("up", plain(command::kind::MOUSE_UP))];
            if from.src != over.src {
                out.push(("drop", command::mouse_drop(from.src, over.src, from.location, over.location, MAP, &params(over))));
            } else {
                // Goonstation looks at the double click first, then at the click that made it one.
                if twice {
                    out.push(("double", plain(command::kind::DBL_CLICK)));
                }
                out.push(("click", plain(command::kind::CLICK)));
            }
            out
        }
        // Pressed and let go over nothing: the one MouseUp naming nothing.
        (None, None, Some(v)) => vec![("up", command::mouse_none(command::kind::MOUSE_UP, MAP, &format!("{button}=1;button={button}{keys};{v}")))],
        // Let go over nothing: the drop over the void, with the press's icon pair.
        (Some(from), None, Some(v)) => {
            let icons = from.params.split_once(";screen-loc=").map_or("", |(icons, _)| icons);
            vec![("drop", command::mouse_drop_void(from.src, from.location, MAP, &format!("{icons};{button}=1;button={button}{keys};{v}")))]
        }
        // Off the picture, or pressed over nothing and let go over something
        // (stock's reading of that last one is not recorded here — open, see STATUS).
        _ => vec![],
    }
}

/// The lobby's buttons (`joinmenu` in the skin), one below the other.
fn buttons(menu: &gtk4::Box, b: &Browsers) {
    while let Some(c) = menu.first_child() {
        menu.remove(&c);
    }
    let skin = b.skin();
    let Some(set) = skin.set_named("joinmenu").filter(|_| skin.elem("joinmenu").is_some_and(Elem::is_visible)) else { return };
    let mut all: Vec<&Elem> = set.elems.iter().filter(|e| e.kind() == Some("BUTTON") && e.is_visible()).collect();
    all.sort_by_key(|e| e.pos().unwrap_or_default().1);
    for e in all {
        let button = gtk4::Button::with_label(&browser::button_label(e));
        button.add_css_class("lobby");
        button.set_sensitive(!e.is_disabled());
        let (b, command, id) = (b.clone(), e.command().to_string(), format!("joinmenu.{}", e.id));
        button.connect_clicked(move |_| b.run(&command, Some(&id)));
        menu.append(&button);
    }
}

#[cfg(test)]
mod mouse_tests {
    use super::*;

    /// The bytes of a space-separated hex spec, as the frame builders write them.
    fn bytes(spec: &str) -> Vec<u8> {
        spec.split_whitespace().flat_map(|b| u8::from_str_radix(b, 16)).collect()
    }

    /// Onto and off things: the server hears of it only if one of the two wants to.
    #[test]
    fn hovering() {
        use byond_protocol::command::Ref;
        let on = |n, x| Some(live::Hit { src: Ref::Obj(n), name: String::new(), location: Ref::Turf(0), params: format!("icon-x={x}") });
        let (deaf, item, busy) = ((false, false), (true, false), (true, true));
        let mut h = Hover::default();
        assert!(h.now(on(1, 1), deaf).is_none() && h.now(on(2, 1), item).is_some());
        assert!(h.now(on(2, 5), item).is_none(), "within it, nobody asked");
        assert!(h.now(on(1, 1), deaf).is_some(), "off the item");
        assert!(h.now(None, deaf).is_none());
        assert!(h.now(on(3, 1), busy).is_some() && h.now(on(3, 1), busy).is_none() && h.now(on(3, 2), busy).is_some());
        assert_eq!(h.now(None, deaf).unwrap(), bytes("08 00 ff ff 00 ff ff 00 00 03 00 00 ff ff 00 00 00 00 ff ff 00 00 04 00"));
        assert!(h.now(None, deaf).is_none());
        // Dropped on something: the server took the mouse to be there, whatever it was.
        h.dropped(Ref::Obj(1));
        assert!(h.now(on(1, 1), deaf).is_none() && h.now(None, deaf).is_some());
    }

    #[test]
    fn mouse_frames_over_nothing() {
        use byond_protocol::command::Ref;
        let mods = byond_skin::macros::Mods::default();
        let cell = "screen-loc=3:9,4:9";
        // Pressed and let go over an unrendered pixel: ONE MouseUp naming
        // nothing — the id is stock's 0xffff sentinel, source and location
        // null atoms, and the params carry the button and the cell but no
        // icon pair (the bytes are the layout command.rs pins from the
        // captured frames).
        let got = mouse_frames(None, None, "left", mods, false, Some(cell));
        assert_eq!(got.len(), 1, "stock sends only an UP over empty space");
        assert_eq!(got[0].0, "up");
        assert_eq!(
            got[0].1,
            bytes("05 00 ff ff 00 ff ff 00 00 03 00 00 ff ff 00 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 6c 65 66 74 3d 31 3b 62 75 74 74 6f 6e 3d 6c 65 66 74 3b 73 63 72 65 65 6e 2d 6c 6f 63 3d 33 3a 39 2c 34 3a 39 00")
        );
        // Let go over nothing with a press on an atom: the drop over the void —
        // over a null atom, over_location the EMPTY string, both controls the
        // map's, the press's icon pair and the release cell's screen-loc.
        let hit = live::Hit {
            src: Ref::Obj(1),
            name: "TESTOBJ".into(),
            location: Ref::Turf((2 << 16) | 3),
            params: "icon-x=5;icon-y=6;screen-loc=9:6,8:12".into(),
        };
        let got = mouse_frames(Some(&hit), None, "left", mods, false, Some(cell));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "drop");
        assert_eq!(
            got[0].1,
            bytes("07 00 92 00 00 ff ff 00 00 07 00 01 01 00 00 00 00 00 ff ff 00 00 00 03 03 00 02 00 04 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 6d 61 70 77 69 6e 64 6f 77 2e 6d 61 70 00 04 69 63 6f 6e 2d 78 3d 35 3b 69 63 6f 6e 2d 79 3d 36 3b 6c 65 66 74 3d 31 3b 62 75 74 74 6f 6e 3d 6c 65 66 74 3b 73 63 72 65 65 6e 2d 6c 6f 63 3d 33 3a 39 2c 34 3a 39 00")
        );
        // Nothing at all off the picture (no cell known), and nothing for a
        // press over nothing let go over something (stock's reading of that
        // last one is not recorded — open, see STATUS).
        assert!(mouse_frames(None, None, "left", mods, false, None).is_empty());
        assert!(mouse_frames(None, Some(&hit), "left", mods, false, Some(cell)).is_empty());
        // And a normal click still sends UP + CLICK only (unchanged).
        let got = mouse_frames(Some(&hit), Some(&hit), "left", mods, false, Some(cell));
        assert_eq!(got.iter().map(|(k, _)| *k).collect::<Vec<_>>(), vec!["up", "click"]);
    }
}
