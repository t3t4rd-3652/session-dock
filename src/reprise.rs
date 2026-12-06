//! Flux « Reprendre ».
//!
//! 1. État relu juste avant d'agir. Session déjà ouverte quelque part → `code <dossier>` pour mettre
//!    sa fenêtre au premier plan, **jamais** de lien (sinon la même session s'ouvrirait dans deux fenêtres).
//! 2. Dossier et transcription vérifiés (dossier introuvable, hôte WSL indisponible, conversation effacée).
//! 3. Fenêtre déjà ouverte sur le dossier (compagnon ou session vivante → hôte → `windowId`) : lien avec
//!    `windowId`, sans `code <dossier>` (le focus n'est pas nécessaire).
//! 4. Sinon `code <dossier>` ; si l'onglet de la session est restauré, c'est fini ; dès que la nouvelle
//!    fenêtre est identifiée (`window<N>` neuf), lien avec `windowId` ; à défaut, lien sans `windowId`
//!    juste après une nouvelle mise au premier plan. Ce lien part dans la fenêtre ACTIVE
//!    de VS Code : il n'est envoyé que si la fenêtre au premier plan est vérifiée comme celle du dossier
//!    (HWND d'un `Code.exe` de la même instance, titre, compagnon), sinon refus sans lien (sinon, si le focus
//!    est resté sur une autre fenêtre, une conversation neuve s'ouvrirait dans celle-ci).
//! 5. Oracle : un `sessions/*.json` porte le `sessionId`, son `cwd` est le dossier, et son parent est
//!    l'hôte de la fenêtre visée. Une conversation neuve n'est jamais annoncée comme reprise.
//!
//! Résultat défini : le fil et son onglet sont repris. Ne reviennent pas : terminaux, processus,
//! tâches de fond, appels d'outils interrompus.

use crate::chemins;
use crate::decouverte::Observation;
use crate::lien::LienSession;
use crate::processus::FenetrePremierPlan;
use std::collections::HashSet;
use std::io;
use std::time::Duration;

/// Défaut du réglage `delai_fenetre_neuve_s` (catalogue). Mesuré sur 24 ouvertures
/// `code <dossier>` avec 14 fenêtres déjà ouvertes : la fenêtre neuve apparaît entre 0,7 et 7,4 s,
/// médiane 2,5 s. 15 s ≈ 2 fois le maximum.
pub const DELAI_FENETRE_NEUVE_DEFAUT_S: u32 = 15;
/// Bornes du réglage : en dessous, le repli focus redevient la règle ; au-dessus, une vraie fenêtre
/// existante focalisée ferait attendre le lien trop longtemps.
pub const DELAI_FENETRE_NEUVE_MIN_S: u32 = 2;
pub const DELAI_FENETRE_NEUVE_MAX_S: u32 = 60;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DelaisReprise {
    /// Attente maximale de la nouvelle fenêtre après `code <dossier>`.
    pub fenetre: Duration,
    /// VS Code tournait déjà et aucune fenêtre neuve n'apparaît dans ce délai : la fenêtre existante a
    /// été focalisée (repli focus, lien sans `windowId`). C'est un **maximum** : la fenêtre neuve est
    /// cherchée tous les `pas`, et le flux continue dès qu'elle est identifiée.
    pub sans_nouvelle_fenetre: Duration,
    /// Laisse à la restauration de l'onglet le temps d'aboutir avant d'envoyer le lien.
    pub grace: Duration,
    /// Vérification après l'envoi du lien.
    pub verification: Duration,
    /// Repli focus : attente maximale de la fenêtre du dossier au premier plan avant le lien sans
    /// `windowId` ; au-delà, refus sans lien.
    pub focus: Duration,
    pub pas: Duration,
}

impl Default for DelaisReprise {
    fn default() -> Self {
        DelaisReprise {
            fenetre: Duration::from_secs(20),
            sans_nouvelle_fenetre: Duration::from_secs(DELAI_FENETRE_NEUVE_DEFAUT_S as u64),
            grace: Duration::from_secs(3),
            verification: Duration::from_secs(30),
            focus: Duration::from_secs(5),
            pas: Duration::from_millis(250),
        }
    }
}

/// Le titre d'une fenêtre VS Code désigne-t-il le dossier ? Titre par défaut
/// « [● ][<fichier> - ]<dossier>[ - <profil>] - Visual Studio Code » : un segment (séparateur « - »)
/// est le nom du dossier, éventuellement suivi d'un suffixe entre crochets (« demo [WSL: Debian] »).
pub fn titre_designe_dossier(titre: &str, dossier: &str) -> bool {
    let n = chemins::normaliser(dossier);
    let Some(nom) = n.rsplit(['\\', '/']).find(|s| !s.is_empty()) else {
        return false;
    };
    let nom = nom.to_lowercase();
    let segments: Vec<String> = titre
        .split(" - ")
        .map(|s| s.trim().to_lowercase())
        .collect();
    if segments.len() < 2
        || !segments
            .last()
            .is_some_and(|d| d.contains("visual studio code"))
    {
        return false;
    }
    segments[..segments.len() - 1].iter().any(|s| {
        let s = s.trim_start_matches('●').trim();
        s == nom
            || s.strip_prefix(nom.as_str())
                .is_some_and(|r| r.starts_with(" ["))
    })
}

/// La fenêtre au premier plan est-elle celle du dossier ? `Ok(description)` ou `Err(cause lisible)`.
/// Conditions : un HWND au premier plan ; son processus est un `Code.exe` ; s'il est connu, c'est le
/// parent de l'hôte visé (même instance) ; le titre désigne le dossier ; si le compagnon de l'hôte visé
/// publie un état, il se dit focalisé (lève l'ambiguïté de deux dossiers homonymes).
pub fn premier_plan_conforme(
    pp: Option<&FenetrePremierPlan>,
    o: &Observation,
    dossier: &str,
    hote: Option<u32>,
) -> Result<String, String> {
    let Some(pp) = pp else {
        return Err("aucune fenêtre au premier plan".into());
    };
    let nom = o.instantane.nom(pp.pid).unwrap_or("?");
    if !nom.eq_ignore_ascii_case("Code.exe") {
        return Err(format!(
            "premier plan : HWND {} du processus {} ({nom}), pas VS Code",
            pp.hwnd, pp.pid
        ));
    }
    if let Some(parent) = hote.and_then(|h| o.instantane.parent(h))
        && parent != pp.pid
    {
        return Err(format!(
            "premier plan : HWND {} d'une autre instance de VS Code (processus {})",
            pp.hwnd, pp.pid
        ));
    }
    if !titre_designe_dossier(&pp.titre, dossier) {
        return Err(format!(
            "premier plan : HWND {}, fenêtre VS Code d'un autre dossier",
            pp.hwnd
        ));
    }
    if let Some(crate::compagnon::EtatCompagnon::Valide(e)) = hote.and_then(|h| o.compagnon.get(&h))
        && !e.focalisee
    {
        return Err(format!(
            "premier plan : HWND {}, mais le compagnon de l'hôte visé ne se dit pas focalisé",
            pp.hwnd
        ));
    }
    Ok(format!("HWND {} (VS Code, processus {})", pp.hwnd, pp.pid))
}

impl DelaisReprise {
    /// Délais d'après le réglage `delai_fenetre_neuve_s` du catalogue, borné entre
    /// `DELAI_FENETRE_NEUVE_MIN_S` et `DELAI_FENETRE_NEUVE_MAX_S` ; l'attente maximale de la fenêtre
    /// (`fenetre`) reste au moins 5 s au-delà.
    pub fn avec_fenetre_neuve(secondes: u32) -> DelaisReprise {
        let s = secondes.clamp(DELAI_FENETRE_NEUVE_MIN_S, DELAI_FENETRE_NEUVE_MAX_S);
        let d = DelaisReprise::default();
        let sans = Duration::from_secs(s as u64);
        DelaisReprise {
            sans_nouvelle_fenetre: sans,
            fenetre: d.fenetre.max(sans + Duration::from_secs(5)),
            ..d
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Branche {
    /// Session vivante : fenêtre mise au premier plan, aucun lien.
    DejaOuverte,
    /// Fenêtre du dossier ouverte et identifiée : lien avec `windowId`.
    FenetreOuverteWindowId,
    /// Fenêtre du dossier ouverte, numéro inconnu : focus puis lien sans `windowId`.
    FenetreOuverteFocus,
    /// `code <dossier>` a restauré l'onglet : aucun lien.
    Restauree,
    /// Nouvelle fenêtre identifiée : lien avec `windowId`.
    NouvelleFenetreWindowId,
    /// Nouvelle fenêtre non identifiée : focus puis lien sans `windowId`.
    NouvelleFenetreFocus,
}

impl Branche {
    pub fn code(&self) -> &'static str {
        match self {
            Branche::DejaOuverte => "deja-ouverte-focus",
            Branche::FenetreOuverteWindowId => "fenetre-ouverte-lien-windowid",
            Branche::FenetreOuverteFocus => "fenetre-ouverte-focus-lien",
            Branche::Restauree => "ouverture-onglet-restaure",
            Branche::NouvelleFenetreWindowId => "ouverture-lien-windowid",
            Branche::NouvelleFenetreFocus => "ouverture-focus-lien",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Issue {
    /// Oracle satisfait : bon identifiant, bon dossier, bonne fenêtre.
    Verifiee,
    /// Déjà ouverte : mise au premier plan seulement.
    DejaOuverte,
    /// La session a repris, mais pas dans la fenêtre ou le dossier attendus.
    AutreFenetre(String),
    /// Le fil attendu n'est pas revenu et une conversation neuve est apparue.
    ConversationNeuve(String),
    Echec(String),
    Refus(String),
}

impl Issue {
    pub fn code(&self) -> &'static str {
        match self {
            Issue::Verifiee => "verifiee",
            Issue::DejaOuverte => "deja-ouverte",
            Issue::AutreFenetre(_) => "autre-fenetre",
            Issue::ConversationNeuve(_) => "conversation-neuve",
            Issue::Echec(_) => "echec",
            Issue::Refus(_) => "refus",
        }
    }
}

#[derive(Debug, Clone)]
pub struct Rapport {
    pub session_id: String,
    pub dossier: String,
    pub branche: Option<Branche>,
    pub issue: Issue,
    pub window_id: Option<u32>,
    pub pid_hote: Option<u32>,
    pub pid_claude: Option<u32>,
    pub duree_ms: u64,
    /// Chronologie (« 1,2 s : lien envoyé (windowId=2) ») : aucun contenu de conversation.
    pub etapes: Vec<String>,
}

impl Rapport {
    pub fn message(&self) -> String {
        let d = self.duree_ms as f64 / 1000.0;
        match &self.issue {
            Issue::Verifiee => format!("reprise vérifiée en {d:.1} s"),
            Issue::DejaOuverte => {
                "déjà ouverte : fenêtre mise au premier plan (aucun lien envoyé)".into()
            }
            Issue::AutreFenetre(m) => format!("reprise hors de la fenêtre visée : {m}"),
            Issue::ConversationNeuve(m) => {
                format!("échec : conversation neuve au lieu du fil attendu ({m})")
            }
            Issue::Echec(m) => format!("échec : {m}"),
            Issue::Refus(m) => format!("refus : {m}"),
        }
    }
}

/// Présence d'un dossier au moment d'agir.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PresenceAction {
    Present,
    Introuvable,
    HoteWslIndisponible,
    DelaiDepasse,
}

/// Ce dont le flux a besoin du monde extérieur (réel ou simulé dans les tests).
pub trait Environnement {
    fn observer(&mut self) -> Observation;
    fn ouvrir_dossier(&mut self, dossier: &str) -> io::Result<()>;
    fn envoyer_lien(&mut self, lien: &LienSession) -> io::Result<()>;
    /// Fenêtre au premier plan (lecture seule).
    fn premier_plan(&mut self) -> Option<FenetrePremierPlan>;
    fn presence(&mut self, dossier: &str) -> PresenceAction;
    fn transcription_presente(&mut self, session_id: &str) -> bool;
    fn attendre(&mut self, d: Duration);
    fn ecoule(&self) -> Duration;
}

fn fmt_t(d: Duration) -> String {
    format!("{:.1} s", d.as_secs_f64())
}

/// Exécute « Reprendre » pour `session_id` dans `dossier` (le `cwd` d'origine de la session).
pub fn reprendre<E: Environnement>(
    env: &mut E,
    session_id: &str,
    dossier: &str,
    delais: DelaisReprise,
) -> Rapport {
    let mut r = Rapport {
        session_id: session_id.to_string(),
        dossier: chemins::normaliser(dossier),
        branche: None,
        issue: Issue::Echec("non commencé".into()),
        window_id: None,
        pid_hote: None,
        pid_claude: None,
        duree_ms: 0,
        etapes: Vec::new(),
    };
    let dossier = r.dossier.clone();
    let k = chemins::cle(&dossier);
    macro_rules! etape {
        ($($a:tt)*) => {{ let t = fmt_t(env.ecoule()); r.etapes.push(format!("{t} : {}", format!($($a)*))); }};
    }
    macro_rules! fin {
        ($issue:expr) => {{
            r.issue = $issue;
            r.duree_ms = env.ecoule().as_millis() as u64;
            return r;
        }};
    }
    if LienSession::nouveau(session_id, None).is_err() {
        fin!(Issue::Refus(
            "identifiant de session invalide (UUID attendu)".into()
        ));
    }
    let id = session_id.to_ascii_lowercase();
    // 1. Relecture juste avant l'action.
    let o0 = env.observer();
    if let Some(s) = o0.session(&id) {
        r.branche = Some(Branche::DejaOuverte);
        r.pid_claude = Some(s.pid);
        r.pid_hote = o0.instantane.parent(s.pid);
        r.window_id = r
            .pid_hote
            .and_then(|h| o0.fenetres_par_hote.get(&h).copied());
        let cwd = chemins::normaliser(&s.cwd);
        etape!(
            "session déjà ouverte (claude {}) : mise au premier plan seulement",
            s.pid
        );
        if let Err(e) = env.ouvrir_dossier(&cwd) {
            fin!(Issue::Echec(format!("VS Code ne se lance pas ({e})")));
        }
        fin!(Issue::DejaOuverte);
    }
    // 2. Dossier et transcription.
    match env.presence(&dossier) {
        PresenceAction::Present => {}
        PresenceAction::Introuvable => fin!(Issue::Refus("dossier introuvable".into())),
        PresenceAction::HoteWslIndisponible => fin!(Issue::Refus("hôte WSL indisponible".into())),
        PresenceAction::DelaiDepasse => {
            fin!(Issue::Refus("dossier injoignable (délai dépassé)".into()))
        }
    }
    if !env.transcription_presente(&id) {
        fin!(Issue::Refus(
            "conversation effacée : seul « Ouvrir » reste possible".into()
        ));
    }
    let initiaux: HashSet<u32> = o0.sessions.vivantes.iter().map(|s| s.pid).collect();
    let mut hote_attendu: Option<u32> = None;
    let mut fenetre_visee: Option<u32> = None;
    let mut lien_envoye = false;
    // 3. Fenêtre déjà ouverte sur ce dossier ?
    match o0.trouver_fenetre(&dossier) {
        Some((h, Some(w))) => {
            r.branche = Some(Branche::FenetreOuverteWindowId);
            hote_attendu = Some(h);
            fenetre_visee = Some(w);
            etape!(
                "fenêtre {w} (hôte {h}) déjà ouverte sur le dossier : lien avec windowId, sans focus"
            );
        }
        Some((h, None)) => {
            r.branche = Some(Branche::FenetreOuverteFocus);
            hote_attendu = Some(h);
            etape!("fenêtre (hôte {h}) ouverte, numéro inconnu : focus puis lien");
            if let Err(e) = env.ouvrir_dossier(&dossier) {
                fin!(Issue::Echec(format!("VS Code ne se lance pas ({e})")));
            }
        }
        None => {
            // 4. Ouvrir le dossier, puis attendre la restauration ou la nouvelle fenêtre.
            // Instance visée déjà lancée : un hôte vivant dans SES journaux (pas les fenêtres d'une autre
            // instance, ex. la vraie pendant un essai isolé).
            let vscode_tournait = o0
                .fenetres_par_hote
                .keys()
                .any(|p| o0.instantane.vivant(*p));
            let logs_avant = o0.session_logs.clone();
            let fen_avant = o0.fenetres_logs.clone();
            etape!("aucune fenêtre sur le dossier : code <dossier>");
            if let Err(e) = env.ouvrir_dossier(&dossier) {
                fin!(Issue::Echec(format!("VS Code ne se lance pas ({e})")));
            }
            let t_ouv = env.ecoule();
            let mut t_identifiee: Option<Duration> = None;
            loop {
                env.attendre(delais.pas);
                let o = env.observer();
                if let Some(s) = o.session(&id) {
                    r.branche = Some(Branche::Restauree);
                    etape!(
                        "onglet restauré par l'ouverture du dossier (claude {})",
                        s.pid
                    );
                    break;
                }
                if t_identifiee.is_none() {
                    let neuve = if o.session_logs != logs_avant {
                        o.fenetres_logs.iter().max().copied()
                    } else {
                        o.fenetres_logs.difference(&fen_avant).max().copied()
                    };
                    let trouvee = o.trouver_fenetre(&dossier);
                    let w = trouvee.and_then(|(_, w)| w).or(neuve);
                    if let Some(w) = w {
                        fenetre_visee = Some(w);
                        hote_attendu = trouvee.map(|(h, _)| h).or_else(|| o.hote_de_fenetre(w));
                        t_identifiee = Some(env.ecoule());
                        etape!("nouvelle fenêtre identifiée : {w}");
                    }
                }
                let e = env.ecoule();
                if let Some(t) = t_identifiee {
                    if e.saturating_sub(t) >= delais.grace {
                        r.branche = Some(Branche::NouvelleFenetreWindowId);
                        break;
                    }
                } else if vscode_tournait && e.saturating_sub(t_ouv) >= delais.sans_nouvelle_fenetre
                {
                    r.branche = Some(Branche::FenetreOuverteFocus);
                    etape!(
                        "aucune fenêtre neuve : fenêtre existante focalisée, lien sans windowId"
                    );
                    break;
                }
                if e.saturating_sub(t_ouv) >= delais.fenetre {
                    r.branche = Some(Branche::NouvelleFenetreFocus);
                    etape!(
                        "fenêtre non identifiée après {} : focus puis lien",
                        fmt_t(delais.fenetre)
                    );
                    if let Err(e) = env.ouvrir_dossier(&dossier) {
                        fin!(Issue::Echec(format!("VS Code ne se lance pas ({e})")));
                    }
                    break;
                }
            }
        }
    }
    r.window_id = fenetre_visee;
    if r.branche != Some(Branche::Restauree) {
        let w = match r.branche {
            Some(Branche::FenetreOuverteWindowId) | Some(Branche::NouvelleFenetreWindowId) => {
                fenetre_visee
            }
            _ => None,
        };
        let lien = match LienSession::nouveau(&id, w) {
            Ok(l) => l,
            Err(e) => fin!(Issue::Refus(e.to_string())),
        };
        if w.is_none() {
            // Repli focus : sans windowId, VS Code route le lien vers sa fenêtre ACTIVE. Si le focus
            // est resté sur une autre fenêtre, une conversation neuve s'ouvrirait dans celle-ci.
            // Le lien ne part que si la fenêtre au premier plan est vérifiée, dans un délai borné.
            let t_focus = env.ecoule();
            loop {
                let o = env.observer();
                let pp = env.premier_plan();
                match premier_plan_conforme(pp.as_ref(), &o, &dossier, hote_attendu) {
                    Ok(d) => {
                        etape!("premier plan vérifié : {d}");
                        break;
                    }
                    Err(cause) if env.ecoule().saturating_sub(t_focus) >= delais.focus => {
                        etape!(
                            "premier plan non vérifié après {} : {cause}",
                            fmt_t(delais.focus)
                        );
                        fin!(Issue::Refus(format!(
                            "la fenêtre du dossier n'est pas passée au premier plan en {} ({cause}) : \
                             lien non envoyé, il serait parti dans une autre fenêtre",
                            fmt_t(delais.focus)
                        )));
                    }
                    Err(_) => env.attendre(delais.pas),
                }
            }
        }
        if let Err(e) = env.envoyer_lien(&lien) {
            fin!(Issue::Echec(format!("lien non envoyé ({e})")));
        }
        lien_envoye = true;
        etape!(
            "lien envoyé ({})",
            match w {
                Some(n) => format!("windowId={n}"),
                None => "sans windowId".into(),
            }
        );
    }
    // 5. Vérification (oracle).
    let t_verif = env.ecoule();
    let mut neuves: Vec<String> = Vec::new();
    let mut vues: HashSet<u32> = initiaux.clone();
    loop {
        let o = env.observer();
        for s in &o.sessions.vivantes {
            if vues.insert(s.pid) && s.session_id.as_deref() != Some(id.as_str()) {
                let sid = s.session_id.clone().unwrap_or_default();
                let connue = !sid.is_empty() && env.transcription_presente(&sid);
                let k2 = chemins::cle(&s.cwd);
                let ou = if k2 == k {
                    "dans ce dossier".to_string()
                } else {
                    "dans un autre dossier".to_string()
                };
                if !connue {
                    neuves.push(format!("claude {} {ou}", s.pid));
                    etape!("conversation neuve apparue : claude {} {ou}", s.pid);
                } else {
                    etape!("autre session restaurée : claude {} {ou}", s.pid);
                }
            }
        }
        if let Some(s) = o.session(&id) {
            r.pid_claude = Some(s.pid);
            let parent = o.instantane.parent(s.pid);
            r.pid_hote = parent;
            if hote_attendu.is_none() {
                hote_attendu = fenetre_visee.and_then(|w| o.hote_de_fenetre(w));
            }
            let cwd_ok = chemins::cle(&s.cwd) == k;
            let parent_ok = match (hote_attendu, parent) {
                (Some(h), Some(p)) => h == p,
                (None, _) => true,
                (Some(_), None) => false,
            };
            if r.window_id.is_none() {
                r.window_id = parent.and_then(|p| o.fenetres_par_hote.get(&p).copied());
            }
            etape!(
                "session {} vue : claude {} (parent {}), cwd {}",
                &id[..8],
                s.pid,
                parent.map(|p| p.to_string()).unwrap_or("?".into()),
                if cwd_ok { "conforme" } else { "différent" }
            );
            if cwd_ok && parent_ok {
                fin!(Issue::Verifiee);
            }
            fin!(Issue::AutreFenetre(if !cwd_ok {
                "cwd différent du dossier".into()
            } else {
                format!("parent {:?} au lieu de l'hôte {:?}", parent, hote_attendu)
            }));
        }
        if env.ecoule().saturating_sub(t_verif) >= delais.verification {
            break;
        }
        env.attendre(delais.pas);
    }
    let _ = lien_envoye;
    if !neuves.is_empty() {
        fin!(Issue::ConversationNeuve(neuves.join(", ")));
    }
    fin!(Issue::Echec(format!(
        "aucune session {} vivante après {}",
        &id[..8],
        fmt_t(delais.verification)
    )))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compagnon::EtatCompagnon;
    use crate::formats_claude::{LectureSessions, SessionVivante, Statut};
    use crate::processus::Instantane;
    use chrono::Utc;
    use std::collections::{BTreeSet, HashMap};
    use std::path::PathBuf;

    const S1: &str = "1104bd32-9575-4723-a257-ace5e130eca1";
    const NEUVE: &str = "9714076d-b115-4cf3-813c-ed4f8f27edfc";

    /// VS Code simulé : fenêtres (n°, hôte, dossier), sessions vivantes (pid, id, cwd, hôte).
    #[derive(Default)]
    struct Simu {
        t: Duration,
        fenetres: Vec<(u32, u32, String)>,
        sessions: Vec<(u32, String, String, u32)>,
        ouvertures: Vec<String>,
        liens: Vec<String>,
        /// comportement : la prochaine ouverture crée une fenêtre ; restauration de l'onglet ; lien hors cible
        restaure: bool,
        lien_dans_fenetre_active: bool,
        presente: bool,
        compagnon: bool,
        /// délai d'apparition de la fenêtre neuve après `code <dossier>` (0 : immédiate)
        apparition: Duration,
        /// fenêtres ouvertes mais pas encore apparues : (instant d'apparition, fenêtre)
        en_attente: Vec<(Duration, (u32, u32, String))>,
        /// dossier de la fenêtre VS Code au premier plan (`None` : une autre application)
        premier_plan: Option<String>,
        /// `code <dossier>` ne donne pas le premier plan (verrou de premier plan de Windows)
        focus_refuse: bool,
    }

    impl Simu {
        fn sess(&self) -> Vec<SessionVivante> {
            self.sessions
                .iter()
                .map(|(pid, id, cwd, _)| SessionVivante {
                    pid: *pid,
                    session_id: Some(id.clone()),
                    cwd: cwd.clone(),
                    statut: Statut::Idle,
                    proc_start: None,
                    entrypoint: Some("claude-vscode".into()),
                    kind: None,
                    version: None,
                    started_at_ms: None,
                    updated_at_ms: None,
                    status_updated_at_ms: None,
                    attend: None,
                })
                .collect()
        }
    }

    impl Environnement for Simu {
        fn observer(&mut self) -> Observation {
            let t = self.t;
            let (pretes, reste): (Vec<_>, Vec<_>) =
                self.en_attente.drain(..).partition(|(due, _)| *due <= t);
            self.en_attente = reste;
            self.fenetres.extend(pretes.into_iter().map(|(_, f)| f));
            // processus principal de VS Code (PID 1), propriétaire des HWND ; hôtes d'extensions enfants
            let mut procs: Vec<(u32, u32, &str, Option<u64>)> = vec![(1, 0, "Code.exe", None)];
            procs.extend(
                self.fenetres
                    .iter()
                    .map(|(_, h, _)| (*h, 1, "Code.exe", None)),
            );
            for (pid, _, _, h) in &self.sessions {
                procs.push((*pid, *h, "claude.exe", None));
            }
            let compagnon = if self.compagnon {
                self.fenetres
                    .iter()
                    .map(|(_, h, d)| {
                        let m = Utc::now();
                        let j = crate::compagnon::tests::etat_json(
                            *h,
                            &crate::compagnon::horodatage(m),
                            "repos",
                            0,
                            0,
                        )
                        .replace("D:\\\\Projets\\\\exemple", &d.replace('\\', "\\\\"));
                        let focalisee = self
                            .premier_plan
                            .as_deref()
                            .is_some_and(|p| chemins::cle(p) == chemins::cle(d));
                        let j = if focalisee {
                            j.replace("\"focalisee\":false", "\"focalisee\":true")
                        } else {
                            j
                        };
                        (*h, crate::compagnon::evaluer(j.as_bytes(), *h, true, m))
                    })
                    .collect()
            } else {
                HashMap::<u32, EtatCompagnon>::new()
            };
            Observation {
                instantane: Instantane::fictif(&procs),
                sessions: LectureSessions {
                    vivantes: self.sess(),
                    ..Default::default()
                },
                compagnon,
                fenetres_par_hote: self.fenetres.iter().map(|(n, h, _)| (*h, *n)).collect(),
                session_logs: (!self.fenetres.is_empty()).then(|| PathBuf::from("logs\\s1")),
                fenetres_logs: self
                    .fenetres
                    .iter()
                    .map(|(n, _, _)| *n)
                    .collect::<BTreeSet<_>>(),
                maintenant: Utc::now(),
            }
        }
        fn ouvrir_dossier(&mut self, dossier: &str) -> io::Result<()> {
            self.ouvertures.push(dossier.into());
            if !self.focus_refuse {
                self.premier_plan = Some(dossier.into());
            }
            let deja = self
                .fenetres
                .iter()
                .chain(self.en_attente.iter().map(|(_, f)| f))
                .any(|(_, _, d)| chemins::cle(d) == chemins::cle(dossier));
            if !deja && !self.apparition.is_zero() {
                let n = self.fenetres.iter().map(|f| f.0).max().unwrap_or(0) + 1;
                self.en_attente
                    .push((self.t + self.apparition, (n, 1000 + n, dossier.into())));
            } else if !deja {
                let n = self.fenetres.iter().map(|f| f.0).max().unwrap_or(0) + 1;
                self.fenetres.push((n, 1000 + n, dossier.into()));
                if self.restaure {
                    self.sessions
                        .push((5000, S1.into(), dossier.to_lowercase(), 1000 + n));
                }
            }
            Ok(())
        }
        fn envoyer_lien(&mut self, lien: &LienSession) -> io::Result<()> {
            self.liens.push(lien.url());
            let cible = match lien.window_id() {
                Some(w) if !self.lien_dans_fenetre_active => {
                    self.fenetres.iter().find(|f| f.0 == w).cloned()
                }
                _ => self.fenetres.last().cloned(),
            };
            if let Some((_, h, d)) = cible {
                if self.lien_dans_fenetre_active
                    && lien.window_id().is_none()
                    && chemins::cle(&d) != chemins::cle("D:\\P\\A")
                {
                    self.sessions.push((6000, NEUVE.into(), d.clone(), h));
                } else if !self.sessions.iter().any(|s| s.1 == lien.session()) {
                    self.sessions
                        .push((6001, lien.session().into(), d.to_lowercase(), h));
                }
            }
            Ok(())
        }
        fn premier_plan(&mut self) -> Option<FenetrePremierPlan> {
            Some(match &self.premier_plan {
                Some(d) => FenetrePremierPlan {
                    hwnd: 4242,
                    pid: 1,
                    titre: format!(
                        "a.txt - {} - Visual Studio Code",
                        d.rsplit('\\').next().unwrap_or("")
                    ),
                },
                None => FenetrePremierPlan {
                    hwnd: 77,
                    pid: 77,
                    titre: "Explorateur".into(),
                },
            })
        }
        fn presence(&mut self, _d: &str) -> PresenceAction {
            if self.presente {
                PresenceAction::Present
            } else {
                PresenceAction::Introuvable
            }
        }
        fn transcription_presente(&mut self, id: &str) -> bool {
            id == S1
        }
        fn attendre(&mut self, d: Duration) {
            self.t += d;
        }
        fn ecoule(&self) -> Duration {
            self.t
        }
    }

    fn simu() -> Simu {
        Simu {
            presente: true,
            ..Default::default()
        }
    }

    #[test]
    fn deja_ouverte_jamais_de_lien() {
        let mut s = simu();
        s.fenetres.push((2, 900, "D:\\P\\A".into()));
        s.sessions.push((4242, S1.into(), "d:\\p\\a".into(), 900));
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(r.issue, Issue::DejaOuverte);
        assert_eq!(r.branche, Some(Branche::DejaOuverte));
        assert!(s.liens.is_empty(), "aucun lien vers une session vivante");
        assert_eq!(
            s.ouvertures,
            vec!["d:\\p\\a".to_string().replace("d:", "D:")]
        );
        assert_eq!(r.window_id, Some(2));
    }

    #[test]
    fn fenetre_ouverte_lien_windowid_sans_focus() {
        let mut s = simu();
        s.compagnon = true;
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.fenetres.push((2, 900, "D:\\P\\A".into()));
        let r = reprendre(&mut s, S1, "d:/p/a", DelaisReprise::default());
        assert_eq!(r.branche, Some(Branche::FenetreOuverteWindowId));
        assert_eq!(r.issue, Issue::Verifiee, "{:?}", r.etapes);
        assert!(
            s.ouvertures.is_empty(),
            "pas de code <dossier> : le focus n'est pas utilisé"
        );
        assert_eq!(
            s.liens,
            vec![format!(
                "vscode://anthropic.claude-code/open?session={S1}&windowId=2"
            )]
        );
        assert_eq!(r.pid_hote, Some(900));
    }

    #[test]
    fn ouverture_puis_lien_windowid() {
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(
            r.branche,
            Some(Branche::NouvelleFenetreWindowId),
            "{:?}",
            r.etapes
        );
        assert_eq!(r.issue, Issue::Verifiee);
        assert_eq!(s.ouvertures, vec!["D:\\P\\A".to_string()]);
        assert_eq!(
            s.liens,
            vec![format!(
                "vscode://anthropic.claude-code/open?session={S1}&windowId=2"
            )]
        );
        // démarrage à froid
        let mut s = simu();
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(r.branche, Some(Branche::NouvelleFenetreWindowId));
        assert_eq!(r.issue, Issue::Verifiee);
        assert!(r.duree_ms <= 30_000);
    }

    #[test]
    fn onglet_restaure_sans_lien() {
        let mut s = simu();
        s.restaure = true;
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(r.branche, Some(Branche::Restauree));
        assert_eq!(r.issue, Issue::Verifiee);
        assert!(s.liens.is_empty());
    }

    #[test]
    fn conversation_neuve_detectee_et_jamais_annoncee_reprise() {
        // le lien sans windowId part dans la fenêtre active (une autre) : conversation neuve
        let mut s = simu();
        s.lien_dans_fenetre_active = true;
        s.fenetres.push((1, 800, "D:\\P\\A".into()));
        s.fenetres.push((2, 900, "D:\\P\\B".into()));
        // fenêtre A ouverte mais non identifiable (ni compagnon ni session) : la simu la retrouve par focus
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert!(
            matches!(r.issue, Issue::ConversationNeuve(_)),
            "{:?} {:?}",
            r.issue,
            r.etapes
        );
        assert_ne!(r.issue, Issue::Verifiee);
    }

    #[test]
    fn refus_motives() {
        let mut s = simu();
        s.presente = false;
        assert_eq!(
            reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default()).issue,
            Issue::Refus("dossier introuvable".into())
        );
        let mut s = simu();
        let r = reprendre(&mut s, NEUVE, "D:\\P\\A", DelaisReprise::default());
        assert!(matches!(r.issue, Issue::Refus(ref m) if m.contains("effacée")));
        let r = reprendre(&mut s, "pas-un-uuid", "D:\\P\\A", DelaisReprise::default());
        assert!(matches!(r.issue, Issue::Refus(_)));
        assert!(s.liens.is_empty() && s.ouvertures.is_empty());
    }

    /// Instant (s) d'une étape de la chronologie qui contient `motif`.
    fn instant(r: &Rapport, motif: &str) -> f64 {
        let e = r
            .etapes
            .iter()
            .find(|e| e.contains(motif))
            .unwrap_or_else(|| panic!("étape « {motif} » absente : {:?}", r.etapes));
        e.split(" s : ").next().unwrap().parse().unwrap()
    }

    #[test]
    fn fenetre_neuve_lente_identifiee_avec_le_delai_par_defaut() {
        // fenêtre neuve apparue en 7,4 s (VS Code déjà lancé, autre fenêtre B)
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_millis(7_400);
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(
            r.branche,
            Some(Branche::NouvelleFenetreWindowId),
            "{:?}",
            r.etapes
        );
        assert_eq!(r.issue, Issue::Verifiee, "{:?}", r.etapes);
        assert_eq!(
            s.liens,
            vec![format!(
                "vscode://anthropic.claude-code/open?session={S1}&windowId=2"
            )]
        );
        // avec l'ancien maximum de 5 s : repli focus subi, lien sans windowId
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_millis(7_400);
        let ancien = DelaisReprise {
            sans_nouvelle_fenetre: Duration::from_secs(5),
            ..DelaisReprise::default()
        };
        let r = reprendre(&mut s, S1, "D:\\P\\A", ancien);
        assert_eq!(r.branche, Some(Branche::FenetreOuverteFocus));
        assert!(!s.liens[0].contains("windowId"), "{:?}", s.liens);
    }

    #[test]
    fn sondage_court_sans_attente_fixe() {
        // fenêtre apparue en 1 s : identifiée au sondage suivant, lien après la grâce (3 s),
        // sans attendre les 15 s du maximum
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_secs(1);
        let r = reprendre(&mut s, S1, "D:\\P\\A", DelaisReprise::default());
        assert_eq!(r.branche, Some(Branche::NouvelleFenetreWindowId));
        assert_eq!(r.issue, Issue::Verifiee);
        assert!(
            instant(&r, "nouvelle fenêtre identifiée") <= 1.25,
            "{:?}",
            r.etapes
        );
        assert!(instant(&r, "lien envoyé") <= 4.5, "{:?}", r.etapes);
        assert!(r.duree_ms < 5_000, "{} ms", r.duree_ms);
    }

    #[test]
    fn delai_depasse_le_repli_focus_reste() {
        // aucune fenêtre neuve dans le délai réglé : la fenêtre existante a été focalisée
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_secs(40);
        let r = reprendre(
            &mut s,
            S1,
            "D:\\P\\A",
            DelaisReprise::avec_fenetre_neuve(10),
        );
        assert_eq!(r.branche, Some(Branche::FenetreOuverteFocus));
        assert!(!s.liens[0].contains("windowId"), "{:?}", s.liens);
        let t = instant(&r, "aucune fenêtre neuve");
        assert!((10.0..=10.5).contains(&t), "{t} s : {:?}", r.etapes);
    }

    #[test]
    fn focus_reste_ailleurs_aucun_lien() {
        // `code <dossier>` ne donne pas le premier plan, la fenêtre B le garde
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_secs(40);
        s.focus_refuse = true;
        s.premier_plan = Some("D:\\P\\B".into());
        let r = reprendre(
            &mut s,
            S1,
            "D:\\P\\A",
            DelaisReprise::avec_fenetre_neuve(10),
        );
        assert_eq!(r.branche, Some(Branche::FenetreOuverteFocus));
        assert!(
            matches!(r.issue, Issue::Refus(ref m) if m.contains("premier plan") && m.contains("lien non envoyé")),
            "{:?} {:?}",
            r.issue,
            r.etapes
        );
        assert!(s.liens.is_empty(), "aucun lien envoyé : {:?}", s.liens);
        assert!(
            s.sessions.is_empty(),
            "aucune conversation ouverte nulle part"
        );
        let t = instant(&r, "premier plan non vérifié");
        assert!((15.0..=15.5).contains(&t), "{t} s : {:?}", r.etapes);
        // premier plan hors de VS Code : même refus, cause lisible
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_secs(40);
        s.focus_refuse = true;
        let r = reprendre(
            &mut s,
            S1,
            "D:\\P\\A",
            DelaisReprise::avec_fenetre_neuve(10),
        );
        assert!(
            matches!(r.issue, Issue::Refus(ref m) if m.contains("pas VS Code")),
            "{:?}",
            r.issue
        );
        assert!(s.liens.is_empty());
    }

    #[test]
    fn focus_obtenu_lien_apres_verification() {
        let mut s = simu();
        s.fenetres.push((1, 800, "D:\\P\\B".into()));
        s.apparition = Duration::from_secs(40);
        s.premier_plan = Some("D:\\P\\B".into());
        let r = reprendre(
            &mut s,
            S1,
            "D:\\P\\A",
            DelaisReprise::avec_fenetre_neuve(10),
        );
        assert!(
            instant(&r, "premier plan vérifié") <= instant(&r, "lien envoyé"),
            "{:?}",
            r.etapes
        );
        assert_eq!(s.liens.len(), 1);
    }

    #[test]
    fn premier_plan_homonyme_refuse_par_le_compagnon() {
        // deux dossiers « A » : le titre ne les distingue pas, le compagnon de l'hôte visé tranche
        let mut s = simu();
        s.compagnon = true;
        s.fenetres.push((1, 800, "D:\\P\\A".into()));
        s.fenetres.push((2, 900, "D:\\X\\A".into()));
        s.premier_plan = Some("D:\\X\\A".into());
        let o = s.observer();
        let pp = s.premier_plan();
        let e = premier_plan_conforme(pp.as_ref(), &o, "D:\\P\\A", Some(800));
        assert!(matches!(e, Err(ref c) if c.contains("compagnon")), "{e:?}");
        s.premier_plan = Some("D:\\P\\A".into());
        let o = s.observer();
        let pp = s.premier_plan();
        assert!(premier_plan_conforme(pp.as_ref(), &o, "D:\\P\\A", Some(800)).is_ok());
        // hôte d'une autre instance (parent différent du propriétaire du HWND)
        let pp2 = FenetrePremierPlan {
            hwnd: 5,
            pid: 900,
            titre: "A - Visual Studio Code".into(),
        };
        let e = premier_plan_conforme(Some(&pp2), &o, "D:\\P\\A", Some(800));
        assert!(
            matches!(e, Err(ref c) if c.contains("autre instance")),
            "{e:?}"
        );
        assert!(premier_plan_conforme(None, &o, "D:\\P\\A", Some(800)).is_err());
    }

    #[test]
    fn titre_du_dossier() {
        let d = "D:\\tmp\\essai\\T2";
        assert!(titre_designe_dossier("T2 - Visual Studio Code", d));
        assert!(titre_designe_dossier("a.txt - T2 - Visual Studio Code", d));
        assert!(titre_designe_dossier(
            "● a.txt - T2 - Visual Studio Code",
            d
        ));
        assert!(titre_designe_dossier("● T2 - Visual Studio Code", d));
        assert!(titre_designe_dossier(
            "a.txt - demo [WSL: Debian] - Visual Studio Code",
            "\\\\wsl.localhost\\Debian\\home\\dev\\demo"
        ));
        assert!(!titre_designe_dossier(
            "Claude Code - T1 - Visual Studio Code",
            d
        ));
        assert!(!titre_designe_dossier("T22 - Visual Studio Code", d));
        assert!(!titre_designe_dossier("T2 - Bloc-notes", d));
        assert!(!titre_designe_dossier("T2", d));
        assert!(!titre_designe_dossier("Visual Studio Code", d));
    }

    #[test]
    fn delai_reglable_et_borne() {
        assert_eq!(
            DelaisReprise::avec_fenetre_neuve(DELAI_FENETRE_NEUVE_DEFAUT_S),
            DelaisReprise::default()
        );
        let d = DelaisReprise::avec_fenetre_neuve(0);
        assert_eq!(d.sans_nouvelle_fenetre, Duration::from_secs(2));
        assert_eq!(d.fenetre, Duration::from_secs(20));
        let d = DelaisReprise::avec_fenetre_neuve(30);
        assert_eq!(d.sans_nouvelle_fenetre, Duration::from_secs(30));
        assert_eq!(d.fenetre, Duration::from_secs(35));
        let d = DelaisReprise::avec_fenetre_neuve(600);
        assert_eq!(d.sans_nouvelle_fenetre, Duration::from_secs(60));
        assert_eq!(d.fenetre, Duration::from_secs(65));
        assert_eq!(d.verification, Duration::from_secs(30));
    }
}
