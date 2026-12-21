//! Moteur commun à l'interface et à la ligne de commande : catalogue, actualisation, actions.

use crate::catalogue::{Catalogue, EtatSession, Magasin, Provenance};
use crate::chemins::{self, Hote};
use crate::config::Sources;
use crate::decouverte::{self, Bilan, Observation, Vue};
use crate::fermeture::{self, IssueFermeture};
use crate::journal::{Entree, Journal};
use crate::lien::{LienSession, est_uuid};
use crate::onglets_vscode;
use crate::processus::Instantane;
use crate::reprise::{self, DelaisReprise, Environnement, PresenceAction, Rapport};
use crate::restauration_vscode;
use crate::vscode::{CacheJournaux, CommandeCode};
use crate::zed::{self, CommandeZed, EnvironnementZed, ErreurZed, IssueZed, RapportZed};
use crate::zed_synchro::{self, Cible, IssueSynchro, Parametres, RapportSynchro, SessionVoulue};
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
    /// Vue de Session Dock (sessions vivantes des fenêtres VS Code, catalogue) pour la synchro.
    vue: Option<Vue>,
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
    fn synchroniser(&mut self, dossier: &str) -> Option<String> {
        let s = synchroniser_zed(&self.sources, self.vue.as_ref(), Some(dossier), false);
        s.journaliser(&self.sources);
        Some(s.message())
    }
}

/// « Reprendre dans Zed » : seul point d'entrée de l'action Zed sur une session (voir [`zed::reprendre`]).
/// `vue` : vue courante de Session Dock, pour la synchro des fils (sessions vivantes de VS Code).
pub fn reprendre_zed(
    sources: &Sources,
    session_id: &str,
    dossier: &str,
    vue: Option<Vue>,
) -> RapportZed {
    match &sources.zed {
        Some(z) => zed::reprendre(
            &mut EnvZedReel {
                sources: sources.clone(),
                zed: z.clone(),
                cache: CacheJournaux::default(),
                vue,
            },
            session_id,
            dossier,
        ),
        None => RapportZed {
            session_id: session_id.into(),
            dossier: chemins::normaliser(dossier),
            issue: IssueZed::Refus("Zed introuvable (bin\\zed.exe)".into()),
            synchro: None,
        },
    }
}

/// « Ouvrir dans Zed » : contrôle de présence, synchro des fils du dossier ([`synchroniser_zed`]),
/// puis `zed --existing <dossier>`. Rend le message d'ouverture et la synchro (faite ou non).
pub fn ouvrir_zed(
    sources: &Sources,
    dossier: &str,
    vue: Option<&Vue>,
) -> Result<(String, SynchroZed), String> {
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
    let s = synchroniser_zed(sources, vue, Some(&n), false);
    s.journaliser(sources);
    z.ouvrir_dossier(&n, zed::DELAI_REPONSE)
        .map(|_| (format!("dossier ouvert dans Zed : {n}"), s))
        .map_err(|e| e.to_string())
}

/// Un processus Zed tourne-t-il (l'éditeur `Zed.exe`, ou sa CLI `zed.exe` qui attend une ouverture) ?
/// `None` : liste des processus illisible ou incomplète (la synchro n'écrit pas).
pub fn zed_tourne() -> Option<bool> {
    Instantane::prendre_verifie().map(|i| i.tous().any(|p| p.nom.eq_ignore_ascii_case("zed.exe")))
}

/// Attente maximale du verrou de la synchro (une autre synchro en cours).
const ATTENTE_VERROU_SYNCHRO: Duration = Duration::from_secs(15);

/// Synchro VS Code → Zed : compte rendu et remarques (compteurs seulement).
#[derive(Debug, Clone)]
pub struct SynchroZed {
    pub rapport: RapportSynchro,
    /// Dossiers synchronisés (le dossier demandé, puis ceux que la synchro gère déjà).
    pub dossiers: Vec<String>,
    /// Dossier demandé (`None` : tous).
    pub demande: Option<String>,
    /// Remarques sur les sources (état de VS Code illisible, onglets écartés).
    pub notes: Vec<String>,
}

impl SynchroZed {
    fn refus(m: String) -> SynchroZed {
        SynchroZed {
            rapport: RapportSynchro::depuis(IssueSynchro::Refus(m), None),
            dossiers: vec![],
            demande: None,
            notes: vec![],
        }
    }

    pub fn message(&self) -> String {
        let mut m = self.rapport.message();
        if !self.notes.is_empty() {
            m.push_str(" ; ");
            m.push_str(&self.notes.join(" ; "));
        }
        m
    }

    /// Une conversation de VS Code n'a pas pu être montrée dans Zed (Zed ouvert, refus, échec).
    pub fn a_signaler(&self) -> bool {
        matches!(
            self.rapport.issue,
            IssueSynchro::ZedOuvert | IssueSynchro::Refus(_) | IssueSynchro::Echec(_)
        )
    }

    pub fn journaliser(&self, sources: &Sources) {
        let mut e = Entree::nouvelle("synchro-zed", self.rapport.issue.code());
        e.dossier = self.demande.clone();
        e.details = vec![self.message()];
        let _ = Journal::nouveau(&sources.donnees).ecrire(&e);
    }
}

/// Transcription `projects/*/<id>.jsonl`, si elle existe.
fn fichier_transcription(racine_claude: &Path, id: &str) -> Option<std::path::PathBuf> {
    if !est_uuid(id) {
        return None;
    }
    std::fs::read_dir(racine_claude.join("projects"))
        .ok()?
        .flatten()
        .map(|e| e.path().join(format!("{id}.jsonl")))
        .find(|p| p.is_file())
}

/// La session est-elle tenue par un processus `claude` vivant (catalogue : état « ouverte ») ?
fn session_vivante(vue: Option<&Vue>, id: &str) -> bool {
    vue.is_some_and(|v| {
        v.projets
            .iter()
            .flat_map(|p| p.sessions.iter())
            .any(|s| s.s.session_id.eq_ignore_ascii_case(id) && s.s.etat == EtatSession::Ouverte)
    })
}

/// Sessions ouvertes dans VS Code pour `dossier` : onglets Claude de l'état de l'espace de travail
/// (ce que VS Code rouvrirait) et sessions vivantes de ses fenêtres. Titre et dernière activité : du
/// catalogue ; transcription : relevée sur le disque. Le booléen dit si la liste est complète
/// (état de VS Code trouvé et lu, voir `OngletsDossier::fiable`) : sinon rien n'est réarchivé.
fn voulues_du_dossier(
    sources: &Sources,
    vue: Option<&Vue>,
    inv: &onglets_vscode::Inventaire,
    dossier: &str,
    notes: &mut Vec<String>,
) -> (Vec<SessionVoulue>, bool) {
    let o = onglets_vscode::onglets(inv, dossier);
    let nom = chemins::nom_court(dossier);
    if let Some(e) = &o.erreur {
        notes.push(format!("{nom} : {e}"));
    } else if !o.trouve {
        notes.push(format!(
            "{nom} : aucun état de VS Code pour ce dossier (jamais ouvert dans VS Code ?)"
        ));
    }
    if o.ecartes > 0 {
        notes.push(format!(
            "{nom} : {} onglet(s) Claude illisible(s) ignoré(s)",
            o.ecartes
        ));
    }
    if o.sans_session > 0 {
        notes.push(format!(
            "{nom} : {} onglet(s) Claude neuf(s), sans conversation",
            o.sans_session
        ));
    }
    let fiable = o.fiable();
    let mut ids = o.sessions;
    let cle = chemins::cle(dossier);
    if let Some(v) = vue {
        for f in restauration_vscode::depuis_vue(v) {
            for s in f.sessions {
                if chemins::cle(&s.dossier) == cle && !ids.contains(&s.id) {
                    ids.push(s.id);
                }
            }
        }
    }
    let voulues = ids
        .into_iter()
        .map(|id| {
            let cat = vue.and_then(|v| {
                v.projets
                    .iter()
                    .flat_map(|p| p.sessions.iter())
                    .find(|s| s.s.session_id.eq_ignore_ascii_case(&id))
            });
            let fichier = fichier_transcription(&sources.racine_claude, &id);
            let activite = cat
                .and_then(|s| s.s.derniere_activite.as_deref())
                .and_then(|d| chrono::DateTime::parse_from_rfc3339(d).ok())
                .map(|d| d.with_timezone(&Utc))
                .or_else(|| {
                    fichier
                        .as_ref()
                        .and_then(|f| std::fs::metadata(f).ok()?.modified().ok())
                        .map(chrono::DateTime::<Utc>::from)
                });
            SessionVoulue {
                titre: cat.and_then(|s| s.s.titre.clone()),
                activite,
                transcription: Some(fichier.is_some()),
                id,
            }
        })
        .collect();
    (voulues, fiable)
}

/// Synchro VS Code → Zed (voir `zed_synchro`) d'un dossier, ou de tous (`None` : dossiers ayant des
/// onglets Claude dans VS Code ou des sessions vivantes dans ses fenêtres). Les dossiers que la
/// synchro gère déjà sont toujours repris aussi : Zed peut les rouvrir dans la même barre des fils.
/// Écrit dans la base de Zed seulement si aucun processus Zed ne tourne (liste des processus lue).
pub fn synchroniser_zed(
    sources: &Sources,
    vue: Option<&Vue>,
    dossier: Option<&str>,
    simulation: bool,
) -> SynchroZed {
    let base = zed_synchro::base_sous(&sources.zed_donnees);
    let inv = onglets_vscode::inventorier(&sources.stockage_vscode);
    let mut notes = Vec::new();
    // dossiers vus par VS Code (forme normalisée), puis chemin tel que Zed le voit
    let mut a_voir: Vec<String> = Vec::new();
    let ajouter = |a_voir: &mut Vec<String>, d: String| {
        if !a_voir.iter().any(|x| chemins::cle(x) == chemins::cle(&d)) {
            a_voir.push(d);
        }
    };
    let demande = match dossier {
        Some(d) => {
            let n = chemins::normaliser(d);
            if matches!(chemins::hote(&n), Hote::Wsl { .. }) {
                return SynchroZed::refus("projet WSL : non pris en charge dans Zed".into());
            }
            ajouter(&mut a_voir, n.clone());
            Some(n)
        }
        None => {
            for e in &inv.espaces {
                if !onglets_vscode::onglets_de(e).sessions.is_empty() {
                    ajouter(&mut a_voir, e.dossier.clone());
                }
            }
            if let Some(v) = vue {
                for f in restauration_vscode::depuis_vue(v) {
                    for s in f.sessions {
                        ajouter(&mut a_voir, chemins::normaliser(&s.dossier));
                    }
                }
            }
            None
        }
    };
    // verrou pris avant de lire le registre : les dossiers gérés et l'écriture voient le même registre
    let verrou = match zed_synchro::verrouiller(&sources.donnees, ATTENTE_VERROU_SYNCHRO) {
        Ok(v) => v,
        Err(e) => return SynchroZed::refus(e),
    };
    for d in zed_synchro::dossiers_geres(&sources.donnees, &base) {
        ajouter(&mut a_voir, d);
    }
    a_voir.retain(|d| !matches!(chemins::hote(d), Hote::Wsl { .. }));
    let mut cibles: Vec<Cible> = Vec::new();
    for d in &a_voir {
        let Some(z) = zed_synchro::chemin_zed(d) else {
            if demande.as_deref() == Some(d.as_str()) {
                return SynchroZed::refus("dossier introuvable".into());
            }
            // dossier disparu : rien n'est réarchivé d'après lui (absence non prouvée)
            cibles.push(Cible {
                dossier: d.clone(),
                voulues: vec![],
                fiable: false,
            });
            continue;
        };
        if cibles.iter().any(|c| zed_synchro::egal_zed(&c.dossier, &z)) {
            continue;
        }
        let (voulues, fiable) = voulues_du_dossier(sources, vue, &inv, d, &mut notes);
        cibles.push(Cible {
            dossier: z,
            voulues,
            fiable,
        });
    }
    let p = Parametres {
        base: &base,
        donnees: &sources.donnees,
        simulation,
        zed_tourne: &zed_tourne,
        maintenant: Utc::now(),
        attente_verrou: ATTENTE_VERROU_SYNCHRO,
    };
    let rapport = zed_synchro::synchroniser_sous_verrou(&p, &cibles, &verrou);
    drop(verrou);
    // Une session affichée dans Zed mais encore tenue par un `claude` vivant (VS Code, terminal) :
    // la rouvrir dans Zed ferait écrire la même conversation par deux programmes (et Zed rouvre au
    // démarrage le dernier fil actif d'un espace s'il n'est pas archivé). On le dit.
    let ouvertes = cibles
        .iter()
        .flat_map(|c| c.voulues.iter())
        .filter(|v| session_vivante(vue, &v.id))
        .count();
    if ouvertes > 0 && matches!(rapport.issue, IssueSynchro::Ecrite | IssueSynchro::AJour) {
        notes.push(format!(
            "{ouvertes} encore ouverte(s) ailleurs (VS Code, terminal) : fermez-la(les) avant de \
             la(les) reprendre dans Zed"
        ));
    }
    notes.dedup();
    SynchroZed {
        rapport,
        dossiers: cibles.into_iter().map(|c| c.dossier).collect(),
        demande,
        notes,
    }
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
