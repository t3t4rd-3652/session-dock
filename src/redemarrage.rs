//! Sauvegarde de l'état du bureau, redémarrage de Windows et restauration au démarrage suivant.
//!
//! (squelette P1.6, API figée par l'orchestrateur ; corps à écrire par la tâche P1.6a)

use std::path::Path;
use std::time::{Duration, Instant};

use crate::bureau::{self, EtatBureau, FenetreVue, Placement, Systeme};
use crate::config;

/// Nom de la valeur posée sous la clé RunOnce.
pub const VALEUR_RUNONCE: &str = "Session Dock - restaurer";
/// Sous-commande lancée par RunOnce au démarrage suivant.
pub const ARG_RESTAURER: &str = "restaurer-etat";

/// Clé RunOnce visée (paramétrable : base de test sous HKCU dans les tests, jamais la vraie clé).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleRunOnce {
    /// Chemin sous HKCU, p. ex. `Software\Microsoft\Windows\CurrentVersion\RunOnce`.
    pub cle: String,
}

impl CleRunOnce {
    /// La vraie clé RunOnce de l'utilisateur.
    pub fn windows() -> Self {
        CleRunOnce {
            cle: r"Software\Microsoft\Windows\CurrentVersion\RunOnce".to_string(),
        }
    }

    /// Clé de test sous `HKCU\<base>\RunOnce`.
    pub fn sous(base: &str) -> Self {
        CleRunOnce {
            cle: format!(r"{base}\RunOnce"),
        }
    }
}

/// Commande posée sous RunOnce : `"<exe>" restaurer-etat [--donnees "<D>"]`.
pub fn commande_runonce(exe: &Path, donnees: Option<&Path>) -> String {
    let _ = (exe, donnees);
    String::new()
}

/// Écrit la valeur RunOnce puis la relit (égalité exigée).
pub fn poser_runonce(cle: &CleRunOnce, commande: &str) -> Result<(), String> {
    let _ = (cle, commande);
    Err("non implémenté (P1.6a)".into())
}

/// Retire la valeur RunOnce (absente = succès).
pub fn retirer_runonce(cle: &CleRunOnce) -> Result<(), String> {
    let _ = cle;
    Err("non implémenté (P1.6a)".into())
}

/// Implémentation réelle de [`bureau::Systeme`].
pub struct SystemeReel {
    debut: Instant,
}

impl SystemeReel {
    pub fn new() -> Self {
        SystemeReel {
            debut: Instant::now(),
        }
    }
}

impl Default for SystemeReel {
    fn default() -> Self {
        Self::new()
    }
}

impl Systeme for SystemeReel {
    fn fenetres(&mut self) -> Vec<FenetreVue> {
        Vec::new()
    }
    fn lancer(&mut self, exe: &str, ligne_commande: Option<&str>) -> std::io::Result<u32> {
        let _ = (exe, ligne_commande);
        Err(std::io::Error::other("non implémenté (P1.6a)"))
    }
    fn ouvrir_explorateur(&mut self, dossier: &str) -> std::io::Result<()> {
        let _ = dossier;
        Err(std::io::Error::other("non implémenté (P1.6a)"))
    }
    fn placer(&mut self, hwnd: isize, placement: &Placement) -> Result<(), String> {
        let _ = (hwnd, placement);
        Err("non implémenté (P1.6a)".into())
    }
    fn attendre(&mut self, duree: Duration) {
        std::thread::sleep(duree);
    }
    fn ecoule(&self) -> Duration {
        self.debut.elapsed()
    }
}

/// Capture complète : fenêtres, dossiers de l'Explorateur, fenêtres VS Code complétées, sessions orphelines.
pub fn capturer_tout(sources: &config::Sources) -> EtatBureau {
    let _ = sources;
    EtatBureau::vide(String::new())
}

/// Boîte Oui/Non (icône question, premier plan). `true` = Oui.
pub fn confirmer(message: &str) -> bool {
    let _ = message;
    false
}

/// Boîte d'erreur (pour les flux sans console, p. ex. lancés par la jump list).
pub fn afficher_erreur(message: &str) {
    let _ = message;
}

/// `shutdown.exe /r /t 0` (jamais `/f`), code de sortie vérifié.
pub fn redemarrer() -> Result<(), String> {
    Err("non implémenté (P1.6a)".into())
}

/// Flux complet. `redemarrer == false` : capture et écriture seules (pas de boîte, pas de RunOnce,
/// pas de redémarrage). Rend un message récapitulatif (compteurs, jamais de titre).
pub fn sauver_et_redemarrer(
    sources: &config::Sources,
    exe: &Path,
    cle: &CleRunOnce,
    redemarrer: bool,
) -> Result<String, String> {
    let _ = (sources, exe, cle, redemarrer, bureau::VERSION_FORMAT);
    Err("non implémenté (P1.6a)".into())
}

/// Restauration (lancée par RunOnce). `a_blanc` : plan seul, rien lancé ni consommé.
pub fn restaurer(sources: &config::Sources, a_blanc: bool) -> Result<String, String> {
    let _ = (sources, a_blanc);
    Err("non implémenté (P1.6a)".into())
}
