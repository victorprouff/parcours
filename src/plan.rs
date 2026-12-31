//! Une séance posée sur un tracé : où commence et où finit chaque étape, d'après les allures.

use crate::model::{Duration, Intensity, Node, Sport, Step, Target, Workout, target_speed};
use crate::route::{Track, climb};

/// Allures habituelles sur le plat dans les zones cardio 1 à 5, en secondes par kilomètre.
pub type Paces = [u32; 5];

pub fn default_paces() -> Paces {
    [435, 390, 345, 310, 280]
}

/// Au-delà, les étapes d'une séance (répétitions dépliées) sont ignorées.
const MAX_PARTS: usize = 300;
/// Reste de tracé, en mètres, trop court pour être distingué de la dernière étape.
const NEGLIGIBLE: f64 = 100.0;
/// Mètres de plat que vaut un mètre de montée, comme dans `route::estimated_time`.
const FLAT_PER_CLIMB: f64 = 10.0;

/// Étape d'une séance, répétitions dépliées.
#[derive(Clone, PartialEq, Debug)]
pub struct Part {
    /// Ce qui est demandé : « Z2 », « 5:30/km »…
    pub title: String,
    /// Zone d'effort, de 1 à 5 : celle demandée, sinon la plus vraisemblable.
    pub zone: u8,
    /// Allure sur le plat, en secondes par kilomètre.
    pace: f64,
    duration: Duration,
}

impl Part {
    fn new(step: &Step, paces: &Paces) -> Self {
        let of_zone = |zone: u8| (zone, paces[zone as usize - 1] as f64);
        let (zone, pace) = match (step.target, target_speed(&step.target)) {
            (Target::HrZone { zone }, _) => of_zone(zone.clamp(1, 5)),
            (_, Some(speed)) => {
                let pace = 1000.0 / speed;
                let far = |zone: &u8| (paces[*zone as usize - 1] as f64 - pace).abs();
                ((1..=5).min_by(|a, b| far(a).total_cmp(&far(b))).unwrap_or(2), pace)
            }
            // Pas d'indication de vitesse : footing, ou plus lent hors des étapes de course.
            _ if step.intensity == Intensity::Active => of_zone(2),
            _ => of_zone(1),
        };
        let clock = |s: u32| format!("{}:{:02}", s / 60, s % 60);
        let title = match step.target {
            _ if !step.name.trim().is_empty() => step.name.trim().to_string(),
            Target::HrZone { zone } => format!("Z{zone}"),
            Target::Pace { fast, slow } => format!("{}/km", clock((fast + slow) / 2)),
            Target::Speed { min, max } => format!("{:.1} km/h", (min + max) / 2.0),
            Target::HrRange { low, high } => format!("{low}-{high} bpm"),
            Target::Open => step.intensity.label(Sport::Running).to_string(),
        };
        Self { title, zone, pace, duration: step.duration }
    }

    /// « Z2 · 20 min »
    pub fn label(&self) -> String {
        let size = match self.duration {
            Duration::Time { seconds } if seconds >= 3600 => format!("{}h{:02}", seconds / 3600, seconds % 3600 / 60),
            Duration::Time { seconds } if seconds % 60 == 0 => format!("{} min", seconds / 60),
            Duration::Time { seconds } if seconds < 60 => format!("{seconds} s"),
            Duration::Time { seconds } => format!("{} min {:02}", seconds / 60, seconds % 60),
            Duration::Distance { meters } if meters >= 1000 => format!("{} km", meters as f64 / 1000.0),
            Duration::Distance { meters } => format!("{meters} m"),
            Duration::LapButton | Duration::Reps { .. } => "bouton Lap".into(),
        };
        format!("{} · {size}", self.title)
    }
}

/// Étapes de la séance dans l'ordre où elles seront courues.
pub fn parts(workout: &Workout, paces: &Paces) -> Vec<Part> {
    fn unroll(nodes: &[Node], paces: &Paces, out: &mut Vec<Part>) {
        for node in nodes {
            match node {
                _ if out.len() >= MAX_PARTS => return,
                Node::Step(step) => out.push(Part::new(step, paces)),
                Node::Repeat(r) if r.children.is_empty() => {}
                Node::Repeat(r) => (0..r.times.min(MAX_PARTS as u32)).for_each(|_| unroll(&r.children, paces, out)),
            }
        }
    }
    let mut out = Vec::new();
    unroll(&workout.nodes, paces, &mut out);
    out
}

/// Vrai si la longueur d'au moins une étape est inconnue.
pub fn has_open_parts(parts: &[Part]) -> bool {
    parts.iter().any(|p| matches!(p.duration, Duration::LapButton | Duration::Reps { .. }))
}

/// Taille du tracé qui convient à une séance.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Needs {
    pub seconds: f64,
    pub meters: f64,
    /// Vrai si la séance est surtout définie par des distances.
    pub by_distance: bool,
    /// Allure moyenne sur le plat.
    pub pace: f64,
}

/// `None` si aucune étape n'a de longueur connue.
pub fn needs(parts: &[Part]) -> Option<Needs> {
    let (mut seconds, mut meters, mut measured) = (0.0, 0.0, 0.0);
    for part in parts {
        let (s, m) = match part.duration {
            Duration::Time { seconds } => (seconds as f64, seconds as f64 / part.pace * 1000.0),
            Duration::Distance { meters } => {
                measured += meters as f64;
                (meters as f64 * part.pace / 1000.0, meters as f64)
            }
            _ => continue,
        };
        seconds += s;
        meters += m;
    }
    (meters > 0.0).then(|| Needs { seconds, meters, by_distance: measured > meters / 2.0, pace: seconds / meters * 1000.0 })
}

/// Partie du tracé courue pendant une étape.
#[derive(Clone, PartialEq, Debug)]
pub struct Section {
    /// Index de l'étape, ou `None` après la fin de la séance.
    pub part: Option<usize>,
    /// Distances depuis le départ, en mètres.
    pub from: f64,
    pub to: f64,
    /// Dénivelé positif, si les altitudes sont connues.
    pub up: Option<f64>,
}

#[derive(Default)]
pub struct Layout {
    pub parts: Vec<Part>,
    pub sections: Vec<Section>,
    /// Durée estimée de tout le tracé, en secondes.
    pub seconds: f64,
    /// Ce qui reste de la séance une fois le tracé fini, en secondes.
    pub missing: f64,
}

impl Layout {
    /// Pose les étapes le long du tracé. `pace` : allure sur le plat après la séance.
    pub fn new(parts: Vec<Part>, track: &Track, pace: u32) -> Self {
        let mut layout = Self { parts, ..Self::default() };
        let dist: Vec<f64> = track.points.iter().map(|p| p.dist).collect();
        let elevations = track.elevations();
        let length = track.length();
        if length < 1.0 {
            return layout;
        }
        // Distance sur le plat qui demanderait le même effort, depuis le départ.
        let mut effort = dist.clone();
        if let Some(elevations) = &elevations {
            let rises: Vec<f64> = elevations.windows(2).map(|w| (w[1] - w[0]).max(0.0)).collect();
            // Les petites ondulations ne comptent pas dans le D+ : on garde le même total.
            let scale = climb(elevations).up / rises.iter().sum::<f64>().max(1e-6);
            let mut up = 0.0;
            for (e, rise) in effort[1..].iter_mut().zip(rises) {
                up += rise * scale;
                *e += up * FLAT_PER_CLIMB;
            }
        }
        let total = *effort.last().unwrap_or(&0.0);

        let mut at = 0.0;
        let mut add = |part: Option<usize>, from: f64, to: f64| {
            if to - from < 0.5 {
                return;
            }
            let up = elevations.as_ref().map(|e| {
                let (a, b) = (dist.partition_point(|d| *d < from), dist.partition_point(|d| *d <= to));
                climb(&e[a..b.max(a)]).up
            });
            layout.sections.push(Section { part, from, to, up });
        };
        for (i, part) in layout.parts.iter().enumerate() {
            let start = interpolate(&dist, &effort, at);
            let end = match part.duration {
                Duration::Time { seconds } => start + seconds as f64 / part.pace * 1000.0,
                Duration::Distance { meters } if at + meters as f64 <= length => {
                    interpolate(&dist, &effort, at + meters as f64)
                }
                Duration::Distance { meters } => total + at + meters as f64 - length,
                // Durée inconnue : jusqu'au bout si c'est la dernière étape, sinon ignorée.
                _ if i + 1 == layout.parts.len() => total,
                _ => start,
            };
            layout.missing += (end - total).max(0.0) * part.pace / 1000.0;
            layout.seconds += (end.min(total) - start) * part.pace / 1000.0;
            let to = interpolate(&effort, &dist, end.min(total));
            add(Some(i), at, to);
            at = to;
        }
        add(None, at, length);
        // Quelques mètres de reste ne sont que l'imprécision du calcul.
        if let [.., last, rest] = layout.sections.as_mut_slice()
            && rest.part.is_none()
            && rest.to - rest.from < NEGLIGIBLE
        {
            last.to = rest.to;
            layout.sections.pop();
        }
        layout.seconds += (total - interpolate(&dist, &effort, at)) * pace as f64 / 1000.0;
        layout
    }

    /// Partie du tracé où l'on se trouve à cette distance du départ.
    pub fn at(&self, dist: f64) -> Option<&Section> {
        let i = self.sections.partition_point(|s| s.from <= dist + 0.01);
        self.sections.get(i.saturating_sub(1))
    }

    pub fn part(&self, section: &Section) -> Option<&Part> {
        self.parts.get(section.part?)
    }
}

/// Valeur en `x` de la courbe passant par les points donnés, `xs` étant croissant.
fn interpolate(xs: &[f64], ys: &[f64], x: f64) -> f64 {
    let i = xs.partition_point(|v| *v < x).min(xs.len() - 1);
    if i == 0 || xs[i] <= xs[i - 1] {
        return ys[i];
    }
    let t = ((x - xs[i - 1]) / (xs[i] - xs[i - 1])).clamp(0.0, 1.0);
    ys[i - 1] + (ys[i] - ys[i - 1]) * t
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Repeat;
    use crate::route::{Legs, Point, Pos, Route, estimated_time};

    /// Tracé vers le nord de `km` kilomètres, au relief donné selon la distance en mètres.
    fn track(km: f64, height: impl Fn(f64) -> f64) -> Track {
        let start = Pos::new(6.0, 48.0);
        let points: Vec<Point> = (0..=(km * 50.0) as usize)
            .map(|i| i as f64 * 20.0)
            .map(|d| Point { pos: start.offset(0.0, d), ele: Some(height(d) as f32) })
            .collect();
        let mut legs = Legs::new();
        Route::import("t", &points, &mut legs).track(&legs)
    }

    fn zone(zone: u8, minutes: u32) -> Node {
        Node::Step(Step::new(Intensity::Active, Duration::Time { seconds: minutes * 60 }, Target::HrZone { zone }))
    }

    fn workout(nodes: Vec<Node>) -> Workout {
        Workout { nodes, ..Workout::new("s") }
    }

    const PACES: Paces = [400, 300, 280, 260, 240];

    #[test]
    fn three_zones_on_the_flat() {
        let parts = parts(&workout(vec![zone(1, 20), zone(2, 20), zone(1, 20)]), &PACES);
        let needs = needs(&parts).unwrap();
        // 3 km + 4 km + 3 km en une heure.
        assert!((needs.meters - 10_000.0).abs() < 1.0 && needs.seconds == 3600.0 && !needs.by_distance);
        assert!((needs.pace - 360.0).abs() < 0.1);
        let l = Layout::new(parts, &track(10.0, |_| 100.0), 390);
        let ends: Vec<i32> = l.sections.iter().map(|s| (s.to / 100.0).round() as i32).collect();
        assert_eq!(ends, [30, 70, 100]);
        assert!((l.seconds - 3600.0).abs() < 10.0 && l.missing < 10.0);
        assert_eq!(l.part(l.at(5000.0).unwrap()).unwrap().label(), "Z2 · 20 min");
    }

    #[test]
    fn climbs_take_longer() {
        // 100 m de montée sur le premier kilomètre : il compte double.
        let hill = track(10.0, |d| (d / 10.0).min(100.0));
        let l = Layout::new(parts(&workout(vec![zone(2, 10)]), &PACES), &hill, 300);
        assert_eq!(l.sections.len(), 2);
        assert!((l.sections[0].to - 1000.0).abs() < 60.0, "{:?}", l.sections);
        assert!((l.sections[0].up.unwrap() - 100.0).abs() < 5.0);
        // Le reste du tracé n'appartient à aucune étape, mais compte dans la durée.
        assert_eq!(l.sections[1].part, None);
        assert!((l.seconds - estimated_time(300, 10_000.0, 100.0)).abs() < 20.0, "{}", l.seconds);
    }

    #[test]
    fn repeats_distances_and_lap() {
        let run = Step::new(Intensity::Active, Duration::Distance { meters: 400 }, Target::Pace { fast: 235, slow: 245 });
        let rest = Step::new(Intensity::Recovery, Duration::Time { seconds: 90 }, Target::Open);
        let lap = Step::new(Intensity::Cooldown, Duration::LapButton, Target::Open);
        let repeat = Repeat { times: 3, children: vec![Node::Step(run), Node::Step(rest)] };
        let parts = parts(&workout(vec![Node::Repeat(repeat), Node::Step(lap)]), &PACES);
        assert_eq!(parts.len(), 7);
        assert_eq!((parts[0].zone, parts[0].label().as_str()), (5, "4:00/km · 400 m"));
        assert_eq!(parts[1].zone, 1);
        assert!(has_open_parts(&parts) && needs(&parts).unwrap().by_distance);
        let l = Layout::new(parts, &track(5.0, |_| 0.0), 390);
        assert!((l.sections[0].to - 400.0).abs() < 1.0);
        // La dernière étape, au bouton Lap, va jusqu'à l'arrivée.
        assert_eq!(l.sections.last().unwrap().part, Some(6));
    }

    #[test]
    fn workout_longer_than_track() {
        let parts = parts(&workout(vec![zone(1, 20), zone(2, 20)]), &PACES);
        let l = Layout::new(parts, &track(5.0, |_| 0.0), 390);
        // 2 km manquent en zone 2 : 10 minutes.
        assert!((l.missing - 600.0).abs() < 10.0, "{}", l.missing);
        assert!(l.sections.last().unwrap().part == Some(1));
        // Un reste de 50 m est rattaché à la dernière étape.
        let l = Layout::new(l.parts, &track(7.05, |_| 0.0), 390);
        assert!(l.sections.len() == 2 && (l.sections[1].to - 7050.0).abs() < 60.0, "{:?}", l.sections);
        // Rien à poser sur un tracé vide.
        let empty = Route::new("vide").track(&Legs::new());
        assert!(Layout::new(l.parts, &empty, 390).sections.is_empty());
    }
}
