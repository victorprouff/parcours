//! Recherche de boucles proches d'une distance (ou d'une durée) et d'un dénivelé voulus.
//!
//! Tout se passe sur le réseau de chemins du secteur, déjà téléchargé. On y repère les côtes, on
//! esquisse des boucles qui passent par elles ou par des points répartis autour du départ, puis
//! on améliore ces esquisses par petites modifications, en gardant celles qui se rapprochent de
//! ce qui est demandé. S'il manque du relief, une montée est répétée.

use crate::course::{Turn, Turns};
use crate::network::{Network, Router};
use crate::route::{LegKey, LegKind, Legs, Point, Pos, Route, Track, Waypoint, climb, densify, estimated_time};
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// Écart de distance ou de durée au-delà duquel une boucle n'est pas proposée.
pub const SIZE_TOLERANCE: f64 = 0.10;
/// Longueur visée des tronçons, en mètres : de quoi ajuster une partie sans toucher au reste.
const LEG: f64 = 1500.0;
/// Montée à répéter : longueur en mètres, gain minimal en mètres, nombre maximal de répétitions.
const REPEAT_LENGTH: std::ops::RangeInclusive<f64> = 150.0..=1500.0;
const REPEAT_GAIN: f64 = 12.0;
const MAX_REPEATS: u32 = 12;
/// Ce que coûte chaque répétition à l'intérêt d'une boucle.
const REPEAT_COST: f64 = 0.015;
/// Détour accepté, en mètres, pour éviter un mètre de montée quand le dénivelé est limité.
const GENTLE_COST: f32 = 15.0;
/// Longueur habituelle d'un trajet rapportée à la ligne droite.
const DETOUR: f64 = 1.25;

/// Limites de la recherche : la première atteinte y met fin.
#[derive(Clone, Copy)]
pub struct Effort {
    pub time: Duration,
    pub sketches: usize,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Size {
    Meters(f64),
    Seconds(f64),
}

/// Dénivelé positif accepté, en mètres. Bornes égales : on vise cette valeur au plus près.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct ClimbRange {
    pub min: f64,
    pub max: f64,
}

impl ClimbRange {
    pub const ANY: Self = Self { min: 0.0, max: f64::INFINITY };

    pub fn about(climb: f64) -> Self {
        Self { min: climb, max: climb }
    }

    /// Entre deux valeurs, données dans n'importe quel ordre.
    pub fn between(a: f64, b: f64) -> Self {
        Self { min: a.min(b), max: a.max(b) }
    }

    /// Vrai s'il s'agit d'une valeur à approcher plutôt que de limites à respecter.
    pub fn is_exact(&self) -> bool {
        self.min == self.max
    }

    pub fn contains(&self, up: f64) -> bool {
        (self.min..=self.max).contains(&up)
    }

    /// Écart relatif à la limite la plus proche, compté double si c'en est vraiment une.
    /// Sous 100 m, quelques mètres ne comptent guère.
    fn error(&self, up: f64) -> f64 {
        let weight = if self.is_exact() { 1.0 } else { 2.0 };
        if up < self.min {
            weight * (self.min - up) / self.min.max(100.0)
        } else if up > self.max {
            weight * (up - self.max) / self.max.max(100.0)
        } else {
            0.0
        }
    }

    /// Un peu à l'intérieur des limites : les altitudes exactes, relevées à la fin, changent
    /// légèrement le dénivelé.
    fn tightened(&self) -> Self {
        let inner = Self { min: self.min * 1.04, max: self.max * 0.96 };
        if inner.min < inner.max { inner } else { Self::about(if self.is_exact() { self.min } else { (self.min + self.max) / 2.0 }) }
    }
}

#[derive(Clone, Copy, Debug)]
pub struct Goal {
    pub start: Pos,
    pub size: Size,
    pub climb: ClimbRange,
    /// Allure sur le plat, en secondes par kilomètre.
    pub pace: u32,
}

impl Goal {
    /// Taille obtenue, rapportée à celle voulue (1 : parfait).
    fn ratio(&self, meters: f64, up: f64) -> f64 {
        match self.size {
            Size::Meters(goal) => meters / goal,
            Size::Seconds(goal) => estimated_time(self.pace, meters, up) / goal,
        }
    }

    /// Écart à ce qui est demandé, en taille et en dénivelé.
    fn error(&self, meters: f64, up: f64) -> f64 {
        1.5 * (self.ratio(meters, up) - 1.0).abs() + self.climb.error(up)
    }

    /// Distance visée, si le plus petit dénivelé accepté est atteint.
    pub fn meters(&self) -> f64 {
        match self.size {
            Size::Meters(m) => m,
            Size::Seconds(s) => (s / self.pace as f64 - self.climb.min / 100.0) * 1000.0,
        }
    }
}

/// Boucle trouvée, avant répétition éventuelle d'une montée.
#[derive(Clone)]
struct Loop {
    points: Vec<Point>,
    turns: Vec<Turn>,
    /// Part de la distance sur sentiers et chemins, de 0 à 1.
    trails: f64,
}

#[derive(Clone)]
pub struct Proposal {
    pub route: Route,
    pub legs: Legs,
    pub turns: Turns,
    pub meters: f64,
    pub climb: f64,
    pub trails: f64,
    /// Nombre de fois où la montée est refaite.
    pub repeats: u32,
    /// Écart à ce qui est demandé : plus c'est petit, mieux c'est.
    score: f64,
    /// Taille obtenue rapportée à celle voulue.
    pub ratio: f64,
}

/// Rayon du secteur à connaître autour du départ, en mètres.
pub fn needed_radius(goal: &Goal) -> f64 {
    (goal.meters() * 0.3).clamp(1500.0, 6000.0)
}

/// Étape d'une esquisse de boucle.
#[derive(Clone, Copy, PartialEq, Debug)]
enum Stop {
    Via(u32),
    /// Du bas vers le haut, par le plus court.
    Climb(u32, u32),
}

/// Esquisse et ce qu'elle vaut.
struct Sketch {
    stops: Vec<Stop>,
    /// Vrai si le trajet contourne les côtes.
    gentle: bool,
    path: Vec<u32>,
    score: f64,
    ratio: f64,
}

/// Petit générateur pseudo-aléatoire : les mêmes réglages redonnent les mêmes boucles.
struct Random(u64);

impl Random {
    fn next(&mut self) -> f64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 11) as f64 / (1u64 << 53) as f64
    }

    fn below(&mut self, n: usize) -> usize {
        ((self.next() * n as f64) as usize).min(n.saturating_sub(1))
    }

    /// Entre -1 et 1.
    fn signed(&mut self) -> f64 {
        self.next() * 2.0 - 1.0
    }
}

struct Search<'a> {
    goal: &'a Goal,
    net: &'a Network,
    router: Router<'a>,
    start: u32,
    climbs: Vec<(u32, u32)>,
    random: Random,
}

/// Cherche jusqu'à trois boucles, de la meilleure à la moins bonne, dans la limite de `effort`.
/// `refine` relève les altitudes exactes des finalistes. `progress` reçoit l'avancement de 0 à 1
/// et renvoie faux pour tout arrêter.
pub fn generate(
    goal: &Goal,
    net: &Network,
    effort: Effort,
    mut refine: impl FnMut(&mut [Point]),
    mut progress: impl FnMut(f32) -> bool,
) -> Result<Vec<Proposal>, String> {
    let (start, away) = net.nearest(goal.start).ok_or("aucun chemin dans ce secteur")?;
    if away > 500.0 {
        return Err("aucun chemin à moins de 500 m du départ".into());
    }
    let aim = Goal { climb: goal.climb.tightened(), ..*goal };
    let mut search = Search { goal: &aim, net, router: Router::new(net), start, climbs: vec![], random: Random(0x9E37_79B9_7F4A_7C15) };
    search.climbs = search.find_climbs();

    let began = Instant::now();
    let mut count = 0;
    let mut go_on = || {
        count += 1;
        let done = (began.elapsed().as_secs_f32() / effort.time.as_secs_f32()).max(count as f32 / effort.sketches as f32);
        if count % 20 == 1 && !progress(done.min(1.0)) {
            return Err("arrêtée.".to_string());
        }
        Ok(done < 1.0)
    };
    let mut sketches: Vec<Sketch> = Vec::new();
    // Avec un dénivelé maximal, chaque idée est aussi essayée en contournant les côtes.
    let limited = !goal.climb.is_exact() && goal.climb.max.is_finite();
    'ideas: for stops in search.first_ideas() {
        for gentle in [false, true] {
            if gentle && !limited {
                continue;
            }
            if !go_on()? {
                break 'ideas;
            }
            sketches.extend(search.draw(stops.clone(), gentle));
        }
    }
    if sketches.is_empty() {
        return Err("aucune boucle possible depuis ce départ".into());
    }
    // Chaque esquisse évolue de son côté, ce qui garde des propositions variées ; les meilleures
    // reçoivent plus d'attention.
    while go_on()? {
        sketches.sort_by(|a, b| a.score.total_cmp(&b.score));
        let i = if search.random.next() < 0.75 { search.random.below(12.min(sketches.len())) } else { search.random.below(sketches.len()) };
        let stops = search.vary(&sketches[i]);
        if let Some(better) = search.draw(stops, sketches[i].gentle)
            && better.score < sketches[i].score
        {
            sketches[i] = better;
        }
    }

    sketches.sort_by(|a, b| a.score.total_cmp(&b.score));
    let mut finalists: Vec<(HashSet<(i64, i64)>, Loop)> = Vec::new();
    for sketch in &sketches {
        let raw = search.build(&sketch.path);
        let cells = cells(raw.points.iter());
        if finalists.iter().all(|(other, _)| !similar(&cells, other)) {
            finalists.push((cells, raw));
        }
        if finalists.len() == 6 {
            break;
        }
    }
    let mut found = Vec::new();
    for (_, mut raw) in finalists {
        refine(&mut raw.points);
        let Some(simple) = propose(goal, &raw, None) else { continue };
        if let Some((_, repeat)) = best_repeat(&aim, &raw.points, simple.meters, simple.climb) {
            found.extend(propose(goal, &raw, Some(repeat)));
        }
        found.push(simple);
    }
    if found.is_empty() { Err("altitudes indisponibles dans ce secteur".into()) } else { Ok(pick(goal, found)) }
}

impl Search<'_> {
    /// Les montées les plus utiles à portée du départ, bien séparées les unes des autres.
    fn find_climbs(&mut self) -> Vec<(u32, u32)> {
        let (goal, net) = (self.goal, self.net);
        let mut away = vec![f64::INFINITY; net.len()];
        let mut reachable = Vec::new();
        for (n, d) in self.router.distances(self.start, (goal.meters() * 0.5) as f32) {
            away[n as usize] = d as f64;
            reachable.push(n);
        }
        reachable.sort_unstable();
        let home = net.ele(self.start);
        let mut climbs: Vec<(f64, u32, u32)> = Vec::new();
        for &bottom in reachable.iter().step_by((reachable.len() / 2000).max(1)) {
            let low = net.ele(bottom);
            let mut best: Option<(f64, u32, u32)> = None;
            for (top, length) in self.router.distances(bottom, 900.0) {
                let (gain, length) = (net.ele(top) - low, length as f64);
                if gain < REPEAT_GAIN || length < *REPEAT_LENGTH.start() || away[top as usize].is_infinite() {
                    continue;
                }
                // Aller en bas, monter autant de fois qu'il faut, rentrer.
                let meters = away[bottom as usize] + length + away[top as usize];
                let up = (low - home).max(0.0) + gain + (home - net.ele(top)).max(0.0);
                let score = repeat_score(goal, meters, up, length, gain).map_or(goal.error(meters, up), |r| r.0);
                if best.is_none_or(|b| score < b.0) {
                    best = Some((score, bottom, top));
                }
            }
            climbs.extend(best);
        }
        climbs.sort_by(|a, b| a.0.total_cmp(&b.0));
        let apart = (goal.meters() / 30.0).clamp(150.0, 600.0);
        let mut kept: Vec<(u32, u32)> = Vec::new();
        for (_, bottom, top) in climbs {
            if kept.iter().all(|k| net.pos(k.1).distance(net.pos(top)) > apart) {
                kept.push((bottom, top));
            }
            if kept.len() == 16 {
                break;
            }
        }
        kept
    }

    fn via(&self, east: f64, north: f64) -> Option<Stop> {
        // Pas au bord du secteur : au-delà, les chemins manquent.
        let limit = self.net.radius * 0.95;
        let shrink = (limit / east.hypot(north).max(1.0)).min(1.0);
        let pos = self.goal.start.offset(east * shrink, north * shrink);
        self.net.nearest(pos).map(|(n, _)| Stop::Via(n))
    }

    fn first_ideas(&mut self) -> Vec<Vec<Stop>> {
        let mut ideas = Vec::new();
        // Une côte, deux côtes, une côte et un détour.
        for (i, &(a, b)) in self.climbs.iter().enumerate() {
            ideas.push(vec![Stop::Climb(a, b)]);
            for &(c, d) in self.climbs.iter().skip(i + 1).take(4) {
                ideas.push(vec![Stop::Climb(a, b), Stop::Climb(c, d)]);
            }
            let (x, y) = self.goal.start.offset_to(self.net.pos(b));
            for side in [1.0, -1.0] {
                ideas.extend(self.via(x * 0.7 + y * 0.5 * side, y * 0.7 - x * 0.5 * side).map(|v| vec![Stop::Climb(a, b), v]));
            }
        }
        // Des cercles dans toutes les directions, plus ou moins grands.
        for size in [1.0, 0.65, 0.4] {
            let radius = self.goal.meters() * size / (std::f64::consts::TAU * DETOUR);
            for i in 0..8 {
                let (sin, cos) = (i as f64 * std::f64::consts::FRAC_PI_4).sin_cos();
                // Trois points du cercle qui passe par le départ.
                let around = [(1.0, 1.0), (2.0, 0.0), (1.0, -1.0)];
                let stops = around.iter().filter_map(|(a, b)| self.via((a * sin + b * cos) * radius, (a * cos - b * sin) * radius));
                ideas.push(stops.collect());
            }
        }
        // Aucun dénivelé exigé : les côtes n'ont pas la priorité.
        if self.goal.climb.min == 0.0 {
            ideas.reverse();
        }
        ideas
    }

    /// Petite modification au hasard.
    fn vary(&mut self, sketch: &Sketch) -> Vec<Stop> {
        let mut stops = sketch.stops.clone();
        let random = &mut self.random;
        let reach = self.goal.meters() / 12.0;
        let at = random.below(stops.len());
        let offset = |n: u32| self.goal.start.offset_to(self.net.pos(n));
        match random.below(6) {
            // Déplacer un point.
            0 | 1 => {
                let (Stop::Via(n) | Stop::Climb(_, n)) = stops[at];
                let ((x, y), dx, dy) = (offset(n), random.signed() * reach, random.signed() * reach);
                if let Some(via) = self.via(x + dx, y + dy) {
                    match stops[at] {
                        Stop::Via(_) => stops[at] = via,
                        Stop::Climb(..) => stops.insert(at + 1, via),
                    }
                }
            }
            // Ajouter ou changer une côte.
            2 | 3 if !self.climbs.is_empty() => {
                let (bottom, top) = self.climbs[random.below(self.climbs.len())];
                let climb = Stop::Climb(bottom, top);
                if random.next() < 0.5 { stops[at] = climb } else { stops.insert(at + random.below(2), climb) }
            }
            4 if stops.len() > 1 => {
                stops.remove(at);
            }
            // Agrandir ou rétrécir vers la bonne taille.
            _ => {
                let scale = (1.0 / sketch.ratio).clamp(0.5, 1.6) * (1.0 + 0.1 * random.signed());
                for stop in &mut stops {
                    if let Stop::Via(n) = *stop {
                        let (x, y) = offset(n);
                        *stop = self.via(x * scale, y * scale).unwrap_or(*stop);
                    }
                }
            }
        }
        stops.truncate(6);
        stops.dedup();
        stops
    }

    /// Trace une esquisse sur les chemins et l'évalue. `None` si c'est impossible.
    fn draw(&mut self, stops: Vec<Stop>, gentle: bool) -> Option<Sketch> {
        self.router.climb_cost = if gentle { GENTLE_COST } else { 0.0 };
        let mut path = vec![self.start];
        let ok = stops.iter().all(|stop| match *stop {
            Stop::Via(n) => self.router.extend(&mut path, n, false),
            Stop::Climb(bottom, top) => {
                self.router.extend(&mut path, bottom, false) && self.router.extend(&mut path, top, true)
            }
        }) && self.router.extend(&mut path, self.start, false);
        self.router.forget(&path);
        if !ok {
            return None;
        }
        // Une antenne peut être un détour inutile, ou une montée qui vaut le coup.
        let short = cut_spurs(&path);
        let mut best = self.assess(&path);
        let mut kept = path;
        if short.len() < kept.len()
            && let Some(other) = self.assess(&short)
            && best.is_none_or(|b| other.0 < b.0)
        {
            (best, kept) = (Some(other), short);
        }
        best.map(|(score, ratio)| Sketch { stops, gentle, path: kept, score, ratio })
    }

    /// Intérêt et rapport de taille d'un trajet, avec sa meilleure montée répétée au besoin.
    fn assess(&self, path: &[u32]) -> Option<(f64, f64)> {
        let points: Vec<Point> = self.points(path);
        let track = single_track(&points)?;
        let (meters, up) = (track.length(), climb(&track.elevations()?).up);
        if meters < 500.0 {
            return None;
        }
        let ratio = self.goal.ratio(meters, up);
        let quality = 0.2 * (1.0 - self.net.trail_share(path));
        let simple = self.goal.error(meters, up) + REUSE_COST * overlap(&points);
        let repeated = best_repeat(self.goal, &points, meters, up).map_or(f64::INFINITY, |r| r.0);
        Some((simple.min(repeated) + quality, ratio))
    }

    fn points(&self, path: &[u32]) -> Vec<Point> {
        path.iter().map(|&n| Point { pos: self.net.pos(n), ele: Some(self.net.ele(n) as f32) }).collect()
    }

    fn build(&self, path: &[u32]) -> Loop {
        Loop { points: densify(&self.points(path)), turns: self.net.turns(path), trails: self.net.trail_share(path) }
    }
}

/// Ce que coûtent les passages empruntés deux fois.
const REUSE_COST: f64 = 0.3;

/// Retire les antennes : ces bouts de chemin parcourus puis aussitôt repris en sens inverse.
fn cut_spurs(path: &[u32]) -> Vec<u32> {
    let mut out: Vec<u32> = Vec::with_capacity(path.len());
    for &n in path {
        if out.len() > 1 && out[out.len() - 2] == n {
            out.pop();
        } else if out.last() != Some(&n) {
            out.push(n);
        }
    }
    out
}

impl Proposal {
    fn fits(&self) -> bool {
        (self.ratio - 1.0).abs() <= SIZE_TOLERANCE
    }
}

/// Cases d'environ 50 m traversées.
fn cells<'a>(points: impl Iterator<Item = &'a Point>) -> HashSet<(i64, i64)> {
    let cell = |v: f64| (v * 2000.0).round() as i64;
    points.map(|p| (cell(p.pos.lon()), cell(p.pos.lat()))).collect()
}

/// Vrai si l'une des boucles reprend l'essentiel de l'autre.
fn similar(a: &HashSet<(i64, i64)>, b: &HashSet<(i64, i64)>) -> bool {
    a.intersection(b).count() as f64 > 0.7 * a.len().min(b.len()) as f64
}

/// Les trois meilleures, sans variantes trop semblables ni boucle trop longue ou trop courte.
/// Mieux vaut une seule proposition juste que trois approximatives : le dénivelé des suivantes
/// doit être correct, ou presque aussi bon que celui de la première.
/// S'il n'y a que des boucles de la mauvaise taille, la moins éloignée est tout de même renvoyée, seule.
fn pick(goal: &Goal, mut found: Vec<Proposal>) -> Vec<Proposal> {
    found.sort_by(|a, b| a.score.total_cmp(&b.score));
    if !found.iter().any(Proposal::fits) {
        found.truncate(1);
        return found;
    }
    found.retain(Proposal::fits);
    let limit = found[0].score + 0.4;
    // Des limites sont faites pour être respectées, dès lors que c'est possible.
    if !goal.climb.is_exact() && found.iter().any(|p| goal.climb.contains(p.climb)) {
        found.retain(|p| goal.climb.contains(p.climb));
    }
    let climb_limit = (goal.climb.error(found[0].climb) + 0.08).max(0.15);
    let mut kept: Vec<(HashSet<(i64, i64)>, Proposal)> = Vec::new();
    for p in found {
        if kept.len() == 3 || p.score > limit {
            break;
        }
        if goal.climb.error(p.climb) > climb_limit {
            continue;
        }
        let cells = cells(p.legs.values().flatten());
        if !kept.iter().any(|(k, _)| similar(&cells, k)) {
            kept.push((cells, p));
        }
    }
    kept.into_iter().map(|(_, p)| p).collect()
}

/// Montée à refaire : indices du bas et du haut dans la boucle.
#[derive(Clone, Copy, Debug)]
struct Repeat {
    bottom: usize,
    top: usize,
    times: u32,
}

/// Intérêt et nombre de répétitions d'une montée qui complèterait au mieux une boucle.
/// `None` si le dénivelé est déjà là.
fn repeat_score(goal: &Goal, meters: f64, up: f64, length: f64, gain: f64) -> Option<(f64, u32)> {
    let wanted = (((goal.climb.min - up) / gain).ceil().max(0.0) as u32).min(MAX_REPEATS);
    (1..=wanted)
        .map(|times| {
            let (d, u) = (meters + 2.0 * length * times as f64, up + gain * times as f64);
            (goal.error(d, u) + REPEAT_COST * times as f64, times)
        })
        .min_by(|a, b| a.0.total_cmp(&b.0))
}

/// Points mis bout à bout en un seul tronçon : les index du tracé sont ceux de `points`.
fn single_track(points: &[Point]) -> Option<Track> {
    let (from, to) = (points.first()?.pos, points.last()?.pos);
    let mut route = Route::new("");
    route.waypoints = [from, to].map(|pos| Waypoint { pos, leg: LegKind::Trail }).to_vec();
    let track = route.track(&Legs::from([(route.leg(1), points.to_vec())]));
    (track.points.len() == points.len()).then_some(track)
}

/// La montée de la boucle qui, répétée, approche le mieux ce qui est demandé, et son intérêt.
fn best_repeat(goal: &Goal, points: &[Point], meters: f64, up: f64) -> Option<(f64, Repeat)> {
    // Déjà trop long, ou assez de dénivelé : répéter ne ferait qu'éloigner du but.
    if goal.climb.min - up < REPEAT_GAIN / 2.0 || goal.ratio(meters, up) > 1.0 + SIZE_TOLERANCE {
        return None;
    }
    let track = single_track(points)?;
    let elevations = track.elevations()?;
    let mut best: Option<(f64, Repeat)> = None;
    let mut next = 0.0;
    for (bottom, from) in track.points.iter().enumerate() {
        // Un départ de montée tous les 50 m environ suffit.
        if from.dist < next {
            continue;
        }
        next = from.dist + 50.0;
        for (top, to) in track.points.iter().enumerate().skip(bottom + 1) {
            let (length, gain) = (to.dist - from.dist, elevations[top] - elevations[bottom]);
            if length > *REPEAT_LENGTH.end() {
                break;
            }
            if length < *REPEAT_LENGTH.start() || gain < REPEAT_GAIN {
                continue;
            }
            if let Some((score, times)) = repeat_score(goal, meters, up, length, gain)
                && best.is_none_or(|(b, _)| score < b)
            {
                best = Some((score, Repeat { bottom, top, times }));
            }
        }
    }
    best
}

fn propose(goal: &Goal, raw: &Loop, repeat: Option<Repeat>) -> Option<Proposal> {
    let mut route = Route::new("");
    route.pace = goal.pace;
    let (mut legs, mut turns) = (Legs::new(), Turns::new());
    let points = &raw.points;
    if points.len() < 3 {
        return None;
    }
    let mut add = |points: &[Point], hints: &[Turn]| append(&mut route, &mut legs, &mut turns, points, hints);
    match repeat {
        None => add(points, &raw.turns),
        Some(Repeat { bottom, top, times, .. }) => {
            let climb = &points[bottom..=top];
            let back: Vec<Point> = climb.iter().rev().copied().collect();
            add(&points[..=bottom], &raw.turns);
            add(climb, &raw.turns);
            for _ in 0..times {
                add(&back, &[]);
                add(climb, &raw.turns);
            }
            add(&points[top..], &raw.turns);
        }
    }
    let track = route.track(&legs);
    let (meters, up) = (track.length(), climb(&track.elevations()?).up);
    if meters < 500.0 {
        return None;
    }
    let repeats = repeat.map_or(0, |r| r.times);
    let suffix = if repeats > 0 { format!(", montée ×{}", repeats + 1) } else { String::new() };
    route.name = format!("Boucle {:.0} km, D+ {:.0} m{suffix}", meters / 1000.0, up);
    // Une montée répétée volontairement n'est pas une redite.
    let redone = if repeats > 0 { 0.0 } else { overlap(points) };
    let score = goal.error(meters, up) + REUSE_COST * redone + 0.2 * (1.0 - raw.trails) + REPEAT_COST * repeats as f64;
    let ratio = goal.ratio(meters, up);
    Some(Proposal { route, legs, turns, meters, climb: up, trails: raw.trails, repeats, score, ratio })
}

/// Prolonge un tracé avec une géométrie connue, découpée en tronçons modifiables séparément.
fn append(route: &mut Route, legs: &mut Legs, turns: &mut Turns, points: &[Point], hints: &[Turn]) {
    if points.len() < 2 {
        return;
    }
    if route.waypoints.is_empty() {
        route.waypoints.push(Waypoint { pos: points[0].pos, leg: LegKind::Trail });
    }
    let (mut start, mut length) = (0, 0.0);
    for i in 1..points.len() {
        length += points[i - 1].pos.distance(points[i].pos);
        let last = i == points.len() - 1;
        // Départ et arrivée distincts : un tronçon ne peut pas être une boucle à lui seul.
        if last || (length >= LEG && points[i].pos != points[start].pos && points.last().map(|p| p.pos) != Some(points[i].pos)) {
            let slice = &points[start..=i];
            let key = LegKey { from: slice[0].pos, to: points[i].pos, kind: LegKind::Trail };
            // Le virage pris au point de passage est déduit de la géométrie.
            let inside: HashSet<Pos> = slice[1..slice.len() - 1].iter().map(|p| p.pos).collect();
            turns.insert(key, hints.iter().filter(|t| inside.contains(&t.pos)).copied().collect());
            legs.insert(key, slice.to_vec());
            route.waypoints.push(Waypoint { pos: key.to, leg: LegKind::Trail });
            (start, length) = (i, 0.0);
        }
    }
}

/// Part de la distance parcourue plusieurs fois.
fn overlap(points: &[Point]) -> f64 {
    let mut seen = HashSet::new();
    let (mut total, mut again) = (0.0, 0.0);
    for w in points.windows(2) {
        let (a, b) = (w[0].pos, w[1].pos);
        let d = a.distance(b);
        total += d;
        if seen.contains(&(b, a)) || !seen.insert((a, b)) {
            again += d;
        }
    }
    if total > 0.0 { again / total } else { 0.0 }
}


#[cfg(test)]
mod tests {
    use super::*;
    use crate::network::tests::grid;

    const EFFORT: Effort = Effort { time: Duration::from_millis(1500), sketches: 2000 };

    fn start() -> Pos {
        Pos::new(6.0, 48.0)
    }

    fn goal(km: f64, climb: f64) -> Goal {
        Goal { start: start(), size: Size::Meters(km * 1000.0), climb: ClimbRange::about(climb), pace: 390 }
    }

    fn search(goal: &Goal, height: impl Fn(f64, f64) -> f64) -> Vec<Proposal> {
        let net = grid(start(), needed_radius(goal), 150.0, height);
        let list = generate(goal, &net, EFFORT, |_| (), |_| true).unwrap();
        assert!(!list.is_empty() && list.len() <= 3);
        for p in &list {
            let minutes = estimated_time(goal.pace, p.meters, p.climb) / 60.0;
            println!("{} | {:.1} km, +{:.0} m, {minutes:.0} min", p.route.name, p.meters / 1000.0, p.climb);
            assert!(p.fits(), "{} : {}", p.route.name, p.ratio);
            assert!(p.route.is_loop() && p.route.track(&p.legs).complete);
        }
        list
    }

    /// Butte isolée de `height` mètres, à pente régulière sur `width` mètres.
    fn bump(cx: f64, cy: f64, height: f64, width: f64) -> impl Fn(f64, f64) -> f64 {
        move |x, y| (height * (1.0 - (x - cx).hypot(y - cy) / width)).max(0.0)
    }

    /// Le cas qui avait échoué : 1 h et 200 m de D+ en terrain plat, avec une seule vraie côte.
    #[test]
    fn finds_the_only_hill() {
        let goal = Goal { size: Size::Seconds(3600.0), ..goal(0.0, 200.0) };
        let list = search(&goal, bump(900.0, 900.0, 57.0, 600.0));
        assert!(goal.climb.error(list[0].climb) < 0.12, "{}", list[0].climb);
        assert!(list[0].repeats > 0 && list[0].route.name.contains("montée ×"));
    }

    #[test]
    fn hilly_country_needs_no_repeats() {
        let hills = |x: f64, y: f64| 50.0 * ((x / 400.0).sin() + (y / 500.0).cos());
        let goal = goal(12.0, 500.0);
        let list = search(&goal, hills);
        assert_eq!(list.len(), 3, "du choix");
        assert!(list.iter().all(|p| goal.climb.error(p.climb) < 0.12 && p.repeats <= 1));
        assert!(list[0].route.waypoints.len() >= 6, "découpée en tronçons modifiables");
    }

    /// Relief où une boucle de 12 km peut aussi bien rester plate que monter beaucoup.
    fn half_hilly(x: f64, y: f64) -> f64 {
        if x > 0.0 { 60.0 * (1.0 - (x / 250.0).cos()) * (1.0 + 0.3 * (y / 400.0).sin()) } else { 0.0 }
    }

    #[test]
    fn open_climb_limits() {
        let ranges = [
            ClimbRange { min: 0.0, max: 150.0 },
            ClimbRange { min: 700.0, max: f64::INFINITY },
            ClimbRange::between(500.0, 300.0),
        ];
        for climb in ranges {
            let list = search(&Goal { climb, ..goal(12.0, 0.0) }, half_hilly);
            assert!(list.iter().all(|p| climb.contains(p.climb)), "{climb:?}");
        }
        let free = search(&Goal { climb: ClimbRange::ANY, ..goal(12.0, 0.0) }, half_hilly);
        assert!(free.iter().all(|p| p.repeats == 0), "rien à compléter");
    }

    #[test]
    fn climb_ranges() {
        let range = ClimbRange::between(1000.0, 400.0);
        assert_eq!((range.error(700.0), range.error(200.0), range.error(1100.0)), (0.0, 1.0, 0.2));
        assert_eq!(ClimbRange::ANY.error(5000.0), 0.0);
        assert_eq!(ClimbRange::ANY.tightened(), ClimbRange::ANY);
        assert_eq!(ClimbRange::about(300.0).tightened(), ClimbRange::about(300.0));
        // Limites trop proches pour être resserrées : on vise le milieu.
        assert_eq!(ClimbRange::between(500.0, 510.0).tightened(), ClimbRange::about(505.0));
    }

    #[test]
    fn flat_country_keeps_the_size() {
        assert!(search(&goal(10.0, 0.0), |_, _| 50.0).iter().all(|p| p.repeats == 0));
        assert!(search(&goal(10.0, 500.0), |_, _| 50.0).iter().all(|p| p.climb < 10.0));
    }

    #[test]
    fn same_request_same_answer() {
        let net = grid(start(), 1500.0, 150.0, bump(500.0, 500.0, 60.0, 500.0));
        let goal = goal(5.0, 100.0);
        // Une recherche sans limite de temps s'arrête au nombre d'esquisses.
        let run = || {
            let list = generate(&goal, &net, Effort { time: Duration::from_secs(600), sketches: 300 }, |_| (), |_| true).unwrap();
            list.into_iter().map(|p| p.route).collect::<Vec<_>>()
        };
        assert_eq!(run(), run());
    }

    #[test]
    fn time_goal_distance() {
        let goal = Goal { size: Size::Seconds(5400.0), climb: ClimbRange::about(300.0), pace: 360, ..goal(0.0, 0.0) };
        assert!((goal.meters() - 12_000.0).abs() < 1.0);
    }

    #[test]
    fn stops_and_fails() {
        let net = grid(start(), 1500.0, 150.0, |_, _| 0.0);
        let run = |goal: &Goal, limit: f32| generate(goal, &net, EFFORT, |_| (), |p| p < limit);
        assert!(run(&goal(5.0, 0.0), 0.0).is_err());
        let far = Goal { start: start().offset(9000.0, 0.0), ..goal(5.0, 0.0) };
        assert!(run(&far, 2.0).err().unwrap().contains("500 m"));
    }

    #[test]
    fn spurs_are_cut() {
        assert_eq!(cut_spurs(&[1, 2, 3, 4, 3, 2, 5, 1]), [1, 2, 5, 1]);
        assert_eq!(cut_spurs(&[1, 2, 1]), [1]);
    }

    #[test]
    fn overlap_share() {
        let pt = |y: f64| Point { pos: start().offset(0.0, y), ele: None };
        assert!((overlap(&[pt(0.0), pt(100.0), pt(200.0), pt(100.0)]) - 1.0 / 3.0).abs() < 0.01);
    }
}
