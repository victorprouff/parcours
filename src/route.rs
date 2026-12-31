//! Modèle de tracé : points de passage, tronçons calculés, distance et dénivelé.
//!
//! Un [`Route`] ne contient que ce que l'utilisateur décide (ses points de passage). La géométrie
//! des tronçons, longue à calculer, est rangée à part dans [`Legs`] : annuler ou rétablir une
//! action la retrouve sans redemander quoi que ce soit au réseau.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;

/// Écart visé entre deux points d'un tronçon, en mètres.
pub const STEP: f64 = 20.0;
/// Demi-largeur de la moyenne glissante appliquée aux altitudes, en mètres.
const SMOOTHING: f64 = 30.0;
/// Une montée ou une descente plus petite est prise pour du bruit, en mètres.
const THRESHOLD: f64 = 5.0;
/// Longueur visée des tronçons d'un tracé importé, en mètres.
const IMPORT_LEG: f64 = 1000.0;

/// Longueur d'un degré de latitude.
const METERS_PER_DEGREE: f64 = 111_195.0;

/// Position en millionièmes de degré (environ 10 cm), donc comparable exactement.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct Pos {
    lon: i32,
    lat: i32,
}

impl Pos {
    pub fn new(lon: f64, lat: f64) -> Self {
        Self { lon: (lon * 1e6).round() as i32, lat: (lat * 1e6).round() as i32 }
    }

    pub fn lon(self) -> f64 {
        self.lon as f64 / 1e6
    }

    pub fn lat(self) -> f64 {
        self.lat as f64 / 1e6
    }

    /// Position à `east` et `north` mètres d'ici. Valable à l'échelle d'une sortie.
    pub fn offset(self, east: f64, north: f64) -> Pos {
        let lat = self.lat() + north / METERS_PER_DEGREE;
        Pos::new(self.lon() + east / (METERS_PER_DEGREE * self.lat().to_radians().cos()), lat)
    }

    /// Inverse de `offset` : mètres vers l'est et vers le nord jusqu'à `other`.
    pub fn offset_to(self, other: Pos) -> (f64, f64) {
        let east = (other.lon() - self.lon()) * METERS_PER_DEGREE * self.lat().to_radians().cos();
        (east, (other.lat() - self.lat()) * METERS_PER_DEGREE)
    }

    /// Cap vers `other`, en degrés depuis le nord, dans le sens horaire. Valable à courte distance.
    pub fn bearing(self, other: Pos) -> f64 {
        let east = (other.lon() - self.lon()) * self.lat().to_radians().cos();
        east.atan2(other.lat() - self.lat()).to_degrees()
    }

    /// Distance en mètres (haversine).
    pub fn distance(self, other: Pos) -> f64 {
        let (a, b) = (self.lat().to_radians(), other.lat().to_radians());
        let (dlat, dlon) = (b - a, (other.lon() - self.lon()).to_radians());
        let h = (dlat / 2.0).sin().powi(2) + a.cos() * b.cos() * (dlon / 2.0).sin().powi(2);
        2.0 * 6_371_000.0 * h.sqrt().min(1.0).asin()
    }
}

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Point {
    pub pos: Pos,
    /// Altitude en mètres, si elle est connue.
    pub ele: Option<f32>,
}

/// Façon de rejoindre un point de passage depuis le précédent.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum LegKind {
    /// Par les chemins.
    Trail,
    Straight,
    /// Géométrie venue d'un fichier GPX ; le numéro distingue les tronçons.
    Imported(u32),
}

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub struct LegKey {
    pub from: Pos,
    pub to: Pos,
    pub kind: LegKind,
}

/// Géométrie des tronçons déjà calculés.
pub type Legs = HashMap<LegKey, Vec<Point>>;

#[derive(Clone, Copy, PartialEq, Debug, Serialize, Deserialize)]
pub struct Waypoint {
    pub pos: Pos,
    /// Tronçon qui arrive à ce point (sans effet pour le premier).
    pub leg: LegKind,
}

#[derive(Clone, PartialEq, Debug, Serialize, Deserialize)]
pub struct Route {
    pub name: String,
    pub waypoints: Vec<Waypoint>,
    /// Allure sur le plat, en secondes par kilomètre.
    pub pace: u32,
    /// Séance à courir sur ce tracé (`Workout::id`).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub workout: Option<u64>,
    /// Fichier de la montre dont provient ce tracé : il sera remplacé à l'envoi.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub watch_file: Option<std::path::PathBuf>,
}

impl Route {
    pub fn new(name: impl Into<String>) -> Self {
        Self { name: name.into(), waypoints: Vec::new(), pace: 390, workout: None, watch_file: None }
    }

    /// Crée un tracé à partir des points d'un fichier, découpés en tronçons d'environ 1 km :
    /// déplacer un point ne recalcule alors que ses environs.
    pub fn import(name: impl Into<String>, points: &[Point], legs: &mut Legs) -> Self {
        let mut route = Self::new(name);
        let Some(first) = points.first() else { return route };
        let used = legs.keys().filter_map(|k| match k.kind {
            LegKind::Imported(id) => Some(id),
            _ => None,
        });
        let mut id = used.max().map_or(0, |id| id + 1);
        route.waypoints.push(Waypoint { pos: first.pos, leg: LegKind::Trail });
        let (mut start, mut length) = (0, 0.0);
        for i in 1..points.len() {
            length += points[i - 1].pos.distance(points[i].pos);
            if length >= IMPORT_LEG || i == points.len() - 1 {
                let kind = LegKind::Imported(id);
                let key = LegKey { from: points[start].pos, to: points[i].pos, kind };
                legs.insert(key, points[start..=i].to_vec());
                route.waypoints.push(Waypoint { pos: key.to, leg: kind });
                (start, length, id) = (i, 0.0, id + 1);
            }
        }
        route
    }

    /// Tronçon qui arrive au point de passage `i` (à partir de 1).
    pub fn leg(&self, i: usize) -> LegKey {
        let to = self.waypoints[i];
        LegKey { from: self.waypoints[i - 1].pos, to: to.pos, kind: to.leg }
    }

    pub fn leg_keys(&self) -> impl Iterator<Item = LegKey> + '_ {
        (1..self.waypoints.len()).map(|i| self.leg(i))
    }

    /// Ajoute un point de passage à la fin, sauf s'il y est déjà.
    pub fn push(&mut self, pos: Pos, leg: LegKind) {
        if self.waypoints.last().is_none_or(|w| w.pos != pos) {
            self.waypoints.push(Waypoint { pos, leg });
        }
    }

    /// La géométrie importée autour du point `i` n'est plus valable : on repasse par les chemins.
    fn detach_import(&mut self, i: usize) {
        for w in self.waypoints.iter_mut().skip(i).take(2) {
            if matches!(w.leg, LegKind::Imported(_)) {
                w.leg = LegKind::Trail;
            }
        }
    }

    /// Insère un point de passage dans le tronçon qui arrive au point `i`.
    pub fn insert(&mut self, i: usize, pos: Pos) {
        let leg = self.waypoints[i].leg;
        self.waypoints.insert(i, Waypoint { pos, leg });
        self.detach_import(i);
    }

    pub fn move_to(&mut self, i: usize, pos: Pos) {
        if self.waypoints[i].pos != pos {
            self.waypoints[i].pos = pos;
            self.detach_import(i);
        }
    }

    pub fn remove(&mut self, i: usize) {
        self.waypoints.remove(i);
        if let Some(next) = self.waypoints.get_mut(i)
            && matches!(next.leg, LegKind::Imported(_))
        {
            next.leg = LegKind::Trail;
        }
        // Deux points identiques qui se retrouvent côte à côte n'en font plus qu'un.
        self.waypoints.dedup_by_key(|w| w.pos);
    }

    /// Points de passage au même endroit que `i` (départ et arrivée d'une boucle, par exemple).
    pub fn same_place(&self, i: usize) -> Vec<usize> {
        let pos = self.waypoints[i].pos;
        (0..self.waypoints.len()).filter(|&j| self.waypoints[j].pos == pos).collect()
    }

    pub fn is_loop(&self) -> bool {
        self.waypoints.len() > 2 && self.waypoints.first().map(|w| w.pos) == self.waypoints.last().map(|w| w.pos)
    }

    pub fn track(&self, legs: &Legs) -> Track {
        let mut track = Track { points: Vec::new(), complete: self.waypoints.len() > 1 };
        for (i, key) in self.leg_keys().enumerate() {
            match legs.get(&key) {
                Some(points) => points.iter().for_each(|&p| track.push(p, i + 1, true)),
                None => {
                    track.complete &= key.from == key.to;
                    for pos in [key.from, key.to] {
                        track.push(Point { pos, ele: None }, i + 1, false);
                    }
                }
            }
        }
        track
    }
}

#[derive(Clone, Copy, Debug)]
pub struct TrackPoint {
    pub pos: Pos,
    pub ele: Option<f32>,
    /// Distance depuis le départ, en mètres.
    pub dist: f64,
    /// Point de passage auquel mène le tronçon.
    pub leg: usize,
    /// Faux tant que le tronçon n'est pas calculé.
    pub known: bool,
}

/// Tracé complet, tronçons mis bout à bout.
pub struct Track {
    pub points: Vec<TrackPoint>,
    /// Vrai si tous les tronçons sont calculés.
    pub complete: bool,
}

pub struct Climb {
    pub up: f64,
    pub down: f64,
}

impl Track {
    fn push(&mut self, p: Point, leg: usize, known: bool) {
        let dist = match self.points.last() {
            Some(last) if last.pos == p.pos && last.leg == leg => return,
            Some(last) => last.dist + last.pos.distance(p.pos),
            None => 0.0,
        };
        self.points.push(TrackPoint { pos: p.pos, ele: p.ele, dist, leg, known });
    }

    pub fn length(&self) -> f64 {
        self.points.last().map_or(0.0, |p| p.dist)
    }

    /// Altitudes lissées, une par point. `None` s'il en manque.
    pub fn elevations(&self) -> Option<Vec<f64>> {
        if self.points.len() < 2 {
            return None;
        }
        let raw: Vec<f64> = self.points.iter().map(|p| p.ele.map(f64::from)).collect::<Option<_>>()?;
        let (mut start, mut end, mut sum) = (0, 0, 0.0);
        let smooth = self.points.iter().map(|p| {
            while end < raw.len() && self.points[end].dist <= p.dist + SMOOTHING {
                sum += raw[end];
                end += 1;
            }
            while self.points[start].dist < p.dist - SMOOTHING {
                sum -= raw[start];
                start += 1;
            }
            sum / (end - start) as f64
        });
        Some(smooth.collect())
    }

    /// Point du tracé à une distance donnée du départ.
    pub fn at(&self, dist: f64) -> Option<usize> {
        let i = self.points.partition_point(|p| p.dist < dist);
        (!self.points.is_empty()).then(|| i.min(self.points.len() - 1))
    }

    /// Pente en % autour du point `i`, mesurée sur une centaine de mètres.
    pub fn slope(&self, elevations: &[f64], i: usize) -> f64 {
        let a = self.points.partition_point(|p| p.dist < self.points[i].dist - 50.0);
        let b = self.points.partition_point(|p| p.dist <= self.points[i].dist + 50.0) - 1;
        let run = self.points[b].dist - self.points[a].dist;
        if run < 1.0 { 0.0 } else { (elevations[b] - elevations[a]) / run * 100.0 }
    }
}

/// Dénivelés cumulés, en ignorant les oscillations plus petites que [`THRESHOLD`].
pub fn climb(elevations: &[f64]) -> Climb {
    let mut total = Climb { up: 0.0, down: 0.0 };
    let Some(&first) = elevations.first() else { return total };
    // Dernier extremum retenu, puis extremum en cours et son sens (0 : pas encore connu).
    let (mut base, mut peak, mut dir) = (first, first, 0.0);
    for &e in elevations {
        if dir == 0.0 {
            if (e - base).abs() >= THRESHOLD {
                (peak, dir) = (e, (e - base).signum());
            }
        } else if (e - peak) * dir > 0.0 {
            peak = e;
        } else if (peak - e) * dir >= THRESHOLD {
            total.add(peak - base);
            (base, peak, dir) = (peak, e, -dir);
        }
    }
    total.add(peak - base);
    total
}

impl Climb {
    fn add(&mut self, delta: f64) {
        if delta > 0.0 { self.up += delta } else { self.down -= delta }
    }
}

/// Durée estimée en secondes : 100 m de montée comptent comme 1 km de plat.
pub fn estimated_time(pace: u32, meters: f64, up: f64) -> f64 {
    pace as f64 * (meters / 1000.0 + up / 100.0)
}

/// Ajoute des points intermédiaires pour qu'ils soient au plus espacés d'environ [`STEP`].
pub fn densify(points: &[Point]) -> Vec<Point> {
    let mut out = Vec::new();
    for pair in points.windows(2) {
        let (a, b) = (pair[0], pair[1]);
        let n = (a.pos.distance(b.pos) / STEP).ceil().clamp(1.0, 5000.0) as usize;
        out.extend((0..n).map(|i| {
            let t = i as f64 / n as f64;
            let mix = |x: f64, y: f64| x + (y - x) * t;
            Point {
                pos: if i == 0 { a.pos } else { Pos::new(mix(a.pos.lon(), b.pos.lon()), mix(a.pos.lat(), b.pos.lat())) },
                ele: a.ele.zip(b.ele).map(|(x, y)| mix(x as f64, y as f64) as f32).or(if i == 0 { a.ele } else { None }),
            }
        }));
    }
    out.extend(points.last());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pt(lon: f64, lat: f64, ele: f32) -> Point {
        Point { pos: Pos::new(lon, lat), ele: Some(ele) }
    }

    #[test]
    fn distances() {
        // Un degré de latitude : environ 111,2 km.
        let d = Pos::new(2.0, 48.0).distance(Pos::new(2.0, 49.0));
        assert!((d - 111_195.0).abs() < 10.0, "{d}");
        assert_eq!(Pos::new(2.0, 48.0).distance(Pos::new(2.0, 48.0)), 0.0);
    }

    #[test]
    fn climb_ignores_noise() {
        let c = climb(&[100.0, 102.0, 99.0, 101.0, 100.0]);
        assert_eq!((c.up, c.down), (0.0, 0.0));
        let c = climb(&[100.0, 150.0, 148.0, 200.0, 120.0, 123.0, 110.0]);
        assert_eq!((c.up, c.down), (100.0, 90.0));
        // Montée régulière par petits pas : rien n'est perdu.
        let c = climb(&(0..=300).map(f64::from).collect::<Vec<_>>());
        assert_eq!((c.up, c.down), (300.0, 0.0));
        assert_eq!(climb(&[]).up, 0.0);
    }

    #[test]
    fn time_counts_climbing() {
        assert_eq!(estimated_time(360, 10_000.0, 500.0), 360.0 * 15.0);
    }

    #[test]
    fn densify_spacing() {
        let dense = densify(&[pt(2.0, 48.0, 100.0), pt(2.0, 48.01, 200.0)]);
        assert!(dense.windows(2).all(|p| p[0].pos.distance(p[1].pos) <= STEP + 0.2));
        assert_eq!((dense[0].pos, dense.last().unwrap().pos), (Pos::new(2.0, 48.0), Pos::new(2.0, 48.01)));
        let middle = dense[dense.len() / 2].ele.unwrap();
        assert!((middle - 150.0).abs() < 2.0, "{middle}");
    }

    #[test]
    fn track_uses_known_legs_only() {
        let mut route = Route::new("t");
        route.push(Pos::new(2.0, 48.0), LegKind::Trail);
        route.push(Pos::new(2.0, 48.01), LegKind::Trail);
        route.push(Pos::new(2.0, 48.01), LegKind::Trail);
        assert_eq!(route.waypoints.len(), 2, "pas de doublon");
        let mut legs = Legs::new();
        let track = route.track(&legs);
        assert!(!track.complete && track.elevations().is_none());
        legs.insert(route.leg(1), densify(&[pt(2.0, 48.0, 0.0), pt(2.0, 48.01, 100.0)]));
        let track = route.track(&legs);
        assert!(track.complete);
        assert!((track.length() - 1112.0).abs() < 2.0);
        let ele = track.elevations().unwrap();
        assert!((climb(&ele).up - 98.0).abs() < 3.0, "{}", climb(&ele).up);
        let slope = track.slope(&ele, ele.len() / 2);
        assert!((slope - 9.0).abs() < 0.5, "{slope}");
    }

    #[test]
    fn import_then_edit() {
        let points: Vec<Point> = (0..=300).map(|i| pt(2.0, 48.0 + i as f64 * 1e-4, i as f32)).collect();
        let mut legs = Legs::new();
        let mut route = Route::import("i", &points, &mut legs);
        assert_eq!(route.waypoints.len(), 5);
        let track = route.track(&legs);
        assert!(track.complete && (track.length() - 3335.0).abs() < 5.0);
        // Un second import ne réutilise pas les mêmes numéros.
        let other = Route::import("j", &points, &mut legs);
        assert_ne!(other.waypoints[1].leg, route.waypoints[1].leg);
        // Déplacer un point ne touche que les deux tronçons voisins.
        route.move_to(2, Pos::new(2.01, 48.02));
        let trails: Vec<bool> = route.waypoints.iter().map(|w| w.leg == LegKind::Trail).collect();
        assert_eq!(trails, [true, false, true, true, false]);
        route.remove(3);
        assert_eq!(route.waypoints[3].leg, LegKind::Trail);
    }

    #[test]
    fn loops_move_together() {
        let mut r = Route::new("b");
        for (lon, lat) in [(2.0, 48.0), (2.1, 48.0), (2.1, 48.1), (2.0, 48.0)] {
            r.push(Pos::new(lon, lat), LegKind::Straight);
        }
        assert!(r.is_loop());
        assert_eq!(r.same_place(0), [0, 3]);
        r.remove(2);
        r.remove(1);
        assert_eq!(r.waypoints.len(), 1, "départ et arrivée fusionnent");
    }
}
