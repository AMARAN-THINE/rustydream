//! The game's questions: `input()`, `input() in list` and `alert()`. The DM code waits for the
//! answer, so every way out of a window sends one.
use byond_protocol::command::accepts;
use byond_protocol::ui::{self, Alert, Frame, Prompt, Value, ACCEPTS_PASSWORD};
use gtk4::{gdk, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::rc::Rc;

type Send = Rc<dyn Fn((u16, Vec<u8>))>;

/// A list on screen. The answers with its choices do not say whose they are: first come, first served.
struct List {
    id: u32,
    rows: gtk4::ListBox,
    default: String,
    window: gtk4::Window,
}

#[derive(Clone)]
pub struct Questions {
    parent: gtk4::Window,
    send: Send,
    /// Lists that wait for their names.
    unnamed: Rc<RefCell<Vec<List>>>,
    /// Lists that wait for what the chosen name stands for.
    chosen: Rc<RefCell<Vec<u32>>>,
}

impl Questions {
    pub fn new(parent: &gtk4::Window, send: impl Fn((u16, Vec<u8>)) + 'static) -> Questions {
        Questions { parent: parent.clone(), send: Rc::new(send), unnamed: Rc::default(), chosen: Rc::default() }
    }

    /// Follow a frame. `false` if it is no question.
    pub fn frame(&self, f: &Frame) -> bool {
        match f {
            Frame::Prompt(p) if p.is_list() => self.list(p),
            Frame::Prompt(p) => self.input(p),
            Frame::Alert(a) => self.alert(a),
            Frame::Choices(names) => self.names(names),
            Frame::Choice(value, _) => {
                if !self.chosen.borrow().is_empty() {
                    let id = self.chosen.borrow_mut().remove(0);
                    (self.send)(ui::prompt_reply(id, value));
                }
            }
            _ => return false,
        }
        true
    }

    fn window(&self, title: &str, other: &str, message: &str) -> (gtk4::Window, gtk4::Box, gtk4::Box) {
        let title = if title.is_empty() { other } else { title };
        let window = gtk4::Window::builder().title(title).default_width(420).modal(true).transient_for(&self.parent).build();
        crate::name_window(&window);
        let all = gtk4::Box::builder().orientation(gtk4::Orientation::Vertical).spacing(12).margin_top(16).margin_bottom(16).margin_start(16).margin_end(16).build();
        let text = gtk4::Label::builder().label(message).wrap(true).xalign(0.0).max_width_chars(60).visible(!message.is_empty()).build();
        let body = gtk4::Box::new(gtk4::Orientation::Vertical, 8);
        body.set_vexpand(true);
        let buttons = gtk4::Box::builder().spacing(8).halign(gtk4::Align::End).build();
        all.append(&text);
        all.append(&body);
        all.append(&buttons);
        window.set_child(Some(&all));
        (window, body, buttons)
    }

    /// Closing `window` in whatever way sends `without`, unless an answer went out before. Esc closes.
    fn closing(&self, window: &gtk4::Window, answered: Rc<Cell<bool>>, without: (u16, Vec<u8>)) {
        let send = self.send.clone();
        window.connect_close_request(move |_| {
            if !answered.replace(true) {
                send(without.clone());
            }
            glib::Propagation::Proceed
        });
        let keys = gtk4::EventControllerKey::new();
        let w = window.downgrade();
        keys.connect_key_pressed(move |_, key, _, _| {
            if key != gdk::Key::Escape {
                return glib::Propagation::Proceed;
            }
            if let Some(w) = w.upgrade() {
                w.close();
            }
            glib::Propagation::Stop
        });
        window.add_controller(keys);
    }

    fn alert(&self, a: &Alert) {
        let (window, _, row) = self.window(&a.title, "Space Station 13", &a.message);
        let answered = Rc::new(Cell::new(false));
        let mut names = a.buttons.clone();
        if names.is_empty() {
            names.push("Ok".into());
        }
        for name in &names {
            let b = gtk4::Button::with_label(name);
            let (send, done, w, reply) = (self.send.clone(), answered.clone(), window.downgrade(), ui::alert_reply(a.id, name));
            b.connect_clicked(move |_| {
                if !done.replace(true) {
                    send(reply.clone());
                }
                if let Some(w) = w.upgrade() {
                    w.close();
                }
            });
            row.append(&b);
        }
        // There is no answer for "closed": the last button is mostly the harmless one.
        self.closing(&window, answered, ui::alert_reply(a.id, names.last().map_or("", |n| n)));
        window.present();
    }

    fn input(&self, p: &Prompt) {
        let (window, body, row) = self.window(&p.title, "Input", &p.message);
        let answered = Rc::new(Cell::new(false));
        let ok = gtk4::Button::builder().label("OK").css_classes(["suggested-action"]).build();
        // What is typed now.
        let typed: Rc<dyn Fn() -> String> = if p.accepts(accepts::MESSAGE) {
            let text = gtk4::TextView::builder().wrap_mode(gtk4::WrapMode::WordChar).accepts_tab(false).build();
            text.buffer().set_text(&p.default);
            text.buffer().place_cursor(&text.buffer().end_iter());
            body.append(&gtk4::ScrolledWindow::builder().child(&text).height_request(180).vexpand(true).build());
            text.grab_focus();
            Rc::new(move || {
                let b = text.buffer();
                b.text(&b.start_iter(), &b.end_iter(), true).to_string()
            })
        } else if p.accepts(accepts::COLOR) {
            let start = gdk::RGBA::parse(p.default.as_str()).unwrap_or(gdk::RGBA::WHITE);
            let color = gtk4::ColorDialogButton::builder().dialog(&gtk4::ColorDialog::builder().with_alpha(false).build()).rgba(&start).build();
            body.append(&color);
            Rc::new(move || {
                let c = color.rgba();
                let byte = |v: f32| (v * 255.0).round() as u8;
                format!("#{:02x}{:02x}{:02x}", byte(c.red()), byte(c.green()), byte(c.blue()))
            })
        } else {
            let entry = gtk4::Entry::builder().text(&p.default).visibility(!p.accepts(ACCEPTS_PASSWORD)).build();
            body.append(&entry);
            // A number wants to be one.
            let (o, q) = (ok.downgrade(), p.clone());
            let check = move |e: &gtk4::Entry| {
                if let Some(o) = o.upgrade() {
                    o.set_sensitive(q.answer(Some(&e.text())).is_some());
                }
            };
            check(&entry);
            entry.connect_changed(check);
            let o = ok.downgrade();
            entry.connect_activate(move |_| {
                if let Some(o) = o.upgrade().filter(|o| o.is_sensitive()) {
                    o.emit_clicked();
                }
            });
            entry.grab_focus();
            Rc::new(move || entry.text().to_string())
        };
        self.cancel(&window, &row);
        let (send, done, w, q) = (self.send.clone(), answered.clone(), window.downgrade(), p.clone());
        ok.connect_clicked(move |_| {
            // None: does not fit, or nothing we can answer with yet (files). The window stays.
            let Some(reply) = q.answer(Some(&typed())) else { return };
            if !done.replace(true) {
                send(reply);
            }
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        row.append(&ok);
        self.closing(&window, answered, ui::prompt_reply(p.id, &Value::Null));
        window.present();
    }

    fn cancel(&self, window: &gtk4::Window, row: &gtk4::Box) {
        let b = gtk4::Button::with_label("Cancel");
        let w = window.downgrade();
        b.connect_clicked(move |_| {
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        row.append(&b);
    }

    fn list(&self, p: &Prompt) {
        let (window, body, row) = self.window(&p.title, "Choose", &p.message);
        let answered = Rc::new(Cell::new(false));
        let filter = gtk4::SearchEntry::new();
        let rows = gtk4::ListBox::new();
        let f = filter.clone();
        rows.set_filter_func(move |r| f.text().is_empty() || name_of(r).to_lowercase().contains(&f.text().to_lowercase()));
        let r = rows.clone();
        filter.connect_search_changed(move |f| {
            r.invalidate_filter();
            let fits = |r: &gtk4::ListBoxRow| name_of(r).to_lowercase().contains(&f.text().to_lowercase());
            let mut all = (0..).map_while(|i| r.row_at_index(i));
            if !r.selected_row().is_some_and(|r| fits(&r)) {
                r.select_row(all.find(fits).as_ref());
            }
        });
        filter.set_search_delay(0);
        body.append(&filter);
        body.append(&gtk4::ScrolledWindow::builder().child(&rows).height_request(300).vexpand(true).build());
        self.cancel(&window, &row);
        let ok = gtk4::Button::builder().label("OK").css_classes(["suggested-action"]).build();
        row.append(&ok);
        let (me, done, w, id) = (self.clone(), answered.clone(), window.downgrade(), p.id);
        let choose = Rc::new(move |r: &gtk4::ListBoxRow| {
            if !done.replace(true) {
                me.chosen.borrow_mut().push(id);
                (me.send)(ui::choice_lookup(id, &name_of(r)));
            }
            if let Some(w) = w.upgrade() {
                w.close();
            }
        });
        let c = choose.clone();
        rows.connect_row_activated(move |_, r| c(r));
        rows.set_activate_on_single_click(false);
        let r = rows.clone();
        let o = ok.downgrade();
        filter.connect_activate(move |_| {
            if let Some(o) = o.upgrade() {
                o.emit_clicked();
            }
        });
        ok.connect_clicked(move |_| {
            if let Some(r) = r.selected_row() {
                choose(&r);
            }
        });
        self.closing(&window, answered, ui::prompt_reply(p.id, &Value::Null));
        self.unnamed.borrow_mut().push(List { id: p.id, rows, default: p.default.clone(), window: window.clone() });
        (self.send)(ui::choices_request(p.id, "", 0));
        window.present();
    }

    fn names(&self, names: &[String]) {
        if self.unnamed.borrow().is_empty() {
            return;
        }
        let list = self.unnamed.borrow_mut().remove(0);
        if !list.window.is_visible() {
            return; // closed before they came
        }
        for n in names {
            list.rows.append(&gtk4::Label::builder().label(n).xalign(0.0).margin_start(6).margin_top(3).margin_bottom(3).build());
        }
        let at = names.iter().position(|n| *n == list.default).unwrap_or(0);
        list.rows.select_row(list.rows.row_at_index(at as i32).as_ref());
        if std::env::var_os("SS13_TIMES").is_some() {
            eprintln!("list {}: {} names", list.id, names.len());
        }
    }
}

fn name_of(r: &gtk4::ListBoxRow) -> String {
    r.child().and_downcast::<gtk4::Label>().map(|l| l.text().to_string()).unwrap_or_default()
}

#[cfg(test)]
mod tests {
    use byond_protocol::ui;

    fn hex(s: &str) -> Vec<u8> {
        s.split_whitespace().map(|b| u8::from_str_radix(b, 16).unwrap()).collect()
    }

    // List-prompt frames captured 2026-12-30 from DreamDaemon 516.1694 on
    // :52123 running re/chatworld's PICKIT/PICKMOB verbs (examples/promptflow
    // printed them; the sends below are the frames promptflow put on the wire
    // for the same exchanges).
    const PICK_PROMPT: &str =
        "4c 69 73 74 00 61 6c 70 68 61 00 50 69 63 6b 20 6f 6e 65 3a 00 00 00 00 00 00 40 00 00 00 00";
    const PICKMOB_PROMPT: &str =
        "4d 6f 62 73 00 00 50 69 63 6b 20 61 20 6d 6f 62 3a 00 00 00 00 00 00 40 00 00 00 00";
    const CHOICES: &str = "03 00 61 6c 70 68 61 00 62 65 74 61 00 67 61 6d 6d 61 00";
    const NO_CHOICES: &str = "00 00";
    const ASKED: &str = "00 00 00 00 00 00 00 00 00";
    const LOOKUP: &str = "62 65 74 61 20 00 00 00 00 00 00 00 00 00";
    const TEXT_REPLY: &str = "04 62 65 74 61 00 00 00 00 00";

    #[test]
    fn captured_string_list_prompt_is_a_list() {
        let f = byond_protocol::ui::Frame::parse(0x62, &hex(PICK_PROMPT)).expect("parse");
        let byond_protocol::ui::Frame::Prompt(p) = f else {
            panic!("not a prompt: {f:?}")
        };
        assert_eq!(p.title, "List");
        assert_eq!(p.default, "alpha");
        assert_eq!(p.message, "Pick one:");
        assert_eq!(p.accepts.scope, [0x00, 0x40]);
        assert!(p.is_list());
        // A typed answer is refused for lists (the crate's rule); only the
        // choice flow or cancel may answer.
        assert!(p.answer(Some("beta")).is_none());
        assert!(p.answer(None).is_some());
    }

    #[test]
    fn captured_mob_list_prompt_has_no_default_and_is_a_list() {
        let f = byond_protocol::ui::Frame::parse(0x62, &hex(PICKMOB_PROMPT)).expect("parse");
        let byond_protocol::ui::Frame::Prompt(p) = f else {
            panic!("not a prompt")
        };
        assert_eq!(p.title, "Mobs");
        assert_eq!(p.default, "");
        assert!(p.is_list());
    }

    #[test]
    fn captured_choices_frames_parse() {
        let f = byond_protocol::ui::Frame::parse(0x3f, &hex(CHOICES)).expect("parse");
        assert_eq!(
            f,
            byond_protocol::ui::Frame::Choices(vec![
                "alpha".to_string(),
                "beta".to_string(),
                "gamma".to_string()
            ])
        );
        // What a reference list (in world.mob) sent: zero names.
        let f = byond_protocol::ui::Frame::parse(0x3f, &hex(NO_CHOICES)).expect("parse");
        assert_eq!(f, byond_protocol::ui::Frame::Choices(vec![]));
    }

    #[test]
    fn choice_flow_sends_match_captured_frames() {
        // What promptflow sent for PICKIT, byte for byte.
        assert_eq!(ui::choices_request(0, "", 0), (0x64, hex(ASKED)));
        assert_eq!(ui::choice_lookup(0, "beta"), (0x63, hex(LOOKUP)));
        // The text reply that produced "PICKLOG pick=beta" on DD stdout.
        assert_eq!(
            ui::prompt_reply(0, &ui::Value::Text("beta".into())),
            (0x62, hex(TEXT_REPLY))
        );
    }
}
