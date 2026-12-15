// Affiche le contenu d'un fichier FIT (messages et champs).
fn main() {
    let path = std::env::args().nth(1).expect("chemin du .fit");
    let data = std::fs::read(path).unwrap();
    let mut counts = std::collections::BTreeMap::new();
    for rec in fitparser::from_bytes(&data).unwrap() {
        let k = format!("{:?}", rec.kind());
        let n = counts.entry(k.clone()).or_insert(0);
        *n += 1;
        if *n <= 2 || k == "WorkoutStep" {
            println!("== {k}");
            for f in rec.fields() { println!("   {} = {} {}", f.name(), f.value(), f.units()); }
        }
    }
    println!("{counts:?}");
}
