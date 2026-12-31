//! Modèle d'un entraînement (course à pied ou musculation), indépendant du format FIT.

use crate::exercise::Exercise;
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum Sport {
    /// Par défaut : les bibliothèques antérieures à la musculation ne précisent pas le sport.
    #[default]
    Running,
    Strength,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Intensity {
    Warmup,
    Active,
    Recovery,
    Rest,
    Cooldown,
}

impl Intensity {
    pub const ALL: [Intensity; 5] = [
        Intensity::Warmup,
        Intensity::Active,
        Intensity::Recovery,
        Intensity::Rest,
        Intensity::Cooldown,
    ];

    pub fn label(self, sport: Sport) -> &'static str {
        match self {
            Intensity::Warmup => "Échauffement",
            Intensity::Active if sport == Sport::Strength => "Exercice",
            Intensity::Active => "Course",
            Intensity::Recovery => "Récupération",
            Intensity::Rest => "Repos",
            Intensity::Cooldown => "Retour au calme",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Duration {
    /// Durée en secondes.
    Time { seconds: u32 },
    /// Distance en mètres.
    Distance { meters: u32 },
    /// Jusqu'à l'appui sur le bouton Lap.
    LapButton,
    /// Nombre de répétitions (musculation).
    Reps { count: u32 },
}

impl Duration {
    pub fn label(&self) -> &'static str {
        match self {
            Duration::Time { .. } => "Temps",
            Duration::Distance { .. } => "Distance",
            Duration::LapButton => "Bouton Lap",
            Duration::Reps { .. } => "Répétitions",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub enum Target {
    Open,
    /// Allure en secondes par km (`fast` < `slow`).
    Pace { fast: u32, slow: u32 },
    /// Vitesse en km/h.
    Speed { min: f32, max: f32 },
    /// Zone cardio 1 à 5.
    HrZone { zone: u8 },
    /// Plage de fréquence cardiaque en bpm.
    HrRange { low: u16, high: u16 },
}

impl Target {
    pub fn label(&self) -> &'static str {
        match self {
            Target::Open => "Libre",
            Target::Pace { .. } => "Allure",
            Target::Speed { .. } => "Vitesse",
            Target::HrZone { .. } => "Zone cardio",
            Target::HrRange { .. } => "Plage cardio",
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Step {
    pub name: String,
    pub intensity: Intensity,
    pub duration: Duration,
    pub target: Target,
    /// Exercice de musculation, le cas échéant.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub exercise: Option<Exercise>,
}

impl Step {
    pub fn new(intensity: Intensity, duration: Duration, target: Target) -> Self {
        Self { name: String::new(), intensity, duration, target, exercise: None }
    }

    pub fn strength(exercise: Exercise, duration: Duration) -> Self {
        Self { exercise: Some(exercise), ..Self::new(Intensity::Active, duration, Target::Open) }
    }

    pub fn rest(seconds: u32) -> Self {
        Self::new(Intensity::Rest, Duration::Time { seconds }, Target::Open)
    }

    /// Nom affiché par la montre : le nom propre à l'étape, sinon celui de l'exercice.
    pub fn title(&self) -> String {
        match self.exercise {
            Some(e) if self.name.trim().is_empty() => e.label(),
            _ => self.name.trim().to_string(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repeat {
    pub times: u32,
    pub children: Vec<Node>,
}

impl Repeat {
    /// Trois séries d'un exercice, avec du repos entre chaque.
    pub fn strength_sets() -> Self {
        Self {
            times: 3,
            children: vec![
                Node::Step(Step::strength(Exercise::SQUAT, Duration::Reps { count: 12 })),
                Node::Step(Step::rest(60)),
            ],
        }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Step(Step),
    Repeat(Repeat),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workout {
    /// Reconnaît la séance d'un tracé même si elle change de nom. 0 hors de la bibliothèque.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub id: u64,
    pub name: String,
    #[serde(default)]
    pub sport: Sport,
    pub nodes: Vec<Node>,
    /// Fichier de la montre dont provient cet entraînement : il sera remplacé à l'export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_file: Option<std::path::PathBuf>,
}

fn is_zero(id: &u64) -> bool {
    *id == 0
}

/// Totaux estimés d'un entraînement.
#[derive(Default, Debug, PartialEq)]
pub struct Summary {
    pub seconds: f64,
    pub meters: f64,
    /// Répétitions de musculation.
    pub reps: u32,
    /// Vrai si certaines étapes n'ont pas pu être estimées (bouton Lap, distance sans allure…).
    pub incomplete: bool,
}

impl Workout {
    pub fn new(name: impl Into<String>) -> Self {
        Self { id: 0, name: name.into(), sport: Sport::Running, nodes: Vec::new(), watch_file: None }
    }

    /// Nouvelle séance de musculation, avec une première série à adapter.
    pub fn new_strength(name: impl Into<String>) -> Self {
        Self { sport: Sport::Strength, nodes: vec![Node::Repeat(Repeat::strength_sets())], ..Self::new(name) }
    }

    /// Séance type d'une préparation trail : deux tours de 5 min de jog puis huit
    /// exercices, chacun 30 s d'effort et 30 s de repos.
    pub fn trail_strength() -> Self {
        let mut children = vec![Node::Step(Step::strength(Exercise::JOG, Duration::Time { seconds: 5 * 60 }))];
        for exercise in Exercise::TRAIL_CIRCUIT {
            children.push(Node::Step(Step::strength(exercise, Duration::Time { seconds: 30 })));
            children.push(Node::Step(Step::rest(30)));
        }
        Self {
            sport: Sport::Strength,
            nodes: vec![Node::Repeat(Repeat { times: 2, children })],
            ..Self::new("Renforcement")
        }
    }

    pub fn example() -> Self {
        Self {
            id: 0,
            name: "Fractionné 10x400".into(),
            sport: Sport::Running,
            nodes: vec![
                Node::Step(Step::new(
                    Intensity::Warmup,
                    Duration::Time { seconds: 15 * 60 },
                    Target::HrZone { zone: 2 },
                )),
                Node::Repeat(Repeat {
                    times: 10,
                    children: vec![
                        Node::Step(Step::new(
                            Intensity::Active,
                            Duration::Distance { meters: 400 },
                            Target::Pace { fast: 3 * 60 + 50, slow: 4 * 60 },
                        )),
                        Node::Step(Step::new(
                            Intensity::Recovery,
                            Duration::Time { seconds: 90 },
                            Target::Open,
                        )),
                    ],
                }),
                Node::Step(Step::new(
                    Intensity::Cooldown,
                    Duration::Time { seconds: 10 * 60 },
                    Target::HrZone { zone: 1 },
                )),
            ],
            watch_file: None,
        }
    }

    pub fn summary(&self) -> Summary {
        let mut s = Summary::default();
        summarize(&self.nodes, 1, self.sport, &mut s);
        s
    }
}

/// Durée supposée d'une répétition de musculation, pour l'estimation du total.
const SECONDS_PER_REP: f64 = 3.0;

/// Vitesse moyenne (m/s) visée par une cible, si elle est connue.
pub fn target_speed(target: &Target) -> Option<f64> {
    match *target {
        Target::Pace { fast, slow } if fast + slow > 0 => Some(2000.0 / (fast + slow) as f64),
        Target::Speed { min, max } if min + max > 0.0 => Some((min + max) as f64 / 2.0 / 3.6),
        _ => None,
    }
}

fn summarize(nodes: &[Node], times: u32, sport: Sport, s: &mut Summary) {
    let factor = times as f64;
    for node in nodes {
        match node {
            Node::Step(step) => {
                let speed = target_speed(&step.target);
                match step.duration {
                    Duration::Time { seconds } => {
                        s.seconds += factor * seconds as f64;
                        match speed {
                            Some(v) => s.meters += factor * seconds as f64 * v,
                            None => s.incomplete |= sport == Sport::Running,
                        }
                    }
                    Duration::Distance { meters } => {
                        s.meters += factor * meters as f64;
                        match speed {
                            Some(v) => s.seconds += factor * meters as f64 / v,
                            None => s.incomplete = true,
                        }
                    }
                    Duration::LapButton => s.incomplete = true,
                    Duration::Reps { count } => {
                        s.reps = s.reps.saturating_add(times.saturating_mul(count));
                        s.seconds += factor * count as f64 * SECONDS_PER_REP;
                    }
                }
            }
            Node::Repeat(r) => summarize(&r.children, times.saturating_mul(r.times), sport, s),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn old_library_is_running() {
        let json = r#"{"name":"Footing","nodes":[{"Step":{"name":"","intensity":"Active","duration":"LapButton","target":"Open"}}]}"#;
        let w: Workout = serde_json::from_str(json).unwrap();
        assert_eq!(w.sport, Sport::Running);
        assert_eq!(w.nodes.len(), 1);
    }

    #[test]
    fn trail_strength_lasts_26_minutes() {
        let s = Workout::trail_strength().summary();
        assert_eq!(s, Summary { seconds: 26.0 * 60.0, meters: 0.0, reps: 0, incomplete: false });
    }

    #[test]
    fn strength_summary() {
        // 3 × (12 squats + 60 s de repos)
        let s = Workout::new_strength("Muscu").summary();
        assert_eq!(s, Summary { seconds: 3.0 * (36.0 + 60.0), meters: 0.0, reps: 36, incomplete: false });
    }
}
