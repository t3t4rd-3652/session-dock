//! Découverte : observation de l'état vivant (processus, sessions, compagnon, journaux VS Code), mise à
//! jour du catalogue depuis les transcriptions, et vue affichée.

use crate::atomique::Discretion;
use crate::catalogue::{Catalogue, EtatSession, Projet, Reglages, SessionCatalogue, Transcription};
use crate::chemins::{self, Hote};
use crate::compagnon::{self, EtatCompagnon, SessionDemande, Verdict};
use crate::config::Sources;
use crate::fermeture::{self, Refus, SessionFenetre};
use crate::formats_claude::{
    self, EtatFormat, LectureSessions, LectureTranscription, SessionVivante,
};
use crate::processus::Instantane;
use crate::vscode::{self, CacheJournaux};
use chrono::{DateTime, SecondsFormat, Utc};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::path::{Path, PathBuf};

/// État vivant observé à un instant.
#[derive(Debug)]
pub struct Observation {
    pub instantane: Instantane,
    pub sessions: LectureSessions,
    pub compagnon: HashMap<u32, EtatCompagnon>,
    /// hôte d'extensions -> numéro de fenêtre (`windowId`).
    pub fenetres_par_hote: HashMap<u32, u32>,
    pub session_logs: Option<PathBuf>,
    pub fenetres_logs: BTreeSet<u32>,
    pub maintenant: DateTime<Utc>,
}

pub fn observer(s: &Sources, cache: &mut CacheJournaux) -> Observation {
    observer_avec(
        Instantane::prendre(),
        &s.racine_claude,
        &s.dossier_compagnon,
        s.logs_vscode.as_deref(),
        cache,
        Utc::now(),
    )
}

pub fn observer_avec(
    instantane: Instantane,
    racine_claude: &Path,
    dossier_compagnon: &Path,
    logs: Option<&Path>,
    cache: &mut CacheJournaux,
    maintenant: DateTime<Utc>,
) -> Observation {
    let sessions = formats_claude::lire_sessions(
        &racine_claude.join("sessions"),
        &instantane,
        Discretion::CLAUDE,
    );
    let compagnon = compagnon::lire_etats(dossier_compagnon, &instantane, maintenant);
    let session_logs = logs.and_then(vscode::session_logs_courante);
    let (fenetres_par_hote, fenetres_logs): (HashMap<u32, u32>, BTreeSet<u32>) = match &session_logs
    {
        Some(s) => (
            cache
                .hotes_journaux(s)
                .into_iter()
                .filter(|(p, (_, demarre))| hote_journal_credible(&instantane, *p, *demarre))
                .map(|(p, (n, _))| (p, n))
                .collect(),
            vscode::fenetres_existantes(s),
        ),
        None => (HashMap::new(), BTreeSet::new()),
    };
    Observation {
        instantane,
        sessions,
        compagnon,
        fenetres_par_hote,
        session_logs,
        fenetres_logs,
        maintenant,
    }
}

/// Un hôte tiré des journaux de VS Code n'est cru que si son PID est vivant, porté par un `Code.exe`, et
/// que ce processus n'est pas né plus d'1 s après la ligne « Extension host with pid P started ». Sinon
/// le PID a été repris : les journaux gardent les hôtes des fenêtres fermées jusqu'au redémarrage de VS
/// Code, et Windows peut redonner leur PID à un autre processus. Même règle que pour les états du compagnon (`processus::ne_apres`). Heure de la
/// ligne ou de naissance inconnue : le nom suffit.
pub fn hote_journal_credible(inst: &Instantane, pid: u32, demarre_ms: Option<i64>) -> bool {
    if !inst.vivant(pid) || !est_code(inst.nom(pid)) {
        return false;
    }
    match (demarre_ms, inst.debut(pid)) {
        (Some(ms), Some(naissance)) => !crate::processus::ne_apres(naissance, ms),
        _ => true,
    }
}

fn est_code(nom: Option<&str>) -> bool {
    nom.is_some_and(|n| n.eq_ignore_ascii_case("code.exe") || n.eq_ignore_ascii_case("code"))
}

fn est_claude(nom: &str) -> bool {
    nom.eq_ignore_ascii_case("claude.exe") || nom.eq_ignore_ascii_case("claude")
}

/// Fenêtre VS Code observée, avec la décision de fermeture.
#[derive(Debug, Clone)]
pub struct Fenetre {
    pub pid_hote: u32,
    pub window_id: Option<u32>,
    pub dossiers: Vec<String>,
    /// `compagnon` (publiés), `sessions` (déduits des `cwd` des sessions Claude) ou `inconnu`.
    pub source_dossiers: &'static str,
    pub compagnon: EtatCompagnon,
    pub sessions: Vec<SessionFenetre>,
    pub claude_sans_fichier: Vec<u32>,
    pub decision: Result<Vec<SessionDemande>, Vec<Refus>>,
}

impl Fenetre {
    pub fn verdict(&self) -> Verdict {
        self.compagnon.verdict()
    }
    pub fn peut_fermer(&self) -> bool {
        self.decision.is_ok()
    }
}

impl Observation {
    /// Hôtes d'extensions vivants connus : journaux, compagnon, parents `Code.exe` des sessions.
    pub fn hotes(&self) -> BTreeSet<u32> {
        let mut h: BTreeSet<u32> = self
            .fenetres_par_hote
            .keys()
            .copied()
            .filter(|p| self.instantane.vivant(*p))
            .collect();
        h.extend(self.compagnon.keys().copied());
        for s in &self.sessions.vivantes {
            if let Some(p) = self.instantane.parent(s.pid)
                && est_code(self.instantane.nom(p))
                && (s.entrypoint.as_deref() == Some("claude-vscode")
                    || self.fenetres_par_hote.contains_key(&p))
            {
                h.insert(p);
            }
        }
        h
    }

    pub fn hote_de_fenetre(&self, n: u32) -> Option<u32> {
        self.fenetres_par_hote
            .iter()
            .filter(|(p, w)| **w == n && self.instantane.vivant(**p))
            .map(|(p, _)| *p)
            .max()
    }

    pub fn session(&self, id: &str) -> Option<&SessionVivante> {
        self.sessions.par_session(id)
    }

    /// Fenêtre ouverte sur `dossier` : (hôte, windowId). D'après le compagnon, sinon d'après le `cwd` d'une
    /// session Claude vivante de la fenêtre.
    pub fn trouver_fenetre(&self, dossier: &str) -> Option<(u32, Option<u32>)> {
        let k = chemins::cle(dossier);
        let mut hotes: Vec<_> = self.compagnon.iter().collect();
        hotes.sort_by_key(|(p, _)| **p);
        for (p, e) in hotes {
            if e.dossiers().iter().any(|d| chemins::cle(d) == k) {
                return Some((*p, self.fenetres_par_hote.get(p).copied()));
            }
        }
        let tous = self.hotes();
        for s in &self.sessions.vivantes {
            if chemins::cle(&s.cwd) != k {
                continue;
            }
            if let Some(p) = self.instantane.parent(s.pid)
                && tous.contains(&p)
            {
                return Some((p, self.fenetres_par_hote.get(&p).copied()));
            }
        }
        None
    }

    /// Fenêtres observées et décision de fermeture de chacune. `en_cours` : hôtes avec une action en cours.
    pub fn fenetres(&self, racine_claude: &Path, en_cours: &HashSet<u32>) -> Vec<Fenetre> {
        let mut v = Vec::new();
        for h in self.hotes() {
            let compagnon = self
                .compagnon
                .get(&h)
                .cloned()
                .unwrap_or(EtatCompagnon::Inconnu(compagnon::RaisonInconnu::Absent));
            let vivantes: Vec<&SessionVivante> = self
                .sessions
                .vivantes
                .iter()
                .filter(|s| self.instantane.parent(s.pid) == Some(h))
                .collect();
            let connus: HashSet<u32> = vivantes.iter().map(|s| s.pid).collect();
            let mut claude_sans_fichier: Vec<u32> = self
                .instantane
                .tous()
                .filter(|p| p.ppid == h && est_claude(&p.nom) && !connus.contains(&p.pid))
                .map(|p| p.pid)
                .collect();
            claude_sans_fichier.sort();
            let sessions: Vec<SessionFenetre> = vivantes
                .iter()
                .map(|s| SessionFenetre {
                    pid: s.pid,
                    session_id: s.session_id.clone(),
                    statut: s.statut.clone(),
                    battement: s
                        .session_id
                        .as_deref()
                        .map(|id| formats_claude::lire_battement(racine_claude, id))
                        .unwrap_or(formats_claude::LectureBattement::Absent),
                })
                .collect();
            let (dossiers, source_dossiers) = match &compagnon {
                EtatCompagnon::Valide(e) => (e.dossiers.clone(), "compagnon"),
                EtatCompagnon::Inconnu(_) => {
                    let mut d: Vec<String> = Vec::new();
                    for s in &vivantes {
                        let n = chemins::normaliser(&s.cwd);
                        if !d.iter().any(|x| chemins::cle(x) == chemins::cle(&n)) {
                            d.push(n);
                        }
                    }
                    let src = if d.is_empty() { "inconnu" } else { "sessions" };
                    (d, src)
                }
            };
            let decision = fermeture::decider(
                &compagnon,
                &sessions,
                &claude_sans_fichier,
                en_cours.contains(&h),
            );
            v.push(Fenetre {
                pid_hote: h,
                window_id: self.fenetres_par_hote.get(&h).copied(),
                dossiers,
                source_dossiers,
                compagnon,
                sessions,
                claude_sans_fichier,
                decision,
            });
        }
        v.sort_by_key(|f| (f.window_id.unwrap_or(u32::MAX), f.pid_hote));
        v
    }
}

pub fn iso_ms(ms: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(ms).map(|d| d.to_rfc3339_opts(SecondsFormat::Secs, true))
}

/// Bilan d'une mise à jour du catalogue.
#[derive(Debug, Default, Clone, PartialEq, Eq)]
pub struct Bilan {
    pub transcriptions: usize,
    pub lues: usize,
    pub reutilisees: usize,
    pub instables: usize,
    pub sans_dossier: usize,
    pub non_reconnues: usize,
    pub effacees: usize,
}

fn trouver_ou_creer<'a>(cat: &'a mut Catalogue, cwd: &str) -> &'a mut Projet {
    let cle = chemins::cle(cwd);
    if let Some(i) = cat.projets.iter().position(|p| p.cle == cle) {
        return &mut cat.projets[i];
    }
    let dossier = chemins::normaliser(cwd);
    cat.projets.push(Projet {
        cle,
        nom: chemins::nom_court(&dossier),
        hote: chemins::hote(&dossier).libelle(),
        dossier,
        ..Default::default()
    });
    cat.projets.last_mut().expect("projet ajouté")
}

/// Retire la session `id` de tout projet autre que `cle` (son dossier a changé) et la rend.
fn extraire(cat: &mut Catalogue, id: &str, cle: &str) -> Option<SessionCatalogue> {
    for p in cat.projets.iter_mut().filter(|p| p.cle != cle) {
        if let Some(i) = p.sessions.iter().position(|s| s.session_id == id) {
            return Some(p.sessions.remove(i));
        }
    }
    None
}

/// Met à jour le catalogue depuis les transcriptions et l'observation.
pub fn mettre_a_jour(
    cat: &mut Catalogue,
    racine_claude: &Path,
    obs: &Observation,
    progres: &mut dyn FnMut(usize, usize),
) -> Bilan {
    let mut b = Bilan::default();
    let fichiers = formats_claude::lister_transcriptions(racine_claude);
    b.transcriptions = fichiers.len();
    let retention = cat.reglages.retention_jours as i64;
    let mut vus: HashSet<String> = HashSet::new();
    let mut reprises: HashMap<String, Option<String>> = HashMap::new();
    for (i, f) in fichiers.iter().enumerate() {
        if i % 50 == 0 {
            progres(i, fichiers.len());
        }
        vus.insert(f.session_id.clone());
        let chemin = f.chemin.to_string_lossy().into_owned();
        let ancien = cat.session(&f.session_id).map(|(_, s)| s.clone());
        let a_jour = ancien.as_ref().is_some_and(|s| {
            s.transcription.chemin.as_deref() == Some(chemin.as_str())
                && s.transcription.taille == f.taille
                && s.transcription.modifiee_ms == f.modifie_ms
                && s.transcription.presente
        });
        if a_jour {
            b.reutilisees += 1;
            continue;
        }
        let precedent = ancien
            .as_ref()
            .filter(|s| {
                s.transcription.chemin.as_deref() == Some(chemin.as_str())
                    && f.taille >= s.transcription.taille
            })
            .map(|s| &s.lecture);
        let r = match formats_claude::lire_transcription(&f.chemin, precedent) {
            LectureTranscription::Lue(r) => r,
            LectureTranscription::Instable => {
                b.instables += 1;
                continue;
            }
            LectureTranscription::Absente | LectureTranscription::Erreur(_) => continue,
        };
        b.lues += 1;
        let cwd = r
            .cwd
            .clone()
            .or_else(|| ancien.as_ref().and_then(|s| s.cwd.clone()))
            .or_else(|| obs.session(&f.session_id).map(|s| s.cwd.clone()));
        let Some(cwd) = cwd else {
            b.sans_dossier += 1;
            continue;
        };
        let format = match r.format() {
            EtatFormat::NonReconnu(m) => {
                b.non_reconnues += 1;
                Some(m.to_string())
            }
            _ => None,
        };
        let cle = chemins::cle(&cwd);
        let deplacee = extraire(cat, &f.session_id, &cle);
        let p = trouver_ou_creer(cat, &cwd);
        let reprise = reprises
            .entry(p.cle.clone())
            .or_insert_with(|| {
                f.chemin
                    .parent()
                    .and_then(formats_claude::dernier_point_de_reprise)
            })
            .clone();
        if reprise.is_some() {
            p.point_de_reprise = reprise;
        }
        let idx = match p.sessions.iter().position(|s| s.session_id == f.session_id) {
            Some(i) => i,
            None => {
                p.sessions
                    .push(deplacee.unwrap_or_else(|| SessionCatalogue {
                        session_id: f.session_id.clone(),
                        ..Default::default()
                    }));
                p.sessions.len() - 1
            }
        };
        let s = &mut p.sessions[idx];
        s.titre = r.titre();
        s.origine = r.entrypoint.clone();
        s.creee = r.debut.clone();
        s.derniere_activite = iso_ms(f.modifie_ms);
        s.premier_message = r.premier_message.clone();
        s.dernier_message = r.dernier_prompt.clone();
        s.cwd = Some(cwd.clone());
        s.format_non_reconnu = format;
        s.transcription = Transcription {
            chemin: Some(chemin),
            presente: true,
            taille: f.taille,
            modifiee_ms: f.modifie_ms,
            efface_le: date_effacement(f.modifie_ms, retention),
        };
        s.lecture = r;
    }
    progres(fichiers.len(), fichiers.len());
    // Sessions vivantes sans transcription encore (conversation neuve) : fiche créée sous leur dossier.
    for v in &obs.sessions.vivantes {
        let Some(id) = &v.session_id else { continue };
        if cat.session(id).is_none() {
            let p = trouver_ou_creer(cat, &v.cwd);
            p.sessions.push(SessionCatalogue {
                session_id: id.clone(),
                origine: v.entrypoint.clone(),
                cwd: Some(v.cwd.clone()),
                derniere_activite: v.updated_at_ms.and_then(iso_ms),
                ..Default::default()
            });
        }
    }
    // États recalculés à chaque lecture (§8) : ouverte / fermée / effacée.
    let maintenant = iso_ms(obs.maintenant.timestamp_millis());
    for p in cat.projets.iter_mut() {
        for s in p.sessions.iter_mut() {
            match obs.session(&s.session_id) {
                Some(v) => {
                    s.etat = EtatSession::Ouverte;
                    s.pid = Some(v.pid);
                    s.statut = Some(v.statut.libelle());
                    s.fermee_par_session_dock = false;
                    if let formats_claude::LectureBattement::Lu(bt) =
                        formats_claude::lire_battement(racine_claude, &s.session_id)
                        && bt.phase_plan.is_some()
                    {
                        s.phase_plan = bt.phase_plan;
                    }
                }
                None => {
                    if s.etat == EtatSession::Ouverte {
                        s.fermee_le = maintenant.clone();
                    }
                    s.pid = None;
                    s.statut = None;
                    if !vus.contains(&s.session_id) && s.transcription.chemin.is_some() {
                        s.transcription.presente = false;
                    }
                    s.etat = if s.transcription.presente {
                        EtatSession::Fermee
                    } else {
                        EtatSession::Effacee
                    };
                    if s.etat == EtatSession::Effacee {
                        b.effacees += 1;
                    }
                }
            }
        }
        p.sessions
            .sort_by(|a, b| b.derniere_activite.cmp(&a.derniere_activite));
        p.derniere_activite = p
            .sessions
            .iter()
            .filter_map(|s| s.derniere_activite.clone())
            .max();
    }
    cat.projets.retain(|p| !p.sessions.is_empty() || p.epingle);
    cat.projets.sort_by(|a, b| {
        b.epingle
            .cmp(&a.epingle)
            .then_with(|| b.derniere_activite.cmp(&a.derniere_activite))
    });
    b
}

/// Date d'effacement prévue par la rétention de Claude (AAAA-MM-JJ, UTC).
pub fn date_effacement(modifiee_ms: i64, retention_jours: i64) -> Option<String> {
    DateTime::<Utc>::from_timestamp_millis(modifiee_ms + retention_jours * 86_400_000)
        .map(|d| d.format("%Y-%m-%d").to_string())
}

/// Jours restants avant l'effacement (négatif : dépassé).
pub fn jours_restants(modifiee_ms: i64, retention_jours: i64, maintenant: DateTime<Utc>) -> i64 {
    let fin = modifiee_ms + retention_jours * 86_400_000;
    (fin - maintenant.timestamp_millis()).div_euclid(86_400_000)
}

/// Présence d'un dossier.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Presence {
    Present,
    Introuvable,
    /// UNC (WSL ou réseau) ou lecteur amovible / réseau : vérifié seulement au moment d'agir, pour ne pas
    /// démarrer WSL ni bloquer sur un lecteur déconnecté.
    NonVerifie,
}

/// Lecteur local fixe ?
#[cfg(windows)]
fn lecteur_fixe(lettre: char) -> bool {
    use windows_sys::Win32::Storage::FileSystem::GetDriveTypeW;
    let racine: Vec<u16> = format!("{lettre}:\\").encode_utf16().chain([0]).collect();
    // SAFETY : chaîne terminée par 0.
    let t = unsafe { GetDriveTypeW(racine.as_ptr()) };
    t == 3 // DRIVE_FIXED
}

#[cfg(not(windows))]
fn lecteur_fixe(_lettre: char) -> bool {
    false
}

pub fn presence_locale(dossier: &str, fixes: &mut HashMap<char, bool>) -> Presence {
    if chemins::hote(dossier) != Hote::Windows {
        return Presence::NonVerifie;
    }
    let n = chemins::normaliser(dossier);
    let Some(l) = n
        .chars()
        .next()
        .filter(|c| c.is_ascii_alphabetic() && n[1..].starts_with(":\\"))
    else {
        return Presence::NonVerifie;
    };
    let l = l.to_ascii_uppercase();
    if !*fixes.entry(l).or_insert_with(|| lecteur_fixe(l)) {
        return Presence::NonVerifie;
    }
    if Path::new(&n).is_dir() {
        Presence::Present
    } else {
        Presence::Introuvable
    }
}

/// Session masquée par défaut : dossier temporaire, `claude -p` (origine `sdk-*`), sous-agent.
pub fn masquee_par_defaut(s: &SessionCatalogue) -> bool {
    s.cwd.as_deref().is_some_and(chemins::est_temporaire)
        || s.origine.as_deref().is_some_and(|o| o.starts_with("sdk"))
        || s.lecture.sidechain
}

#[derive(Debug, Clone)]
pub struct SessionVue {
    pub s: SessionCatalogue,
    pub fenetre: Option<usize>,
    pub jours_restants: Option<i64>,
    pub alerte: bool,
    pub masquee_par_defaut: bool,
}

#[derive(Debug, Clone)]
pub struct ProjetVue {
    pub p: Projet,
    pub presence: Presence,
    pub fenetre: Option<usize>,
    pub masque_par_defaut: bool,
    pub sessions: Vec<SessionVue>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Compteurs {
    pub ouvertes: usize,
    pub fermees: usize,
    pub effacees: usize,
    pub effacees_bientot: usize,
    pub fenetres: usize,
    pub repos: usize,
    pub occupees: usize,
    pub inconnues: usize,
}

#[derive(Debug, Clone)]
pub struct Vue {
    pub projets: Vec<ProjetVue>,
    pub fenetres: Vec<Fenetre>,
    pub compteurs: Compteurs,
    pub reglages: Reglages,
    pub maj: DateTime<Utc>,
    pub avertissements: Vec<String>,
}

pub fn construire_vue(
    cat: &Catalogue,
    obs: &Observation,
    fenetres: Vec<Fenetre>,
    avertissements: Vec<String>,
) -> Vue {
    let mut c = Compteurs {
        fenetres: fenetres.len(),
        ..Default::default()
    };
    for f in &fenetres {
        match f.verdict() {
            Verdict::Repos => c.repos += 1,
            Verdict::Occupe => c.occupees += 1,
            Verdict::Inconnu => c.inconnues += 1,
        }
    }
    let fen_hote: HashMap<u32, usize> = fenetres
        .iter()
        .enumerate()
        .map(|(i, f)| (f.pid_hote, i))
        .collect();
    let mut fixes = HashMap::new();
    let ret = cat.reglages.retention_jours as i64;
    let projets = cat
        .projets
        .iter()
        .map(|p| {
            let fenetre = fenetres
                .iter()
                .position(|f| f.dossiers.iter().any(|d| chemins::cle(d) == p.cle));
            let sessions: Vec<SessionVue> = p
                .sessions
                .iter()
                .map(|s| {
                    let fen = s
                        .pid
                        .and_then(|pid| obs.instantane.parent(pid))
                        .and_then(|h| fen_hote.get(&h).copied())
                        .or(if s.etat == EtatSession::Ouverte {
                            fenetre
                        } else {
                            None
                        });
                    let jr = (s.transcription.presente && s.transcription.modifiee_ms > 0)
                        .then(|| jours_restants(s.transcription.modifiee_ms, ret, obs.maintenant));
                    let alerte = jr.is_some_and(|j| j <= cat.reglages.alerte_jours as i64);
                    match s.etat {
                        EtatSession::Ouverte => c.ouvertes += 1,
                        EtatSession::Fermee => c.fermees += 1,
                        EtatSession::Effacee => c.effacees += 1,
                    }
                    if alerte {
                        c.effacees_bientot += 1;
                    }
                    SessionVue {
                        s: s.clone(),
                        fenetre: fen,
                        jours_restants: jr,
                        alerte,
                        masquee_par_defaut: masquee_par_defaut(s),
                    }
                })
                .collect();
            ProjetVue {
                presence: presence_locale(&p.dossier, &mut fixes),
                fenetre,
                masque_par_defaut: chemins::est_temporaire(&p.dossier)
                    || (!sessions.is_empty() && sessions.iter().all(|s| s.masquee_par_defaut)),
                p: p.clone(),
                sessions,
            }
        })
        .collect();
    Vue {
        projets,
        fenetres,
        compteurs: c,
        reglages: cat.reglages.clone(),
        maj: obs.maintenant,
        avertissements,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    const S1: &str = "1104bd32-9575-4723-a257-ace5e130eca1";
    const S2: &str = "261d6d6c-3aa0-498a-9f49-92213cef0984";

    fn jsonl(id: &str, cwd: &str, titre: &str, origine: &str) -> String {
        let c = cwd.replace('\\', "\\\\");
        format!(
            "{{\"parentUuid\":null,\"isSidechain\":false,\"cwd\":\"{c}\",\"sessionId\":\"{id}\",\"entrypoint\":\"{origine}\",\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"Message repère {titre}\"}},\"uuid\":\"a\",\"timestamp\":\"2026-11-28T20:23:00.000Z\"}}\n{{\"type\":\"ai-title\",\"aiTitle\":\"{titre}\",\"sessionId\":\"{id}\"}}\n{{\"type\":\"last-prompt\",\"lastPrompt\":\"Dernier {titre}\",\"leafUuid\":\"a\",\"sessionId\":\"{id}\"}}\n"
        )
    }

    fn racine() -> tempfile::TempDir {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("projects").join("D--Projets-A");
        fs::create_dir_all(&p).unwrap();
        fs::write(
            p.join(format!("{S1}.jsonl")),
            jsonl(S1, "d:\\Projets\\A", "Titre un", "claude-vscode"),
        )
        .unwrap();
        let q = t
            .path()
            .join("projects")
            .join("C--Users-x-AppData-Local-Temp-e");
        fs::create_dir_all(&q).unwrap();
        fs::write(
            q.join(format!("{S2}.jsonl")),
            jsonl(
                S2,
                "C:\\Users\\x\\AppData\\Local\\Temp\\e",
                "Essai",
                "sdk-cli",
            ),
        )
        .unwrap();
        fs::create_dir_all(t.path().join("sessions")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        t
    }

    fn obs(t: &Path, inst: Instantane) -> Observation {
        observer_avec(
            inst,
            t,
            &t.join("compagnon"),
            None,
            &mut CacheJournaux::default(),
            Utc::now(),
        )
    }

    #[test]
    fn catalogue_depuis_les_transcriptions() {
        let t = racine();
        let mut cat = Catalogue::default();
        let o = obs(t.path(), Instantane::fictif(&[]));
        let b = mettre_a_jour(&mut cat, t.path(), &o, &mut |_, _| {});
        assert_eq!(b.transcriptions, 2);
        assert_eq!(b.lues, 2);
        assert_eq!(cat.projets.len(), 2);
        let (p, s) = cat.session(S1).unwrap();
        assert_eq!(p.dossier, "D:\\Projets\\A");
        assert_eq!(p.cle, "d:\\projets\\a");
        assert_eq!(s.titre.as_deref(), Some("Titre un"));
        assert_eq!(s.dernier_message.as_deref(), Some("Dernier Titre un"));
        assert_eq!(s.etat, EtatSession::Fermee);
        assert!(s.transcription.efface_le.is_some());
        // 2e passage : rien relu
        let b2 = mettre_a_jour(&mut cat, t.path(), &o, &mut |_, _| {});
        assert_eq!(b2.reutilisees, 2);
        assert_eq!(b2.lues, 0);
        // session vivante : ouverte, avec statut
        let sj = format!(
            r#"{{"pid":4242,"sessionId":"{S1}","cwd":"d:\\Projets\\A","procStart":"777","status":"busy","entrypoint":"claude-vscode"}}"#
        );
        fs::write(t.path().join("sessions").join("4242.json"), sj).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let o2 = obs(
            t.path(),
            Instantane::fictif(&[
                (4242, 900, "claude.exe", Some(777)),
                (900, 1, "Code.exe", None),
            ]),
        );
        mettre_a_jour(&mut cat, t.path(), &o2, &mut |_, _| {});
        let s = cat.session(S1).unwrap().1;
        assert_eq!(s.etat, EtatSession::Ouverte);
        assert_eq!(s.statut.as_deref(), Some("busy"));
        // fermée ensuite : date de fermeture posée
        let o3 = obs(t.path(), Instantane::fictif(&[]));
        mettre_a_jour(&mut cat, t.path(), &o3, &mut |_, _| {});
        let s = cat.session(S1).unwrap().1;
        assert_eq!(s.etat, EtatSession::Fermee);
        assert!(s.fermee_le.is_some());
        // transcription purgée : effacée, la fiche reste
        fs::remove_file(
            t.path()
                .join("projects")
                .join("D--Projets-A")
                .join(format!("{S1}.jsonl")),
        )
        .unwrap();
        let b4 = mettre_a_jour(&mut cat, t.path(), &o3, &mut |_, _| {});
        let s = cat.session(S1).unwrap().1;
        assert_eq!(s.etat, EtatSession::Effacee);
        assert!(!s.transcription.presente);
        assert_eq!(s.titre.as_deref(), Some("Titre un"), "métadonnées gardées");
        assert_eq!(b4.effacees, 1);
    }

    #[test]
    fn vue_masquage_alerte_et_fenetres() {
        let t = racine();
        let mut cat = Catalogue::default();
        let o = obs(t.path(), Instantane::fictif(&[]));
        mettre_a_jour(&mut cat, t.path(), &o, &mut |_, _| {});
        // transcription vieille de 360 jours : alerte (effacement dans moins de 7 jours)
        let vieux = o.maintenant.timestamp_millis() - 360 * 86_400_000 - 1_000;
        cat.session_mut(S1).unwrap().transcription.modifiee_ms = vieux;
        let v = construire_vue(&cat, &o, o.fenetres(t.path(), &HashSet::new()), vec![]);
        let a = v
            .projets
            .iter()
            .find(|p| p.p.cle == "d:\\projets\\a")
            .unwrap();
        assert!(a.sessions[0].alerte);
        assert_eq!(a.sessions[0].jours_restants, Some(4));
        assert!(!a.masque_par_defaut);
        let e = v
            .projets
            .iter()
            .find(|p| p.p.dossier.contains("Temp"))
            .unwrap();
        assert!(e.masque_par_defaut && e.sessions[0].masquee_par_defaut);
        assert_eq!(v.compteurs.effacees_bientot, 1);
        assert_eq!(v.compteurs.fermees, 2);
        assert_eq!(
            jours_restants(
                0,
                365,
                DateTime::<Utc>::from_timestamp_millis(366 * 86_400_000).unwrap()
            ),
            -1
        );
    }

    #[test]
    fn hote_des_journaux_a_pid_repris_ecarte() {
        use chrono::Local;
        let t = racine();
        let maintenant = Local::now();
        let il_y_a = |min: i64| maintenant - chrono::TimeDelta::try_minutes(min).unwrap();
        let ligne = |d: chrono::DateTime<Local>, pid: u32| {
            format!(
                "{} [info] Extension host with pid {pid} started\n",
                d.format("%Y-%m-%d %H:%M:%S%.3f")
            )
        };
        let ft = |d: chrono::DateTime<Local>| {
            d.timestamp_millis() as u64 * 10_000 + crate::processus::FILETIME_UNIX
        };
        let logs = t.path().join("logs");
        for (n, contenu) in [
            // fenêtres fermées il y a 2 h : leurs journaux restent
            (25, ligne(il_y_a(120), 59976)),
            (26, ligne(il_y_a(120), 27336)),
            // fenêtre ouverte il y a 30 min, hôte né juste avant la ligne
            (2, ligne(il_y_a(30), 900)),
        ] {
            let w = logs
                .join("20261129T120000")
                .join(format!("window{n}"))
                .join("exthost");
            fs::create_dir_all(&w).unwrap();
            fs::write(w.join("exthost.log"), contenu).unwrap();
        }
        let inst = Instantane::fictif(&[
            // PID repris par un Code.exe né après la ligne (renderer d'une autre fenêtre)
            (59976, 1, "Code.exe", Some(ft(il_y_a(10)))),
            // PID repris par un autre programme
            (27336, 1, "svchost.exe", Some(ft(il_y_a(5)))),
            (900, 1, "Code.exe", Some(ft(il_y_a(31)))),
        ]);
        assert!(!hote_journal_credible(
            &inst,
            59976,
            vscode::heure_ligne_ms(&ligne(il_y_a(120), 59976))
        ));
        assert!(!hote_journal_credible(&inst, 27336, None));
        assert!(hote_journal_credible(
            &inst,
            900,
            vscode::heure_ligne_ms(&ligne(il_y_a(30), 900))
        ));
        // heure inconnue : le nom suffit ; PID mort : jamais
        assert!(hote_journal_credible(&inst, 900, None));
        assert!(!hote_journal_credible(&inst, 4242, None));
        let o = observer_avec(
            inst,
            t.path(),
            &t.path().join("compagnon"),
            Some(&logs),
            &mut CacheJournaux::default(),
            Utc::now(),
        );
        assert_eq!(o.fenetres_par_hote, HashMap::from([(900, 2)]));
        assert_eq!(o.hotes(), BTreeSet::from([900]));
        assert_eq!(o.hote_de_fenetre(25), None);
        assert_eq!(o.hote_de_fenetre(2), Some(900));
    }

    #[test]
    fn fenetre_identifiee_par_l_hote_et_decision() {
        let t = racine();
        // journaux : fenêtre 2 = hôte 900
        let logs = t.path().join("logs");
        let w = logs.join("20261128T212000").join("window2").join("exthost");
        fs::create_dir_all(&w).unwrap();
        fs::write(
            w.join("exthost.log"),
            "x Extension host with pid 900 started\n",
        )
        .unwrap();
        let sj = format!(
            r#"{{"pid":4242,"sessionId":"{S1}","cwd":"d:\\projets\\a","procStart":"777","status":"idle","entrypoint":"claude-vscode"}}"#
        );
        fs::write(t.path().join("sessions").join("4242.json"), sj).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(300));
        let inst = Instantane::fictif(&[
            (4242, 900, "claude.exe", Some(777)),
            (4300, 900, "claude.exe", Some(1)),
            (900, 1, "Code.exe", None),
        ]);
        let o = observer_avec(
            inst,
            t.path(),
            &t.path().join("compagnon"),
            Some(&logs),
            &mut CacheJournaux::default(),
            Utc::now(),
        );
        assert_eq!(o.trouver_fenetre("D:\\Projets\\A"), Some((900, Some(2))));
        assert_eq!(o.trouver_fenetre("D:\\Projets\\B"), None);
        assert_eq!(o.hote_de_fenetre(2), Some(900));
        let f = o.fenetres(t.path(), &HashSet::new());
        assert_eq!(f.len(), 1);
        assert_eq!(f[0].window_id, Some(2));
        assert_eq!(f[0].source_dossiers, "sessions");
        assert_eq!(f[0].claude_sans_fichier, vec![4300]);
        // sans compagnon : inconnu, refus (mode observation)
        let r = f[0].decision.clone().unwrap_err();
        assert!(r.contains(&Refus::Compagnon(compagnon::RaisonInconnu::Absent)));
        assert!(r.contains(&Refus::ClaudeSansFichier { pid: 4300 }));
        // compagnon au repos et plus de claude orphelin : fermeture possible
        let c = t.path().join("compagnon");
        fs::create_dir_all(&c).unwrap();
        fs::write(
            compagnon::chemin_etat(&c, 900),
            compagnon::tests::etat_json(900, &compagnon::horodatage(Utc::now()), "repos", 0, 0)
                .replace("D:\\\\Projets\\\\exemple", "D:\\\\Projets\\\\A"),
        )
        .unwrap();
        let inst = Instantane::fictif(&[
            (4242, 900, "claude.exe", Some(777)),
            (900, 1, "Code.exe", None),
        ]);
        let o = observer_avec(
            inst,
            t.path(),
            &c,
            Some(&logs),
            &mut CacheJournaux::default(),
            Utc::now(),
        );
        let f = o.fenetres(t.path(), &HashSet::new());
        assert_eq!(f[0].source_dossiers, "compagnon");
        assert!(f[0].peut_fermer(), "{:?}", f[0].decision);
        assert_eq!(f[0].decision.clone().unwrap()[0].session_id, S1);
        // action déjà en cours sur cette fenêtre : refus
        let f = o.fenetres(t.path(), &HashSet::from([900]));
        assert_eq!(
            f[0].decision.clone().unwrap_err(),
            vec![Refus::ActionEnCours]
        );
    }

    #[test]
    fn presence_des_dossiers() {
        let t = tempfile::tempdir().unwrap();
        let mut fixes = HashMap::new();
        assert_eq!(
            presence_locale("\\\\wsl.localhost\\Debian\\home\\x", &mut fixes),
            Presence::NonVerifie
        );
        #[cfg(windows)]
        {
            let d = t.path().to_string_lossy().into_owned();
            if lecteur_fixe(d.chars().next().unwrap()) {
                assert_eq!(presence_locale(&d, &mut fixes), Presence::Present);
                assert_eq!(
                    presence_locale(&format!("{d}\\absent"), &mut fixes),
                    Presence::Introuvable
                );
            }
        }
    }
}
