//! Services en ligne : chemins (BRouter et OpenStreetMap), altitudes et recherche de lieux (IGN).
//! Ces appels bloquent : à lancer dans un autre fil que l'interface.

use crate::course::{Turn, TurnKind};
use crate::generator::{self, Effort, Goal, Proposal};
use crate::network::{Network, Way};
use crate::route::{LegKey, LegKind, Point, Pos, densify};
use serde::Deserialize;
use serde_json::{Value, json};
use std::sync::{Arc, Mutex};
use std::time::Duration;

const ROUTER: &str = "https://brouter.de/brouter";
/// Serveur public de données OpenStreetMap.
const PATHS: &str = "https://overpass-api.de/api/interpreter";
const ELEVATION: &str = "https://data.geopf.fr/altimetrie/1.0/calcul/alti/rest/elevation.json";
const SEARCH: &str = "https://data.geopf.fr/geocodage/search";
/// L'IGN accepte 5000 points par requête.
const ELEVATION_BATCH: usize = 4000;

/// Tronçon à calculer. `points` : géométrie déjà connue, dont il manque des altitudes.
pub struct Job {
    pub key: LegKey,
    pub points: Option<Vec<Point>>,
}

pub struct Place {
    pub name: String,
    pub pos: Pos,
}

fn agent() -> ureq::Agent {
    ureq::Agent::config_builder()
        .timeout_global(Some(Duration::from_secs(40)))
        .http_status_as_error(false)
        .user_agent(concat!("parcours/", env!("CARGO_PKG_VERSION")))
        .build()
        .into()
}

/// Corps de la réponse, ou l'erreur que renvoie le service.
fn body(response: Result<ureq::http::Response<ureq::Body>, ureq::Error>) -> Result<String, String> {
    let mut response = response.map_err(|_| "service injoignable (es-tu connecté à Internet ?)".to_string())?;
    let status = response.status();
    let text = response.body_mut().with_config().limit(64 << 20).read_to_string().map_err(|e| format!("réponse illisible : {e}"))?;
    if status.is_success() {
        Ok(text)
    } else {
        Err(format!("erreur {} : {}", status.as_u16(), text.trim().chars().take(150).collect::<String>()))
    }
}

/// Géométrie d'un tronçon et virages aux carrefours (vides s'il ne suit pas les chemins).
pub fn compute(job: Job) -> Result<(Vec<Point>, Vec<Turn>), String> {
    let ends = [job.key.from, job.key.to].map(|pos| Point { pos, ele: None });
    let (mut points, turns) = match (job.points, job.key.kind) {
        (_, LegKind::Trail) => {
            let (points, turns) = trail(job.key.from, job.key.to)?;
            (densify(&points), turns)
        }
        (Some(points), _) => (points, Vec::new()),
        (None, _) => (densify(&ends), Vec::new()),
    };
    // Sans l'IGN (hors de France, panne), on garde les altitudes, moins fines, de BRouter.
    let only_missing = matches!(job.key.kind, LegKind::Imported(_));
    let _ = fill_elevations(&mut points, only_missing);
    Ok((points, turns))
}

fn trail(from: Pos, to: Pos) -> Result<(Vec<Point>, Vec<Turn>), String> {
    let text = router(&format!("{:.6},{:.6}|{:.6},{:.6}", from.lon(), from.lat(), to.lon(), to.lat()))?;
    parse_trail(&text).ok_or_else(|| UNEXPECTED.into())
}

const UNEXPECTED: &str = "réponse inattendue du calcul de chemins";

/// Limites de la recherche proprement dite, une fois le secteur téléchargé.
const SEARCH_EFFORT: Effort = Effort { time: Duration::from_secs(8), sketches: 6000 };

/// Secteur gardé en mémoire, pour relancer une recherche au même endroit sans le retélécharger.
pub type NetworkCache = Arc<Mutex<Option<Network>>>;

/// Cherche des boucles : télécharge les chemins et le relief du secteur, puis travaille en local.
pub fn find_loops(goal: &Goal, cache: &NetworkCache, mut progress: impl FnMut(f32) -> bool) -> Result<Vec<Proposal>, String> {
    let radius = generator::needed_radius(goal);
    let mut cache = cache.lock().map_err(|_| "erreur interne")?;
    let known = cache.as_ref().is_some_and(|n| n.center.distance(goal.start) + radius <= n.radius + 100.0);
    if !known {
        *cache = Some(download_network(goal.start, radius, &mut progress)?);
    }
    let net = cache.as_ref().ok_or("erreur interne")?;
    let refine = |points: &mut [Point]| {
        let _ = fill_elevations(points, false);
    };
    generator::generate(goal, net, SEARCH_EFFORT, refine, |p| progress(0.4 + 0.6 * p))
}

fn download_network(center: Pos, radius: f64, progress: &mut impl FnMut(f32) -> bool) -> Result<Network, String> {
    #[derive(Deserialize)]
    struct Answer {
        elements: Vec<Way>,
    }
    let mut step = |p| if progress(p) { Ok(()) } else { Err("arrêtée.".to_string()) };
    step(0.02)?;
    let (a, b) = (center.offset(-radius, -radius), center.offset(radius, radius));
    let query = format!(
        "[out:json][timeout:25];way[highway][area!=yes]({:.5},{:.5},{:.5},{:.5});out body geom qt;",
        a.lat(),
        a.lon(),
        b.lat(),
        b.lon()
    );
    let ask = || body(agent().post(PATHS).send_form([("data", query.as_str())]));
    let text = ask().or_else(|_| {
        // Serveur public parfois débordé : une seconde chance suffit en général.
        std::thread::sleep(Duration::from_secs(5));
        ask()
    });
    let text = text.map_err(|e| format!("téléchargement des chemins : {e}"))?;
    let answer: Answer = serde_json::from_str(&text).map_err(|_| "téléchargement des chemins : réponse inattendue")?;
    let mut net = Network::new(center, radius, &answer.elements);
    if net.len() == 0 {
        return Err("aucun chemin dans ce secteur".into());
    }
    step(0.1)?;

    // Trois demandes à la fois : l'IGN en accepte cinq par seconde.
    let mut points = net.points();
    let total = points.len().div_ceil(ELEVATION_BATCH);
    for (i, group) in points.chunks_mut(3 * ELEVATION_BATCH).enumerate() {
        std::thread::scope(|scope| {
            let tasks: Vec<_> =
                group.chunks_mut(ELEVATION_BATCH).map(|batch| scope.spawn(|| fill_elevations(batch, true))).collect();
            tasks.into_iter().try_for_each(|t| t.join().unwrap_or(Err("erreur interne".into())))
        })
        .map_err(|e| format!("téléchargement du relief : {e}"))?;
        step(0.1 + 0.3 * (3 * (i + 1)).min(total) as f32 / total as f32)?;
    }
    net.set_elevations(&points);
    if net.has_elevations() { Ok(net) } else { Err("relief indisponible ici : la recherche ne marche qu'en France".into()) }
}

/// Pauses avant de redemander un calcul quand le serveur public se dit débordé.
const RETRY_PAUSES: [Duration; 2] = [Duration::from_secs(8), Duration::from_secs(15)];

fn router(lonlats: &str) -> Result<String, String> {
    let mut pauses = RETRY_PAUSES.iter();
    loop {
        match router_once(lonlats) {
            Err(e) if is_busy(&e) => match pauses.next() {
                Some(pause) => std::thread::sleep(*pause),
                None => return Err("le serveur de calcul de chemins est débordé. Réessaie dans quelques minutes.".into()),
            },
            Err(e) => return Err(explain(e)),
            Ok(text) => return Ok(text),
        }
    }
}

/// « Please, retry later! » (trop de demandes) ou calcul interrompu au profit d'un autre.
fn is_busy(error: &str) -> bool {
    error.contains("retry later") || error.contains("watchdog") || error.contains("erreur 429") || error.contains("erreur 503")
}

fn router_once(lonlats: &str) -> Result<String, String> {
    let request = agent()
        .get(ROUTER)
        .query("lonlats", lonlats)
        .query("profile", "hiking-mountain")
        .query("alternativeidx", "0")
        .query("format", "geojson")
        // Demande les indications de virage.
        .query("timode", "2");
    body(request.call())
}

fn explain(error: String) -> String {
    if error.contains("not mapped") || error.contains("not found") {
        "aucun chemin connu près de l'un des points. Rapproche-le d'un sentier, ou passe en ligne droite.".into()
    } else {
        format!("calcul de chemins : {error}")
    }
}

fn parse_trail(text: &str) -> Option<(Vec<Point>, Vec<Turn>)> {
    let json: Value = serde_json::from_str(text).ok()?;
    let coords = json["features"][0]["geometry"]["coordinates"].as_array()?;
    let points: Option<Vec<Point>> = coords
        .iter()
        .map(|c| Some(Point { pos: Pos::new(c[0].as_f64()?, c[1].as_f64()?), ele: c[2].as_f64().map(|e| e as f32) }))
        .collect();
    let points = points.filter(|p| !p.is_empty())?;
    let hints = json["features"][0]["properties"]["voicehints"].as_array();
    let turns = hints.into_iter().flatten().filter_map(|h| parse_turn(h, &points)).collect();
    Some((points, turns))
}

/// Indication de BRouter : index du point, code, sortie de rond-point, distance, angle.
fn parse_turn(hint: &Value, points: &[Point]) -> Option<Turn> {
    let angle = hint[4].as_f64().unwrap_or(0.0);
    let kind = match hint[1].as_i64()? {
        2 => TurnKind::Left,
        3 => TurnKind::SlightLeft,
        4 => TurnKind::SharpLeft,
        5 => TurnKind::Right,
        6 => TurnKind::SlightRight,
        7 => TurnKind::SharpRight,
        8 | 17 => TurnKind::KeepLeft,
        9 | 18 => TurnKind::KeepRight,
        10 | 11 | 15 => TurnKind::UTurn,
        13 | 14 => TurnKind::from_angle(angle),
        _ => return None,
    };
    let pos = points.get(hint[0].as_u64()? as usize)?.pos;
    Some(Turn { pos, kind, angle: angle as f32 })
}

fn fill_elevations(points: &mut [Point], only_missing: bool) -> Result<(), String> {
    let mut targets: Vec<&mut Point> = points.iter_mut().filter(|p| !only_missing || p.ele.is_none()).collect();
    for batch in targets.chunks_mut(ELEVATION_BATCH) {
        let join = |f: fn(Pos) -> f64| batch.iter().map(|p| format!("{:.6}", f(p.pos))).collect::<Vec<_>>().join("|");
        let request = json!({
            "lon": join(Pos::lon), "lat": join(Pos::lat), "resource": "ign_rge_alti_wld",
            "delimiter": "|", "indent": "false", "measures": "false", "zonly": "true",
        });
        let text = body(agent().post(ELEVATION).send_json(&request))?;
        let elevations = parse_elevations(&text).filter(|e| e.len() == batch.len()).ok_or("réponse inattendue de l'IGN")?;
        // Tout ou rien par lot : mélanger deux sources créerait de fausses marches.
        if only_missing || elevations.iter().all(Option::is_some) {
            for (p, ele) in batch.iter_mut().zip(elevations) {
                p.ele = ele;
            }
        }
    }
    Ok(())
}

/// Altitudes de l'IGN ; -99999 signale un point sans donnée.
fn parse_elevations(text: &str) -> Option<Vec<Option<f32>>> {
    let json: Value = serde_json::from_str(text).ok()?;
    let list = json["elevations"].as_array()?;
    Some(list.iter().map(|e| e.as_f64().filter(|&e| e > -1000.0).map(|e| e as f32)).collect())
}

/// Cherche un lieu (forêt, sommet, commune…) ou, à défaut ou si la recherche commence par un
/// numéro, une adresse.
pub fn search(query: &str) -> Result<Vec<Place>, String> {
    if !query.starts_with(|c: char| c.is_ascii_digit()) {
        let places = search_index(query, "poi")?;
        if !places.is_empty() {
            return Ok(places);
        }
    }
    search_index(query, "address")
}

fn search_index(query: &str, index: &str) -> Result<Vec<Place>, String> {
    let request = agent().get(SEARCH).query("q", query).query("limit", "6").query("index", index);
    let text = body(request.call())?;
    let json: Value = serde_json::from_str(&text).map_err(|e| format!("réponse illisible : {e}"))?;
    let features = json["features"].as_array().ok_or("réponse inattendue")?;
    Ok(features.iter().filter_map(parse_place).collect())
}

fn parse_place(feature: &Value) -> Option<Place> {
    let coords = &feature["geometry"]["coordinates"];
    let p = &feature["properties"];
    // Selon le type de lieu, l'IGN renvoie un texte ou une liste de textes.
    let text = |v: &Value| v.as_str().or_else(|| v[0].as_str()).map(str::to_string);
    let name = text(&p["label"]).or_else(|| {
        let name = text(&p["name"])?;
        let details: Vec<String> =
            [&p["category"], &p["postcode"], &p["city"]].into_iter().filter_map(text).filter(|d| *d != name).collect();
        Some(if details.is_empty() { name } else { format!("{name} ({})", details.join(", ")) })
    })?;
    Some(Place { name, pos: Pos::new(coords[0].as_f64()?, coords[1].as_f64()?) })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::generator::{ClimbRange, Size};
    use crate::route::{Legs, Route, climb};

    #[test]
    fn parses_answers() {
        let trail = r#"{"features":[{"geometry":{"coordinates":[[2.6,48.4,118.5],[2.61,48.41]]},
            "properties":{"voicehints":[[1,8,0,168.0,-20],[1,1,0,5.0,0],[9,2,0,5.0,-90]]}}]}"#;
        let (points, turns) = parse_trail(trail).unwrap();
        assert_eq!(turns, [Turn { pos: points[1].pos, kind: TurnKind::KeepLeft, angle: -20.0 }]);
        assert_eq!((points[0].ele, points[1].ele), (Some(118.5), None));
        assert!(parse_trail(r#"{"features":[]}"#).is_none());
        assert_eq!(parse_elevations(r#"{"elevations":[122.51,-99999.0,3]}"#), Some(vec![Some(122.51), None, Some(3.0)]));
        assert!(explain("erreur 400 : to-position not mapped in existing datafile".into()).contains("aucun chemin"));
        assert!(is_busy("erreur 403 : Please, retry later!") && !is_busy("erreur 400 : not mapped"));
        let place = serde_json::from_str(
            r#"{"geometry":{"coordinates":[2.69,48.42]},"properties":{"name":["Fontainebleau"],"category":["administratif"],"postcode":["77300"]}}"#,
        );
        assert_eq!(parse_place(&place.unwrap()).unwrap().name, "Fontainebleau (administratif, 77300)");
    }

    /// De vraies recherches : `cargo test -- --ignored --nocapture`.
    fn check_generator(cache: &NetworkCache, start: Pos, size: Size, climb: ClimbRange) -> Vec<Proposal> {
        let goal = Goal { start, size, climb, pace: 390 };
        let began = std::time::Instant::now();
        let list = find_loops(&goal, cache, |_| true).unwrap();
        println!("{:.0} s de recherche", began.elapsed().as_secs_f32());
        for p in &list {
            let minutes = crate::route::estimated_time(goal.pace, p.meters, p.climb) / 60.0;
            println!("{} | {:.1} km, +{:.0} m, {minutes:.0} min, {:.0} % chemins", p.route.name, p.meters / 1000.0, p.climb, p.trails * 100.0);
            assert!(p.route.is_loop() && p.route.track(&p.legs).complete);
            assert!((p.ratio - 1.0).abs() <= generator::SIZE_TOLERANCE);
        }
        list
    }

    #[test]
    #[ignore]
    fn online_generator_hills() {
        let list = check_generator(&NetworkCache::default(), Pos::new(7.02, 48.04), Size::Meters(15_000.0), ClimbRange::about(800.0));
        assert!((list[0].climb - 800.0).abs() < 120.0);
    }

    #[test]
    #[ignore]
    fn online_generator_limits() {
        let (start, cache) = (Pos::new(7.02, 48.04), NetworkCache::default());
        for climb in [ClimbRange { min: 0.0, max: 600.0 }, ClimbRange { min: 800.0, max: f64::INFINITY }, ClimbRange::between(400.0, 1000.0), ClimbRange::ANY] {
            println!("{climb:?}");
            assert!(check_generator(&cache, start, Size::Meters(15_000.0), climb).iter().all(|p| climb.contains(p.climb)));
        }
    }

    #[test]
    #[ignore]
    fn online_generator_flat() {
        let list = check_generator(&NetworkCache::default(), Pos::new(2.60, 48.40), Size::Meters(15_000.0), ClimbRange::about(300.0));
        assert!((list[0].climb - 300.0).abs() < 45.0);
    }

    /// Interroge les vrais services : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn online() {
        let mut route = Route::new("Hohneck");
        route.push(Pos::new(7.02, 48.04), LegKind::Trail);
        route.push(Pos::new(7.05, 48.05), LegKind::Trail);
        route.push(Pos::new(7.04, 48.03), LegKind::Straight);
        let (mut legs, mut turns) = (Legs::new(), crate::course::Turns::new());
        for key in route.leg_keys() {
            let (points, found) = compute(Job { key, points: None }).unwrap();
            legs.insert(key, points);
            turns.insert(key, found);
        }
        let track = route.track(&legs);
        let c = climb(&track.elevations().expect("altitudes"));
        println!("{:.0} m, +{:.0} -{:.0}, {} points", track.length(), c.up, c.down, track.points.len());
        assert!(track.complete && c.up > 50.0);
        let markers = crate::course::markers(&route, &track, &turns);
        markers.iter().for_each(|m| println!("{:.0} m : {}", track.points[m.at].dist, m.label));
        assert!(markers.len() > 5);
        // Hors de France : altitudes de BRouter.
        let key = LegKey { from: Pos::new(8.2, 46.7), to: Pos::new(8.22, 46.71), kind: LegKind::Trail };
        assert!(compute(Job { key, points: None }).unwrap().0.iter().all(|p| p.ele.is_some()));
        // En mer : message compréhensible.
        let key = LegKey { from: Pos::new(-5.5, 47.5), to: Pos::new(-5.51, 47.5), kind: LegKind::Trail };
        assert!(compute(Job { key, points: None }).unwrap_err().contains("aucun chemin"));
        let places = search("forêt de Fontainebleau").unwrap();
        places.iter().for_each(|p| println!("{}", p.name));
        assert!(!places.is_empty());
    }
}
