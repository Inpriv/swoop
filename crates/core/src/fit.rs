//! Works out how big the thing under a point is, so a highlight can go around
//! all of it. Models are good at pointing and poor at measuring, and the pixels
//! are right here.

use crate::image::{Frame, Rect};

/// How much of the surroundings belongs to the thing.
#[derive(Debug, Clone, Copy, PartialEq)]
pub enum Want {
    /// The words or picture, or the button they sit on.
    Item,
    /// Also a field or cell that is wider than its text.
    Block,
    /// Only the words.
    Text,
}

/// A box in grid cells; x1 and y1 are exclusive.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Part {
    x0: i32,
    y0: i32,
    x1: i32,
    y1: i32,
    /// Cells of its own colour.
    n: i32,
    frame: bool,
    edge: bool,
}

impl Part {
    fn w(&self) -> i32 {
        self.x1 - self.x0
    }
    fn h(&self) -> i32 {
        self.y1 - self.y0
    }
    fn join(&mut self, o: &Part) {
        self.x0 = self.x0.min(o.x0);
        self.y0 = self.y0.min(o.y0);
        self.x1 = self.x1.max(o.x1);
        self.y1 = self.y1.max(o.y1);
    }
    fn holds(&self, o: &Part) -> bool {
        self.x0 <= o.x0 && self.y0 <= o.y0 && self.x1 >= o.x1 && self.y1 >= o.y1
    }
    fn far(&self, x: i32, y: i32) -> i32 {
        let dx = (self.x0 - x).max(x - self.x1 + 1).max(0);
        let dy = (self.y0 - y).max(y - self.y1 + 1).max(0);
        dx.max(dy)
    }
    fn gap_x(&self, o: &Part) -> i32 {
        (o.x0 - self.x1).max(self.x0 - o.x1)
    }
    fn gap_y(&self, o: &Part) -> i32 {
        (o.y0 - self.y1).max(self.y0 - o.y1)
    }
}

/// Which cells near a point differ from the colour behind them.
struct Grid {
    x: i32,
    y: i32,
    w: i32,
    h: i32,
    /// Screen pixels per cell.
    c: i32,
    ink: Vec<bool>,
}

fn px(f: &Frame, x: i32, y: i32) -> [i32; 3] {
    let i = (y as usize * f.w as usize + x as usize) * 4;
    [f.data[i] as i32, f.data[i + 1] as i32, f.data[i + 2] as i32]
}

fn apart(a: [i32; 3], b: [i32; 3]) -> i32 {
    (0..3).map(|i| (a[i] - b[i]).abs()).max().unwrap_or(0)
}

/// The commonest colour in an area, if it fills `share` percent of it.
fn backdrop(f: &Frame, x0: i32, y0: i32, x1: i32, y1: i32, share: i32) -> Option<[i32; 3]> {
    let (x0, y0, x1, y1) = (x0.max(0), y0.max(0), x1.min(f.w as i32), y1.min(f.h as i32));
    if x1 <= x0 || y1 <= y0 {
        return None;
    }
    let step = (((x1 - x0) * (y1 - y0)) as f64 / 12_000.0).sqrt().ceil().max(1.0) as usize;
    let dots = || (y0..y1).step_by(step).flat_map(move |y| (x0..x1).step_by(step).map(move |x| (x, y)));
    let bin = |p: [i32; 3]| ((p[0] >> 3) << 10 | (p[1] >> 3) << 5 | p[2] >> 3) as usize;
    let mut n = vec![0u32; 1 << 15];
    let mut all = 0;
    for (x, y) in dots() {
        n[bin(px(f, x, y))] += 1;
        all += 1;
    }
    let top = n.iter().enumerate().max_by_key(|(_, n)| **n)?.0;
    let mid = [((top >> 10) << 3) as i32 + 4, ((top >> 5 & 31) << 3) as i32 + 4, ((top & 31) << 3) as i32 + 4];
    let (mut sum, mut near) = ([0i32; 3], 0);
    for (x, y) in dots() {
        let p = px(f, x, y);
        if apart(p, mid) <= 20 {
            (0..3).for_each(|i| sum[i] += p[i]);
            near += 1;
        }
    }
    // A photo has no backdrop.
    (near * 100 >= all * share).then(|| sum.map(|s| s / near))
}

impl Grid {
    fn new(f: &Frame, at: [i32; 4], c: i32, back: [i32; 3], skip: &[Rect]) -> Self {
        let (x, y) = (at[0].max(0), at[1].max(0));
        let (w, h) = ((at[2].min(f.w as i32) - x) / c, (at[3].min(f.h as i32) - y) / c);
        let mut g = Self { x, y, w: w.max(0), h: h.max(0), c, ink: vec![false; (w.max(0) * h.max(0)) as usize] };
        for gy in 0..g.h {
            for gx in 0..g.w {
                let (sx, sy) = (x + gx * c, y + gy * c);
                g.ink[(gy * g.w + gx) as usize] = (0..c).any(|dy| (0..c).any(|dx| apart(px(f, sx + dx, sy + dy), back) > 28));
            }
        }
        // Our own pointer is not part of the app.
        for r in skip {
            let to = |v: f64, size: u32, from: i32| ((v * size as f64) as i32 - from) / c;
            let (x0, x1) = (to(r.x, f.w, x) - 1, to(r.x + r.w, f.w, x) + 1);
            let (y0, y1) = (to(r.y, f.h, y) - 1, to(r.y + r.h, f.h, y) + 1);
            for gy in y0.max(0)..y1.min(g.h) {
                for gx in x0.max(0)..x1.min(g.w) {
                    g.ink[(gy * g.w + gx) as usize] = false;
                }
            }
        }
        g
    }

    fn at(&self, x: i32, y: i32) -> bool {
        self.ink[(y * self.w + x) as usize]
    }

    /// Joined-up cells of one kind starting from `from`.
    fn flood(&self, from: (i32, i32), ink: bool, seen: &mut [bool]) -> Part {
        let (mut p, mut todo) = (Part { x0: from.0, y0: from.1, x1: from.0 + 1, y1: from.1 + 1, n: 0, frame: false, edge: false }, vec![from]);
        seen[(from.1 * self.w + from.0) as usize] = true;
        while let Some((x, y)) = todo.pop() {
            p.join(&Part { x0: x, y0: y, x1: x + 1, y1: y + 1, ..p });
            p.n += 1;
            for (dx, dy) in [(1, 0), (-1, 0), (0, 1), (0, -1), (1, 1), (-1, 1), (1, -1), (-1, -1)] {
                // Backgrounds must not leak through the corner of an outline.
                if !ink && dx != 0 && dy != 0 {
                    continue;
                }
                let (nx, ny) = (x + dx, y + dy);
                if nx < 0 || ny < 0 || nx >= self.w || ny >= self.h {
                    p.edge = true;
                    continue;
                }
                let i = (ny * self.w + nx) as usize;
                if !seen[i] && self.ink[i] == ink {
                    seen[i] = true;
                    todo.push((nx, ny));
                }
            }
        }
        p
    }

    fn parts(&self) -> Vec<Part> {
        let mut seen = vec![false; self.ink.len()];
        let mut v = vec![];
        for y in 0..self.h {
            for x in 0..self.w {
                if self.at(x, y) && !seen[(y * self.w + x) as usize] {
                    let mut p = self.flood((x, y), true, &mut seen);
                    p.frame = self.outlines(&p);
                    v.push(p);
                }
            }
        }
        v
    }

    /// True for a drawn border: ink along all four sides.
    fn outlines(&self, p: &Part) -> bool {
        let (w, h) = (p.w(), p.h());
        if w < 12 || h < 8 {
            return false;
        }
        let full = (p.y0..p.y1).step_by(2).flat_map(|y| (p.x0..p.x1).step_by(2).map(move |x| (x, y))).filter(|&(x, y)| self.at(x, y)).count() as i32;
        self.straight(p, true) && full * 4 * 10 < w * h * 6
    }

    /// True when something of one kind runs along all four sides of its box, give
    /// or take rounded corners. Blobs in a picture do not.
    fn straight(&self, p: &Part, ink: bool) -> bool {
        let row = |y: i32| (p.x0..p.x1).filter(|&x| self.at(x, y) == ink).count() as i32 * 10 >= p.w() * 7;
        let col = |x: i32| (p.y0..p.y1).filter(|&y| self.at(x, y) == ink).count() as i32 * 100 >= p.h() * 45;
        row(p.y0) && row(p.y1 - 1) && col(p.x0) && col(p.x1 - 1)
    }

    fn rect(&self, f: &Frame, p: &Part) -> Rect {
        let (w, h) = (f.w as f64, f.h as f64);
        Rect {
            x: (self.x + p.x0 * self.c) as f64 / w,
            y: (self.y + p.y0 * self.c) as f64 / h,
            w: (p.w() * self.c) as f64 / w,
            h: (p.h() * self.c) as f64 / h,
        }
    }
}

/// The extent of what is at a point, all in screen fractions. None when nothing
/// distinct is there, such as in the middle of a photo or an empty page.
pub fn around(f: &Frame, x: f64, y: f64, want: Want, skip: &[Rect]) -> Option<Rect> {
    let (w, h) = (f.w as i32, f.h as i32);
    let (cx, cy) = (((x * w as f64) as i32).clamp(0, w - 1), ((y * h as f64) as i32).clamp(0, h - 1));
    let u = (h as f64 / 1080.0).max(0.6);
    let c = (u.round() as i32).max(1);
    let (rx, ry) = ((w as f64 * 0.32) as i32, (h as f64 * 0.25) as i32);
    let mut tried: Vec<[i32; 3]> = vec![];
    // First what is behind the words, then what is behind the picture.
    for (r, share) in [(26.0, 45), (80.0, 45), (190.0, 30)] {
        let r = (r * u) as i32;
        let Some(back) = backdrop(f, cx - r, cy - r.min((60.0 * u) as i32).max(r / 2), cx + r, cy + r.min((60.0 * u) as i32).max(r / 2), share) else { continue };
        if tried.iter().any(|t| apart(*t, back) < 12) {
            continue;
        }
        tried.push(back);
        let g = Grid::new(f, [cx - rx, cy - ry, cx + rx, cy + ry], c, back, skip);
        if let Some(p) = pick(&g, (cx - g.x) / c, (cy - g.y) / c, want, u / c as f64, (w / c, h / c)) {
            return Some(g.rect(f, &p));
        }
    }
    None
}

fn pick(g: &Grid, x: i32, y: i32, want: Want, u: f64, screen: (i32, i32)) -> Option<Part> {
    if x >= g.w || y >= g.h {
        return None;
    }
    let len = |v: f64| (v * u).round() as i32;
    let parts = g.parts();
    let (frames, items): (Vec<Part>, Vec<Part>) = parts.into_iter().filter(|p| !p.edge).partition(|p| p.frame && (p.w() > len(40.0) || p.h() > len(40.0)));
    // Hairlines divide things; they are not things.
    let (items, rules): (Vec<Part>, Vec<Part>) = items.into_iter().partition(|p| p.w().min(p.h()) > len(2.0).max(1) || p.w().max(p.h()) < len(16.0));
    let speck = len(4.0).max(4);
    let near = items.iter().filter(|p| p.far(x, y) <= len(24.0) && (p.w() > speck || p.h() > speck)).min_by_key(|p| (p.far(x, y), p.w() * p.h())).copied();
    let words = near.map(|mut b| {
        let mut left: Vec<Part> = items.clone();
        loop {
            // Word spacing goes by the size of the letters; pictures stand alone.
            let line = b.h().max(len(9.0));
            let big = len(90.0);
            // Dashes and dots are flat; the letters beside them set the scale.
            let flat = b.h() <= len(9.0);
            let space = |a: i32, b: i32| match a.max(b) {
                h if h > big => len(4.0),
                h => (h.max(len(9.0)) * 65 / 100).min(len(40.0)),
            };
            let before = b;
            left.retain(|p| {
                if b.holds(p) {
                    return false;
                }
                let over = b.y1.min(p.y1) - b.y0.max(p.y0);
                let beside = over * 10 >= b.h().min(p.h()) * 4 && b.gap_x(p) <= space(b.h(), p.h()) && (p.h() * 10 <= line * 22 || flat && p.h() <= b.h().max(2) * 9);
                let above = b.gap_x(p) < 0 && b.gap_y(p) <= (line * 35 / 100).min(space(b.h(), p.h())) && p.h() * 10 <= line * 6;
                // The dot of an i finds its stem.
                let below = b.gap_x(p) < 0 && b.h() * 10 <= p.h() * 6 && b.gap_y(p) * 100 <= p.h() * 35 && p.h() <= big;
                if beside || above || below {
                    b.join(p);
                    return false;
                }
                true
            });
            if b == before {
                return b;
            }
        }
    });
    let sane = |p: &Part| p.w() * 10 <= screen.0 * 6 && p.h() * 2 <= screen.1;
    if want == Want::Text {
        return words.filter(sane);
    }
    // What it sits on: a filled shape in this colour, or an outline.
    let start = match &words {
        Some(b) => [(b.x0 - 2, (b.y0 + b.y1) / 2), (b.x1 + 1, (b.y0 + b.y1) / 2), ((b.x0 + b.x1) / 2, b.y0 - 2)]
            .into_iter()
            .find(|&(x, y)| x >= 0 && y >= 0 && x < g.w && y < g.h && !g.at(x, y)),
        None => (!g.at(x, y)).then_some((x, y)),
    };
    let mut holders = frames;
    // An outline whose pale rounded corners have dropped out: four separate lines.
    let mid = words.map_or((x, y), |b| ((b.x0 + b.x1) / 2, (b.y0 + b.y1) / 2));
    let (up, across): (Vec<&Part>, Vec<&Part>) = rules.iter().partition(|p| p.h() > p.w());
    let beside = |p: &&&Part| p.y0 <= mid.1 && p.y1 > mid.1;
    let over = |p: &&&Part| p.x0 <= mid.0 && p.x1 > mid.0;
    if let (Some(l), Some(r), Some(t), Some(b)) = (
        up.iter().filter(beside).filter(|p| p.x1 <= mid.0).max_by_key(|p| p.x0),
        up.iter().filter(beside).filter(|p| p.x0 > mid.0).min_by_key(|p| p.x0),
        across.iter().filter(over).filter(|p| p.y1 <= mid.1).max_by_key(|p| p.y0),
        across.iter().filter(over).filter(|p| p.y0 > mid.1).min_by_key(|p| p.y0),
    ) {
        let near = |a: i32, b: i32| (0..=len(16.0)).contains(&(a - b));
        if near(t.x0, l.x0) && near(r.x1, t.x1) && near(b.x0, l.x0) && near(r.x1, b.x1) && near(l.y0, t.y0) && near(b.y1, l.y1) {
            holders.push(Part { x0: l.x0, y0: t.y0, x1: r.x1, y1: b.y1, ..**l });
        }
    }
    if let Some(s) = start {
        let p = g.flood(s, false, &mut vec![false; g.ink.len()]);
        // A letter seen from inside its own stroke is not a button.
        if !p.edge && p.n * 10 >= p.w() * p.h() * 6 && (words.is_some() || g.straight(&p, false)) {
            holders.push(p);
        }
    }
    let snug = |p: &Part| match &words {
        Some(b) => {
            let line = b.h().max(len(10.0));
            let wide = if want == Want::Block { screen.0 * 26 / 100 } else { b.w() + 9 * line };
            p.holds(b) && p.h() * 10 <= b.h() * 10 + line * 34 && p.w() <= wide.max(b.w() + 9 * line)
        }
        None => p.far(x, y) == 0 && p.h() * 100 <= screen.1 * 12 && p.w() * 100 <= screen.0 * 45 && p.h() > len(10.0) && p.w() > len(40.0),
    };
    if let Some(p) = holders.iter().filter(|p| snug(p)).min_by_key(|p| p.w() * p.h()) {
        return Some(*p).filter(sane);
    }
    // Real words have some of their backdrop on every side.
    words.filter(sane).filter(|b| {
        let d = len(8.0).max(2);
        let ring = (b.x0 - d..b.x1 + d).flat_map(|x| [(x, b.y0 - d), (x, b.y1 + d)]).chain((b.y0 - d..b.y1 + d).flat_map(|y| [(b.x0 - d, y), (b.x1 + d, y)]));
        let (mut all, mut ink) = (0, 0);
        for (x, y) in ring.filter(|&(x, y)| x >= 0 && y >= 0 && x < g.w && y < g.h) {
            all += 1;
            ink += i32::from(g.at(x, y));
        }
        ink * 2 <= all
    })
}

/// True when a line or fill runs along every side of an area, in one colour that is
/// not the background's. Words and pictures have no such edge.
fn edged(f: &Frame, a: &Rect, back: [i32; 3]) -> bool {
    let (x0, y0) = ((a.x * f.w as f64).round() as i32, (a.y * f.h as f64).round() as i32);
    let (x1, y1) = (((a.x + a.w) * f.w as f64).round() as i32 - 1, ((a.y + a.h) * f.h as f64).round() as i32 - 1);
    // The middle of each side, because corners are often round.
    let (mx, my) = ((x1 - x0) / 5, (y1 - y0) / 4);
    let side = |from: (i32, i32), to: (i32, i32)| {
        let n = (to.0 - from.0).max(to.1 - from.1).max(1);
        let c: Vec<[i32; 3]> = (0..=n)
            .map(|i| (from.0 + (to.0 - from.0) * i / n, from.1 + (to.1 - from.1) * i / n))
            .filter(|&(x, y)| x >= 0 && y >= 0 && x < f.w as i32 && y < f.h as i32)
            .map(|(x, y)| px(f, x, y))
            .collect();
        let Some(mid) = c.get(c.len() / 2) else { return false };
        apart(*mid, back) > 8 && c.iter().filter(|p| apart(**p, *mid) <= 24).count() * 100 >= c.len() * 85
    };
    // The area may be the inside of an outline.
    let any = |f: &dyn Fn(i32) -> bool| (-2..3).any(f);
    any(&|i| side((x0 + mx, y0 + i), (x1 - mx, y0 + i))) && any(&|i| side((x0 + mx, y1 - i), (x1 - mx, y1 - i))) && any(&|i| side((x0 + i, y0 + my), (x0 + i, y1 - my))) && any(&|i| side((x1 - i, y0 + my), (x1 - i, y1 - my)))
}

/// For a click that lands on plain background right beside a button or field: the
/// place on it that was meant. None when the click is fine as it is, and when only
/// words are near, because in a text the exact spot matters.
pub fn missed(f: &Frame, x: f64, y: f64, skip: &[Rect]) -> Option<(f64, f64)> {
    let (w, h) = (f.w as f64, f.h as f64);
    let u = (h / 1080.0).max(0.6);
    let (cx, cy) = (((x * w) as i32).clamp(0, f.w as i32 - 1), ((y * h) as i32).clamp(0, f.h as i32 - 1));
    let inside = |x: i32, y: i32| x >= 0 && y >= 0 && x < f.w as i32 && y < f.h as i32;
    let here = px(f, cx, cy);
    let r = (5.0 * u) as i32;
    let plain = (-r..=r).all(|dy| (-r..=r).all(|dx| !inside(cx + dx, cy + dy) || apart(px(f, cx + dx, cy + dy), here) <= 8));
    let holds = |a: &Rect, x: i32, y: i32| a.contains((x as f64 + 0.5) / w, (y as f64 + 0.5) / h, 0.0);
    if !plain || around(f, x, y, Want::Item, skip).is_some_and(|a| holds(&a, cx, cy)) {
        return None;
    }
    let ways = [(0, -1), (0, 1), (-1, 0), (1, 0), (-1, -1), (1, -1), (-1, 1), (1, 1)];
    for far in [9.0, 18.0, 28.0] {
        let d = (far * u) as i32;
        for (dx, dy) in ways {
            let (nx, ny) = (cx + dx * d, cy + dy * d);
            // Only a line or another colour on the way there makes it another place.
            if !inside(nx, ny) || (0..=d).all(|i| apart(px(f, cx + dx * i, cy + dy * i), here) <= 8) {
                continue;
            }
            let (px, py) = ((nx as f64 + 0.5) / w, (ny as f64 + 0.5) / h);
            let Some(a) = around(f, px, py, Want::Item, skip) else { continue };
            let (aw, ah) = (a.w * w / u, a.h * h / u);
            if !holds(&a, nx, ny) || holds(&a, cx, cy) || !(18.0..=90.0).contains(&ah) || !(18.0..=480.0).contains(&aw) {
                continue;
            }
            if edged(f, &a, here) {
                return Some((x.clamp(a.x + a.w * 0.25, a.x + a.w * 0.75), y.clamp(a.y + a.h * 0.35, a.y + a.h * 0.65)));
            }
        }
    }
    None
}

/// Nudges a hand-measured area outwards so its edges do not cut through words.
pub fn enclose(f: &Frame, r: Rect, skip: &[Rect]) -> Rect {
    let (w, h) = (f.w as f64, f.h as f64);
    let at = [(r.x * w) as i32, (r.y * h) as i32, ((r.x + r.w) * w) as i32, ((r.y + r.h) * h) as i32];
    let Some(back) = backdrop(f, at[0], at[1], at[2], at[3], 30) else { return r };
    let u = (h / 1080.0).max(0.6);
    let c = (u.round() as i32).max(1);
    let (mx, my) = ((w * 0.07) as i32, (h * 0.05) as i32);
    let g = Grid::new(f, [at[0] - mx, at[1] - my, at[2] + mx, at[3] + my], c, back, skip);
    let (tall, broad) = ((h * 0.06) as i32 / c, (w * 0.12) as i32 / c);
    let mut left: Vec<Part> = g.parts().into_iter().filter(|p| !p.edge && p.h() <= tall && p.w() <= broad).collect();
    let mut b = Part { x0: (at[0] - g.x) / c, y0: (at[1] - g.y) / c, x1: (at[2] - g.x) / c, y1: (at[3] - g.y) / c, n: 0, frame: false, edge: false };
    loop {
        let before = b;
        left.retain(|p| {
            if b.holds(p) {
                return false;
            }
            let (ix, iy) = (b.x1.min(p.x1) - b.x0.max(p.x0), b.y1.min(p.y1) - b.y0.max(p.y0));
            let cut = ix > 0 && iy > 0 && ix * iy * 100 >= p.w() * p.h() * 30;
            // The rest of a word that has started inside.
            let next = iy * 10 >= p.h() * 8 && ix <= 0 && -ix * 100 <= p.h() * 32;
            if cut || next {
                b.join(p);
            }
            !(cut || next)
        });
        if b == before {
            break;
        }
    }
    // Keep the exact edges that did not have to move.
    let (n, o) = (g.rect(f, &b), r);
    let (x0, y0) = (n.x.min(o.x), n.y.min(o.y));
    Rect { x: x0, y: y0, w: (n.x + n.w).max(o.x + o.w) - x0, h: (n.y + n.h).max(o.y + o.h) - y0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Page(Frame);

    impl Page {
        fn new(v: u8) -> Self {
            Self(Frame { w: 1920, h: 1080, data: vec![v; 1920 * 1080 * 4] })
        }
        fn fill(&mut self, x: i32, y: i32, w: i32, h: i32, v: u8) {
            for y in y..y + h {
                for x in x..x + w {
                    let i = ((y * 1920 + x) * 4) as usize;
                    self.0.data[i..i + 3].fill(v);
                }
            }
        }
        /// Eight-pixel-wide stand-ins for letters, 14 tall; spaces are 6 wide.
        fn text(&mut self, x: i32, y: i32, s: &str, v: u8) -> i32 {
            let mut x = x;
            for ch in s.chars() {
                match ch {
                    ' ' => x += 6,
                    '.' => {
                        self.fill(x, y + 12, 2, 2, v);
                        x += 4;
                    }
                    _ => {
                        self.fill(x, y, 3, 14, v);
                        self.fill(x, y, 8, 3, v);
                        x += 10;
                    }
                }
            }
            x - 2
        }
        fn at(&self, x: i32, y: i32, want: Want) -> Option<[i32; 4]> {
            let r = around(&self.0, x as f64 / 1920.0, y as f64 / 1080.0, want, &[])?;
            Some([(r.x * 1920.0).round() as i32, (r.y * 1080.0).round() as i32, (r.w * 1920.0).round() as i32, (r.h * 1080.0).round() as i32])
        }
    }

    #[test]
    fn covers_the_whole_price_from_any_spot_on_it() {
        let mut p = Page::new(255);
        p.text(400, 300, "TRAIN", 20);
        let end = p.text(900, 300, "E14.50", 20);
        for x in [902, 915, 931, 950] {
            for y in [300, 307, 318] {
                assert_eq!(p.at(x, y, Want::Item), Some([900, 300, end - 900, 14]), "{x} {y}");
            }
        }
    }

    #[test]
    fn keeps_words_together_and_columns_apart() {
        let mut p = Page::new(30);
        let end = p.text(300, 500, "TWO WORDS HERE", 230);
        p.text(end + 40, 500, "OTHER", 230);
        p.text(300, 530, "NEXT LINE", 230);
        assert_eq!(p.at(360, 507, Want::Item), Some([300, 500, end - 300, 14]));
    }

    #[test]
    fn takes_the_button_unless_only_words_are_wanted() {
        let mut p = Page::new(245);
        p.fill(600, 600, 110, 36, 60);
        let end = p.text(630, 611, "SAVE", 250);
        assert_eq!(p.at(650, 618, Want::Item), Some([600, 600, 110, 36]));
        assert_eq!(p.at(650, 618, Want::Text), Some([630, 611, end - 630, 14]));
    }

    #[test]
    fn a_near_miss_goes_to_the_button() {
        let mut p = Page::new(245);
        p.fill(600, 600, 110, 36, 60);
        p.text(630, 611, "SAVE", 250);
        // Outlined, in the colour of the page.
        p.fill(900, 600, 110, 36, 150);
        p.fill(901, 601, 108, 34, 245);
        p.text(930, 611, "OPEN", 40);
        let end = p.text(300, 600, "SOME LONGER WORDS IN A TEXT", 40);
        let at = |x: i32, y: i32| missed(&p.0, x as f64 / 1920.0, y as f64 / 1080.0, &[]).map(|(x, y)| ((x * 1920.0).round() as i32, (y * 1080.0).round() as i32));
        let on = |x0: i32, r: Option<(i32, i32)>| r.is_some_and(|(x, y)| (x0 + 20..x0 + 90).contains(&x) && (608..628).contains(&y));
        for (x, y) in [(650, 650), (650, 588), (585, 618), (725, 618), (590, 646)] {
            assert!(on(600, at(x, y)), "{x} {y}: {:?}", at(x, y));
        }
        for (x, y) in [(950, 648), (888, 618), (1030, 610)] {
            assert!(on(900, at(x, y)), "{x} {y}: {:?}", at(x, y));
        }
        // Already on it, far from everything, and beside plain words.
        for (x, y) in [(650, 618), (606, 604), (950, 618), (910, 606), (800, 618), (650, 690), (end + 12, 607), (400, 630)] {
            assert_eq!(at(x, y), None, "{x} {y}");
        }
    }

    #[test]
    fn an_outlined_field_is_a_block() {
        let mut p = Page::new(255);
        p.fill(500, 400, 320, 34, 190);
        p.fill(501, 401, 318, 32, 255);
        let end = p.text(512, 410, "PORTO", 40);
        assert_eq!(p.at(530, 417, Want::Item), Some([512, 410, end - 512, 14]));
        let b = p.at(530, 417, Want::Block).unwrap();
        assert!((b[0] - 500).abs() <= 1 && (b[2] - 320).abs() <= 2 && (b[3] - 34).abs() <= 2, "{b:?}");
        // Pointing at the empty part finds the field as well.
        assert!((p.at(700, 417, Want::Item).unwrap()[2] - 320).abs() <= 2);
    }

    #[test]
    fn finds_pictures_and_gives_up_on_nothing() {
        let mut p = Page::new(250);
        for y in 0..150 {
            for x in 0..220 {
                p.fill(800 + x, 300 + y, 1, 1, ((x * 7 + y * 13) % 190) as u8);
            }
        }
        let b = p.at(900, 370, Want::Block).unwrap();
        assert!((b[0] - 800).abs() < 4 && (b[2] - 220).abs() < 6 && (b[3] - 150).abs() < 6, "{b:?}");
        assert_eq!(p.at(300, 800, Want::Item), None);
    }

    #[test]
    fn hand_measured_boxes_do_not_cut_words() {
        let mut p = Page::new(255);
        let end = p.text(400, 300, "DEPARTS", 20);
        p.text(400, 330, "ARRIVES", 20);
        let r = Rect { x: 405.0 / 1920.0, y: 296.0 / 1080.0, w: 50.0 / 1920.0, h: 52.0 / 1080.0 };
        let e = enclose(&p.0, r, &[]);
        assert!(e.x * 1920.0 <= 400.5 && (e.x + e.w) * 1920.0 >= end as f64 - 0.5, "{e:?}");
        assert!((e.y - r.y).abs() < 1e-9 && (e.h - r.h).abs() < 1e-3);
    }
}
