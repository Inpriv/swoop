//! Finds out what the newest Swoop is and downloads it. `swoop update` in the
//! command line program does the rest.

use crate::openrouter::runtime;
use anyhow::{bail, Context, Result};
use serde_json::Value;
use std::path::Path;
use std::time::Duration;

const REPO: &str = "Inpriv/swoop";

/// Where updates come from.
pub struct Source {
    recipe: String,
    releases: String,
    pub git: String,
}

/// A package that is ready to install.
pub struct Package {
    pub name: String,
    pub url: String,
    pub sha256: String,
}

impl Source {
    pub fn new() -> Self {
        // For the tests, which bring their own small GitHub. Only from this machine.
        if let Some(at) = std::env::var("SWOOP_UPDATE_FROM").ok().filter(|u| u.starts_with("http://127.0.0.1:")) {
            return Self { recipe: format!("{at}/PKGBUILD"), releases: format!("{at}/releases"), git: format!("{at}/repo.git") };
        }
        Self {
            recipe: format!("https://raw.githubusercontent.com/{REPO}/main/packaging/PKGBUILD"),
            releases: format!("https://api.github.com/repos/{REPO}/releases/tags"),
            git: format!("https://github.com/{REPO}"),
        }
    }

    /// The version that the project is at.
    pub fn latest(&self, patience: Duration) -> Result<String> {
        let text = get(&self.recipe, patience)?.context("GitHub doesn't have Swoop's package recipe")?;
        version_in(&String::from_utf8_lossy(&text)).context("could not find a version in Swoop's package recipe")
    }

    /// The package for this version and this kind of computer, if there is one.
    pub fn package(&self, version: &str) -> Result<Option<Package>> {
        let Some(text) = get(&format!("{}/v{version}", self.releases), Duration::from_secs(10))? else { return Ok(None) };
        Ok(pick(&serde_json::from_slice(&text)?, version, std::env::consts::ARCH))
    }
}

impl Default for Source {
    fn default() -> Self {
        Self::new()
    }
}

/// Reads the version from a PKGBUILD.
pub fn version_in(recipe: &str) -> Option<String> {
    let v = recipe.lines().find_map(|l| l.strip_prefix("pkgver="))?.trim();
    (!v.is_empty() && v.chars().all(|c| c.is_ascii_digit() || c == '.')).then(|| v.to_string())
}

pub fn newer(a: &str, than: &str) -> bool {
    let n = |v: &str| v.split('.').map(|p| p.parse().unwrap_or(0)).collect::<Vec<u32>>();
    let (mut a, mut b) = (n(a), n(than));
    let len = a.len().max(b.len());
    a.resize(len, 0);
    b.resize(len, 0);
    a > b
}

fn pick(release: &Value, version: &str, arch: &str) -> Option<Package> {
    release["assets"].as_array()?.iter().find_map(|a| {
        let name = a["name"].as_str()?;
        let fits = name.starts_with(&format!("swoop-{version}-")) && name.ends_with(&format!("-{arch}.pkg.tar.zst")) && !name.contains('/');
        // Without a checksum to compare with, building it is the safer way.
        let sum = a["digest"].as_str()?.strip_prefix("sha256:")?;
        fits.then(|| Some(Package { name: name.into(), url: a["browser_download_url"].as_str()?.into(), sha256: sum.to_lowercase() }))?
    })
}

fn get(url: &str, patience: Duration) -> Result<Option<Vec<u8>>> {
    runtime().block_on(async {
        let c = reqwest::Client::builder().user_agent(concat!("swoop/", env!("CARGO_PKG_VERSION"))).connect_timeout(patience.min(Duration::from_secs(10))).read_timeout(patience).build()?;
        let r = c.get(url).send().await.context("Can't reach GitHub. Check your internet connection")?;
        match r.status().as_u16() {
            200 => Ok(Some(r.bytes().await.context("the download from GitHub broke off")?.to_vec())),
            404 => Ok(None),
            403 | 429 => bail!("GitHub is busy or has had too many questions from your network. Try again later"),
            s => bail!("GitHub answered with error {s}"),
        }
    })
}

/// Downloads a package and checks that it is the one that was published.
pub fn fetch(p: &Package, to: &Path) -> Result<()> {
    let data = get(&p.url, Duration::from_secs(30))?.context("the package is gone from GitHub")?;
    std::fs::write(to, data)?;
    let out = std::process::Command::new("sha256sum").arg(to).output().context("running sha256sum")?;
    if !String::from_utf8_lossy(&out.stdout).trim_start_matches('\\').starts_with(&p.sha256) || p.sha256.len() != 64 {
        let _ = std::fs::remove_file(to);
        bail!("the downloaded package is not the one that was published, so it was deleted");
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn compares_versions() {
        assert!(newer("0.3.10", "0.3.9") && newer("1.0", "0.9.9") && newer("0.4", "0.3.9"));
        assert!(!newer("0.3.1", "0.3.1") && !newer("0.3", "0.3.0") && !newer("0.2.9", "0.3.0"));
        assert_eq!(version_in("# x\npkgname=swoop\npkgver=0.3.2\npkgrel=1\n").as_deref(), Some("0.3.2"));
        assert_eq!(version_in("pkgver=$(rm -rf x)\n"), None);
    }

    #[test]
    fn takes_only_the_right_package() {
        let a = |n: &str, d: &str| serde_json::json!({"name": n, "digest": d, "browser_download_url": format!("https://x/{n}")});
        let r = serde_json::json!({"assets": [a("swoop-0.3.2-1-aarch64.pkg.tar.zst", "sha256:AA"), a("swoop-0.3.2-1-x86_64.pkg.tar.zst.sig", "sha256:bb"), a("swoop-0.3.2-1-x86_64.pkg.tar.zst", "sha256:CC")]});
        assert_eq!(pick(&r, "0.3.2", "x86_64").map(|p| p.sha256).as_deref(), Some("cc"));
        assert!(pick(&r, "0.3.3", "x86_64").is_none());
        let bare = serde_json::json!({"assets": [{"name": "swoop-0.3.2-1-x86_64.pkg.tar.zst", "browser_download_url": "https://x"}]});
        assert!(pick(&bare, "0.3.2", "x86_64").is_none());
    }
}
