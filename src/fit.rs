//! Encodeur minimal de fichiers FIT « workout » (entraînements Garmin).
//!
//! Référence : FIT SDK (messages `file_id`, `workout`, `workout_step`, `exercise_title`).

use crate::exercise::Exercise;
use crate::model::{Duration, Intensity, Node, Sport, Step, Target, Workout};
use std::time::{SystemTime, UNIX_EPOCH};

/// Secondes entre l'époque Unix et l'époque FIT (31/12/1989 00:00 UTC).
const FIT_EPOCH_OFFSET: u64 = 631_065_600;
/// On imite les fichiers produits par Garmin Connect, seuls acceptés par la montre :
/// protocole 1.0, profil 21.194, fabricant Garmin, produit « connect ».
const PROTOCOL_VERSION: u8 = 0x10;
const PROFILE_VERSION: u16 = 21194;
const MANUFACTURER_GARMIN: u16 = 1;
const PRODUCT_CONNECT: u16 = 65534;
const SOFTWARE_VERSION: u16 = 2603;

const MESG_FILE_ID: u16 = 0;
const MESG_FILE_CREATOR: u16 = 49;
const MESG_WORKOUT: u16 = 26;
const MESG_WORKOUT_STEP: u16 = 27;
const MESG_EXERCISE_TITLE: u16 = 264;

const FILE_TYPE_WORKOUT: u8 = 5;
pub const SPORT_RUNNING: u8 = 1;
pub const SPORT_TRAINING: u8 = 10;
const SUB_SPORT_GENERIC: u8 = 0;
pub const SUB_SPORT_STRENGTH: u8 = 20;
const CAPABILITIES_TCX: u32 = 0x20;

const DURATION_TIME: u8 = 0;
const DURATION_DISTANCE: u8 = 1;
const DURATION_OPEN: u8 = 5;
const DURATION_REPEAT_UNTIL_STEPS_CMPLT: u8 = 6;
const DURATION_REPS: u8 = 29;

const TARGET_SPEED: u8 = 0;
const TARGET_HEART_RATE: u8 = 1;
const TARGET_OPEN: u8 = 2;

const U32_INVALID: u32 = 0xFFFF_FFFF;

pub const NAME_SIZE: usize = 32;

pub enum Value {
    Enum(u8),
    U8(u8),
    U16(u16),
    U32(u32),
    I32(i32),
    U32z(u32),
    Str(String, usize),
}

impl Value {
    fn base_type(&self) -> (u8, u8) {
        match self {
            Value::Enum(_) => (0x00, 1),
            Value::U8(_) => (0x02, 1),
            Value::U16(_) => (0x84, 2),
            Value::U32(_) => (0x86, 4),
            Value::I32(_) => (0x85, 4),
            Value::U32z(_) => (0x8C, 4),
            Value::Str(_, size) => (0x07, *size as u8),
        }
    }

    fn write(&self, out: &mut Vec<u8>) {
        match self {
            Value::Enum(v) | Value::U8(v) => out.push(*v),
            Value::U16(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::U32(v) | Value::U32z(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::I32(v) => out.extend_from_slice(&v.to_le_bytes()),
            Value::Str(s, size) => {
                let bytes = truncate_utf8(s, size - 1);
                out.extend_from_slice(bytes);
                out.resize(out.len() + size - bytes.len(), 0);
            }
        }
    }
}

/// Tronque à `max` octets sans couper un caractère UTF-8.
fn truncate_utf8(s: &str, max: usize) -> &[u8] {
    let mut end = s.len().min(max);
    while !s.is_char_boundary(end) {
        end -= 1;
    }
    &s.as_bytes()[..end]
}

pub fn crc16(data: &[u8]) -> u16 {
    const TABLE: [u16; 16] = [
        0x0000, 0xCC01, 0xD801, 0x1400, 0xF001, 0x3C00, 0x2800, 0xE401, 0xA001, 0x6C00, 0x7800,
        0xB401, 0x5000, 0x9C01, 0x8801, 0x4400,
    ];
    let mut crc = 0u16;
    for &byte in data {
        for nibble in [byte & 0x0F, byte >> 4] {
            let tmp = TABLE[(crc & 0x0F) as usize];
            crc = (crc >> 4) & 0x0FFF;
            crc ^= tmp ^ TABLE[nibble as usize];
        }
    }
    crc
}

#[derive(Default)]
pub struct FitWriter {
    records: Vec<u8>,
    /// Dernière définition écrite.
    definition: Vec<u8>,
}

impl FitWriter {
    /// Écrit un message de définition (type local 0) suivi du message de données.
    pub fn message(&mut self, global: u16, fields: &[(u8, Value)]) {
        self.definition.clear();
        self.repeated(global, fields);
    }

    /// Comme `message`, mais n'écrit la définition que si elle change : pour les longues suites
    /// de messages identiques.
    pub fn repeated(&mut self, global: u16, fields: &[(u8, Value)]) {
        let mut r = Vec::new();
        r.extend_from_slice(&[0x40, 0, 0]); // en-tête définition, réservé, little endian
        r.extend_from_slice(&global.to_le_bytes());
        r.push(fields.len() as u8);
        for (num, value) in fields {
            let (base, size) = value.base_type();
            r.extend_from_slice(&[*num, size, base]);
        }
        if r != self.definition {
            self.records.extend_from_slice(&r);
            self.definition = r;
        }
        let r = &mut self.records;
        r.push(0x00); // en-tête données, type local 0
        for (_, value) in fields {
            value.write(r);
        }
    }

    /// Écrit l'identité du fichier et renvoie sa date de création (époque FIT).
    pub fn file_header(&mut self, file_type: u8, created: SystemTime) -> u32 {
        let unix = created.duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        let fit_time = unix.saturating_sub(FIT_EPOCH_OFFSET) as u32;
        self.message(
            MESG_FILE_ID,
            &[
                (0, Value::Enum(file_type)),
                (1, Value::U16(MANUFACTURER_GARMIN)),
                (2, Value::U16(PRODUCT_CONNECT)),
                (3, Value::U32z(fit_time.max(1))),
                (4, Value::U32(fit_time)),
            ],
        );
        self.message(MESG_FILE_CREATOR, &[(0, Value::U16(SOFTWARE_VERSION)), (1, Value::U8(0))]);
        fit_time
    }

    pub fn finish(self) -> Vec<u8> {
        let mut out = Vec::with_capacity(self.records.len() + 16);
        out.push(14);
        out.push(PROTOCOL_VERSION);
        out.extend_from_slice(&PROFILE_VERSION.to_le_bytes());
        out.extend_from_slice(&(self.records.len() as u32).to_le_bytes());
        out.extend_from_slice(b".FIT");
        let header_crc = crc16(&out);
        out.extend_from_slice(&header_crc.to_le_bytes());
        out.extend_from_slice(&self.records);
        let crc = crc16(&out);
        out.extend_from_slice(&crc.to_le_bytes());
        out
    }
}

enum FlatStep<'a> {
    Step(&'a Step),
    Repeat { from: u16, times: u32 },
}

fn flatten<'a>(nodes: &'a [Node], out: &mut Vec<FlatStep<'a>>) {
    for node in nodes {
        match node {
            Node::Step(s) => out.push(FlatStep::Step(s)),
            Node::Repeat(r) => {
                let from = out.len();
                flatten(&r.children, out);
                if out.len() > from {
                    out.push(FlatStep::Repeat { from: from as u16, times: r.times.max(1) });
                }
            }
        }
    }
}

fn intensity_code(i: Intensity) -> u8 {
    match i {
        Intensity::Active => 0,
        Intensity::Rest => 1,
        Intensity::Warmup => 2,
        Intensity::Cooldown => 3,
        Intensity::Recovery => 4,
    }
}

/// Convertit une allure (s/km) en vitesse FIT (mm/s).
fn pace_to_mms(sec_per_km: u32) -> u32 {
    if sec_per_km == 0 { 0 } else { (1_000_000.0 / sec_per_km as f64).round() as u32 }
}

fn kmh_to_mms(kmh: f32) -> u32 {
    (kmh as f64 / 3.6 * 1000.0).round() as u32
}

fn step_fields(index: u16, step: &FlatStep) -> Vec<(u8, Value)> {
    let mut f = vec![(254, Value::U16(index))];
    match step {
        FlatStep::Step(s) => {
            let title = s.title();
            if !title.is_empty() {
                f.push((0, Value::Str(title, NAME_SIZE)));
            }
            let (dur_type, dur_value) = match s.duration {
                Duration::Time { seconds } => (DURATION_TIME, seconds * 1000),
                Duration::Distance { meters } => (DURATION_DISTANCE, meters * 100),
                Duration::LapButton => (DURATION_OPEN, U32_INVALID),
                Duration::Reps { count } => (DURATION_REPS, count),
            };
            let (tgt_type, tgt_value, low, high) = match s.target {
                Target::Open => (TARGET_OPEN, 0, U32_INVALID, U32_INVALID),
                Target::Pace { fast, slow } => {
                    (TARGET_SPEED, 0, pace_to_mms(slow.max(fast)), pace_to_mms(fast.min(slow)))
                }
                Target::Speed { min, max } => {
                    (TARGET_SPEED, 0, kmh_to_mms(min.min(max)), kmh_to_mms(max.max(min)))
                }
                Target::HrZone { zone } => (TARGET_HEART_RATE, zone.clamp(1, 5) as u32, U32_INVALID, U32_INVALID),
                // Les bpm personnalisés sont décalés de 100 (0-100 = % FC max).
                Target::HrRange { low, high } => {
                    (TARGET_HEART_RATE, 0, low.min(high) as u32 + 100, high.max(low) as u32 + 100)
                }
            };
            f.extend([
                (1, Value::Enum(dur_type)),
                (2, Value::U32(dur_value)),
                (3, Value::Enum(tgt_type)),
                (4, Value::U32(tgt_value)),
                (5, Value::U32(low)),
                (6, Value::U32(high)),
                (7, Value::Enum(intensity_code(s.intensity))),
            ]);
            if let Some(e) = s.exercise {
                f.extend([(10, Value::U16(e.category)), (11, Value::U16(e.id))]);
            }
        }
        FlatStep::Repeat { from, times } => {
            f.extend([
                (1, Value::Enum(DURATION_REPEAT_UNTIL_STEPS_CMPLT)),
                (2, Value::U32(*from as u32)),
                (4, Value::U32(*times)),
            ]);
        }
    }
    f
}

/// Nom à afficher pour chaque exercice utilisé. La montre n'accepte qu'un nom par
/// exercice : le premier rencontré l'emporte.
fn exercise_titles(steps: &[FlatStep]) -> Vec<(Exercise, String)> {
    let mut titles: Vec<(Exercise, String)> = Vec::new();
    for step in steps {
        if let FlatStep::Step(s) = step
            && let Some(e) = s.exercise
            && titles.iter().all(|(known, _)| *known != e)
        {
            titles.push((e, s.title()));
        }
    }
    titles
}

pub fn encode_workout(workout: &Workout, created: SystemTime) -> Vec<u8> {
    let mut steps = Vec::new();
    flatten(&workout.nodes, &mut steps);

    let (sport, sub_sport) = match workout.sport {
        Sport::Running => (SPORT_RUNNING, SUB_SPORT_GENERIC),
        Sport::Strength => (SPORT_TRAINING, SUB_SPORT_STRENGTH),
    };

    let mut w = FitWriter::default();
    w.file_header(FILE_TYPE_WORKOUT, created);
    w.message(
        MESG_WORKOUT,
        &[
            (4, Value::Enum(sport)),
            (11, Value::Enum(sub_sport)),
            (5, Value::U32z(CAPABILITIES_TCX)),
            (6, Value::U16(steps.len() as u16)),
            (8, Value::Str(workout.name.clone(), NAME_SIZE)),
            (254, Value::U16(0)),
        ],
    );
    for (i, step) in steps.iter().enumerate() {
        w.message(MESG_WORKOUT_STEP, &step_fields(i as u16, step));
    }
    // Table des noms d'exercices, après les étapes : sans elle, certaines montres
    // n'affichent que « Go ».
    for (i, (e, title)) in exercise_titles(&steps).into_iter().enumerate() {
        w.message(
            MESG_EXERCISE_TITLE,
            &[
                (254, Value::U16(i as u16)),
                (0, Value::U16(e.category)),
                (1, Value::U16(e.id)),
                (2, Value::Str(title, NAME_SIZE)),
            ],
        );
    }
    w.finish()
}

/// Nom de fichier sûr dérivé du nom de l'entraînement.
pub fn file_name(workout: &Workout) -> String {
    format!("{}.fit", safe_name(&workout.name).unwrap_or("entrainement".into()))
}

/// Remplace ce que la montre pourrait refuser dans un nom de fichier. `None` s'il ne reste rien.
pub fn safe_name(name: &str) -> Option<String> {
    let base: String =
        name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' { c } else { '_' }).collect();
    let base = base.trim_matches('_');
    (!base.is_empty()).then(|| base.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::model::Repeat;
    use fitparser::profile::MesgNum;
    use fitparser::Value as V;

    fn field(rec: &fitparser::FitDataRecord, name: &str) -> V {
        rec.fields()
            .iter()
            .find(|f| f.name() == name)
            .unwrap_or_else(|| panic!("champ {name} absent"))
            .value()
            .clone()
    }

    #[test]
    fn crc_known_value() {
        assert_eq!(crc16(b"123456789"), 0xBB3D);
    }

    #[test]
    fn example_roundtrip() {
        let bytes = encode_workout(&Workout::example(), SystemTime::now());
        let records = fitparser::from_bytes(&bytes).expect("FIT valide");

        // La montre ignore les fichiers qui ne ressemblent pas à ceux de Garmin Connect.
        assert_eq!(bytes[1], 0x10);
        let file_id = records.iter().find(|r| r.kind() == MesgNum::FileId).unwrap();
        assert_eq!(field(file_id, "manufacturer"), V::String("garmin".into()));
        assert_eq!(field(file_id, "garmin_product"), V::String("connect".into()));
        assert!(records.iter().any(|r| r.kind() == MesgNum::FileCreator));

        let steps: Vec<_> = records.iter().filter(|r| r.kind() == MesgNum::WorkoutStep).collect();
        // échauffement, 400m, récup, répétition, retour au calme
        assert_eq!(steps.len(), 5);

        let workout = records.iter().find(|r| r.kind() == MesgNum::Workout).unwrap();
        assert_eq!(field(workout, "wkt_name"), V::String("Fractionné 10x400".into()));
        assert_eq!(field(workout, "num_valid_steps"), V::UInt16(5));

        let repeat = steps[3];
        assert_eq!(field(repeat, "duration_type"), V::String("repeat_until_steps_cmplt".into()));
        assert_eq!(field(repeat, "duration_step"), V::UInt32(1));
        assert_eq!(field(repeat, "repeat_steps"), V::UInt32(10));

        let fast = steps[1];
        assert_eq!(field(fast, "duration_distance"), V::Float64(400.0));
        assert_eq!(field(fast, "target_type"), V::String("speed".into()));
    }

    #[test]
    fn strength_file() {
        let mut w = Workout::new_strength("Muscu");
        w.nodes.push(Node::Step(Step::strength(Exercise::SQUAT, Duration::Reps { count: 5 })));
        let records = fitparser::from_bytes(&encode_workout(&w, SystemTime::now())).expect("FIT valide");

        let workout = records.iter().find(|r| r.kind() == MesgNum::Workout).unwrap();
        assert_eq!(field(workout, "sport"), V::String("training".into()));
        assert_eq!(field(workout, "sub_sport"), V::String("strength_training".into()));

        let squat = records.iter().find(|r| r.kind() == MesgNum::WorkoutStep).unwrap();
        assert_eq!(field(squat, "duration_type"), V::String("reps".into()));
        assert_eq!(field(squat, "duration_reps"), V::UInt32(12));
        assert_eq!(field(squat, "exercise_category"), V::String("squat".into()));

        // Un seul nom pour les deux étapes de squats, placé après les étapes.
        let titles: Vec<_> = records.iter().filter(|r| r.kind() == MesgNum::ExerciseTitle).collect();
        assert_eq!(titles.len(), 1);
        assert_eq!(field(titles[0], "wkt_step_name"), V::String("Squats".into()));
        assert_eq!(records.last().unwrap().kind(), MesgNum::ExerciseTitle);
    }

    #[test]
    fn nested_repeats_indices() {
        let s = |i| Node::Step(Step::new(i, Duration::LapButton, Target::Open));
        let w = Workout {
            id: 0,
            name: "x".into(),
            sport: Sport::Running,
            nodes: vec![
                s(Intensity::Warmup),
                Node::Repeat(Repeat {
                    times: 3,
                    children: vec![
                        Node::Repeat(Repeat { times: 2, children: vec![s(Intensity::Active), s(Intensity::Rest)] }),
                        s(Intensity::Recovery),
                    ],
                }),
                Node::Repeat(Repeat { times: 4, children: vec![] }),
            ],
            watch_file: None,
        };
        let mut flat = Vec::new();
        flatten(&w.nodes, &mut flat);
        let repeats: Vec<_> = flat
            .iter()
            .filter_map(|f| match f { FlatStep::Repeat { from, times } => Some((*from, *times)), _ => None })
            .collect();
        assert_eq!(flat.len(), 6);
        assert_eq!(repeats, vec![(1, 2), (1, 3)]);
    }

    #[test]
    fn file_names() {
        assert_eq!(file_name(&Workout::new("Fractionné 10x400")), "Fractionn__10x400.fit");
        assert_eq!(file_name(&Workout::new("  ")), "entrainement.fit");
    }
}
