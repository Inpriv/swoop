//! User configuration: `~/.config/swoop/config.toml`, plus the API key.

use anyhow::{Context, Result};
use serde::{Deserialize, Serialize};
use std::path::PathBuf;

pub const DEFAULT_CONFIG: &str = include_str!("default_config.toml");

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
#[derive(Default)]
pub struct Config {
    pub models: Models,
    pub speed: Speed,
    pub privacy: Privacy,
    pub safety: Safety,
    pub screen: ScreenCfg,
    pub voice: Voice,
    pub api: Api,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Models {
    pub fast: String,
    pub fast_effort: String,
    pub smart: String,
    pub smart_effort: String,
    /// Per-model coordinate convention: "norm" (0-1000) or "pixel".
    pub coords: std::collections::BTreeMap<String, String>,
    /// Try out a model once before its first task.
    pub check: bool,
}

impl Default for Models {
    fn default() -> Self {
        Self {
            fast: "deepseek/deepseek-v4.1-flash-1214".into(),
            fast_effort: "none".into(),
            smart: "google/gemini-3.6-flash".into(),
            smart_effort: "low".into(),
            coords: Default::default(),
            check: true,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Speed {
    /// latency | throughput | auto
    pub route: String,
    pub hedge_after_ms: u64,
    pub image_long_edge: u32,
    pub jpeg_quality: u8,
    pub type_delay_us: u64,
    pub settle_max_ms: u64,
}

impl Default for Speed {
    fn default() -> Self {
        Self {
            route: "latency".into(),
            hedge_after_ms: 1500,
            image_long_edge: 1280,
            jpeg_quality: 72,
            type_delay_us: 1500,
            settle_max_ms: 700,
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Privacy {
    /// Only use providers that do not train on or retain prompts for training.
    pub deny_data_collection: bool,
    /// Only use providers with zero data retention.
    pub zero_data_retention: bool,
}

impl Default for Privacy {
    fn default() -> Self {
        Self { deny_data_collection: true, zero_data_retention: false }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Safety {
    /// ask | off
    pub shell: String,
    /// Programs that may run without asking (no shell syntax is interpreted).
    pub shell_allow: Vec<String>,
    /// Ask before clicks labelled Send, Delete, Pay, and so on.
    pub confirm_risky: bool,
    pub max_steps: u32,
    pub max_cost_usd: f64,
    /// Pause when the physical mouse moves.
    pub yield_to_mouse: bool,
}

impl Default for Safety {
    fn default() -> Self {
        Self {
            shell: "ask".into(),
            shell_allow: vec![],
            confirm_risky: true,
            max_steps: 80,
            max_cost_usd: 0.50,
            yield_to_mouse: true,
        }
    }
}

impl Default for ScreenCfg {
    fn default() -> Self {
        Self { output: String::new(), backend: String::new(), hide_cursor: true }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScreenCfg {
    /// Output name such as "DP-1". Empty follows the focused monitor.
    pub output: String,
    /// auto | wlroots | kwin | x11
    pub backend: String,
    /// Leave only Swoop's own pointer on the screen while it works. GNOME and X11.
    pub hide_cursor: bool,
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Voice {
    pub model: String,
    pub language: String,
    /// How long a pause ends your sentence.
    pub end_silence_ms: u64,
    /// Command that writes raw 16 kHz mono s16le audio to stdout. Empty picks one.
    pub recorder: String,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            model: "openai/whisper-large-v3-turbo".into(),
            language: String::new(),
            end_silence_ms: 650,
            recorder: String::new(),
        }
    }
}

#[derive(Debug, Clone, Deserialize, Serialize)]
#[serde(default, deny_unknown_fields)]
pub struct Api {
    pub base_url: String,
}

impl Default for Api {
    fn default() -> Self {
        Self { base_url: "https://openrouter.ai/api/v1".into() }
    }
}

fn xdg(var: &str, fallback: &str) -> PathBuf {
    match std::env::var_os(var) {
        Some(v) if !v.is_empty() => PathBuf::from(v),
        _ => PathBuf::from(std::env::var_os("HOME").unwrap_or_else(|| "/".into())).join(fallback),
    }
}

pub fn config_dir() -> PathBuf {
    xdg("XDG_CONFIG_HOME", ".config").join("swoop")
}
pub fn state_dir() -> PathBuf {
    xdg("XDG_STATE_HOME", ".local/state").join("swoop")
}
pub fn cache_dir() -> PathBuf {
    xdg("XDG_CACHE_HOME", ".cache").join("swoop")
}
pub fn config_path() -> PathBuf {
    config_dir().join("config.toml")
}
pub fn key_path() -> PathBuf {
    config_dir().join("key")
}
pub fn style_path() -> PathBuf {
    config_dir().join("style.css")
}
pub fn instructions_path() -> PathBuf {
    config_dir().join("instructions.md")
}

impl Config {
    /// Loads the config, writing a commented default on first run.
    pub fn load() -> Result<Self> {
        let path = config_path();
        let text = match std::fs::read_to_string(&path) {
            Ok(t) => t,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                if std::fs::create_dir_all(config_dir()).is_ok() {
                    let _ = std::fs::write(&path, DEFAULT_CONFIG);
                }
                return Ok(Self::default());
            }
            Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
        };
        let mut c: Self = toml::from_str(&text).with_context(|| format!("in {}", path.display()))?;
        c.speed.image_long_edge = c.speed.image_long_edge.clamp(640, 3840);
        c.speed.jpeg_quality = c.speed.jpeg_quality.clamp(30, 95);
        c.speed.type_delay_us = c.speed.type_delay_us.clamp(200, 100_000);
        Ok(c)
    }
}

/// Changes one setting in the file and leaves its comments and everything else alone.
pub fn set(section: &str, name: &str, value: impl Into<toml_edit::Value>) -> Result<()> {
    let path = config_path();
    let text = match std::fs::read_to_string(&path) {
        Ok(t) => t,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => DEFAULT_CONFIG.to_string(),
        Err(e) => return Err(e).with_context(|| format!("reading {}", path.display())),
    };
    let new = edit(&text, section, name, value.into())?;
    std::fs::create_dir_all(config_dir())?;
    // Written in place, because the file is often a link into someone's dotfiles.
    std::fs::write(&path, new).with_context(|| format!("writing {}", path.display()))
}

fn edit(text: &str, section: &str, name: &str, mut value: toml_edit::Value) -> Result<String> {
    // A file with a mistake in it is the user's to fix, not ours to rewrite.
    toml::from_str::<Config>(text).context("config.toml has a mistake in it")?;
    let mut doc: toml_edit::DocumentMut = text.parse()?;
    let table = doc.entry(section).or_insert_with(toml_edit::table).as_table_like_mut().context("config.toml is laid out in an unexpected way")?;
    match table.get_mut(name).and_then(|i| i.as_value_mut()) {
        Some(old) => {
            // The comment at the end of the line belongs to the old value. Keep it in its column.
            let mut decor = old.decor().clone();
            let after = decor.suffix().and_then(|s| s.as_str()).unwrap_or_default().to_string();
            let words = after.trim_start_matches(' ');
            if words.starts_with('#') {
                let (before, now) = (old.clone().decorated("", "").to_string().len(), value.clone().decorated("", "").to_string().len());
                let gap = (before + after.len() - words.len()).saturating_sub(now).max(1);
                decor.set_suffix(format!("{}{words}", " ".repeat(gap)));
            }
            *value.decor_mut() = decor;
            *old = value;
        }
        None => {
            table.insert(name, toml_edit::Item::Value(value));
        }
    }
    let new = doc.to_string();
    toml::from_str::<Config>(&new).context("that value is not allowed")?;
    Ok(new)
}

/// The API key: `$OPENROUTER_API_KEY` first, then `~/.config/swoop/key`.
pub fn api_key() -> Option<String> {
    let clean = |s: String| {
        let s = s.trim().to_string();
        (!s.is_empty()).then_some(s)
    };
    std::env::var("OPENROUTER_API_KEY")
        .ok()
        .and_then(clean)
        .or_else(|| std::fs::read_to_string(key_path()).ok().and_then(clean))
}

/// Saves the key readable only by the current user.
pub fn save_api_key(key: &str) -> Result<()> {
    use std::io::Write;
    use std::os::unix::fs::{OpenOptionsExt, PermissionsExt};
    std::fs::create_dir_all(config_dir())?;
    let mut f = std::fs::OpenOptions::new()
        .write(true)
        .create(true)
        .truncate(true)
        .mode(0o600)
        .open(key_path())?;
    f.set_permissions(std::fs::Permissions::from_mode(0o600))?;
    writeln!(f, "{}", key.trim())?;
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn shipped_config_matches_defaults() {
        let parsed: Config = toml::from_str(DEFAULT_CONFIG).unwrap();
        assert_eq!(
            serde_json::to_value(&parsed).unwrap(),
            serde_json::to_value(Config::default()).unwrap()
        );
    }

    #[test]
    fn edits_keep_the_rest_of_the_file() {
        let changes = |new: &str| -> Vec<String> { new.lines().filter(|l| !DEFAULT_CONFIG.lines().any(|d| d == *l)).map(String::from).collect() };
        let t = edit(DEFAULT_CONFIG, "models", "fast", "a/b".into()).unwrap();
        assert_eq!(changes(&t), ["fast = \"a/b\""]);
        let t = edit(DEFAULT_CONFIG, "safety", "shell", "off".into()).unwrap();
        assert_eq!(changes(&t), ["shell = \"off\"                 # ask or off"]);
        let t = edit(DEFAULT_CONFIG, "speed", "route", "throughput".into()).unwrap();
        assert_eq!(changes(&t), ["route = \"throughput\"          # latency, throughput, or auto (OpenRouter's default)"]);
        assert_eq!(edit(&t, "speed", "route", "latency".into()).unwrap(), DEFAULT_CONFIG);
        let t = edit(DEFAULT_CONFIG, "safety", "max_cost_usd", 2.0.into()).unwrap();
        assert_eq!(toml::from_str::<Config>(&t).unwrap().safety.max_cost_usd, 2.0);
        // Files that leave most things out.
        assert_eq!(edit("", "voice", "language", "de".into()).unwrap(), "[voice]\nlanguage = \"de\"\n");
        let t = edit("# mine\n[models]\nsmart = 'x/y' # good one\n", "models", "check", false.into()).unwrap();
        assert_eq!(t, "# mine\n[models]\nsmart = 'x/y' # good one\ncheck = false\n");
        // Never touches a broken file, nor breaks a good one.
        assert!(edit("[models\n", "models", "fast", "a".into()).is_err());
        assert!(edit("[models]\nfsat = 'a'\n", "models", "fast", "a".into()).is_err());
        assert!(edit("", "safety", "max_steps", "many".into()).is_err());
    }

    #[test]
    fn typos_are_reported() {
        assert!(toml::from_str::<Config>("[speed]\nrout = \"latency\"").is_err());
    }
}
