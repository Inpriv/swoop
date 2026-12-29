//! Voice input: a recorder process, simple speech detection, and OpenRouter's
//! transcription models. The text is requested at the first short pause and
//! used only if you really have finished, so ending a sentence feels instant.

use crate::config::Config;
use crate::openrouter::{runtime, Client};
use anyhow::{bail, Context, Result};
use std::io::Read;
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::Duration;

#[derive(Debug, Clone)]
pub enum VoiceEvent {
    Listening,
    /// Loudness from 0 to 1, about 30 times a second.
    Level(f32),
    /// Text so far. More speech may follow.
    Partial(String),
    Final(String),
    Error(String),
    Ended,
}

const RATE: usize = 16_000;
const FRAME: usize = RATE / 50; // 20 ms

pub struct Listener {
    stop: Arc<AtomicBool>,
}

impl Listener {
    pub fn stop(&self) {
        self.stop.store(true, Ordering::Relaxed);
    }
}

impl Drop for Listener {
    fn drop(&mut self) {
        self.stop();
    }
}

fn recorder(cfg: &Config) -> Result<Child> {
    let custom = cfg.voice.recorder.trim();
    let argv: Vec<String> = if !custom.is_empty() {
        custom.split_whitespace().map(str::to_string).collect()
    } else {
        let opts: [&[&str]; 3] = [
            &["parec", "--format=s16le", "--rate=16000", "--channels=1", "--latency-msec=20", "--client-name=Swoop"],
            &["pw-record", "--raw", "--format=s16", "--rate=16000", "--channels=1", "--latency=20ms", "-"],
            &["arecord", "-q", "-t", "raw", "-f", "S16_LE", "-r", "16000", "-c", "1"],
        ];
        let Some(o) = opts.iter().find(|o| crate::apps::in_path(o[0])) else {
            bail!("Voice needs a recorder. Install one with: sudo pacman -S libpulse");
        };
        o.iter().map(|s| s.to_string()).collect()
    };
    Command::new(&argv[0])
        .args(&argv[1..])
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()
        .with_context(|| format!("starting {}", argv[0]))
}

/// Tells speech from room noise by tracking the noise floor.
struct Detector {
    floor: f32,
}

impl Detector {
    fn feed(&mut self, frame: &[i16]) -> (f32, bool) {
        let rms = (frame.iter().map(|s| (*s as f32).powi(2)).sum::<f32>() / frame.len().max(1) as f32).sqrt();
        // Drop quickly to quieter rooms, rise slowly so speech is not absorbed.
        self.floor += (rms - self.floor) * if rms < self.floor { 0.2 } else { 0.004 };
        self.floor = self.floor.clamp(20.0, 1500.0);
        let speech = rms > (self.floor * 3.0).max(180.0);
        (((rms / 32768.0).max(1e-5).log10() * 20.0 + 55.0).clamp(0.0, 45.0) / 45.0, speech)
    }
}

pub fn listen(cfg: Config, client: Client, on: impl Fn(VoiceEvent) + Send + Sync + 'static) -> Listener {
    let stop = Arc::new(AtomicBool::new(false));
    let s = stop.clone();
    let on = Arc::new(on);
    std::thread::Builder::new()
        .name("swoop-voice".into())
        .spawn(move || {
            if let Err(e) = run(&cfg, &client, &s, &on) {
                on(VoiceEvent::Error(format!("{e:#}")));
            }
            on(VoiceEvent::Ended);
        })
        .expect("starting the voice thread");
    Listener { stop }
}

fn run<F: Fn(VoiceEvent) + Send + Sync + 'static>(cfg: &Config, client: &Client, stop: &AtomicBool, on: &Arc<F>) -> Result<()> {
    let mut child = recorder(cfg)?;
    let mut out = child.stdout.take().context("no recorder output")?;
    let r = session(cfg, client, stop, on, &mut out);
    let _ = child.kill();
    let _ = child.wait();
    r
}

fn session<F: Fn(VoiceEvent) + Send + Sync + 'static>(cfg: &Config, client: &Client, stop: &AtomicBool, on: &Arc<F>, out: &mut impl Read) -> Result<()> {
    on(VoiceEvent::Listening);
    let mut det = Detector { floor: 120.0 };
    let mut raw = [0u8; FRAME * 2];
    let mut said: Vec<i16> = vec![];
    let mut lead: std::collections::VecDeque<i16> = Default::default();
    let mut speech_ms = 0u64;
    let mut quiet_ms = 0u64;
    let mut total_ms = 0u64;
    // A transcription asked for early, tagged with how much audio it covers.
    type Pending = (usize, tokio::task::JoinHandle<Result<String, String>>);
    let mut early: Option<Pending> = None;
    // Its result, once it is in, shown while you are still pausing.
    let mut ready: Option<(usize, String)> = None;
    let ask = |pcm: &[i16]| {
        let (c, m, l, p) = (client.clone(), cfg.voice.model.clone(), cfg.voice.language.clone(), pcm.to_vec());
        runtime().spawn(async move { c.transcribe(&m, &l, &p).await })
    };
    loop {
        let mut ended = stop.load(Ordering::Relaxed);
        if !ended && out.read_exact(&mut raw).is_err() {
            if total_ms == 0 {
                bail!("No sound came from the microphone. Check that an input device is connected");
            }
            ended = true;
        }
        if !ended {
            let frame: Vec<i16> = raw.chunks_exact(2).map(|b| i16::from_le_bytes([b[0], b[1]])).collect();
            total_ms += 20;
            let (level, speech) = det.feed(&frame);
            if total_ms % 40 == 0 {
                on(VoiceEvent::Level(level));
            }
            if said.is_empty() && !speech {
                // Keep a little lead-in so the first syllable is not clipped.
                lead.extend(&frame);
                while lead.len() > RATE / 4 {
                    lead.pop_front();
                }
                if total_ms > 12_000 {
                    return Ok(());
                }
                continue;
            }
            if said.is_empty() {
                said.extend(lead.drain(..));
            }
            said.extend(&frame);
            if speech {
                speech_ms += 20;
                quiet_ms = 0;
            } else {
                quiet_ms += 20;
            }
            // A click or a cough is not a sentence.
            if speech_ms < 120 && quiet_ms > 400 {
                (said, speech_ms, quiet_ms, early, ready) = (vec![], 0, 0, None, None);
                continue;
            }
            if early.as_ref().is_some_and(|(_, h)| h.is_finished()) {
                let (n, h) = early.take().unwrap();
                if let Ok(Ok(t)) = runtime().block_on(h) {
                    if !t.is_empty() {
                        on(VoiceEvent::Partial(t.clone()));
                        ready = Some((n, t));
                    }
                }
            }
            if quiet_ms == 220 && speech_ms >= 120 {
                if let Some((_, h)) = early.take() {
                    h.abort();
                }
                early = Some((said.len(), ask(&said)));
            }
            let long = said.len() > RATE * 90;
            if quiet_ms < cfg.voice.end_silence_ms.max(300) && !long {
                continue;
            }
        }
        if said.is_empty() || speech_ms < 120 {
            return Ok(());
        }
        // Everything after the early request was silence, so its text still holds.
        let covers = |n: usize| said.len() - n <= (quiet_ms as usize + 40) * RATE / 1000;
        if let Some((_, t)) = ready.filter(|(n, _)| covers(*n)) {
            on(VoiceEvent::Final(t));
            return Ok(());
        }
        let still_good = early.as_ref().is_some_and(|(n, _)| covers(*n));
        let task = match early.take() {
            Some((_, h)) if still_good => h,
            other => {
                if let Some((_, h)) = other {
                    h.abort();
                }
                ask(&said)
            }
        };
        let r = runtime().block_on(async { tokio::time::timeout(Duration::from_secs(20), task).await });
        match r {
            Ok(Ok(Ok(t))) if !t.is_empty() => on(VoiceEvent::Final(t)),
            Ok(Ok(Ok(_))) => {}
            Ok(Ok(Err(e))) => bail!("{e}"),
            _ => bail!("Transcription took too long. Try again"),
        }
        return Ok(());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn detects_speech_over_noise() {
        let mut d = Detector { floor: 120.0 };
        let tone = |a: f32| -> Vec<i16> { (0..FRAME).map(|i| ((i as f32 * 0.2).sin() * a) as i16).collect() };
        for _ in 0..50 {
            assert!(!d.feed(&tone(60.0)).1);
        }
        assert!(d.feed(&tone(3000.0)).1);
        assert!(!d.feed(&tone(60.0)).1);
    }
}
