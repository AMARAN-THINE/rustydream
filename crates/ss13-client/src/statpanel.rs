//! The status panel above the chat: the tabs of `Stat()`, then those with verbs. What it shows
//! is in [`byond_protocol::statpanel::Panel`]. Clicks on a row and the grid of verbs do what
//! fugue's shell/statpanelwidget.cpp does (Unlicense, commit 5a1db95); the looks are our own.
use crate::browser::Action;
use crate::maptext;
use byond_protocol::command::{kind, VerbDef};
use byond_protocol::driver::{Event, GameSession};
use byond_protocol::statpanel::{number, verb_tabs, Panel, Value, SELECT};
use gtk4::{gdk, glib, pango, prelude::*};
use std::cell::{Cell, RefCell};
use std::collections::{BTreeMap, HashMap};
use std::rc::Rc;
use std::time::{Duration, Instant};

const CONTROL: &str = "infowindow.info";
const COMMAND: u16 = 2;
/// How often the verbs are looked through, while appearances rain in.
const VERBS_EVERY: Duration = Duration::from_millis(300);
const CSS: &str = "
.stat { background: #171a1f; color: #dfe3e8; font-size: 13px; }
.stat .tabs { background: #1f2329; border-bottom: 1px solid #2f353d; padding: 0 6px; }
.stat .tab { background: none; border: none; box-shadow: none; outline-offset: -4px; border-radius: 0; min-height: 0; padding: 7px 10px 5px; border-bottom: 2px solid transparent; color: #98a2ae; font-weight: 500; }
.stat .tab:hover { color: #e8ebef; background: rgba(255, 255, 255, 0.04); }
.stat-menu .verb.on { color: #6db3f8; }
.stat .tab.on { color: #ffffff; border-bottom-color: #4f9cf0; }
.stat .rows { padding: 7px 16px 9px; }
.stat .name { color: #98a2ae; }
.stat .value { font-feature-settings: 'tnum'; }
.stat .link { color: #6db3f8; }
.stat .link:hover { color: #a5d0fb; text-decoration: underline; }
.stat .gap { min-height: 5px; }
.stat flowboxchild { padding: 0; }
.stat .verbs { padding: 7px 10px 9px; }
.stat .tab > button { background: none; border: none; box-shadow: none; min-height: 0; padding: 0; color: inherit; font-weight: inherit; }
.stat .tab arrow { min-width: 12px; min-height: 12px; }
.stat-menu > contents { background: #1f2329; border: 1px solid #39414b; border-radius: 6px; padding: 4px; color: #dfe3e8; font-size: 13px; }
.stat .verb, .stat-menu .verb { background: none; border: none; box-shadow: none; border-radius: 4px; min-height: 0; padding: 2px 8px; color: #dfe3e8; font-weight: normal; }
.stat .verb:hover, .stat-menu .verb:hover { background: #2b3139; color: #ffffff; }
.split > separator { background: #0f1114; }
.split > separator:hover { background: #4f9cf0; }
";

/// One line; made once, then only its texts change, or a click could fall between two of them.
struct Line {
    name: gtk4::Label,
    /// The icon and the value.
    what: gtk4::Box,
    icon: gtk4::Image,
    value: gtk4::Label,
    shown: RefCell<Option<Shown>>,
}

#[derive(PartialEq, Clone, Default)]
struct Shown {
    name: String,
    value: String,
    /// The appearance of something to click on.
    link: Option<u32>,
    icon: bool,
}

struct Inner {
    all: gtk4::Box,
    tabs: gtk4::FlowBox,
    pages: gtk4::Stack,
    rows: gtk4::Grid,
    verbs: gtk4::FlowBox,
    lines: RefCell<Vec<Line>>,
    panel: RefCell<Panel>,
    commands: RefCell<BTreeMap<String, Vec<VerbDef>>>,
    /// Names, icon files and states of appearances.
    looks: RefCell<HashMap<u32, (String, Option<u32>, String, u8)>>,
    /// `None`: asked for, or not an icon.
    icons: RefCell<HashMap<u32, Option<byond_icons::Icon>>>,
    wanted: RefCell<Vec<u32>>,
    /// What the row under the button was when it was pressed.
    pressed: RefCell<Option<(usize, Shown)>>,
    rows_changed: Cell<bool>,
    tabs_changed: Cell<bool>,
    verbs_changed: Cell<bool>,
    verbs_seen: Cell<Option<Instant>>,
    act: Box<dyn Fn(Action)>,
    fill: Box<dyn Fn(&str)>,
}

#[derive(Clone)]
pub struct StatPanel(Rc<Inner>);

impl StatPanel {
    /// `act` gets what is to be done, `fill` the start of a command the player has to finish.
    pub fn new(act: impl Fn(Action) + 'static, fill: impl Fn(&str) + 'static) -> StatPanel {
        if let Some(d) = gdk::Display::default() {
            let css = gtk4::CssProvider::new();
            css.load_from_string(CSS);
            gtk4::style_context_add_provider_for_display(&d, &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
        }
        let flow = |class: &str, columns| {
            let f = gtk4::FlowBox::builder().selection_mode(gtk4::SelectionMode::None).max_children_per_line(columns).valign(gtk4::Align::Start).build();
            f.add_css_class(class);
            f
        };
        let tabs = flow("tabs", 12);
        let verbs = flow("verbs", 4);
        verbs.set_homogeneous(true);
        verbs.set_min_children_per_line(2);
        let rows = gtk4::Grid::builder().column_spacing(14).row_spacing(2).build();
        rows.add_css_class("rows");
        let pages = gtk4::Stack::new();
        for (name, page) in [("rows", rows.upcast_ref::<gtk4::Widget>()), ("verbs", verbs.upcast_ref())] {
            let scroll = gtk4::ScrolledWindow::builder().child(page).hscrollbar_policy(gtk4::PolicyType::Never).vexpand(true).build();
            pages.add_named(&scroll, Some(name));
        }
        let all = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        all.add_css_class("stat");
        all.append(&tabs);
        all.append(&pages);
        StatPanel(Rc::new(Inner {
            all,
            tabs,
            pages,
            rows,
            verbs,
            lines: Default::default(),
            panel: Default::default(),
            commands: Default::default(),
            looks: Default::default(),
            icons: Default::default(),
            wanted: Default::default(),
            pressed: Default::default(),
            rows_changed: Cell::new(true),
            tabs_changed: Cell::new(true),
            verbs_changed: Cell::new(true),
            verbs_seen: Cell::new(None),
            act: Box::new(act),
            fill: Box::new(fill),
        }))
    }

    pub fn widget(&self) -> &gtk4::Widget {
        self.0.all.upcast_ref()
    }

    pub fn absorb(&self, ev: &Event) {
        let i = &self.0;
        match ev {
            Event::Stat(f) => {
                let (tab, tabs) = (i.panel.borrow().selected, f.tabs.is_some());
                if i.panel.borrow_mut().apply(f) {
                    i.rows_changed.set(true);
                }
                if tabs || i.panel.borrow().selected != tab {
                    i.tabs_changed.set(true);
                }
            }
            Event::Datum(d) => {
                let look = (d.name.replace('\u{fffd}', ""), d.icon_file, d.icon_state.clone(), d.dir);
                if i.looks.borrow_mut().insert(d.reference, look.clone()).is_none_or(|old| old != look) && i.panel.borrow().rows.iter().any(|r| matches!(r.value, Value::Atom { appearance, .. } if appearance == d.reference)) {
                    i.rows_changed.set(true);
                }
                if !d.verbs.is_empty() {
                    i.verbs_changed.set(true);
                }
            }
            Event::Verb(_) => i.verbs_changed.set(true),
            Event::File { id, data: Some(data) } if i.icons.borrow().get(id).is_some_and(Option::is_none) => {
                let icon = byond_icons::Icon::read(std::io::Cursor::new(data)).ok();
                i.icons.borrow_mut().insert(*id, icon);
                i.lines.borrow().iter().for_each(|l| drop(l.shown.take()));
                i.rows_changed.set(true);
            }
            _ => {}
        }
    }

    /// Icons in rows, to be asked for once.
    pub fn missing_files(&self) -> Vec<u32> {
        self.0.wanted.take()
    }

    /// Bring the window up to date with what [`Self::absorb`] saw.
    pub fn update(&self, gs: &GameSession) {
        let i = &self.0;
        if i.verbs_changed.get() && i.verbs_seen.get().is_none_or(|t| t.elapsed() > VERBS_EVERY) {
            i.verbs_seen.set(Some(Instant::now()));
            i.verbs_changed.set(false);
            let new = verb_tabs(&gs.my_verbs());
            if *i.commands.borrow() != new {
                i.tabs_changed.set(true);
                i.rows_changed.set(true);
                // The tab we are on keeps its name, not its place.
                let mut p = i.panel.borrow_mut();
                if p.on_verbs() && !p.tabs.is_empty() {
                    let name = i.commands.borrow().keys().nth(p.selected - p.tabs.len()).cloned();
                    let place = name.and_then(|n| new.keys().position(|k| *k == n));
                    p.selected = place.map_or(p.selected.min(p.tabs.len() + new.len().saturating_sub(1)), |n| p.tabs.len() + n);
                }
                i.commands.replace(new);
            }
        }
        if i.tabs_changed.take() {
            self.show_tabs();
        }
        if i.rows_changed.take() {
            if i.panel.borrow().on_verbs() {
                self.show_verbs();
            } else {
                self.show_rows();
            }
        }
    }

    fn show_tabs(&self) {
        let i = &self.0;
        empty(&i.tabs);
        let p = i.panel.borrow();
        let admins = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        let menu = gtk4::Popover::builder().child(&admins).has_arrow(false).build();
        menu.add_css_class("stat-menu");
        let mut chosen = None;
        let commands = i.commands.borrow();
        for (n, name) in p.tabs.iter().chain(commands.keys()).enumerate() {
            let admin = admin_tab(name);
            let label = gtk4::Label::builder().label(admin.unwrap_or(name)).xalign(0.0).build();
            let b = gtk4::Button::builder().child(&label).can_focus(false).focus_on_click(false).build();
            b.add_css_class(if admin.is_some() { "verb" } else { "tab" });
            if n == p.selected {
                b.add_css_class("on");
                chosen = admin;
            }
            let (me, m) = (Rc::downgrade(i), menu.downgrade());
            b.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.popdown();
                }
                if let Some(me) = me.upgrade() {
                    let ask = me.panel.borrow_mut().select(n);
                    (me.act)(Action::Send(SELECT, ask));
                    me.tabs_changed.set(true);
                    me.rows_changed.set(true);
                }
            });
            if admin.is_some() {
                admins.append(&b);
            } else {
                i.tabs.insert(&unfocused(&b), -1);
            }
        }
        if admins.first_child().is_some() {
            let b = gtk4::MenuButton::builder().label(chosen.map_or("Admin".into(), |c| format!("Admin: {c}"))).popover(&menu).can_focus(false).focus_on_click(false).build();
            b.add_css_class("tab");
            if chosen.is_some() {
                b.add_css_class("on");
            }
            i.tabs.insert(&unfocused(&b), -1);
        }
    }

    fn show_verbs(&self) {
        let i = &self.0;
        empty(&i.verbs);
        i.pages.set_visible_child_name("verbs");
        let p = i.panel.borrow();
        let commands = i.commands.borrow();
        for v in commands.values().nth(p.selected - p.tabs.len()).into_iter().flatten() {
            let label = gtk4::Label::builder().label(&v.name).xalign(0.0).ellipsize(pango::EllipsizeMode::End).build();
            let b = gtk4::Button::builder().child(&label).can_focus(false).focus_on_click(false).build();
            b.add_css_class("verb");
            let about = v.desc.trim();
            b.set_tooltip_text(Some(if about.is_empty() { &v.name } else { about }));
            let (me, line, ask) = (Rc::downgrade(i), v.name.replace(' ', "-"), !v.args.is_empty());
            b.connect_clicked(move |_| {
                let Some(me) = me.upgrade() else { return };
                if ask {
                    (me.fill)(&format!("{line} "));
                } else {
                    (me.act)(Action::Verb(line.clone()));
                }
            });
            i.verbs.insert(&unfocused(&b), -1);
        }
    }

    fn show_rows(&self) {
        let i = &self.0;
        i.pages.set_visible_child_name("rows");
        let new: Vec<Shown> = i.panel.borrow().rows.iter().map(|r| self.shown(&r.name, &r.value)).collect();
        let mut lines = i.lines.borrow_mut();
        while lines.len() < new.len() {
            let line = self.line(lines.len());
            lines.push(line);
        }
        let mut above_blank = true;
        for (n, line) in lines.iter().enumerate() {
            let Some(s) = new.get(n) else {
                line.name.set_visible(false);
                line.what.set_visible(false);
                line.shown.take();
                continue;
            };
            // Games set rows apart with empty ones: one gap is enough, and none at the top.
            let blank = s.name.trim().is_empty() && s.value.trim().is_empty() && s.link.is_none();
            line.what.set_visible(!blank || !above_blank);
            above_blank = blank;
            if line.shown.borrow().as_ref() == Some(s) {
                continue;
            }
            line.name.set_visible(!blank);
            line.value.set_visible(!blank);
            line.name.set_markup(&maptext::markup(&s.name));
            line.value.set_markup(&maptext::markup(&s.value));
            let picture = s.link.filter(|_| s.icon).and_then(|l| self.picture(l));
            line.icon.set_visible(picture.is_some());
            line.icon.set_paintable(picture.as_ref());
            for (w, class, on) in [(line.what.upcast_ref::<gtk4::Widget>(), "gap", blank), (line.value.upcast_ref(), "link", s.link.is_some())] {
                if on {
                    w.add_css_class(class);
                } else {
                    w.remove_css_class(class);
                }
            }
            line.value.set_cursor_from_name(s.link.map(|_| "pointer"));
            line.icon.set_cursor_from_name(s.link.map(|_| "pointer"));
            line.shown.replace(Some(s.clone()));
        }
    }

    fn shown(&self, name: &str, value: &Value) -> Shown {
        let i = &self.0;
        let mut s = Shown { name: name.to_string(), ..Default::default() };
        match value {
            Value::Text(t) => s.value.clone_from(t),
            Value::Num(n) => s.value = number(*n),
            Value::Atom { src, appearance } => {
                if let Some((name, file, _, _)) = i.looks.borrow().get(appearance) {
                    // A name is not HTML.
                    s.value = glib::markup_escape_text(name).into();
                    if let Some(f) = file {
                        let mut icons = i.icons.borrow_mut();
                        s.icon = icons.get(f).is_some_and(Option::is_some);
                        if !icons.contains_key(f) {
                            icons.insert(*f, None);
                            i.wanted.borrow_mut().push(*f);
                        }
                    }
                }
                s.link = src.map(|_| *appearance);
            }
            Value::Empty | Value::Other => {}
        }
        s
    }

    fn picture(&self, appearance: u32) -> Option<gdk::Texture> {
        let (looks, icons) = (self.0.looks.borrow(), self.0.icons.borrow());
        let (_, file, state, dir) = looks.get(&appearance)?;
        let icon = icons.get(file.as_ref()?)?.as_ref()?;
        let state = icon.state(state).or_else(|| icon.state(""))?;
        let f = icon.frame(state, crate::dmi_dir(*dir, state.dirs), 0);
        let bytes = glib::Bytes::from_owned(icon.crop(&f));
        Some(gdk::MemoryTexture::new(f.width as i32, f.height as i32, gdk::MemoryFormat::R8g8b8a8, &bytes, f.width as usize * 4).upcast())
    }

    fn line(&self, n: usize) -> Line {
        let label = |class: &str| {
            let l = gtk4::Label::builder().xalign(0.0).yalign(0.0).wrap(true).wrap_mode(pango::WrapMode::WordChar).build();
            l.add_css_class(class);
            l
        };
        let line = Line {
            name: label("name"),
            what: gtk4::Box::new(gtk4::Orientation::Horizontal, 0),
            icon: gtk4::Image::builder().pixel_size(24).margin_end(7).visible(false).build(),
            value: label("value"),
            shown: Default::default(),
        };
        line.name.set_wrap(false);
        line.value.set_hexpand(true);
        line.what.append(&line.icon);
        line.what.append(&line.value);
        self.0.rows.attach(&line.name, 0, n as i32, 1, 1);
        self.0.rows.attach(&line.what, 1, n as i32, 1, 1);
        let click = gtk4::GestureClick::builder().button(0).build();
        let at = move |i: &Inner| i.lines.borrow().get(n).and_then(|l| l.shown.borrow().clone()).filter(|s| s.link.is_some()).map(|s| (n, s));
        let me = Rc::downgrade(&self.0);
        click.connect_pressed(move |c, presses, _, _| {
            let Some(me) = me.upgrade() else { return };
            let row = at(&me);
            if presses % 2 == 0 && row.is_some() {
                me.click(n, kind::DBL_CLICK, c);
            }
            me.pressed.replace(row);
        });
        let me = Rc::downgrade(&self.0);
        click.connect_released(move |c, _, _, _| {
            let Some(me) = me.upgrade() else { return };
            let pressed = me.pressed.take();
            // The row may be another one by now.
            if pressed.is_some() && pressed == at(&me) {
                me.click(n, kind::CLICK, c);
            }
        });
        line.what.add_controller(click);
        line
    }
}

impl Inner {
    fn click(&self, row: usize, kind: u16, c: &gtk4::GestureClick) {
        let button = match c.current_button() {
            gdk::BUTTON_PRIMARY => "left",
            gdk::BUTTON_MIDDLE => "middle",
            _ => return,
        };
        let m = crate::interface::mods(c.current_event_state());
        let keys: String = [(m.ctrl, "ctrl"), (m.shift, "shift"), (m.alt, "alt")].iter().filter(|k| k.0).map(|k| format!("{}=1;", k.1)).collect();
        if let Some(f) = self.panel.borrow().click(row, kind, CONTROL, &format!("{button}=1;{keys}button={button}")) {
            (self.act)(Action::Send(COMMAND, f));
        }
    }
}

/// In a FlowBox each thing sits in a child that would take the keyboard from the game.
fn unfocused(w: &impl IsA<gtk4::Widget>) -> gtk4::FlowBoxChild {
    let c = gtk4::FlowBoxChild::builder().child(w).focusable(false).can_focus(false).build();
    c.set_css_classes(&["plain"]);
    c
}

/// Goonstation starts the names of its many tabs for admins with the emoji of the flag letter A
/// (_std/defines/admin.dm:17), which GTK draws many times as large as the text. They go into a menu.
fn admin_tab(name: &str) -> Option<&str> {
    name.strip_prefix('\u{1f1e6}').map(str::trim)
}

fn empty(f: &gtk4::FlowBox) {
    while let Some(c) = f.first_child() {
        f.remove(&c);
    }
}
