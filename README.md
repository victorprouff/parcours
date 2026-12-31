# parcours

Petit logiciel de bureau (Rust + egui) pour créer des entraînements de course à pied
et de musculation au poids du corps, et les déposer directement sur une montre Garmin
(testé avec une Instinct 2 Solar), sans passer par Garmin Connect. Il permet aussi de
dessiner des tracés sur une carte, avec leur dénivelé, et de les exporter en GPX.

![Aperçu](docs/apercu.png)

## Fonctionnalités

### Séances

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

### Tracés

![Onglet Tracés](docs/traces.png)

- Carte Plan IGN ou OpenTopoMap, avec recherche de lieux (en France).
- Clic pour ajouter un point : le tracé suit les chemins, ou va en ligne droite.
  Glisser un point ou le tracé pour l'ajuster, clic droit sur un point pour le supprimer.
- Cliquer sur un point existant y fait repasser (boucle, aller-retour).
- Génération de boucles : choisis un départ, une distance ou une durée, et un dénivelé
  (libre, environ, au plus, au moins ou entre deux valeurs),
  et l'app en propose jusqu'à trois, à 10 % près sur la distance ou la durée, à ajuster
  ensuite. Là où le relief manque, elle répète une montée, et prévient si ça ne suffit pas.
- Séance et tracé ensemble : « Créer un tracé » depuis une séance de course cherche une boucle
  de la bonne durée. Les étapes s'affichent en couleurs sur la carte et le profil (d'après tes
  allures par zone), et les deux fichiers sont envoyés sur la montre d'un coup.
- Profil d'altitude lié à la carte : distance, altitude et pente sous la souris.
- Distance, D+, D− et durée estimée (100 m de montée comptent comme 1 km de plat).
- Envoi sur la montre par USB, avec des repères aux bifurcations et aux sommets.
- Panneau « Sur la montre » : voir les tracés présents sur la montre, les modifier (l'envoi
  remplace l'ancienne version) et les supprimer.
- Import et export `.gpx`, annuler / rétablir.
- Sauvegarde automatique (`<données utilisateur>/parcours/traces.json`).

Cet onglet a besoin d'Internet pour la carte et pour calculer un nouveau tronçon. Les points
du tracé sont envoyés à [BRouter](https://brouter.de) (chemins, données OpenStreetMap) et à
l'[IGN](https://geoservices.ign.fr) (altitudes). La génération de boucles télécharge les chemins
du secteur par [Overpass](https://overpass-api.de) et ne marche qu'en France. Hors de France, les altitudes sont celles
de BRouter, moins précises.

### Suivre une séance sur un tracé

![Séance sur un tracé](docs/seance-trace.png)

La montre garde deux fichiers séparés, à lancer l'un après l'autre (essayé sur une Instinct 2) :

1. Ouvre l'activité Course, sans démarrer le chrono.
2. MENU > Entraînement > Entraînements : choisis la séance et lance-la.
3. MENU > Navigation > Parcours : choisis le tracé et lance-le.
4. Démarre le chrono.

## Installation

Télécharge l'archive de ton système depuis la page
[Releases](https://github.com/victorprouff/parcours/releases/latest).

### Linux

Trois formats au choix, pour processeurs x86_64 :

- **Debian, Ubuntu, Mint, Pop!_OS** : télécharge `parcours_*_amd64.deb`, puis
  `sudo apt install ./parcours_*_amd64.deb` (ou double-clique dessus).
  Si tu avais installé Parcours avec `install.sh`, lance d'abord
  `./install.sh --desinstaller` : sinon l'ancienne version reste celle du menu.
- **Toutes distributions, sans installation** : télécharge `Parcours-*-x86_64.AppImage`,
  rends-le exécutable (`chmod +x Parcours-*.AppImage`) et lance-le.
- **Toutes distributions, dans ton dossier personnel** (`~/.local`, sans droits administrateur) :

  ```bash
  tar xzf parcours-*-linux-x86_64.tar.gz
  cd parcours-*-linux-x86_64
  ./install.sh
  ```

  Pour désinstaller : `./install.sh --desinstaller` (ta bibliothèque est conservée).

Il faut une distribution de 2022 ou plus récente (glibc 2.35).

### Windows

Décompresse `Parcours-*-windows-x86_64.zip` et lance **Parcours.exe** : il n'y a rien à
installer. Au premier lancement, Windows peut afficher un avertissement, car
l'application n'est pas signée : clique sur **Informations complémentaires**, puis
**Exécuter quand même**.

### macOS

1. Décompresse `Parcours-*-macos.zip` et glisse **Parcours** dans **Applications**.
2. Au premier lancement, macOS bloque l'application car elle n'est pas signée par
   un développeur Apple : ouvre **Réglages Système › Confidentialité et sécurité**,
   puis clique sur **Ouvrir quand même** en bas de la page.
   (Ou, dans un terminal : `xattr -dr com.apple.quarantine /Applications/Parcours.app`.)

### Depuis les sources

Il faut [Rust](https://rustup.rs). Sur Linux : `packaging/linux/install.sh` compile
et installe. Sur macOS : `packaging/macos/build-app.sh` construit
`target/macos/Parcours.app`, à glisser dans Applications. Sur Windows : `cargo build --release`
produit `target\release\parcours.exe`. Pour le `.deb` et l'AppImage :
`packaging/linux/build-paquets.sh`.

## Utilisation

Pour une séance :

1. Branche la montre (elle apparaît comme une clé USB).
2. Clique sur **Détecter la montre** (ou saisis le chemin `…/GARMIN/NewFiles`).
3. Clique sur **Exporter en .fit**, puis éjecte la montre : elle importe le fichier
   dans `GARMIN/Workouts` et l'entraînement apparaît dans le menu Entraînements.

Pour générer une boucle : onglet **Tracés**, **Générer une boucle**, clique sur la carte pour
le départ, règle la distance (ou la durée) et le D+, puis **Proposer des boucles**. La recherche
prend une vingtaine de secondes. **Garder ce tracé** l'ajoute à ta liste.

![Génération de boucles](docs/generer.png)

Pour envoyer un tracé sur la montre :

1. Branche la montre et clique sur **Envoyer sur la montre**, puis éjecte-la.
2. Sur la montre (Instinct 2) : GPS, choisis une activité, maintiens MENU, puis
   Navigation › Parcours, choisis le tracé et lance-le.
3. La montre prévient quand on s'éloigne du tracé. Selon le manuel, ces alertes et les
   indications de virage se règlent dans MENU › Navigation › Alertes.

La montre n'affiche que le tracé, pas les chemins. Les repères de virage n'existent que
pour les tronçons qui suivent les chemins, pas pour l'intérieur d'un tracé importé.

## Publier une version

Mets à jour `version` dans `Cargo.toml` et fusionne sur `main`, puis pose le tag
du même numéro sur `main` à jour (sinon la publication est refusée) :

```bash
git switch main && git pull
git tag v0.1.0
git push origin v0.1.0
```

Le workflow `.github/workflows/publication.yml` construit les paquets Linux
(archive, `.deb`, AppImage), l'application macOS (Intel et Apple Silicon) et celle de
Windows, et les attache à une Release GitHub.

## Structure

- `src/model.rs` : modèle d'entraînement.
- `src/exercise.rs` : exercices de musculation (codes du catalogue Garmin).
- `src/fit.rs` : encodeur FIT minimal, calqué sur les fichiers de Garmin Connect
  (la montre ignore les autres).
- `src/watch.rs` : lecture des entraînements présents sur la montre.
- `src/storage.rs` : sauvegarde JSON, détection de la montre, export.
- `src/history.rs` : historique d'annulation des éditeurs.
- `src/app.rs` : fenêtre et onglet « Séances ».
- `src/routes_ui.rs` : onglet « Tracés » (carte et profil).
- `src/route.rs` : modèle de tracé, distance et dénivelé.
- `src/generator.rs` : recherche de boucles et de montées à répéter.
- `src/plan.rs` : étapes d'une séance placées le long d'un tracé.
- `src/network.rs` : réseau des chemins d'un secteur et trajets.
- `src/geo.rs` : services en ligne (chemins, altitudes, lieux) ; `cargo test -- --ignored --test-threads=1`
  les interroge pour de vrai.
- `src/gpx.rs` : lecture et écriture GPX.
- `src/course.rs` : repères et fichier FIT « course » pour la montre.
- `packaging/` : installation et paquets Linux, paquet macOS ; `assets/` : icône.
- `build.rs` : icône et version de l'exécutable Windows.
- `examples/dump.rs` : affiche le contenu d'un fichier `.fit` (`cargo run --example dump -- fichier.fit`).

## Licence

Copyright © 2026 Victor Prouff

Parcours est un logiciel libre, distribué sous [licence GPL](LICENSE), version 3 ou (à ton
choix) toute version ultérieure, sans aucune garantie.
