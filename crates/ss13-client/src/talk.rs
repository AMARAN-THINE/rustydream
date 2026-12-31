//! The game's little windows to talk in (`saywindow`, `radiosaywindow`, `mewindow`, ..: any with a `say-input`), as one box over
//! the map. What is sent, and what is told to the server when one gives up, is what the game put on their buttons: that takes
//! the typing bubble away again.
use crate::browser::Browsers;
use byond_skin::skin::Effect;
use gtk4::{gdk, glib, prelude::*};
use std::cell::RefCell;
use std::rc::Rc;

const CSS: &str = "
.talk { padding: 5px 6px 5px 10px; background: rgba(27, 31, 38, 0.95); color: #dfe4ea; border: 1px solid #3a4350; border-radius: 4px; }
.talk label { color: #9aa5b4; font-size: 13px; }
.talk entry { min-height: 0; padding: 4px 7px; font-size: 14px; background: #11141a; color: #f0f2f5; border: 1px solid #3a4350; border-radius: 3px; box-shadow: none; outline: none; }
";

pub struct Talk {
    root: gtk4::Box,
    kind: gtk4::Label,
    entry: gtk4::Entry,
    /// The window it stands for, while it is open.
    open: RefCell<Option<String>>,
    pages: Browsers,
    map: gtk4::Widget,
}

/// What the box says it is for.
fn title(window: &str, own: &str) -> String {
    match window {
        "saywindow" => "Say",
        "radiosaywindow" => "Radio",
        "radiochannelsaywindow" => "Channel",
        "whisperwindow" => "Whisper",
        "emotewindow" => "Emote",
        "mewindow" => "Me",
        _ => own,
    }
    .to_string()
}

impl Talk {
    /// `map` gets the keyboard back.
    pub fn new(pages: &Browsers, map: &impl IsA<gtk4::Widget>) -> Rc<Talk> {
        let css = gtk4::CssProvider::new();
        css.load_from_string(CSS);
        gtk4::style_context_add_provider_for_display(&gdk::Display::default().expect("a display"), &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let root = gtk4::Box::builder().spacing(9).halign(gtk4::Align::Center).valign(gtk4::Align::End).margin_bottom(118).visible(false).css_classes(["talk"]).build();
        let (kind, entry) = (gtk4::Label::new(None), gtk4::Entry::builder().width_request(400).build());
        root.append(&kind);
        root.append(&entry);
        let me = Rc::new(Talk { root, kind, entry: entry.clone(), open: RefCell::default(), pages: pages.clone(), map: map.clone().upcast() });
        let t = Rc::downgrade(&me);
        entry.connect_activate(move |_| {
            if let Some(t) = t.upgrade() {
                t.done();
            }
        });
        // Clicking elsewhere with nothing typed gives up; with something typed the box waits.
        let (focus, t) = (gtk4::EventControllerFocus::new(), Rc::downgrade(&me));
        focus.connect_leave(move |_| {
            let t = t.clone();
            glib::idle_add_local_once(move || {
                if let Some(t) = t.upgrade().filter(|t| t.entry.text().trim().is_empty() && !t.has_focus()) {
                    t.cancel();
                }
            });
        });
        entry.add_controller(focus);
        me
    }

    pub fn widget(&self) -> &gtk4::Box {
        &self.root
    }

    fn has_focus(&self) -> bool {
        self.entry.state_flags().contains(gtk4::StateFlags::FOCUS_WITHIN)
    }

    /// The game shows or hides one of its windows.
    pub fn follow(&self, e: &Effect) {
        let Effect::Set { id, attr, value } = e else { return };
        let id = id.to_ascii_lowercase();
        let window = id.split_once('.').map_or(id.as_str(), |(set, elem)| if set == elem { set } else { "" });
        if attr != "is-visible" || window.is_empty() {
            return;
        }
        if value == "true" {
            let own = {
                let skin = self.pages.skin();
                // The first press can come before the server has made the window.
                if skin.elem(&format!("{window}.say-input")).is_none() {
                    return;
                }
                skin.elem(window).and_then(|e| e.get("title")).unwrap_or("").to_string()
            };
            // Pressed again while it is open: go on typing.
            if self.open.replace(Some(window.to_string())).as_deref() != Some(window) {
                self.entry.set_text("");
            }
            self.kind.set_text(&title(window, &own));
            self.root.set_visible(true);
            self.entry.grab_focus();
        } else if self.open.borrow().as_deref() == Some(window) {
            self.hide();
        }
    }

    fn hide(&self) {
        self.open.replace(None);
        self.entry.set_text("");
        let had = self.has_focus();
        self.root.set_visible(false);
        if had {
            self.map.grab_focus();
        }
    }

    /// Send what is typed.
    fn done(&self) {
        let text = self.entry.text().trim().to_string();
        let Some(window) = self.open.borrow().clone().filter(|_| !text.is_empty()) else {
            self.cancel();
            return;
        };
        self.pages.set(&format!("{window}.say-input"), "text", &text);
        self.press(&window, "accept");
    }

    /// Give up. False if it was not open.
    pub fn cancel(&self) -> bool {
        let Some(window) = self.open.borrow().clone() else { return false };
        self.press(&window, "cancel");
        true
    }

    /// Press a button of the window; it hides the window itself, but we do not rely on that.
    fn press(&self, window: &str, button: &str) {
        let id = format!("{window}.{button}");
        let command = self.pages.skin().elem(&id).map(|e| e.command().to_string()).unwrap_or_default();
        self.hide();
        self.pages.run(&command, Some(&id));
        self.pages.set(&format!("{window}.{window}"), "is-visible", "false");
    }
}
