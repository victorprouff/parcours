//! Lecture des entraînements (`GARMIN/Workouts`) et des tracés (`GARMIN/Courses`) de la montre.

use crate::exercise::Exercise;
use crate::fit::{SPORT_RUNNING, SPORT_TRAINING, SUB_SPORT_STRENGTH};
use crate::route::{Legs, Point, Pos, Route, climb};
use crate::model::{Duration, Intensity, Node, Repeat, Sport, Step, Target, Workout};
use fitparser::de::{DecodeOption, from_bytes_with_options};
use fitparser::profile::MesgNum;
use fitparser::{FitDataRecord, Value};
use std::path::{Path, PathBuf};

/// Un fichier d'entraînement trouvé sur la montre.
pub struct WatchWorkout {
    pub path: PathBuf,
    pub name: String,
    /// Entraînement décodé, si c'est de la course à pied ou de la musculation.
    pub workout: Option<Workout>,
    /// Vrai si certaines étapes utilisent des réglages que l'application ne gère pas
    /// (cible de cadence, durée « jusqu'à une FC »…) et ont été simplifiées.
    pub lossy: bool,
    /// Pourquoi l'entraînement n'est pas modifiable, le cas échéant.
    pub problem: Option<String>,
}

/// Dossier des entraînements, à côté de `NewFiles`.
pub fn workouts_dir(export_dir: &Path) -> Option<PathBuf> {
    let dir = export_dir.parent()?.join("Workouts");
    dir.is_dir().then_some(dir)
}

/// Fichiers `.fit` déposés dans `NewFiles` mais pas encore importés par la montre.
pub fn pending(export_dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(export_dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter(|e| is_fit(&e.path()))
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn is_fit(path: &Path) -> bool {
    path.is_file() && path.extension().is_some_and(|e| e.eq_ignore_ascii_case("fit"))
}

/// Liste les entraînements du dossier (sans les sous-dossiers : guidés, planifiés…).
pub fn list(dir: &Path) -> Vec<WatchWorkout> {
    let mut list: Vec<WatchWorkout> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| is_fit(p))
        .map(|path| {
            let fallback = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| decode(&b)) {
                Ok(d) => {
                    let problem = (!d.supported)
                        .then(|| "Ce n'est ni de la course à pied, ni de la musculation.".to_string());
                    let name = if d.workout.name.is_empty() { fallback } else { d.workout.name.clone() };
                    let workout = d.supported.then(|| Workout { watch_file: Some(path.clone()), ..d.workout });
                    WatchWorkout { path, name, workout, lossy: d.lossy, problem }
                }
                Err(e) => WatchWorkout {
                    path,
                    name: fallback,
                    workout: None,
                    lossy: false,
                    problem: Some(format!("Fichier illisible : {e}")),
                },
            }
        })
        .collect();
    list.sort_by_key(|w| w.name.to_lowercase());
    list
}

/// Un tracé trouvé sur la montre.
pub struct WatchCourse {
    pub path: PathBuf,
    pub name: String,
    pub points: Vec<Point>,
    /// En mètres.
    pub length: f64,
    /// Dénivelé positif, si les altitudes sont connues.
    pub climb: Option<f64>,
    /// Pourquoi le tracé est illisible, le cas échéant.
    pub problem: Option<String>,
}

/// Dossier des tracés, à côté de `NewFiles`.
pub fn courses_dir(export_dir: &Path) -> Option<PathBuf> {
    let dir = export_dir.parent()?.join("Courses");
    dir.is_dir().then_some(dir)
}

pub fn list_courses(dir: &Path) -> Vec<WatchCourse> {
    let files = std::fs::read_dir(dir).into_iter().flatten().flatten().map(|e| e.path()).filter(|p| is_fit(p));
    let mut list: Vec<WatchCourse> = files
        .map(|path| {
            let fallback = path.file_stem().unwrap_or_default().to_string_lossy().into_owned();
            match std::fs::read(&path).map_err(|e| e.to_string()).and_then(|b| decode_course(&b)) {
                Ok((name, points)) => {
                    let mut legs = Legs::new();
                    let track = Route::import("", &points, &mut legs).track(&legs);
                    WatchCourse {
                        path,
                        name: if name.is_empty() { fallback } else { name },
                        length: track.length(),
                        climb: track.elevations().map(|e| climb(&e).up),
                        points,
                        problem: None,
                    }
                }
                Err(e) => WatchCourse { path, name: fallback, points: vec![], length: 0.0, climb: None, problem: Some(e) },
            }
        })
        .collect();
    list.sort_by_key(|c| c.name.to_lowercase());
    list
}

/// Nom et points d'un fichier FIT « course ».
pub fn decode_course(bytes: &[u8]) -> Result<(String, Vec<Point>), String> {
    let options = [DecodeOption::ReturnNumericEnumValues].into();
    let records = from_bytes_with_options(bytes, &options).map_err(|e| format!("Fichier illisible : {e}"))?;
    let name = records.iter().find(|r| r.kind() == MesgNum::Course).map(|r| text(r, 5)).unwrap_or_default();
    let degrees = |v: f64| v * 180.0 / 2f64.powi(31);
    let mut points: Vec<Point> = records
        .iter()
        .filter(|r| r.kind() == MesgNum::Record)
        .filter_map(|r| {
            let pos = Pos::new(degrees(field(r, 1)?), degrees(field(r, 0)?));
            // Altitude « améliorée » de préférence.
            let ele = field(r, 78).or_else(|| field(r, 2)).map(|e| e as f32);
            Some(Point { pos, ele })
        })
        .collect();
    points.dedup_by_key(|p| p.pos);
    if points.len() < 2 { Err("Ce fichier ne contient pas de tracé.".into()) } else { Ok((name, points)) }
}

pub struct Decoded {
    pub workout: Workout,
    /// Vrai si le sport est géré par l'application.
    pub supported: bool,
    pub lossy: bool,
}

pub fn num(v: &Value) -> Option<f64> {
    Some(match *v {
        Value::Byte(x) | Value::Enum(x) | Value::UInt8(x) | Value::UInt8z(x) => x as f64,
        Value::SInt8(x) => x as f64,
        Value::UInt16(x) | Value::UInt16z(x) => x as f64,
        Value::SInt16(x) => x as f64,
        Value::UInt32(x) | Value::UInt32z(x) => x as f64,
        Value::SInt32(x) => x as f64,
        Value::UInt64(x) | Value::UInt64z(x) => x as f64,
        Value::SInt64(x) => x as f64,
        Value::Float32(x) => x as f64,
        Value::Float64(x) => x,
        _ => return None,
    })
}

/// Valeur numérique (déjà mise à l'échelle par fitparser) du champ `number`.
fn field(rec: &FitDataRecord, number: u8) -> Option<f64> {
    rec.fields().iter().find(|f| f.number() == number).and_then(|f| num(f.value()))
}

fn text(rec: &FitDataRecord, number: u8) -> String {
    match rec.fields().iter().find(|f| f.number() == number).map(|f| f.value()) {
        Some(Value::String(s)) => s.trim_end_matches('\0').trim().to_string(),
        _ => String::new(),
    }
}

/// Décode un fichier FIT « workout » vers le modèle de l'application.
pub fn decode(bytes: &[u8]) -> Result<Decoded, String> {
    let options = [DecodeOption::ReturnNumericEnumValues].into();
    let records = from_bytes_with_options(bytes, &options).map_err(|e| e.to_string())?;
    let header = records.iter().find(|r| r.kind() == MesgNum::Workout).ok_or("pas de message workout")?;
    let name = text(header, 8);
    let code = |number| field(header, number).map(|v| v as u8);
    let sport = match (code(4), code(11)) {
        (Some(SPORT_RUNNING), _) => Some(Sport::Running),
        (Some(SPORT_TRAINING), Some(SUB_SPORT_STRENGTH)) => Some(Sport::Strength),
        _ => None,
    };
    let titles: Vec<(Exercise, String)> = records
        .iter()
        .filter(|r| r.kind() == MesgNum::ExerciseTitle)
        .filter_map(|r| Some((exercise(r, 0, 1)?, text(r, 2))))
        .collect();

    let mut steps: Vec<&FitDataRecord> = records.iter().filter(|r| r.kind() == MesgNum::WorkoutStep).collect();
    steps.sort_by_key(|r| field(r, 254).map(|i| i as u32).unwrap_or(0));

    let mut lossy = false;
    // Nœuds de premier niveau, chacun avec l'index de sa première étape « à plat ».
    let mut items: Vec<(usize, Node)> = Vec::new();
    for (i, rec) in steps.iter().enumerate() {
        let duration_type = field(rec, 1).unwrap_or(5.0) as u8;
        if duration_type == 6 {
            // repeat_until_steps_cmplt : on regroupe les nœuds depuis l'étape `from`.
            let from = field(rec, 2).unwrap_or(0.0) as usize;
            let times = field(rec, 4).unwrap_or(1.0).max(1.0) as u32;
            let split = items.iter().position(|(start, _)| *start >= from).unwrap_or(items.len());
            let children: Vec<Node> = items.drain(split..).map(|(_, n)| n).collect();
            if !children.is_empty() {
                items.push((from.min(i), Node::Repeat(Repeat { times, children })));
            }
            continue;
        }
        if (7..=14).contains(&duration_type) {
            // Autres répétitions (jusqu'à un temps, une distance…) : non gérées.
            lossy = true;
            continue;
        }
        let (mut step, approx) = decode_step(rec, duration_type);
        if let Some(e) = step.exercise {
            if let Some((_, title)) = titles.iter().find(|(known, title)| *known == e && !title.is_empty()) {
                step.name = title.clone();
            }
            // Le nom du catalogue est implicite.
            if e.known_label() == Some(step.name.as_str()) {
                step.name.clear();
            }
        }
        lossy |= approx;
        items.push((i, Node::Step(step)));
    }
    let workout = Workout { id: 0, name, sport: sport.unwrap_or_default(), nodes: items.into_iter().map(|(_, n)| n).collect(), watch_file: None };
    Ok(Decoded { workout, supported: sport.is_some(), lossy })
}

/// Exercice décrit par les champs « catégorie » et « nom », s'il est renseigné.
fn exercise(rec: &FitDataRecord, category: u8, id: u8) -> Option<Exercise> {
    Some(Exercise { category: field(rec, category)? as u16, id: field(rec, id)? as u16 })
}

fn decode_step(rec: &FitDataRecord, duration_type: u8) -> (Step, bool) {
    let mut lossy = false;
    let duration = match (duration_type, field(rec, 2)) {
        (0, Some(s)) => Duration::Time { seconds: s.round() as u32 },
        (1, Some(m)) => Duration::Distance { meters: m.round() as u32 },
        (5, _) => Duration::LapButton,
        (29, Some(n)) => Duration::Reps { count: n as u32 },
        _ => {
            lossy = true;
            Duration::LapButton
        }
    };
    let (zone, low, high) = (field(rec, 4).unwrap_or(0.0), field(rec, 5), field(rec, 6));
    let target = match field(rec, 3).map(|t| t as u8) {
        None | Some(2) => Target::Open,
        // Vitesse en m/s → allure en s/km.
        Some(0) if zone == 0.0 => match (low, high) {
            (Some(l), Some(h)) if l > 0.0 && h > 0.0 => Target::Pace {
                fast: (1000.0 / h.max(l)).round() as u32,
                slow: (1000.0 / h.min(l)).round() as u32,
            },
            _ => {
                lossy = true;
                Target::Open
            }
        },
        Some(1) if (1.0..=5.0).contains(&zone) => Target::HrZone { zone: zone as u8 },
        // FC personnalisée : bpm + 100 (0-100 = % de FC max, non géré).
        Some(1) => match (low, high) {
            (Some(l), Some(h)) if l > 100.0 && h > 100.0 => {
                Target::HrRange { low: (l.min(h) - 100.0) as u16, high: (l.max(h) - 100.0) as u16 }
            }
            _ => {
                lossy = true;
                Target::Open
            }
        },
        _ => {
            lossy = true;
            Target::Open
        }
    };
    let intensity = match field(rec, 7).map(|v| v as u8) {
        Some(1) => Intensity::Rest,
        Some(2) => Intensity::Warmup,
        Some(3) => Intensity::Cooldown,
        Some(4) => Intensity::Recovery,
        _ => Intensity::Active,
    };
    let mut step = Step::new(intensity, duration, target);
    step.name = text(rec, 0);
    step.exercise = exercise(rec, 10, 11);
    // La charge (haltères…) n'est pas gérée.
    lossy |= field(rec, 12).is_some_and(|kg| kg > 0.0);
    (step, lossy)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::fit::encode_workout;
    use std::time::SystemTime;

    fn roundtrip(w: &Workout) -> Decoded {
        decode(&encode_workout(w, SystemTime::now())).expect("décodage")
    }

    #[test]
    fn example_roundtrip() {
        let w = Workout::example();
        let d = roundtrip(&w);
        assert!(d.supported);
        assert!(!d.lossy);
        assert_eq!(d.workout, w);
    }

    #[test]
    fn strength_roundtrip() {
        let mut w = Workout::new_strength("Renfo");
        for (e, ..) in crate::exercise::CATALOG {
            w.nodes.push(Node::Step(Step::strength(*e, Duration::Time { seconds: 20 })));
            w.nodes.push(Node::Step(Step::rest(15)));
        }
        // Exercice hors catalogue : son nom est conservé.
        let mut other = Step::strength(Exercise { category: 5, id: 49 }, Duration::LapButton);
        other.name = "Bicyclette".into();
        w.nodes.push(Node::Step(other));
        let d = roundtrip(&w);
        assert!(d.supported);
        assert!(!d.lossy);
        assert_eq!(d.workout, w);
    }

    #[test]
    fn trail_strength_roundtrip() {
        let w = Workout::trail_strength();
        let d = roundtrip(&w);
        assert!(!d.lossy);
        assert_eq!(d.workout, w);
    }

    #[test]
    fn nested_and_all_targets() {
        let step = |i, d, t| Node::Step(Step::new(i, d, t));
        let mut named = Step::new(Intensity::Rest, Duration::LapButton, Target::HrRange { low: 140, high: 155 });
        named.name = "souffle".into();
        let w = Workout {
            id: 0,
            name: "Mix".into(),
            sport: Sport::Running,
            nodes: vec![
                step(Intensity::Warmup, Duration::Distance { meters: 2000 }, Target::HrZone { zone: 2 }),
                Node::Repeat(Repeat {
                    times: 3,
                    children: vec![
                        Node::Repeat(Repeat {
                            times: 2,
                            children: vec![
                                step(Intensity::Active, Duration::Time { seconds: 30 }, Target::Pace { fast: 200, slow: 210 }),
                                Node::Step(named),
                            ],
                        }),
                        step(Intensity::Recovery, Duration::Time { seconds: 120 }, Target::Open),
                    ],
                }),
                step(Intensity::Cooldown, Duration::LapButton, Target::Open),
            ],
            watch_file: None,
        };
        let d = roundtrip(&w);
        assert!(!d.lossy);
        assert_eq!(d.workout, w);
    }

    #[test]
    fn speed_becomes_pace() {
        let w = Workout {
            id: 0,
            name: "v".into(),
            sport: Sport::Running,
            nodes: vec![Node::Step(Step::new(Intensity::Active, Duration::Time { seconds: 60 }, Target::Speed { min: 12.0, max: 15.0 }))],
            watch_file: None,
        };
        let Node::Step(s) = &roundtrip(&w).workout.nodes[0] else { panic!() };
        // 15 km/h = 4:00/km, 12 km/h = 5:00/km
        assert_eq!(s.target, Target::Pace { fast: 240, slow: 300 });
    }
}
