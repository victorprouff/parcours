//! Modèle d'un entraînement de course à pied, indépendant du format FIT.

use serde::{Deserialize, Serialize};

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

    pub fn label(self) -> &'static str {
        match self {
            Intensity::Warmup => "Échauffement",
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
}

impl Duration {
    pub fn label(&self) -> &'static str {
        match self {
            Duration::Time { .. } => "Temps",
            Duration::Distance { .. } => "Distance",
            Duration::LapButton => "Bouton Lap",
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
}

impl Step {
    pub fn new(intensity: Intensity, duration: Duration, target: Target) -> Self {
        Self { name: String::new(), intensity, duration, target }
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Repeat {
    pub times: u32,
    pub children: Vec<Node>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub enum Node {
    Step(Step),
    Repeat(Repeat),
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Workout {
    pub name: String,
    pub nodes: Vec<Node>,
    /// Fichier de la montre dont provient cet entraînement : il sera remplacé à l'export.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_file: Option<std::path::PathBuf>,
}

/// Totaux estimés d'un entraînement.
#[derive(Default, Debug, PartialEq)]
pub struct Summary {
    pub seconds: f64,
    pub meters: f64,
    /// Vrai si certaines étapes n'ont pas pu être estimées (bouton Lap, distance sans allure…).
    pub incomplete: bool,
}

impl Workout {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), nodes: Vec::new(), watch_file: None }
    }

    pub fn example() -> Self {
        Self {
            name: "Fractionné 10x400".into(),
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
        summarize(&self.nodes, 1.0, &mut s);
        s
    }
}

/// Vitesse moyenne (m/s) visée par une cible, si elle est connue.
fn target_speed(target: &Target) -> Option<f64> {
    match *target {
        Target::Pace { fast, slow } if fast + slow > 0 => Some(2000.0 / (fast + slow) as f64),
        Target::Speed { min, max } if min + max > 0.0 => Some((min + max) as f64 / 2.0 / 3.6),
        _ => None,
    }
}

fn summarize(nodes: &[Node], factor: f64, s: &mut Summary) {
    for node in nodes {
        match node {
            Node::Step(step) => {
                let speed = target_speed(&step.target);
                match step.duration {
                    Duration::Time { seconds } => {
                        s.seconds += factor * seconds as f64;
                        match speed {
                            Some(v) => s.meters += factor * seconds as f64 * v,
                            None => s.incomplete = true,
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
                }
            }
            Node::Repeat(r) => summarize(&r.children, factor * r.times as f64, s),
        }
    }
}
