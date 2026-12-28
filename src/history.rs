//! Historique d'annulation de l'entraînement ouvert dans l'éditeur.

use crate::model::Workout;
use std::path::Path;

const MAX_UNDOS: usize = 100;

/// Au-delà de cette pause (en secondes), la suite d'une saisie forme une nouvelle étape.
const TYPING_PAUSE: f64 = 1.0;

/// Geste en cours, qui peut modifier l'entraînement sur plusieurs images.
#[derive(Clone, Copy, PartialEq)]
pub enum Gesture<Id> {
    None,
    /// Bouton de la souris enfoncé ; `started` : à cette image.
    Pointer { started: bool },
    /// Saisie dans le champ donné.
    Typing(Id),
}

pub struct History<Id> {
    undos: Vec<Workout>,
    redos: Vec<Workout>,
    /// Dernier état enregistré : les changements suivants forment l'étape en cours.
    /// `None` tant que l'éditeur n'a pas affiché l'entraînement ou l'état rétabli : il
    /// peut corriger des valeurs hors limites, ce qui n'est pas une action à annuler.
    current: Option<Workout>,
    /// Dernier état observé et date de son dernier changement.
    seen: Option<(Workout, f64)>,
    typing: Option<Id>,
}

impl<Id: Copy + PartialEq> History<Id> {
    pub fn new() -> Self {
        Self { undos: Vec::new(), redos: Vec::new(), current: None, seen: None, typing: None }
    }

    /// À appeler à chaque image, avant d'afficher l'éditeur : enregistre l'étape en cours
    /// si le geste qui l'a produite est terminé.
    pub fn track(&mut self, w: &Workout, now: f64, gesture: Gesture<Id>) {
        let typing = match gesture {
            Gesture::Typing(id) => Some(id),
            _ => None,
        };
        let same_field = typing == self.typing;
        self.typing = typing;
        let Some(current) = &self.current else {
            self.current = Some(w.clone());
            return;
        };
        if current == w {
            self.seen = None;
            return;
        }
        let since = match &self.seen {
            Some((seen, since)) if seen == w => *since,
            _ => {
                self.seen = Some((w.clone(), now));
                now
            }
        };
        let finished = match gesture {
            Gesture::None => true,
            Gesture::Pointer { started } => started,
            Gesture::Typing(_) => !same_field || now - since > TYPING_PAUSE,
        };
        if finished {
            self.commit(w);
        }
    }

    fn commit(&mut self, w: &Workout) {
        self.seen = None;
        if self.current.as_ref() == Some(w) {
            return;
        }
        if let Some(old) = self.current.replace(w.clone()) {
            self.undos.push(old);
            self.redos.clear();
            if self.undos.len() > MAX_UNDOS {
                self.undos.remove(0);
            }
        }
    }

    /// Revient à l'étape précédente. Renvoie faux s'il n'y a rien à annuler.
    pub fn undo(&mut self, w: &mut Workout) -> bool {
        self.commit(w);
        let Some(old) = self.undos.pop() else { return false };
        self.redos.push(std::mem::replace(w, old));
        self.current = None;
        true
    }

    /// Refait la dernière étape annulée. Renvoie faux s'il n'y en a pas.
    pub fn redo(&mut self, w: &mut Workout) -> bool {
        self.commit(w);
        let Some(next) = self.redos.pop() else { return false };
        self.undos.push(std::mem::replace(w, next));
        self.current = None;
        true
    }

    /// Oublie le lien vers un fichier retiré de la montre, pour qu'annuler ne le rétablisse pas.
    pub fn forget_watch_file(&mut self, path: &Path) {
        let seen = self.seen.iter_mut().map(|(w, _)| w);
        for w in self.undos.iter_mut().chain(&mut self.redos).chain(&mut self.current).chain(seen) {
            if w.watch_file.as_deref() == Some(path) {
                w.watch_file = None;
            }
        }
    }
}
