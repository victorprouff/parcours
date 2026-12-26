//! Sauvegarde locale (JSON) et détection de la montre.

use crate::model::Workout;
use serde::{Deserialize, Serialize};
use std::path::{Path, PathBuf};

#[derive(Serialize, Deserialize)]
pub struct Library {
    pub workouts: Vec<Workout>,
    /// Modèles de l'utilisateur. Absents des anciennes bibliothèques : on part alors
    /// des modèles d'origine (une liste vide, elle, est respectée).
    #[serde(default = "default_templates")]
    pub templates: Vec<Workout>,
    /// Dossier où déposer les .fit (normalement `<montre>/GARMIN/NewFiles`).
    pub export_dir: String,
}

fn default_templates() -> Vec<Workout> {
    vec![Workout::trail_strength()]
}

impl Default for Library {
    fn default() -> Self {
        Self { workouts: vec![Workout::example()], templates: default_templates(), export_dir: String::new() }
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
    if !dir.is_dir() {
        // On ne crée que le dernier dossier (`NewFiles`) : si son parent manque,
        // c'est que la montre n'est pas montée, et `create_dir_all` essaierait
        // de créer le point de montage (d'où un « Permission denied » trompeur).
        match dir.parent() {
            Some(parent) if parent.is_dir() => std::fs::create_dir(dir)?,
            _ => {
                return Err(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    format!("dossier {} introuvable : la montre est-elle branchée et montée ?", dir.display()),
                ));
            }
        }
    }
    let path = dir.join(file_name);
    std::fs::write(&path, bytes)?;
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn templates_default_only_when_missing() {
        let old: Library = serde_json::from_str(r#"{"workouts":[],"export_dir":""}"#).unwrap();
        assert_eq!(old.templates, vec![Workout::trail_strength()]);
        let emptied: Library = serde_json::from_str(r#"{"workouts":[],"templates":[],"export_dir":""}"#).unwrap();
        assert!(emptied.templates.is_empty());
    }

    #[test]
    fn export_refuses_missing_volume() {
        let base = std::env::temp_dir().join(format!("parcours-test-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&base);

        // Volume absent : erreur explicite, rien n'est créé.
        let missing = base.join("GARMIN").join("NewFiles");
        let err = export(&missing, "a.fit", b"x").unwrap_err();
        assert_eq!(err.kind(), std::io::ErrorKind::NotFound);
        assert!(!base.exists());

        // Volume présent sans NewFiles : le dossier est créé.
        std::fs::create_dir_all(base.join("GARMIN")).unwrap();
        let path = export(&missing, "a.fit", b"x").unwrap();
        assert_eq!(std::fs::read(path).unwrap(), b"x");
        std::fs::remove_dir_all(&base).unwrap();
    }
}
