//! Catalogue de Session Dock (`donnees\catalogue.json`, hors git) : projets, sessions, préférences, réglages.
//!
//! - Une fiche par **session**, clé de projet = `cwd` normalisé.
//! - Écriture atomique (temporaire unique + renommage repris 15 fois), copie `.bak` de la version
//!   précédente avant chaque remplacement, champ `version`.
//! - Un catalogue d'une version plus récente n'est jamais réécrit (lecture seule).
//! - Données minimales : chemins, identifiants, titres et messages **tronqués**. Le catalogue n'est
//!   pas une sauvegarde des conversations.

use crate::atomique;
use crate::formats_claude::ResumeTranscription;
use crate::processus::Instantane;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

pub const VERSION_CATALOGUE: u32 = 1;
pub const NOM_CATALOGUE: &str = "catalogue.json";

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Catalogue {
    pub version: u32,
    pub reglages: Reglages,
    pub projets: Vec<Projet>,
}

impl Default for Catalogue {
    fn default() -> Self {
        Catalogue {
            version: VERSION_CATALOGUE,
            reglages: Reglages::default(),
            projets: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq)]
#[serde(default)]
pub struct Reglages {
    /// Action groupée « Fermer les fenêtres au repos » ; `false` par défaut (protocole, « Activation »).
    pub fermeture_automatique: bool,
    /// Rétention des transcriptions par Claude (`cleanupPeriodDays` de Claude Code).
    pub retention_jours: u32,
    /// Alerte affichée ce nombre de jours avant l'effacement.
    pub alerte_jours: u32,
    /// `systeme`, `clair` ou `sombre`.
    pub theme: String,
    /// Montrer aussi les sessions masquées par défaut (dossiers temporaires, `claude -p`, sous-agents).
    pub tout_afficher: bool,
    /// « Reprendre » : attente maximale (s) de la fenêtre neuve après `code <dossier>`, avant le repli
    /// focus (lien sans `windowId`). Borné à 2–60 s ; défaut tiré de mesures (`reprise.rs`).
    pub delai_fenetre_neuve_s: u32,
    /// Interface : filtre par état, tri et projet choisi (clé ; `None` : toutes les sessions), gardés
    /// d'un lancement à l'autre. La taille et la position de la fenêtre sont gardées par eframe.
    pub filtre_etat: crate::filtre::FiltreEtat,
    pub tri: crate::filtre::Tri,
    pub projet_choisi: Option<String>,
    /// Famille de couleurs : `cuivre` (défaut), `cobalt`, `jardin`, `graphite` (`apparence::Famille`).
    pub palette: String,
    /// Fermer la fenêtre la garde dans la zone de notification (« Quitter » depuis l'icône).
    pub zone_notification: bool,
}

impl Default for Reglages {
    fn default() -> Self {
        Reglages {
            fermeture_automatique: false,
            retention_jours: 365,
            alerte_jours: 7,
            theme: "systeme".into(),
            tout_afficher: false,
            delai_fenetre_neuve_s: crate::reprise::DELAI_FENETRE_NEUVE_DEFAUT_S,
            filtre_etat: Default::default(),
            tri: Default::default(),
            projet_choisi: None,
            palette: "cuivre".into(),
            zone_notification: true,
        }
    }
}

impl Reglages {
    /// Délais de « Reprendre » d'après ces réglages.
    pub fn delais_reprise(&self) -> crate::reprise::DelaisReprise {
        crate::reprise::DelaisReprise::avec_fenetre_neuve(self.delai_fenetre_neuve_s)
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Projet {
    pub cle: String,
    pub dossier: String,
    pub nom: String,
    /// `Windows`, `WSL Debian`… (distingue les homonymes).
    pub hote: String,
    pub epingle: bool,
    /// Retiré de la liste par l'utilisateur (la fiche reste dans le catalogue).
    pub masque: bool,
    /// Session choisie explicitement, gardée d'un lancement à l'autre.
    pub session_preferee: Option<String>,
    pub derniere_activite: Option<String>,
    pub point_de_reprise: Option<String>,
    pub sessions: Vec<SessionCatalogue>,
}

#[derive(Debug, Clone, Copy, Serialize, Deserialize, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum EtatSession {
    Ouverte,
    #[default]
    Fermee,
    Effacee,
}

impl EtatSession {
    pub fn libelle(&self) -> &'static str {
        match self {
            EtatSession::Ouverte => "ouverte",
            EtatSession::Fermee => "fermée",
            EtatSession::Effacee => "effacée",
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct Transcription {
    pub chemin: Option<String>,
    pub presente: bool,
    pub taille: u64,
    /// Date de modification (ms epoch) : sert au cache et au calcul de l'effacement.
    pub modifiee_ms: i64,
    /// Date d'effacement prévue (AAAA-MM-JJ), d'après la rétention.
    pub efface_le: Option<String>,
}

#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Default)]
#[serde(default)]
pub struct SessionCatalogue {
    pub session_id: String,
    pub titre: Option<String>,
    pub origine: Option<String>,
    pub creee: Option<String>,
    pub derniere_activite: Option<String>,
    pub premier_message: Option<String>,
    pub dernier_message: Option<String>,
    pub phase_plan: Option<String>,
    pub transcription: Transcription,
    pub etat: EtatSession,
    pub pid: Option<u32>,
    pub statut: Option<String>,
    pub fermee_le: Option<String>,
    #[serde(alias = "fermee_par_lanceur")]
    pub fermee_par_session_dock: bool,
    /// `cwd` d'origine tel que lu (avant normalisation).
    pub cwd: Option<String>,
    /// Format de la transcription non reconnu : raison.
    pub format_non_reconnu: Option<String>,
    /// Cache de lecture de la transcription (reprise incrémentale).
    pub lecture: ResumeTranscription,
}

impl Catalogue {
    pub fn projet(&self, cle: &str) -> Option<&Projet> {
        self.projets.iter().find(|p| p.cle == cle)
    }
    pub fn projet_mut(&mut self, cle: &str) -> Option<&mut Projet> {
        self.projets.iter_mut().find(|p| p.cle == cle)
    }
    pub fn session(&self, id: &str) -> Option<(&Projet, &SessionCatalogue)> {
        self.projets.iter().find_map(|p| {
            p.sessions
                .iter()
                .find(|s| s.session_id == id)
                .map(|s| (p, s))
        })
    }
    pub fn session_mut(&mut self, id: &str) -> Option<&mut SessionCatalogue> {
        self.projets
            .iter_mut()
            .find_map(|p| p.sessions.iter_mut().find(|s| s.session_id == id))
    }
}

/// D'où vient le catalogue chargé.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Provenance {
    Principal,
    /// Le fichier principal était illisible : copie `.bak` utilisée.
    Secours,
    Neuf,
}

/// Accès au fichier du catalogue.
#[derive(Debug, Clone)]
pub struct Magasin {
    pub chemin: PathBuf,
    /// Raison de la lecture seule (version plus récente, fichiers illisibles) : rien n'est écrit.
    pub lecture_seule: Option<String>,
}

fn analyser(b: &[u8]) -> Result<Catalogue, String> {
    let v: Value = serde_json::from_slice(b).map_err(|e| format!("JSON invalide ({e})"))?;
    let version = v
        .get("version")
        .and_then(Value::as_u64)
        .ok_or_else(|| "champ version absent".to_string())?;
    if version > VERSION_CATALOGUE as u64 {
        return Err(format!("version {version}"));
    }
    serde_json::from_value(v).map_err(|e| format!("format non reconnu ({e})"))
}

pub fn chemin_bak(chemin: &Path) -> PathBuf {
    let mut s = chemin.as_os_str().to_owned();
    s.push(".bak");
    PathBuf::from(s)
}

impl Magasin {
    pub fn nouveau(dossier_donnees: &Path) -> Magasin {
        Magasin {
            chemin: dossier_donnees.join(NOM_CATALOGUE),
            lecture_seule: None,
        }
    }

    /// Charge le catalogue ; ne renvoie jamais d'erreur : un problème met le magasin en lecture seule.
    pub fn charger(&mut self) -> (Catalogue, Provenance) {
        self.nettoyer_temporaires();
        let principal = fs::read(&self.chemin);
        let p = match &principal {
            Ok(b) => Some(analyser(b)),
            Err(e) if e.kind() == io::ErrorKind::NotFound => None,
            Err(e) => Some(Err(format!("lecture impossible ({})", e.kind()))),
        };
        match p {
            Some(Ok(c)) => return (c, Provenance::Principal),
            Some(Err(e)) if e.starts_with("version ") => {
                self.lecture_seule = Some(format!(
                    "catalogue d'une {e} plus récente que cette version de Session Dock (v{VERSION_CATALOGUE}) : lecture seule"
                ));
                return (Catalogue::default(), Provenance::Principal);
            }
            _ => {}
        }
        let erreur_principal = match p {
            Some(Err(e)) => Some(e),
            _ => None,
        };
        match fs::read(chemin_bak(&self.chemin))
            .map_err(|e| e.kind().to_string())
            .and_then(|b| analyser(&b))
        {
            Ok(c) => (c, Provenance::Secours),
            Err(e_bak) => match erreur_principal {
                None => (Catalogue::default(), Provenance::Neuf),
                Some(e) => {
                    self.lecture_seule = Some(format!(
                        "catalogue illisible ({e}) et copie .bak inutilisable ({e_bak}) : lecture seule, fichiers laissés tels quels"
                    ));
                    (Catalogue::default(), Provenance::Neuf)
                }
            },
        }
    }

    /// Enregistre : la version actuelle (si lisible) devient `.bak`, puis écriture atomique.
    pub fn enregistrer(&self, c: &Catalogue) -> io::Result<u32> {
        if let Some(r) = &self.lecture_seule {
            return Err(io::Error::other(r.clone()));
        }
        let mut texte = serde_json::to_vec_pretty(c).map_err(io::Error::other)?;
        texte.push(b'\n');
        if let Ok(actuel) = fs::read(&self.chemin)
            && analyser(&actuel).is_ok()
            && actuel != texte
        {
            atomique::ecrire_atomique(&chemin_bak(&self.chemin), &actuel)?;
        }
        atomique::ecrire_atomique(&self.chemin, &texte)
    }

    /// Export lisible : copie datée du catalogue, à côté de lui.
    pub fn exporter(&self, c: &Catalogue, horodatage: &str) -> io::Result<PathBuf> {
        let dossier = self.chemin.parent().unwrap_or(Path::new("."));
        let f = dossier.join(format!("export-catalogue-{horodatage}.json"));
        let mut texte = serde_json::to_vec_pretty(c).map_err(io::Error::other)?;
        texte.push(b'\n');
        atomique::ecrire_atomique(&f, &texte)?;
        Ok(f)
    }

    /// Temporaires laissés par une écriture interrompue (plus d'une minute) : retirés.
    fn nettoyer_temporaires(&self) {
        let (Some(dossier), Some(nom)) = (self.chemin.parent(), self.chemin.file_name()) else {
            return;
        };
        let nom = nom.to_string_lossy().into_owned();
        let Ok(it) = fs::read_dir(dossier) else {
            return;
        };
        let maintenant = SystemTime::now();
        for e in it.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let ok = (n.starts_with(&format!("{nom}.")) || n.starts_with(&format!("{nom}.bak.")))
                && n.ends_with(".tmp");
            if ok
                && let Ok(m) = e.metadata()
                && atomique::age(&m, maintenant) > Duration::from_secs(60)
            {
                let _ = fs::remove_file(e.path());
            }
        }
    }
}

/// PID inscrit dans le verrou d'instance des données (vivant ou non).
pub fn pid_verrou(dossier: &Path) -> Option<u32> {
    let t = fs::read_to_string(dossier.join("instance.verrou")).ok()?;
    let v: serde_json::Value = serde_json::from_str(&t).ok()?;
    v.get("pid")?.as_u64().map(|p| p as u32)
}

/// Une seule instance de Session Dock (verrou par fichier, `donnees\instance.verrou`).
#[derive(Debug)]
pub struct VerrouInstance {
    chemin: PathBuf,
}

impl VerrouInstance {
    pub fn prendre(dossier: &Path, instantane: &Instantane) -> Result<VerrouInstance, String> {
        fs::create_dir_all(dossier).map_err(|e| format!("dossier des données : {e}"))?;
        let chemin = dossier.join("instance.verrou");
        let moi = std::process::id();
        let contenu = serde_json::json!({ "pid": moi, "debut": instantane.debut(moi).map(|d| d.to_string()) });
        for _ in 0..2 {
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&chemin)
            {
                Ok(mut f) => {
                    use std::io::Write;
                    let _ = f.write_all(contenu.to_string().as_bytes());
                    return Ok(VerrouInstance { chemin });
                }
                Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                    let v: Option<Value> = fs::read(&chemin)
                        .ok()
                        .and_then(|b| serde_json::from_slice(&b).ok());
                    let pid = v
                        .as_ref()
                        .and_then(|v| v.get("pid"))
                        .and_then(Value::as_u64)
                        .map(|p| p as u32);
                    let debut = v
                        .as_ref()
                        .and_then(|v| v.get("debut"))
                        .and_then(Value::as_str)
                        .and_then(|s| s.parse::<u64>().ok());
                    if let (Some(p), Some(d)) = (pid, debut)
                        && p != moi
                        && instantane.vivant(p)
                        && instantane
                            .debut(p)
                            .is_some_and(|r| r.abs_diff(d) <= crate::processus::TOLERANCE_FILETIME)
                    {
                        return Err(format!("Session Dock est déjà ouvert (PID {p})"));
                    }
                    // verrou périmé (processus disparu) : remplacé
                    let _ = fs::remove_file(&chemin);
                }
                Err(e) => return Err(format!("verrou : {e}")),
            }
        }
        Err("verrou impossible à prendre".into())
    }
}

impl Drop for VerrouInstance {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.chemin);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ancienne_cle_de_fermeture_relue() {
        let s: SessionCatalogue =
            serde_json::from_str(r#"{"session_id":"x","fermee_par_lanceur":true}"#).unwrap();
        assert!(s.fermee_par_session_dock);
        let t = serde_json::to_string(&s).unwrap();
        assert!(t.contains("\"fermee_par_session_dock\":true"));
    }

    fn exemple() -> Catalogue {
        let mut c = Catalogue::default();
        c.projets.push(Projet {
            cle: "d:\\projets\\été".into(),
            dossier: "D:\\Projets\\Été".into(),
            nom: "Été".into(),
            hote: "Windows".into(),
            session_preferee: Some("1104bd32-9575-4723-a257-ace5e130eca1".into()),
            sessions: vec![SessionCatalogue {
                session_id: "1104bd32-9575-4723-a257-ace5e130eca1".into(),
                titre: Some("Titre factice".into()),
                ..Default::default()
            }],
            ..Default::default()
        });
        c
    }

    #[test]
    fn aller_retour_version_et_bak() {
        let t = tempfile::tempdir().unwrap();
        let mut m = Magasin::nouveau(t.path());
        let (c0, p) = m.charger();
        assert_eq!(p, Provenance::Neuf);
        assert_eq!(c0.version, 1);
        assert!(
            !c0.reglages.fermeture_automatique,
            "fermeture automatique désactivée par défaut"
        );
        assert_eq!(c0.reglages.retention_jours, 365);
        assert_eq!(c0.reglages.delai_fenetre_neuve_s, 15);
        assert_eq!(
            c0.reglages.delais_reprise(),
            crate::reprise::DelaisReprise::default()
        );
        // catalogue d'avant le réglage : défaut ; réglage présent : pris, borné
        let ancien: Catalogue =
            serde_json::from_str(r#"{"version":1,"reglages":{"fermeture_automatique":false}}"#)
                .unwrap();
        assert_eq!(ancien.reglages.delai_fenetre_neuve_s, 15);
        let regle: Catalogue =
            serde_json::from_str(r#"{"version":1,"reglages":{"delai_fenetre_neuve_s":90}}"#)
                .unwrap();
        assert_eq!(
            regle.reglages.delais_reprise().sans_nouvelle_fenetre,
            Duration::from_secs(60)
        );
        let mut c = exemple();
        m.enregistrer(&c).unwrap();
        assert!(
            !chemin_bak(&m.chemin).exists(),
            "pas de .bak au premier enregistrement"
        );
        c.projets[0].epingle = true;
        m.enregistrer(&c).unwrap();
        // .bak = version précédente
        let bak: Catalogue =
            serde_json::from_slice(&fs::read(chemin_bak(&m.chemin)).unwrap()).unwrap();
        assert!(!bak.projets[0].epingle);
        let v: Value = serde_json::from_slice(&fs::read(&m.chemin).unwrap()).unwrap();
        assert_eq!(v["version"], 1);
        let (c2, p) = Magasin::nouveau(t.path()).charger();
        assert_eq!(p, Provenance::Principal);
        assert_eq!(c2, c);
        assert_eq!(
            c2.session("1104bd32-9575-4723-a257-ace5e130eca1")
                .unwrap()
                .1
                .titre
                .as_deref(),
            Some("Titre factice")
        );
    }

    #[test]
    fn reprise_d_une_ecriture_interrompue() {
        let t = tempfile::tempdir().unwrap();
        let m = Magasin::nouveau(t.path());
        let mut c = exemple();
        m.enregistrer(&c).unwrap();
        c.projets[0].epingle = true;
        m.enregistrer(&c).unwrap();
        // 1) temporaire à moitié écrit laissé par une coupure : le principal reste celui chargé
        let tmp = t.path().join("catalogue.json.0123456789ab.tmp");
        fs::write(&tmp, b"{\"version\":1,\"proj").unwrap();
        let (c1, p) = Magasin::nouveau(t.path()).charger();
        assert_eq!(p, Provenance::Principal);
        assert!(c1.projets[0].epingle);
        // 2) principal tronqué (disque plein) : la copie .bak prend le relais
        let b = fs::read(&m.chemin).unwrap();
        fs::write(&m.chemin, &b[..b.len() / 2]).unwrap();
        let mut m2 = Magasin::nouveau(t.path());
        let (c2, p) = m2.charger();
        assert_eq!(p, Provenance::Secours);
        assert!(!c2.projets[0].epingle, "version précédente");
        assert!(m2.lecture_seule.is_none());
        // l'enregistrement suivant ne copie pas le principal corrompu dans .bak
        m2.enregistrer(&c2).unwrap();
        assert!(analyser(&fs::read(chemin_bak(&m2.chemin)).unwrap()).is_ok());
        assert_eq!(
            Magasin::nouveau(t.path()).charger().1,
            Provenance::Principal
        );
        // 3) principal et .bak illisibles : lecture seule, rien n'est écrasé
        fs::write(&m.chemin, b"{x").unwrap();
        fs::write(chemin_bak(&m.chemin), b"{y").unwrap();
        let mut m3 = Magasin::nouveau(t.path());
        let (c3, _) = m3.charger();
        assert!(c3.projets.is_empty());
        assert!(m3.lecture_seule.is_some());
        assert!(m3.enregistrer(&exemple()).is_err());
        assert_eq!(fs::read(&m.chemin).unwrap(), b"{x");
    }

    #[test]
    fn version_future_en_lecture_seule() {
        let t = tempfile::tempdir().unwrap();
        let f = t.path().join(NOM_CATALOGUE);
        fs::write(&f, br#"{"version":2,"projets":[],"nouveau":true}"#).unwrap();
        let mut m = Magasin::nouveau(t.path());
        let _ = m.charger();
        assert!(m.lecture_seule.as_deref().unwrap().contains("version 2"));
        assert!(m.enregistrer(&Catalogue::default()).is_err());
        assert_eq!(
            fs::read(&f).unwrap(),
            br#"{"version":2,"projets":[],"nouveau":true}"#
        );
        // sans champ version : non reconnu, et sans .bak -> lecture seule
        fs::write(&f, br#"{"projets":[]}"#).unwrap();
        let mut m = Magasin::nouveau(t.path());
        let _ = m.charger();
        assert!(m.lecture_seule.is_some());
    }

    #[cfg(windows)]
    #[test]
    fn renommage_repris_si_la_cible_est_verrouillee() {
        use std::os::windows::fs::OpenOptionsExt;
        let t = tempfile::tempdir().unwrap();
        let m = Magasin::nouveau(t.path());
        m.enregistrer(&exemple()).unwrap();
        // cible ouverte sans partage : le renommage échoue, il est repris, puis réussit à la libération
        let f = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&m.chemin)
            .unwrap();
        let liberation = std::thread::spawn(move || {
            std::thread::sleep(Duration::from_millis(150));
            drop(f);
        });
        let mut c = exemple();
        c.projets[0].masque = true;
        let essais =
            atomique::ecrire_atomique(&m.chemin, &serde_json::to_vec(&c).unwrap()).unwrap();
        liberation.join().unwrap();
        assert!(essais > 1, "renommage repris ({essais} essais)");
        // verrou tenu plus longtemps que les 15 essais : échec, l'ancienne fiche reste lisible
        let f = fs::OpenOptions::new()
            .read(true)
            .share_mode(0)
            .open(&m.chemin)
            .unwrap();
        let r = m.enregistrer(&exemple());
        drop(f);
        assert!(r.is_err());
        let (c2, p) = Magasin::nouveau(t.path()).charger();
        assert_eq!(p, Provenance::Principal);
        assert!(c2.projets[0].masque);
        let restes = fs::read_dir(t.path())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .count();
        assert_eq!(restes, 0, "aucun temporaire laissé");
    }

    #[test]
    fn zone_de_notification_par_defaut() {
        // catalogue d'avant le réglage : la fermeture range Session Dock dans la zone de notification
        let r: Reglages = serde_json::from_str(r#"{"palette":"cobalt"}"#).unwrap();
        assert!(r.zone_notification);
        let r: Reglages = serde_json::from_str(r#"{"zone_notification":false}"#).unwrap();
        assert!(!r.zone_notification);
    }

    #[test]
    fn verrou_d_instance() {
        let t = tempfile::tempdir().unwrap();
        let inst = Instantane::prendre();
        assert_eq!(pid_verrou(t.path()), None);
        let v = VerrouInstance::prendre(t.path(), &inst).unwrap();
        // le PID inscrit sert à réveiller l'instance ouverte (zone de notification)
        assert_eq!(pid_verrou(t.path()), Some(std::process::id()));
        // même processus : le verrou porte notre PID, une 2e prise par un autre processus serait refusée ;
        // ici on simule un verrou d'un PID mort, qui est remplacé
        drop(v);
        fs::write(
            t.path().join("instance.verrou"),
            br#"{"pid":4000000000,"debut":"5"}"#,
        )
        .unwrap();
        let v2 = VerrouInstance::prendre(t.path(), &inst);
        assert!(v2.is_ok());
        drop(v2);
        assert!(!t.path().join("instance.verrou").exists());
        // verrou d'un processus vivant (le processus parent du test, avec sa vraie heure de création)
        #[cfg(windows)]
        {
            let parent = inst.parent(std::process::id()).unwrap();
            if let Some(d) = inst.debut(parent) {
                fs::write(
                    t.path().join("instance.verrou"),
                    format!(r#"{{"pid":{parent},"debut":"{d}"}}"#),
                )
                .unwrap();
                let e = VerrouInstance::prendre(t.path(), &inst).unwrap_err();
                assert!(e.contains("déjà ouvert"), "{e}");
            }
        }
    }
}
