//! What you see on screen while Swoop works: its pointer, a pulse where it
//! clicks, and marks around things it wants to show you. The real pointer jumps
//! instantly; this one glides, so the motion is readable without slowing work.

use crate::eye::{color, set};
use crate::place;
use gtk::{cairo, gdk, glib, graphene, gsk, prelude::*};
use std::cell::{Cell, RefCell};
use std::f64::consts::TAU;
use std::rc::Rc;
use swoop_core::actions::Shape;
use swoop_core::engine::CursorKind;
use swoop_core::image::Rect;

const ARROW: f64 = 44.0;
const PULSE: f64 = 76.0;
/// Room around a drawn line for its width and the arrow head.
const PEN: f64 = 9.0;
const ARROW_LEN: f64 = 62.0;
/// 2 would be an ellipse; a bit more hugs words better.
const ROUND: f64 = 2.5;
/// Microseconds to draw a mark.
const DRAW: f64 = 260_000.0;

struct St {
    from: Cell<(f64, f64)>,
    to: Cell<(f64, f64)>,
    moved: Cell<i64>,
    pulse: Cell<i64>,
    tick: Cell<bool>,
    marks: RefCell<Vec<gtk::Widget>>,
    /// Where those are, labels included, and the squares their lines pass through.
    marked: RefCell<Vec<Px>>,
    lines: RefCell<Vec<Px>>,
    size: Cell<(f64, f64)>,
}

#[derive(Clone)]
pub struct Pointer {
    pub window: gtk::Window,
    fixed: gtk::Fixed,
    arrow: gtk::DrawingArea,
    pulse: gtk::DrawingArea,
    st: Rc<St>,
}

fn area(size: f64) -> gtk::DrawingArea {
    gtk::DrawingArea::builder().content_width(size as i32).content_height(size as i32).can_target(false).build()
}

fn put(fixed: &gtk::Fixed, w: &impl IsA<gtk::Widget>, x: f64, y: f64) {
    let t = gsk::Transform::new().translate(&graphene::Point::new(x as f32, y as f32));
    fixed.set_child_transform(w, Some(&t));
}

impl Pointer {
    pub fn new(app: &gtk::Application) -> Self {
        let window = gtk::Window::builder().application(app).decorated(false).resizable(true).can_focus(false).build();
        window.add_css_class("swoop-overlay");
        let fixed = gtk::Fixed::builder().can_target(false).overflow(gtk::Overflow::Hidden).build();
        window.set_child(Some(&fixed));
        let (arrow, pulse) = (area(ARROW), area(PULSE));
        fixed.put(&pulse, 0.0, 0.0);
        fixed.put(&arrow, 0.0, 0.0);
        arrow.set_draw_func(|a, cr, _, _| {
            let _ = draw_arrow(a, cr);
        });
        let st = Rc::new(St {
            from: Cell::new((0.0, 0.0)),
            to: Cell::new((0.0, 0.0)),
            moved: Cell::new(0),
            pulse: Cell::new(0),
            tick: Cell::new(false),
            marks: RefCell::new(vec![]),
            marked: RefCell::new(vec![]),
            lines: RefCell::new(vec![]),
            size: Cell::new((1.0, 1.0)),
        });
        let s = st.clone();
        pulse.set_draw_func(move |a, cr, _, _| {
            let age = (glib::monotonic_time() - s.pulse.get()) as f64 / 1e6;
            if s.pulse.get() == 0 || age > 0.32 {
                return;
            }
            let t = (age / 0.32).clamp(0.0, 1.0);
            let e = 1.0 - (1.0 - t).powi(3);
            set(cr, &color(a, "swoop_signal", (1.0, 0.78, 0.16)), 1.0 - t);
            cr.set_line_width(5.0 * (1.0 - t) + 1.0);
            cr.arc(PULSE / 2.0, PULSE / 2.0, 7.0 + e * 27.0, 0.0, TAU);
            let _ = cr.stroke();
        });
        place::setup_overlay(&window);
        Self { window, fixed, arrow, pulse, st }
    }

    pub fn show(&self, m: &gdk::Monitor) {
        let g = m.geometry();
        self.st.size.set((g.width() as f64, g.height() as f64));
        place::on_monitor(&self.window, m);
        place::position_overlay(&self.window, m);
        if !self.window.is_visible() {
            self.arrow.set_visible(false);
            self.window.set_visible(true);
            place::position_overlay(&self.window, m);
        }
    }

    pub fn hide(&self) {
        self.clear();
        self.arrow.set_visible(false);
        self.window.set_visible(false);
    }

    pub fn has_marks(&self) -> bool {
        !self.st.marks.borrow().is_empty()
    }

    pub fn clear(&self) {
        for w in self.st.marks.borrow_mut().drain(..) {
            self.fixed.remove(&w);
        }
        self.st.marked.borrow_mut().clear();
        self.st.lines.borrow_mut().clear();
    }

    /// Moves to a position given in screen fractions.
    pub fn go(&self, x: f64, y: f64, kind: &CursorKind) {
        let (w, h) = self.st.size.get();
        let to = (x * w, y * h);
        if self.arrow.is_visible() {
            self.st.from.set(self.now());
        } else {
            self.st.from.set(to);
            self.arrow.set_visible(true);
        }
        self.st.to.set(to);
        self.st.moved.set(glib::monotonic_time());
        if *kind == CursorKind::Click {
            self.st.pulse.set(glib::monotonic_time());
            put(&self.fixed, &self.pulse, to.0 - PULSE / 2.0, to.1 - PULSE / 2.0);
        }
        self.animate();
    }

    fn now(&self) -> (f64, f64) {
        let t = ((glib::monotonic_time() - self.st.moved.get()) as f64 / 1e6 / 0.11).clamp(0.0, 1.0);
        let t = if gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations()) { 1.0 - (1.0 - t).powi(3) } else { 1.0 };
        let (a, b) = (self.st.from.get(), self.st.to.get());
        (a.0 + (b.0 - a.0) * t, a.1 + (b.1 - a.1) * t)
    }

    fn animate(&self) {
        if self.st.tick.replace(true) {
            return;
        }
        let me = self.clone();
        self.fixed.add_tick_callback(move |_, _| {
            let (x, y) = me.now();
            put(&me.fixed, &me.arrow, x - 4.0, y - 3.0);
            me.pulse.queue_draw();
            let t = glib::monotonic_time();
            if t - me.st.moved.get() > 130_000 && t - me.st.pulse.get() > 360_000 {
                me.st.tick.set(false);
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
    }

    pub fn on_screen(&self) -> bool {
        self.window.is_visible() && self.arrow.is_visible()
    }

    /// Leaves the picture until the next move.
    pub fn aside(&self) {
        self.arrow.set_visible(false);
        self.st.pulse.set(0);
        self.pulse.queue_draw();
    }

    /// Whether something marked lies where the bar and an answer of this width go.
    pub fn behind(&self, width: f64, top: bool) -> bool {
        const TALL: f64 = 190.0;
        let (w, h) = self.st.size.get();
        let r = Px { x: (w - width) / 2.0, y: if top { 0.0 } else { h - TALL }, w: width, h: TALL };
        self.st.marked.borrow().iter().any(|m| m.meets(&r))
    }

    /// Everything we drew around things, in screen fractions. Only the lines and
    /// labels, so what is inside a box can still be seen.
    pub fn drawn(&self) -> Vec<Rect> {
        let (w, h) = self.st.size.get();
        self.st.lines.borrow().iter().map(|m| Rect { x: m.x / w, y: m.y / h, w: m.w / w, h: m.h / h }).collect()
    }

    /// Everywhere our pointer shows up during this move, in screen fractions.
    pub fn covers(&self) -> Vec<Rect> {
        let ((w, h), a, b) = (self.st.size.get(), self.st.from.get(), self.st.to.get());
        let square = |x: f64, y: f64, s: f64| Rect { x: x / w, y: y / h, w: s / w, h: s / h };
        let steps = ((b.0 - a.0).hypot(b.1 - a.1) / (ARROW * 0.8)).ceil().max(1.0) as usize;
        let mut v: Vec<_> = (0..=steps)
            .map(|i| {
                let t = i as f64 / steps as f64;
                square(a.0 + (b.0 - a.0) * t - 6.0, a.1 + (b.1 - a.1) * t - 6.0, ARROW + 4.0)
            })
            .collect();
        v.push(square(b.0 - PULSE / 2.0, b.1 - PULSE / 2.0, PULSE));
        v
    }

    /// Draws around something and names it. The area is the thing itself, in
    /// screen fractions; the drawing leaves some air around it.
    pub fn mark(&self, shape: Shape, area: Rect, label: &str, bar: Option<Rect>) {
        let (w, h) = self.st.size.get();
        let thing = Px { x: area.x * w, y: area.y * h, w: area.w * w, h: area.h * h };
        let tag = (!label.is_empty()).then(|| {
            let mut text: String = label.chars().take(48).collect();
            if label.chars().count() > 48 {
                text.push('…');
            }
            let l = gtk::Label::new(Some(&text));
            l.add_css_class("tag");
            self.fixed.put(&l, 0.0, 0.0);
            let (_, nat) = l.preferred_size();
            (l, nat.width() as f64, nat.height() as f64)
        });

        let lw = tag.as_ref().map_or(0.0, |t| t.1);
        let line = outline(shape, thing, w, lw);
        let mut b = line.iter().fold(Px { x: f64::MAX, y: f64::MAX, w: f64::MIN, h: f64::MIN }, |b, p| Px { x: b.x.min(p.0), y: b.y.min(p.1), w: b.w.max(p.0), h: b.h.max(p.1) });
        (b.w, b.h) = (b.w - b.x, b.h - b.y);
        let b = b.grow(PEN);

        let ink = gtk::DrawingArea::builder().content_width(b.w.ceil() as i32).content_height(b.h.ceil() as i32).can_target(false).build();
        let path: Vec<(f64, f64)> = line.iter().map(|p| (p.0 - b.x, p.1 - b.y)).collect();
        let still = gtk::Settings::default().is_some_and(|s| !s.is_gtk_enable_animations());
        let born = glib::monotonic_time();
        let done = move || if still { 1.0 } else { ((glib::monotonic_time() - born) as f64 / DRAW).clamp(0.0, 1.0) };
        ink.set_draw_func(move |a, cr, _, _| {
            let t = done();
            let _ = draw_line(a, cr, &path, 1.0 - (1.0 - t).powi(3), shape == Shape::Arrow);
        });
        ink.add_tick_callback(move |a, _| {
            a.queue_draw();
            if done() < 1.0 { glib::ControlFlow::Continue } else { glib::ControlFlow::Break }
        });
        self.fixed.put(&ink, 0.0, 0.0);
        put(&self.fixed, &ink, b.x, b.y);
        self.st.marks.borrow_mut().push(ink.upcast());
        self.st.marked.borrow_mut().push(b);
        for p in line.windows(2) {
            let n = ((p[1].0 - p[0].0).hypot(p[1].1 - p[0].1) / 8.0).ceil().max(1.0);
            let at = |i: f64| Px { x: p[0].0 + (p[1].0 - p[0].0) * i / n, y: p[0].1 + (p[1].1 - p[0].1) * i / n, w: 0.0, h: 0.0 };
            self.st.lines.borrow_mut().extend((0..n as usize).map(|i| at(i as f64).grow(5.0)));
        }
        if shape == Shape::Arrow {
            let tip = line[line.len() - 1];
            self.st.lines.borrow_mut().push(Px { x: tip.0, y: tip.1, w: 0.0, h: 0.0 }.grow(17.0));
        }

        if let Some((l, lw, lh)) = tag {
            let mid = b.y + b.h / 2.0 - lh / 2.0;
            let spots = if shape == Shape::Arrow {
                // At the arrow's tail, which is the end it was drawn from.
                let from = line[0];
                let x = if from.0 > thing.x + thing.w / 2.0 { from.0 + 6.0 } else { from.0 - lw - 6.0 };
                vec![(x, from.1 - lh / 2.0), (from.0 - lw / 2.0, from.1 + 6.0)]
            } else {
                vec![(b.x + b.w + 5.0, mid), (b.x - lw - 5.0, mid), (b.x + b.w / 2.0 - lw / 2.0, b.y + b.h + 5.0), (b.x + b.w / 2.0 - lw / 2.0, b.y - lh - 5.0), (b.x, b.y - lh - 5.0)]
            };
            // Beside it where there is room, and not on top of another mark or the bar.
            let mut taken = self.st.marked.borrow().clone();
            taken.extend(bar.map(|r| Px { x: r.x * w, y: r.y * h, w: r.w * w, h: r.h * h }));
            let fits = |&&(x, y): &&(f64, f64)| x >= 4.0 && y >= 4.0 && x + lw <= w - 4.0 && y + lh <= h - 4.0;
            let free = |&&(x, y): &&(f64, f64)| !taken.iter().any(|t| t.meets(&Px { x, y, w: lw, h: lh }));
            // A label over the thing's own top edge beats one off the screen.
            let on = spots.iter().filter(fits).find(free).or_else(|| spots.iter().find(fits));
            let (x, y) = on.copied().unwrap_or((b.x + b.w / 2.0 - lw / 2.0, b.y - lh / 2.0));
            let (x, y) = (x.min(w - lw - 4.0).max(4.0), y.min(h - lh - 4.0).max(4.0));
            put(&self.fixed, &l, x, y);
            self.st.marked.borrow_mut().push(Px { x, y, w: lw, h: lh });
            self.st.lines.borrow_mut().push(Px { x, y, w: lw, h: lh }.grow(4.0));
            self.st.marks.borrow_mut().push(l.upcast());
        }
    }
}

/// A rectangle in logical pixels.
#[derive(Clone, Copy)]
struct Px {
    x: f64,
    y: f64,
    w: f64,
    h: f64,
}

impl Px {
    fn grow(self, by: f64) -> Self {
        Self { x: self.x - by, y: self.y - by, w: self.w + by * 2.0, h: self.h + by * 2.0 }
    }
    fn meets(&self, o: &Self) -> bool {
        self.x < o.x + o.w && o.x < self.x + self.w && self.y < o.y + o.h && o.y < self.y + self.h
    }
}

/// The pen line for a shape around `r`, in drawing order.
fn outline(shape: Shape, r: Px, screen_w: f64, label_w: f64) -> Vec<(f64, f64)> {
    let (cx, cy) = (r.x + r.w / 2.0, r.y + r.h / 2.0);
    let pad = (r.h * 0.35).clamp(6.0, 12.0);
    let rounded = |r: Px, rad: f64| {
        let rad = rad.min(r.w / 2.0).min(r.h / 2.0);
        let mut v = vec![];
        // Clockwise from the top left corner.
        for (qx, qy, a) in [(r.x + r.w - rad, r.y + rad, -0.25), (r.x + r.w - rad, r.y + r.h - rad, 0.0), (r.x + rad, r.y + r.h - rad, 0.25), (r.x + rad, r.y + rad, 0.5)] {
            v.extend((0..=6).map(|i| (a + i as f64 / 24.0) * TAU).map(|t| (qx + rad * t.cos(), qy + rad * t.sin())));
        }
        let first = v[0];
        v.insert(0, (r.x + rad, r.y));
        v.push((r.x + rad, r.y));
        debug_assert!(first.1 >= r.y - 0.01);
        v
    };
    match shape {
        Shape::Circle => {
            let (a, b) = if (0.7..1.45).contains(&(r.w / r.h.max(1.0))) {
                let rad = (r.w / 2.0).hypot(r.h / 2.0) + 4.0;
                (rad, rad)
            } else if r.w >= r.h {
                oval(r.w / 2.0, r.h / 2.0)
            } else {
                let (b, a) = oval(r.h / 2.0, r.w / 2.0);
                (a, b)
            };
            let bend = |v: f64| v.signum() * v.abs().powf(2.0 / ROUND);
            // Starts at the upper left and overlaps itself a little, like a pen.
            let e = if a == b { |v: f64| v } else { bend };
            (0..=99).map(|i| (-0.36 + i as f64 / 96.0) * TAU).map(|t| (cx + a * e(t.cos()), cy + b * e(t.sin()))).collect()
        }
        Shape::Square if r.w < r.h * 3.0 && r.h < r.w * 3.0 => {
            let s = r.w.max(r.h) + pad * 2.0;
            rounded(Px { x: cx - s / 2.0, y: cy - s / 2.0, w: s, h: s }, 7.0)
        }
        Shape::Box | Shape::Square => rounded(r.grow(pad), 7.0),
        Shape::Underline => vec![(r.x - 2.0, r.y + r.h + 5.0), (r.x + r.w + 2.0, r.y + r.h + 5.0)],
        Shape::Arrow => {
            // In from whichever side has room for the arrow and its label.
            let side = if r.x + r.w + ARROW_LEN + label_w + 24.0 < screen_w { 1.0 } else { -1.0 };
            let tip = (cx + side * (r.w / 2.0 + 7.0), cy);
            let tail = (tip.0 + side * ARROW_LEN, cy + ARROW_LEN * 0.42);
            let bend = (tip.0 + side * ARROW_LEN * 0.62, cy);
            (0..=24).map(|i| i as f64 / 24.0).map(|t| {
                let q = |a: f64, b: f64, c: f64| (1.0 - t).powi(2) * a + 2.0 * t * (1.0 - t) * b + t * t * c;
                (q(tail.0, bend.0, tip.0), q(tail.1, bend.1, tip.1))
            }).collect()
        }
    }
}

/// Half axes of a soft-cornered oval that clears a half-size `w` by `h` box
/// without sticking out far past long words.
fn oval(w: f64, h: f64) -> (f64, f64) {
    let a = w + (0.32 * w + 4.0).min(1.8 * h + 6.0);
    let b = (h + 5.0) / (1.0 - ((w + 2.0) / a).powf(ROUND)).powf(1.0 / ROUND);
    (a, b)
}

fn draw_line(a: &gtk::DrawingArea, cr: &cairo::Context, path: &[(f64, f64)], t: f64, head: bool) -> Result<(), cairo::Error> {
    let long = |a: (f64, f64), b: (f64, f64)| (b.0 - a.0).hypot(b.1 - a.1);
    let mut left = path.windows(2).map(|p| long(p[0], p[1])).sum::<f64>() * t;
    let mut v = vec![path[0]];
    for p in path.windows(2) {
        let d = long(p[0], p[1]);
        if left <= 0.0 {
            break;
        }
        let k = if d > 0.0 { (left / d).min(1.0) } else { 1.0 };
        v.push((p[0].0 + (p[1].0 - p[0].0) * k, p[0].1 + (p[1].1 - p[0].1) * k));
        left -= d;
    }
    cr.set_line_cap(cairo::LineCap::Round);
    cr.set_line_join(cairo::LineJoin::Round);
    let n = v.len();
    // The dark edge keeps the line visible on white and on yellow.
    for (name, width, alpha) in [("swoop_ink", 7.5, 0.42), ("swoop_signal", 4.5, 1.0)] {
        cr.push_group();
        set(cr, &color(a, name, (1.0, 0.78, 0.16)), 1.0);
        cr.set_line_width(width);
        cr.move_to(v[0].0, v[0].1);
        v[1..].iter().for_each(|p| cr.line_to(p.0, p.1));
        if head && n > 2 {
            let (p, q) = (v[n - 1], v[n.saturating_sub(4)]);
            let dir = (p.1 - q.1).atan2(p.0 - q.0);
            for turn in [2.55, -2.55] {
                cr.move_to(p.0 + 15.0 * (dir + turn).cos(), p.1 + 15.0 * (dir + turn).sin());
                cr.line_to(p.0, p.1);
            }
        }
        cr.stroke()?;
        cr.pop_group_to_source()?;
        cr.paint_with_alpha(alpha)?;
    }
    Ok(())
}

/// A swept-back wing shape, readable on light and dark backgrounds.
fn draw_arrow(a: &gtk::DrawingArea, cr: &cairo::Context) -> Result<(), cairo::Error> {
    let path = |cr: &cairo::Context| {
        cr.move_to(4.0, 3.0);
        cr.curve_to(15.0, 8.0, 26.0, 13.0, 34.0, 18.5);
        cr.curve_to(28.0, 19.5, 22.5, 21.0, 19.5, 23.5);
        cr.curve_to(17.5, 26.5, 16.0, 31.0, 14.5, 37.0);
        cr.curve_to(10.0, 26.0, 6.5, 15.0, 4.0, 3.0);
        cr.close_path();
    };
    cr.set_line_join(cairo::LineJoin::Round);
    path(cr);
    set(cr, &color(a, "swoop_ink", (0.11, 0.15, 0.18)), 1.0);
    cr.set_line_width(5.0);
    cr.stroke_preserve()?;
    set(cr, &color(a, "swoop_signal", (1.0, 0.78, 0.16)), 1.0);
    cr.fill()
}
