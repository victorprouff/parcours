//! Vérifie au démarrage si une version plus récente a été publiée sur GitHub.

use serde::Deserialize;
use std::sync::mpsc::{self, Receiver};
use std::time::Duration;

pub const CURRENT: &str = env!("CARGO_PKG_VERSION");
const LATEST_URL: &str = "https://api.github.com/repos/victorprouff/parcours/releases/latest";

/// Version disponible plus récente que celle en cours.
pub struct Release {
    pub version: String,
    /// Page de la Release (liens de téléchargement).
    pub url: String,
}

#[derive(Deserialize)]
struct ApiRelease {
    tag_name: String,
    html_url: String,
}

fn fetch_latest() -> Result<ApiRelease, ureq::Error> {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(10)))
        .user_agent(concat!("parcours/", env!("CARGO_PKG_VERSION")))
        .build()
        .into();
    agent
        .get(LATEST_URL)
        .header("Accept", "application/vnd.github+json")
        .call()?
        .body_mut()
        .read_json()
}

/// « v1.2.3 » ou « 1.2 » → (1, 2, 3) / (1, 2, 0). Un suffixe « -beta » est ignoré.
fn parse_version(s: &str) -> Option<(u32, u32, u32)> {
    let s = s.trim().trim_start_matches(['v', 'V']);
    let s = s.split(['-', '+']).next()?;
    let mut parts = s.split('.').map(|p| p.parse::<u32>());
    let major = parts.next()?.ok()?;
    let minor = parts.next().unwrap_or(Ok(0)).ok()?;
    let patch = parts.next().unwrap_or(Ok(0)).ok()?;
    Some((major, minor, patch))
}

fn is_newer(tag: &str, current: &str) -> bool {
    matches!((parse_version(tag), parse_version(current)), (Some(t), Some(c)) if t > c)
}

/// Lance la vérification sans bloquer l'interface. Sans réseau, il ne se passe rien.
pub fn check_in_background(ctx: eframe::egui::Context) -> Receiver<Release> {
    let (tx, rx) = mpsc::channel();
    std::thread::spawn(move || {
        if let Ok(r) = fetch_latest()
            && is_newer(&r.tag_name, CURRENT)
        {
            let version = r.tag_name.trim_start_matches(['v', 'V']).to_string();
            if tx.send(Release { version, url: r.html_url }).is_ok() {
                ctx.request_repaint();
            }
        }
    });
    rx
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn versions() {
        assert_eq!(parse_version("v0.2.0"), Some((0, 2, 0)));
        assert_eq!(parse_version("1.3"), Some((1, 3, 0)));
        assert_eq!(parse_version("v1.0.0-beta.1"), Some((1, 0, 0)));
        assert_eq!(parse_version("nimporte"), None);
        assert!(is_newer("v0.2.0", "0.1.0"));
        assert!(is_newer("v0.10.0", "0.9.3"));
        assert!(!is_newer("v0.1.0", "0.1.0"));
        assert!(!is_newer("v0.0.9", "0.1.0"));
        assert!(!is_newer("brouillon", "0.1.0"));
    }
}
