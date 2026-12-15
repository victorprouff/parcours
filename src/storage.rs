//! Sauvegarde locale (JSON) et détection de la montre.

use crate::model::Workout;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
pub struct Library {
    pub workouts: Vec<Workout>,
    /// Dossier où déposer les .fit (normalement `<montre>/GARMIN/NewFiles`).
    pub export_dir: String,
}

impl Default for Library {
    fn default() -> Self {
        Self { workouts: vec![Workout::example()], export_dir: String::new() }
    }
}

fn library_path() -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("parcours").join("bibliotheque.json"))
}

pub fn load() -> Library {
    library_path()
        .and_then(|p| std::fs::read_to_string(p).ok())
        .and_then(|s| serde_json::from_str(&s).ok())
        .unwrap_or_default()
}

pub fn to_json(lib: &Library) -> String {
    serde_json::to_string_pretty(lib).unwrap_or_default()
}

pub fn save_json(json: &str) -> std::io::Result<()> {
    let path = library_path().ok_or_else(|| std::io::Error::other("dossier de données introuvable"))?;
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    std::fs::write(path, json)
}

/// Cherche un volume monté contenant un dossier `GARMIN`.
pub fn detect_watch() -> Option<PathBuf> {
    let mut roots: Vec<PathBuf> = Vec::new();
    if cfg!(windows) {
        roots.extend((b'D'..=b'Z').map(|l| PathBuf::from(format!("{}:\\", l as char))));
    } else {
        let user = std::env::var("USER").unwrap_or_default();
        for base in ["/Volumes".to_string(), format!("/media/{user}"), format!("/run/media/{user}"), "/media".into(), "/mnt".into()] {
            if let Ok(entries) = std::fs::read_dir(&base) {
                roots.extend(entries.flatten().map(|e| e.path()));
            }
        }
    }
    roots.into_iter().find_map(|root| {
        let garmin = root.join("GARMIN");
        garmin.is_dir().then(|| garmin.join("NewFiles"))
    })
}

pub fn export(dir: &Path, file_name: &str, bytes: &[u8]) -> std::io::Result<PathBuf> {
    std::fs::create_dir_all(dir)?;
    let path = dir.join(file_name);
    std::fs::write(&path, bytes)?;
    Ok(path)
}
