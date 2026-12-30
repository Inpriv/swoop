//! The box you type into. It starts as one line and grows with the text. The
//! OpenRouter key goes into a field of its own, which hides what is typed.

use gtk::{gdk, glib, pango, prelude::*};
use std::cell::Cell;
use std::rc::Rc;

/// Eight lines. More text than that scrolls.
const MOST: i32 = 176;

pub struct Prompt {
    pub area: gtk::Box,
    pub view: gtk::TextView,
    secret: gtk::Entry,
    lines: gtk::Overlay,
    hint: gtk::Label,
    /// An input method is in the middle of a word and needs Enter and the arrows.
    composing: Rc<Cell<bool>>,
    /// The program is changing the text, not the user.
    ours: Cell<bool>,
}

impl Prompt {
    pub fn new() -> Self {
        let view = gtk::TextView::builder().wrap_mode(gtk::WrapMode::WordChar).accepts_tab(false).hexpand(true).build();
        view.update_property(&[gtk::accessible::Property::Label("Task"), gtk::accessible::Property::MultiLine(true)]);
        // Grows to about eight lines, then scrolls.
        let scroll = gtk::ScrolledWindow::builder()
            .child(&view)
            .hscrollbar_policy(gtk::PolicyType::Never)
            .vscrollbar_policy(gtk::PolicyType::External)
            .propagate_natural_height(true)
            .max_content_height(MOST)
            .hexpand(true)
            .build();
        // The text view scrolls to a new line before the box has grown to fit it, and
        // would then stay there with the first line out of sight.
        // Text that fits never needs to be scrolled.
        let adj = scroll.vadjustment();
        let settle = |a: &gtk::Adjustment| {
            if a.value() > 0.0 && a.upper() <= MOST as f64 {
                let a = a.clone();
                glib::idle_add_local_once(move || {
                    if a.upper() <= MOST as f64 {
                        a.set_value(0.0);
                    }
                });
            }
        };
        adj.connect_value_changed(settle);
        adj.connect_changed(settle);
        let hint = gtk::Label::builder().xalign(0.0).yalign(0.0).ellipsize(pango::EllipsizeMode::End).can_target(false).build();
        hint.add_css_class("hint");
        let lines = gtk::Overlay::builder().child(&scroll).valign(gtk::Align::Center).hexpand(true).build();
        lines.add_css_class("lines");
        lines.add_overlay(&hint);
        let secret = gtk::Entry::builder().hexpand(true).valign(gtk::Align::Center).has_frame(false).visibility(false).visible(false).build();
        let area = gtk::Box::builder().hexpand(true).build();
        area.append(&lines);
        area.append(&secret);

        let composing = Rc::new(Cell::new(false));
        let (c, h) = (composing.clone(), hint.clone());
        view.connect_preedit_changed(move |v, s| {
            c.set(!s.is_empty());
            h.set_visible(s.is_empty() && v.buffer().char_count() == 0);
        });
        let h = hint.clone();
        view.buffer().connect_changed(move |b| h.set_visible(b.char_count() == 0));
        Self { area, view, secret, lines, hint, composing, ours: Cell::new(false) }
    }

    fn is_secret(&self) -> bool {
        self.secret.get_visible()
    }

    pub fn set_secret(&self, on: bool) {
        self.secret.set_visible(on);
        self.lines.set_visible(!on);
    }

    pub fn on_secret(&self, f: impl Fn() + 'static) {
        self.secret.connect_activate(move |_| f());
    }

    pub fn text(&self) -> String {
        if self.is_secret() {
            return self.secret.text().into();
        }
        let b = self.view.buffer();
        b.text(&b.start_iter(), &b.end_iter(), false).into()
    }

    pub fn set_text(&self, t: &str) {
        self.ours.set(true);
        self.secret.set_text("");
        let b = self.view.buffer();
        b.set_text(t);
        b.place_cursor(&b.end_iter());
        self.show_cursor();
        self.ours.set(false);
    }

    pub fn set_hint(&self, t: &str) {
        self.hint.set_label(t);
        self.secret.set_placeholder_text(Some(t));
    }

    pub fn grab_focus(&self) {
        if self.is_secret() {
            self.secret.grab_focus();
        } else {
            self.view.grab_focus();
        }
    }

    pub fn composing(&self) -> bool {
        self.composing.get()
    }

    /// Whether the change being reported came from the user.
    pub fn by_user(&self) -> bool {
        !self.ours.get()
    }

    /// Where the cursor is, in characters.
    pub fn cursor(&self) -> usize {
        let b = self.view.buffer();
        b.cursor_position().max(0) as usize
    }

    /// Puts `t` in place of these characters, as one step for Ctrl+Z.
    pub fn replace(&self, from: usize, to: usize, t: &str) {
        self.ours.set(true);
        let b = self.view.buffer();
        b.begin_user_action();
        let mut start = b.iter_at_offset(from as i32);
        b.delete(&mut start, &mut b.iter_at_offset(to as i32));
        b.insert(&mut start, t);
        b.end_user_action();
        b.place_cursor(&start);
        self.show_cursor();
        self.ours.set(false);
    }

    fn show_cursor(&self) {
        self.view.scroll_mark_onscreen(&self.view.buffer().get_insert());
    }

    /// Whether Up or Down would leave the text, counting wrapped lines too.
    pub fn at_edge(&self, k: gdk::Key) -> bool {
        let b = self.view.buffer();
        let mut i = b.iter_at_mark(&b.get_insert());
        if k == gdk::Key::Up {
            !self.view.backward_display_line(&mut i)
        } else {
            // Moving down from the last line only goes to its end.
            let (now, _) = self.view.line_yrange(&i);
            let y = self.view.iter_location(&i).y();
            self.view.forward_display_line(&mut i);
            self.view.line_yrange(&i).0 == now && self.view.iter_location(&i).y() == y
        }
    }
}
