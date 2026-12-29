//! `swoop bench`: how fast and how accurately does a model click, from here?
//!
//! Each round draws a screen with labelled buttons and asks for one of them.
//! That measures what matters: time until the first action could run, distance
//! from the target, and which coordinate system the model really uses.

use crate::actions::{Action, Event, Parser};
use crate::config::Config;
use crate::image::{Encoder, Frame};
use crate::openrouter::{Client, StreamEvent};
use crate::prompt::{self, Coords, Prompt};
use base64::Engine as _;
use std::time::{Duration, Instant};

#[derive(Debug, Clone)]
pub struct Round {
    /// Time until the click line was complete, so it could run.
    pub action_ms: u64,
    pub ttft_ms: u64,
    pub provider: String,
    pub cost: f64,
    /// Where the model clicked, as it wrote it, and the target's box.
    pub raw: Option<(f64, f64)>,
    pub target: [f64; 4],
    pub error: Option<String>,
}

pub struct Report {
    pub model: String,
    pub rounds: Vec<Round>,
}

pub const W: u32 = 1280;
pub const H: u32 = 720;

/// How many of these clicks hit, if the model writes positions like this.
pub fn hits(rounds: &[Round], c: Coords) -> usize {
    let hit = |r: &&Round| {
        r.raw.is_some_and(|(x, y)| {
            let (x, y) = c.to_fraction(x, y);
            let [x0, y0, x1, y1] = r.target;
            x >= x0 && x <= x1 && y >= y0 && y <= y1
        })
    };
    rounds.iter().filter(hit).count()
}

impl Report {
    pub fn hits(&self, c: Coords) -> usize {
        hits(&self.rounds, c)
    }
    pub fn median(&self, f: impl Fn(&Round) -> u64) -> u64 {
        let mut v: Vec<u64> = self.rounds.iter().filter(|r| r.raw.is_some()).map(f).collect();
        v.sort_unstable();
        v.get(v.len() / 2).copied().unwrap_or(0)
    }
    pub fn cost(&self) -> f64 {
        self.rounds.iter().map(|r| r.cost).sum()
    }
    pub fn best_coords(&self) -> &'static str {
        if self.hits(Coords::Pixel { w: W, h: H }) > self.hits(Coords::Norm) { "pixel" } else { "norm" }
    }
}

/// Eleven words drawn as big blocky letters, so no font is needed.
const WORDS: [&str; 12] = ["SAVE", "OPEN", "COPY", "EDIT", "VIEW", "HELP", "FIND", "UNDO", "PLAY", "STOP", "NEXT", "BACK"];

fn glyph(c: char) -> [u8; 7] {
    match c {
        'A' => [14, 17, 17, 31, 17, 17, 17],
        'B' => [30, 17, 17, 30, 17, 17, 30],
        'C' => [14, 17, 16, 16, 16, 17, 14],
        'D' => [30, 17, 17, 17, 17, 17, 30],
        'E' => [31, 16, 16, 30, 16, 16, 31],
        'F' => [31, 16, 16, 30, 16, 16, 16],
        'H' => [17, 17, 17, 31, 17, 17, 17],
        'I' => [14, 4, 4, 4, 4, 4, 14],
        'K' => [17, 18, 20, 24, 20, 18, 17],
        'L' => [16, 16, 16, 16, 16, 16, 31],
        'N' => [17, 25, 21, 19, 17, 17, 17],
        'O' => [14, 17, 17, 17, 17, 17, 14],
        'P' => [30, 17, 17, 30, 16, 16, 16],
        'S' => [15, 16, 16, 14, 1, 1, 30],
        'T' => [31, 4, 4, 4, 4, 4, 4],
        'U' => [17, 17, 17, 17, 17, 17, 14],
        'V' => [17, 17, 17, 17, 17, 10, 4],
        'W' => [17, 17, 17, 21, 21, 21, 10],
        'X' => [17, 17, 10, 4, 10, 17, 17],
        'Y' => [17, 17, 10, 4, 4, 4, 4],
        _ => [0; 7],
    }
}

/// A fake app window with twelve buttons in shuffled spots.
fn scene(seed: u64) -> (Frame, [[f64; 4]; 12]) {
    let mut rng = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    let mut next = |n: u64| {
        rng ^= rng << 13;
        rng ^= rng >> 7;
        rng ^= rng << 17;
        rng % n
    };
    let mut f = Frame { w: W, h: H, data: vec![0; (W * H * 4) as usize] };
    let mut fill = |x: i64, y: i64, w: i64, h: i64, c: [u8; 3]| {
        for yy in y.max(0)..(y + h).min(H as i64) {
            for xx in x.max(0)..(x + w).min(W as i64) {
                let i = ((yy * W as i64 + xx) * 4) as usize;
                f.data[i..i + 4].copy_from_slice(&[c[2], c[1], c[0], 255]);
            }
        }
    };
    fill(0, 0, W as i64, H as i64, [236, 238, 241]);
    fill(0, 0, W as i64, 34, [54, 66, 79]);
    let mut slots: Vec<usize> = (0..24).collect();
    let mut boxes = [[0.0; 4]; 12];
    for (i, word) in WORDS.iter().enumerate() {
        let s = slots.swap_remove(next(slots.len() as u64) as usize);
        let (bw, bh) = (104, 34);
        let x = 24 + (s as i64 % 6) * 208 + next(90) as i64;
        let y = 56 + (s as i64 / 6) * 164 + next(110) as i64;
        fill(x, y, bw, bh, [255, 255, 255]);
        fill(x, y, bw, 1, [140, 150, 160]);
        fill(x, y + bh, bw, 1, [140, 150, 160]);
        fill(x, y, 1, bh, [140, 150, 160]);
        fill(x + bw, y, 1, bh, [140, 150, 160]);
        for (k, ch) in word.chars().enumerate() {
            for (row, bits) in glyph(ch).iter().enumerate() {
                for col in 0..5 {
                    if bits & (16 >> col) != 0 {
                        fill(x + 30 + k as i64 * 12 + col * 2, y + 10 + row as i64 * 2, 2, 2, [30, 36, 44]);
                    }
                }
            }
        }
        boxes[i] = [
            x as f64 / W as f64,
            y as f64 / H as f64,
            (x + bw) as f64 / W as f64,
            (y + bh) as f64 / H as f64,
        ];
    }
    (f, boxes)
}

pub fn run(cfg: &Config, client: &Client, model: &str, effort: &str, rounds: u64, mut progress: impl FnMut(u64)) -> Report {
    let mut out = vec![];
    let over = cfg.models.coords.get(model).cloned().or_else(|| crate::learn::known(model).map(|k| k.coords));
    let coords = Coords::for_model(model, over.as_ref(), W, H);
    for i in 0..rounds {
        progress(i);
        let r = round(cfg, client, model, effort, i, coords, Duration::from_secs(60));
        let fatal = r.error.as_ref().is_some_and(|e| e.contains("API key") || e.contains("credit") || e.contains("No provider"));
        out.push(r);
        if fatal {
            break;
        }
    }
    Report { model: model.into(), rounds: out }
}

/// Shows the model one screen and has it click one button.
pub fn round(cfg: &Config, client: &Client, model: &str, effort: &str, i: u64, coords: Coords, patience: Duration) -> Round {
    let (frame, boxes) = scene(i + 7);
    let k = (i as usize * 5 + 3) % 12;
    let e = Encoder::default().encode(&frame, None, W, cfg.speed.jpeg_quality, &[]).expect("encoding the test image");
    let url = format!("data:image/jpeg;base64,{}", base64::engine::general_purpose::STANDARD.encode(e.jpeg));
    let p = Prompt {
        task: &format!("Click the {} button once.", WORDS[k]),
        earlier: "",
        custom: "",
        turns: &[],
        observation: "",
        images: &[url],
    };
    let start = Instant::now();
    let reply = client.stream(prompt::build(&p, model, effort, coords, &format!("swoop-bench-{model}")), None, None);
    let mut r = Round { action_ms: 0, ttft_ms: 0, provider: String::new(), cost: 0.0, raw: None, target: boxes[k], error: None };
    let mut parser = Parser::default();
    let take = |evs: Vec<Event>, r: &mut Round| {
        for ev in evs {
            if let Event::Action(Action::Click { x, y, .. }) = ev {
                if r.raw.is_none() {
                    r.raw = Some((x, y));
                    r.action_ms = start.elapsed().as_millis() as u64;
                }
            }
        }
    };
    loop {
        match reply.rx.recv_timeout(patience) {
            Ok(StreamEvent::Started { ttft, provider, .. }) => {
                r.ttft_ms = ttft.as_millis() as u64;
                r.provider = provider;
            }
            Ok(StreamEvent::Text(t)) => take(parser.feed(&t), &mut r),
            Ok(StreamEvent::Thinking) => {}
            Ok(StreamEvent::End(u)) => {
                take(parser.finish(), &mut r);
                r.cost = u.cost;
                if r.raw.is_none() {
                    r.error = Some("did not answer with a click".into());
                }
                return r;
            }
            Ok(StreamEvent::Error(e)) => {
                r.error = Some(e);
                return r;
            }
            Err(_) => {
                r.error = Some(format!("no answer within {} seconds", patience.as_secs()));
                return r;
            }
        }
    }
}
