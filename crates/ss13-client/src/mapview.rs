//! The widget that shows the map: one texture, scaled by the graphics card.
use gtk4::{gdk, glib, graphene, gsk, prelude::*, subclass::prelude::*};
use std::cell::{Cell, RefCell};

/// How the map picture lies in its widget: scale and left, top edge.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Fit(pub f64, pub f64, pub f64);

impl Fit {
    pub fn new((w, h): (f64, f64), (pw, ph): (f64, f64)) -> Fit {
        let z = (w / pw).min(h / ph);
        Fit(z, (w - pw * z) / 2.0, (h - ph * z) / 2.0)
    }

    pub fn pixel(self, x: f64, y: f64) -> Option<(u32, u32)> {
        let (px, py) = ((x - self.1) / self.0, (y - self.2) / self.0);
        (px >= 0.0 && py >= 0.0 && px.is_finite() && py.is_finite()).then_some((px as u32, py as u32))
    }
}

/// BYOND's `zoom-mode` of a map.
#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Zoom {
    /// Hard-edged up to the next whole size, then smoothly down to the real one: all pixels look
    /// equally big. With hard edges alone some rows are 2 high and some 3, and as the picture
    /// scrolls those change places: everything seems to ripple.
    #[default]
    Normal,
    /// Hard edges only.
    Distort,
    /// Smooth only.
    Blur,
}

impl Zoom {
    pub fn named(s: &str) -> Zoom {
        match s.to_ascii_lowercase().as_str() {
            "distort" => Zoom::Distort,
            "blur" => Zoom::Blur,
            _ => Zoom::Normal,
        }
    }

    /// How many times to enlarge with hard edges before the smooth part, for `z` screen pixels to one of ours.
    fn whole(self, z: f64) -> Option<u32> {
        let near = (z - z.round()).abs() < 1e-3;
        (self == Zoom::Normal && !near && z > 1.0).then(|| z.ceil().min(8.0) as u32)
    }
}

mod imp {
    use super::*;

    pub struct MapView {
        pub texture: RefCell<Option<gdk::Texture>>,
        pub fit: Cell<Fit>,
        pub zoom: Cell<Zoom>,
        /// The texture enlarged, and how many times.
        pub large: RefCell<Option<(gdk::Texture, u32)>>,
        /// The size of the picture; the texture may already have that in which it is shown.
        pub size: Cell<(u32, u32)>,
    }

    impl Default for MapView {
        fn default() -> Self {
            MapView { texture: RefCell::default(), fit: Cell::new(Fit(1.0, 0.0, 0.0)), zoom: Cell::default(), large: RefCell::default(), size: Cell::default() }
        }
    }

    #[glib::object_subclass]
    impl ObjectSubclass for MapView {
        const NAME: &'static str = "Ss13MapView";
        type Type = super::MapView;
        type ParentType = gtk4::Widget;
    }

    impl ObjectImpl for MapView {}

    impl WidgetImpl for MapView {
        fn snapshot(&self, snapshot: &gtk4::Snapshot) {
            let (w, h) = (self.obj().width() as f64, self.obj().height() as f64);
            snapshot.append_color(&gdk::RGBA::BLACK, &graphene::Rect::new(0.0, 0.0, w as f32, h as f32));
            if let Some(t) = &*self.texture.borrow() {
                let (tw, th) = (self.size.get().0 as f64, self.size.get().1 as f64);
                let f = Fit::new((w, h), (tw, th));
                self.fit.set(f);
                let at = graphene::Rect::new(f.1 as f32, f.2 as f32, (tw * f.0) as f32, (th * f.0) as f32);
                let native = self.obj().native();
                let scale = native.as_ref().and_then(|n| n.surface()).map_or(1.0, |s| s.property::<f64>("scale"));
                if (t.width() as u32, t.height() as u32) != self.size.get() {
                    // Pixel for pixel, so not between two of them.
                    let whole = |v: f64| ((v * scale).round() / scale) as f32;
                    let at = graphene::Rect::new(whole(f.1), whole(f.2), (t.width() as f64 / scale) as f32, (t.height() as f64 / scale) as f32);
                    let exact = (tw * f.0 * scale - t.width() as f64).abs() < 1.0;
                    snapshot.append_scaled_texture(t, if exact { gsk::ScalingFilter::Nearest } else { gsk::ScalingFilter::Linear }, &if exact { at } else { graphene::Rect::new(f.1 as f32, f.2 as f32, (tw * f.0) as f32, (th * f.0) as f32) });
                    return;
                }
                let Some((n, r)) = self.zoom.get().whole(f.0 * scale).zip(native.and_then(|n| n.renderer())) else {
                    // Smaller: with hard edges whole rows would be left out.
                    let blur = self.zoom.get() == Zoom::Blur || f.0 * scale < 0.999;
                    snapshot.append_scaled_texture(t, if blur { gsk::ScalingFilter::Linear } else { gsk::ScalingFilter::Nearest }, &at);
                    return;
                };
                let mut large = self.large.borrow_mut();
                if large.as_ref().is_none_or(|l| l.1 != n) {
                    let all = graphene::Rect::new(0.0, 0.0, (tw * n as f64) as f32, (th * n as f64) as f32);
                    let node = gsk::TextureScaleNode::new(t, &all, gsk::ScalingFilter::Nearest);
                    *large = Some((r.render_texture(node, Some(&all)), n));
                }
                if let Some((l, _)) = &*large {
                    snapshot.append_scaled_texture(l, gsk::ScalingFilter::Linear, &at);
                }
            }
        }
    }
}

/// How dmabufs call red, green, blue, alpha ("AB24"), and lines one after the other.
const RGBA: u32 = 0x3432_4241;
const LINEAR: u64 = 0;

glib::wrapper! {
    pub struct MapView(ObjectSubclass<imp::MapView>) @extends gtk4::Widget;
}

impl MapView {
    pub fn new() -> MapView {
        glib::Object::builder().property("hexpand", true).property("vexpand", true).property("focusable", true).build()
    }

    /// RGBA, multiplied by alpha.
    pub fn show(&self, rgba: Vec<u8>, w: u32, h: u32) {
        self.imp().size.set((w, h));
        self.show_scaled(ss13_draw::Done::Pixels(rgba), w, h);
    }

    /// One that was made in the size [`MapView::wanted`].
    pub fn show_scaled(&self, picture: ss13_draw::Done, w: u32, h: u32) {
        let t: gdk::Texture = match picture {
            ss13_draw::Done::Pixels(rgba) => gdk::MemoryTexture::new(w as i32, h as i32, gdk::MemoryFormat::R8g8b8a8Premultiplied, &glib::Bytes::from_owned(rgba), w as usize * 4).upcast(),
            ss13_draw::Done::Shared(p) => {
                let b = gdk::DmabufTextureBuilder::new();
                b.set_display(&self.display());
                b.set_width(w);
                b.set_height(h);
                b.set_fourcc(RGBA);
                b.set_modifier(LINEAR);
                b.set_premultiplied(true);
                b.set_n_planes(1);
                b.set_fd(0, p.fd());
                b.set_offset(0, p.offset);
                b.set_stride(0, p.stride);
                // SAFETY: `p` keeps the file open, and its memory as it is, until GTK lets go of it.
                match unsafe { b.build_with_release_func(move || drop(p)) } {
                    Ok(t) => t,
                    Err(e) => return eprintln!("play: a picture can not be shown: {e}"),
                }
            }
        };
        *self.imp().texture.borrow_mut() = Some(t);
        self.imp().large.take();
        self.queue_draw();
    }

    /// The picture as it is shown.
    pub fn picture(&self) -> Option<gdk::Texture> {
        self.imp().texture.borrow().clone()
    }

    /// Can the window use pictures that lie in the memory of the chip?
    pub fn takes_shared(&self) -> bool {
        self.display().dmabuf_formats().contains(RGBA, LINEAR)
    }

    /// In which size the painter should give a picture of `size`. Small screens only: a big picture costs more to
    /// fetch from the chip than it saves.
    pub fn wanted(&self, size: (u32, u32)) -> Option<(u32, u32)> {
        self.imp().size.set(size);
        let (w, h) = (self.width() as f64, self.height() as f64);
        let scale = self.native().and_then(|n| n.surface()).map_or(1.0, |s| s.property::<f64>("scale"));
        if size.0 == 0 || w < 1.0 || h < 1.0 {
            return None;
        }
        let z = Fit::new((w, h), (size.0 as f64, size.1 as f64)).0 * scale;
        // Smaller than it is: always, or rows are left out, other ones with each step.
        let smaller = z < 0.999 && self.imp().zoom.get() != Zoom::Blur;
        (smaller || self.imp().zoom.get().whole(z).is_some_and(|_| z < 2.0)).then_some(())?;
        Some(((size.0 as f64 * z).round() as u32, (size.1 as f64 * z).round() as u32))
    }

    pub fn set_zoom(&self, zoom: Zoom) {
        if self.imp().zoom.replace(zoom) != zoom {
            self.imp().large.take();
            self.queue_draw();
        }
    }

    /// The pixel of the picture at a place in the widget.
    pub fn pixel(&self, x: f64, y: f64) -> Option<(u32, u32)> {
        self.imp().fit.get().pixel(x, y)
    }
}

#[cfg(test)]
mod tests {
    use super::{Fit, Zoom};

    #[test]
    fn zoom_modes() {
        let n = Zoom::named("normal");
        assert_eq!((n.whole(2.52), n.whole(3.0), n.whole(0.7)), (Some(3), None, None));
        assert_eq!((Zoom::named("Distort").whole(2.52), Zoom::named("blur").whole(2.52)), (None, None));
    }

    #[test]
    fn the_map_fills_its_place() {
        // twice as wide as needed: centred
        let f = Fit::new((1600.0, 480.0), (800.0, 480.0));
        assert_eq!(f, Fit(1.0, 400.0, 0.0));
        assert_eq!((f.pixel(400.0, 0.0), f.pixel(399.0, 0.0), f.pixel(410.0, 20.0)), (Some((0, 0)), None, Some((10, 20))));
        let f = Fit::new((1600.0, 960.0), (800.0, 480.0));
        assert_eq!(f.pixel(21.0, 41.0), Some((10, 20)));
    }
}
