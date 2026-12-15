# parcours

Petit logiciel de bureau (Rust + egui) pour créer des entraînements de course à pied
et les déposer directement sur une montre Garmin (prévu pour une Instinct 2 Solar),
sans passer par Garmin Connect.

![Aperçu](docs/apercu.png)

## Fonctionnalités

- Étapes : échauffement, course, récupération, repos, retour au calme.
- Durée : temps, distance ou bouton Lap.
- Cible : libre, allure (min/km), vitesse (km/h), zone cardio ou plage de FC.
- Répétitions (imbriquables) pour le fractionné.
- Estimation de la durée et de la distance totales.
- Sauvegarde automatique de la bibliothèque (`<données utilisateur>/parcours/bibliotheque.json`).
- Export au format FIT « workout ».

## Utilisation

```bash
cargo run --release
```

1. Branche la montre (elle apparaît comme une clé USB).
2. Clique sur **Détecter la montre** (ou saisis le chemin `…/GARMIN/NewFiles`).
3. Clique sur **Exporter en .fit**, puis éjecte la montre : elle importe le fichier
   dans `GARMIN/Workouts` et l'entraînement apparaît dans le menu Entraînements.

## Structure

- `src/model.rs` : modèle d'entraînement.
- `src/fit.rs` : encodeur FIT minimal (`file_id`, `workout`, `workout_step`).
- `src/storage.rs` : sauvegarde JSON, détection de la montre, export.
- `src/app.rs` : interface.
- `examples/dump.rs` : affiche le contenu d'un fichier `.fit` (`cargo run --example dump -- fichier.fit`).
