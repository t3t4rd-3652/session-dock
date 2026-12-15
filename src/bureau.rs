//! État du bureau sauvegardé avant un redémarrage (« instantané »), relu une fois au démarrage suivant.
//!
//! Fichier `<donnees>\etat-bureau.json`, écrit de façon atomique. Il contient des lignes de commande
//! d'autres programmes : il n'est jamais affiché (ni sortie, ni journal) ; les rapports ne citent que le
//! nom de l'exe. Après restauration, il est renommé `etat-bureau.consomme.json` (une seule restauration).
//!
//! Ce module ne fait que le modèle, la persistance et le trait [`Systeme`] ; la capture
//! (`capture_bureau`, `explorateur`, `restauration_vscode::completer`) et la restauration
//! (`restauration`, `restauration_vscode`) vivent à côté.

use serde::{Deserialize, Serialize};
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Version du format de l'instantané ; un fichier d'une autre version est refusé à la lecture.
pub const VERSION_FORMAT: u32 = 1;
pub const NOM_FICHIER: &str = "etat-bureau.json";
pub const NOM_CONSOMME: &str = "etat-bureau.consomme.json";

/// Rectangle Win32 (pixels physiques ; le processus est rendu conscient du DPI par écran avant capture
/// comme avant restauration, voir `capture_bureau::activer_dpi_par_ecran`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Rect {
    pub gauche: i32,
    pub haut: i32,
    pub droite: i32,
    pub bas: i32,
}

/// Copie de `WINDOWPLACEMENT` (coordonnées de l'espace de travail, comme `GetWindowPlacement`).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Placement {
    /// `SW_SHOWNORMAL` (1), `SW_SHOWMINIMIZED` (2), `SW_SHOWMAXIMIZED` (3)…
    pub show_cmd: u32,
    /// `WPF_*` (p. ex. `WPF_RESTORETOMAXIMIZED`).
    pub drapeaux: u32,
    pub min: (i32, i32),
    pub max: (i32, i32),
    pub normal: Rect,
}

/// Session Claude Code ouverte dans une fenêtre VS Code.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct SessionSauvee {
    /// UUID de la session (transcription `projects/*/<id>.jsonl`).
    pub id: String,
    /// Dossier d'origine de la session (son `cwd`), normalisé par `chemins::normaliser`.
    pub dossier: String,
}

/// Nature d'une fenêtre, qui décide de la façon de la rouvrir.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "genre", rename_all = "kebab-case")]
pub enum Genre {
    /// Fenêtre VS Code : dossier ouvert et sessions Claude Code (complétés par
    /// `restauration_vscode::completer` ; `None` / vide si inconnus). Rouverte par `code <dossier>` et
    /// la reprise de Session Dock, jamais par sa ligne de commande.
    VsCode {
        dossier: Option<String>,
        sessions: Vec<SessionSauvee>,
    },
    /// Fenêtre de l'Explorateur (`CabinetWClass`) : dossier affiché (complété par
    /// `explorateur::dossiers_ouverts` ; `None` si inconnu).
    Explorateur { dossier: Option<String> },
    /// Autre application : relancée par son exe et ses arguments.
    Appli,
}

/// Fenêtre de premier niveau sauvegardée.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FenetreSauvee {
    /// Handle au moment de la capture (sert à l'appariement pendant la capture ; sans valeur après
    /// redémarrage).
    pub hwnd: isize,
    pub pid: u32,
    /// Chemin complet de l'exe (`QueryFullProcessImageNameW`).
    pub exe: String,
    /// Ligne de commande complète du processus, telle que Windows la donne (`None` si illisible).
    /// Jamais affichée.
    pub ligne_commande: Option<String>,
    /// AppUserModelID d'une application empaquetée (`GetApplicationUserModelId`), p. ex. le Bloc-notes
    /// ou Terminal de Windows 11 : leur exe sous `WindowsApps` n'est pas relançable directement ; on
    /// les relance par `explorer.exe shell:AppsFolder\<aumid>`. `None` pour une appli classique.
    #[serde(default)]
    pub aumid: Option<String>,
    pub titre: String,
    pub classe: String,
    pub placement: Placement,
    /// Rang dans l'ordre Z au moment de la capture (0 = au-dessus).
    pub ordre_z: u32,
    pub genre: Genre,
}

/// Pourquoi une fenêtre visible n'a pas été sauvegardée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum RaisonEcart {
    /// Processus élevé (administrateur) : ni lisible ni plaçable depuis un processus normal (UIPI).
    Eleve,
    /// Application du Store / UWP (`ApplicationFrameHost`) : pas d'exe relançable.
    Uwp,
    /// Session Dock lui-même.
    SessionDock,
    /// Bureau, barre des tâches, fenêtres système.
    Systeme,
    /// Exe illisible (processus disparu, accès refusé).
    ExeInconnu,
    /// Fenêtre d'un autre bureau virtuel : non replaçable depuis le bureau courant.
    AutreBureau,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ecartee {
    /// Nom de l'exe seul (p. ex. `Taskmgr.exe`), si connu.
    pub exe: Option<String>,
    pub raison: RaisonEcart,
}

/// Instantané complet.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct EtatBureau {
    pub version: u32,
    /// Horodatage RFC 3339 (UTC) de la capture.
    pub pris_le: String,
    pub fenetres: Vec<FenetreSauvee>,
    pub ecartees: Vec<Ecartee>,
    /// Sessions Claude vivantes au moment de la capture qu'aucune fenêtre sauvegardée ne porte
    /// (p. ex. fenêtre VS Code sans dossier publié) : reprises sans placement à la restauration.
    #[serde(default)]
    pub sessions_orphelines: Vec<SessionSauvee>,
}

impl EtatBureau {
    pub fn vide(pris_le: String) -> EtatBureau {
        EtatBureau {
            version: VERSION_FORMAT,
            pris_le,
            fenetres: Vec::new(),
            ecartees: Vec::new(),
            sessions_orphelines: Vec::new(),
        }
    }
}

/// Issue de la restauration d'une fenêtre (rapport : nom de l'exe seul, jamais titre ni arguments).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(tag = "issue", content = "detail", rename_all = "kebab-case")]
pub enum Issue {
    /// Rouverte et replacée.
    Restauree,
    /// Rouverte, mais placement impossible (raison).
    RouverteNonPlacee(String),
    /// Non rouverte (raison).
    NonRestauree(String),
    /// Volontairement ignorée (raison : déjà ouverte, genre non relançable…).
    Ignoree(String),
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ResultatFenetre {
    /// Nom de l'exe seul.
    pub exe: String,
    pub issue: Issue,
}

/// Fenêtre de premier niveau visible maintenant (mêmes filtres que la capture), pour retrouver celle
/// qu'une relance a créée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenetreVue {
    pub hwnd: isize,
    pub pid: u32,
    /// Chemin complet de l'exe, si lisible.
    pub exe: Option<String>,
    pub titre: String,
    pub classe: String,
}

/// Ce dont la restauration a besoin du système (réel dans `main`, simulé dans les tests).
pub trait Systeme {
    /// Fenêtres de premier niveau visibles (`capture_bureau::fenetres_visibles`).
    fn fenetres(&mut self) -> Vec<FenetreVue>;
    /// Lance un programme ; `ligne_commande` est la ligne complète sauvegardée (exe compris), ou `None`
    /// pour l'exe seul. Rend le PID.
    fn lancer(&mut self, exe: &str, ligne_commande: Option<&str>) -> io::Result<u32>;
    /// Ouvre une fenêtre de l'Explorateur sur `dossier` (`explorateur::ouvrir`).
    fn ouvrir_explorateur(&mut self, dossier: &str) -> io::Result<()>;
    /// Applique un placement (`restauration::placer`).
    fn placer(&mut self, hwnd: isize, p: &Placement) -> Result<(), String>;
    fn attendre(&mut self, d: Duration);
    fn ecoule(&self) -> Duration;
}

/// Nom de l'exe seul (dernier composant du chemin, séparateurs `\` ou `/`).
pub fn nom_exe(chemin: &str) -> String {
    chemin
        .rsplit(['\\', '/'])
        .next()
        .unwrap_or(chemin)
        .to_string()
}

pub fn chemin(donnees: &Path) -> PathBuf {
    donnees.join(NOM_FICHIER)
}

pub fn chemin_consomme(donnees: &Path) -> PathBuf {
    donnees.join(NOM_CONSOMME)
}

/// Écrit l'instantané (atomique). Rend le chemin écrit.
pub fn ecrire(donnees: &Path, etat: &EtatBureau) -> io::Result<PathBuf> {
    std::fs::create_dir_all(donnees)?;
    let c = chemin(donnees);
    let octets = serde_json::to_vec_pretty(etat).map_err(io::Error::other)?;
    crate::atomique::ecrire_atomique(&c, &octets)?;
    Ok(c)
}

/// Lit l'instantané en attente. `Ok(None)` s'il n'y en a pas ; `Err` s'il est illisible ou d'une autre
/// version (message sans contenu du fichier).
pub fn lire(donnees: &Path) -> Result<Option<EtatBureau>, String> {
    let c = chemin(donnees);
    let octets = match std::fs::read(&c) {
        Ok(o) => o,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(format!("instantané illisible ({e})")),
    };
    let etat: EtatBureau =
        serde_json::from_slice(&octets).map_err(|e| format!("instantané invalide ({e})"))?;
    if etat.version != VERSION_FORMAT {
        return Err(format!(
            "instantané de version {} (attendue : {VERSION_FORMAT})",
            etat.version
        ));
    }
    Ok(Some(etat))
}

/// Marque l'instantané comme consommé (renommé ; remplace un ancien consommé).
pub fn marquer_consomme(donnees: &Path) -> io::Result<()> {
    crate::atomique::renommer_avec_reprises(&chemin(donnees), &chemin_consomme(donnees)).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn exemple() -> EtatBureau {
        let mut e = EtatBureau::vide("2026-12-14T18:00:00Z".into());
        e.fenetres.push(FenetreSauvee {
            hwnd: 0x1234,
            pid: 42,
            exe: r"C:\Program Files\App\app.exe".into(),
            ligne_commande: Some(r#""C:\Program Files\App\app.exe" --x"#.into()),
            aumid: None,
            titre: "Titre".into(),
            classe: "Classe".into(),
            placement: Placement {
                show_cmd: 3,
                drapeaux: 0,
                min: (-1, -1),
                max: (-1, -1),
                normal: Rect {
                    gauche: 10,
                    haut: 20,
                    droite: 810,
                    bas: 620,
                },
            },
            ordre_z: 0,
            genre: Genre::VsCode {
                dossier: Some(r"D:\p".into()),
                sessions: vec![SessionSauvee {
                    id: "a1b2c3d4-0000-4000-8000-000000000001".into(),
                    dossier: r"D:\p".into(),
                }],
            },
        });
        e.ecartees.push(Ecartee {
            exe: Some("Taskmgr.exe".into()),
            raison: RaisonEcart::Eleve,
        });
        e
    }

    #[test]
    fn aller_retour_et_consommation() {
        let d = tempfile::tempdir().unwrap();
        assert_eq!(lire(d.path()).unwrap(), None);
        let e = exemple();
        ecrire(d.path(), &e).unwrap();
        assert_eq!(lire(d.path()).unwrap(), Some(e));
        marquer_consomme(d.path()).unwrap();
        assert_eq!(lire(d.path()).unwrap(), None);
        assert!(chemin_consomme(d.path()).is_file());
    }

    #[test]
    fn autre_version_refusee() {
        let d = tempfile::tempdir().unwrap();
        let mut e = exemple();
        e.version = VERSION_FORMAT + 1;
        ecrire(d.path(), &e).unwrap();
        assert!(lire(d.path()).unwrap_err().contains("version"));
    }

    #[test]
    fn nom_exe_seul() {
        assert_eq!(nom_exe(r"C:\a\b\Code.exe"), "Code.exe");
        assert_eq!(nom_exe("/usr/bin/x"), "x");
        assert_eq!(nom_exe("x.exe"), "x.exe");
    }
}
