//! Measures things on a screenshot: fit RAW.bgrx W H < lines of "X Y WANT" (screen
//! fractions). Used by tests/fit.py.
use std::io::BufRead;
use swoop_core::{fit, image::Frame};
fn main() {
    let a: Vec<String> = std::env::args().collect();
    let f = Frame { w: a[2].parse().unwrap(), h: a[3].parse().unwrap(), data: std::fs::read(&a[1]).unwrap() };
    for l in std::io::stdin().lock().lines().map_while(Result::ok) {
        let v: Vec<&str> = l.split(' ').collect();
        let want = match v[2] { "text" => fit::Want::Text, "block" => fit::Want::Block, _ => fit::Want::Item };
        let t = std::time::Instant::now();
        let r = fit::around(&f, v[0].parse().unwrap(), v[1].parse().unwrap(), want, &[]);
        let ms = t.elapsed().as_secs_f64() * 1e3;
        match r {
            Some(r) => println!("{:.1} {:.1} {:.1} {:.1} {ms:.1}", r.x * f.w as f64, r.y * f.h as f64, r.w * f.w as f64, r.h * f.h as f64),
            None => println!("none {ms:.1}"),
        }
    }
}
