//! OpenRouter client built for latency: one warm HTTP/2 connection, streamed
//! replies, and a second model that races in when the first is slow to answer.

use crate::config::Config;
use crossbeam_channel::{Receiver, Sender};
use futures_util::StreamExt;
use serde_json::{json, Value};
use std::collections::BTreeMap;
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

pub fn runtime() -> &'static tokio::runtime::Runtime {
    static RT: OnceLock<tokio::runtime::Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        tokio::runtime::Builder::new_multi_thread()
            .worker_threads(2)
            .thread_name("swoop-net")
            .enable_all()
            .build()
            .expect("starting the network runtime")
    })
}

#[derive(Clone)]
pub struct Client {
    http: reqwest::Client,
    base: String,
    key: String,
    provider: Value,
}

#[derive(Clone, Debug, Default)]
pub struct Usage {
    pub prompt: u64,
    pub cached: u64,
    pub completion: u64,
    pub cost: f64,
}

#[derive(Clone)]
pub struct Request {
    pub model: String,
    pub effort: String,
    pub messages: Vec<Value>,
    pub session: String,
    pub max_tokens: u32,
}

#[derive(Debug, Clone)]
pub enum StreamEvent {
    /// Request `which` (0 = primary, 1 = backup) answered first; text follows.
    Started { which: usize, ttft: Duration, provider: String },
    Thinking,
    Text(String),
    End(Usage),
    Error(String),
}

/// A running reply. Dropping it cancels the request, which also stops billing
/// on providers that support cancellation.
pub struct Reply {
    pub rx: Receiver<StreamEvent>,
    task: tokio::task::JoinHandle<()>,
}

impl Reply {
    /// We have what we need from this reply. Lets it end in the background so
    /// its cost is still counted, then cuts it off if it rambles on.
    pub fn finish_quietly(self, spent: std::sync::Arc<std::sync::Mutex<f64>>) -> std::thread::JoinHandle<()> {
        std::thread::spawn(move || {
            let end = Instant::now() + Duration::from_secs(3);
            while let Ok(e) = self.rx.recv_deadline(end) {
                if let StreamEvent::End(u) = e {
                    *spent.lock().unwrap() += u.cost;
                    return;
                }
            }
        })
    }
}

impl Drop for Reply {
    fn drop(&mut self) {
        self.task.abort();
    }
}

#[derive(Debug, Clone)]
struct Failure {
    message: String,
    /// Trying again may help.
    retry: bool,
    /// Another model may work even though this one will not.
    other_model: bool,
}

enum Piece {
    Provider(String),
    Thinking,
    Text(String),
    End(Usage),
}

/// A model as OpenRouter lists it.
#[derive(Debug, Clone, PartialEq)]
pub struct Model {
    pub id: String,
    pub name: String,
    /// Dollars for a million tokens in and out. None when it varies.
    pub price: Option<(f64, f64)>,
}

fn model(v: &Value) -> Option<Model> {
    let has = |k: &str, what: &str| v["architecture"][k].as_array().is_none_or(|a| a.iter().any(|m| m == what));
    let id = v["id"].as_str()?;
    if !has("input_modalities", "image") || !has("output_modalities", "text") {
        return None;
    }
    let price = |k: &str| v["pricing"][k].as_str()?.parse::<f64>().ok().filter(|p| *p >= 0.0).map(|p| p * 1e6);
    Some(Model { id: id.into(), name: v["name"].as_str().unwrap_or(id).into(), price: price("prompt").zip(price("completion")) })
}

impl Client {
    pub fn new(cfg: &Config, key: &str) -> anyhow::Result<Self> {
        let http = reqwest::Client::builder()
            .user_agent(concat!("swoop/", env!("CARGO_PKG_VERSION")))
            .connect_timeout(Duration::from_secs(6))
            .pool_idle_timeout(None)
            .tcp_nodelay(true)
            .http2_keep_alive_interval(Duration::from_secs(20))
            .http2_keep_alive_timeout(Duration::from_secs(8))
            .http2_keep_alive_while_idle(true)
            .http2_adaptive_window(true)
            .build()
            .map_err(|e| {
                use std::error::Error;
                let why = e.source().map_or(e.to_string(), |s| s.to_string());
                if why.contains("CA cert") {
                    anyhow::anyhow!("No trusted certificates on this system. Install them with: sudo pacman -S ca-certificates")
                } else {
                    anyhow::anyhow!("Could not set up networking: {why}")
                }
            })?;
        let mut provider = json!({});
        if cfg.speed.route == "latency" || cfg.speed.route == "throughput" {
            provider["sort"] = json!(cfg.speed.route);
        }
        if cfg.speed.route == "latency" {
            // A quick first token from a slow provider is no bargain.
            provider["preferred_min_throughput"] = json!({ "p50": 80 });
        }
        if cfg.privacy.deny_data_collection {
            provider["data_collection"] = json!("deny");
        }
        if cfg.privacy.zero_data_retention {
            provider["zdr"] = json!(true);
        }
        Ok(Self { http, base: cfg.api.base_url.trim_end_matches('/').into(), key: key.into(), provider })
    }

    fn post(&self, path: &str) -> reqwest::RequestBuilder {
        self.http
            .post(format!("{}{path}", self.base))
            .bearer_auth(&self.key)
            .header("X-Title", "Swoop")
    }

    /// Opens the connection ahead of time, so the first task skips DNS, TCP and TLS.
    pub fn warm(&self) {
        let me = self.clone();
        runtime().spawn(async move {
            let _ = me.check_key().await;
        });
    }

    /// Validates the key. Returns remaining credit when the key has a limit.
    pub async fn check_key(&self) -> Result<Option<f64>, String> {
        let r = self
            .http
            .get(format!("{}/key", self.base))
            .bearer_auth(&self.key)
            .timeout(Duration::from_secs(10))
            .send()
            .await
            .map_err(|e| network_error(&e))?;
        if !r.status().is_success() {
            return Err(explain(r.status().as_u16(), "", "").message);
        }
        let v: Value = r.json().await.map_err(|e| e.to_string())?;
        Ok(v["data"]["limit_remaining"].as_f64())
    }

    /// Every model that can look at a picture and write an answer.
    pub async fn models(&self) -> Result<Vec<Model>, String> {
        let mut r = self.http.get(format!("{}/models?input_modalities=image&output_modalities=text&limit=1000", self.base)).timeout(Duration::from_secs(15));
        if !self.key.is_empty() {
            r = r.bearer_auth(&self.key);
        }
        let r = r.send().await.map_err(|e| network_error(&e))?;
        if !r.status().is_success() {
            return Err(explain(r.status().as_u16(), "", "").message);
        }
        let v: Value = r.json().await.map_err(|e| e.to_string())?;
        Ok(v["data"].as_array().into_iter().flatten().filter_map(model).collect())
    }

    /// Starts a reply. If `hedge_after` passes without a first word, `backup`
    /// starts too and whichever speaks first wins. If the primary fails, the
    /// backup takes over at once.
    pub fn stream(&self, primary: Request, backup: Option<Request>, hedge_after: Option<Duration>) -> Reply {
        let (tx, rx) = crossbeam_channel::unbounded();
        let me = self.clone();
        let task = runtime().spawn(async move { me.race(primary, backup, hedge_after, tx).await });
        Reply { rx, task }
    }

    async fn race(self, primary: Request, backup: Option<Request>, hedge_after: Option<Duration>, tx: Sender<StreamEvent>) {
        let start = Instant::now();
        let reqs: Vec<Request> = std::iter::once(primary).chain(backup).collect();
        let (ptx, mut prx) = tokio::sync::mpsc::unbounded_channel::<(usize, Result<Piece, Failure>)>();
        let mut tasks = tokio::task::JoinSet::new();
        let mut aborts: Vec<Option<tokio::task::AbortHandle>> = vec![None; reqs.len()];
        let mut providers = vec![String::new(); reqs.len()];
        let mut tries = vec![0u32; reqs.len()];
        let mut dead = vec![false; reqs.len()];
        let mut winner: Option<usize> = None;
        let mut said_thinking = false;

        let launch = |i: usize, delay: Duration, tasks: &mut tokio::task::JoinSet<()>, tries: &mut Vec<u32>, aborts: &mut Vec<Option<tokio::task::AbortHandle>>| {
            tries[i] += 1;
            let (me, req, ptx) = (self.clone(), reqs[i].clone(), ptx.clone());
            let h = tasks.spawn(async move {
                tokio::time::sleep(delay).await;
                if let Err(f) = me.attempt(req, i, &ptx).await {
                    let _ = ptx.send((i, Err(f)));
                }
            });
            aborts[i] = Some(h);
        };
        launch(0, Duration::ZERO, &mut tasks, &mut tries, &mut aborts);
        let hedge = tokio::time::sleep(hedge_after.unwrap_or(Duration::from_secs(3600)));
        tokio::pin!(hedge);
        let mut hedged = reqs.len() < 2 || hedge_after.is_none();
        let mut last_error = String::new();

        loop {
            let idle = if winner.is_some() { Duration::from_secs(20) } else { Duration::from_secs(60) };
            let msg = tokio::select! {
                m = prx.recv() => m,
                _ = &mut hedge, if !hedged => {
                    hedged = true;
                    if winner.is_none() && tries[1] == 0 {
                        launch(1, Duration::ZERO, &mut tasks, &mut tries, &mut aborts);
                    }
                    continue;
                }
                _ = tokio::time::sleep(idle) => {
                    let _ = tx.send(StreamEvent::Error("The model stopped responding".into()));
                    return;
                }
            };
            let Some((i, piece)) = msg else { return };
            if winner.is_some_and(|w| w != i) {
                continue;
            }
            match piece {
                Ok(Piece::Provider(p)) => providers[i] = p,
                Ok(Piece::Thinking) => {
                    if !said_thinking && winner.is_none() {
                        said_thinking = true;
                        let _ = tx.send(StreamEvent::Thinking);
                    }
                }
                Ok(Piece::Text(t)) => {
                    if winner.is_none() {
                        winner = Some(i);
                        for (j, a) in aborts.iter().enumerate() {
                            if let (true, Some(a)) = (j != i, a) {
                                a.abort();
                            }
                        }
                        let _ = tx.send(StreamEvent::Started { which: i, ttft: start.elapsed(), provider: providers[i].clone() });
                    }
                    if tx.send(StreamEvent::Text(t)).is_err() {
                        return;
                    }
                }
                Ok(Piece::End(u)) => {
                    if winner.is_none() {
                        // An empty reply. Treat it like a failure worth retrying.
                        let _ = ptx.send((i, Err(Failure { message: "The model returned an empty reply".into(), retry: true, other_model: true })));
                        continue;
                    }
                    let _ = tx.send(StreamEvent::End(u));
                    return;
                }
                Err(f) => {
                    log::warn!("{}: {}", reqs[i].model, f.message);
                    if winner.is_some() {
                        let _ = tx.send(StreamEvent::Error(f.message));
                        return;
                    }
                    last_error = if last_error.is_empty() || i == 0 { f.message.clone() } else { last_error };
                    let can_retry = f.retry && tries[i] < 3;
                    if !can_retry {
                        dead[i] = true;
                    }
                    if f.other_model && reqs.len() > 1 && tries[1] == 0 {
                        launch(1, Duration::ZERO, &mut tasks, &mut tries, &mut aborts);
                    }
                    if can_retry {
                        let backoff = Duration::from_millis(250 << (tries[i] - 1));
                        launch(i, backoff, &mut tasks, &mut tries, &mut aborts);
                    }
                    let waiting = (0..reqs.len()).any(|j| tries[j] > 0 && !dead[j]);
                    if !waiting || (!f.retry && !f.other_model) {
                        let _ = tx.send(StreamEvent::Error(last_error));
                        return;
                    }
                }
            }
        }
    }

    async fn attempt(&self, r: Request, i: usize, out: &tokio::sync::mpsc::UnboundedSender<(usize, Result<Piece, Failure>)>) -> Result<(), Failure> {
        let mut body = json!({
            "model": r.model,
            "messages": r.messages,
            "stream": true,
            "max_tokens": r.max_tokens,
            "session_id": r.session,
            "usage": { "include": true },
            "provider": self.provider,
        });
        let mut effort = r.effort.clone();
        if let Some(least) = THINKS.lock().unwrap().get(&r.model).filter(|_| effort == "none" || effort == "minimal") {
            effort = least.to_string();
        }
        let resp = loop {
            if !effort.is_empty() {
                body["reasoning"] = json!({ "effort": effort });
            }
            let resp = self.post("/chat/completions").json(&body).send().await.map_err(|e| Failure {
                message: network_error(&e),
                retry: true,
                other_model: false,
            })?;
            let status = resp.status().as_u16();
            if status == 200 {
                break resp;
            }
            let text = resp.text().await.unwrap_or_default();
            let Some(more) = think_more(status, &text, &effort) else { return Err(explain(status, &text, &r.model)) };
            log::info!("{} doesn't take thinking \"{effort}\", trying \"{more}\"", r.model);
            THINKS.lock().unwrap().insert(r.model.clone(), more);
            effort = more.into();
        };
        let send = |p| out.send((i, Ok(p))).is_ok();
        let mut body = resp.bytes_stream();
        let mut buf: Vec<u8> = Vec::with_capacity(4096);
        let mut usage = Usage::default();
        let mut named = false;
        while let Some(chunk) = body.next().await {
            buf.extend_from_slice(&chunk.map_err(|e| Failure { message: network_error(&e), retry: true, other_model: true })?);
            let mut start = 0;
            while let Some(n) = buf[start..].iter().position(|b| *b == b'\n') {
                let line = &buf[start..start + n];
                start += n + 1;
                let Some(data) = line.strip_prefix(b"data:") else { continue };
                let data = data.trim_ascii();
                if data == b"[DONE]" {
                    send(Piece::End(usage));
                    return Ok(());
                }
                let Ok(v) = serde_json::from_slice::<Value>(data) else { continue };
                if let Some(e) = v.get("error").filter(|e| !e.is_null()) {
                    let code = e["code"].as_u64().unwrap_or(502) as u16;
                    return Err(explain(code, &v.to_string(), &r.model));
                }
                if let (false, Some(p)) = (named, v["provider"].as_str()) {
                    named = true;
                    send(Piece::Provider(p.to_string()));
                }
                let d = &v["choices"][0]["delta"];
                if let Some(t) = d["content"].as_str().filter(|t| !t.is_empty()) {
                    if !send(Piece::Text(t.to_string())) {
                        return Ok(());
                    }
                } else if d["reasoning"].is_string() || d["reasoning_details"].is_array() {
                    send(Piece::Thinking);
                }
                let u = &v["usage"];
                if u.is_object() {
                    usage = Usage {
                        prompt: u["prompt_tokens"].as_u64().unwrap_or(0),
                        cached: u["prompt_tokens_details"]["cached_tokens"].as_u64().unwrap_or(0),
                        completion: u["completion_tokens"].as_u64().unwrap_or(0),
                        cost: u["cost"].as_f64().unwrap_or(0.0),
                    };
                }
            }
            buf.drain(..start);
        }
        send(Piece::End(usage));
        Ok(())
    }

    /// Speech to text for 16 kHz mono samples.
    pub async fn transcribe(&self, model: &str, language: &str, pcm: &[i16]) -> Result<String, String> {
        use base64::Engine;
        let mut body = json!({
            "model": model,
            "input_audio": {
                "data": base64::engine::general_purpose::STANDARD.encode(wav(pcm)),
                "format": "wav",
            },
        });
        if !language.is_empty() {
            body["language"] = json!(language);
        }
        if let Some(dc) = self.provider.get("data_collection") {
            body["provider"] = json!({ "data_collection": dc });
        }
        let r = self
            .post("/audio/transcriptions")
            .json(&body)
            .timeout(Duration::from_secs(20))
            .send()
            .await
            .map_err(|e| network_error(&e))?;
        let status = r.status().as_u16();
        let text = r.text().await.map_err(|e| network_error(&e))?;
        if status != 200 {
            return Err(explain(status, &text, model).message);
        }
        let v: Value = serde_json::from_str(&text).map_err(|e| e.to_string())?;
        Ok(v["text"].as_str().unwrap_or("").trim().to_string())
    }
}

pub fn wav(pcm: &[i16]) -> Vec<u8> {
    let n = (pcm.len() * 2) as u32;
    let mut v = Vec::with_capacity(44 + n as usize);
    v.extend_from_slice(b"RIFF");
    v.extend_from_slice(&(36 + n).to_le_bytes());
    v.extend_from_slice(b"WAVEfmt ");
    v.extend_from_slice(&16u32.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&1u16.to_le_bytes());
    v.extend_from_slice(&16_000u32.to_le_bytes());
    v.extend_from_slice(&32_000u32.to_le_bytes());
    v.extend_from_slice(&2u16.to_le_bytes());
    v.extend_from_slice(&16u16.to_le_bytes());
    v.extend_from_slice(b"data");
    v.extend_from_slice(&n.to_le_bytes());
    for s in pcm {
        v.extend_from_slice(&s.to_le_bytes());
    }
    v
}

fn network_error(e: &reqwest::Error) -> String {
    if e.is_timeout() {
        "OpenRouter took too long to answer".into()
    } else {
        "Can't reach OpenRouter. Check your internet connection".into()
    }
}

/// The least thinking a model accepts, for those that refuse to do without.
static THINKS: Mutex<BTreeMap<String, &'static str>> = Mutex::new(BTreeMap::new());

/// The next step up, when a model turned this little thinking down.
fn think_more(status: u16, body: &str, effort: &str) -> Option<&'static str> {
    let b = body.to_lowercase();
    if status != 400 || !(b.contains("reasoning") || b.contains("thinking") || b.contains("effort")) {
        return None;
    }
    match effort {
        "none" => Some("minimal"),
        "minimal" => Some("low"),
        _ => None,
    }
}

fn explain(status: u16, body: &str, model: &str) -> Failure {
    let detail = serde_json::from_str::<Value>(body)
        .ok()
        .and_then(|v| v["error"]["message"].as_str().map(str::to_string))
        .unwrap_or_default();
    let (message, retry, other_model) = match status {
        401 => ("OpenRouter rejected the API key. Run `swoop key` to set a new one".to_string(), false, false),
        402 => ("Your OpenRouter account is out of credit. Add some at openrouter.ai/credits".to_string(), false, false),
        404 => (
            format!("No provider offers {model} with your settings. Try another model, or relax [privacy] in the config"),
            false,
            true,
        ),
        408 | 429 | 500..=599 => (format!("{model} is busy ({status})"), true, true),
        413 => ("The screenshot is too large for this model. Lower image_long_edge in the config".to_string(), false, true),
        _ => (format!("{model} refused the request ({status}): {}", detail.chars().take(160).collect::<String>()), false, true),
    };
    Failure { message, retry, other_model }
}
