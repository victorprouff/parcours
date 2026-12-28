# parcours

Petit logiciel de bureau (Rust + egui) pour créer des entraînements de course à pied
et de musculation au poids du corps, et les déposer directement sur une montre Garmin
(testé avec une Instinct 2 Solar), sans passer par Garmin Connect.

![Aperçu](docs/apercu.png)

## Fonctionnalités

- Étapes : échauffement, course, récupération, repos, retour au calme.
- Durée : temps, distance ou bouton Lap.
- Cible : libre, allure (min/km), vitesse (km/h), zone cardio ou plage de FC.
- Répétitions (imbriquables) pour le fractionné.
- Glisser-déposer (poignée ☰) pour réordonner les étapes, les mettre dans une répétition ou les en sortir.
- Sélection multiple (cases à cocher) pour déplacer (en glissant l'un des éléments cochés), dupliquer ou supprimer plusieurs étapes d'un coup.
- Annuler / rétablir dans l'éditeur : Ctrl+Z et Ctrl+Maj+Z ou Ctrl+Y (Cmd sur macOS).
- Musculation : exercices au poids du corps, en répétitions ou au temps, avec séries et repos.
- Modèles : enregistre un entraînement comme modèle pour le recréer en un clic
  (un modèle « Renforcement » est fourni).
- Estimation de la durée et de la distance totales.
- Sauvegarde automatique de la bibliothèque (`<données utilisateur>/parcours/bibliotheque.json`).
- Export au format FIT « workout ».
- Panneau « Sur la montre » : liste des entraînements présents sur la montre,
  modification (l'ancienne version est remplacée à l'export) et suppression.

## Installation

Télécharge l'archive de ton système depuis la page
[Releases](https://github.com/victorprouff/parcours/releases/latest).

### Linux

```bash
tar xzf parcours-*-linux-x86_64.tar.gz
cd parcours-*-linux-x86_64
./install.sh
```

Parcours apparaît ensuite dans le menu des applications. L'installation se fait
dans ton dossier personnel (`~/.local`), sans droits administrateur.
Pour désinstaller : `./install.sh --desinstaller` (ta bibliothèque est conservée).

### macOS

1. Décompresse `Parcours-*-macos.zip` et glisse **Parcours** dans **Applications**.
2. Au premier lancement, macOS bloque l'application car elle n'est pas signée par
   un développeur Apple : ouvre **Réglages Système › Confidentialité et sécurité**,
   puis clique sur **Ouvrir quand même** en bas de la page.
   (Ou, dans un terminal : `xattr -dr com.apple.quarantine /Applications/Parcours.app`.)

### Depuis les sources

Il faut [Rust](https://rustup.rs). Sur Linux : `packaging/linux/install.sh` compile
et installe. Sur macOS : `packaging/macos/build-app.sh` construit
`target/macos/Parcours.app`, à glisser dans Applications.

## Utilisation

1. Branche la montre (elle apparaît comme une clé USB).
2. Clique sur **Détecter la montre** (ou saisis le chemin `…/GARMIN/NewFiles`).
3. Clique sur **Exporter en .fit**, puis éjecte la montre : elle importe le fichier
   dans `GARMIN/Workouts` et l'entraînement apparaît dans le menu Entraînements.

## Publier une version

Mets à jour `version` dans `Cargo.toml` et fusionne sur `main`, puis pose le tag
du même numéro sur `main` à jour (sinon la publication est refusée) :

```bash
git switch main && git pull
git tag v0.1.0
git push origin v0.1.0
```

Le workflow `.github/workflows/publication.yml` construit l'archive Linux et
l'application macOS (Intel et Apple Silicon), et les attache à une Release GitHub.

## Structure

- `src/model.rs` : modèle d'entraînement.
- `src/exercise.rs` : exercices de musculation (codes du catalogue Garmin).
- `src/fit.rs` : encodeur FIT minimal, calqué sur les fichiers de Garmin Connect
  (la montre ignore les autres).
- `src/watch.rs` : lecture des entraînements présents sur la montre.
- `src/storage.rs` : sauvegarde JSON, détection de la montre, export.
- `src/history.rs` : historique d'annulation de l'éditeur.
- `src/app.rs` : interface.
- `packaging/` : installation Linux et paquet macOS ; `assets/` : icône.
- `examples/dump.rs` : affiche le contenu d'un fichier `.fit` (`cargo run --example dump -- fichier.fit`).
