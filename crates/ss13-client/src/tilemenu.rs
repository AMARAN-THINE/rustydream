//! The right-click menu: what is on the tile, and the verbs of the thing the mouse is on in that list.
use crate::live::Listed;
use byond_protocol::command::{Ref, VerbDef};
use gtk4::{gdk, glib, pango, prelude::*};
use std::rc::Rc;

/// A thing and its verbs, each with the one who runs it if that is not the thing itself.
pub struct Entry {
    pub thing: Listed,
    pub verbs: Vec<(Option<Ref>, VerbDef)>,
}

const CSS: &str = "
.tile-menu > contents { padding: 4px; background: #1b1f26; color: #dfe4ea; border: 1px solid #3a4350; border-radius: 6px; box-shadow: 0 4px 14px rgba(0, 0, 0, 0.5); }
.tile-menu button { min-height: 0; padding: 4px 10px 4px 6px; border: none; border-radius: 4px; background: none; box-shadow: none; font-weight: normal; }
.tile-menu button.on { background: #2c3644; }
.tile-menu button:hover { background: #37506e; }
.tile-menu .verbs { margin-left: 4px; padding-left: 4px; border-left: 1px solid #3a4350; }
.tile-menu .verbs button { padding-left: 10px; }
.tile-menu .none { color: #8791a0; padding: 5px 10px; }
";
const LONGEST: i32 = 420;

pub fn style(display: &gdk::Display) {
    let css = gtk4::CssProvider::new();
    css.load_from_string(CSS);
    gtk4::style_context_add_provider_for_display(display, &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
}

fn row(text: &str) -> (gtk4::Button, gtk4::Box) {
    let inside = gtk4::Box::new(gtk4::Orientation::Horizontal, 8);
    let label = gtk4::Label::builder().label(text).xalign(0.0).ellipsize(pango::EllipsizeMode::End).max_width_chars(34).build();
    inside.append(&label);
    (gtk4::Button::builder().child(&inside).focus_on_click(false).build(), inside)
}

fn scrolled(b: &gtk4::Box) -> gtk4::ScrolledWindow {
    gtk4::ScrolledWindow::builder().child(b).hscrollbar_policy(gtk4::PolicyType::Never).propagate_natural_height(true).propagate_natural_width(true).max_content_height(LONGEST).build()
}

/// Opens it with the corner at (`x`, `y`) of `over`; `pick` gets the numbers of the thing and of its verb, no verb for a click on
/// the thing itself.
pub fn open(over: &impl IsA<gtk4::Widget>, (x, y): (f64, f64), entries: Vec<Entry>, pick: impl Fn(usize, Option<usize>) + 'static) -> gtk4::Popover {
    let list = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
    // As high as the longest list of verbs: a menu that changes size under the mouse also jumps.
    let verbs = gtk4::Stack::builder().vhomogeneous(true).hhomogeneous(true).build();
    verbs.add_css_class("verbs");
    let both = gtk4::Box::new(gtk4::Orientation::Horizontal, 0);
    both.append(&scrolled(&list));
    both.append(&verbs);
    let menu = gtk4::Popover::builder().child(&both).has_arrow(false).position(gtk4::PositionType::Bottom).halign(gtk4::Align::Start).build();
    menu.add_css_class("tile-menu");
    menu.set_pointing_to(Some(&gdk::Rectangle::new(x as i32, y as i32, 1, 1)));
    menu.set_parent(over);
    let pick = Rc::new(pick);
    let mut rows: Vec<gtk4::Button> = vec![];
    for (n, e) in entries.iter().enumerate() {
        let (b, inside) = row(&e.thing.name);
        let picture = gtk4::Image::builder().pixel_size(24).build();
        if let Some((px, w, h)) = &e.thing.picture {
            let t = gdk::MemoryTexture::new(*w as i32, *h as i32, gdk::MemoryFormat::R8g8b8a8, &glib::Bytes::from(px), *w as usize * 4);
            picture.set_paintable(Some(&t));
        }
        inside.prepend(&picture);
        list.append(&b);
        let its = gtk4::Box::new(gtk4::Orientation::Vertical, 0);
        for (k, (_, v)) in e.verbs.iter().enumerate() {
            let (b, _) = row(&v.name);
            let about = v.desc.trim();
            b.set_tooltip_text(Some(about).filter(|a| !a.is_empty()));
            let (p, m) = (pick.clone(), menu.downgrade());
            b.connect_clicked(move |_| {
                if let Some(m) = m.upgrade() {
                    m.popdown();
                }
                p(n, Some(k));
            });
            its.append(&b);
        }
        if e.verbs.is_empty() {
            let none = gtk4::Label::builder().label("Nothing to do from here").xalign(0.0).build();
            none.add_css_class("none");
            its.append(&none);
        }
        verbs.add_named(&scrolled(&its), Some(&n.to_string()));
        rows.push(b);
    }
    let rows = Rc::new(rows);
    for (n, b) in rows.iter().enumerate() {
        let show = {
            let (v, all) = (verbs.downgrade(), Rc::downgrade(&rows));
            move || {
                let (Some(v), Some(all)) = (v.upgrade(), all.upgrade()) else { return };
                v.set_visible_child_name(&n.to_string());
                for (k, b) in all.iter().enumerate() {
                    if k == n {
                        b.add_css_class("on");
                    } else {
                        b.remove_css_class("on");
                    }
                }
            }
        };
        if n == 0 {
            show();
        }
        let (s, over) = (show.clone(), gtk4::EventControllerMotion::new());
        over.connect_enter(move |_, _, _| s());
        b.add_controller(over);
        let (p, m) = (pick.clone(), menu.downgrade());
        b.connect_clicked(move |_| {
            if let Some(m) = m.upgrade() {
                m.popdown();
            }
            p(n, None);
        });
    }
    menu.connect_closed(move |m| {
        let _keep = &rows;
        // Not at once: the button that was pressed is still to be told.
        let m = m.clone();
        glib::idle_add_local_once(move || m.unparent());
    });
    menu.popup();
    menu
}
