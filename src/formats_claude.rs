//! SEUL module qui lit les formats internes de Claude Code.
//!
//! Formats lus (non documentés par Anthropic, relevés sur la CLI 2.1.3xx et l'extension 2.1.332) :
//! - `~/.claude/sessions/<pid>.json` : session vivante (`pid`, `sessionId`, `cwd`, `status`, `procStart`…).
//!   Seuls les fichiers `<chiffres>.json` sont ouverts : les `<pid>.key` voisins ne sont **jamais** lus ;
//!   `messagingSocketPath` n'est ni gardé ni journalisé.
//! - `~/.claude/projects/<slug>/<sessionId>.jsonl` : transcription. On n'en garde que le `cwd`, l'origine
//!   (`entrypoint`), les titres (`custom-title`, `ai-title`, `agent-name` ; le dernier gagne), le dernier
//!   prompt (`last-prompt`), le premier message utilisateur (tronqué) et le dossier de déplacement
//!   (`relocated`). Aucun autre contenu.
//! - `~/.claude/fleet/<sessionId>.json` : battement facultatif, écrit par un hook s'il en existe un
//!   (agents, tâches de fond).
//! - `<slug>/memory/reprise-*.md` (notes de reprise facultatives) : seul le **nom** du plus récent est relevé.
//!
//! Jamais lus : `~/.claude/.credentials.json`, `~/.claude/ide/*.lock`, `auth.json`, `settings.json`.
//! Une fiche distingue « historique effacé », « format non reconnu » et « vide ».

use crate::atomique::{self, Discretion, Lecture};
use crate::lien::est_uuid;
use crate::processus::Instantane;
use serde::{Deserialize, Serialize};
use serde_json::Value;
use std::fs;
use std::io::{self, BufRead, Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, UNIX_EPOCH};

/// Versions sur lesquelles les jeux d'essai ont été relevés. À rejouer après chaque mise à jour.
pub const MATRICE_VERSIONS: &str =
    "VS Code 1.143.1 ; extension Claude Code 2.1.332 ; CLI Claude Code 2.1.3xx";

/// Longueurs gardées.
pub const LONGUEUR_TITRE: usize = 80;
pub const LONGUEUR_MESSAGE: usize = 200;

// ---------------------------------------------------------------------------------------------
// sessions/<pid>.json
// ---------------------------------------------------------------------------------------------

/// `status` d'une session vivante (`idle`, `busy`, `waiting`).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub enum Statut {
    Idle,
    Busy,
    Waiting,
    Autre(String),
    Absent,
}

impl Statut {
    pub fn depuis(v: Option<&str>) -> Statut {
        match v.map(|s| s.trim().to_ascii_lowercase()) {
            None => Statut::Absent,
            Some(s) if s.is_empty() => Statut::Absent,
            Some(s) => match s.as_str() {
                "idle" => Statut::Idle,
                "busy" => Statut::Busy,
                "waiting" => Statut::Waiting,
                _ => Statut::Autre(s),
            },
        }
    }

    pub fn libelle(&self) -> String {
        match self {
            Statut::Idle => "idle".into(),
            Statut::Busy => "busy".into(),
            Statut::Waiting => "waiting".into(),
            Statut::Autre(s) => format!("inconnu ({s})"),
            Statut::Absent => "inconnu".into(),
        }
    }

    pub fn est_repos(&self) -> bool {
        *self == Statut::Idle
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErreurFormat {
    Vide,
    NonJson,
    PasUnObjet,
    ChampManquant(&'static str),
    ChampInvalide(&'static str),
}

impl std::fmt::Display for ErreurFormat {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            ErreurFormat::Vide => write!(f, "fichier vide"),
            ErreurFormat::NonJson => write!(f, "JSON incomplet ou invalide"),
            ErreurFormat::PasUnObjet => write!(f, "format non reconnu (pas un objet)"),
            ErreurFormat::ChampManquant(c) => write!(f, "format non reconnu (champ {c} absent)"),
            ErreurFormat::ChampInvalide(c) => write!(f, "format non reconnu (champ {c} invalide)"),
        }
    }
}

/// Session vivante lue dans `sessions/<pid>.json`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionVivante {
    pub pid: u32,
    /// UUID validé, sinon `None`.
    pub session_id: Option<String>,
    pub cwd: String,
    pub statut: Statut,
    /// FILETIME de création du processus.
    pub proc_start: Option<u64>,
    pub entrypoint: Option<String>,
    pub kind: Option<String>,
    pub version: Option<String>,
    pub started_at_ms: Option<i64>,
    pub updated_at_ms: Option<i64>,
    pub status_updated_at_ms: Option<i64>,
    /// `waitingFor` (ex. « permission prompt »).
    pub attend: Option<String>,
}

fn entier(v: Option<&Value>) -> Option<i64> {
    match v? {
        Value::Number(n) => n.as_i64(),
        Value::String(s)
            if !s.trim().is_empty() && s.trim().bytes().all(|c| c.is_ascii_digit()) =>
        {
            s.trim().parse().ok()
        }
        _ => None,
    }
}

fn grand_entier(v: Option<&Value>) -> Option<u64> {
    match v? {
        Value::Number(n) => n.as_u64().filter(|x| *x > 0),
        Value::String(s)
            if !s.trim().is_empty() && s.trim().bytes().all(|c| c.is_ascii_digit()) =>
        {
            s.trim().parse().ok().filter(|x: &u64| *x > 0)
        }
        _ => None,
    }
}

fn texte(v: Option<&Value>) -> Option<String> {
    v.and_then(Value::as_str)
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .map(str::to_string)
}

fn sans_bom(b: &[u8]) -> &[u8] {
    b.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(b)
}

/// Analyse le texte d'un `sessions/<pid>.json`.
pub fn lire_session_vivante(octets: &[u8]) -> Result<SessionVivante, ErreurFormat> {
    let b = sans_bom(octets);
    if b.iter().all(u8::is_ascii_whitespace) {
        return Err(ErreurFormat::Vide);
    }
    let v: Value = serde_json::from_slice(b).map_err(|_| ErreurFormat::NonJson)?;
    let o = v.as_object().ok_or(ErreurFormat::PasUnObjet)?;
    let pid = match o.get("pid") {
        None => return Err(ErreurFormat::ChampManquant("pid")),
        Some(p) => entier(Some(p))
            .filter(|p| *p > 0 && *p <= u32::MAX as i64)
            .ok_or(ErreurFormat::ChampInvalide("pid"))? as u32,
    };
    let cwd = match o.get("cwd") {
        None => return Err(ErreurFormat::ChampManquant("cwd")),
        Some(c) => texte(Some(c)).ok_or(ErreurFormat::ChampInvalide("cwd"))?,
    };
    let session_id = match o.get("sessionId") {
        None => return Err(ErreurFormat::ChampManquant("sessionId")),
        Some(s) => texte(Some(s))
            .filter(|s| est_uuid(s))
            .map(|s| s.to_ascii_lowercase()),
    };
    Ok(SessionVivante {
        pid,
        session_id,
        cwd,
        statut: Statut::depuis(o.get("status").and_then(Value::as_str)),
        proc_start: grand_entier(o.get("procStart")),
        entrypoint: texte(o.get("entrypoint")),
        kind: texte(o.get("kind")),
        version: texte(o.get("version")),
        started_at_ms: entier(o.get("startedAt")),
        updated_at_ms: entier(o.get("updatedAt")),
        status_updated_at_ms: entier(o.get("statusUpdatedAt")),
        attend: texte(o.get("waitingFor")),
    })
}

/// Fichiers `<chiffres>.json` du dossier des sessions (jamais `.key`, `.tmp` ni autre).
pub fn fichiers_sessions(dossier: &Path) -> Vec<PathBuf> {
    let Ok(it) = fs::read_dir(dossier) else {
        return Vec::new();
    };
    let mut v: Vec<PathBuf> = it
        .flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            let tige = n.strip_suffix(".json")?;
            (!tige.is_empty() && tige.bytes().all(|c| c.is_ascii_digit())).then(|| e.path())
        })
        .collect();
    v.sort();
    v
}

/// Résultat de la lecture du dossier des sessions.
#[derive(Debug, Default, Clone)]
pub struct LectureSessions {
    /// Sessions dont le PID est vivant et l'identité vérifiée (procStart).
    pub vivantes: Vec<SessionVivante>,
    /// Fichiers restés après la mort de leur processus, ou PID recyclé.
    pub mortes: Vec<u32>,
    /// Fichiers illisibles : format non reconnu.
    pub illisibles: Vec<(PathBuf, ErreurFormat)>,
    /// Fichiers en cours d'écriture : à relire.
    pub instables: Vec<PathBuf>,
}

impl LectureSessions {
    pub fn par_session(&self, session_id: &str) -> Option<&SessionVivante> {
        self.vivantes
            .iter()
            .find(|s| s.session_id.as_deref() == Some(session_id))
    }
    pub fn par_pid(&self, pid: u32) -> Option<&SessionVivante> {
        self.vivantes.iter().find(|s| s.pid == pid)
    }
}

/// Lit tous les `sessions/*.json` (lecture discrète, une seule reprise après 260 ms pour les instables).
pub fn lire_sessions(dossier: &Path, instantane: &Instantane, d: Discretion) -> LectureSessions {
    let mut r = LectureSessions::default();
    let mut a_relire = Vec::new();
    for f in fichiers_sessions(dossier) {
        traiter_session(&f, instantane, d, &mut r, &mut a_relire);
    }
    if !a_relire.is_empty() {
        std::thread::sleep(Duration::from_millis(260));
        let mut encore = Vec::new();
        for f in a_relire {
            traiter_session(&f, instantane, d, &mut r, &mut encore);
        }
        r.instables = encore;
    }
    r
}

fn traiter_session(
    f: &Path,
    instantane: &Instantane,
    d: Discretion,
    r: &mut LectureSessions,
    a_relire: &mut Vec<PathBuf>,
) {
    match atomique::lire_discret(f, d) {
        Lecture::Contenu(b) => match lire_session_vivante(&b) {
            Ok(s) => {
                if instantane.correspond(s.pid, s.proc_start) {
                    r.vivantes.push(s);
                } else {
                    r.mortes.push(s.pid);
                }
            }
            Err(ErreurFormat::NonJson) | Err(ErreurFormat::Vide) => a_relire.push(f.to_path_buf()),
            Err(e) => r.illisibles.push((f.to_path_buf(), e)),
        },
        Lecture::Instable => a_relire.push(f.to_path_buf()),
        Lecture::Absent => {}
        Lecture::Erreur(_) => a_relire.push(f.to_path_buf()),
    }
}

// ---------------------------------------------------------------------------------------------
// projects/<slug>/<sessionId>.jsonl
// ---------------------------------------------------------------------------------------------

/// Types de lignes qui suffisent à reconnaître une transcription.
const TYPES_RECONNUS: &[&str] = &[
    "user",
    "assistant",
    "system",
    "ai-title",
    "custom-title",
    "agent-name",
    "last-prompt",
    "summary",
    "relocated",
];

/// Résumé d'une transcription (seules données gardées).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ResumeTranscription {
    pub cwd: Option<String>,
    /// `relocatedCwd` (session déplacée par `/cd`) : la reprise se fait quand même sur le `cwd` d'origine.
    pub cwd_deplace: Option<String>,
    pub titre_perso: Option<String>,
    pub titre_ia: Option<String>,
    pub nom_agent: Option<String>,
    pub dernier_prompt: Option<String>,
    pub premier_message: Option<String>,
    pub entrypoint: Option<String>,
    pub sidechain: bool,
    /// Horodatage ISO de la première ligne datée.
    pub debut: Option<String>,
    pub lignes: u64,
    pub lignes_invalides: u64,
    pub lignes_reconnues: u64,
    /// Octets analysés (fin de la dernière ligne complète) : la lecture suivante reprend là.
    pub octets_lus: u64,
    /// Une première ligne `user` a été vue (elle fixe `sidechain`).
    pub vu_utilisateur: bool,
}

/// État du format d'une transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EtatFormat {
    Reconnu,
    Vide,
    NonReconnu(&'static str),
}

/// Tronque à `n` caractères (et non octets), espaces normalisés, avec « … ».
pub fn tronquer(s: &str, n: usize) -> String {
    let net: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    if net.chars().count() <= n {
        net
    } else {
        let mut t: String = net.chars().take(n.saturating_sub(1)).collect();
        t.push('…');
        t
    }
}

fn texte_utilisateur(o: &serde_json::Map<String, Value>) -> Option<String> {
    if o.get("isMeta").and_then(Value::as_bool) == Some(true)
        || o.get("isCompactSummary").and_then(Value::as_bool) == Some(true)
        || o.get("isVisibleInTranscriptOnly").and_then(Value::as_bool) == Some(true)
    {
        return None;
    }
    let c = o.get("message")?.get("content")?;
    let t = match c {
        Value::String(s) => {
            if s.trim_start().starts_with('<') {
                return None;
            }
            s.clone()
        }
        Value::Array(blocs) => {
            if blocs
                .iter()
                .any(|b| b.get("type").and_then(Value::as_str) == Some("tool_result"))
            {
                return None;
            }
            let morceaux: Vec<&str> = blocs
                .iter()
                .filter(|b| b.get("type").and_then(Value::as_str) == Some("text"))
                .filter_map(|b| b.get("text").and_then(Value::as_str))
                .filter(|t| !t.trim_start().starts_with('<'))
                .collect();
            morceaux.join(" ")
        }
        _ => return None,
    };
    let t = t.trim();
    (!t.is_empty()).then(|| tronquer(t, LONGUEUR_MESSAGE))
}

/// Type d'une ligne qui commence par `{"type":"…"` (lignes de métadonnées, courtes).
/// Tolère les espaces (`{ "type" : "ai-title"`) : seule la position en tête est supposée.
fn type_en_tete(ligne: &[u8]) -> Option<&str> {
    fn blancs(b: &[u8]) -> &[u8] {
        let n = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
        &b[n..]
    }
    let reste = blancs(ligne.strip_prefix(b"{")?);
    let reste = blancs(reste.strip_prefix(b"\"type\"")?);
    let reste = blancs(reste.strip_prefix(b":")?);
    let reste = reste.strip_prefix(b"\"")?;
    let fin = reste.iter().position(|c| *c == b'"')?;
    std::str::from_utf8(&reste[..fin]).ok()
}

/// Ligne de métadonnée utile dont le type n'est pas en tête (autre ordre des clés) : repérée par son
/// nom de type entre guillemets, sur une ligne de taille raisonnable.
fn meta_ailleurs(ligne: &[u8]) -> bool {
    ligne.len() < 64 * 1024
        && [
            &b"\"custom-title\""[..],
            b"\"ai-title\"",
            b"\"agent-name\"",
            b"\"last-prompt\"",
            b"\"relocated\"",
        ]
        .iter()
        .any(|a| contient(ligne, a))
}

impl ResumeTranscription {
    /// Analyse des octets (suite du fichier à partir de `octets_lus`). Seules les lignes complètes
    /// (terminées par `\n`) sont prises ; rend le nombre d'octets consommés.
    pub fn lire_morceau(&mut self, octets: &[u8]) -> u64 {
        let mut consomme = 0usize;
        let mut debut = 0usize;
        while let Some(p) = octets[debut..].iter().position(|c| *c == b'\n') {
            let fin = debut + p;
            let mut ligne = &octets[debut..fin];
            if ligne.last() == Some(&b'\r') {
                ligne = &ligne[..ligne.len() - 1];
            }
            if self.lignes == 0 {
                ligne = sans_bom(ligne);
            }
            if !ligne.iter().all(u8::is_ascii_whitespace) {
                self.ligne(ligne);
            }
            debut = fin + 1;
            consomme = debut;
        }
        self.octets_lus += consomme as u64;
        consomme as u64
    }

    fn ligne(&mut self, ligne: &[u8]) {
        self.lignes += 1;
        if let Some(t) = type_en_tete(ligne) {
            let utile = matches!(
                t,
                "custom-title" | "ai-title" | "agent-name" | "last-prompt" | "relocated"
            );
            if TYPES_RECONNUS.contains(&t) {
                self.lignes_reconnues += 1;
            }
            if !utile && t != "user" && t != "assistant" && t != "system" {
                // ligne de métadonnée inutile ici : pas d'analyse JSON
                return;
            }
        }
        // Les longues lignes user/assistant ne sont analysées que tant qu'il manque le dossier ou le
        // premier message.
        // Au-delà de 5 000 lignes sans premier message, on cesse de le chercher (coût).
        let besoin_entete = self.cwd.is_none()
            || self.debut.is_none()
            || (self.premier_message.is_none() && self.lignes < 5_000);
        let meta = type_en_tete(ligne).is_some();
        if !meta && !besoin_entete && !meta_ailleurs(ligne) {
            if self.lignes_reconnues == 0 && contient(ligne, b"\"type\":\"") {
                self.lignes_reconnues += 1;
            }
            return;
        }
        let v: Value = match serde_json::from_slice(ligne) {
            Ok(v) => v,
            Err(_) => {
                self.lignes_invalides += 1;
                return;
            }
        };
        let Some(o) = v.as_object() else {
            self.lignes_invalides += 1;
            return;
        };
        let t = o.get("type").and_then(Value::as_str).unwrap_or("");
        if !meta && TYPES_RECONNUS.contains(&t) {
            self.lignes_reconnues += 1;
        }
        match t {
            "custom-title" => {
                if let Some(s) = texte(o.get("customTitle")) {
                    self.titre_perso = Some(tronquer(&s, 120));
                }
            }
            "ai-title" => {
                if let Some(s) = texte(o.get("aiTitle")) {
                    self.titre_ia = Some(tronquer(&s, 120));
                }
            }
            "agent-name" => {
                if let Some(s) = texte(o.get("agentName")) {
                    self.nom_agent = Some(tronquer(&s, 120));
                }
            }
            "last-prompt" => {
                if let Some(s) = texte(o.get("lastPrompt")) {
                    self.dernier_prompt = Some(tronquer(&s, LONGUEUR_MESSAGE));
                }
            }
            "relocated" => {
                if let Some(s) = texte(o.get("relocatedCwd")) {
                    self.cwd_deplace = Some(s);
                }
            }
            "user" | "assistant" | "system" => {
                if self.cwd.is_none() {
                    self.cwd = texte(o.get("cwd"));
                }
                if self.entrypoint.is_none() {
                    self.entrypoint = texte(o.get("entrypoint"));
                }
                if self.debut.is_none() {
                    self.debut = texte(o.get("timestamp"));
                }
                if t == "user" && !self.vu_utilisateur {
                    self.vu_utilisateur = true;
                    self.sidechain = o
                        .get("isSidechain")
                        .and_then(Value::as_bool)
                        .unwrap_or(false);
                }
                if t == "user" && self.premier_message.is_none() {
                    self.premier_message = texte_utilisateur(o);
                }
            }
            _ => {}
        }
    }

    pub fn format(&self) -> EtatFormat {
        if self.lignes == 0 {
            EtatFormat::Vide
        } else if self.lignes_invalides == self.lignes {
            EtatFormat::NonReconnu("aucune ligne JSON valide")
        } else if self.lignes_reconnues == 0 {
            EtatFormat::NonReconnu("aucun type de ligne connu")
        } else {
            EtatFormat::Reconnu
        }
    }

    /// Titre affiché : `custom-title`, sinon `ai-title`, sinon `agent-name`, sinon le premier message
    /// tronqué à 80 caractères.
    pub fn titre(&self) -> Option<String> {
        self.titre_perso
            .clone()
            .or_else(|| self.titre_ia.clone())
            .or_else(|| self.nom_agent.clone())
            .or_else(|| {
                self.premier_message
                    .as_deref()
                    .map(|m| tronquer(m, LONGUEUR_TITRE))
            })
    }
}

fn contient(h: &[u8], aiguille: &[u8]) -> bool {
    h.windows(aiguille.len()).any(|w| w == aiguille)
}

/// Fichier de transcription trouvé sur le disque.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FichierTranscription {
    pub chemin: PathBuf,
    pub session_id: String,
    pub taille: u64,
    /// Date de modification, en ms epoch.
    pub modifie_ms: i64,
}

/// `projects/*/<uuid>.jsonl` (niveau 1 seulement : les sous-agents de `<session>/subagents/` sont exclus).
pub fn lister_transcriptions(racine_claude: &Path) -> Vec<FichierTranscription> {
    let mut v = Vec::new();
    let Ok(projets) = fs::read_dir(racine_claude.join("projects")) else {
        return v;
    };
    for p in projets.flatten() {
        if !p.file_type().map(|t| t.is_dir()).unwrap_or(false) {
            continue;
        }
        let Ok(it) = fs::read_dir(p.path()) else {
            continue;
        };
        for e in it.flatten() {
            let n = e.file_name().to_string_lossy().into_owned();
            let Some(id) = n.strip_suffix(".jsonl") else {
                continue;
            };
            if !est_uuid(id) {
                continue;
            }
            let Ok(m) = e.metadata() else { continue };
            if !m.is_file() {
                continue;
            }
            v.push(FichierTranscription {
                chemin: e.path(),
                session_id: id.to_ascii_lowercase(),
                taille: m.len(),
                modifie_ms: ms_epoch(&m),
            });
        }
    }
    v
}

pub fn ms_epoch(m: &fs::Metadata) -> i64 {
    m.modified()
        .ok()
        .and_then(|t| t.duration_since(UNIX_EPOCH).ok())
        .map(|d| d.as_millis() as i64)
        .unwrap_or(0)
}

/// Résultat de lecture d'une transcription.
#[derive(Debug, Clone, PartialEq, Eq)]
#[allow(clippy::large_enum_variant)] // valeur de retour éphémère, jamais stockée en masse
pub enum LectureTranscription {
    Lue(ResumeTranscription),
    /// Modifiée il y a moins de 250 ms : à relire plus tard.
    Instable,
    Absente,
    Erreur(String),
}

/// Lit (ou continue de lire) une transcription. `precedent` : résumé déjà connu, si le fichier n'a fait
/// que grandir depuis (`octets_lus` ≤ taille) ; sinon relecture complète.
pub fn lire_transcription(
    chemin: &Path,
    precedent: Option<&ResumeTranscription>,
) -> LectureTranscription {
    let meta = match fs::metadata(chemin) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return LectureTranscription::Absente,
        Err(e) => return LectureTranscription::Erreur(e.kind().to_string()),
    };
    if atomique::age(&meta, std::time::SystemTime::now()) < Discretion::CLAUDE.calme {
        return LectureTranscription::Instable;
    }
    let taille = meta.len();
    let mut r = match precedent {
        Some(p) if p.octets_lus <= taille && p.octets_lus > 0 => p.clone(),
        _ => ResumeTranscription::default(),
    };
    let f = match fs::File::open(chemin) {
        Ok(f) => f,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return LectureTranscription::Absente,
        Err(e) => return LectureTranscription::Erreur(e.kind().to_string()),
    };
    let mut lecteur = io::BufReader::with_capacity(256 * 1024, f);
    if r.octets_lus > 0 && lecteur.seek(SeekFrom::Start(r.octets_lus)).is_err() {
        r = ResumeTranscription::default();
        let _ = lecteur.seek(SeekFrom::Start(0));
    }
    let mut ligne = Vec::with_capacity(64 * 1024);
    loop {
        ligne.clear();
        match lecteur.read_until(b'\n', &mut ligne) {
            Ok(0) => break,
            Ok(_) => {
                if ligne.last() != Some(&b'\n') {
                    // ligne incomplète (écriture en cours) : relue la prochaine fois
                    break;
                }
                r.lire_morceau(&ligne);
            }
            Err(e) => return LectureTranscription::Erreur(e.kind().to_string()),
        }
    }
    LectureTranscription::Lue(r)
}

/// Lecture complète depuis des octets (jeux d'essai).
pub fn resumer_octets(octets: &[u8]) -> ResumeTranscription {
    let mut r = ResumeTranscription::default();
    r.lire_morceau(octets);
    r
}

/// Lit au plus `max` octets d'un fichier (utilitaire de test).
pub fn lire_debut(chemin: &Path, max: usize) -> io::Result<Vec<u8>> {
    let mut v = Vec::new();
    fs::File::open(chemin)?
        .take(max as u64)
        .read_to_end(&mut v)?;
    Ok(v)
}

// ---------------------------------------------------------------------------------------------
// fleet/<sessionId>.json (battement facultatif) et points de reprise
// ---------------------------------------------------------------------------------------------

#[derive(Debug, Clone, Default, PartialEq)]
pub struct Battement {
    pub agents_en_cours: Option<u64>,
    pub taches_fond: Option<u64>,
    pub phase_plan: Option<String>,
    pub etat: Option<String>,
}

#[derive(Debug, Clone, PartialEq)]
pub enum LectureBattement {
    Absent,
    Illisible,
    Lu(Battement),
}

pub fn lire_battement(racine_claude: &Path, session_id: &str) -> LectureBattement {
    if !est_uuid(session_id) {
        return LectureBattement::Absent;
    }
    let f = racine_claude
        .join("fleet")
        .join(format!("{session_id}.json"));
    let mut lecture = atomique::lire_discret(&f, Discretion::CLAUDE);
    if lecture == Lecture::Instable {
        std::thread::sleep(Duration::from_millis(260));
        lecture = atomique::lire_discret(&f, Discretion::CLAUDE);
    }
    match lecture {
        Lecture::Absent => LectureBattement::Absent,
        Lecture::Contenu(b) => analyser_battement(&b),
        _ => LectureBattement::Illisible,
    }
}

pub fn analyser_battement(octets: &[u8]) -> LectureBattement {
    let Ok(v) = serde_json::from_slice::<Value>(sans_bom(octets)) else {
        return LectureBattement::Illisible;
    };
    let Some(o) = v.as_object() else {
        return LectureBattement::Illisible;
    };
    let n = |k: &str| match o.get(k) {
        Some(Value::Number(n)) => n.as_u64(),
        Some(Value::String(s)) => s.trim().parse().ok(),
        _ => None,
    };
    LectureBattement::Lu(Battement {
        agents_en_cours: n("agents_en_cours"),
        taches_fond: n("taches_fond"),
        phase_plan: texte(o.get("phase_plan")),
        etat: texte(o.get("etat")),
    })
}

/// Nom du `reprise-*.md` le plus récent du sous-dossier `memory` d'un dossier de transcriptions.
pub fn dernier_point_de_reprise(dossier_transcriptions: &Path) -> Option<String> {
    let it = fs::read_dir(dossier_transcriptions.join("memory")).ok()?;
    it.flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            (n.starts_with("reprise-") && n.ends_with(".md"))
                .then(|| (e.metadata().map(|m| ms_epoch(&m)).unwrap_or(0), n))
        })
        .max()
        .map(|(_, n)| n)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1104bd32-9575-4723-a257-ace5e130eca1";

    fn session_json(status: &str) -> String {
        format!(
            r#"{{"pid":4242,"sessionId":"{ID}","cwd":"d:\\projets\\essai","startedAt":1764360000000,"procStart":"134367262546962213","version":"2.1.332","peerProtocol":1,"kind":"interactive","entrypoint":"claude-vscode","pidDomain":"win32:poste","messagingSocketPath":"\\\\.\\pipe\\factice","name":"factice","status":"{status}","updatedAt":1764360001000,"statusUpdatedAt":1764360001000}}"#
        )
    }

    #[test]
    fn session_vivante_champs() {
        let s = lire_session_vivante(session_json("idle").as_bytes()).unwrap();
        assert_eq!(s.pid, 4242);
        assert_eq!(s.session_id.as_deref(), Some(ID));
        assert_eq!(s.cwd, "d:\\projets\\essai");
        assert_eq!(s.statut, Statut::Idle);
        assert_eq!(s.proc_start, Some(134_367_262_546_962_213));
        assert_eq!(s.entrypoint.as_deref(), Some("claude-vscode"));
        assert_eq!(
            lire_session_vivante(session_json("busy").as_bytes())
                .unwrap()
                .statut,
            Statut::Busy
        );
        assert_eq!(
            lire_session_vivante(session_json("waiting").as_bytes())
                .unwrap()
                .statut,
            Statut::Waiting
        );
        assert_eq!(
            lire_session_vivante(session_json("nouveau").as_bytes())
                .unwrap()
                .statut,
            Statut::Autre("nouveau".into())
        );
        // BOM toléré
        let mut b = vec![0xEF, 0xBB, 0xBF];
        b.extend_from_slice(session_json("idle").as_bytes());
        assert!(lire_session_vivante(&b).is_ok());
    }

    #[test]
    fn session_vivante_format_non_reconnu() {
        assert_eq!(lire_session_vivante(b""), Err(ErreurFormat::Vide));
        assert_eq!(
            lire_session_vivante(b"{\"pid\":1,"),
            Err(ErreurFormat::NonJson)
        );
        assert_eq!(lire_session_vivante(b"[1]"), Err(ErreurFormat::PasUnObjet));
        assert_eq!(
            lire_session_vivante(br#"{"sessionId":"x","cwd":"c:\\"}"#),
            Err(ErreurFormat::ChampManquant("pid"))
        );
        assert_eq!(
            lire_session_vivante(br#"{"pid":1,"sessionId":"x"}"#),
            Err(ErreurFormat::ChampManquant("cwd"))
        );
        assert_eq!(
            lire_session_vivante(br#"{"pid":1,"cwd":"c:\\"}"#),
            Err(ErreurFormat::ChampManquant("sessionId"))
        );
        assert_eq!(
            lire_session_vivante(br#"{"pid":-3,"sessionId":"x","cwd":"c:\\"}"#),
            Err(ErreurFormat::ChampInvalide("pid"))
        );
        // identifiant non UUID : gardé à None (jamais de lien construit dessus)
        let s = lire_session_vivante(br#"{"pid":"12","sessionId":"../x","cwd":"c:\\"}"#).unwrap();
        assert_eq!(s.session_id, None);
        assert_eq!(s.statut, Statut::Absent);
    }

    #[test]
    fn dossier_sessions_jamais_les_cles() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path();
        fs::write(d.join("4242.json"), session_json("idle")).unwrap();
        fs::write(d.join("4242.key"), "SECRET-FACTICE").unwrap();
        fs::write(d.join("4242.json.ab.tmp"), "{").unwrap();
        fs::write(d.join("notes.json"), "{}").unwrap();
        let f = fichiers_sessions(d);
        assert_eq!(f, vec![d.join("4242.json")]);
        // PID absent de l'instantané : session morte ; PID vivant au bon procStart : vivante
        std::thread::sleep(Duration::from_millis(300));
        let _ = fs::remove_file(d.join("4242.json.ab.tmp"));
        let mort = Instantane::fictif(&[]);
        let r = lire_sessions(d, &mort, Discretion::CLAUDE);
        assert_eq!(r.mortes, vec![4242]);
        assert!(r.vivantes.is_empty());
        let vivant = Instantane::fictif(&[(4242, 7, "claude.exe", Some(134_367_262_546_962_213))]);
        let r = lire_sessions(d, &vivant, Discretion::CLAUDE);
        assert_eq!(r.vivantes.len(), 1);
        assert_eq!(r.par_session(ID).unwrap().pid, 4242);
        // PID recyclé (autre heure de création)
        let recycle = Instantane::fictif(&[(4242, 7, "claude.exe", Some(5))]);
        assert_eq!(
            lire_sessions(d, &recycle, Discretion::CLAUDE).mortes,
            vec![4242]
        );
    }

    /// Jeu synthétique d'une transcription (aucun contenu réel).
    pub(crate) fn jsonl_synthetique(cwd: &str) -> String {
        let cwd = cwd.replace('\\', "\\\\");
        [
            format!(r#"{{"type":"session-owner","sessionId":"{ID}","owner":"x"}}"#),
            format!(r#"{{"parentUuid":null,"isSidechain":false,"userType":"external","cwd":"{cwd}","sessionId":"{ID}","version":"2.1.332","gitBranch":"main","entrypoint":"claude-vscode","type":"user","message":{{"role":"user","content":"<ide_opened_file>factice</ide_opened_file>"}},"isMeta":false,"uuid":"a","timestamp":"2026-11-28T20:23:00.000Z"}}"#),
            format!(r#"{{"parentUuid":"a","isSidechain":false,"cwd":"{cwd}","sessionId":"{ID}","entrypoint":"claude-vscode","type":"user","message":{{"role":"user","content":"Caveat: factice"}},"isMeta":true,"uuid":"b","timestamp":"2026-11-28T20:23:01.000Z"}}"#),
            format!(r#"{{"parentUuid":"b","isSidechain":false,"cwd":"{cwd}","sessionId":"{ID}","entrypoint":"claude-vscode","type":"user","message":{{"role":"user","content":[{{"type":"text","text":"<ide_selection>x</ide_selection>"}},{{"type":"text","text":"Message   repère\nnuméro un"}}]}},"uuid":"c","timestamp":"2026-11-28T20:23:02.000Z"}}"#),
            format!(r#"{{"parentUuid":"c","isSidechain":false,"cwd":"{cwd}","sessionId":"{ID}","type":"assistant","message":{{"role":"assistant","content":[{{"type":"text","text":"OK"}}]}},"uuid":"d","timestamp":"2026-11-28T20:23:05.000Z"}}"#),
            format!(r#"{{"parentUuid":"d","isSidechain":false,"cwd":"{cwd}","sessionId":"{ID}","type":"user","message":{{"role":"user","content":[{{"type":"tool_result","tool_use_id":"t","content":"sortie"}}]}},"uuid":"e","timestamp":"2026-11-28T20:23:06.000Z"}}"#),
            format!(r#"{{"type":"ai-title","aiTitle":"Titre IA un","sessionId":"{ID}"}}"#),
            format!(r#"{{"type":"last-prompt","lastPrompt":"Premier dernier","leafUuid":"c","sessionId":"{ID}"}}"#),
            format!(r#"{{"type":"ai-title","aiTitle":"Titre IA deux","sessionId":"{ID}"}}"#),
            format!(r#"{{"type":"last-prompt","leafUuid":"c","sessionId":"{ID}"}}"#),
            format!(r#"{{"type":"last-prompt","lastPrompt":"Dernier message repère","leafUuid":"c","sessionId":"{ID}"}}"#),
            format!(r#"{{"type":"queue-operation","operation":"enqueue","sessionId":"{ID}"}}"#),
        ]
        .join("\n")
            + "\n"
    }

    #[test]
    fn transcription_titres_messages_cwd() {
        let r = resumer_octets(jsonl_synthetique("D:\\Projets\\Été").as_bytes());
        assert_eq!(r.cwd.as_deref(), Some("D:\\Projets\\Été"));
        assert_eq!(r.entrypoint.as_deref(), Some("claude-vscode"));
        assert_eq!(
            r.premier_message.as_deref(),
            Some("Message repère numéro un")
        );
        assert_eq!(r.titre_ia.as_deref(), Some("Titre IA deux"));
        assert_eq!(r.dernier_prompt.as_deref(), Some("Dernier message repère"));
        assert_eq!(r.debut.as_deref(), Some("2026-11-28T20:23:00.000Z"));
        assert!(!r.sidechain);
        assert_eq!(r.format(), EtatFormat::Reconnu);
        assert_eq!(r.titre().as_deref(), Some("Titre IA deux"));
        // custom-title gagne sur ai-title
        let mut r2 = r.clone();
        r2.lire_morceau(
            format!("{{\"type\":\"custom-title\",\"customTitle\":\"Mon titre\",\"sessionId\":\"{ID}\"}}\n")
                .as_bytes(),
        );
        assert_eq!(r2.titre().as_deref(), Some("Mon titre"));
        // sans titre : premier message tronqué à 80 caractères
        let mut r3 = r.clone();
        r3.titre_ia = None;
        r3.premier_message = Some("x".repeat(150));
        assert_eq!(r3.titre().unwrap().chars().count(), 80);
    }

    #[test]
    fn transcription_crlf_tronquee_et_incrementale() {
        let tout = jsonl_synthetique("C:\\Projet").replace('\n', "\r\n");
        // ligne incomplète à la fin (écriture en cours) : ignorée
        let pos = tout.find("Dernier message").unwrap();
        let coupe = &tout.as_bytes()[..pos];
        let mut r = ResumeTranscription::default();
        let n = r.lire_morceau(coupe);
        assert!(n < coupe.len() as u64);
        assert_eq!(r.octets_lus, n);
        assert_eq!(r.dernier_prompt.as_deref(), Some("Premier dernier"));
        // reprise là où l'on s'était arrêté
        r.lire_morceau(&tout.as_bytes()[n as usize..]);
        assert_eq!(r.dernier_prompt.as_deref(), Some("Dernier message repère"));
        assert_eq!(r, resumer_octets(tout.as_bytes()));
        assert_eq!(r.cwd.as_deref(), Some("C:\\Projet"));
    }

    #[test]
    fn transcription_espaces_et_ordre_des_cles() {
        // JSON avec espaces (sérialiseur différent) et type qui n'est pas la première clé
        let t = [
            format!(r#"{{"parentUuid": null, "cwd": "C:\\P", "sessionId": "{ID}", "type": "user", "message": {{"role": "user", "content": "Bonjour"}}, "timestamp": "2026-11-28T20:23:00.000Z"}}"#),
            format!(r#"{{ "type" : "ai-title", "aiTitle": "Titre espacé", "sessionId": "{ID}"}}"#),
            format!(r#"{{"sessionId": "{ID}", "lastPrompt": "Dernier ailleurs", "type": "last-prompt"}}"#),
            format!(r#"{{"customTitle": "Titre perso", "type": "custom-title", "sessionId": "{ID}"}}"#),
        ]
        .join("\n")
            + "\n";
        let r = resumer_octets(t.as_bytes());
        assert_eq!(r.titre_ia.as_deref(), Some("Titre espacé"));
        assert_eq!(r.dernier_prompt.as_deref(), Some("Dernier ailleurs"));
        assert_eq!(r.titre().as_deref(), Some("Titre perso"));
        assert_eq!(r.premier_message.as_deref(), Some("Bonjour"));
        assert_eq!(r.format(), EtatFormat::Reconnu);
    }

    #[test]
    fn transcription_format_non_reconnu() {
        assert_eq!(resumer_octets(b"").format(), EtatFormat::Vide);
        assert_eq!(
            resumer_octets(b"pas du json\n{tronque\n").format(),
            EtatFormat::NonReconnu("aucune ligne JSON valide")
        );
        assert_eq!(
            resumer_octets(b"{\"genre\":\"inconnu\"}\n{\"type\":\"futur-type\"}\n").format(),
            EtatFormat::NonReconnu("aucun type de ligne connu")
        );
    }

    #[test]
    fn transcription_sur_disque_purgee_et_sous_agents() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("projects").join("D--Projets-Ete");
        fs::create_dir_all(p.join(ID).join("subagents")).unwrap();
        let f = p.join(format!("{ID}.jsonl"));
        fs::write(&f, jsonl_synthetique("D:\\Projets\\Été")).unwrap();
        fs::write(p.join(ID).join("subagents").join("agent-1.jsonl"), "{}\n").unwrap();
        fs::write(p.join("pas-un-uuid.jsonl"), "{}\n").unwrap();
        let l = lister_transcriptions(t.path());
        assert_eq!(l.len(), 1);
        assert_eq!(l[0].session_id, ID);
        std::thread::sleep(Duration::from_millis(300));
        let LectureTranscription::Lue(r) = lire_transcription(&f, None) else {
            panic!("lecture attendue")
        };
        assert_eq!(r.titre().as_deref(), Some("Titre IA deux"));
        // lecture incrémentale : rien de neuf
        let LectureTranscription::Lue(r2) = lire_transcription(&f, Some(&r)) else {
            panic!()
        };
        assert_eq!(r, r2);
        // transcription purgée
        fs::remove_file(&f).unwrap();
        assert_eq!(
            lire_transcription(&f, Some(&r)),
            LectureTranscription::Absente
        );
        // fichier qui vient d'être écrit : instable
        fs::write(&f, "{}\n").unwrap();
        assert_eq!(lire_transcription(&f, None), LectureTranscription::Instable);
    }

    #[test]
    fn battements_et_reprises() {
        assert_eq!(
            analyser_battement(
                br#"{"agents_en_cours":2,"taches_fond":"1","phase_plan":"phase-1","etat":"active"}"#
            ),
            LectureBattement::Lu(Battement {
                agents_en_cours: Some(2),
                taches_fond: Some(1),
                phase_plan: Some("phase-1".into()),
                etat: Some("active".into())
            })
        );
        assert_eq!(analyser_battement(b"{tronque"), LectureBattement::Illisible);
        let t = tempfile::tempdir().unwrap();
        assert_eq!(lire_battement(t.path(), ID), LectureBattement::Absent);
        assert_eq!(
            lire_battement(t.path(), "../../x"),
            LectureBattement::Absent
        );
        let m = t.path().join("memory");
        fs::create_dir_all(&m).unwrap();
        fs::write(m.join("reprise-pause-2026-11-01.md"), "x").unwrap();
        std::thread::sleep(Duration::from_millis(20));
        fs::write(m.join("reprise-compaction-2026-11-02.md"), "x").unwrap();
        fs::write(m.join("autre.md"), "x").unwrap();
        assert_eq!(
            dernier_point_de_reprise(t.path()).as_deref(),
            Some("reprise-compaction-2026-11-02.md")
        );
    }
}
