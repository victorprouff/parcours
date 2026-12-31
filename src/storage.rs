//! Sauvegarde locale (JSON) des entraînements et des tracés, et détection de la montre.

use crate::course::{Turn, Turns};
use crate::model::Workout;
use crate::plan::Paces;
use crate::route::{LegKey, Legs, Point, Route};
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

impl Library {
    /// Ajoute un entraînement, avec un identifiant à lui, et renvoie son index.
    pub fn add(&mut self, workout: Workout) -> usize {
        self.workouts.push(Workout { id: 0, ..workout });
        self.identify();
        self.workouts.len() - 1
    }

    /// Donne un identifiant aux entraînements qui n'en ont pas. L'heure évite de reprendre celui
    /// d'un entraînement supprimé, dont un tracé pourrait encore se souvenir.
    pub fn identify(&mut self) {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(1, |d| d.as_millis() as u64);
        let first = self.workouts.iter().map(|w| w.id + 1).max().unwrap_or(1).max(now);
        for (id, w) in (first..).zip(self.workouts.iter_mut().filter(|w| w.id == 0)) {
            w.id = id;
        }
    }
}

fn data_path(name: &str) -> Option<PathBuf> {
    Some(dirs::data_dir()?.join("parcours").join(name))
}

fn library_path() -> Option<PathBuf> {
    data_path("bibliotheque.json")
}

/// Contenu de `traces.json`, à part de la bibliothèque car bien plus volumineux.
#[derive(Serialize, Deserialize, Default)]
pub struct RoutesFile {
    pub routes: Vec<Route>,
    /// Tronçons calculés : les tracés restent lisibles hors ligne.
    legs: Vec<(LegKey, Vec<Point>)>,
    /// Absents des fichiers de la première version de l'onglet : ils seront redemandés.
    #[serde(default)]
    turns: Vec<(LegKey, Vec<Turn>)>,
    /// Dernière vue de la carte : longitude, latitude, zoom.
    pub view: Option<(f64, f64, f64)>,
    /// Allures sur le plat par zone cardio.
    #[serde(default)]
    pub paces: Option<Paces>,
}

impl RoutesFile {
    /// Ne garde que les tronçons qui servent encore.
    pub fn new(routes: &[Route], legs: &Legs, turns: &Turns, view: Option<(f64, f64, f64)>) -> Self {
        let used: std::collections::HashSet<LegKey> = routes.iter().flat_map(Route::leg_keys).collect();
        let turns = used.iter().filter_map(|k| Some((*k, turns.get(k)?.clone()))).collect();
        let legs = used.into_iter().filter_map(|k| Some((k, legs.get(&k)?.clone()))).collect();
        Self { routes: routes.to_vec(), legs, turns, view, paces: None }
    }

    pub fn turns(&mut self) -> Turns {
        std::mem::take(&mut self.turns).into_iter().collect()
    }

    pub fn legs(&mut self) -> Legs {
        std::mem::take(&mut self.legs).into_iter().collect()
    }
}

pub fn load_routes() -> RoutesFile {
    data_path("traces.json").map(|p| read_routes(&p)).unwrap_or_default()
}

fn read_routes(path: &Path) -> RoutesFile {
    let Ok(text) = std::fs::read_to_string(path) else { return RoutesFile::default() };
    serde_json::from_str(&text).unwrap_or_else(|_| {
        // Fichier illisible : on le met de côté au lieu de l'écraser à la prochaine sauvegarde.
        let _ = std::fs::rename(path, path.with_extension("json.illisible"));
        RoutesFile::default()
    })
}

pub fn save_routes(file: &RoutesFile) -> std::io::Result<()> {
    let path = data_path("traces.json").ok_or_else(|| std::io::Error::other("dossier de données introuvable"))?;
    write_routes(&path, file)
}

fn write_routes(path: &Path, file: &RoutesFile) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    // Par un fichier temporaire : une coupure en pleine écriture ne perd pas les tracés.
    let temp = path.with_extension("json.tmp");
    std::fs::write(&temp, serde_json::to_vec(file)?)?;
    std::fs::rename(temp, path)
}

/// Dossier où garder les images de carte déjà téléchargées.
pub fn tiles_cache() -> Option<PathBuf> {
    Some(dirs::cache_dir()?.join("parcours").join("cartes"))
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
    fn workouts_get_distinct_ids() {
        let mut lib: Library = serde_json::from_str(r#"{"workouts":[{"name":"a","nodes":[]},{"name":"b","nodes":[]}],"export_dir":""}"#).unwrap();
        lib.identify();
        let copy = lib.workouts[0].clone();
        assert_eq!(lib.add(copy), 2);
        let ids: std::collections::HashSet<u64> = lib.workouts.iter().map(|w| w.id).collect();
        assert!(ids.len() == 3 && !ids.contains(&0));
    }

    #[test]
    fn routes_roundtrip() {
        use crate::route::{LegKind, Pos};
        let dir = std::env::temp_dir().join(format!("parcours-traces-{}", std::process::id()));
        let path = dir.join("traces.json");
        let mut route = Route::new("Forêt");
        route.push(Pos::new(2.600001, 48.4), LegKind::Trail);
        route.push(Pos::new(2.61, 48.41), LegKind::Trail);
        let point = Point { pos: Pos::new(2.600001, 48.4), ele: Some(122.51) };
        let unused = LegKey { kind: LegKind::Straight, ..route.leg(1) };
        let legs = Legs::from([(route.leg(1), vec![point]), (unused, vec![point])]);
        write_routes(&path, &RoutesFile::new(std::slice::from_ref(&route), &legs, &Turns::new(), Some((2.6, 48.4, 14.0)))).unwrap();
        let mut read = read_routes(&path);
        assert_eq!(read.routes, [route.clone()]);
        assert_eq!(read.view, Some((2.6, 48.4, 14.0)));
        assert_eq!(read.legs(), Legs::from([(route.leg(1), vec![point])]), "le tronçon inutile est oublié");

        // Fichier d'avant les virages.
        let text = std::fs::read_to_string(&path).unwrap().replace(r#""turns":[],"#, "");
        assert!(!text.contains("turns"));
        std::fs::write(&path, text).unwrap();
        assert_eq!(read_routes(&path).routes.len(), 1);

        std::fs::write(&path, "abîmé").unwrap();
        assert!(read_routes(&path).routes.is_empty());
        assert!(dir.join("traces.json.illisible").exists());
        std::fs::remove_dir_all(&dir).unwrap();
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
