//! Envoi d'un tracé sur la montre : repères (virages, sommets) et fichier FIT « course ».
//!
//! Référence : FIT SDK (messages `file_id`, `course`, `lap`, `event`, `course_point`, `record`).

use crate::fit::{self, FitWriter, SPORT_RUNNING, Value};
use crate::route::{LegKey, LegKind, Pos, Route, Track, estimated_time};
use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::time::SystemTime;

const FILE_TYPE_COURSE: u8 = 6;
const MESG_LAP: u16 = 19;
const MESG_RECORD: u16 = 20;
const MESG_EVENT: u16 = 21;
const MESG_COURSE: u16 = 31;
const MESG_COURSE_POINT: u16 = 32;
const SUB_SPORT_TRAIL: u8 = 3;
/// Parcours valide, avec temps, distance et positions.
const CAPABILITIES: u32 = 0x02 | 0x04 | 0x08 | 0x10;
const EVENT_TIMER: u8 = 0;
const EVENT_START: u8 = 0;
const EVENT_STOP_ALL: u8 = 9;

/// Au-delà, seuls les changements de direction les plus nets sont gardés.
const MAX_MARKERS: usize = 100;
/// Montée et descente minimales de part et d'autre d'un sommet, en mètres.
const SUMMIT: f64 = 50.0;
/// Deux virages plus proches (en mètres) n'en font qu'un.
const TOO_CLOSE: f64 = 15.0;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub enum TurnKind {
    Left,
    SlightLeft,
    SharpLeft,
    KeepLeft,
    Right,
    SlightRight,
    SharpRight,
    KeepRight,
    UTurn,
}

impl TurnKind {
    /// Déduit le virage de l'angle, en degrés (positif vers la droite).
    pub fn from_angle(angle: f64) -> Self {
        let sides = match angle.abs() {
            a if a >= 150.0 => return Self::UTurn,
            a if a >= 110.0 => (Self::SharpLeft, Self::SharpRight),
            a if a >= 50.0 => (Self::Left, Self::Right),
            _ => (Self::SlightLeft, Self::SlightRight),
        };
        if angle < 0.0 { sides.0 } else { sides.1 }
    }

    /// Code FIT `course_point` et texte affiché par la montre.
    fn fit(self) -> (u8, &'static str) {
        match self {
            Self::Left => (6, "Gauche"),
            Self::Right => (7, "Droite"),
            Self::KeepLeft => (16, "Rester à gauche"),
            Self::KeepRight => (17, "Rester à droite"),
            Self::SlightLeft => (19, "Léger gauche"),
            Self::SharpLeft => (20, "Fort gauche"),
            Self::SlightRight => (21, "Léger droite"),
            Self::SharpRight => (22, "Fort droite"),
            Self::UTurn => (23, "Demi-tour"),
        }
    }
}

/// Changement de direction à un carrefour, donné par le calcul de chemins.
#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Turn {
    pub pos: Pos,
    pub kind: TurnKind,
    /// En degrés, positif vers la droite.
    pub angle: f32,
}

/// Virages de chaque tronçon passant par les chemins.
pub type Turns = HashMap<LegKey, Vec<Turn>>;

#[derive(Clone, PartialEq, Debug)]
pub struct Marker {
    /// Index du point du tracé.
    pub at: usize,
    code: u8,
    pub label: String,
    /// Pour choisir lesquels garder s'il y en a trop.
    weight: f32,
}

impl Marker {
    fn turn(at: usize, kind: TurnKind, angle: f32) -> Self {
        let (code, label) = kind.fit();
        Self { at, code, label: label.into(), weight: angle.abs() }
    }
}

/// Repères du tracé, dans l'ordre du parcours.
pub fn markers(route: &Route, track: &Track, turns: &Turns) -> Vec<Marker> {
    let points = &track.points;
    let mut list: Vec<Marker> = Vec::new();
    for (i, key) in route.leg_keys().enumerate() {
        // Le tracé peut repasser au même endroit : on cherche dans l'ordre, dans ce tronçon.
        let mut from = points.partition_point(|p| p.leg < i + 1);
        let end = points.partition_point(|p| p.leg <= i + 1);
        for turn in turns.get(&key).into_iter().flatten() {
            if let Some(at) = (from..end).find(|&j| points[j].pos == turn.pos) {
                list.push(Marker::turn(at, turn.kind, turn.angle));
                from = at;
            }
        }
    }
    // Aux points de passage, le calcul de chemins ne voit pas le changement de direction.
    for i in 2..route.waypoints.len() {
        if [i - 1, i].iter().all(|&j| matches!(route.leg(j).kind, LegKind::Imported(_))) {
            continue;
        }
        let at = points.partition_point(|p| p.leg < i);
        if let Some(angle) = angle_at(track, at)
            && angle.abs() >= 40.0
        {
            list.push(Marker::turn(at, TurnKind::from_angle(angle), angle as f32));
        }
    }
    list.sort_by_key(|m| m.at);
    list.dedup_by(|b, a| {
        let close = points[b.at].dist - points[a.at].dist < TOO_CLOSE;
        if close && b.weight > a.weight {
            std::mem::swap(a, b);
        }
        close
    });
    if let Some(elevations) = track.elevations() {
        list.extend(summits(&elevations).into_iter().map(|at| Marker {
            at,
            code: 1,
            label: format!("Sommet {:.0}m", elevations[at]),
            weight: f32::MAX,
        }));
    }
    list.sort_by(|a, b| b.weight.total_cmp(&a.weight));
    list.truncate(MAX_MARKERS);
    list.sort_by_key(|m| m.at);
    list
}

/// Changement de cap au point `at`, mesuré sur 25 m avant et après.
fn angle_at(track: &Track, at: usize) -> Option<f64> {
    let points = &track.points;
    let here = points.get(at)?;
    let before = points[..at].iter().rev().find(|p| here.dist - p.dist >= 25.0)?;
    let after = points[at..].iter().find(|p| p.dist - here.dist >= 25.0)?;
    let turn = here.pos.bearing(after.pos) - before.pos.bearing(here.pos);
    Some((turn + 540.0).rem_euclid(360.0) - 180.0)
}

/// Points hauts séparés du reste du parcours par au moins [`SUMMIT`] mètres de montée puis de descente.
fn summits(elevations: &[f64]) -> Vec<usize> {
    let mut found = Vec::new();
    let Some(&first) = elevations.first() else { return found };
    let (mut low, mut top) = (first, 0);
    for (i, &e) in elevations.iter().enumerate() {
        if e > elevations[top] {
            top = i;
        }
        if elevations[top] - e >= SUMMIT {
            if elevations[top] - low >= SUMMIT {
                found.push(top);
            }
            (low, top) = (e, i);
        } else if e < low {
            (low, top) = (e, i);
        }
    }
    found
}

/// Temps de passage estimé à chaque point, en secondes : strictement croissant, plus lent en montée.
fn timeline(track: &Track, elevations: Option<&[f64]>, pace: u32) -> Vec<u32> {
    let mut times = Vec::with_capacity(track.points.len());
    let (mut time, mut last) = (0.0, 0);
    for (i, p) in track.points.iter().enumerate() {
        if i > 0 {
            let up = elevations.map_or(0.0, |e| (e[i] - e[i - 1]).max(0.0));
            time += estimated_time(pace, p.dist - track.points[i - 1].dist, up);
            last = (time as u32).max(last + 1);
        }
        times.push(last);
    }
    times
}

fn semicircles(degrees: f64) -> Value {
    Value::I32((degrees * 2f64.powi(31) / 180.0).round().clamp(i32::MIN as f64, i32::MAX as f64) as i32)
}

fn centimeters(meters: f64) -> Value {
    Value::U32((meters * 100.0).round() as u32)
}

pub fn encode(route: &Route, track: &Track, markers: &[Marker], created: SystemTime) -> Vec<u8> {
    let mut w = FitWriter::default();
    let (Some(first), Some(last)) = (track.points.first(), track.points.last()) else { return w.finish() };
    let start = w.file_header(FILE_TYPE_COURSE, created);
    let elevations = track.elevations();
    let times = timeline(track, elevations.as_deref(), route.pace);
    let duration = times.last().copied().unwrap_or(0);

    w.message(
        MESG_COURSE,
        &[
            (4, Value::Enum(SPORT_RUNNING)),
            (7, Value::Enum(SUB_SPORT_TRAIL)),
            (6, Value::U32z(CAPABILITIES)),
            (5, Value::Str(route.name.clone(), fit::NAME_SIZE)),
        ],
    );
    let mut lap = vec![
        (253, Value::U32(start + duration)),
        (2, Value::U32(start)),
        (3, semicircles(first.pos.lat())),
        (4, semicircles(first.pos.lon())),
        (5, semicircles(last.pos.lat())),
        (6, semicircles(last.pos.lon())),
        (7, Value::U32(duration * 1000)),
        (8, Value::U32(duration * 1000)),
        (9, centimeters(track.length())),
    ];
    if let Some(e) = &elevations {
        let climb = crate::route::climb(e);
        lap.extend([(21, Value::U16(climb.up as u16)), (22, Value::U16(climb.down as u16))]);
    }
    w.message(MESG_LAP, &lap);
    let event = |time, kind| [(253, Value::U32(time)), (0, Value::Enum(EVENT_TIMER)), (1, Value::Enum(kind))];
    w.message(MESG_EVENT, &event(start, EVENT_START));
    for (i, m) in markers.iter().enumerate() {
        let p = &track.points[m.at];
        w.repeated(
            MESG_COURSE_POINT,
            &[
                (254, Value::U16(i as u16)),
                (1, Value::U32(start + times[m.at])),
                (2, semicircles(p.pos.lat())),
                (3, semicircles(p.pos.lon())),
                (4, centimeters(p.dist)),
                (5, Value::Enum(m.code)),
                (6, Value::Str(m.label.clone(), 20)),
            ],
        );
    }
    for (p, time) in track.points.iter().zip(&times) {
        let mut record = vec![
            (253, Value::U32(start + time)),
            (0, semicircles(p.pos.lat())),
            (1, semicircles(p.pos.lon())),
            (5, centimeters(p.dist)),
        ];
        if let Some(ele) = p.ele {
            // Échelle 5, décalage 500 m.
            record.push((2, Value::U16(((ele + 500.0) * 5.0).round() as u16)));
        }
        w.repeated(MESG_RECORD, &record);
    }
    w.message(MESG_EVENT, &event(start + duration, EVENT_STOP_ALL));
    w.finish()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{Legs, Point, densify};
    use fitparser::Value as V;
    use fitparser::profile::MesgNum;

    /// Un kilomètre et demi vers le nord en montant, puis à droite en descendant.
    fn sample() -> (Route, Track, Turns) {
        let mut route = Route::new("Forêt d'essai");
        let (a, b, c) = (Pos::new(7.0, 48.0), Pos::new(7.0, 48.0135), Pos::new(7.02, 48.0135));
        [a, b, c].into_iter().for_each(|p| route.push(p, LegKind::Trail));
        let point = |pos, ele| Point { pos, ele: Some(ele) };
        let fork = Pos::new(7.0, 48.005);
        let legs = Legs::from([
            (route.leg(1), densify(&[point(a, 500.0), point(fork, 560.0), point(b, 700.0)])),
            (route.leg(2), densify(&[point(b, 700.0), point(c, 550.0)])),
        ]);
        let turns = Turns::from([(route.leg(1), vec![Turn { pos: fork, kind: TurnKind::KeepLeft, angle: -20.0 }])]);
        let track = route.track(&legs);
        (route, track, turns)
    }

    #[test]
    fn finds_markers() {
        let (route, track, turns) = sample();
        let list = markers(&route, &track, &turns);
        let labels: Vec<&str> = list.iter().map(|m| m.label.as_str()).collect();
        assert_eq!(labels[0], "Rester à gauche");
        assert!(labels.contains(&"Droite"), "virage au point de passage : {labels:?}");
        assert_eq!(labels.iter().filter(|l| l.starts_with("Sommet")).count(), 1);
        assert_eq!(list.len(), 3);
    }

    #[test]
    fn angles() {
        use TurnKind::*;
        let kinds = [-90.0, 30.0, 120.0, -175.0].map(TurnKind::from_angle);
        assert_eq!(kinds, [Left, SlightRight, SharpRight, UTurn]);
    }

    #[test]
    fn summits_need_a_real_climb() {
        assert_eq!(summits(&[0.0, 100.0, 80.0, 90.0, 20.0, 100.0, 0.0]), [1, 5]);
        assert!(summits(&[100.0, 0.0, 30.0, 0.0]).is_empty(), "départ en haut puis petite bosse");
        assert!(summits(&[0.0, 200.0]).is_empty(), "arrivée au sommet");
    }

    #[test]
    fn file_roundtrip() {
        let (route, track, turns) = sample();
        let list = markers(&route, &track, &turns);
        let bytes = encode(&route, &track, &list, SystemTime::now());
        let records = fitparser::from_bytes(&bytes).unwrap();
        let of = |kind: MesgNum| records.iter().filter(move |r| r.kind() == kind).collect::<Vec<_>>();
        let field = |r: &fitparser::FitDataRecord, name: &str| {
            r.fields().iter().find(|f| f.name() == name).unwrap_or_else(|| panic!("{name} absent")).value().clone()
        };
        let number = |r: &fitparser::FitDataRecord, name: &str| crate::watch::num(&field(r, name)).unwrap();

        assert_eq!(field(of(MesgNum::FileId)[0], "type"), V::String("course".into()));
        assert_eq!(field(of(MesgNum::Course)[0], "name"), V::String("Forêt d'essai".into()));
        assert_eq!(field(of(MesgNum::Course)[0], "sub_sport"), V::String("trail".into()));
        assert!((number(of(MesgNum::Lap)[0], "total_distance") - track.length()).abs() < 0.1);
        assert_eq!(of(MesgNum::Event).len(), 2);

        let points = of(MesgNum::Record);
        assert_eq!(points.len(), track.points.len());
        let degrees = |r, name| number(r, name) * 180.0 / 2f64.powi(31);
        for (r, p) in points.iter().zip(&track.points) {
            assert!((degrees(r, "position_lat") - p.pos.lat()).abs() < 1e-6);
            assert!((degrees(r, "position_long") - p.pos.lon()).abs() < 1e-6);
        }
        let times: Vec<V> = points.iter().map(|r| field(r, "timestamp")).collect();
        let seconds = |v: &V| if let V::Timestamp(t) = v { t.timestamp() } else { panic!("{v:?}") };
        assert!(times.windows(2).all(|t| seconds(&t[0]) < seconds(&t[1])));

        let marks = of(MesgNum::CoursePoint);
        let kinds: Vec<V> = marks.iter().map(|r| field(r, "type")).collect();
        assert!(kinds.contains(&V::String("left_fork".into())) && kinds.contains(&V::String("summit".into())));
        // Chaque repère tombe exactement sur un point du tracé, au même instant.
        assert!(marks.iter().all(|r| times.contains(&field(r, "timestamp"))));
    }
}
