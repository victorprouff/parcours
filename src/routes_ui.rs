//! Onglet « Tracés » : carte, points de passage, profil d'altitude, import et export GPX.

use crate::app::undo_redo;
use crate::course::{self, Turn, Turns};
use crate::fit;
use crate::generator::{self, ClimbRange, Goal, Proposal, Size};
use crate::geo::{self, Job, NetworkCache, Place};
use crate::gpx;
use crate::history::History;
use crate::model::{Sport, Workout};
use crate::plan::{self, Layout, Paces, Section};
use crate::route::{self, LegKey, LegKind, Legs, Point, Pos, Route, Track};
use crate::storage::{self, Library, RoutesFile};
use crate::watch::{self, WatchCourse};
use eframe::egui::{self, Align2, Color32, DragPanButtons, DragValue, FontId, Pos2, Rect, RichText, Sense, Shape, Stroke, vec2};
use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, Sender, channel};
use walkers::{HttpOptions, HttpTiles, Map, MapMemory, MercatorProjection, Projector, TileId, lon_lat, sources};

/// Le tracé, sur la carte comme sur le profil : absent des couleurs des fonds de carte.
const TRACK: Color32 = Color32::from_rgb(214, 24, 104);
/// Zones d'effort 1 à 5 : distinctes entre elles, y compris pour les daltoniens, et lisibles sur
/// la carte comme sur fond sombre. Les noms des étapes sont toujours écrits sur le profil.
const ZONES: [Color32; 5] = [
    Color32::from_rgb(15, 163, 194),
    Color32::from_rgb(58, 95, 217),
    Color32::from_rgb(28, 138, 78),
    Color32::from_rgb(240, 154, 16),
    Color32::from_rgb(194, 32, 69),
];
/// Rayon de saisie d'un point ou du tracé à la souris, en pixels.
const GRAB: f32 = 10.0;
/// Vue de départ : la France entière.
const FRANCE: (f64, f64, f64) = (2.5, 46.6, 6.0);

#[derive(Clone, Copy, PartialEq)]
enum Basemap {
    Ign,
    OpenTopo,
}

struct PlanIgn;

impl sources::TileUrls for PlanIgn {
    fn tile_url(&self, tile: TileId) -> String {
        format!(
            "https://data.geopf.fr/wmts?SERVICE=WMTS&REQUEST=GetTile&VERSION=1.0.0\
             &LAYER=GEOGRAPHICALGRIDSYSTEMS.PLANIGNV2&STYLE=normal&FORMAT=image/png\
             &TILEMATRIXSET=PM&TILEMATRIX={}&TILEROW={}&TILECOL={}",
            tile.zoom, tile.y, tile.x
        )
    }

    fn attribution(&self) -> sources::Attribution {
        sources::Attribution { text: "© IGN", url: "https://geoservices.ign.fr", logo_light: None, logo_dark: None }
    }
}

/// Ce que les autres fils renvoient à l'interface.
enum Event {
    Leg(LegKey, Result<(Vec<Point>, Vec<Turn>), String>),
    Places(Result<Vec<Place>, String>),
    /// Nom du fichier et contenu.
    Import(String, Result<String, String>),
    Export(Result<String, String>),
    /// Avancement de la recherche de boucles, de 0 à 1.
    Progress(Arc<AtomicBool>, f32),
    Proposals(Arc<AtomicBool>, Result<Vec<Proposal>, String>),
    /// Tracés de la montre, ou `None` si elle n'est pas branchée.
    Watch(Option<WatchState>),
}

/// Contenu de la montre branchée.
struct WatchState {
    courses: Vec<WatchCourse>,
    /// Tracés déposés mais pas encore importés par la montre.
    pending: Vec<String>,
}

/// Début du nom des fichiers envoyés : une séance de même nom ne doit pas être écrasée.
const SENT_PREFIX: &str = "Trace_";

/// Tracé de la montre affiché sans être ajouté aux tracés.
struct Preview {
    path: PathBuf,
    route: Route,
}

/// Façon de demander un dénivelé.
#[derive(Clone, Copy, PartialEq)]
enum ClimbChoice {
    Any,
    About,
    AtMost,
    AtLeast,
    Between,
}

impl ClimbChoice {
    const ALL: [Self; 5] = [Self::Any, Self::About, Self::AtMost, Self::AtLeast, Self::Between];

    fn label(self) -> &'static str {
        match self {
            Self::Any => "libre",
            Self::About => "environ",
            Self::AtMost => "au plus",
            Self::AtLeast => "au moins",
            Self::Between => "entre",
        }
    }
}

/// Réglages et résultats de la recherche de boucles.
struct GeneratorPanel {
    start: Option<Pos>,
    by_time: bool,
    km: f64,
    minutes: u32,
    climb_choice: ClimbChoice,
    climb: f64,
    /// Seconde limite de « entre ».
    climb_max: f64,
    pace: u32,
    /// Recherche en cours : le mettre à vrai l'arrête. Sert aussi à reconnaître ses réponses.
    running: Option<Arc<AtomicBool>>,
    progress: f32,
    proposals: Vec<Proposal>,
    chosen: usize,
    message: String,
    network: NetworkCache,
    /// Séance pour laquelle on cherche une boucle : son identifiant et son nom.
    workout: Option<(u64, String)>,
}

impl GeneratorPanel {
    fn goal(&self, start: Pos) -> Goal {
        let size = if self.by_time { Size::Seconds(self.minutes as f64 * 60.0) } else { Size::Meters(self.km * 1000.0) };
        let climb = match self.climb_choice {
            ClimbChoice::Any => ClimbRange::ANY,
            ClimbChoice::About => ClimbRange::about(self.climb),
            ClimbChoice::AtMost => ClimbRange { min: 0.0, max: self.climb },
            ClimbChoice::AtLeast => ClimbRange { min: self.climb, max: f64::INFINITY },
            ClimbChoice::Between => ClimbRange::between(self.climb, self.climb_max),
        };
        Goal { start, size, climb, pace: self.pace }
    }

    /// Ce qui manque aux propositions par rapport à la demande, s'il y a lieu.
    fn shortfall(&self) -> Option<String> {
        let goal = self.goal(self.start?);
        let best = self.proposals.first()?;
        if (best.ratio - 1.0).abs() > generator::SIZE_TOLERANCE {
            let what = if self.by_time { "durée" } else { "distance" };
            return Some(format!("⚠ Aucune boucle de la bonne {what} depuis ce départ : voici la moins éloignée. Essaie un autre départ."));
        }
        let ClimbRange { min, max } = goal.climb;
        // Une valeur approximative laisse de la marge, pas une limite.
        let margin = if goal.climb.is_exact() { 0.15 } else { 0.0 };
        let most = self.proposals.iter().map(|p| p.climb).fold(0.0, f64::max);
        if most < min * (1.0 - margin) {
            return Some(format!(
                "⚠ Pas assez de relief à portée de ce départ : {most:.0} m de D+ au mieux au lieu de {min:.0}. Essaie un départ plus vallonné."
            ));
        }
        let least = self.proposals.iter().map(|p| p.climb).fold(f64::MAX, f64::min);
        (!goal.climb.is_exact() && least > max).then(|| {
            format!("⚠ Trop de relief autour de ce départ : {least:.0} m de D+ au minimum au lieu de {max:.0}. Essaie un départ plus plat.")
        })
    }

    fn stop(&mut self) {
        if let Some(stop) = self.running.take() {
            stop.store(true, Ordering::Relaxed);
        }
    }

    fn is_running(&self, id: &Arc<AtomicBool>) -> bool {
        self.running.as_ref().is_some_and(|r| Arc::ptr_eq(r, id))
    }
}

/// Ce qui se trouve sous la souris.
#[derive(Clone, Copy, PartialEq)]
enum Target {
    Waypoint(usize),
    /// Tronçon qui mène à ce point de passage.
    Line(usize),
}

pub struct RoutesTab {
    routes: Vec<Route>,
    legs: Legs,
    turns: Turns,
    selected: usize,
    history: History<Route, egui::Id>,
    /// Tracé auquel s'applique `history` : son index et le nombre de tracés.
    history_key: (usize, usize),

    memory: MapMemory,
    map_size: egui::Vec2,
    basemap: Basemap,
    tiles: Option<HttpTiles>,
    /// Les prochains points sont reliés en ligne droite au lieu de suivre les chemins.
    straight: bool,
    /// Ce sur quoi le bouton de la souris a été enfoncé.
    pressed: Option<Target>,
    /// Points de passage en cours de déplacement.
    dragged: Vec<usize>,
    /// Distance depuis le départ montrée à la fois sur la carte et sur le profil.
    cursor: Option<f64>,
    map_hovered: bool,

    /// Un seul tronçon est calculé à la fois, pour ménager les serveurs.
    in_flight: Option<LegKey>,
    failed: HashMap<LegKey, String>,
    /// Tronçons dont on a déjà demandé les altitudes, même sans succès.
    tried: HashSet<LegKey>,
    /// Faux dans les tests : rien n'est demandé au réseau ni écrit sur le disque.
    online: bool,
    tx: Sender<Event>,
    rx: Receiver<Event>,

    /// Présent tant que la recherche de boucles est ouverte ; l'éditeur est alors en pause.
    generator: Option<GeneratorPanel>,
    /// Présent tant qu'un tracé de la montre est affiché ; l'éditeur est alors en pause.
    preview: Option<Preview>,
    watch: Option<WatchState>,
    /// Vrai s'il faut relire la montre.
    watch_stale: bool,
    watch_loading: bool,
    /// Tracé de la montre à supprimer, en attente de confirmation : fichier et nom.
    confirm_watch: Option<(PathBuf, String)>,

    query: String,
    searching: bool,
    places: Vec<Place>,
    status: String,
    confirm_delete: Option<usize>,

    saved: (Vec<Route>, (f64, f64, f64)),
    legs_changed: bool,
    dirty_since: Option<f64>,
    /// Allures sur le plat dans chaque zone, et celles déjà enregistrées.
    paces: Paces,
    saved_paces: Paces,
}

impl RoutesTab {
    pub fn new(mut file: RoutesFile) -> Self {
        let (tx, rx) = channel();
        let view = file.view.unwrap_or(FRANCE);
        let paces = file.paces.unwrap_or(plan::default_paces());
        let mut memory = MapMemory::default();
        memory.center_at(lon_lat(view.0, view.1));
        let _ = memory.set_zoom(view.2);
        Self {
            legs: file.legs(),
            turns: file.turns(),
            saved: (file.routes.clone(), view),
            routes: file.routes,
            selected: 0,
            history: History::new(),
            history_key: (0, 0),
            memory,
            map_size: vec2(700.0, 400.0),
            basemap: Basemap::Ign,
            tiles: None,
            straight: false,
            pressed: None,
            dragged: Vec::new(),
            cursor: None,
            map_hovered: false,
            in_flight: None,
            failed: HashMap::new(),
            tried: HashSet::new(),
            online: true,
            tx,
            rx,
            generator: None,
            preview: None,
            watch: None,
            watch_stale: true,
            watch_loading: false,
            confirm_watch: None,
            query: String::new(),
            searching: false,
            places: Vec::new(),
            status: String::new(),
            confirm_delete: None,
            legs_changed: false,
            dirty_since: None,
            paces,
            saved_paces: paces,
        }
    }

    #[cfg(test)]
    pub fn offline() -> Self {
        Self { online: false, watch_stale: false, ..Self::new(RoutesFile::default()) }
    }

    #[cfg(test)]
    pub fn add_test_route(&mut self, name: &str, workout: Option<u64>) {
        let points: Vec<Point> =
            (0..=900).map(|i| Point { pos: Pos::new(7.0, 48.0 + i as f64 * 1e-4), ele: Some(500.0) }).collect();
        let route = Route::import(name, &points, &mut self.legs);
        self.add(Route { workout, ..route });
    }

    fn view(&self) -> (f64, f64, f64) {
        let center = self.memory.detached().unwrap_or(lon_lat(FRANCE.0, FRANCE.1));
        (center.x(), center.y(), self.memory.zoom())
    }

    fn is_dirty(&self) -> bool {
        self.legs_changed || self.paces != self.saved_paces || self.saved.1 != self.view() || self.saved.0 != self.routes
    }

    /// Sauvegarde automatique, une seconde après le premier changement.
    pub fn autosave(&mut self, ctx: &egui::Context, now: f64) {
        if !self.is_dirty() {
            self.dirty_since = None;
        } else if now - *self.dirty_since.get_or_insert(now) > 1.0 {
            self.save_now();
            self.dirty_since = None;
        } else {
            ctx.request_repaint_after(std::time::Duration::from_millis(500));
        }
    }

    pub fn save_now(&mut self) {
        if !self.online || !self.is_dirty() {
            return;
        }
        let view = self.view();
        let mut file = RoutesFile::new(&self.routes, &self.legs, &self.turns, Some(view));
        file.paces = Some(self.paces);
        match storage::save_routes(&file) {
            Ok(()) => {
                self.saved = (self.routes.clone(), view);
                self.saved_paces = self.paces;
                self.legs_changed = false;
            }
            Err(e) => self.status = format!("Erreur de sauvegarde : {e}"),
        }
    }

    // -----------------------------------------------------------------------
    // Travaux en arrière-plan

    fn spawn(&self, ctx: &egui::Context, work: impl FnOnce() -> Option<Event> + Send + 'static) {
        let (tx, ctx) = (self.tx.clone(), ctx.clone());
        std::thread::spawn(move || {
            if let Some(event) = work()
                && tx.send(event).is_ok()
            {
                ctx.request_repaint();
            }
        });
    }

    /// Lance le calcul du prochain tronçon incomplet du tracé ouvert.
    fn compute_next(&mut self, ctx: &egui::Context) {
        if !self.online || self.in_flight.is_some() || !self.dragged.is_empty() {
            return;
        }
        let Some(route) = self.routes.get(self.selected) else { return };
        let next = route.leg_keys().find(|key| {
            key.from != key.to
                && !self.failed.contains_key(key)
                && match self.legs.get(key) {
                    None => true,
                    Some(points) => {
                        let no_turns = key.kind == LegKind::Trail && !self.turns.contains_key(key);
                        !self.tried.contains(key) && (no_turns || points.iter().any(|p| p.ele.is_none()))
                    }
                }
        });
        let Some(key) = next else { return };
        self.in_flight = Some(key);
        let job = Job { key, points: self.legs.get(&key).cloned() };
        self.spawn(ctx, move || Some(Event::Leg(key, geo::compute(job))));
    }

    fn receive(&mut self) {
        while let Ok(event) = self.rx.try_recv() {
            match event {
                Event::Leg(key, result) => {
                    self.in_flight = None;
                    self.tried.insert(key);
                    match result {
                        Ok((points, turns)) => {
                            self.legs.insert(key, points);
                            self.turns.insert(key, turns);
                            self.legs_changed = true;
                        }
                        // Un simple complément a échoué : le tronçon déjà connu reste valable.
                        Err(_) if self.legs.contains_key(&key) => {}
                        Err(e) => {
                            self.failed.insert(key, e);
                        }
                    }
                }
                Event::Places(result) => {
                    self.searching = false;
                    match result {
                        Ok(places) if places.is_empty() => self.status = "Aucun lieu trouvé.".into(),
                        Ok(places) => self.places = places,
                        Err(e) => self.status = format!("Recherche : {e}"),
                    }
                }
                Event::Import(file, text) => match text.and_then(|t| gpx::parse(&t)) {
                    Ok((name, mut points)) => {
                        if points.iter().any(|p| p.ele.is_none()) {
                            points = route::densify(&points);
                        }
                        let route = Route::import(name.unwrap_or(file), &points, &mut self.legs);
                        self.status = format!("« {} » importé.", route.name);
                        self.legs_changed = true;
                        self.add(route);
                        self.fit_view();
                    }
                    Err(e) => self.status = format!("Import impossible : {e}"),
                },
                Event::Progress(id, progress) => {
                    if let Some(g) = self.generator.as_mut().filter(|g| g.is_running(&id)) {
                        g.progress = progress;
                    }
                }
                Event::Proposals(id, result) => {
                    let Some(g) = self.generator.as_mut().filter(|g| g.is_running(&id)) else { continue };
                    g.running = None;
                    match result {
                        Ok(list) => {
                            // Les tronçons sont rangés avec les autres ; ceux qui ne servent pas
                            // sont oubliés à la sauvegarde.
                            for p in &list {
                                self.legs.extend(p.legs.iter().map(|(k, v)| (*k, v.clone())));
                                self.turns.extend(p.turns.iter().map(|(k, v)| (*k, v.clone())));
                            }
                            (g.proposals, g.chosen) = (list, 0);
                            self.fit_view();
                        }
                        Err(e) => g.message = format!("Recherche impossible : {e}"),
                    }
                }
                Event::Watch(state) => {
                    self.watch_loading = false;
                    // Tracé modifié dont l'original n'est plus sur la montre : rien à remplacer.
                    if let Some(state) = &state {
                        for r in &mut self.routes {
                            if let Some(file) = r.watch_file.take_if(|f| !state.courses.iter().any(|c| c.path == *f)) {
                                self.history.forget_watch_file(&file);
                            }
                        }
                    }
                    self.watch = state;
                }
                Event::Export(Ok(path)) => self.status = format!("Enregistré : {path}"),
                Event::Export(Err(e)) => self.status = format!("Échec de l'export : {e}"),
            }
        }
    }

    // Les dialogues doivent être créés dans le fil de l'interface (macOS), mais attendus ailleurs.
    fn import(&self, ctx: &egui::Context) {
        let dialog = rfd::AsyncFileDialog::new().add_filter("Tracé GPX", &["gpx", "GPX"]).pick_file();
        self.spawn(ctx, move || {
            let file = pollster::block_on(dialog)?;
            let path = file.path();
            let name = path.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
            Some(Event::Import(name, std::fs::read_to_string(path).map_err(|e| e.to_string())))
        });
    }

    fn export(&self, ctx: &egui::Context, name: &str, track: &Track) {
        let text = gpx::write(name, track);
        let dialog =
            rfd::AsyncFileDialog::new().add_filter("Tracé GPX", &["gpx"]).set_file_name(gpx::file_name(name)).save_file();
        self.spawn(ctx, move || {
            let file = pollster::block_on(dialog)?;
            let saved = std::fs::write(file.path(), text);
            Some(Event::Export(saved.map(|()| file.path().display().to_string()).map_err(|e| e.to_string())))
        });
    }

    /// Dépose le tracé ouvert dans `NewFiles`, que la montre importe une fois débranchée.
    /// Renvoie vrai si c'est fait.
    fn send_to_watch(&mut self, track: &Track, export_dir: &mut String) -> bool {
        let Some(route) = self.routes.get_mut(self.selected) else { return false };
        let Some(dir) = watch_dir(export_dir) else {
            self.status = "Montre introuvable : branche-la en USB, puis réessaie.".into();
            return false;
        };
        let markers = course::markers(route, track, &self.turns);
        let bytes = course::encode(route, track, &markers, std::time::SystemTime::now());
        let name = format!("{SENT_PREFIX}{}.fit", fit::safe_name(&route.name).unwrap_or("sans_nom".into()));
        let result = storage::export(&dir, &name, &bytes);
        let sent = result.is_ok();
        self.status = match result {
            Ok(path) => {
                let mut message =
                    format!("Envoyé avec {} repères : {}. Débranche la montre pour qu'elle l'importe.", markers.len(), path.display());
                // Tracé venu de la montre : on retire l'ancienne version.
                if let Some(old) = route.watch_file.take() {
                    self.history.forget_watch_file(&old);
                    match std::fs::remove_file(&old) {
                        Ok(()) => message.push_str(" L'ancienne version a été retirée de la montre."),
                        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                        Err(e) => message.push_str(&format!(" Impossible de retirer l'ancienne version : {e}")),
                    }
                }
                self.watch_stale = true;
                message
            }
            Err(e) => format!("Échec de l'envoi : {e}"),
        };
        sent
    }

    /// Relit les tracés de la montre, dans un autre fil : par USB, cela prend un moment.
    fn refresh_watch(&mut self, ctx: &egui::Context, export_dir: &mut String) {
        self.watch_stale = false;
        let Some(dir) = watch_dir(export_dir) else {
            self.watch = None;
            return;
        };
        self.watch_loading = true;
        self.spawn(ctx, move || {
            let courses = watch::courses_dir(&dir).map(|d| watch::list_courses(&d)).unwrap_or_default();
            let pending = watch::pending(&dir).into_iter().filter(|n| n.starts_with(SENT_PREFIX)).collect();
            Some(Event::Watch(Some(WatchState { courses, pending })))
        });
    }

    fn watch_course(&self, path: &Path) -> Option<&WatchCourse> {
        self.watch.as_ref()?.courses.iter().find(|c| c.path == path)
    }

    /// Transforme un tracé de la montre en tracé modifiable, lié à son fichier.
    fn import_course(&mut self, path: &Path) -> Option<Route> {
        let course = self.watch_course(path).filter(|c| c.points.len() > 1)?;
        let (name, mut points) = (course.name.clone(), course.points.clone());
        if points.iter().any(|p| p.ele.is_none()) {
            points = route::densify(&points);
        }
        let route = Route::import(name, &points, &mut self.legs);
        Some(Route { watch_file: Some(path.to_path_buf()), ..route })
    }

    /// Affiche un tracé de la montre, sans l'ajouter aux tracés.
    fn show_course(&mut self, path: &Path) {
        let Some(route) = self.import_course(path) else { return };
        self.back_to_editor();
        self.dragged.clear();
        self.pressed = None;
        self.preview = Some(Preview { path: path.to_path_buf(), route });
        self.fit_view();
    }

    /// Ouvre un tracé de la montre dans l'éditeur ; l'envoyer remplacera l'original.
    fn edit_course(&mut self, path: &Path) {
        let linked = self.routes.iter().position(|r| r.watch_file.as_deref() == Some(path));
        let i = match linked {
            Some(i) => i,
            None => {
                let Some(route) = self.import_course(path) else { return };
                self.legs_changed = true;
                self.add(route);
                self.selected
            }
        };
        self.open(i);
        self.status = format!("« {} » vient de la montre : l'envoyer remplacera sa version actuelle.", self.routes[i].name);
    }

    fn delete_course(&mut self, path: &Path, name: &str) {
        self.status = match std::fs::remove_file(path) {
            Ok(()) => {
                self.history.forget_watch_file(path);
                for r in &mut self.routes {
                    r.watch_file.take_if(|f| f == path);
                }
                self.preview.take_if(|p| p.path == path);
                if let Some(state) = &mut self.watch {
                    state.courses.retain(|c| c.path != path);
                }
                format!("« {name} » a été supprimé de la montre.")
            }
            Err(e) => format!("Impossible de supprimer « {name} » : {e}"),
        };
        self.watch_stale = true;
    }

    /// Complète le message d'envoi du tracé avec celui de sa séance.
    pub fn workout_sent(&mut self, message: &str) {
        self.status = format!(
            "Tracé : {}\nSéance : {message}\nSur la montre, dans l'activité Course : MENU > Entraînement pour lancer la séance, \
             puis MENU > Navigation > Parcours pour le tracé.",
            self.status
        );
    }

    // -----------------------------------------------------------------------
    // Interface

    fn add(&mut self, route: Route) {
        self.routes.push(route);
        self.selected = self.routes.len() - 1;
    }

    /// Premier tracé associé à cet entraînement.
    pub fn for_workout(&self, id: u64) -> Option<usize> {
        self.routes.iter().position(|r| r.workout == Some(id))
    }

    pub fn open(&mut self, i: usize) {
        self.back_to_editor();
        self.selected = i;
        self.fit_view();
    }

    /// Ouvre la recherche de boucles, réglée pour cette séance.
    pub fn generate_for(&mut self, workout: &Workout) {
        self.back_to_editor();
        self.open_generator();
        let needs = plan::needs(&plan::parts(workout, &self.paces));
        let Some(g) = &mut self.generator else { return };
        g.workout = Some((workout.id, workout.name.clone()));
        if let Some(needs) = needs {
            g.by_time = !needs.by_distance;
            g.minutes = ((needs.seconds / 60.0).round() as u32).clamp(20, 600);
            g.km = ((needs.meters / 100.0).round() / 10.0).clamp(2.0, 60.0);
            g.pace = needs.pace.round() as u32;
        }
    }

    /// Étapes de la séance associée au tracé affiché, posées le long de celui-ci.
    fn layout(&self, workouts: &[Workout], track: &Track) -> Option<Layout> {
        let route = self.shown_route()?;
        let id = match &self.generator {
            Some(g) => g.workout.as_ref().map(|(id, _)| *id),
            None => route.workout,
        }?;
        let workout = workouts.iter().find(|w| w.id == id)?;
        let parts = plan::parts(workout, &self.paces);
        (!parts.is_empty()).then(|| Layout::new(parts, track, route.pace))
    }

    /// Vrai si la carte montre un tracé modifiable.
    fn is_editing(&self) -> bool {
        self.generator.is_none() && self.preview.is_none()
    }

    /// Tracé montré sur la carte et le profil : la proposition choisie, celui de la montre ou le
    /// tracé ouvert.
    fn shown_route(&self) -> Option<&Route> {
        match (&self.generator, &self.preview) {
            (Some(g), _) => g.proposals.get(g.chosen).map(|p| &p.route),
            (None, Some(p)) => Some(&p.route),
            (None, None) => self.routes.get(self.selected),
        }
    }

    fn open_generator(&mut self) {
        self.preview = None;
        let current = self.routes.get(self.selected);
        self.generator = Some(GeneratorPanel {
            start: current.and_then(|r| r.waypoints.first()).map(|w| w.pos),
            by_time: false,
            km: 12.0,
            minutes: 90,
            climb_choice: ClimbChoice::About,
            climb: 300.0,
            climb_max: 600.0,
            pace: current.map_or(Route::new("").pace, |r| r.pace),
            running: None,
            progress: 0.0,
            proposals: Vec::new(),
            chosen: 0,
            message: String::new(),
            network: NetworkCache::default(),
            workout: None,
        });
        self.dragged.clear();
        self.pressed = None;
    }

    /// Ferme la recherche de boucles ou l'aperçu d'un tracé de la montre.
    fn back_to_editor(&mut self) {
        self.preview = None;
        if let Some(mut g) = self.generator.take() {
            g.stop();
        }
    }

    fn generate(&mut self, ctx: &egui::Context) {
        let Some(g) = &mut self.generator else { return };
        let Some(start) = g.start else { return };
        let goal = g.goal(start);
        g.message.clear();
        if goal.meters() < 1500.0 {
            g.message = "Trop de dénivelé pour cette durée : allonge-la ou vise moins haut.".into();
            return;
        }
        g.proposals.clear();
        g.progress = 0.0;
        let network = g.network.clone();
        let id = Arc::new(AtomicBool::new(false));
        g.running = Some(id.clone());
        if !self.online {
            return;
        }
        let (tx, progress_ctx) = (self.tx.clone(), ctx.clone());
        self.spawn(ctx, move || {
            let progress = |p| {
                let _ = tx.send(Event::Progress(id.clone(), p));
                progress_ctx.request_repaint();
                !id.load(Ordering::Relaxed)
            };
            let result = geo::find_loops(&goal, &network, progress);
            Some(Event::Proposals(id.clone(), result))
        });
    }

    /// Ajoute la proposition choisie aux tracés, pour l'ajuster et l'exporter.
    fn keep_proposal(&mut self) {
        let Some(mut route) = self.shown_route().cloned() else { return };
        if let Some((id, name)) = self.generator.as_ref().and_then(|g| g.workout.clone()) {
            route.workout = Some(id);
            // Le même nom des deux côtés, pour s'y retrouver sur la montre.
            if !name.trim().is_empty() {
                route.name = name;
            }
        }
        self.back_to_editor();
        self.status = format!("« {} » ajouté à tes tracés.", route.name);
        self.add(route);
    }

    /// Cadre la carte sur le tracé affiché.
    fn fit_view(&mut self) {
        let Some(route) = self.shown_route() else { return };
        let track = route.track(&self.legs);
        let Some(first) = track.points.first().map(|p| p.pos).or(route.waypoints.first().map(|w| w.pos)) else { return };
        let bounds = |f: fn(Pos) -> f64| {
            track.points.iter().map(|p| f(p.pos)).fold((f(first), f(first)), |(a, b), v| (a.min(v), b.max(v)))
        };
        let ((west, east), (south, north)) = (bounds(Pos::lon), bounds(Pos::lat));
        // Dans la projection de la carte, un degré de latitude est étiré de 1/cos(latitude).
        let stretch = ((south + north) / 2.0).to_radians().cos().max(0.1);
        let zoom_for = |size: f32, degrees: f64| ((size as f64 * 0.85).max(50.0) * 360.0 / 256.0 / degrees.max(1e-6)).log2();
        let zoom = zoom_for(self.map_size.x, east - west).min(zoom_for(self.map_size.y, (north - south) / stretch));
        self.memory.center_at(lon_lat((west + east) / 2.0, (south + north) / 2.0));
        let _ = self.memory.set_zoom(zoom.clamp(3.0, 16.0));
    }

    /// Renvoie l'identifiant de la séance à envoyer aussi sur la montre, si le tracé vient de l'être.
    pub fn show(&mut self, ui: &mut egui::Ui, lib: &mut Library) -> Option<u64> {
        self.receive();
        if self.watch_stale && !self.watch_loading {
            self.refresh_watch(&ui.ctx().clone(), &mut lib.export_dir);
        }
        let mut send = None;
        egui::Panel::left("traces").default_size(220.0).show(ui, |ui| self.list_panel(ui));
        let key = (self.selected, self.routes.len());
        if self.history_key != key {
            self.history_key = key;
            self.history = History::new();
            self.dragged.clear();
            self.pressed = None;
        }
        if let Some(route) = self.routes.get_mut(self.selected) {
            let searching = ui.ctx().text_edit_focused() && ui.memory(|m| m.focused()) == Some(search_id());
            let blocked = self.confirm_delete.is_some()
                || self.confirm_watch.is_some()
                || searching
                || self.generator.is_some()
                || self.preview.is_some();
            undo_redo(ui.ctx(), &mut self.history, route, blocked);
        }
        self.compute_next(&ui.ctx().clone());

        let track = self.shown_route().map(|r| r.track(&self.legs));
        let layout = track.as_ref().and_then(|t| self.layout(&lib.workouts, t));
        if self.generator.is_some() {
            egui::Panel::bottom("propositions").default_size(230.0).size_range(210.0..=400.0).resizable(true).show(ui, |ui| {
                self.proposals_bar(ui);
                if let Some(track) = &track {
                    self.profile(ui, track, layout.as_ref());
                }
            });
        } else if let Some(track) = &track {
            egui::Panel::bottom("profil").default_size(210.0).size_range(130.0..=400.0).resizable(true).show(ui, |ui| {
                if self.preview.is_some() {
                    self.preview_bar(ui, track);
                } else {
                    send = self.summary(ui, track, layout.as_ref(), &mut lib.export_dir);
                }
                self.profile(ui, track, layout.as_ref());
            });
        }
        // À droite comme dans l'onglet Séances, mais au-dessus du profil, qui garde sa largeur.
        egui::Panel::right("traces_montre").default_size(240.0).show(ui, |ui| self.watch_panel(ui));
        egui::CentralPanel::default().show(ui, |ui| {
            self.toolbar(ui, &lib.workouts);
            self.map(ui, track.as_ref(), layout.as_ref());
        });
        self.delete_dialog(&ui.ctx().clone());
        self.watch_delete_dialog(&ui.ctx().clone());
        send
    }

    fn list_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Tracés");
        ui.horizontal(|ui| {
            if ui.button("+ Tracé").on_hover_text("Nouveau tracé vide").clicked() {
                self.back_to_editor();
                self.add(Route::new("Nouveau tracé"));
            }
            if ui.button("Importer un GPX").clicked() {
                self.back_to_editor();
                self.import(ui.ctx());
            }
        });
        ui.horizontal(|ui| {
            let help = "Propose des boucles selon une distance ou une durée, et un dénivelé";
            if ui.selectable_label(self.generator.is_some(), "Générer une boucle").on_hover_text(help).clicked() {
                if self.generator.is_some() { self.back_to_editor() } else { self.open_generator() }
            }
            if ui.add_enabled(self.selected < self.routes.len(), egui::Button::new("Dupliquer")).clicked() {
                let mut copy = self.routes[self.selected].clone();
                copy.name.push_str(" (copie)");
                copy.watch_file = None;
                self.back_to_editor();
                self.add(copy);
            }
        });
        ui.separator();
        let mut open = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            let editing = self.is_editing();
            for (i, r) in self.routes.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").on_hover_text("Supprimer").clicked() {
                        self.confirm_delete = Some(i);
                    }
                    let name = if r.name.is_empty() { "(sans nom)" } else { &r.name };
                    if ui.selectable_label(i == self.selected && editing, name).clicked() {
                        open = Some(i);
                    }
                    if r.watch_file.is_some() {
                        ui.label("⌚").on_hover_text("Remplacera sa version sur la montre à l'envoi");
                    }
                });
            }
        });
        if let Some(i) = open {
            self.open(i);
        }
    }

    fn watch_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Sur la montre");
            if self.watch_loading {
                ui.spinner();
            } else if ui.small_button("🔄").on_hover_text("Relire la montre").clicked() {
                self.watch_stale = true;
            }
        });
        ui.separator();
        let Some(state) = &self.watch else {
            if !self.watch_loading {
                ui.label(RichText::new("Montre non détectée : branche-la en USB, puis clique sur 🔄.").weak());
            }
            return;
        };
        let (mut show, mut edit) = (None, None);
        egui::ScrollArea::vertical().id_salt("traces_montre").auto_shrink(false).show(ui, |ui| {
            if !state.pending.is_empty() {
                ui.label(RichText::new("En attente d'import (débranche la montre) :").color(ui.visuals().warn_fg_color));
                for file in &state.pending {
                    let name = file.trim_start_matches(SENT_PREFIX).trim_end_matches(".fit");
                    ui.label(RichText::new(format!("• {name}")).small());
                }
            }
            if state.courses.is_empty() {
                ui.label("Aucun tracé sur la montre.");
            }
            for course in &state.courses {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").on_hover_text("Supprimer de la montre").clicked() {
                        self.confirm_watch = Some((course.path.clone(), course.name.clone()));
                    }
                    let readable = course.problem.is_none();
                    let problem = course.problem.as_deref().unwrap_or_default();
                    let button = ui.add_enabled(readable, egui::Button::new("✏").small());
                    if button.on_hover_text("Modifier").on_disabled_hover_text(problem).clicked() {
                        edit = Some(course.path.clone());
                    }
                    let shown = self.preview.as_ref().is_some_and(|p| p.path == course.path);
                    let up = course.climb.map_or(String::new(), |up| format!(" · D+ {up:.0} m"));
                    let details = format!("{}\n{:.1} km{up}", course.name, course.length / 1000.0);
                    let label = ui.add_enabled(readable, egui::Button::selectable(shown, &course.name).truncate());
                    if label.on_hover_text(details).on_disabled_hover_text(problem).clicked() {
                        show = Some(course.path.clone());
                    }
                });
            }
        });
        if let Some(path) = show {
            self.show_course(&path);
        }
        if let Some(path) = edit {
            self.edit_course(&path);
        }
    }

    /// Résumé et actions d'un tracé de la montre.
    fn preview_bar(&mut self, ui: &mut egui::Ui, track: &Track) {
        let Some(preview) = &self.preview else { return };
        let (path, name) = (preview.path.clone(), preview.route.name.clone());
        ui.add_space(4.0);
        let (mut edit, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("⌚ {name}")).strong().size(18.0));
            let up = track.elevations().map_or(String::new(), |e| format!("   D+ {:.0} m", route::climb(&e).up));
            ui.label(RichText::new(format!("{:.1} km{up}", track.length() / 1000.0)).size(18.0));
            ui.separator();
            edit = ui
                .button(RichText::new("Modifier").strong())
                .on_hover_text("L'ajoute à tes tracés ; l'envoyer remplacera la version de la montre")
                .clicked();
            if ui.button("Exporter en .gpx").clicked() {
                self.export(ui.ctx(), &name, track);
            }
            if ui.button("Supprimer de la montre").clicked() {
                self.confirm_watch = Some((path.clone(), name.clone()));
            }
            close = ui.button("Fermer").clicked();
        });
        if edit {
            self.edit_course(&path);
        } else if close {
            self.back_to_editor();
        }
    }

    fn watch_delete_dialog(&mut self, ctx: &egui::Context) {
        let Some((path, name)) = self.confirm_watch.clone() else { return };
        let (mut confirmed, mut cancelled) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("confirmer_suppression_montre")).show(ctx, |ui| {
            ui.heading("Supprimer de la montre ?");
            ui.label(format!("« {name} » sera effacé définitivement de la montre."));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                confirmed = ui.button(RichText::new("Supprimer").color(Color32::from_rgb(220, 70, 60))).clicked();
                cancelled = ui.button("Annuler").clicked();
            });
        });
        if confirmed {
            self.confirm_watch = None;
            self.delete_course(&path, &name);
        } else if cancelled || modal.should_close() {
            self.confirm_watch = None;
        }
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(i) = self.confirm_delete else { return };
        let Some(route) = self.routes.get(i) else {
            self.confirm_delete = None;
            return;
        };
        let (mut confirmed, mut cancelled) = (false, false);
        let modal = egui::Modal::new(egui::Id::unique("confirmer_suppression_trace")).show(ctx, |ui| {
            ui.heading("Supprimer le tracé ?");
            ui.label(format!("« {} » sera effacé. Les fichiers GPX déjà exportés sont conservés.", route.name));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                confirmed = ui.button(RichText::new("Supprimer").color(Color32::from_rgb(220, 70, 60))).clicked();
                cancelled = ui.button("Annuler").clicked();
            });
        });
        if confirmed {
            self.confirm_delete = None;
            self.routes.remove(i);
            if self.selected > i {
                self.selected -= 1;
            }
            self.selected = self.selected.min(self.routes.len().saturating_sub(1));
        } else if cancelled || modal.should_close() {
            self.confirm_delete = None;
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, workouts: &[Workout]) {
        ui.horizontal_wrapped(|ui| {
            let field = egui::TextEdit::singleline(&mut self.query).id(search_id()).desired_width(200.0);
            let field = ui.add(field.hint_text("Aller à… (forêt, sommet, ville)"));
            let enter = field.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            let clicked = ui.add_enabled(!self.searching, egui::Button::new("Chercher")).clicked();
            let query = self.query.trim().to_string();
            if (enter || clicked) && !self.searching && !query.is_empty() && self.online {
                self.searching = true;
                self.places.clear();
                self.spawn(ui.ctx(), move || Some(Event::Places(geo::search(&query))));
            }
            if self.searching {
                ui.spinner();
            }
            ui.separator();
            let before = self.basemap;
            egui::ComboBox::from_id_salt("fond")
                .selected_text(match self.basemap {
                    Basemap::Ign => "Plan IGN",
                    Basemap::OpenTopo => "OpenTopoMap",
                })
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut self.basemap, Basemap::Ign, "Plan IGN");
                    ui.selectable_value(&mut self.basemap, Basemap::OpenTopo, "OpenTopoMap")
                        .on_hover_text("Relief et sentiers bien visibles, monde entier");
                });
            if before != self.basemap {
                self.tiles = None;
            }
            if ui.button("Voir tout le tracé").clicked() {
                self.fit_view();
            }
        });
        let mut chosen = None;
        if !self.places.is_empty() {
            ui.horizontal_wrapped(|ui| {
                for (i, place) in self.places.iter().enumerate() {
                    if ui.button(&place.name).clicked() {
                        chosen = Some(i);
                    }
                }
                if ui.button("✖").on_hover_text("Fermer").clicked() {
                    chosen = Some(usize::MAX);
                }
            });
        }
        if let Some(i) = chosen {
            if let Some(place) = self.places.get(i) {
                self.memory.center_at(lon_lat(place.pos.lon(), place.pos.lat()));
                let _ = self.memory.set_zoom(14.0);
            }
            self.places.clear();
        }

        if self.generator.is_some() {
            self.generator_bar(ui, workouts);
            return;
        }
        if self.preview.is_some() {
            return;
        }
        let Some(route) = self.routes.get_mut(self.selected) else { return };
        ui.horizontal_wrapped(|ui| {
            ui.label("Nom :");
            ui.add(egui::TextEdit::singleline(&mut route.name).desired_width(200.0));
            ui.separator();
            ui.selectable_value(&mut self.straight, false, "Suivre les chemins");
            ui.selectable_value(&mut self.straight, true, "Ligne droite")
                .on_hover_text("Pour un passage absent de la carte : les prochains points sont reliés tout droit");
            ui.separator();
            let can_close = route.waypoints.len() > 1 && !route.is_loop();
            if ui.add_enabled(can_close, egui::Button::new("Fermer la boucle")).on_hover_text("Revenir au départ").clicked() {
                let start = route.waypoints[0].pos;
                route.push(start, leg_kind(self.straight));
            }
            ui.separator();
            ui.label("Séance :");
            let name = |w: &Workout| if w.name.is_empty() { "(sans nom)".to_string() } else { w.name.clone() };
            let current = workouts.iter().find(|w| Some(w.id) == route.workout);
            egui::ComboBox::from_id_salt("seance").selected_text(current.map_or("aucune".into(), name)).show_ui(ui, |ui| {
                ui.selectable_value(&mut route.workout, None, "aucune");
                for w in workouts.iter().filter(|w| w.sport == Sport::Running) {
                    ui.selectable_value(&mut route.workout, Some(w.id), name(w));
                }
            });
        });
    }

    fn generator_bar(&mut self, ui: &mut egui::Ui, workouts: &[Workout]) {
        let Some(g) = &mut self.generator else { return };
        let mut paces = self.paces;
        let (mut search, mut close) = (false, false);
        ui.horizontal_wrapped(|ui| {
            if let Some((_, name)) = &g.workout {
                ui.label(RichText::new(format!("Séance « {name} »")).strong());
                ui.separator();
            }
            ui.add_enabled_ui(g.running.is_none(), |ui| {
                ui.selectable_value(&mut g.by_time, false, "Distance");
                ui.selectable_value(&mut g.by_time, true, "Durée");
                if g.by_time {
                    ui.add(two_units(&mut g.minutes, "h").range(20..=600));
                } else {
                    ui.add(DragValue::new(&mut g.km).range(2.0..=60.0).speed(0.1).max_decimals(1).suffix(" km"));
                }
                ui.label("D+");
                egui::ComboBox::from_id_salt("denivele").width(80.0).selected_text(g.climb_choice.label()).show_ui(ui, |ui| {
                    for choice in ClimbChoice::ALL {
                        ui.selectable_value(&mut g.climb_choice, choice, choice.label());
                    }
                });
                let meters = |value| DragValue::new(value).range(0.0..=3000.0).speed(5.0).max_decimals(0).suffix(" m");
                if g.climb_choice != ClimbChoice::Any {
                    ui.add(meters(&mut g.climb));
                }
                if g.climb_choice == ClimbChoice::Between {
                    ui.label("et");
                    ui.add(meters(&mut g.climb_max));
                }
                if g.workout.is_some() {
                    paces_menu(ui, &mut paces);
                } else {
                    ui.label("Allure sur le plat :");
                    ui.add(two_units(&mut g.pace, ":").range(180..=1200));
                }
            });
            ui.separator();
            if g.running.is_some() {
                ui.add(egui::ProgressBar::new(g.progress).desired_width(120.0).show_percentage());
                if ui.button("Arrêter").clicked() {
                    g.stop();
                }
            } else {
                let button = egui::Button::new(RichText::new("Proposer des boucles").strong());
                search = ui.add_enabled(g.start.is_some(), button).on_disabled_hover_text("Choisis d'abord un départ").clicked();
            }
            close = ui.button("Fermer").clicked();
        });
        if paces != self.paces {
            self.paces = paces;
            let workout = workouts.iter().find(|w| g.workout.as_ref().is_some_and(|(id, _)| *id == w.id));
            if let Some(needs) = workout.and_then(|w| plan::needs(&plan::parts(w, &paces))) {
                g.pace = needs.pace.round() as u32;
            }
        }
        if search {
            self.generate(&ui.ctx().clone());
        }
        if close {
            self.back_to_editor();
        }
    }

    fn proposals_bar(&mut self, ui: &mut egui::Ui) {
        ui.add_space(4.0);
        let Some(g) = &mut self.generator else { return };
        let mut keep = false;
        if g.proposals.is_empty() {
            let text = match () {
                _ if !g.message.is_empty() => g.message.as_str(),
                _ if g.running.is_some() => "Recherche en cours : une vingtaine de secondes, un peu plus pour une longue sortie.",
                _ if g.start.is_none() => "Clique sur la carte pour choisir le départ, un parking en forêt par exemple.",
                _ => "Règle la distance ou la durée et le dénivelé, puis « Proposer des boucles ».",
            };
            ui.label(text);
            return;
        }
        let before = g.chosen;
        ui.horizontal_wrapped(|ui| {
            for (i, p) in g.proposals.iter().enumerate() {
                let time = (route::estimated_time(g.pace, p.meters, p.climb) / 60.0).round() as u32;
                let repeats = if p.repeats > 0 { format!(" · montée ×{}", p.repeats + 1) } else { String::new() };
                let text = format!(
                    "{:.1} km · D+ {:.0} m · {}h{:02}\n{:.0} % sur chemins{repeats}",
                    p.meters / 1000.0,
                    p.climb,
                    time / 60,
                    time % 60,
                    p.trails * 100.0
                );
                ui.selectable_value(&mut g.chosen, i, text);
                ui.separator();
            }
            keep = ui
                .button(RichText::new("Garder ce tracé").strong())
                .on_hover_text("L'ajoute à tes tracés, pour l'ajuster, l'exporter ou l'envoyer sur la montre")
                .clicked();
        });
        if let Some(note) = g.shortfall() {
            ui.label(RichText::new(note).color(ui.visuals().warn_fg_color));
        }
        if g.chosen != before {
            self.fit_view();
        }
        if keep {
            self.keep_proposal();
        }
    }

    /// Renvoie l'identifiant de la séance à envoyer avec le tracé, s'il vient de l'être.
    fn summary(&mut self, ui: &mut egui::Ui, track: &Track, layout: Option<&Layout>, export_dir: &mut String) -> Option<u64> {
        ui.add_space(4.0);
        let elevations = track.elevations();
        let climb = elevations.as_ref().map(|e| route::climb(e));
        let route = self.routes.get_mut(self.selected)?;
        let workout = route.workout.filter(|_| layout.is_some());
        let failed = route.leg_keys().find(|k| self.failed.contains_key(k));
        let (mut export, mut send) = (false, false);
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(format!("{:.1} km", track.length() / 1000.0)).strong().size(18.0));
            let text = match &climb {
                Some(c) => format!("D+ {:.0} m   D− {:.0} m", c.up, c.down),
                None => "D+ –   D− –".into(),
            };
            ui.label(RichText::new(text).strong().size(18.0));
            if let Some(c) = &climb {
                let seconds = layout.map_or(route::estimated_time(route.pace, track.length(), c.up), |l| l.seconds);
                let minutes = (seconds / 60.0).round() as u32;
                ui.label(RichText::new(format!("≈ {}h{:02}", minutes / 60, minutes % 60)).size(18.0))
                    .on_hover_text("Estimation : 100 m de montée comptent comme 1 km de plat");
            }
            ui.separator();
            if layout.is_some() {
                paces_menu(ui, &mut self.paces);
            } else {
                ui.label("Allure sur le plat :");
                ui.add(two_units(&mut route.pace, ":").range(180..=1200));
                ui.label("/km");
            }
            ui.separator();
            let busy = self.in_flight.is_some();
            let hint = if busy { "Calcul du tracé en cours" } else { "Le tracé n'est pas complet" };
            let ready = track.complete && !busy;
            let (label, help) = match workout {
                Some(_) => ("Envoyer séance et tracé", "La séance et le tracé, avec des repères aux bifurcations et aux sommets"),
                None => ("Envoyer sur la montre", "Avec des repères aux bifurcations et aux sommets"),
            };
            send = ui
                .add_enabled(ready, egui::Button::new(RichText::new(label).strong()))
                .on_hover_text(help)
                .on_disabled_hover_text(hint)
                .clicked();
            let button = egui::Button::new("Exporter en .gpx");
            export = ui.add_enabled(ready, button).on_disabled_hover_text(hint).clicked();
            if busy {
                ui.spinner();
            }
        });
        if let Some(note) = layout.and_then(|l| layout_note(l, track)) {
            ui.label(RichText::new(note).color(ui.visuals().warn_fg_color));
        }
        let sent = send && self.send_to_watch(track, export_dir);
        if export {
            self.export(ui.ctx(), &self.routes[self.selected].name, track);
        }
        if let Some(key) = failed {
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().warn_fg_color, format!("⚠ Tronçon en pointillés : {}", self.failed[&key]));
                if ui.button("Réessayer").clicked() {
                    self.failed.clear();
                }
            });
        } else if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).weak());
        }
        workout.filter(|_| sent)
    }

    // -----------------------------------------------------------------------
    // Carte

    fn map(&mut self, ui: &mut egui::Ui, track: Option<&Track>, layout: Option<&Layout>) {
        if self.online && self.tiles.is_none() {
            let options = || HttpOptions {
                cache: storage::tiles_cache(),
                user_agent: Some(walkers::HeaderValue::from_static(concat!("parcours/", env!("CARGO_PKG_VERSION")))),
                ..Default::default()
            };
            self.tiles = Some(match self.basemap {
                Basemap::Ign => HttpTiles::with_options(PlanIgn, options(), ui.ctx().clone()),
                Basemap::OpenTopo => {
                    let source = sources::OpenTopoMap(sources::OpenTopoServer::A);
                    HttpTiles::with_options(source, options(), ui.ctx().clone())
                }
            });
        }
        let rect = ui.available_rect_before_wrap();
        self.map_size = rect.size();
        let home = lon_lat(FRANCE.0, FRANCE.1);

        // Avant d'afficher la carte : si la souris attrape un point ou le tracé, la carte ne doit
        // pas glisser avec.
        let projector = Projector::new(rect, &MercatorProjection, &self.memory, home);
        let mouse = ui.input(|i| i.pointer.latest_pos()).filter(|p| rect.contains(*p));
        let target = mouse.and_then(|p| self.target_at(&projector, track, p));
        if ui.input(|i| i.pointer.primary_pressed()) {
            self.pressed = target;
        }
        let pan = if self.pressed.is_some() { DragPanButtons::empty() } else { DragPanButtons::PRIMARY };

        let tiles = self.tiles.as_mut().map(|t| t as &mut dyn walkers::Tiles);
        let response = Map::new(tiles, &mut self.memory, home)
            .zoom_with_ctrl(false)
            .drag_pan_buttons(pan)
            .show(ui, |_, _, _, _| ())
            .response;
        // La carte vient peut-être de bouger.
        let projector = Projector::new(rect, &MercatorProjection, &self.memory, home);
        self.map_hovered = response.hovered();
        self.edit(&response, &projector, target);

        let painter = ui.painter().with_clip_rect(rect);
        if let Some(track) = track {
            self.draw_track(&painter, &projector, track, layout);
        } else if let Some(start) = self.generator.as_ref().and_then(|g| g.start) {
            draw_start(&painter, screen(&projector, start));
        }
        if let Some(track) = track
            && response.hovered()
            && let Some(p) = response.hover_pos()
            && self.dragged.is_empty()
        {
            let near = nearest(&projector, track, p).filter(|(_, d)| *d <= GRAB);
            self.cursor = near.map(|(i, _)| track.points[i].dist);
        }
        let credits = match self.basemap {
            Basemap::Ign => "© IGN · chemins © contributeurs OpenStreetMap (BRouter)",
            Basemap::OpenTopo => "© contributeurs OpenStreetMap, SRTM · © OpenTopoMap (CC-BY-SA) · BRouter",
        };
        let hint = match self.routes.get(self.selected) {
            _ if self.generator.is_some() => "Clique sur la carte pour choisir le départ.",
            _ if self.preview.is_some() => "Tracé de la montre : clique sur « Modifier » pour l'ajuster.",
            None => "Crée un tracé avec « + Tracé » ou importe un GPX.",
            Some(r) if r.waypoints.is_empty() => "Clique sur la carte pour placer le départ.",
            Some(r) if r.waypoints.len() == 1 => "Clique plus loin : le tracé suivra les chemins.",
            _ => "Clic : ajouter · Glisser un point ou le tracé : ajuster · Clic droit sur un point : supprimer",
        };
        for (text, corner, align) in [(credits, rect.right_bottom(), Align2::RIGHT_BOTTOM), (hint, rect.left_top(), Align2::LEFT_TOP)] {
            let galley = painter.layout_no_wrap(text.into(), FontId::proportional(12.0), Color32::from_gray(30));
            let area = align.anchor_size(corner, galley.size() + vec2(10.0, 6.0));
            painter.rect_filled(area, 0.0, Color32::from_white_alpha(215));
            painter.galley(area.min + vec2(5.0, 3.0), galley, Color32::from_gray(30));
        }
    }

    /// Répond aux clics et aux glissements sur la carte.
    fn edit(&mut self, response: &egui::Response, projector: &Projector, target: Option<Target>) {
        let pressed = self.pressed;
        if !response.is_pointer_button_down_on() {
            self.pressed = None;
        }
        let position = response.interact_pointer_pos().map(|p| {
            let p = projector.unproject(p.to_vec2());
            Pos::new(p.x(), p.y())
        });

        if let Some(g) = &mut self.generator {
            if response.clicked() && g.running.is_none() && position.is_some() {
                g.start = position;
                g.proposals.clear();
                g.message.clear();
            }
            return;
        }
        if self.preview.is_some() {
            return;
        }
        let Some(route) = self.routes.get_mut(self.selected) else { return };

        if response.drag_started_by(egui::PointerButton::Primary) {
            match (pressed, position) {
                (Some(Target::Waypoint(i)), _) => self.dragged = route.same_place(i),
                (Some(Target::Line(i)), Some(pos)) => {
                    route.insert(i, pos);
                    self.dragged = vec![i];
                }
                _ => {}
            }
        }
        if let Some(pos) = position
            && response.dragged_by(egui::PointerButton::Primary)
        {
            self.dragged.iter().for_each(|&i| route.move_to(i, pos));
        }
        if !response.dragged() {
            self.dragged.clear();
        }

        if response.clicked() {
            // Cliquer sur un point existant y fait repasser : c'est aussi ainsi qu'on ferme une boucle.
            let pos = match target {
                Some(Target::Waypoint(i)) => Some(route.waypoints[i].pos),
                _ => position,
            };
            if let Some(pos) = pos {
                route.push(pos, leg_kind(self.straight));
            }
        } else if response.secondary_clicked()
            && let Some(Target::Waypoint(i)) = target
        {
            route.remove(i);
        }
        if response.hovered() && (target.is_some() || !self.dragged.is_empty()) {
            response.ctx.set_cursor_icon(egui::CursorIcon::PointingHand);
        }
    }

    /// Position affichée d'un point : sur le chemin rejoint, plutôt qu'à l'endroit exact du clic.
    fn shown_pos(&self, route: &Route, i: usize) -> Pos {
        let trail = |key: LegKey| self.legs.get(&key).filter(|_| key.kind == LegKind::Trail);
        let arriving = (i > 0).then(|| trail(route.leg(i))).flatten().and_then(|l| l.last());
        let leaving = || (i + 1 < route.waypoints.len()).then(|| trail(route.leg(i + 1))).flatten().and_then(|l| l.first());
        arriving.or_else(leaving).map_or(route.waypoints[i].pos, |p| p.pos)
    }

    fn target_at(&self, projector: &Projector, track: Option<&Track>, mouse: Pos2) -> Option<Target> {
        if !self.is_editing() {
            return None;
        }
        let route = self.routes.get(self.selected)?;
        let waypoint = (0..route.waypoints.len())
            .rev()
            .map(|i| (i, screen(projector, self.shown_pos(route, i)).distance(mouse)))
            .filter(|(_, d)| *d <= GRAB)
            .min_by(|a, b| a.1.total_cmp(&b.1));
        if let Some((i, _)) = waypoint {
            return Some(Target::Waypoint(i));
        }
        let (i, distance) = nearest(projector, track?, mouse)?;
        (distance <= GRAB).then(|| Target::Line(track.map_or(1, |t| t.points[i].leg)))
    }

    fn draw_track(&self, painter: &egui::Painter, projector: &Projector, track: &Track, layout: Option<&Layout>) {
        let halo = Stroke::new(7.0, Color32::from_white_alpha(200));
        // Un trait continu par suite de tronçons calculés, des pointillés pour les autres.
        // Une couleur par étape de la séance.
        let from = |dist: f64| layout.and_then(|l| l.at(dist)).map(|s| s.from);
        let mut runs: Vec<(bool, Color32, Vec<Pos2>)> = track
            .points
            .chunk_by(|a, b| a.known == b.known && from(a.dist) == from(b.dist))
            .map(|run| {
                let mut points: Vec<Pos2> = Vec::new();
                for p in run {
                    let p = screen(projector, p.pos);
                    if points.last().is_none_or(|last| last.distance(p) > 1.0) {
                        points.push(p);
                    }
                }
                (run[0].known, section_color(layout, run[0].dist), points)
            })
            .collect();
        // Pas de trou là où la couleur change.
        for i in 1..runs.len() {
            if runs[i].0 && runs[i - 1].0 {
                let joint = runs[i].2.first().copied();
                runs[i - 1].2.extend(joint);
            }
        }
        for (known, _, points) in &runs {
            if *known {
                painter.add(Shape::line(points.clone(), halo));
            }
        }
        // Petits chevrons pour le sens de parcours.
        let mut since = 60.0;
        for (known, color, points) in runs {
            if !known {
                painter.extend(Shape::dashed_line(&points, Stroke::new(2.5, color), 8.0, 6.0));
                continue;
            }
            for pair in points.windows(2) {
                since += pair[0].distance(pair[1]);
                if since > 120.0 && pair[0].distance(pair[1]) > 2.0 {
                    since = 0.0;
                    let dir = (pair[1] - pair[0]).normalized() * 7.0;
                    let tip = pair[1];
                    let wings = [tip - dir + dir.rot90() * 0.8, tip, tip - dir - dir.rot90() * 0.8];
                    painter.add(Shape::line(wings.to_vec(), Stroke::new(2.5, color)));
                }
            }
            painter.add(Shape::line(points, Stroke::new(3.5, color)));
        }
        let Some(route) = self.shown_route() else { return };
        for i in (0..route.waypoints.len()).rev() {
            let center = screen(projector, self.shown_pos(route, i));
            if i == 0 {
                draw_start(painter, center);
            } else if self.is_editing() {
                painter.circle(center, 5.5, Color32::WHITE, Stroke::new(2.5, TRACK));
            }
        }
        if let Some(i) = self.cursor.and_then(|d| track.at(d)) {
            painter.circle(screen(projector, track.points[i].pos), 7.0, Color32::from_gray(20), Stroke::new(2.5, Color32::WHITE));
        }
    }

    // -----------------------------------------------------------------------
    // Profil d'altitude

    fn profile(&mut self, ui: &mut egui::Ui, track: &Track, layout: Option<&Layout>) {
        let (rect, response) = ui.allocate_exact_size(ui.available_size(), Sense::hover());
        let painter = ui.painter().with_clip_rect(rect);
        let (weak, text) = (ui.visuals().weak_text_color(), ui.visuals().text_color());
        let font = FontId::proportional(11.0);
        let Some(elevations) = track.elevations().filter(|_| track.length() > 1.0) else {
            let message = match self.shown_route() {
                Some(r) if r.waypoints.len() < 2 => "Le profil d'altitude apparaîtra ici.",
                _ if self.in_flight.is_some() => "Calcul des altitudes…",
                _ => "Altitudes indisponibles pour une partie du tracé.",
            };
            painter.text(rect.center(), Align2::CENTER_CENTER, message, FontId::proportional(13.0), weak);
            return;
        };
        // Une ligne de plus en haut pour le nom des étapes.
        let top = if layout.is_some() { 36.0 } else { 18.0 };
        let plot = Rect::from_min_max(rect.min + vec2(48.0, top), rect.max - vec2(12.0, 20.0));
        if plot.width() < 50.0 || plot.height() < 20.0 {
            return;
        }
        let (min, max) = elevations.iter().fold((f64::MAX, f64::MIN), |(a, b), &e| (a.min(e), b.max(e)));
        // Au moins 50 m d'amplitude : un terrain plat doit avoir l'air plat.
        let middle = (min + max) / 2.0;
        let (low, high) = (min.min(middle - 25.0), max.max(middle + 25.0));
        let y_step = nice_step((high - low) / (plot.height() as f64 / 30.0).max(1.0));
        let first_tick = (low / y_step).ceil();
        let length = track.length();
        let at = |dist: f64, ele: f64| {
            let y = plot.bottom() - ((ele - low) / (high - low)) as f32 * plot.height();
            Pos2::new(plot.left() + (dist / length) as f32 * plot.width(), y)
        };

        let grid = Stroke::new(1.0, weak.gamma_multiply(0.25));
        for i in 0..=(high / y_step - first_tick).max(0.0) as usize {
            let ele = (first_tick + i as f64) * y_step;
            let y = at(0.0, ele).y;
            painter.hline(plot.x_range(), y, grid);
            painter.text(Pos2::new(plot.left() - 6.0, y), Align2::RIGHT_CENTER, format!("{ele:.0} m"), font.clone(), weak);
        }
        let km = length / 1000.0;
        let x_step = nice_step(km / (plot.width() as f64 / 70.0).max(1.0));
        for i in 0..=(km / x_step + 1e-9) as usize {
            let d = i as f64 * x_step;
            let label = if x_step < 1.0 { format!("{d:.1} km") } else { format!("{d:.0} km") };
            let x = at(d * 1000.0, low).x;
            let align = match i {
                0 => Align2::LEFT_TOP,
                _ if x > plot.right() - 15.0 => Align2::RIGHT_TOP,
                _ => Align2::CENTER_TOP,
            };
            painter.text(Pos2::new(x, plot.bottom() + 4.0), align, label, font.clone(), weak);
        }

        // Une colonne par pixel au plus : assez fin, et le remplissage reste simple à trianguler.
        let mut line: Vec<(Pos2, Color32)> = Vec::new();
        for (p, &e) in track.points.iter().zip(&elevations) {
            let (dist, p) = (p.dist, at(p.dist, e));
            if line.last().is_none_or(|last| p.x - last.0.x >= 1.0) {
                line.push((p, section_color(layout, dist)));
            }
        }
        // D'un seul tenant par couleur, chaque morceau commençant où finit le précédent.
        let mut start = 0;
        for piece in line.chunk_by(|a, b| a.1 == b.1) {
            let color = piece[0].1;
            let end = start + piece.len();
            let points: Vec<Pos2> = line[start.saturating_sub(1)..end].iter().map(|p| p.0).collect();
            start = end;
            let mut area = egui::Mesh::default();
            for (i, p) in points.iter().enumerate() {
                area.colored_vertex(*p, color.gamma_multiply(0.22));
                area.colored_vertex(Pos2::new(p.x, plot.bottom()), color.gamma_multiply(0.22));
                if i > 0 {
                    let v = 2 * i as u32;
                    area.add_triangle(v - 2, v - 1, v);
                    area.add_triangle(v - 1, v, v + 1);
                }
            }
            painter.add(area);
            painter.add(Shape::line(points, Stroke::new(2.0, color)));
        }
        if let Some(layout) = layout {
            for section in &layout.sections {
                let (left, right) = (at(section.from, low).x, at(section.to, low).x);
                if section.from > 0.0 {
                    painter.vline(left, (plot.top() - 16.0)..=plot.bottom(), Stroke::new(1.0, weak.gamma_multiply(0.6)));
                }
                // Le plus détaillé des noms qui tient dans la largeur de l'étape.
                let (full, short) = section_labels(layout, section);
                let label = [full, short].into_iter().find_map(|label| {
                    let galley = painter.layout_no_wrap(label, font.clone(), text);
                    (galley.size().x + 8.0 <= right - left).then_some(galley)
                });
                if let Some(galley) = label {
                    painter.galley(Pos2::new((left + right - galley.size().x) / 2.0, plot.top() - 17.0), galley, text);
                }
            }
        }

        if let Some(p) = response.hover_pos() {
            self.cursor = Some(((p.x - plot.left()) / plot.width()).clamp(0.0, 1.0) as f64 * length);
        } else if !self.map_hovered {
            self.cursor = None;
        }
        let Some(i) = self.cursor.and_then(|d| track.at(d)) else { return };
        let here = at(track.points[i].dist, elevations[i]);
        painter.vline(here.x, plot.y_range(), Stroke::new(1.0, weak));
        painter.circle(here, 5.0, section_color(layout, track.points[i].dist), Stroke::new(2.0, ui.visuals().panel_fill));
        // Le « + 0.0 » évite d'afficher « -0 % ».
        let slope = track.slope(&elevations, i).round() + 0.0;
        let mut label = format!("{:.2} km · {:.0} m · pente {slope:+.0} %", track.points[i].dist / 1000.0, elevations[i]);
        if let Some((l, section)) = layout.and_then(|l| Some((l, l.at(track.points[i].dist)?))) {
            label = format!("{label} · {}", section_labels(l, section).0);
        }
        let galley = painter.layout_no_wrap(label, FontId::proportional(12.0), text);
        let x = (here.x - galley.size().x / 2.0).clamp(plot.left(), (plot.right() - galley.size().x).max(plot.left()));
        painter.galley(Pos2::new(x, rect.top()), galley, text);
    }
}

fn section_color(layout: Option<&Layout>, dist: f64) -> Color32 {
    layout.and_then(|l| l.part(l.at(dist)?)).map_or(TRACK, |part| ZONES[part.zone as usize - 1])
}

/// Description complète et description courte d'une partie du tracé.
fn section_labels(layout: &Layout, section: &Section) -> (String, String) {
    let Some(part) = layout.part(section) else { return ("après la séance".into(), "après".into()) };
    let up = section.up.map_or(String::new(), |up| format!(" · D+ {up:.0} m"));
    (part.label() + &up, part.title.clone())
}

/// Ce qui ne colle pas entre la séance et le tracé, s'il y a lieu.
fn layout_note(layout: &Layout, track: &Track) -> Option<String> {
    if layout.missing > 120.0 && layout.missing > 0.05 * layout.seconds {
        return Some(format!("⚠ La séance dure environ {:.0} min de plus que le tracé.", layout.missing / 60.0));
    }
    let rest = layout.sections.last().filter(|s| s.part.is_none()).map_or(0.0, |s| s.to - s.from);
    if rest > 300.0 && rest > 0.05 * track.length() {
        return Some(format!("⚠ La séance se termine environ {:.1} km avant la fin du tracé.", rest / 1000.0));
    }
    plan::has_open_parts(&layout.parts)
        .then(|| "Les étapes au bouton Lap n'ont pas de longueur connue : la position des suivantes est approximative.".into())
}

/// Allures sur le plat dans chaque zone, dont dépend la place des étapes sur le tracé.
fn paces_menu(ui: &mut egui::Ui, paces: &mut Paces) {
    let help = "Tes allures habituelles sur le plat : elles servent à situer les étapes sur le tracé";
    let config = egui::containers::menu::MenuConfig::new().close_behavior(egui::PopupCloseBehavior::CloseOnClickOutside);
    let button = egui::containers::menu::MenuButton::new("Allures par zone ⏷").config(config);
    let (response, _) = button.ui(ui, |ui| {
        for (i, pace) in paces.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.colored_label(ZONES[i], "⏺");
                ui.label(format!("Z{}", i + 1));
                ui.add(two_units(pace, ":").range(150..=1200));
                ui.label("/km");
            });
        }
    });
    response.on_hover_text(help);
}

/// Dossier `NewFiles` de la montre : celui réglé dans l'onglet Séances, sauf si ce n'est pas (ou
/// plus) celui d'une montre branchée.
fn watch_dir(export_dir: &mut String) -> Option<PathBuf> {
    let known = PathBuf::from(export_dir.trim());
    if !export_dir.trim().is_empty() && known.parent().is_some_and(|p| p.is_dir()) {
        return Some(known);
    }
    let found = storage::detect_watch()?;
    *export_dir = found.display().to_string();
    Some(found)
}

fn draw_start(painter: &egui::Painter, center: Pos2) {
    painter.circle(center, 8.0, TRACK, Stroke::new(2.0, Color32::WHITE));
    painter.text(center, Align2::CENTER_CENTER, "D", FontId::proportional(11.0), Color32::WHITE);
}

/// Champ en deux unités (« 6:30 » ou « 1h30 »), stocké dans la plus petite.
fn two_units<'a>(value: &'a mut u32, separator: &'static str) -> DragValue<'a> {
    DragValue::new(value)
        .speed(1.0)
        .custom_formatter(move |v, _| format!("{}{separator}{:02}", v as u32 / 60, v as u32 % 60))
        .custom_parser(move |s| {
            let (big, small) = s.split_once(separator).unwrap_or((s, "0"));
            let small = if small.trim().is_empty() { "0" } else { small };
            Some(big.trim().parse::<f64>().ok()? * 60.0 + small.trim().parse::<f64>().ok()?)
        })
}

fn search_id() -> egui::Id {
    egui::Id::unique("aller_a")
}

fn leg_kind(straight: bool) -> LegKind {
    if straight { LegKind::Straight } else { LegKind::Trail }
}

fn screen(projector: &Projector, pos: Pos) -> Pos2 {
    projector.project(lon_lat(pos.lon(), pos.lat())).to_pos2()
}

/// Point du tracé le plus proche de la souris, parmi les extrémités du segment le plus proche,
/// et distance en pixels à ce segment.
fn nearest(projector: &Projector, track: &Track, mouse: Pos2) -> Option<(usize, f32)> {
    let points: Vec<Pos2> = track.points.iter().map(|p| screen(projector, p.pos)).collect();
    let (i, distance) = points
        .windows(2)
        .enumerate()
        .map(|(i, w)| (i, segment_distance(mouse, w[0], w[1])))
        .min_by(|a, b| a.1.total_cmp(&b.1))?;
    // Toujours le second point du segment s'il ouvre un nouveau tronçon : c'est le sien.
    let second = track.points[i].leg != track.points[i + 1].leg || points[i + 1].distance(mouse) < points[i].distance(mouse);
    Some((if second { i + 1 } else { i }, distance))
}

fn segment_distance(p: Pos2, a: Pos2, b: Pos2) -> f32 {
    let ab = b - a;
    let t = if ab.length_sq() > 0.0 { ((p - a).dot(ab) / ab.length_sq()).clamp(0.0, 1.0) } else { 0.0 };
    p.distance(a + ab * t)
}

/// Arrondit un pas de graduation à 1, 2 ou 5 fois une puissance de dix.
fn nice_step(raw: f64) -> f64 {
    let power = 10f64.powf(raw.max(1e-3).log10().floor());
    [1.0, 2.0, 5.0, 10.0].into_iter().map(|m| m * power).find(|s| *s >= raw * 0.999).unwrap_or(10.0 * power)
}

#[cfg(test)]
mod tests {
    use super::*;
    use egui::{Modifiers, PointerButton, pos2};

    /// Onglet sans fenêtre ni réseau, piloté à la souris.
    struct Robot {
        ctx: egui::Context,
        tab: RoutesTab,
        lib: Library,
        sent: Option<u64>,
        time: f64,
    }

    impl Robot {
        fn new() -> Self {
            let mut tab = RoutesTab::offline();
            tab.routes.push(Route::new("essai"));
            tab.memory.set_zoom(14.0).unwrap();
            let mut robot = Self { ctx: egui::Context::default(), tab, lib: Library::default(), sent: None, time: 0.0 };
            (0..3).for_each(|_| robot.frame(vec![]));
            robot
        }

        fn frame(&mut self, events: Vec<egui::Event>) {
            self.time += 0.1;
            let input = egui::RawInput {
                time: Some(self.time),
                events,
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, vec2(1180.0, 760.0))),
                ..Default::default()
            };
            let tab = &mut self.tab;
            let lib = &mut self.lib;
            self.ctx.run_ui(input, |ui| self.sent = self.sent.or(tab.show(ui, lib))).textures_delta.clear();
        }

        fn button(&mut self, pos: Pos2, button: PointerButton, pressed: bool) {
            self.frame(vec![egui::Event::PointerButton { pos, button, pressed, modifiers: Modifiers::NONE }]);
        }

        fn click(&mut self, pos: Pos2, button: PointerButton) {
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.button(pos, button, true);
            self.button(pos, button, false);
            // Au-delà du délai de double-clic.
            self.time += 1.0;
            self.frame(vec![]);
        }

        fn drag(&mut self, from: Pos2, to: Pos2) {
            self.frame(vec![egui::Event::PointerMoved(from)]);
            self.button(from, PointerButton::Primary, true);
            self.frame(vec![egui::Event::PointerMoved(from.lerp(to, 0.5))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.button(to, PointerButton::Primary, false);
            self.frame(vec![]);
        }

        fn key(&mut self, key: egui::Key, modifiers: Modifiers) {
            let event = |pressed| egui::Event::Key { key, physical_key: None, pressed, repeat: false, modifiers };
            self.frame(vec![event(true), event(false)]);
            self.frame(vec![]);
        }

        fn route(&self) -> &Route {
            &self.tab.routes[0]
        }
    }

    const A: Pos2 = pos2(500.0, 250.0);
    const B: Pos2 = pos2(700.0, 250.0);
    const C: Pos2 = pos2(700.0, 400.0);

    #[test]
    fn draw_adjust_and_undo() {
        let mut r = Robot::new();
        for p in [A, B, C] {
            r.click(p, PointerButton::Primary);
        }
        assert_eq!(r.route().waypoints.len(), 3);
        let drawn = r.route().clone();
        let view = r.tab.view();

        // Glisser le tracé insère un point ; la carte ne bouge pas.
        r.drag(pos2(600.0, 250.0), pos2(600.0, 200.0));
        assert_eq!(r.route().waypoints.len(), 4);
        assert_eq!(r.route().waypoints[2], drawn.waypoints[1]);
        assert_eq!(r.tab.view(), view);
        r.key(egui::Key::Z, Modifiers::COMMAND);
        assert_eq!(r.route(), &drawn, "un seul Ctrl+Z annule tout le glissement");

        // Glisser un point le déplace.
        r.drag(B, pos2(760.0, 300.0));
        assert_eq!(r.route().waypoints.len(), 3);
        assert_ne!(r.route().waypoints[1], drawn.waypoints[1]);
        r.key(egui::Key::Z, Modifiers::COMMAND);

        // Glisser à côté déplace la carte, pas le tracé.
        r.drag(pos2(400.0, 420.0), pos2(420.0, 420.0));
        assert_eq!(r.route(), &drawn);
        assert_ne!(r.tab.view(), view);
    }

    #[test]
    fn close_loop_and_remove() {
        let mut r = Robot::new();
        for p in [A, B, C, A] {
            r.click(p, PointerButton::Primary);
        }
        assert!(r.route().is_loop(), "cliquer sur le départ ferme la boucle");
        r.drag(A, pos2(450.0, 300.0));
        assert!(r.route().is_loop(), "départ et arrivée se déplacent ensemble");
        r.click(B, PointerButton::Secondary);
        assert_eq!(r.route().waypoints.len(), 3);
        // Clic droit dans le vide : rien.
        r.click(pos2(350.0, 420.0), PointerButton::Secondary);
        assert_eq!(r.route().waypoints.len(), 3);
    }

    #[test]
    fn profile_and_view_with_known_legs() {
        let mut r = Robot::new();
        let points: Vec<Point> =
            (0..=300).map(|i| Point { pos: Pos::new(7.0, 48.0 + i as f64 * 1e-4), ele: Some(500.0 + i as f32) }).collect();
        r.tab.routes[0] = Route::import("i", &points, &mut r.tab.legs);
        r.tab.fit_view();
        r.frame(vec![]);
        let (lon, lat, zoom) = r.tab.view();
        assert!((lon - 7.0).abs() < 1e-6 && (lat - 48.015).abs() < 1e-6 && (11.0..16.0).contains(&zoom), "{lon} {lat} {zoom}");
        // Survoler le milieu du profil place le repère au milieu du tracé.
        r.frame(vec![egui::Event::PointerMoved(pos2(720.0, 690.0))]);
        r.frame(vec![]);
        let cursor = r.tab.cursor.expect("repère");
        assert!((cursor - 1667.0).abs() < 150.0, "{cursor}");
        // Quitter le profil l'efface.
        r.frame(vec![egui::Event::PointerMoved(pos2(100.0, 500.0))]);
        r.frame(vec![]);
        assert_eq!(r.tab.cursor, None);
    }

    #[test]
    fn generator_flow() {
        let mut r = Robot::new();
        r.tab.open_generator();
        r.frame(vec![]);
        // Un clic choisit le départ au lieu de modifier le tracé ouvert.
        r.click(A, PointerButton::Primary);
        assert!(r.route().waypoints.is_empty());
        let start = r.tab.generator.as_ref().unwrap().start.expect("départ");
        let ctx = r.ctx.clone();
        r.tab.generate(&ctx);
        let id = r.tab.generator.as_ref().unwrap().running.clone().unwrap();

        // Une vraie recherche, sur des chemins simulés.
        let goal = r.tab.generator.as_ref().unwrap().goal(start);
        let net = crate::network::tests::grid(start, 3600.0, 200.0, |x, y| 40.0 * ((x / 400.0).sin() + (y / 500.0).cos()));
        let effort = generator::Effort { time: std::time::Duration::from_secs(1), sketches: 500 };
        let list = generator::generate(&goal, &net, effort, |_| (), |_| true).unwrap();
        // La réponse d'une recherche abandonnée est ignorée.
        r.tab.tx.send(Event::Proposals(Arc::new(AtomicBool::new(false)), Ok(list.clone()))).unwrap();
        r.frame(vec![]);
        assert!(r.tab.generator.as_ref().unwrap().proposals.is_empty());
        r.tab.tx.send(Event::Proposals(id, Ok(list))).unwrap();
        (0..3).for_each(|_| r.frame(vec![]));
        assert!(!r.tab.generator.as_ref().unwrap().proposals.is_empty());

        r.tab.keep_proposal();
        r.frame(vec![]);
        assert!(r.tab.generator.is_none());
        assert_eq!((r.tab.routes.len(), r.tab.selected), (2, 1));
        assert!(r.tab.routes[1].is_loop() && r.tab.routes[1].track(&r.tab.legs).complete);
    }

    /// Voir, modifier puis remplacer, et supprimer un tracé de la montre.
    #[test]
    fn courses_on_the_watch() {
        let base = std::env::temp_dir().join(format!("parcours-courses-{}", std::process::id()));
        let courses = base.join("GARMIN/Courses");
        std::fs::create_dir_all(&courses).unwrap();
        let mut r = Robot::new();
        r.lib.export_dir = base.join("GARMIN/NewFiles").display().to_string();
        let points: Vec<Point> =
            (0..=300).map(|i| Point { pos: Pos::new(7.0, 48.0 + i as f64 * 1e-4), ele: Some(500.0 + i as f32) }).collect();
        let mut legs = Legs::new();
        for name in ["Lac", "Crête"] {
            let route = Route::import(name, &points, &mut legs);
            let bytes = course::encode(&route, &route.track(&legs), &[], std::time::SystemTime::now());
            std::fs::write(courses.join(format!("{name}.fit")), bytes).unwrap();
        }
        std::fs::write(courses.join("abime.fit"), b"rien").unwrap();
        let reload = |r: &mut Robot| {
            r.tab.watch_stale = true;
            r.frame(vec![]);
            for _ in 0..200 {
                std::thread::sleep(std::time::Duration::from_millis(10));
                r.frame(vec![]);
                if !r.tab.watch_loading && !r.tab.watch_stale {
                    break;
                }
            }
            r.tab.watch.as_ref().unwrap().courses.iter().map(|c| c.name.clone()).collect::<Vec<_>>()
        };
        assert_eq!(reload(&mut r), ["abime", "Crête", "Lac"]);
        let lake = &r.tab.watch.as_ref().unwrap().courses[2];
        assert!((lake.length - 3336.0).abs() < 10.0 && (lake.climb.unwrap() - 300.0).abs() < 10.0);
        assert!(r.tab.watch.as_ref().unwrap().courses[0].problem.is_some());

        // Aperçu : un clic sur la carte n'y change rien, et rien n'est ajouté.
        let (lake, ridge) = (courses.join("Lac.fit"), courses.join("Crête.fit"));
        r.tab.show_course(&lake);
        r.click(A, PointerButton::Primary);
        assert!(r.tab.routes.len() == 1 && r.route().waypoints.is_empty());

        // Modifié deux fois : un seul tracé, lié au fichier.
        r.tab.edit_course(&lake);
        r.tab.edit_course(&lake);
        assert!(r.tab.is_editing());
        assert_eq!((r.tab.routes.len(), r.tab.selected), (2, 1));
        r.frame(vec![]);
        let track = r.tab.routes[1].track(&r.tab.legs);
        let mut dir = r.lib.export_dir.clone();
        assert!(r.tab.send_to_watch(&track, &mut dir));
        assert!(!lake.exists() && ridge.exists(), "seul l'original est remplacé");
        assert!(r.tab.routes[1].watch_file.is_none());
        assert_eq!(reload(&mut r), ["abime", "Crête"]);
        assert_eq!(r.tab.watch.as_ref().unwrap().pending, ["Trace_Lac.fit"]);

        // Supprimé : l'aperçu se ferme, le tracé déjà ouvert n'est plus lié.
        r.tab.edit_course(&ridge);
        r.tab.show_course(&ridge);
        r.tab.delete_course(&ridge, "Crête");
        assert!(!ridge.exists() && r.tab.is_editing());
        assert!(r.tab.routes.iter().all(|route| route.watch_file.is_none()));
        std::fs::remove_dir_all(&base).unwrap();
    }

    #[test]
    fn climb_choices() {
        let mut r = Robot::new();
        r.tab.open_generator();
        let g = r.tab.generator.as_mut().unwrap();
        (g.climb, g.climb_max) = (1000.0, 400.0);
        let start = Pos::new(6.0, 48.0);
        let ranges = ClimbChoice::ALL.map(|choice| {
            g.climb_choice = choice;
            let range = g.goal(start).climb;
            (range.min, range.max)
        });
        let inf = f64::INFINITY;
        assert_eq!(ranges, [(0.0, inf), (1000.0, 1000.0), (0.0, 1000.0), (1000.0, inf), (400.0, 1000.0)]);
        r.frame(vec![]);
    }

    #[test]
    fn workout_on_a_route() {
        let mut r = Robot::new();
        r.lib.identify();
        let workout = r.lib.workouts[0].clone();
        r.tab.generate_for(&workout);
        r.frame(vec![]);
        // 15 min + 10 × (400 m + 1 min 30) + 10 min.
        let g = r.tab.generator.as_ref().unwrap();
        assert!(g.by_time && (54..=58).contains(&g.minutes), "{}", g.minutes);
        assert!(g.workout.is_some());

        // Le tracé gardé porte le nom de la séance, et ses étapes s'affichent.
        let points: Vec<Point> =
            (0..=900).map(|i| Point { pos: Pos::new(7.0, 48.0 + i as f64 * 1e-4), ele: Some(500.0 + (i % 100) as f32) }).collect();
        let route = Route::import("i", &points, &mut r.tab.legs);
        r.tab.back_to_editor();
        r.tab.add(Route { workout: Some(workout.id), ..route });
        r.tab.fit_view();
        (0..3).for_each(|_| r.frame(vec![]));
        let track = r.tab.routes[1].track(&r.tab.legs);
        let layout = r.tab.layout(&r.lib.workouts, &track).expect("étapes");
        assert_eq!(layout.parts.len(), 22);
        assert_eq!(section_color(Some(&layout), 100.0), ZONES[1]);
        assert_eq!(r.tab.for_workout(workout.id), Some(1));
        // Séance supprimée : le tracé reste utilisable.
        r.lib.workouts.clear();
        r.frame(vec![]);
        assert!(r.tab.layout(&r.lib.workouts, &track).is_none());
    }

    #[test]
    fn sends_to_watch() {
        let garmin = std::env::temp_dir().join(format!("parcours-montre-{}", std::process::id())).join("GARMIN");
        std::fs::create_dir_all(&garmin).unwrap();
        let points: Vec<Point> =
            (0..=300).map(|i| Point { pos: Pos::new(7.0, 48.0 + i as f64 * 1e-4), ele: Some(500.0 + i as f32) }).collect();
        let mut tab = RoutesTab::offline();
        let route = Route::import("Forêt 1", &points, &mut tab.legs);
        let track = route.track(&tab.legs);
        tab.add(route);
        let mut dir = garmin.join("NewFiles").display().to_string();
        assert!(tab.send_to_watch(&track, &mut dir));
        assert!(tab.status.starts_with("Envoyé"), "{}", tab.status);
        let bytes = std::fs::read(garmin.join("NewFiles/Trace_For_t_1.fit")).unwrap();
        assert!(fitparser::from_bytes(&bytes).is_ok());
        std::fs::remove_dir_all(garmin.parent().unwrap()).unwrap();
    }

    #[test]
    fn steps() {
        assert_eq!([0.3, 1.0, 13.0, 45.0].map(nice_step), [0.5, 1.0, 20.0, 50.0]);
    }
}
