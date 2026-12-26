use crate::exercise::{CATALOG, Exercise};
use crate::fit;
use crate::model::{Duration, Intensity, Node, Repeat, Sport, Step, Target, Workout};
use crate::storage::{self, Library};
use crate::update::{self, Release};
use crate::watch::{self, WatchWorkout};
use eframe::egui::{self, Color32, ComboBox, DragValue, RichText};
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

pub struct ParcoursApp {
    lib: Library,
    selected: usize,
    status: String,
    saved_json: String,
    dirty_since: Option<f64>,
    /// `None` si la montre n'est pas branchée (ou le dossier d'export pas réglé).
    watch: Option<WatchState>,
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
        let lib = storage::load();
        let saved_json = storage::to_json(&lib);
        let mut app = Self {
            lib,
            selected: 0,
            status: String::new(),
            saved_json,
            dirty_since: None,
            watch: None,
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
        let Some(w) = self.lib.workouts.get_mut(self.selected) else { return };
        if self.lib.export_dir.trim().is_empty() {
            self.status = "Choisis d'abord un dossier d'export (ou « Détecter la montre »).".into();
            return;
        }
        let bytes = fit::encode_workout(w, std::time::SystemTime::now());
        let dir = PathBuf::from(self.lib.export_dir.trim());
        self.status = match storage::export(&dir, &fit::file_name(w), &bytes) {
            Ok(p) => {
                let mut msg = format!("Exporté : {}. Débranche la montre pour qu'elle l'importe.", p.display());
                // Modification d'un entraînement de la montre : on retire l'ancienne version.
                if let Some(old) = w.watch_file.take().filter(|old| old.is_file()) {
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
    }

    /// Copie un entraînement de la montre dans la bibliothèque pour le modifier.
    fn edit_from_watch(&mut self, i: usize) {
        let Some(item) = self.watch.as_ref().and_then(|s| s.workouts.get(i)) else { return };
        let Some(workout) = item.workout.clone() else { return };
        let linked = self.lib.workouts.iter().position(|w| w.watch_file.as_deref() == Some(item.path.as_path()));
        self.selected = linked.unwrap_or_else(|| {
            self.lib.workouts.push(workout);
            self.lib.workouts.len() - 1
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
        let template = Workout { name, watch_file: None, ..w.clone() };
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
        self.lib.workouts.push(w);
        self.selected = self.lib.workouts.len() - 1;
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
            ui.add(egui::TextEdit::singleline(&mut self.lib.export_dir).desired_width(320.0).hint_text("…/GARMIN/NewFiles"));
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

impl ParcoursApp {
    fn panels(&mut self, ui: &mut egui::Ui) {
        self.update_banner(ui);
        egui::Panel::bottom("export").show(ui, |ui| {
            ui.add_space(4.0);
            self.export_bar(ui);
            ui.add_space(4.0);
        });
        egui::Panel::left("bibliotheque").default_size(220.0).show(ui, |ui| self.library_panel(ui));
        egui::Panel::right("montre").default_size(240.0).show(ui, |ui| self.watch_panel(ui));
        let mut save_template = false;
        egui::CentralPanel::default().show(ui, |ui| match self.lib.workouts.get_mut(self.selected) {
            Some(w) => save_template = workout_editor(ui, w),
            None => {
                ui.label("Crée un entraînement avec « + Course », « + Muscu » ou un modèle.");
            }
        });
        if save_template {
            self.save_as_template();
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
    }
}

// ---------------------------------------------------------------------------
// Éditeur

/// Renvoie vrai si l'utilisateur demande à enregistrer l'entraînement comme modèle.
fn workout_editor(ui: &mut egui::Ui, w: &mut Workout) -> bool {
    let mut save_template = false;
    ui.horizontal(|ui| {
        ui.label("Nom :");
        ui.add(egui::TextEdit::singleline(&mut w.name).desired_width(300.0));
        save_template = ui
            .button("Enregistrer comme modèle")
            .on_hover_text("Pour recréer cet entraînement depuis le menu « Modèles »")
            .clicked();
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
    egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| {
        nodes_editor(ui, &mut w.nodes, w.sport);
    });
    save_template
}

enum Action {
    Up(usize),
    Down(usize),
    Duplicate(usize),
    Delete(usize),
}

fn nodes_editor(ui: &mut egui::Ui, nodes: &mut Vec<Node>, sport: Sport) {
    let mut action = None;
    let len = nodes.len();
    for (i, node) in nodes.iter_mut().enumerate() {
        ui.push_id(i, |ui| {
            let color = match node {
                Node::Step(s) => intensity_color(s.intensity),
                Node::Repeat(_) => Color32::from_rgb(150, 150, 160),
            };
            egui::Frame::group(ui.style())
                .stroke(egui::Stroke::new(1.5, color))
                .inner_margin(6.0)
                .show(ui, |ui| {
                    ui.horizontal_wrapped(|ui| {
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
                        ui.separator();
                        match node {
                            Node::Step(step) if sport == Sport::Strength => strength_step_editor(ui, step),
                            Node::Step(step) => step_editor(ui, step),
                            Node::Repeat(r) => {
                                ui.label(RichText::new("Répéter").strong());
                                ui.add(DragValue::new(&mut r.times).range(1..=99).suffix(" fois"));
                            }
                        }
                    });
                    if let Node::Repeat(r) = node {
                        ui.indent("enfants", |ui| nodes_editor(ui, &mut r.children, sport));
                    }
                });
        });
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
    });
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
                lib: Library { workouts, templates, export_dir: String::new() },
                selected: 0,
                status: String::new(),
                saved_json: String::new(),
                dirty_since: None,
                watch: None,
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
        assert_eq!(r.app.lib.templates, vec![r.app.lib.workouts[1].clone()]);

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
}
