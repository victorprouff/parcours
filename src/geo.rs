//! Services en ligne : chemins (BRouter), altitudes et recherche de lieux (IGN).
//! Ces appels bloquent : à lancer dans un autre fil que l'interface.

use crate::route::{LegKey, LegKind, Point, Pos, densify};
use serde_json::{Value, json};
use std::time::Duration;

const ROUTER: &str = "https://brouter.de/brouter";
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
    let text = response.body_mut().read_to_string().map_err(|e| format!("réponse illisible : {e}"))?;
    if status.is_success() {
        Ok(text)
    } else {
        Err(format!("erreur {} : {}", status.as_u16(), text.trim().chars().take(150).collect::<String>()))
    }
}

pub fn compute(job: Job) -> Result<Vec<Point>, String> {
    let ends = [job.key.from, job.key.to].map(|pos| Point { pos, ele: None });
    let mut points = match (job.points, job.key.kind) {
        (Some(points), _) => points,
        (None, LegKind::Trail) => densify(&trail(job.key.from, job.key.to)?),
        (None, _) => densify(&ends),
    };
    // Sans l'IGN (hors de France, panne), on garde les altitudes, moins fines, de BRouter.
    let only_missing = matches!(job.key.kind, LegKind::Imported(_));
    let _ = fill_elevations(&mut points, only_missing);
    Ok(points)
}

fn trail(from: Pos, to: Pos) -> Result<Vec<Point>, String> {
    let lonlats = format!("{:.6},{:.6}|{:.6},{:.6}", from.lon(), from.lat(), to.lon(), to.lat());
    let request = agent()
        .get(ROUTER)
        .query("lonlats", &lonlats)
        .query("profile", "hiking-mountain")
        .query("alternativeidx", "0")
        .query("format", "geojson");
    let text = body(request.call()).map_err(explain)?;
    parse_trail(&text).ok_or_else(|| "réponse inattendue du calcul de chemins".into())
}

fn explain(error: String) -> String {
    if error.contains("not mapped") || error.contains("not found") {
        "aucun chemin connu près de l'un des points. Rapproche-le d'un sentier, ou passe en ligne droite.".into()
    } else {
        format!("calcul de chemins : {error}")
    }
}

fn parse_trail(text: &str) -> Option<Vec<Point>> {
    let json: Value = serde_json::from_str(text).ok()?;
    let coords = json["features"][0]["geometry"]["coordinates"].as_array()?;
    let points: Option<Vec<Point>> = coords
        .iter()
        .map(|c| Some(Point { pos: Pos::new(c[0].as_f64()?, c[1].as_f64()?), ele: c[2].as_f64().map(|e| e as f32) }))
        .collect();
    points.filter(|p| !p.is_empty())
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
    use crate::route::{Legs, Route, climb};

    #[test]
    fn parses_answers() {
        let trail = r#"{"features":[{"geometry":{"coordinates":[[2.6,48.4,118.5],[2.61,48.41]]}}]}"#;
        let points = parse_trail(trail).unwrap();
        assert_eq!((points[0].ele, points[1].ele), (Some(118.5), None));
        assert!(parse_trail(r#"{"features":[]}"#).is_none());
        assert_eq!(parse_elevations(r#"{"elevations":[122.51,-99999.0,3]}"#), Some(vec![Some(122.51), None, Some(3.0)]));
        assert!(explain("erreur 400 : to-position not mapped in existing datafile".into()).contains("aucun chemin"));
        let place = serde_json::from_str(
            r#"{"geometry":{"coordinates":[2.69,48.42]},"properties":{"name":["Fontainebleau"],"category":["administratif"],"postcode":["77300"]}}"#,
        );
        assert_eq!(parse_place(&place.unwrap()).unwrap().name, "Fontainebleau (administratif, 77300)");
    }

    /// Interroge les vrais services : `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn online() {
        let mut route = Route::new("Hohneck");
        route.push(Pos::new(7.02, 48.04), LegKind::Trail);
        route.push(Pos::new(7.05, 48.05), LegKind::Trail);
        route.push(Pos::new(7.04, 48.03), LegKind::Straight);
        let mut legs = Legs::new();
        for key in route.leg_keys() {
            legs.insert(key, compute(Job { key, points: None }).unwrap());
        }
        let track = route.track(&legs);
        let c = climb(&track.elevations().expect("altitudes"));
        println!("{:.0} m, +{:.0} -{:.0}, {} points", track.length(), c.up, c.down, track.points.len());
        assert!(track.complete && c.up > 50.0);
        // Hors de France : altitudes de BRouter.
        let key = LegKey { from: Pos::new(8.2, 46.7), to: Pos::new(8.22, 46.71), kind: LegKind::Trail };
        assert!(compute(Job { key, points: None }).unwrap().iter().all(|p| p.ele.is_some()));
        // En mer : message compréhensible.
        let key = LegKey { from: Pos::new(-5.5, 47.5), to: Pos::new(-5.51, 47.5), kind: LegKind::Trail };
        assert!(compute(Job { key, points: None }).unwrap_err().contains("aucun chemin"));
        let places = search("forêt de Fontainebleau").unwrap();
        places.iter().for_each(|p| println!("{}", p.name));
        assert!(!places.is_empty());
    }
}
