//! Lecture et écriture de fichiers GPX.

use crate::route::{Point, Pos, Track};
use std::fmt::Write;

/// Nom (s'il y en a un) et points du tracé, ou à défaut de l'itinéraire, d'un fichier GPX.
pub fn parse(text: &str) -> Result<(Option<String>, Vec<Point>), String> {
    let doc = roxmltree::Document::parse(text.trim_start_matches('\u{feff}')).map_err(|e| format!("GPX illisible : {e}"))?;
    let read = |tag: &str| -> Vec<Point> {
        let nodes = doc.descendants().filter(|n| n.tag_name().name() == tag);
        let mut points: Vec<Point> = nodes
            .filter_map(|n| {
                let coord = |name, max: f64| n.attribute(name)?.trim().parse::<f64>().ok().filter(|v| v.abs() <= max);
                let ele = n.children().find(|c| c.tag_name().name() == "ele").and_then(|c| c.text());
                Some(Point {
                    pos: Pos::new(coord("lon", 180.0)?, coord("lat", 90.0)?),
                    ele: ele.and_then(|e| e.trim().parse().ok()).filter(|e: &f32| e.is_finite()),
                })
            })
            .collect();
        points.dedup_by_key(|p| p.pos);
        points
    };
    let mut points = read("trkpt");
    if points.is_empty() {
        points = read("rtept");
    }
    if points.len() < 2 {
        return Err("ce fichier ne contient pas de tracé".into());
    }
    let name = ["trk", "rte", "metadata"].iter().find_map(|tag| {
        let parent = doc.descendants().find(|n| n.tag_name().name() == *tag)?;
        let name = parent.children().find(|c| c.tag_name().name() == "name")?.text()?.trim();
        (!name.is_empty()).then(|| name.to_string())
    });
    Ok((name, points))
}

pub fn write(name: &str, track: &Track) -> String {
    let name = name.replace('&', "&amp;").replace('<', "&lt;").replace('>', "&gt;");
    let mut out = format!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n\
         <gpx version=\"1.1\" creator=\"Parcours\" xmlns=\"http://www.topografix.com/GPX/1/1\">\n\
         <metadata><name>{name}</name></metadata>\n<trk><name>{name}</name><trkseg>\n"
    );
    let mut last = None;
    for p in &track.points {
        if last.replace(p.pos) == Some(p.pos) {
            continue;
        }
        let _ = write!(out, "<trkpt lat=\"{:.6}\" lon=\"{:.6}\">", p.pos.lat(), p.pos.lon());
        if let Some(ele) = p.ele {
            let _ = write!(out, "<ele>{ele:.1}</ele>");
        }
        out.push_str("</trkpt>\n");
    }
    out.push_str("</trkseg></trk>\n</gpx>\n");
    out
}

/// Nom de fichier proposé à l'export (les accents sont conservés).
pub fn file_name(name: &str) -> String {
    let safe: String = name.trim().chars().map(|c| if c.is_alphanumeric() || "-_ ".contains(c) { c } else { '_' }).collect();
    format!("{}.gpx", if safe.is_empty() { "trace" } else { &safe })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::route::{Legs, Route};

    #[test]
    fn roundtrip() {
        let points = vec![
            Point { pos: Pos::new(7.02, 48.04), ele: Some(1200.5) },
            Point { pos: Pos::new(7.021, 48.041), ele: None },
            Point { pos: Pos::new(-0.5, 48.05), ele: Some(-2.0) },
        ];
        let mut legs = Legs::new();
        let route = Route::import("Crête & <lac>", &points, &mut legs);
        let (name, read) = parse(&write(&route.name, &route.track(&legs))).unwrap();
        assert_eq!(name.as_deref(), Some("Crête & <lac>"));
        assert_eq!(read, points);
    }

    #[test]
    fn route_points_and_errors() {
        let rte = r#"<gpx><rte><rtept lat="48" lon="2"/><rtept lat="48.1" lon="2"/><rtept lat="x" lon="2"/></rte></gpx>"#;
        assert_eq!(parse(rte).unwrap().1.len(), 2);
        assert!(parse("<gpx/>").is_err());
        assert!(parse("pas du xml").is_err());
        assert!(parse(r#"<gpx><trk><trkseg><trkpt lat="999" lon="2"/></trkseg></trk></gpx>"#).is_err());
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name("Forêt / 12 km"), "Forêt _ 12 km.gpx");
        assert_eq!(file_name("  "), "trace.gpx");
    }
}
