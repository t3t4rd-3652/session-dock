//! Moteur commun à l'interface et à la ligne de commande : catalogue, actualisation, actions.

use crate::catalogue::{Catalogue, EtatSession, Magasin, Provenance};
use crate::chemins::{self, Hote};
use crate::config::Sources;
use crate::decouverte::{self, Bilan, Observation, Vue};
use crate::fermeture::{self, IssueFermeture};
use crate::journal::{Entree, Journal};
use crate::lien::{LienSession, est_uuid};
use crate::processus::Instantane;
use crate::reprise::{self, DelaisReprise, Environnement, PresenceAction, Rapport};
use crate::vscode::{CacheJournaux, CommandeCode};
use crate::zed::{self, CommandeZed, EnvironnementZed, ErreurZed, IssueZed, RapportZed};
use chrono::Utc;
use std::collections::HashSet;
use std::io;
use std::path::Path;
use std::sync::mpsc;
use std::time::{Duration, Instant};

pub struct Moteur {
    pub sources: Sources,
    pub magasin: Magasin,
    pub catalogue: Catalogue,
    pub provenance: Provenance,
    pub journal: Journal,
    pub cache: CacheJournaux,
    pub hotes_en_cours: HashSet<u32>,
    pub sessions_en_cours: HashSet<String>,
    pub dernier_bilan: Bilan,
    pub erreur_enregistrement: Option<String>,
}

impl Moteur {
    pub fn ouvrir(sources: Sources) -> Moteur {
        let mut magasin = Magasin::nouveau(&sources.donnees);
        let (catalogue, provenance) = magasin.charger();
        let journal = Journal::nouveau(&sources.donnees);
        Moteur {
            sources,
            magasin,
            catalogue,
            provenance,
            journal,
            cache: CacheJournaux::default(),
            hotes_en_cours: HashSet::new(),
            sessions_en_cours: HashSet::new(),
            dernier_bilan: Bilan::default(),
            erreur_enregistrement: None,
        }
    }

    pub fn observer(&mut self) -> Observation {
        decouverte::observer(&self.sources, &mut self.cache)
    }

    /// Relit tout, met à jour et enregistre le catalogue, et rend la vue.
    pub fn actualiser(&mut self, progres: &mut dyn FnMut(usize, usize)) -> Vue {
        let obs = self.observer();
        self.dernier_bilan = decouverte::mettre_a_jour(
            &mut self.catalogue,
            &self.sources.racine_claude,
            &obs,
            progres,
        );
        self.enregistrer();
        let fenetres = obs.fenetres(&self.sources.racine_claude, &self.hotes_en_cours);
        decouverte::construire_vue(&self.catalogue, &obs, fenetres, self.avertissements(&obs))
    }

    pub fn enregistrer(&mut self) {
        self.erreur_enregistrement = self
            .magasin
            .enregistrer(&self.catalogue)
            .err()
            .map(|e| e.to_string());
    }

    fn avertissements(&self, obs: &Observation) -> Vec<String> {
        let mut v = Vec::new();
        if let Some(r) = &self.magasin.lecture_seule {
            v.push(r.clone());
        }
        if self.provenance == Provenance::Secours {
            v.push("catalogue principal illisible : copie .bak utilisée".into());
        }
        if let Some(e) = &self.erreur_enregistrement
            && self.magasin.lecture_seule.is_none()
        {
            v.push(format!("catalogue non enregistré : {e}"));
        }
        if self.sources.code.is_none() {
            v.push("VS Code (Code.exe) introuvable : ouvrir et reprendre sont impossibles".into());
        }
        if !obs.sessions.illisibles.is_empty() {
            v.push(format!(
                "{} fichier(s) de session au format non reconnu (mise à jour de Claude Code ?)",
                obs.sessions.illisibles.len()
            ));
        }
        if self.dernier_bilan.non_reconnues > 0 {
            v.push(format!(
                "{} transcription(s) au format non reconnu",
                self.dernier_bilan.non_reconnues
            ));
        }
        v
    }

    pub fn ecrire_journal(&self, e: &Entree) {
        let _ = self.journal.ecrire(e);
    }

    /// Préférence explicite de l'utilisateur et état après une reprise.
    pub fn noter_reprise(&mut self, r: &Rapport) {
        if let Some(p) = self
            .catalogue
            .projets
            .iter_mut()
            .find(|p| p.sessions.iter().any(|s| s.session_id == r.session_id))
        {
            p.session_preferee = Some(r.session_id.clone());
        }
        if matches!(
            r.issue,
            reprise::Issue::Verifiee | reprise::Issue::DejaOuverte
        ) && let Some(s) = self.catalogue.session_mut(&r.session_id)
        {
            s.etat = EtatSession::Ouverte;
            s.pid = r.pid_claude;
        }
        self.enregistrer();
        let mut e = Entree::nouvelle("reprendre", r.issue.code());
        e.session_id = Some(r.session_id.clone());
        e.dossier = Some(r.dossier.clone());
        e.window_id = r.window_id;
        e.pid_hote = r.pid_hote;
        e.branche = r.branche.map(|b| b.code().to_string());
        e.duree_ms = Some(r.duree_ms);
        e.details = r.etapes.clone();
        self.ecrire_journal(&e);
    }
}

/// Environnement réel du flux « Reprendre ».
pub struct EnvReel {
    pub sources: Sources,
    pub code: CommandeCode,
    pub cache: CacheJournaux,
    pub t0: Instant,
}

impl EnvReel {
    pub fn nouveau(sources: &Sources) -> Option<EnvReel> {
        Some(EnvReel {
            code: sources.code.clone()?,
            sources: sources.clone(),
            cache: CacheJournaux::default(),
            t0: Instant::now(),
        })
    }
}

/// Le dossier est-il joignable ? Contrôle fait hors du fil de l'interface, avec un délai (un chemin
/// `\\wsl.localhost\…` peut démarrer WSL, un lecteur réseau déconnecté peut bloquer).
pub fn presence_action(dossier: &str, delai: Duration) -> PresenceAction {
    let est_dir = |p: String| -> Option<bool> {
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let _ = tx.send(Path::new(&p).is_dir());
        });
        rx.recv_timeout(delai).ok()
    };
    let n = chemins::normaliser(dossier);
    if let Some(racine) = chemins::racine_wsl(&n) {
        match est_dir(racine) {
            None => return PresenceAction::DelaiDepasse,
            Some(false) => return PresenceAction::HoteWslIndisponible,
            Some(true) => {}
        }
    }
    match est_dir(n) {
        None => PresenceAction::DelaiDepasse,
        Some(true) => PresenceAction::Present,
        Some(false) => PresenceAction::Introuvable,
    }
}

/// Une transcription `projects/*/<id>.jsonl` existe-t-elle ?
pub fn transcription_existe(racine_claude: &Path, id: &str) -> bool {
    if !est_uuid(id) {
        return false;
    }
    let Ok(it) = std::fs::read_dir(racine_claude.join("projects")) else {
        return false;
    };
    it.flatten()
        .any(|e| e.path().join(format!("{id}.jsonl")).is_file())
}

impl Environnement for EnvReel {
    fn observer(&mut self) -> Observation {
        decouverte::observer(&self.sources, &mut self.cache)
    }
    fn ouvrir_dossier(&mut self, dossier: &str) -> io::Result<()> {
        self.code.ouvrir_dossier(dossier).map(|_| ())
    }
    fn envoyer_lien(&mut self, lien: &LienSession) -> io::Result<()> {
        self.code.envoyer_lien(lien).map(|_| ())
    }
    fn premier_plan(&mut self) -> Option<crate::processus::FenetrePremierPlan> {
        crate::processus::premier_plan()
    }
    fn presence(&mut self, dossier: &str) -> PresenceAction {
        let delai = if chemins::hote(dossier) == Hote::Windows {
            Duration::from_secs(10)
        } else {
            Duration::from_secs(25)
        };
        presence_action(dossier, delai)
    }
    fn transcription_presente(&mut self, session_id: &str) -> bool {
        transcription_existe(&self.sources.racine_claude, session_id)
    }
    fn attendre(&mut self, d: Duration) {
        std::thread::sleep(d);
    }
    fn ecoule(&self) -> Duration {
        self.t0.elapsed()
    }
}

/// « Reprendre » une session du catalogue (ou un identifiant quelconque si `dossier` est donné).
pub fn reprendre(
    sources: &Sources,
    session_id: &str,
    dossier: &str,
    delais: DelaisReprise,
) -> Rapport {
    match EnvReel::nouveau(sources) {
        Some(mut env) => reprise::reprendre(&mut env, session_id, dossier, delais),
        None => Rapport {
            session_id: session_id.into(),
            dossier: dossier.into(),
            branche: None,
            issue: reprise::Issue::Refus("VS Code (Code.exe) introuvable".into()),
            window_id: None,
            pid_hote: None,
            pid_claude: None,
            duree_ms: 0,
            etapes: vec![],
        },
    }
}

/// « Ouvrir » : `code <dossier>` après contrôle de présence.
pub fn ouvrir(sources: &Sources, dossier: &str) -> Result<String, String> {
    let code = sources
        .code
        .as_ref()
        .ok_or("VS Code (Code.exe) introuvable")?;
    let n = chemins::normaliser(dossier);
    let delai = if chemins::hote(&n) == Hote::Windows {
        10
    } else {
        25
    };
    match presence_action(&n, Duration::from_secs(delai)) {
        PresenceAction::Present => {}
        PresenceAction::Introuvable => return Err("dossier introuvable".into()),
        PresenceAction::HoteWslIndisponible => return Err("hôte WSL indisponible".into()),
        PresenceAction::DelaiDepasse => return Err("dossier injoignable (délai dépassé)".into()),
    }
    code.ouvrir_dossier(&n)
        .map(|_| format!("dossier ouvert dans VS Code : {n}"))
        .map_err(|e| format!("VS Code ne se lance pas ({e})"))
}

/// Environnement réel de « Reprendre dans Zed ».
struct EnvZedReel {
    sources: Sources,
    zed: CommandeZed,
    cache: CacheJournaux,
}

impl EnvironnementZed for EnvZedReel {
    fn session_ouverte(&mut self, session_id: &str) -> Option<u32> {
        decouverte::observer(&self.sources, &mut self.cache)
            .session(session_id)
            .map(|s| s.pid)
    }
    fn presence(&mut self, dossier: &str) -> PresenceAction {
        let delai = if chemins::hote(dossier) == Hote::Windows {
            10
        } else {
            25
        };
        presence_action(dossier, Duration::from_secs(delai))
    }
    fn transcription_presente(&mut self, session_id: &str) -> bool {
        transcription_existe(&self.sources.racine_claude, session_id)
    }
    fn ouvrir_dans_zed(&mut self, dossier: &str) -> Result<(), ErreurZed> {
        self.zed.ouvrir_dossier(dossier, zed::DELAI_REPONSE)
    }
}

/// « Reprendre dans Zed » : seul point d'entrée de l'action Zed sur une session (voir [`zed::reprendre`]).
pub fn reprendre_zed(sources: &Sources, session_id: &str, dossier: &str) -> RapportZed {
    match &sources.zed {
        Some(z) => zed::reprendre(
            &mut EnvZedReel {
                sources: sources.clone(),
                zed: z.clone(),
                cache: CacheJournaux::default(),
            },
            session_id,
            dossier,
        ),
        None => RapportZed {
            session_id: session_id.into(),
            dossier: chemins::normaliser(dossier),
            issue: IssueZed::Refus("Zed introuvable (bin\\zed.exe)".into()),
        },
    }
}

/// « Ouvrir dans Zed » : `zed --existing <dossier>` après contrôle de présence.
pub fn ouvrir_zed(sources: &Sources, dossier: &str) -> Result<String, String> {
    let z = sources
        .zed
        .as_ref()
        .ok_or("Zed introuvable (bin\\zed.exe)")?;
    let n = chemins::normaliser(dossier);
    if matches!(chemins::hote(&n), Hote::Wsl { .. }) {
        return Err("projet WSL : non pris en charge dans Zed".into());
    }
    match presence_action(&n, Duration::from_secs(10)) {
        PresenceAction::Present => {}
        PresenceAction::Introuvable => return Err("dossier introuvable".into()),
        PresenceAction::HoteWslIndisponible => return Err("hôte WSL indisponible".into()),
        PresenceAction::DelaiDepasse => return Err("dossier injoignable (délai dépassé)".into()),
    }
    z.ouvrir_dossier(&n, zed::DELAI_REPONSE)
        .map(|_| format!("dossier ouvert dans Zed : {n}"))
        .map_err(|e| e.to_string())
}

/// « Fermer » une fenêtre : relecture, décision, catalogue écrit, demande au compagnon, vérification.
pub fn fermer(moteur: &std::sync::Mutex<Moteur>, pid_hote: u32) -> IssueFermeture {
    // Une fermeture à la fois (protocole, « Activation ») : contrôle et réservation sous le même verrou,
    // libération sur toutes les sorties.
    {
        let mut m = moteur.lock().unwrap_or_else(|e| e.into_inner());
        if let Err(r) = fermeture::reserver(&mut m.hotes_en_cours, pid_hote) {
            return IssueFermeture::Annulee(r.to_string());
        }
    }
    let issue = fermer_reserve(moteur, pid_hote);
    moteur
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .hotes_en_cours
        .remove(&pid_hote);
    issue
}

fn fermer_reserve(moteur: &std::sync::Mutex<Moteur>, pid_hote: u32) -> IssueFermeture {
    let (sources, obs) = {
        let mut m = moteur.lock().unwrap_or_else(|e| e.into_inner());
        let obs = m.observer();
        (m.sources.clone(), obs)
    };
    let fenetres = obs.fenetres(&sources.racine_claude, &HashSet::new());
    let Some(f) = fenetres.iter().find(|f| f.pid_hote == pid_hote) else {
        return IssueFermeture::Annulee("fenêtre disparue".into());
    };
    let demande = match &f.decision {
        Ok(d) => d.clone(),
        Err(refus) => {
            let causes: Vec<String> = refus.iter().map(|r| r.to_string()).collect();
            let mut e = Entree::nouvelle("fermer", "refus-session-dock");
            e.pid_hote = Some(pid_hote);
            e.window_id = f.window_id;
            e.details = causes.clone();
            moteur
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .ecrire_journal(&e);
            return IssueFermeture::Annulee(format!("refus : {}", causes.join(" ; ")));
        }
    };
    let autres: Vec<u32> = fenetres
        .iter()
        .map(|x| x.pid_hote)
        .filter(|p| *p != pid_hote)
        .collect();
    let ids: Vec<String> = demande.iter().map(|d| d.session_id.clone()).collect();
    let issue = fermeture::executer(
        &sources.dossier_compagnon,
        pid_hote,
        demande,
        &autres,
        || {
            // Le catalogue est écrit AVANT la demande (flux « fermer sans perte », étape 2).
            let mut m = moteur.lock().unwrap_or_else(|e| e.into_inner());
            let maintenant = decouverte::iso_ms(Utc::now().timestamp_millis());
            for id in &ids {
                if let Some(s) = m.catalogue.session_mut(id) {
                    s.fermee_le = maintenant.clone();
                    s.fermee_par_session_dock = true;
                }
            }
            m.magasin.enregistrer(&m.catalogue).map(|_| ())
        },
        Instantane::prendre,
        fermeture::DelaisFermeture::default(),
    );
    let m = moteur.lock().unwrap_or_else(|e| e.into_inner());
    let mut e = Entree::nouvelle("fermer", issue.code());
    e.pid_hote = Some(pid_hote);
    e.window_id = f.window_id;
    if let IssueFermeture::Confirmee { duree_ms } = &issue {
        e.duree_ms = Some(*duree_ms);
    }
    e.details = vec![issue.message()];
    m.ecrire_journal(&e);
    issue
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn presence_avec_delai() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().to_string_lossy().into_owned();
        assert_eq!(
            presence_action(&d, Duration::from_secs(5)),
            PresenceAction::Present
        );
        assert_eq!(
            presence_action(&format!("{d}\\absent"), Duration::from_secs(5)),
            PresenceAction::Introuvable
        );
        assert!(!transcription_existe(t.path(), "../x"));
        let p = t.path().join("projects").join("slug");
        std::fs::create_dir_all(&p).unwrap();
        std::fs::write(p.join("1104bd32-9575-4723-a257-ace5e130eca1.jsonl"), "{}\n").unwrap();
        assert!(transcription_existe(
            t.path(),
            "1104bd32-9575-4723-a257-ace5e130eca1"
        ));
    }
}
