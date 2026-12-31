//! The game's menu (`menu "menu"` of the skin), in a bar above the status panel.
use crate::browser::Browsers;
use byond_skin::dmf::{Elem, Set, SetKind};
use byond_skin::skin::Effect;
use gtk4::{gdk, gio, glib, prelude::*};
use std::cell::Cell;
use std::rc::Rc;

const CSS: &str = "
.menubar { background: #1b1f26; border-bottom: 1px solid #2b323d; padding: 0; min-height: 0; }
.menubar > item { padding: 3px 9px; min-height: 0; font-size: 12px; color: #c3cad4; border-radius: 0; }
.menubar > item:hover, .menubar > item:selected { background: #2c3644; color: #ffffff; }
.menubar popover > contents { background: #1b1f26; color: #dfe4ea; border: 1px solid #3a4350; border-radius: 4px; padding: 3px; }
.menubar popover modelbutton { min-height: 0; padding: 3px 8px; font-size: 12px; border-radius: 3px; }
.menubar popover modelbutton:hover, .menubar popover modelbutton:selected { background: #37506e; }
.menubar popover separator { margin: 3px 4px; }
";

#[derive(Debug, PartialEq)]
enum Node {
    Line,
    /// Its number in the set.
    Item(usize),
    Sub(String, Vec<Node>),
}

/// Whose `category` is the name of another is in that one's menu. Goonstation has a category, `&Game`, that is no item itself: a
/// menu too, where it is first named.
fn tree(set: &Set) -> Vec<Node> {
    let of = |e: &Elem| e.get("category").unwrap_or("").to_string();
    let is_menu = |name: &str| !name.is_empty() && set.elems.iter().any(|e| of(e) == name);
    fn under(set: &Set, name: &str, depth: u32, of: &dyn Fn(&Elem) -> String, is_menu: &dyn Fn(&str) -> bool) -> Vec<Node> {
        let mut out: Vec<Node> = vec![];
        for (i, e) in set.elems.iter().enumerate() {
            let category = of(e);
            if category != name {
                let stray = name.is_empty() && !set.elems.iter().any(|e| e.name() == category);
                if stray && !out.iter().any(|n| matches!(n, Node::Sub(s, _) if *s == category)) {
                    out.push(Node::Sub(category.clone(), under(set, &category, depth + 1, of, is_menu)));
                }
                continue;
            }
            out.push(match e.name() {
                "" => Node::Line,
                // The limit is for menus that contain each other.
                n if is_menu(n) && depth < 6 => Node::Sub(n.to_string(), under(set, n, depth + 1, of, is_menu)),
                _ => Node::Item(i),
            });
        }
        out
    }
    under(set, "", 0, &of, &is_menu)
}

/// `&File` with the letter underlined, as GTK writes it.
fn label(name: &str) -> String {
    name.replace('_', "__").replacen('&', "_", 1)
}

/// `Shift+F2` as GTK writes it.
fn shortcut(keys: &str) -> Option<String> {
    let (mods, key) = keys.rsplit_once('+').map_or(("", keys), |(m, k)| (m, k));
    let mods: String = mods.split('+').filter(|m| !m.is_empty()).map(|m| format!("<{m}>")).collect();
    let all = format!("{mods}{key}");
    gtk4::accelerator_parse(&all).map(|_| all)
}

pub struct MenuBar {
    bar: gtk4::PopoverMenuBar,
    actions: gio::SimpleActionGroup,
    pages: Browsers,
    map: gtk4::Widget,
    /// What the skin says has changed: only the marks, or anything.
    marks: Cell<bool>,
    all: Cell<bool>,
}

impl MenuBar {
    pub fn new(pages: &Browsers, map: &impl IsA<gtk4::Widget>) -> Rc<MenuBar> {
        let css = gtk4::CssProvider::new();
        css.load_from_string(CSS);
        gtk4::style_context_add_provider_for_display(&gdk::Display::default().expect("a display"), &css, gtk4::STYLE_PROVIDER_PRIORITY_APPLICATION);
        let bar = gtk4::PopoverMenuBar::from_model(None::<&gio::MenuModel>);
        bar.add_css_class("menubar");
        bar.set_visible(false);
        let actions = gio::SimpleActionGroup::new();
        bar.insert_action_group("game", Some(&actions));
        Rc::new(MenuBar { bar, actions, pages: pages.clone(), map: map.clone().upcast(), marks: Cell::new(false), all: Cell::new(true) })
    }

    pub fn widget(&self) -> &gtk4::PopoverMenuBar {
        &self.bar
    }

    /// Something of the skin changed; [`MenuBar::update`] shows it.
    pub fn follow(&self, e: &Effect) {
        match e {
            Effect::Set { id, attr, .. } => {
                let menu = id.split_once('.').is_some_and(|(set, _)| self.pages.skin().set_named(set).is_some_and(|s| s.kind == SetKind::Menu));
                match attr.as_str() {
                    "is-checked" if menu => self.marks.set(true),
                    _ if menu => self.all.set(true),
                    _ => {}
                }
            }
            _ => self.all.set(true),
        }
    }

    /// The menu of the main window. If the game hides it, it is still here: it would be hard to get back.
    fn set(&self) -> Option<Set> {
        let skin = self.pages.skin();
        let name = skin.elem("mainwindow").and_then(|e| e.get("menu")).filter(|m| !m.is_empty()).unwrap_or("menu").to_string();
        skin.set_named(&name).filter(|s| s.kind == SetKind::Menu).cloned()
    }

    pub fn update(self: &Rc<Self>) {
        let (all, marks) = (self.all.take(), self.marks.take());
        if !all && !marks {
            return;
        }
        let Some(set) = self.set() else {
            self.bar.set_visible(false);
            return;
        };
        if all {
            self.actions.list_actions().iter().for_each(|a| self.actions.remove_action(a));
            for (i, e) in set.elems.iter().enumerate().filter(|(_, e)| !e.name().is_empty()) {
                let name = format!("m{i}");
                let action = if e.bool("can-check") == Some(true) { gio::SimpleAction::new_stateful(&name, None, &false.to_variant()) } else { gio::SimpleAction::new(&name, None) };
                action.set_enabled(!e.is_disabled() && !e.command().is_empty() && !e.command().starts_with(".screenshot"));
                let me = Rc::downgrade(self);
                action.connect_activate(move |_, _| {
                    if let Some(me) = me.upgrade() {
                        me.chosen(i);
                    }
                });
                self.actions.add_action(&action);
            }
            self.bar.set_menu_model(Some(&model(&set, &tree(&set))));
            self.bar.set_visible(true);
        }
        for (i, _) in set.elems.iter().enumerate().filter(|(_, e)| e.bool("can-check") == Some(true)) {
            self.actions.change_action_state(&format!("m{i}"), &(set.elems[i].bool("is-checked") == Some(true)).to_variant());
        }
    }

    fn chosen(&self, i: usize) {
        let Some(set) = self.set() else { return };
        let Some(e) = set.elems.get(i) else { return };
        // The mark changes at once, as in BYOND; the game puts it right if it thinks otherwise.
        if e.bool("can-check") == Some(true) && !e.id.is_empty() {
            let mark = |e: &Elem, on: bool| self.pages.set(&format!("{}.{}", set.id, e.id), "is-checked", if on { "true" } else { "false" });
            match e.get("group").filter(|g| !g.is_empty()) {
                Some(g) => set.elems.iter().filter(|o| o.get("group") == Some(g) && !o.id.is_empty()).for_each(|o| mark(o, o.id == e.id)),
                None => mark(e, e.bool("is-checked") != Some(true)),
            }
        }
        // After the menu has closed: it gives the keyboard back to what had it.
        let (pages, map, command, id) = (self.pages.clone(), self.map.clone(), e.command().to_string(), format!("{}.{}", set.id, e.id));
        glib::idle_add_local_once(move || {
            map.grab_focus();
            pages.run(&command, Some(&id));
        });
    }
}

fn model(set: &Set, nodes: &[Node]) -> gio::Menu {
    let (menu, mut part) = (gio::Menu::new(), gio::Menu::new());
    // The bar itself has no parts.
    let top = nodes.iter().all(|n| matches!(n, Node::Sub(..)));
    for n in nodes {
        match n {
            Node::Line => {
                menu.append_section(None, &part);
                part = gio::Menu::new();
            }
            Node::Sub(name, inside) => (if top { &menu } else { &part }).append_submenu(Some(&label(name)), &model(set, inside)),
            Node::Item(i) => {
                let (name, keys) = set.elems[*i].menu_label();
                let item = gio::MenuItem::new(Some(&label(name)), Some(&format!("game.m{i}")));
                if let Some(keys) = keys.and_then(shortcut) {
                    item.set_attribute_value("accel", Some(&keys.to_variant()));
                }
                part.append_item(&item);
            }
        }
    }
    if !top {
        menu.append_section(None, &part);
    }
    menu
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn menus_in_menus() {
        let text = "menu \"menu\"\n\telem\n\t\tname = \"&File\"\n\t\tcommand = \"\"\n\telem \"q\"\n\t\tname = \"&Quit\"\n\t\tcommand = \".quit\"\n\t\tcategory = \"&File\"\n\telem\n\t\tname = \"\"\n\t\tcategory = \"&File\"\n\telem\n\t\tname = \"&More\"\n\t\tcategory = \"&File\"\n\telem \"x\"\n\t\tname = \"X\"\n\t\tcategory = \"&More\"\n\telem \"tg\"\n\t\tname = \"&Tg\"\n\t\tcategory = \"&Game\"\n\telem\n\t\tname = \"&Help\"\n\telem \"h\"\n\t\tname = \"&A\\tF1\"\n\t\tcategory = \"&Help\"\n";
        let d = byond_skin::dmf::Dmf::parse(text).unwrap();
        let sub = |n: &str, v| Node::Sub(n.into(), v);
        let want = vec![
            sub("&File", vec![Node::Item(1), Node::Line, sub("&More", vec![Node::Item(4)])]),
            sub("&Game", vec![Node::Item(5)]),
            sub("&Help", vec![Node::Item(7)]),
        ];
        assert_eq!(tree(&d.sets[0]), want);
        assert_eq!((label("&Quick_x"), d.sets[0].elems[7].menu_label()), ("_Quick__x".to_string(), ("&A", Some("F1"))));
    }
}
