//! Réseau des chemins d'un secteur (OpenStreetMap), pour chercher des parcours sans rien demander
//! d'autre au réseau.

use crate::course::{Turn, TurnKind};
use crate::route::{Point, Pos};
use serde::Deserialize;
use std::cmp::Ordering;
use std::collections::{BinaryHeap, HashMap};

/// Écart maximal entre deux nœuds, en mètres : c'est là que les altitudes sont relevées.
const SPACING: f64 = 40.0;
const FAR: f32 = f32::INFINITY;
const NONE: u32 = u32::MAX;

/// Voie telle que la renvoie Overpass (`out geom`).
#[derive(Deserialize)]
pub struct Way {
    nodes: Vec<i64>,
    geometry: Vec<Coord>,
    #[serde(default)]
    tags: HashMap<String, String>,
}

#[derive(Deserialize)]
struct Coord {
    lat: f64,
    lon: f64,
}

/// Agrément d'une voie : coût par mètre (1 au mieux) et vrai chemin ou non.
/// `None` si on ne peut pas y courir.
fn quality(tags: &HashMap<String, String>) -> Option<(f32, bool)> {
    let tag = |name: &str| tags.get(name).map(String::as_str);
    let allowed = matches!(tag("foot"), Some("yes" | "designated" | "permissive"));
    if matches!(tag("foot"), Some("no" | "private" | "use_sidepath"))
        || (matches!(tag("access"), Some("no" | "private")) && !allowed)
        || matches!(tag("sac_scale"), Some("alpine_hiking" | "demanding_alpine_hiking" | "difficult_alpine_hiking"))
    {
        return None;
    }
    Some(match tag("highway")? {
        "footway" if matches!(tag("footway"), Some("sidewalk" | "crossing")) => (1.3, false),
        "path" | "track" | "footway" | "bridleway" => (1.0, true),
        "steps" => (1.2, true),
        "cycleway" | "pedestrian" | "living_street" => (1.2, false),
        "residential" | "unclassified" | "service" | "road" => (1.4, false),
        "tertiary" | "tertiary_link" => (2.0, false),
        "secondary" | "secondary_link" | "primary" | "primary_link" => (3.0, false),
        _ => return None,
    })
}

#[derive(Clone, Copy)]
struct Edge {
    to: u32,
    length: f32,
    cost: f32,
    trail: bool,
}

pub struct Network {
    pub center: Pos,
    pub radius: f64,
    positions: Vec<Pos>,
    elevations: Vec<Option<f32>>,
    edges: Vec<Vec<Edge>>,
    /// Vrai pour les nœuds reliés à une bonne part du réseau.
    connected: Vec<bool>,
}

impl Network {
    pub fn new(center: Pos, radius: f64, ways: &[Way]) -> Self {
        let mut net = Self { center, radius, positions: vec![], elevations: vec![], edges: vec![], connected: vec![] };
        let mut index: HashMap<i64, u32> = HashMap::new();
        for way in ways {
            let Some((factor, trail)) = quality(&way.tags) else { continue };
            let mut last: Option<u32> = None;
            for (id, c) in way.nodes.iter().zip(&way.geometry) {
                let node = *index.entry(*id).or_insert_with(|| net.add_node(Pos::new(c.lon, c.lat)));
                if let Some(last) = last.replace(node)
                    && last != node
                {
                    net.link(last, node, factor, trail);
                }
            }
        }
        net.find_connected();
        net
    }

    fn add_node(&mut self, pos: Pos) -> u32 {
        self.positions.push(pos);
        self.elevations.push(None);
        self.edges.push(Vec::new());
        self.positions.len() as u32 - 1
    }

    /// Relie deux nœuds, avec des nœuds intermédiaires s'ils sont éloignés.
    fn link(&mut self, a: u32, b: u32, factor: f32, trail: bool) {
        let (from, to) = (self.positions[a as usize], self.positions[b as usize]);
        let (east, north) = from.offset_to(to);
        let n = (from.distance(to) / SPACING).ceil().max(1.0) as usize;
        let mut last = a;
        for i in 1..=n {
            let t = i as f64 / n as f64;
            let next = if i == n { b } else { self.add_node(from.offset(east * t, north * t)) };
            let length = self.positions[last as usize].distance(self.positions[next as usize]) as f32;
            for (x, y) in [(last, next), (next, last)] {
                self.edges[x as usize].push(Edge { to: y, length, cost: length * factor, trail });
            }
            last = next;
        }
    }

    /// Repère les nœuds isolés : un départ choisi là ne mènerait nulle part.
    fn find_connected(&mut self) {
        let mut group = vec![NONE; self.positions.len()];
        let mut sizes = Vec::new();
        for start in 0..group.len() {
            if group[start] != NONE {
                continue;
            }
            let (id, mut size, mut stack) = (sizes.len() as u32, 0, vec![start]);
            group[start] = id;
            while let Some(n) = stack.pop() {
                size += 1;
                for e in &self.edges[n] {
                    if group[e.to as usize] == NONE {
                        group[e.to as usize] = id;
                        stack.push(e.to as usize);
                    }
                }
            }
            sizes.push(size);
        }
        self.connected = group.iter().map(|&g| sizes[g as usize] * 10 > self.positions.len()).collect();
    }

    pub fn len(&self) -> usize {
        self.positions.len()
    }

    /// Nœuds sous la forme de points, pour en demander les altitudes.
    pub fn points(&self) -> Vec<Point> {
        self.positions.iter().zip(&self.elevations).map(|(&pos, &ele)| Point { pos, ele }).collect()
    }

    pub fn set_elevations(&mut self, points: &[Point]) {
        self.elevations = points.iter().map(|p| p.ele).collect();
    }

    pub fn pos(&self, node: u32) -> Pos {
        self.positions[node as usize]
    }

    pub fn ele(&self, node: u32) -> f64 {
        self.elevations[node as usize].unwrap_or(0.0) as f64
    }

    pub fn has_elevations(&self) -> bool {
        self.elevations.iter().filter(|e| e.is_some()).count() * 10 > self.elevations.len() * 9
    }

    /// Nœud bien relié le plus proche, et sa distance.
    pub fn nearest(&self, pos: Pos) -> Option<(u32, f64)> {
        (0..self.positions.len())
            .filter(|&i| self.connected[i])
            .map(|i| {
                let (x, y) = pos.offset_to(self.positions[i]);
                (i as u32, x.hypot(y))
            })
            .min_by(|a, b| a.1.total_cmp(&b.1))
    }

    /// Part des mètres d'un trajet faits sur de vrais chemins.
    pub fn trail_share(&self, path: &[u32]) -> f64 {
        let (mut total, mut trails) = (0.0, 0.0);
        for w in path.windows(2) {
            if let Some(e) = self.edges[w[0] as usize].iter().find(|e| e.to == w[1]) {
                total += e.length;
                trails += if e.trail { e.length } else { 0.0 };
            }
        }
        if total > 0.0 { (trails / total) as f64 } else { 0.0 }
    }

    /// Changement de direction à signaler au nœud `i` du trajet, s'il s'agit d'un carrefour.
    fn turn_at(&self, path: &[u32], i: usize) -> Option<Turn> {
        let here = self.pos(path[i]);
        let exits = &self.edges[path[i] as usize];
        if exits.len() < 3 {
            return None;
        }
        // Cap mesuré sur une quinzaine de mètres : les premiers pas trompent souvent.
        let far = |nodes: &mut dyn Iterator<Item = &u32>| {
            let mut last = None;
            for &n in nodes {
                last = Some(self.pos(n));
                if here.distance(self.pos(n)) > 15.0 {
                    break;
                }
            }
            last
        };
        let before = far(&mut path[..i].iter().rev())?;
        let after = far(&mut path[i + 1..].iter())?;
        let incoming = before.bearing(here);
        let relative = |to: Pos| (here.bearing(to) - incoming + 540.0).rem_euclid(360.0) - 180.0;
        let angle = relative(after);
        let straighter = exits.iter().any(|e| {
            e.to != path[i + 1] && e.to != path[i - 1] && relative(self.pos(e.to)).abs() < angle.abs().max(30.0)
        });
        let kind = match angle.abs() {
            a if a >= 40.0 => TurnKind::from_angle(angle),
            // Presque tout droit, mais une autre voie part aussi vers l'avant.
            _ if straighter && angle < 0.0 => TurnKind::KeepLeft,
            _ if straighter => TurnKind::KeepRight,
            _ => return None,
        };
        Some(Turn { pos: here, kind, angle: angle as f32 })
    }

    pub fn turns(&self, path: &[u32]) -> Vec<Turn> {
        (1..path.len().saturating_sub(1)).filter_map(|i| self.turn_at(path, i)).collect()
    }
}

#[derive(PartialEq)]
struct Entry(f32, u32);

impl Eq for Entry {}
impl Ord for Entry {
    // Inversé : `BinaryHeap` sort le plus grand en premier.
    fn cmp(&self, other: &Self) -> Ordering {
        other.0.total_cmp(&self.0).then(other.1.cmp(&self.1))
    }
}
impl PartialOrd for Entry {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

/// Calcul de trajets, avec une mémoire de travail réutilisée d'un appel à l'autre.
pub struct Router<'a> {
    net: &'a Network,
    best: Vec<f32>,
    previous: Vec<u32>,
    touched: Vec<u32>,
    /// Nœuds déjà empruntés : y repasser coûte plus cher.
    used: Vec<bool>,
    heap: BinaryHeap<Entry>,
    /// Coût d'un mètre de montée, pour contourner les côtes. Nul : le relief ne compte pas.
    pub climb_cost: f32,
}

/// Surcoût d'un passage déjà emprunté, pour revenir par ailleurs.
const REUSE: f32 = 3.0;

impl<'a> Router<'a> {
    pub fn new(net: &'a Network) -> Self {
        let n = net.len();
        Self { net, best: vec![FAR; n], previous: vec![NONE; n], touched: vec![], used: vec![false; n], heap: BinaryHeap::new(), climb_cost: 0.0 }
    }

    fn reset(&mut self, start: u32) {
        for n in self.touched.drain(..) {
            self.best[n as usize] = FAR;
            self.previous[n as usize] = NONE;
        }
        self.heap.clear();
        self.best[start as usize] = 0.0;
        self.touched.push(start);
    }

    fn improve(&mut self, from: u32, to: u32, cost: f32) -> bool {
        if cost >= self.best[to as usize] {
            return false;
        }
        if self.best[to as usize] == FAR {
            self.touched.push(to);
        }
        self.best[to as usize] = cost;
        self.previous[to as usize] = from;
        true
    }

    /// Distances en mètres depuis `start`, jusqu'à `limit`.
    pub fn distances(&mut self, start: u32, limit: f32) -> Vec<(u32, f32)> {
        self.reset(start);
        self.heap.push(Entry(0.0, start));
        let net = self.net;
        while let Some(Entry(d, n)) = self.heap.pop() {
            if d > self.best[n as usize] {
                continue;
            }
            for e in &net.edges[n as usize] {
                let total = d + e.length;
                if total <= limit && self.improve(n, e.to, total) {
                    self.heap.push(Entry(total, e.to));
                }
            }
        }
        self.touched.iter().map(|&n| (n, self.best[n as usize])).collect()
    }

    /// Ajoute à `path` le meilleur trajet de son dernier nœud jusqu'à `to`. `direct` : au plus
    /// court, sans éviter ce qui a déjà été emprunté.
    pub fn extend(&mut self, path: &mut Vec<u32>, to: u32, direct: bool) -> bool {
        let Some(&from) = path.last() else { return false };
        self.reset(from);
        let net = self.net;
        let goal = net.pos(to);
        let left = |n: u32| {
            let (x, y) = goal.offset_to(net.pos(n));
            // Légèrement minoré, pour rester un minimum malgré les arrondis.
            x.hypot(y) as f32 * 0.99
        };
        self.heap.push(Entry(left(from), from));
        let mut closed = false;
        while let Some(Entry(estimate, n)) = self.heap.pop() {
            if n == to {
                closed = true;
                break;
            }
            let so_far = self.best[n as usize];
            if estimate > so_far + left(n) + 0.01 {
                continue;
            }
            for e in &net.edges[n as usize] {
                let mut cost = if direct { e.length } else { e.cost };
                if !direct && self.climb_cost > 0.0 {
                    cost += self.climb_cost * (net.ele(e.to) - net.ele(n)).max(0.0) as f32;
                }
                if !direct && self.used[n as usize] && self.used[e.to as usize] {
                    cost *= REUSE;
                }
                if self.improve(n, e.to, so_far + cost) {
                    self.heap.push(Entry(so_far + cost + left(e.to), e.to));
                }
            }
        }
        if !closed {
            return false;
        }
        let at = path.len();
        let mut n = to;
        while n != from {
            path.push(n);
            n = self.previous[n as usize];
        }
        path[at..].reverse();
        for &n in &path[at - 1..] {
            self.used[n as usize] = true;
        }
        true
    }

    /// Oublie ce qui a été emprunté par `path`.
    pub fn forget(&mut self, path: &[u32]) {
        for &n in path {
            self.used[n as usize] = false;
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    /// Quadrillage de chemins tous les `step` mètres, au relief donné par une fonction.
    pub fn grid(center: Pos, radius: f64, step: f64, height: impl Fn(f64, f64) -> f64) -> Network {
        let n = (radius / step) as i64;
        let mut ways = Vec::new();
        let coord = |i: i64, j: i64| {
            let p = center.offset(i as f64 * step, j as f64 * step);
            Coord { lon: p.lon(), lat: p.lat() }
        };
        let id = |i: i64, j: i64| (i + n) * 10_000 + j + n;
        for i in -n..=n {
            for flip in [false, true] {
                let at = |j: i64| if flip { (j, i) } else { (i, j) };
                ways.push(Way {
                    nodes: (-n..=n).map(|j| id(at(j).0, at(j).1)).collect(),
                    geometry: (-n..=n).map(|j| coord(at(j).0, at(j).1)).collect(),
                    tags: HashMap::from([("highway".to_string(), "path".to_string())]),
                });
            }
        }
        let mut net = Network::new(center, radius, &ways);
        let mut points = net.points();
        for p in &mut points {
            let (x, y) = center.offset_to(p.pos);
            p.ele = Some(height(x, y) as f32);
        }
        net.set_elevations(&points);
        net
    }

    fn tags(list: &[(&str, &str)]) -> HashMap<String, String> {
        list.iter().map(|(k, v)| (k.to_string(), v.to_string())).collect()
    }

    #[test]
    fn where_one_can_run() {
        assert_eq!(quality(&tags(&[("highway", "path")])), Some((1.0, true)));
        assert_eq!(quality(&tags(&[("highway", "track"), ("access", "private")])), None);
        assert!(quality(&tags(&[("highway", "track"), ("access", "no"), ("foot", "yes")])).is_some());
        assert_eq!(quality(&tags(&[("highway", "motorway")])), None);
        assert!(quality(&tags(&[("highway", "footway"), ("footway", "sidewalk")])).is_some_and(|(_, trail)| !trail));
    }

    #[test]
    fn reads_overpass() {
        let ways: Vec<Way> = serde_json::from_str(
            r#"[{"type":"way","id":1,"nodes":[1,2],"geometry":[{"lat":48.0,"lon":2.0},{"lat":48.001,"lon":2.0}],"tags":{"highway":"path"}}]"#,
        )
        .unwrap();
        let net = Network::new(Pos::new(2.0, 48.0), 500.0, &ways);
        // 111 m : trois morceaux de 37 m.
        assert_eq!(net.len(), 4);
    }

    #[test]
    fn goes_around_a_hill() {
        let center = Pos::new(6.0, 48.0);
        // Butte de 80 m entre le départ et l'arrivée.
        let net = grid(center, 1000.0, 200.0, |x, y| (80.0 - x.hypot(y) / 5.0).max(0.0));
        let node = |x: f64, y: f64| net.nearest(center.offset(x, y)).unwrap().0;
        let mut router = Router::new(&net);
        let mut top = |climb_cost| {
            let mut path = vec![node(-600.0, 0.0)];
            router.climb_cost = climb_cost;
            assert!(router.extend(&mut path, node(600.0, 0.0), false));
            router.forget(&path);
            path.iter().map(|&n| net.ele(n)).fold(0.0, f64::max)
        };
        assert!(top(0.0) > 70.0 && top(20.0) < 30.0);
    }

    #[test]
    fn routes_and_turns() {
        let center = Pos::new(6.0, 48.0);
        let net = grid(center, 1000.0, 200.0, |_, _| 0.0);
        let node = |x: f64, y: f64| net.nearest(center.offset(x, y)).unwrap().0;
        let mut router = Router::new(&net);
        let mut path = vec![node(0.0, 0.0)];
        assert!(router.extend(&mut path, node(0.0, 600.0), false));
        assert!(router.extend(&mut path, node(600.0, 600.0), false));
        let length: f64 = path.windows(2).map(|w| net.pos(w[0]).distance(net.pos(w[1]))).sum();
        assert!((length - 1200.0).abs() < 5.0, "{length}");
        let turns = net.turns(&path);
        assert_eq!(turns.iter().map(|t| t.kind).collect::<Vec<_>>(), [TurnKind::Right]);
        // Le retour évite l'aller, à distance presque égale.
        let out = path.len();
        assert!(router.extend(&mut path, node(0.0, 0.0), false));
        let shared = path[out..path.len() - 1].iter().filter(|n| path[..out].contains(n)).count();
        assert!(shared < 3, "{shared}");
        assert_eq!(net.trail_share(&path), 1.0);
    }
}
