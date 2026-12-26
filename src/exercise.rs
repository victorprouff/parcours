//! Exercices de musculation au poids du corps, tirés du catalogue Garmin (profil FIT).

use serde::{Deserialize, Serialize};

/// Exercice du catalogue Garmin. Peut ne pas figurer dans `CATALOG` s'il vient de la montre.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct Exercise {
    /// `exercise_category` du profil FIT.
    pub category: u16,
    /// `exercise_name` du profil FIT, propre à chaque catégorie.
    pub id: u16,
}

const fn ex(category: u16, id: u16) -> Exercise {
    Exercise { category, id }
}

/// Exercices proposés, avec leur nom français et une courte description.
pub const CATALOG: &[(Exercise, &str, &str)] = &[
    (Exercise::SQUAT, "Squats", "Descendre comme pour s'asseoir, puis remonter"),
    (ex(20, 3), "Squats sautés", "Un squat suivi d'un saut vertical"),
    (ex(28, 20), "Chaise", "Dos au mur, cuisses à l'horizontale, sans bouger"),
    (ex(17, 32), "Fentes", "Un grand pas en avant, descendre, puis revenir"),
    (ex(17, 78), "Fentes marchées", "Des fentes en avançant à chaque pas"),
    (ex(20, 0), "Fentes sautées", "Changer de jambe en sautant"),
    (ex(1, 18), "Mollets", "Monter sur la pointe des pieds"),
    (ex(1, 15), "Mollets sur une jambe", "Monter sur la pointe d'un seul pied"),
    (ex(10, 11), "Pont fessier", "Sur le dos, pieds au sol, monter le bassin"),
    (ex(10, 30), "Pont fessier sur une jambe", "Le pont fessier avec un seul pied au sol"),
    (ex(19, 43), "Planche", "En appui sur les avant-bras, corps droit, sans bouger"),
    (ex(19, 66), "Planche latérale", "La planche de côté, sur un avant-bras"),
    (ex(19, 34), "Mountain climbers", "En position de pompe, ramener les genoux tour à tour"),
    (ex(6, 83), "Crunchs", "Sur le dos, décoller les épaules"),
    (ex(22, 77), "Pompes", "Descendre la poitrine vers le sol, puis pousser"),
    (ex(22, 33), "Pompes sur les genoux", "Des pompes plus faciles, genoux au sol"),
    (ex(29, 0), "Burpees", "Squat, planche, retour en squat, puis saut"),
    (ex(2, 12), "Jumping jacks", "Sauter en écartant bras et jambes"),
    // Pas d'équivalent exact chez Garmin : code de « lateral leap and hop », le plus proche.
    (ex(20, 17), "Sauts dynamiques", "Foulées bondissantes : de grands bonds en avant, d'une jambe sur l'autre"),
    (Exercise::JOG, "Jog", "Course lente, en aisance"),
];

impl Exercise {
    pub const SQUAT: Exercise = ex(28, 61);
    pub const JOG: Exercise = ex(32, 2);

    /// Les huit exercices de renforcement du programme trail, dans l'ordre.
    pub const TRAIL_CIRCUIT: [Exercise; 8] = [
        ex(28, 20), // chaise
        ex(2, 12),  // jumping jacks
        ex(19, 34), // mountain climbers
        ex(19, 43), // planche
        Exercise::SQUAT,
        ex(29, 0),  // burpees
        ex(17, 32), // fentes
        ex(20, 17), // sauts dynamiques
    ];

    /// Nom français, si l'exercice est au catalogue.
    pub fn known_label(self) -> Option<&'static str> {
        CATALOG.iter().find(|(e, ..)| *e == self).map(|(_, label, _)| *label)
    }

    pub fn label(self) -> String {
        self.known_label()
            .map(str::to_string)
            .unwrap_or_else(|| format!("Exercice {}/{}", self.category, self.id))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn catalog_is_consistent() {
        for (i, (e, label, _)) in CATALOG.iter().enumerate() {
            // 32 octets dans le fichier FIT, zéro final compris.
            assert!(label.len() < 32, "{label} trop long");
            assert!(CATALOG[..i].iter().all(|(o, l, _)| o != e && l != label), "{label} en double");
        }
        assert!(Exercise::TRAIL_CIRCUIT.iter().all(|e| e.known_label().is_some()));
    }
}
