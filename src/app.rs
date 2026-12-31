use crate::exercise::{CATALOG, Exercise};
use crate::fit;
use crate::history::{Gesture, History};
use crate::model::{Duration, Intensity, Node, Repeat, Sport, Step, Target, Workout};
use crate::routes_ui::RoutesTab;
use crate::storage::{self, Library};
use crate::update::{self, Release};
use crate::watch::{self, WatchWorkout};
use eframe::egui::{self, Color32, ComboBox, DragValue, RichText};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;

/// Contenu de la montre branchée.
struct WatchState {
    workouts: Vec<WatchWorkout>,
    /// Fichiers déposés dans `NewFiles` que la montre n'a pas encore importés.
    pending: Vec<String>,
}

/// Suppression en attente de confirmation.
#[derive(Clone, Copy)]
enum Deletion {
    /// Index dans la bibliothèque.
    Library(usize),
    /// Index dans `watch.workouts`.
    Watch(usize),
    /// Index dans les modèles.
    Template(usize),
}

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Workouts,
    Routes,
}

pub struct ParcoursApp {
    tab: Tab,
    routes: RoutesTab,
    lib: Library,
    selected: usize,
    status: String,
    saved_json: String,
    dirty_since: Option<f64>,
    /// `None` si la montre n'est pas branchée (ou le dossier d'export pas réglé).
    watch: Option<WatchState>,
    /// Étapes et répétitions cochées dans l'éditeur.
    selection: Selection,
    /// Annulation dans l'éditeur, pour l'entraînement ouvert.
    history: History<Workout, egui::Id>,
    /// Entraînement auquel s'appliquent `selection` et `history` : son index et la taille de la
    /// bibliothèque, car une suppression décale les index.
    selection_key: (usize, usize),
    confirm_delete: Option<Deletion>,
    /// Modèle à enregistrer à la place de celui de même nom, en attente de confirmation.
    confirm_replace: Option<Workout>,
    /// Réponse de la vérification de mise à jour, tant qu'elle n'est pas arrivée.
    update_rx: Option<std::sync::mpsc::Receiver<Release>>,
    /// Nouvelle version disponible (le bandeau disparaît si on le ferme).
    update: Option<Release>,
}

impl ParcoursApp {
    pub fn new(ctx: &egui::Context) -> Self {
        let mut lib = storage::load();
        let saved_json = storage::to_json(&lib);
        lib.identify();
        let mut app = Self {
            tab: Tab::Workouts,
            routes: RoutesTab::new(storage::load_routes()),
            lib,
            selected: 0,
            status: String::new(),
            saved_json,
            dirty_since: None,
            watch: None,
            selection: Selection::new(),
            history: History::new(),
            selection_key: (0, 0),
            confirm_delete: None,
            confirm_replace: None,
            update_rx: Some(update::check_in_background(ctx.clone())),
            update: None,
        };
        app.refresh_watch();
        app
    }

    fn refresh_watch(&mut self) {
        let export = PathBuf::from(self.lib.export_dir.trim());
        self.watch = watch::workouts_dir(&export)
            .map(|dir| WatchState { workouts: watch::list(&dir), pending: watch::pending(&export) });
        // Les index de la liste de la montre ont pu changer.
        if matches!(self.confirm_delete, Some(Deletion::Watch(_))) {
            self.confirm_delete = None;
        }
    }

    /// Sauvegarde automatique, au plus une fois par seconde.
    fn autosave(&mut self, now: f64) {
        let json = storage::to_json(&self.lib);
        if json == self.saved_json {
            self.dirty_since = None;
            return;
        }
        let since = *self.dirty_since.get_or_insert(now);
        if now - since > 1.0 {
            match storage::save_json(&json) {
                Ok(()) => self.saved_json = json,
                Err(e) => self.status = format!("Erreur de sauvegarde : {e}"),
            }
            self.dirty_since = None;
        }
    }

    fn export_selected(&mut self) {
        self.status = self.export_workout(self.selected);
    }

    /// Exporte un entraînement et renvoie le message à afficher.
    fn export_workout(&mut self, i: usize) -> String {
        let Some(w) = self.lib.workouts.get_mut(i) else { return String::new() };
        if self.lib.export_dir.trim().is_empty() {
            return "Choisis d'abord un dossier d'export (ou « Détecter la montre »).".into();
        }
        let bytes = fit::encode_workout(w, std::time::SystemTime::now());
        let dir = PathBuf::from(self.lib.export_dir.trim());
        let message = match storage::export(&dir, &fit::file_name(w), &bytes) {
            Ok(p) => {
                let mut msg = format!("Exporté : {}. Débranche la montre pour qu'elle l'importe.", p.display());
                // Modification d'un entraînement de la montre : on retire l'ancienne version.
                let old = w.watch_file.take();
                if let Some(old) = &old {
                    self.history.forget_watch_file(old);
                }
                if let Some(old) = old.filter(|old| old.is_file()) {
                    match std::fs::remove_file(&old) {
                        Ok(()) => msg.push_str(" L'ancienne version a été retirée de la montre."),
                        Err(e) => msg.push_str(&format!(" Impossible de retirer l'ancienne version : {e}")),
                    }
                }
                msg
            }
            Err(e) => format!("Échec de l'export : {e}"),
        };
        self.refresh_watch();
        message
    }

    /// Copie un entraînement de la montre dans la bibliothèque pour le modifier.
    fn edit_from_watch(&mut self, i: usize) {
        let Some(item) = self.watch.as_ref().and_then(|s| s.workouts.get(i)) else { return };
        let Some(workout) = item.workout.clone() else { return };
        let linked = self.lib.workouts.iter().position(|w| w.watch_file.as_deref() == Some(item.path.as_path()));
        self.selected = linked.unwrap_or_else(|| {
            self.lib.add(workout)
        });
        self.status = format!(
            "« {} » est ouvert dans l'éditeur : à l'export, il remplacera la version de la montre.",
            item.name
        );
    }

    fn delete_from_watch(&mut self, i: usize) {
        let Some(item) = self.watch.as_ref().and_then(|s| s.workouts.get(i)) else { return };
        let (path, name) = (item.path.clone(), item.name.clone());
        self.status = match std::fs::remove_file(&path) {
            Ok(()) => {
                self.history.forget_watch_file(&path);
                for w in &mut self.lib.workouts {
                    if w.watch_file.as_deref() == Some(path.as_path()) {
                        w.watch_file = None;
                    }
                }
                format!("« {name} » a été supprimé de la montre.")
            }
            Err(e) => format!("Impossible de supprimer « {name} » : {e}"),
        };
        self.refresh_watch();
    }

    fn watch_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.heading("Sur la montre");
            if ui.small_button("🔄").on_hover_text("Relire la montre").clicked() {
                self.refresh_watch();
            }
        });
        ui.separator();
        let Some(state) = &self.watch else {
            ui.label("Montre non détectée : branche-la, puis clique sur « Détecter la montre ».");
            return;
        };
        if !state.pending.is_empty() {
            ui.label(
                RichText::new("En attente d'import (débranche la montre pour qu'elle les intègre) :")
                    .color(Color32::from_rgb(230, 160, 40)),
            );
            for name in &state.pending {
                ui.label(RichText::new(format!("• {name}")).small());
            }
            ui.separator();
        }
        if state.workouts.is_empty() {
            ui.label("Aucun entraînement sur la montre.");
        }
        let mut edit = None;
        egui::ScrollArea::vertical().id_salt("montre").show(ui, |ui| {
            for (i, item) in state.workouts.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").on_hover_text("Supprimer de la montre").clicked() {
                        self.confirm_delete = Some(Deletion::Watch(i));
                    }
                    let editable = item.workout.is_some();
                    let mut button = ui
                        .add_enabled(editable, egui::Button::new("✏").small())
                        .on_disabled_hover_text(item.problem.clone().unwrap_or_default());
                    if item.lossy {
                        button = button.on_hover_text(
                            "Modifier (certains réglages non gérés par l'application seront simplifiés)",
                        );
                    } else {
                        button = button.on_hover_text("Modifier");
                    }
                    if button.clicked() {
                        edit = Some(i);
                    }
                    let label = ui.label(if editable { RichText::new(&item.name) } else { RichText::new(&item.name).weak() });
                    if let Some(w) = &item.workout {
                        label.on_hover_text(summary_text(w));
                    }
                });
            }
        });
        if let Some(i) = edit {
            self.edit_from_watch(i);
        }
    }

    fn update_banner(&mut self, ui: &mut egui::Ui) {
        if let Some(rx) = &self.update_rx {
            match rx.try_recv() {
                Ok(release) => {
                    self.update = Some(release);
                    self.update_rx = None;
                }
                Err(std::sync::mpsc::TryRecvError::Disconnected) => self.update_rx = None,
                Err(std::sync::mpsc::TryRecvError::Empty) => {}
            }
        }
        let Some(release) = &self.update else { return };
        let mut close = false;
        egui::Panel::top("mise_a_jour").show(ui, |ui| {
            ui.horizontal(|ui| {
                ui.label(
                    RichText::new(format!("La version {} de Parcours est disponible.", release.version))
                        .color(Color32::from_rgb(230, 160, 40))
                        .strong(),
                );
                ui.hyperlink_to("Télécharger", &release.url);
                ui.label(RichText::new(format!("(tu as la {})", update::CURRENT)).weak());
                close = ui.small_button("✖").on_hover_text("Masquer jusqu'au prochain lancement").clicked();
            });
        });
        if close {
            self.update = None;
        }
    }

    /// Enregistre l'entraînement sélectionné comme modèle.
    fn save_as_template(&mut self) {
        let Some(w) = self.lib.workouts.get(self.selected) else { return };
        let name = w.name.trim().to_string();
        if name.is_empty() {
            self.status = "Donne d'abord un nom à l'entraînement : ce sera celui du modèle.".into();
            return;
        }
        let template = Workout { id: 0, name, watch_file: None, ..w.clone() };
        match self.lib.templates.iter().find(|t| t.name == template.name) {
            Some(same) if *same == template => {
                self.status = format!("Le modèle « {} » est déjà à jour.", template.name);
            }
            Some(_) => self.confirm_replace = Some(template),
            None => {
                self.status = format!("Modèle « {} » enregistré.", template.name);
                self.lib.templates.push(template);
            }
        }
    }

    fn replace_dialog(&mut self, ctx: &egui::Context) {
        let Some(template) = &self.confirm_replace else { return };
        let mut confirmed = false;
        let mut cancelled = false;
        let modal = egui::Modal::new(egui::Id::unique("confirmer_remplacement")).show(ctx, |ui| {
            ui.heading("Remplacer le modèle ?");
            ui.label(format!("Un modèle « {} » existe déjà.", template.name));
            ui.label("Pour garder les deux, annule et change le nom de l'entraînement.");
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                confirmed = ui.button(RichText::new("Remplacer").strong()).clicked();
                cancelled = ui.button("Annuler").clicked();
            });
        });
        if confirmed {
            if let Some(template) = self.confirm_replace.take()
                && let Some(old) = self.lib.templates.iter_mut().find(|t| t.name == template.name)
            {
                self.status = format!("Modèle « {} » remplacé.", template.name);
                *old = template;
            }
        } else if cancelled || modal.should_close() {
            self.confirm_replace = None;
        }
    }

    fn templates_menu(&mut self, ui: &mut egui::Ui) {
        if self.lib.templates.is_empty() {
            ui.label("Aucun modèle. Ouvre un entraînement,\npuis « Enregistrer comme modèle ».");
            return;
        }
        let mut chosen = None;
        egui::ScrollArea::vertical().max_height(400.0).show(ui, |ui| {
            for (i, t) in self.lib.templates.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").on_hover_text("Supprimer ce modèle").clicked() {
                        self.confirm_delete = Some(Deletion::Template(i));
                    }
                    if ui.button(&t.name).on_hover_text(summary_text(t)).clicked() {
                        chosen = Some(t.clone());
                    }
                    if t.sport == Sport::Strength {
                        ui.label(RichText::new("muscu").small().weak());
                    }
                });
            }
        });
        if let Some(w) = chosen {
            self.add_workout(w);
        }
    }

    /// Ajoute un entraînement à la bibliothèque et l'ouvre.
    fn add_workout(&mut self, w: Workout) {
        self.selected = self.lib.add(w);
    }

    fn delete_dialog(&mut self, ctx: &egui::Context) {
        let Some(deletion) = self.confirm_delete else { return };
        let target = match deletion {
            Deletion::Library(i) => self.lib.workouts.get(i).map(|w| {
                let name = if w.name.is_empty() { "(sans nom)" } else { &w.name };
                let mut text = format!("« {name} » sera retiré de la bibliothèque.");
                if w.watch_file.is_some() {
                    text.push_str("\nSa version sur la montre est conservée.");
                }
                ("Supprimer de la bibliothèque ?", text)
            }),
            Deletion::Template(i) => self.lib.templates.get(i).map(|t| {
                (
                    "Supprimer le modèle ?",
                    format!("« {} » sera retiré des modèles. Les entraînements déjà créés sont conservés.", t.name),
                )
            }),
            Deletion::Watch(i) => self.watch.as_ref().and_then(|s| s.workouts.get(i)).map(|w| {
                ("Supprimer de la montre ?", format!("« {} » sera effacé définitivement de la montre.", w.name))
            }),
        };
        let Some((title, text)) = target else {
            self.confirm_delete = None;
            return;
        };
        let mut confirmed = false;
        let mut cancelled = false;
        let modal = egui::Modal::new(egui::Id::unique("confirmer_suppression")).show(ctx, |ui| {
            ui.heading(title);
            ui.label(text);
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                if ui.button(RichText::new("Supprimer").color(Color32::from_rgb(220, 70, 60))).clicked() {
                    confirmed = true;
                }
                if ui.button("Annuler").clicked() {
                    cancelled = true;
                }
            });
        });
        if confirmed {
            self.confirm_delete = None;
            match deletion {
                Deletion::Library(i) => self.delete_from_library(i),
                Deletion::Watch(i) => self.delete_from_watch(i),
                Deletion::Template(i) => {
                    if i < self.lib.templates.len() {
                        self.lib.templates.remove(i);
                    }
                }
            }
        } else if cancelled || modal.should_close() {
            self.confirm_delete = None;
        }
    }

    fn delete_from_library(&mut self, i: usize) {
        if i >= self.lib.workouts.len() {
            return;
        }
        self.lib.workouts.remove(i);
        // On garde la sélection sur le même entraînement.
        if self.selected > i {
            self.selected -= 1;
        }
        self.selected = self.selected.min(self.lib.workouts.len().saturating_sub(1));
    }

    fn library_panel(&mut self, ui: &mut egui::Ui) {
        ui.heading("Entraînements");
        ui.horizontal(|ui| {
            if ui.button("+ Course").on_hover_text("Nouvel entraînement de course à pied").clicked() {
                self.add_workout(Workout::new("Nouvel entraînement"));
            }
            if ui.button("+ Muscu").on_hover_text("Nouvelle séance de musculation").clicked() {
                self.add_workout(Workout::new_strength("Nouvelle séance"));
            }
        });
        ui.horizontal(|ui| {
            ui.menu_button("Modèles ⏷", |ui| self.templates_menu(ui));
            if ui.button("Dupliquer").clicked()
                && let Some(w) = self.lib.workouts.get(self.selected).cloned()
            {
                self.add_workout(Workout { name: format!("{} (copie)", w.name), watch_file: None, ..w });
            }
        });
        ui.separator();
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, w) in self.lib.workouts.iter().enumerate() {
                ui.horizontal(|ui| {
                    if ui.small_button("🗑").on_hover_text("Supprimer").clicked() {
                        self.confirm_delete = Some(Deletion::Library(i));
                    }
                    let name = if w.name.is_empty() { "(sans nom)" } else { &w.name };
                    if ui.selectable_label(i == self.selected, name).clicked() {
                        self.selected = i;
                    }
                    if w.sport == Sport::Strength {
                        ui.label(RichText::new("muscu").small().weak());
                    }
                    if w.watch_file.is_some() {
                        ui.label("⌚").on_hover_text("Remplacera sa version sur la montre à l'export");
                    }
                });
            }
        });
    }

    fn export_bar(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            ui.label("Dossier d'export :");
            ui.add(egui::TextEdit::singleline(&mut self.lib.export_dir).id(export_dir_id()).desired_width(320.0).hint_text("…/GARMIN/NewFiles"));
            if ui.button("Détecter la montre").clicked() {
                match storage::detect_watch() {
                    Some(p) => {
                        self.lib.export_dir = p.display().to_string();
                        self.status = "Montre trouvée.".into();
                        self.refresh_watch();
                    }
                    None => self.status = "Aucun volume avec un dossier GARMIN trouvé.".into(),
                }
            }
            let current = self.lib.workouts.get(self.selected);
            let label = match current {
                Some(w) if w.watch_file.is_some() => "Remplacer sur la montre",
                _ => "Exporter en .fit",
            };
            if ui.add_enabled(current.is_some(), egui::Button::new(RichText::new(label).strong())).clicked() {
                self.export_selected();
            }
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("v{}", update::CURRENT)).weak());
            });
        });
        if !self.status.is_empty() {
            ui.label(RichText::new(&self.status).weak());
        }
    }
}

/// Tient l'historique à jour et répond à Ctrl+Z, Ctrl+Maj+Z et Ctrl+Y (Cmd sur macOS), sauf si
/// `blocked`. Renvoie vrai si le document a changé.
/// À appeler avant l'éditeur, dont les champs de texte prendraient sinon ces touches.
pub fn undo_redo<T: Clone + PartialEq>(
    ctx: &egui::Context,
    history: &mut History<T, egui::Id>,
    document: &mut T,
    blocked: bool,
) -> bool {
    let focused = ctx.memory(|m| m.focused()).filter(|_| ctx.text_edit_focused());
    let (now, down, started) = ctx.input(|i| (i.time, i.pointer.any_down(), i.pointer.any_pressed()));
    let gesture = match focused {
        _ if down || started => Gesture::Pointer { started },
        Some(id) => Gesture::Typing(id),
        None => Gesture::None,
    };
    history.track(document, now, gesture);
    if blocked {
        return false;
    }
    use egui::{Key, Modifiers};
    // Avec Maj d'abord : `consume_key` ignore les Maj en trop.
    let (redo, undo) = ctx.input_mut(|i| {
        let redo = i.consume_key(Modifiers::COMMAND | Modifiers::SHIFT, Key::Z) | i.consume_key(Modifiers::COMMAND, Key::Y);
        (redo, i.consume_key(Modifiers::COMMAND, Key::Z))
    });
    // Pas au milieu d'un glissement, qui continuerait sur un autre état.
    !down && ((undo && history.undo(document)) || (redo && history.redo(document)))
}

/// Champ du dossier d'export, qui garde sa propre annulation.
fn export_dir_id() -> egui::Id {
    egui::Id::unique("dossier_export")
}

impl ParcoursApp {
    fn undo_redo(&mut self, ctx: &egui::Context) {
        let Some(w) = self.lib.workouts.get_mut(self.selected) else { return };
        let blocked = self.confirm_delete.is_some()
            || self.confirm_replace.is_some()
            || (ctx.text_edit_focused() && ctx.memory(|m| m.focused()) == Some(export_dir_id()));
        if undo_redo(ctx, &mut self.history, w, blocked) {
            self.selection.clear();
        }
    }

    fn panels(&mut self, ui: &mut egui::Ui) {
        self.update_banner(ui);
        egui::Panel::top("onglets").show(ui, |ui| {
            ui.add_space(4.0);
            ui.horizontal(|ui| {
                ui.selectable_value(&mut self.tab, Tab::Workouts, "🏃 Séances");
                ui.selectable_value(&mut self.tab, Tab::Routes, "🗺 Tracés");
            });
            ui.add_space(2.0);
        });
        match self.tab {
            Tab::Workouts => self.workouts_tab(ui),
            Tab::Routes => {
                // Le tracé vient d'être envoyé : sa séance l'accompagne.
                if let Some(id) = self.routes.show(ui, &mut self.lib)
                    && let Some(i) = self.lib.workouts.iter().position(|w| w.id == id)
                {
                    let message = self.export_workout(i);
                    self.routes.workout_sent(&message);
                }
            }
        }
    }

    fn workouts_tab(&mut self, ui: &mut egui::Ui) {
        egui::Panel::bottom("export").show(ui, |ui| {
            ui.add_space(4.0);
            self.export_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::left("bibliotheque").default_size(220.0).show(ui, |ui| self.library_panel(ui));
        egui::Panel::right("montre").default_size(240.0).show(ui, |ui| self.watch_panel(ui));
        let key = (self.selected, self.lib.workouts.len());
        if self.selection_key != key {
            self.selection_key = key;
            self.selection.clear();
            self.history = History::new();
        }
        self.undo_redo(ui.ctx());
        let mut action = None;
        let routes = &self.routes;
        egui::CentralPanel::default().show(ui, |ui| match self.lib.workouts.get_mut(self.selected) {
            Some(w) => action = workout_editor(ui, w, &mut self.selection, routes.for_workout(w.id)),
            None => {
                ui.label("Crée un entraînement avec « + Course », « + Muscu » ou un modèle.");
            }
        });
        match action {
            Some(EditorAction::SaveTemplate) => self.save_as_template(),
            Some(EditorAction::CreateRoute) => {
                if let Some(w) = self.lib.workouts.get(self.selected) {
                    self.routes.generate_for(w);
                    self.tab = Tab::Routes;
                }
            }
            Some(EditorAction::ShowRoute(i)) => {
                self.routes.open(i);
                self.tab = Tab::Routes;
            }
            None => {}
        }
        self.replace_dialog(&ui.ctx().clone());
        self.delete_dialog(&ui.ctx().clone());
    }
}

impl eframe::App for ParcoursApp {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.panels(ui);
        let now = ui.input(|i| i.time);
        self.autosave(now);
        if self.dirty_since.is_some() {
            ui.ctx().request_repaint_after(std::time::Duration::from_millis(500));
        }
        self.routes.autosave(ui.ctx(), now);
    }

    fn on_exit(&mut self, _gl: Option<&eframe::glow::Context>) {
        self.routes.save_now();
    }
}

// ---------------------------------------------------------------------------
// Éditeur

/// Ce que l'utilisateur demande depuis l'éditeur.
enum EditorAction {
    SaveTemplate,
    CreateRoute,
    /// Index du tracé.
    ShowRoute(usize),
}

/// `route` : tracé déjà associé à cet entraînement.
fn workout_editor(
    ui: &mut egui::Ui,
    w: &mut Workout,
    selection: &mut Selection,
    route: Option<usize>,
) -> Option<EditorAction> {
    let mut action = None;
    ui.horizontal(|ui| {
        ui.label("Nom :");
        ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(300.0));
        if ui
            .button("Enregistrer comme modèle")
            .on_hover_text("Pour recréer cet entraînement depuis le menu « Modèles »")
            .clicked()
        {
            action = Some(EditorAction::SaveTemplate);
        }
        if w.sport != Sport::Running {
            return;
        }
        if let Some(i) = route
            && ui.button("Voir son tracé").clicked()
        {
            action = Some(EditorAction::ShowRoute(i));
        }
        if ui
            .add_enabled(!w.nodes.is_empty(), egui::Button::new("Créer un tracé"))
            .on_hover_text("Cherche une boucle qui dure le temps de cette séance, avec le dénivelé de ton choix")
            .clicked()
        {
            action = Some(EditorAction::CreateRoute);
        }
    });
    ui.label(summary_text(w));
    let mut unlink = false;
    if let Some(path) = &w.watch_file {
        ui.horizontal(|ui| {
            let file = path.file_name().unwrap_or_default().to_string_lossy();
            ui.label(RichText::new(format!("⌚ Remplacera {file} sur la montre à l'export.")).weak());
            unlink = ui.small_button("Ne pas remplacer").clicked();
        });
    }
    if unlink {
        w.watch_file = None;
    }
    ui.separator();
    selection_bar(ui, &mut w.nodes, selection);
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        let mut editor = NodesEditor { sport: w.sport, selection, lists: Vec::new() };
        editor.show(ui, &mut w.nodes, &mut Vec::new());
        if drop_dragged_nodes(ui, &mut w.nodes, &editor.lists) {
            selection.clear();
        }
    });
    action
}

/// Chemins des éléments cochés (voir `DraggedNodes`). Vidée dès que l'ordre des éléments
/// change, puisque les chemins ne désignent alors plus les mêmes.
type Selection = BTreeSet<Vec<usize>>;

/// Vrai si une répétition contenant `path` est sélectionnée.
fn inside_selection(selection: &Selection, path: &[usize]) -> bool {
    (1..path.len()).any(|n| selection.contains(&path[..n]))
}

/// Sélection sans les éléments déjà contenus dans une répétition sélectionnée.
fn outermost(selection: &Selection) -> Vec<Vec<usize>> {
    selection.iter().filter(|p| !inside_selection(selection, p)).cloned().collect()
}

fn delete_selection(nodes: &mut Vec<Node>, selection: &Selection) {
    // De la fin vers le début : les chemins restants gardent leur sens.
    for path in outermost(selection).iter().rev() {
        let Some((&i, list)) = path.split_last() else { continue };
        if let Some(list) = list_at(nodes, list).filter(|l| i < l.len()) {
            list.remove(i);
        }
    }
}

/// Copie d'un bloc les éléments sélectionnés, à la suite du dernier d'entre eux. Dans
/// chaque répétition, les copies restent dans la répétition.
fn duplicate_selection(nodes: &mut Vec<Node>, selection: &Selection) {
    let mut by_list: BTreeMap<Vec<usize>, Vec<usize>> = BTreeMap::new();
    for mut path in outermost(selection) {
        if let Some(i) = path.pop() {
            by_list.entry(path).or_default().push(i);
        }
    }
    // De la fin vers le début, selon l'endroit où vont les copies.
    let mut groups: Vec<_> = by_list.into_iter().collect();
    groups.sort_by_key(|(list, items)| {
        let mut at = list.clone();
        at.extend(items.last());
        std::cmp::Reverse(at)
    });
    for (list, items) in groups {
        let Some(list) = list_at(nodes, &list) else { continue };
        let copies: Vec<Node> = items.iter().filter_map(|&i| list.get(i).cloned()).collect();
        let at = items.last().map_or(0, |i| i + 1).min(list.len());
        list.splice(at..at, copies);
    }
}

/// Actions sur les éléments cochés. Toujours affichée, pour que la liste ne bouge pas
/// quand on coche.
fn selection_bar(ui: &mut egui::Ui, nodes: &mut Vec<Node>, selection: &mut Selection) {
    ui.horizontal(|ui| {
        if ui.add_enabled(!nodes.is_empty(), egui::Button::new("Tout sélectionner")).clicked() {
            *selection = (0..nodes.len()).map(|i| vec![i]).collect();
        }
        let count = outermost(selection).len();
        if count == 0 {
            ui.label(RichText::new("Coche des éléments pour les déplacer, les dupliquer ou les supprimer ensemble.").weak());
            return;
        }
        if ui.button("Désélectionner").clicked() {
            selection.clear();
        }
        ui.separator();
        ui.label(if count == 1 { "1 élément :".to_string() } else { format!("{count} éléments :") });
        if ui.button("Dupliquer la sélection").clicked() {
            duplicate_selection(nodes, selection);
            selection.clear();
        }
        if ui.button("Supprimer la sélection").clicked() {
            delete_selection(nodes, selection);
            selection.clear();
        }
    });
}

enum Action {
    Up(usize),
    Down(usize),
    Duplicate(usize),
    Delete(usize),
}

/// Étapes et répétitions en cours de glisser-déposer : leurs chemins, c'est-à-dire l'index
/// à suivre à chaque niveau de répétition. Mêmes conditions que pour `move_nodes`.
struct DraggedNodes(Vec<Vec<usize>>);

/// Position à l'écran d'une liste d'étapes (tout l'entraînement ou une répétition).
struct ListArea {
    /// Chemin de la répétition ; vide pour l'entraînement lui-même.
    path: Vec<usize>,
    rect: egui::Rect,
    items: Vec<egui::Rect>,
}

impl ListArea {
    /// Où insérer un élément lâché à la hauteur `y`.
    fn index_at(&self, y: f32) -> usize {
        self.items.iter().filter(|r| r.center().y < y).count()
    }

    /// Hauteur du trait qui annonce une insertion à l'index `index`.
    fn line_y(&self, index: usize) -> f32 {
        match (index.checked_sub(1).map(|i| self.items[i]), self.items.get(index)) {
            (Some(above), Some(below)) => (above.bottom() + below.top()) / 2.0,
            (Some(above), None) => above.bottom() + 2.0,
            (None, Some(below)) => below.top() - 2.0,
            (None, None) => self.rect.top(),
        }
    }
}

/// Liste désignée par un chemin, si elle existe.
fn list_at<'a>(nodes: &'a mut Vec<Node>, path: &[usize]) -> Option<&'a mut Vec<Node>> {
    let Some((first, rest)) = path.split_first() else { return Some(nodes) };
    match nodes.get_mut(*first)? {
        Node::Repeat(r) => list_at(&mut r.children, rest),
        Node::Step(_) => None,
    }
}

/// Déplace d'un bloc les éléments `from` à l'index `index` de la liste `list`, dans leur
/// ordre d'affichage. `from` est trié, sans élément contenu dans un autre (voir
/// `outermost`). Les positions sont celles d'avant le déplacement. Sans effet si la
/// destination est dans un des éléments déplacés.
fn move_nodes(nodes: &mut Vec<Node>, from: &[Vec<usize>], list: &[usize], mut index: usize) {
    if from.iter().any(|f| list.starts_with(f)) || list_at(nodes, list).is_none_or(|l| index > l.len()) {
        return;
    }
    let mut list = list.to_vec();
    let mut moved = Vec::with_capacity(from.len());
    // De la fin vers le début : les chemins restants gardent leur sens.
    for path in from.iter().rev() {
        let Some((&from_index, from_list)) = path.split_last() else { continue };
        let Some(source) = list_at(nodes, from_list).filter(|l| from_index < l.len()) else { continue };
        moved.push(source.remove(from_index));
        // Le retrait décale ce qui suivait dans la liste d'origine.
        if list == from_list {
            if index > from_index {
                index -= 1;
            }
        } else if list.starts_with(from_list) && list[from_list.len()] > from_index {
            list[from_list.len()] -= 1;
        }
    }
    if let Some(target) = list_at(nodes, &list) {
        target.splice(index..index, moved.into_iter().rev());
    }
}

/// Montre où les éléments glissés vont tomber, et les déplace quand on les lâche. Les
/// lâcher sur un autre panneau, ou appuyer sur Échap, annule. Renvoie vrai si on les a lâchés.
fn drop_dragged_nodes(ui: &mut egui::Ui, nodes: &mut Vec<Node>, lists: &[ListArea]) -> bool {
    let Some(dragged) = egui::DragAndDrop::payload::<DraggedNodes>(ui.ctx()) else { return false };
    let from = &dragged.0;
    let view = ui.clip_rect();
    if let Some(pos) = ui.input(|i| i.pointer.interact_pos()).filter(|_| from.len() > 1) {
        drag_label(ui, pos, &format!("{} éléments", from.len()));
    }
    let Some(pos) = ui.input(|i| i.pointer.interact_pos()).filter(|p| view.x_range().contains(p.x)) else { return false };

    // Fait défiler quand on approche du haut ou du bas.
    const EDGE: f32 = 30.0;
    let overshoot = (view.top() + EDGE - pos.y).max(0.0) - (pos.y - view.bottom() + EDGE).max(0.0);
    if overshoot != 0.0 {
        let dt = ui.input(|i| i.stable_dt).min(0.1);
        ui.scroll_with_delta_animation(
            egui::vec2(0.0, overshoot.clamp(-EDGE, EDGE) * 15.0 * dt),
            egui::style::ScrollAnimation::none(),
        );
        ui.ctx().request_repaint();
    }
    // Au-dessus de la liste, on vise son début : la première place est sinon trop étroite.
    let pos = egui::pos2(pos.x, pos.y.max(view.top()));
    if !view.contains(pos) {
        return false;
    }

    // Les répétitions précèdent la liste qui les contient : la première trouvée est la
    // plus imbriquée. Une répétition ne peut pas aller dans elle-même.
    let Some(list) = lists
        .iter()
        .filter(|l| !from.iter().any(|f| l.path.starts_with(f)))
        .find(|l| l.path.is_empty() || l.rect.y_range().contains(pos.y))
    else {
        return false;
    };
    let index = list.index_at(pos.y);
    let color = ui.visuals().selection.bg_fill;
    // Tout en haut, le trait tomberait juste au-dessus de la zone visible.
    const WIDTH: f32 = 3.0;
    let y = list.line_y(index).max(view.top() + WIDTH / 2.0);
    ui.painter().hline(list.rect.x_range(), y, egui::Stroke::new(WIDTH, color));
    let released = ui.input(|i| i.pointer.any_released());
    if released {
        egui::DragAndDrop::clear_payload(ui.ctx());
        move_nodes(nodes, from, &list.path, index);
    }
    released
}

/// Étiquette qui suit le pointeur `pos` pendant un glissement.
fn drag_label(ui: &egui::Ui, pos: egui::Pos2, text: &str) {
    let painter = ui.ctx().layer_painter(egui::LayerId::new(egui::Order::Tooltip, egui::Id::unique("glissement")));
    let visuals = ui.visuals();
    let galley = painter.layout_no_wrap(text.into(), egui::FontId::default(), visuals.strong_text_color());
    let rect = egui::Rect::from_min_size(pos + egui::vec2(14.0, 10.0), galley.size() + egui::vec2(12.0, 6.0));
    painter.rect_filled(rect, 4.0, visuals.selection.bg_fill);
    painter.galley(rect.min + egui::vec2(6.0, 3.0), galley, visuals.strong_text_color());
}

struct NodesEditor<'a> {
    sport: Sport,
    selection: &'a mut Selection,
    /// Listes affichées, chaque répétition avant la liste qui la contient.
    lists: Vec<ListArea>,
}

impl NodesEditor<'_> {
    /// Affiche la liste dont `path` est le chemin.
    fn show(&mut self, ui: &mut egui::Ui, nodes: &mut Vec<Node>, path: &mut Vec<usize>) {
        let top = ui.cursor().top();
        let mut items = Vec::with_capacity(nodes.len());
        let mut action = None;
        let len = nodes.len();
        for (i, node) in nodes.iter_mut().enumerate() {
            path.push(i);
            ui.push_id(i, |ui| {
                if egui::DragAndDrop::payload::<DraggedNodes>(ui.ctx()).is_some_and(|d| d.0.contains(path)) {
                    ui.multiply_opacity(0.4);
                }
                let inside = inside_selection(self.selection, path);
                let color = match node {
                    Node::Step(s) => intensity_color(s.intensity),
                    Node::Repeat(_) => Color32::from_rgb(150, 150, 160),
                };
                let frame = egui::Frame::group(ui.style())
                    .stroke(egui::Stroke::new(1.5, color))
                    .inner_margin(6.0)
                    .show(ui, |ui| {
                        ui.horizontal_wrapped(|ui| {
                            // Boutons resserrés, pour que l'étape tienne si possible sur une ligne.
                            let spacing = ui.spacing().item_spacing.x;
                            ui.spacing_mut().item_spacing.x = 3.0;
                            // La poignée d'un élément coché entraîne toute la sélection.
                            let dragged = if self.selection.contains(path) {
                                outermost(self.selection)
                            } else {
                                vec![path.clone()]
                            };
                            ui.add(egui::Label::new("☰").selectable(false).sense(egui::Sense::drag()))
                                .on_hover_text(if dragged.len() > 1 {
                                    "Glisser pour déplacer toute la sélection, y compris dans une répétition ou en dehors"
                                } else {
                                    "Glisser pour déplacer, y compris dans une répétition ou en dehors"
                                })
                                .dnd_set_drag_payload(DraggedNodes(dragged));
                            // Dans une répétition cochée, tout l'est d'office.
                            let mut checked = inside || self.selection.contains(path);
                            if ui.add_enabled(!inside, egui::Checkbox::without_text(&mut checked)).changed() {
                                if checked {
                                    self.selection.insert(path.clone());
                                } else {
                                    self.selection.remove(path);
                                }
                            }
                            if ui.add_enabled(i > 0, egui::Button::new("⬆").small()).clicked() {
                                action = Some(Action::Up(i));
                            }
                            if ui.add_enabled(i + 1 < len, egui::Button::new("⬇").small()).clicked() {
                                action = Some(Action::Down(i));
                            }
                            if ui.small_button("📋").on_hover_text("Dupliquer").clicked() {
                                action = Some(Action::Duplicate(i));
                            }
                            if ui.small_button("🗑").on_hover_text("Supprimer").clicked() {
                                action = Some(Action::Delete(i));
                            }
                            ui.spacing_mut().item_spacing.x = spacing;
                            ui.separator();
                            match node {
                                Node::Step(step) if self.sport == Sport::Strength => strength_step_editor(ui, step),
                                Node::Step(step) => step_editor(ui, step),
                                Node::Repeat(r) => {
                                    ui.label(RichText::new("Répéter").strong());
                                    ui.add(DragValue::new(&mut r.times).range(1..=99).suffix(" fois"));
                                }
                            }
                        });
                        if let Node::Repeat(r) = node {
                            ui.indent("enfants", |ui| self.show(ui, &mut r.children, path));
                        }
                    });
                items.push(frame.response.rect);
            });
            path.pop();
        }
        let buttons = add_buttons(ui, nodes, self.sport);
        let rect = egui::Rect::from_x_y_ranges(ui.max_rect().x_range(), top..=buttons.bottom());
        self.lists.push(ListArea { path: path.clone(), rect, items });
        if action.is_some() {
            self.selection.clear();
        }
        match action {
            Some(Action::Up(i)) => nodes.swap(i, i - 1),
            Some(Action::Down(i)) => nodes.swap(i, i + 1),
            Some(Action::Duplicate(i)) => nodes.insert(i + 1, nodes[i].clone()),
            Some(Action::Delete(i)) => {
                nodes.remove(i);
            }
            None => {}
        }
    }
}

/// Boutons d'ajout à la fin d'une liste. Renvoie la place qu'ils occupent.
fn add_buttons(ui: &mut egui::Ui, nodes: &mut Vec<Node>, sport: Sport) -> egui::Rect {
    ui.horizontal(|ui| {
        if sport == Sport::Strength {
            if ui.button("+ Exercice").clicked() {
                nodes.push(Node::Step(Step::strength(Exercise::SQUAT, Duration::Reps { count: 12 })));
            }
            if ui.button("+ Repos").clicked() {
                nodes.push(Node::Step(Step::rest(60)));
            }
            if ui.button("+ Séries").on_hover_text("Un exercice et son repos, répétés plusieurs fois").clicked() {
                nodes.push(Node::Repeat(Repeat::strength_sets()));
            }
            return;
        }
        if ui.button("+ Étape").clicked() {
            nodes.push(Node::Step(Step::new(Intensity::Active, Duration::Time { seconds: 300 }, Target::Open)));
        }
        if ui.button("+ Répétition").clicked() {
            nodes.push(Node::Repeat(Repeat {
                times: 5,
                children: vec![
                    Node::Step(Step::new(Intensity::Active, Duration::Time { seconds: 60 }, Target::Open)),
                    Node::Step(Step::new(Intensity::Recovery, Duration::Time { seconds: 60 }, Target::Open)),
                ],
            }));
        }
    })
    .response
    .rect
}

fn intensity_editor(ui: &mut egui::Ui, step: &mut Step, sport: Sport) {
    ComboBox::from_id_salt("intensite")
        .selected_text(RichText::new(step.intensity.label(sport)).color(intensity_color(step.intensity)))
        .width(110.0)
        .show_ui(ui, |ui| {
            for i in Intensity::ALL {
                ui.selectable_value(&mut step.intensity, i, i.label(sport));
            }
        });
}

fn strength_step_editor(ui: &mut egui::Ui, step: &mut Step) {
    intensity_editor(ui, step, Sport::Strength);
    let resting = matches!(step.intensity, Intensity::Rest | Intensity::Recovery);
    if resting {
        // Pas d'exercice ni de répétitions pendant le repos.
        if step.exercise.take().is_some() {
            step.name.clear();
        }
        if let Duration::Reps { .. } = step.duration {
            step.duration = Duration::Time { seconds: 60 };
        }
    } else {
        let selected = if step.exercise.is_some() { step.title() } else { "Sans exercice".into() };
        let before = step.exercise;
        ComboBox::from_id_salt("exercice").selected_text(selected).width(150.0).height(400.0).show_ui(ui, |ui| {
            ui.selectable_value(&mut step.exercise, None, "Sans exercice");
            for (exercise, label, description) in CATALOG {
                ui.selectable_value(&mut step.exercise, Some(*exercise), *label).on_hover_text(*description);
            }
        });
        if step.exercise != before {
            // Le nom venait de l'ancien exercice.
            step.name.clear();
        }
    }

    let d = step.duration;
    ComboBox::from_id_salt("duree").selected_text(d.label()).width(90.0).show_ui(ui, |ui| {
        let seconds = match d { Duration::Time { seconds } => seconds, _ => 30 };
        let count = match d { Duration::Reps { count } => count, _ => 12 };
        for option in [Duration::Reps { count }, Duration::Time { seconds }, Duration::LapButton] {
            if resting && matches!(option, Duration::Reps { .. }) {
                continue;
            }
            ui.selectable_value(&mut step.duration, option, option.label());
        }
    });
    match &mut step.duration {
        Duration::Reps { count } => {
            ui.add(DragValue::new(count).range(1..=999).speed(0.2).prefix("× "));
        }
        Duration::Time { seconds } => {
            ui.add(DragValue::new(seconds).range(1..=3600).suffix(" s"));
        }
        Duration::Distance { meters } => {
            ui.add(DragValue::new(meters).range(1..=100_000).suffix(" m"));
        }
        Duration::LapButton => {}
    }
}

fn step_editor(ui: &mut egui::Ui, step: &mut Step) {
    intensity_editor(ui, step, Sport::Running);

    // Durée
    let d = step.duration;
    ComboBox::from_id_salt("duree").selected_text(d.label()).width(90.0).show_ui(ui, |ui| {
        let seconds = match d { Duration::Time { seconds } => seconds, _ => 300 };
        let meters = match d { Duration::Distance { meters } => meters, _ => 1000 };
        for option in [Duration::Time { seconds }, Duration::Distance { meters }, Duration::LapButton] {
            let label = option.label();
            ui.selectable_value(&mut step.duration, option, label);
        }
    });
    match &mut step.duration {
        Duration::Time { seconds } => {
            mmss_editor(ui, seconds, 0..=600);
            ui.label("min");
        }
        Duration::Distance { meters } => {
            ui.add(DragValue::new(meters).range(10..=100_000).speed(10).suffix(" m"));
        }
        Duration::LapButton => {}
        Duration::Reps { count } => {
            ui.add(DragValue::new(count).range(1..=999));
        }
    }
    ui.separator();

    // Cible
    let t = step.target;
    ComboBox::from_id_salt("cible").selected_text(t.label()).width(100.0).show_ui(ui, |ui| {
        let options = [
            Target::Open,
            if let Target::Pace { .. } = t { t } else { Target::Pace { fast: 300, slow: 330 } },
            if let Target::Speed { .. } = t { t } else { Target::Speed { min: 10.0, max: 12.0 } },
            if let Target::HrZone { .. } = t { t } else { Target::HrZone { zone: 2 } },
            if let Target::HrRange { .. } = t { t } else { Target::HrRange { low: 140, high: 155 } },
        ];
        for option in options {
            let label = option.label();
            ui.selectable_value(&mut step.target, option, label);
        }
    });
    match &mut step.target {
        Target::Open => {}
        Target::Pace { fast, slow } => {
            mmss_editor(ui, fast, 1..=20);
            ui.label("à");
            mmss_editor(ui, slow, 1..=20);
            ui.label("min/km");
        }
        Target::Speed { min, max } => {
            ui.add(DragValue::new(min).range(1.0..=40.0).speed(0.1).fixed_decimals(1));
            ui.label("à");
            ui.add(DragValue::new(max).range(1.0..=40.0).speed(0.1).fixed_decimals(1).suffix(" km/h"));
        }
        Target::HrZone { zone } => {
            ui.add(DragValue::new(zone).range(1..=5).prefix("Z"));
        }
        Target::HrRange { low, high } => {
            ui.add(DragValue::new(low).range(40..=220));
            ui.label("à");
            ui.add(DragValue::new(high).range(40..=220).suffix(" bpm"));
        }
    }
    ui.separator();
    ui.add(egui::TextEdit::singleline(&mut step.name).hint_text("note").desired_width(110.0));
}

/// Éditeur « m:ss » pour une valeur en secondes.
fn mmss_editor(ui: &mut egui::Ui, total: &mut u32, minutes: std::ops::RangeInclusive<u32>) {
    let range = (*minutes.start() * 60).max(1)..=*minutes.end() * 60 + 59;
    ui.add(
        DragValue::new(total)
            .range(range)
            .speed(1.0)
            .custom_formatter(|v, _| format!("{}:{:02}", v as u32 / 60, v as u32 % 60))
            .custom_parser(parse_mmss),
    );
}

/// Accepte « 4:30 », « 4 » (minutes) ou « 4:5 ».
fn parse_mmss(s: &str) -> Option<f64> {
    let s = s.trim();
    match s.split_once(':') {
        Some((m, sec)) => Some(m.trim().parse::<u32>().ok()? as f64 * 60.0 + sec.trim().parse::<u32>().ok()?.min(59) as f64),
        None => Some(s.parse::<f64>().ok()? * 60.0),
    }
}

fn intensity_color(i: Intensity) -> Color32 {
    match i {
        Intensity::Warmup => Color32::from_rgb(230, 160, 40),
        Intensity::Active => Color32::from_rgb(220, 70, 60),
        Intensity::Recovery => Color32::from_rgb(70, 150, 220),
        Intensity::Rest => Color32::from_rgb(120, 120, 200),
        Intensity::Cooldown => Color32::from_rgb(80, 180, 110),
    }
}

fn summary_text(w: &Workout) -> String {
    let s = w.summary();
    if w.sport == Sport::Strength {
        return format!(
            "Total estimé : {}{}{}",
            fmt_hms(s.seconds.round() as u32),
            if s.reps > 0 { format!(" · {} répétitions", s.reps) } else { String::new() },
            if s.incomplete { " (hors étapes non estimables)" } else { "" }
        );
    }
    format!(
        "Total estimé : {} · {:.2} km{}",
        fmt_hms(s.seconds.round() as u32),
        s.meters / 1000.0,
        if s.incomplete { " (hors étapes non estimables)" } else { "" }
    )
}

fn fmt_hms(secs: u32) -> String {
    let (h, m, s) = (secs / 3600, secs / 60 % 60, secs % 60);
    if h > 0 { format!("{h}h{m:02}") } else { format!("{m}min{s:02}") }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Application sans fenêtre, pilotée par des clics simulés sur les textes affichés.
    struct Robot {
        ctx: egui::Context,
        app: ParcoursApp,
        time: f64,
    }

    impl Robot {
        fn new(workouts: Vec<Workout>, templates: Vec<Workout>) -> Self {
            let app = ParcoursApp {
                tab: Tab::Workouts,
                routes: RoutesTab::offline(),
                lib: Library { workouts, templates, export_dir: String::new() },
                selected: 0,
                status: String::new(),
                saved_json: String::new(),
                dirty_since: None,
                watch: None,
                selection: Selection::new(),
                history: History::new(),
                selection_key: (0, 0),
                confirm_delete: None,
                confirm_replace: None,
                update_rx: None,
                update: None,
            };
            Self { ctx: egui::Context::default(), app, time: 0.0 }
        }

        /// Affiche une image et renvoie les textes visibles avec leur position.
        /// La sauvegarde automatique n'est pas appelée : rien n'est écrit sur le disque.
        fn frame(&mut self, events: Vec<egui::Event>) -> Vec<(String, egui::Pos2)> {
            self.time += 0.1;
            let input = egui::RawInput {
                time: Some(self.time),
                events,
                screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1180.0, 700.0))),
                ..Default::default()
            };
            let app = &mut self.app;
            let mut out = self.ctx.run_ui(input, |ui| app.panels(ui));
            out.textures_delta.clear();
            out.shapes
                .iter()
                .filter_map(|s| match &s.shape {
                    egui::Shape::Text(t) => Some((t.galley.text().to_string(), t.visual_bounding_rect().center())),
                    _ => None,
                })
                .collect()
        }

        /// Clique sur le dernier texte égal à `label` (le plus au premier plan).
        fn click(&mut self, label: &str) {
            self.frame(vec![]);
            self.frame(vec![]);
            let texts = self.frame(vec![]);
            let pos = texts.iter().rev().find(|(s, _)| s == label).unwrap_or_else(|| panic!("« {label} » absent : {texts:?}")).1;
            self.click_at(pos);
        }

        fn click_at(&mut self, pos: egui::Pos2) {
            let button = |pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(pos)]);
            self.frame(vec![button(true)]);
            self.frame(vec![button(false)]);
        }

        /// Hauteurs des poignées, de haut en bas.
        fn handles(&mut self) -> Vec<egui::Pos2> {
            self.frame(vec![]);
            self.frame(vec![]);
            self.frame(vec![]).into_iter().filter(|(s, _)| s == "☰").map(|(_, p)| p).collect()
        }

        /// Fait glisser la poignée `from` (la énième à l'écran) jusqu'à `to`.
        /// `before_release` : événements envoyés juste avant de lâcher.
        fn drag(&mut self, from: usize, to: egui::Pos2, before_release: Vec<egui::Event>) {
            let start = self.handles()[from];
            let button = |pos, pressed| egui::Event::PointerButton {
                pos,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: Default::default(),
            };
            self.frame(vec![egui::Event::PointerMoved(start)]);
            self.frame(vec![button(start, true)]);
            self.frame(vec![egui::Event::PointerMoved(start.lerp(to, 0.5))]);
            self.frame(vec![egui::Event::PointerMoved(to)]);
            self.frame(before_release);
            self.frame(vec![button(to, false)]);
            self.frame(vec![]);
        }

        /// Coche ou décoche l'élément dont la poignée est la énième à l'écran.
        fn check(&mut self, item: usize) {
            let pos = self.handles()[item] + egui::vec2(22.0, 0.0);
            self.click_at(pos);
        }

        /// Ordre des étapes, désignées par leur nom ; « [ ] » entoure une répétition.
        fn outline(&self) -> String {
            outline(&self.app.lib.workouts[0].nodes)
        }
    }

    fn outline(nodes: &[Node]) -> String {
        let names: Vec<String> = nodes
            .iter()
            .map(|n| match n {
                Node::Step(s) => s.name.clone(),
                Node::Repeat(r) => format!("[{}]", outline(&r.children)),
            })
            .collect();
        names.join(" ")
    }

    fn named(name: &str) -> Node {
        let mut s = Step::new(Intensity::Active, Duration::LapButton, Target::Open);
        s.name = name.into();
        Node::Step(s)
    }

    /// « a [b c] d [e] »
    fn nested() -> Vec<Node> {
        let repeat = |children| Node::Repeat(Repeat { times: 2, children });
        vec![named("a"), repeat(vec![named("b"), named("c")]), named("d"), repeat(vec![named("e")])]
    }

    #[test]
    fn move_node_everywhere() {
        let check = |from: &[usize], list: &[usize], index, expected: &str| {
            let mut nodes = nested();
            move_nodes(&mut nodes, &[from.to_vec()], list, index);
            assert_eq!(outline(&nodes), expected, "{from:?} → {list:?}/{index}");
        };
        // Dans la même liste.
        check(&[0], &[], 3, "[b c] d a [e]");
        check(&[2], &[], 0, "d a [b c] [e]");
        check(&[0], &[], 0, "a [b c] d [e]");
        check(&[0], &[], 1, "a [b c] d [e]");
        // Vers une répétition située après, puis avant.
        check(&[0], &[1], 1, "[b a c] d [e]");
        check(&[2], &[1], 2, "a [b c d] [e]");
        // Hors d'une répétition, et d'une répétition à l'autre.
        check(&[1, 0], &[], 1, "a b [c] d [e]");
        check(&[1, 1], &[], 4, "a [b] d [e] c");
        check(&[1, 0], &[3], 1, "a [c] d [e b]");
        // Une répétition entière, mais jamais dans elle-même.
        check(&[1], &[3], 0, "a d [[b c] e]");
        check(&[1], &[1], 0, "a [b c] d [e]");
        // Positions inexistantes.
        check(&[9], &[], 0, "a [b c] d [e]");
        check(&[0], &[2], 0, "a [b c] d [e]");
        check(&[0], &[], 9, "a [b c] d [e]");
    }

    #[test]
    fn move_several_nodes() {
        let check = |paths: &[&[usize]], list: &[usize], index, expected: &str| {
            let selection: Selection = paths.iter().map(|p| p.to_vec()).collect();
            let mut nodes = nested();
            move_nodes(&mut nodes, &outermost(&selection), list, index);
            assert_eq!(outline(&nodes), expected, "{paths:?} → {list:?}/{index}");
        };
        // Plus bas, plus haut, et regroupés entre deux éléments déplacés.
        check(&[&[0], &[1]], &[], 3, "d a [b c] [e]");
        check(&[&[2], &[3]], &[], 0, "d [e] a [b c]");
        check(&[&[0], &[2]], &[], 1, "a d [b c] [e]");
        check(&[&[0], &[3]], &[], 3, "[b c] d a [e]");
        // Dans une répétition que les retraits décalent.
        check(&[&[0], &[2]], &[1], 1, "[b a d c] [e]");
        check(&[&[0], &[1], &[2]], &[3], 1, "[e a [b c] d]");
        // En dehors, et depuis plusieurs niveaux à la fois.
        check(&[&[1, 0], &[1, 1]], &[], 4, "a [] d [e] b c");
        check(&[&[0], &[1, 1], &[3, 0]], &[1], 1, "[b a c e] d []");
        check(&[&[0], &[1, 0], &[2]], &[3], 0, "[c] [a b d e]");
        // Le contenu d'une répétition sélectionnée la suit ; jamais dans elle-même.
        check(&[&[1], &[1, 0], &[2]], &[], 0, "[b c] d a [e]");
        check(&[&[0], &[1]], &[1], 0, "a [b c] d [e]");
    }

    #[test]
    fn drag_selection() {
        let robot = || Robot::new(vec![Workout { nodes: nested(), ..Workout::new("x") }], vec![]);
        // Poignées à l'écran : a, [, b, c, d, [, e.
        let below = egui::vec2(0.0, 8.0);

        // Dans une répétition, en tirant n'importe quel élément coché ; une seule annulation.
        let mut r = robot();
        let h = r.handles();
        r.check(0);
        r.check(4);
        r.drag(4, h[2] + below, vec![]);
        assert_eq!(r.outline(), "[b a d c] [e]");
        assert!(r.app.selection.is_empty());
        r.undo();
        assert_eq!(r.outline(), "a [b c] d [e]");

        // En dehors, tout en haut.
        r.check(2);
        r.check(3);
        r.drag(2, h[0] + egui::vec2(0.0, -40.0), vec![]);
        assert_eq!(r.outline(), "b c a [] d [e]");

        // Un élément non coché se déplace seul.
        let mut r = robot();
        r.check(0);
        r.check(2);
        r.drag(4, h[0] + egui::vec2(0.0, -8.0), vec![]);
        assert_eq!(r.outline(), "d a [b c] [e]");

        // L'étiquette annonce le nombre d'éléments ; lâcher ailleurs garde la sélection.
        let mut r = robot();
        r.check(0);
        r.check(4);
        r.frame(vec![egui::Event::PointerMoved(h[0])]);
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        r.frame(vec![button(h[0], true)]);
        r.frame(vec![egui::Event::PointerMoved(h[3])]);
        let texts = r.frame(vec![]);
        assert!(texts.iter().any(|(s, _)| s == "2 éléments"), "{texts:?}");
        let outside = egui::pos2(50.0, h[3].y);
        r.frame(vec![egui::Event::PointerMoved(outside)]);
        r.frame(vec![button(outside, false)]);
        assert_eq!(r.outline(), "a [b c] d [e]");
        assert_eq!(r.app.selection.len(), 2);
    }

    #[test]
    fn duplicate_and_delete_paths() {
        let check = |paths: &[&[usize]], duplicated: &str, deleted: &str| {
            let selection: Selection = paths.iter().map(|p| p.to_vec()).collect();
            let mut nodes = nested();
            duplicate_selection(&mut nodes, &selection);
            assert_eq!(outline(&nodes), duplicated, "copie de {paths:?}");
            let mut nodes = nested();
            delete_selection(&mut nodes, &selection);
            assert_eq!(outline(&nodes), deleted, "suppression de {paths:?}");
        };
        check(&[], "a [b c] d [e]", "a [b c] d [e]");
        // Les copies forment un bloc, dans l'ordre.
        check(&[&[0], &[1]], "a [b c] a [b c] d [e]", "d [e]");
        check(&[&[0], &[2]], "a [b c] d a d [e]", "[b c] [e]");
        // À plusieurs niveaux à la fois.
        check(&[&[0], &[1, 0], &[1, 1], &[3, 0]], "a a [b c b c] d [e e]", "[] d []");
        check(&[&[1, 0], &[2]], "a [b b c] d d [e]", "a [c] [e]");
        // Un élément d'une répétition sélectionnée ne compte pas deux fois.
        check(&[&[1], &[1, 0]], "a [b c] [b c] d [e]", "a d [e]");
    }

    #[test]
    fn select_several() {
        // Poignées à l'écran : a, [, b, c, d, [, e.
        let robot = || Robot::new(vec![Workout { nodes: nested(), ..Workout::new("x") }; 2], vec![]);

        let mut r = robot();
        r.check(0);
        r.check(3);
        r.check(4);
        r.check(4); // décoché
        r.click("Dupliquer la sélection");
        assert_eq!(r.outline(), "a a [b c c] d [e]");
        assert!(r.app.selection.is_empty());

        // Une répétition cochée entraîne son contenu, qui ne se coche plus à part.
        let mut r = robot();
        r.check(1);
        r.check(2);
        assert_eq!(r.app.selection.len(), 1);
        r.check(4);
        r.click("Supprimer la sélection");
        assert_eq!(r.outline(), "a [e]");

        let mut r = robot();
        r.click("Tout sélectionner");
        r.click("Désélectionner");
        assert!(r.app.selection.is_empty());
        r.click("Tout sélectionner");
        r.click("Supprimer la sélection");
        assert_eq!(r.outline(), "");

        // Rien ne reste coché si l'ordre change ou si on change d'entraînement.
        let mut r = robot();
        r.check(0);
        let h = r.handles();
        r.drag(0, h[4] + egui::vec2(0.0, 8.0), vec![]);
        assert_eq!(r.outline(), "[b c] d a [e]");
        assert!(r.app.selection.is_empty());
        r.check(0);
        assert_eq!(r.app.selection.len(), 1);
        r.app.selected = 1;
        r.frame(vec![]);
        assert!(r.app.selection.is_empty());
        r.check(0);
        r.app.lib.workouts.remove(0);
        r.app.selected = 0;
        r.frame(vec![]);
        assert!(r.app.selection.is_empty());
    }

    #[test]
    fn drag_and_drop() {
        let robot = || Robot::new(vec![Workout { nodes: nested(), ..Workout::new("x") }], vec![]);
        // Poignées à l'écran : a, [, b, c, d, [, e.
        let above = egui::vec2(0.0, -8.0);
        let below = egui::vec2(0.0, 8.0);

        // Dans une répétition.
        let mut r = robot();
        let h = r.handles();
        assert_eq!(h.len(), 7);
        r.drag(0, h[2] + below, vec![]);
        assert_eq!(r.outline(), "[b a c] d [e]");

        // En dehors, au-dessus de la répétition.
        let mut r = robot();
        r.drag(3, h[1] + above, vec![]);
        assert_eq!(r.outline(), "a c [b] d [e]");

        // En dehors, tout en bas.
        let mut r = robot();
        r.drag(2, egui::pos2(h[0].x, 600.0), vec![]);
        assert_eq!(r.outline(), "a [c] d [e] b");

        // La dernière étape sort : la répétition vide peut encore en recevoir.
        let mut r = robot();
        r.drag(6, h[0] + above, vec![]);
        assert_eq!(r.outline(), "e a [b c] d []");
        let h2 = r.handles();
        r.drag(1, h2[6] + egui::vec2(0.0, 28.0), vec![]);
        assert_eq!(r.outline(), "e [b c] d [a]");

        // À la première place, même en visant au-dessus de la liste.
        for dy in [-8.0, -25.0, -60.0] {
            let mut r = robot();
            r.drag(4, h[0] + egui::vec2(0.0, dy), vec![]);
            assert_eq!(r.outline(), "d a [b c] [e]", "{dy}");
        }

        // Une répétition entière.
        let mut r = robot();
        r.drag(1, h[4] + below, vec![]);
        assert_eq!(r.outline(), "a d [b c] [e]");

        // Annulations : Échap, ou lâcher sur un autre panneau.
        let escape = egui::Event::Key {
            key: egui::Key::Escape,
            physical_key: None,
            pressed: true,
            repeat: false,
            modifiers: Default::default(),
        };
        let mut r = robot();
        r.drag(0, h[2] + below, vec![escape]);
        assert_eq!(r.outline(), "a [b c] d [e]");
        r.drag(0, egui::pos2(50.0, h[4].y), vec![]);
        assert_eq!(r.outline(), "a [b c] d [e]");
    }

    #[test]
    fn dragging_near_the_bottom_scrolls() {
        let nodes = (0..40).map(|i| named(&i.to_string())).collect();
        let mut r = Robot::new(vec![Workout { nodes, ..Workout::new("x") }], vec![]);
        let start = r.handles()[0];
        let to = egui::pos2(start.x, 640.0);
        r.frame(vec![egui::Event::PointerMoved(start)]);
        r.frame(vec![egui::Event::PointerButton {
            pos: start,
            button: egui::PointerButton::Primary,
            pressed: true,
            modifiers: Default::default(),
        }]);
        r.frame(vec![egui::Event::PointerMoved(to)]);
        for _ in 0..200 {
            r.frame(vec![]);
        }
        r.frame(vec![egui::Event::PointerButton {
            pos: to,
            button: egui::PointerButton::Primary,
            pressed: false,
            modifiers: Default::default(),
        }]);
        assert!(r.outline().ends_with("39 0"), "{}", r.outline());
    }

    impl Robot {
        fn shortcut(&mut self, key: egui::Key, modifiers: egui::Modifiers) {
            self.frame(vec![egui::Event::Key { key, physical_key: None, pressed: true, repeat: false, modifiers }]);
            self.frame(vec![]);
        }

        fn undo(&mut self) {
            self.shortcut(egui::Key::Z, egui::Modifiers::COMMAND);
        }

        fn redo(&mut self) {
            self.shortcut(egui::Key::Z, egui::Modifiers::COMMAND | egui::Modifiers::SHIFT);
        }

        fn type_text(&mut self, text: &str) {
            for c in text.chars() {
                self.frame(vec![egui::Event::Text(c.to_string())]);
            }
        }
    }

    #[test]
    fn undo_and_redo_actions() {
        let mut r = Robot::new(vec![Workout { nodes: nested(), ..Workout::new("x") }; 2], vec![]);
        r.undo(); // rien à annuler
        assert_eq!(r.outline(), "a [b c] d [e]");

        // Deux suppressions rapprochées s'annulent une par une.
        r.check(0);
        r.click("Supprimer la sélection");
        r.check(0);
        r.click("Supprimer la sélection");
        assert_eq!(r.outline(), "d [e]");
        r.check(0);
        r.undo();
        assert_eq!(r.outline(), "[b c] d [e]");
        assert!(r.app.selection.is_empty());
        r.undo();
        assert_eq!(r.outline(), "a [b c] d [e]");
        r.redo();
        assert_eq!(r.outline(), "[b c] d [e]");
        r.shortcut(egui::Key::Y, egui::Modifiers::COMMAND);
        assert_eq!(r.outline(), "d [e]");
        r.redo();
        assert_eq!(r.outline(), "d [e]");

        // Une nouvelle action efface ce qui pouvait être rétabli.
        r.undo();
        let h = r.handles();
        r.drag(3, h[0] + egui::vec2(0.0, -8.0), vec![]);
        assert_eq!(r.outline(), "d [b c] [e]");
        r.redo();
        assert_eq!(r.outline(), "d [b c] [e]");
        r.undo();
        assert_eq!(r.outline(), "[b c] d [e]");

        // L'historique ne passe pas d'un entraînement à l'autre.
        r.app.selected = 1;
        r.frame(vec![]);
        r.undo();
        assert_eq!(outline(&r.app.lib.workouts[1].nodes), "a [b c] d [e]");
        assert_eq!(r.outline(), "[b c] d [e]");
    }

    #[test]
    fn undo_typing() {
        let mut r = Robot::new(vec![Workout { nodes: nested(), ..Workout::new("Footing") }], vec![]);
        let name = |r: &Robot| r.app.lib.workouts[0].name.clone();
        // Le dernier « Footing » affiché est le champ du nom.
        r.click("Footing");
        r.shortcut(egui::Key::End, Default::default());
        r.type_text(" long");
        for _ in 0..15 {
            r.frame(vec![]);
        }
        r.type_text(" lent");
        assert_eq!(name(&r), "Footing long lent");
        // Par groupes de frappe, sans quitter le champ.
        r.undo();
        assert_eq!(name(&r), "Footing long");
        r.undo();
        assert_eq!(name(&r), "Footing");
        r.redo();
        assert_eq!(name(&r), "Footing long");

        // Une saisie et le clic qui la suit sont deux étapes.
        r.type_text("!");
        let typed = name(&r);
        r.click("🗑"); // la dernière corbeille : l'étape « e »
        assert_eq!(r.outline(), "a [b c] d []");
        r.undo();
        assert_eq!((r.outline().as_str(), name(&r)), ("a [b c] d [e]", typed));
        r.undo();
        assert_eq!(name(&r), "Footing long");
    }

    #[test]
    fn undo_numbers() {
        let times = |r: &Robot| match &r.app.lib.workouts[0].nodes[0] {
            Node::Repeat(r) => r.times,
            Node::Step(_) => unreachable!(),
        };
        // 200 fois dépasse la limite : l'éditeur corrige, et ce n'est pas une étape.
        let nodes = vec![Node::Repeat(Repeat { times: 200, children: vec![named("a")] })];
        let mut r = Robot::new(vec![Workout { nodes, ..Workout::new("x") }], vec![]);
        r.frame(vec![]);
        r.undo();
        assert_eq!(times(&r), 99);

        // Un glissement entier est une seule étape.
        let texts = r.frame(vec![]);
        let pos = texts.iter().find(|(s, _)| s == "99").unwrap().1;
        let button = |pos, pressed| egui::Event::PointerButton {
            pos,
            button: egui::PointerButton::Primary,
            pressed,
            modifiers: Default::default(),
        };
        r.frame(vec![egui::Event::PointerMoved(pos)]);
        r.frame(vec![button(pos, true)]);
        for i in 1..=20 {
            r.frame(vec![egui::Event::PointerMoved(pos - egui::vec2(2.0 * i as f32, 0.0))]);
        }
        r.frame(vec![button(pos - egui::vec2(40.0, 0.0), false)]);
        let dragged = times(&r);
        assert!(dragged < 95, "{dragged}");
        r.undo();
        assert_eq!(times(&r), 99);
        r.redo();
        assert_eq!(times(&r), dragged);

        // Au clavier, champ encore ouvert : le texte saisi ne revient pas en quittant le champ.
        r.click(&dragged.to_string());
        r.type_text("7");
        assert_eq!(times(&r), 7);
        r.undo();
        assert_eq!(times(&r), dragged);
        r.click_at(egui::pos2(600.0, 600.0));
        r.frame(vec![]);
        assert_eq!(times(&r), dragged);
    }

    #[test]
    fn undo_does_not_restore_a_removed_watch_file() {
        let path = PathBuf::from("/montre/a.fit");
        let w = Workout { nodes: nested(), watch_file: Some(path.clone()), ..Workout::new("x") };
        let mut r = Robot::new(vec![w], vec![]);
        r.check(0);
        r.click("Supprimer la sélection");
        r.frame(vec![]);
        // Comme après un export ou une suppression sur la montre.
        r.app.lib.workouts[0].watch_file = None;
        r.app.history.forget_watch_file(&path);
        r.undo();
        assert_eq!(r.outline(), "a [b c] d [e]");
        assert_eq!(r.app.lib.workouts[0].watch_file, None);
    }

    #[test]
    fn handle_glyph_exists() {
        let mut r = Robot::new(vec![], vec![]);
        r.frame(vec![]);
        assert!(r.ctx.fonts_mut(|f| f.has_glyph(&egui::FontId::default(), '☰')));
    }

    #[test]
    fn templates_life_cycle() {
        let mut r = Robot::new(vec![Workout::example()], vec![]);
        let name = Workout::example().name;

        r.click("Enregistrer comme modèle");
        assert_eq!(r.app.lib.templates, vec![Workout::example()]);

        // Le modèle crée un entraînement indépendant.
        r.click("Modèles ⏷");
        r.click(&name);
        assert_eq!(r.app.lib.workouts.len(), 2);
        assert_eq!(r.app.selected, 1);
        r.app.lib.workouts[1].nodes.pop();
        assert_eq!(r.app.lib.templates, vec![Workout::example()]);

        // Même nom, contenu différent : confirmation.
        r.click("Enregistrer comme modèle");
        r.click("Annuler");
        assert_eq!(r.app.lib.templates, vec![Workout::example()]);
        r.click("Enregistrer comme modèle");
        r.click("Remplacer");
        assert_eq!(r.app.lib.templates, vec![Workout { id: 0, ..r.app.lib.workouts[1].clone() }]);

        // Suppression confirmée ; les entraînements restent.
        r.click("Modèles ⏷");
        r.click("🗑");
        r.click("Supprimer");
        assert!(r.app.lib.templates.is_empty());
        assert_eq!(r.app.lib.workouts.len(), 2);
    }

    #[test]
    fn template_drops_watch_link_and_needs_a_name() {
        let mut w = Workout { watch_file: Some("/montre/a.fit".into()), ..Workout::example() };
        w.name = " ".into();
        let mut r = Robot::new(vec![w], vec![]);
        r.app.save_as_template();
        assert!(r.app.lib.templates.is_empty());
        r.app.lib.workouts[0].name = "Seuil".into();
        r.app.save_as_template();
        assert_eq!(r.app.lib.templates[0].watch_file, None);
    }

    /// De la séance au tracé, puis les deux sur la montre.
    #[test]
    fn workout_and_route_sent_together() {
        let base = std::env::temp_dir().join(format!("parcours-duo-{}", std::process::id()));
        std::fs::create_dir_all(base.join("GARMIN")).unwrap();
        let mut r = Robot::new(vec![Workout::example()], vec![]);
        r.app.lib.identify();
        r.app.lib.export_dir = base.join("GARMIN/NewFiles").display().to_string();
        r.click("Créer un tracé");
        assert!(r.app.tab == Tab::Routes);
        r.click("Fermer");
        let id = r.app.lib.workouts[0].id;
        r.app.routes.add_test_route("Sortie", Some(id));
        r.click("Envoyer séance et tracé");
        let mut names = watch::pending(&base.join("GARMIN/NewFiles"));
        names.sort();
        assert_eq!(names, ["Fractionn__10x400.fit", "Trace_Sortie.fit"]);
        r.click("🏃 Séances");
        r.click("Voir son tracé");
        assert!(r.app.tab == Tab::Routes);
        std::fs::remove_dir_all(&base).unwrap();
    }
}
