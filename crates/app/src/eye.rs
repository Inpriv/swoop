//! The falcon's eye at the head of the bar. It is the status light: it looks
//! where Swoop acts, circles while the model thinks, swells with your voice,
//! and half-closes while you have the mouse.

use gtk::{cairo, gdk, glib, prelude::*};
use std::cell::{Cell, RefCell};
use std::f64::consts::{PI, TAU};
use std::rc::Rc;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mood {
    Open,
    Thinking,
    Acting,
    Listening,
    Paused,
    NeedsYou,
}

struct St {
    mood: Cell<Mood>,
    level: Cell<f64>,
    shown_level: Cell<f64>,
    /// Where to look, -1..1 on both axes, and where the eye is on its way there.
    gaze: Cell<(f64, f64)>,
    shown_gaze: Cell<(f64, f64)>,
    lid: Cell<f64>,
    blink: Cell<f64>,
    turn: Cell<f64>,
    last: Cell<i64>,
    tick: RefCell<Option<gtk::TickCallbackId>>,
}

#[derive(Clone)]
pub struct Eye {
    pub area: gtk::DrawingArea,
    st: Rc<St>,
}

pub fn color(w: &impl IsA<gtk::Widget>, name: &str, fallback: (f32, f32, f32)) -> gdk::RGBA {
    #[allow(deprecated)]
    w.style_context().lookup_color(name).unwrap_or(gdk::RGBA::new(fallback.0, fallback.1, fallback.2, 1.0))
}

pub fn set(cr: &cairo::Context, c: &gdk::RGBA, a: f64) {
    cr.set_source_rgba(c.red() as f64, c.green() as f64, c.blue() as f64, c.alpha() as f64 * a);
}

impl Eye {
    pub fn new() -> Self {
        let area = gtk::DrawingArea::builder().content_width(60).content_height(58).build();
        let st = Rc::new(St {
            mood: Cell::new(Mood::Open),
            level: Cell::new(0.0),
            shown_level: Cell::new(0.0),
            gaze: Cell::new((0.0, 0.0)),
            shown_gaze: Cell::new((0.0, 0.0)),
            lid: Cell::new(0.0),
            blink: Cell::new(0.0),
            turn: Cell::new(0.0),
            last: Cell::new(0),
            tick: RefCell::new(None),
        });
        let s = st.clone();
        area.set_draw_func(move |a, cr, w, h| {
            let _ = draw(a, cr, w as f64, h as f64, &s);
        });
        Self { area, st }
    }

    pub fn mood(&self, m: Mood) {
        if self.st.mood.replace(m) != m {
            if m != Mood::Listening {
                self.st.level.set(0.0);
            }
            self.wake();
        }
    }
    pub fn level(&self, v: f64) {
        self.st.level.set(v);
        self.wake();
    }
    pub fn look(&self, x: f64, y: f64) {
        self.st.gaze.set((x.clamp(-1.0, 1.0), y.clamp(-1.0, 1.0)));
        self.wake();
    }
    pub fn blink(&self) {
        self.st.blink.set(1.0);
        self.wake();
    }

    /// Animates only while something is moving, so an idle bar costs nothing.
    fn wake(&self) {
        if self.st.tick.borrow().is_some() {
            return;
        }
        let animate = gtk::Settings::default().is_none_or(|s| s.is_gtk_enable_animations());
        let st = self.st.clone();
        st.last.set(0);
        let id = self.area.add_tick_callback(move |a, clock| {
            let now = clock.frame_time();
            let dt = if st.last.get() == 0 { 0.016 } else { ((now - st.last.get()) as f64 / 1e6).min(0.05) };
            st.last.set(now);
            let ease = |from: f64, to: f64, rate: f64| if animate { from + (to - from) * (1.0 - (-dt * rate).exp()) } else { to };
            let (g, s) = (st.gaze.get(), st.shown_gaze.get());
            let new = (ease(s.0, g.0, 22.0), ease(s.1, g.1, 22.0));
            st.shown_gaze.set(new);
            let lid = match st.mood.get() {
                Mood::Paused => 0.5,
                Mood::Thinking => 0.16,
                _ => 0.0,
            };
            st.lid.set(ease(st.lid.get(), lid, 16.0));
            st.shown_level.set(ease(st.shown_level.get(), st.level.get(), 20.0));
            st.blink.set((st.blink.get() - dt * 5.5).max(0.0));
            let spins = matches!(st.mood.get(), Mood::Thinking) && animate;
            if spins {
                st.turn.set((st.turn.get() + dt * 5.2) % TAU);
            }
            a.queue_draw();
            let still = (new.0 - g.0).abs() + (new.1 - g.1).abs() < 0.01
                && (st.lid.get() - lid).abs() < 0.01
                && (st.shown_level.get() - st.level.get()).abs() < 0.01
                && st.blink.get() == 0.0;
            if still && !spins && st.mood.get() != Mood::Listening {
                // Removing the callback from inside itself: Break does that.
                *st.tick.borrow_mut() = None;
                return glib::ControlFlow::Break;
            }
            glib::ControlFlow::Continue
        });
        *self.st.tick.borrow_mut() = Some(id);
    }
}

/// The outline of the dark marking around the eye.
pub fn brow(cr: &cairo::Context, cx: f64, cy: f64, h: f64) {
    cr.move_to(cx - 18.0, cy - 5.0);
    cr.curve_to(cx - 19.0, cy + 9.0, cx - 17.0, cy + 19.0, cx - 21.0, h + 1.0);
    cr.line_to(cx - 1.0, h + 1.0);
    cr.curve_to(cx - 2.0, cy + 21.0, cx + 9.0, cy + 20.0, cx + 16.0, cy + 9.0);
    // Tapers to a point past the eye, as the bird's brow does.
    cr.curve_to(cx + 19.0, cy + 3.0, cx + 24.0, cy - 1.0, cx + 29.0, cy - 2.0);
    cr.curve_to(cx + 23.0, cy - 5.0, cx + 19.0, cy - 9.0, cx + 14.0, cy - 13.5);
    cr.curve_to(cx + 4.0, cy - 21.0, cx - 16.0, cy - 20.0, cx - 18.0, cy - 5.0);
}

fn draw(a: &gtk::DrawingArea, cr: &cairo::Context, w: f64, h: f64, st: &St) -> Result<(), cairo::Error> {
    let mood = st.mood.get();
    let signal = color(a, "swoop_signal", (1.0, 0.78, 0.16));
    let mask = color(a, "swoop_mask", (0.13, 0.16, 0.2));
    let ink = color(a, "swoop_ink", (0.11, 0.15, 0.18));
    let text = color(a, "swoop_text", (0.95, 0.96, 0.96));
    let needs = mood == Mood::NeedsYou;
    let (cx, cy) = (w / 2.0 - 0.5, h.min(58.0) / 2.0 - 2.5);

    // The dark stripe below a peregrine's eye, following the bar's rounded end.
    if !needs {
        cr.save()?;
        cr.new_path();
        // Beside several lines of text the stripe runs on to the bottom corner.
        cr.arc(29.0, h - 29.0, 29.0, PI / 2.0, PI);
        cr.arc(29.0, 29.0, 29.0, PI, PI * 1.5);
        cr.line_to(w, 0.0);
        cr.line_to(w, h);
        cr.close_path();
        cr.clip();
        set(cr, &mask, 1.0);
        brow(cr, cx, cy, h);
        cr.fill()?;
        cr.restore()?;
    }

    let ring = if needs { &ink } else { &signal };
    let r = 12.6 + st.shown_level.get() * 3.2;
    // Pupil: nearly the whole eye, as in the bird.
    let (gx, gy) = st.shown_gaze.get();
    set(cr, &ink, 1.0);
    cr.arc(cx, cy, r, 0.0, TAU);
    cr.fill()?;
    set(cr, &text, 0.95);
    cr.arc(cx - 2.6 + gx * 5.2, cy - 3.4 + gy * 4.6, 2.5, 0.0, TAU);
    cr.fill()?;

    // Lids close from above and below, in the colour around them.
    let lid = st.lid.get().max((st.blink.get() * PI).sin().max(0.0));
    if lid > 0.01 {
        cr.save()?;
        cr.arc(cx, cy, r + 0.6, 0.0, TAU);
        cr.clip();
        set(cr, if needs { &signal } else { &mask }, 1.0);
        cr.rectangle(cx - r - 1.0, cy - r - 1.0, 2.0 * r + 2.0, (2.0 * r + 1.0) * lid * 0.68);
        cr.fill()?;
        let up = (2.0 * r + 1.0) * lid * 0.34;
        cr.rectangle(cx - r - 1.0, cy + r + 1.0 - up, 2.0 * r + 2.0, up);
        cr.fill()?;
        cr.restore()?;
    }

    cr.set_line_width(3.1);
    cr.set_line_cap(cairo::LineCap::Round);
    if mood == Mood::Thinking {
        set(cr, ring, 0.32);
        cr.arc(cx, cy, r, 0.0, TAU);
        cr.stroke()?;
        set(cr, ring, 1.0);
        let t = st.turn.get() - PI / 2.0;
        cr.arc(cx, cy, r, t, t + 1.7);
    } else {
        set(cr, ring, if mood == Mood::Paused { 0.55 } else { 1.0 });
        cr.arc(cx, cy, r, 0.0, TAU);
    }
    cr.stroke()
}
