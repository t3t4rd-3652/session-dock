//! Protocole Session Dock ↔ compagnon VS Code, version 1 (`docs/PROTOCOLE-COMPAGNON.md`).
//!
//! Dossier d'échange `%LOCALAPPDATA%\session-dock\compagnon\` :
//! `etat-<pid>.json` (écrit par le compagnon), `demande-<pid>.json` (écrit par Session Dock),
//! `reponse-<pid>.json` (écrit par le compagnon). `<pid>` = PID de l'hôte d'extensions de la fenêtre.
//!
//! Côté Session Dock : un état dont `ecrit_le` a plus de 30 s, dont `pid_hote` n'est plus vivant, ou dont
//! `version` n'est pas 1, vaut `inconnu`. Session Dock ne ferme jamais une fenêtre lui-même : il dépose
//! une demande, le compagnon revérifie et ferme.

use crate::atomique::{self, Discretion, Lecture};
use crate::processus::Instantane;
use chrono::{DateTime, SecondsFormat, Utc};
use serde::Serialize;
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

pub const VERSION_PROTOCOLE: u64 = 1;
/// Un état plus vieux vaut `inconnu`.
pub const FRAICHEUR: Duration = Duration::from_secs(30);
/// Pas de réponse dans ce délai : « compagnon muet ».
pub const DELAI_REPONSE: Duration = Duration::from_secs(5);
/// Après `fermeture`, l'hôte doit avoir disparu dans ce délai.
pub const DELAI_DISPARITION: Duration = Duration::from_secs(30);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Verdict {
    Repos,
    Occupe,
    Inconnu,
}

impl Verdict {
    pub fn libelle(&self) -> &'static str {
        match self {
            Verdict::Repos => "repos",
            Verdict::Occupe => "occupé",
            Verdict::Inconnu => "inconnu",
        }
    }
    fn rang(&self) -> u8 {
        match self {
            Verdict::Repos => 0,
            Verdict::Inconnu => 1,
            Verdict::Occupe => 2,
        }
    }
}

/// État publié par le compagnon, validé.
#[derive(Debug, Clone, PartialEq)]
pub struct EtatFenetre {
    pub pid_hote: u32,
    pub sequence: u64,
    pub ecrit_le: DateTime<Utc>,
    pub vscode: Option<String>,
    pub compagnon: Option<String>,
    pub dossiers: Vec<String>,
    pub focalisee: bool,
    pub documents_modifies: u64,
    pub sans_titre_non_vides: u64,
    pub terminaux_total: u64,
    pub commande_en_cours: u64,
    pub sans_integration_shell: u64,
    /// Terminaux antérieurs à l'activation du compagnon, sans exécution observée : activité inconnue.
    pub anterieurs_activation: u64,
    pub taches: u64,
    pub debogage: bool,
    /// Verdict retenu : le plus prudent entre celui publié et celui recalculé depuis les compteurs.
    pub verdict: Verdict,
    pub causes: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RaisonInconnu {
    /// Aucun compagnon pour cette fenêtre (non installé, désactivé, ou fenêtre trop jeune).
    Absent,
    EcritureEnCours,
    JsonIncomplet,
    VersionInconnue(String),
    Perime {
        age_s: i64,
    },
    HoteMort,
    PidIncoherent,
    ChampInvalide(&'static str),
}

impl std::fmt::Display for RaisonInconnu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            RaisonInconnu::Absent => write!(f, "compagnon injoignable (aucun état publié)"),
            RaisonInconnu::EcritureEnCours => write!(f, "état du compagnon en cours d'écriture"),
            RaisonInconnu::JsonIncomplet => {
                write!(f, "état du compagnon illisible (JSON incomplet)")
            }
            RaisonInconnu::VersionInconnue(v) => write!(f, "version de protocole inconnue ({v})"),
            RaisonInconnu::Perime { age_s } => write!(f, "état du compagnon périmé ({age_s} s)"),
            RaisonInconnu::HoteMort => write!(f, "hôte d'extensions arrêté"),
            RaisonInconnu::PidIncoherent => write!(f, "état du compagnon incohérent (PID)"),
            RaisonInconnu::ChampInvalide(c) => write!(f, "état du compagnon invalide (champ {c})"),
        }
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum EtatCompagnon {
    Valide(EtatFenetre),
    Inconnu(RaisonInconnu),
}

impl EtatCompagnon {
    pub fn verdict(&self) -> Verdict {
        match self {
            EtatCompagnon::Valide(e) => e.verdict,
            EtatCompagnon::Inconnu(_) => Verdict::Inconnu,
        }
    }
    pub fn dossiers(&self) -> &[String] {
        match self {
            EtatCompagnon::Valide(e) => &e.dossiers,
            EtatCompagnon::Inconnu(_) => &[],
        }
    }
}

fn compteur(o: &serde_json::Map<String, Value>, k: &'static str) -> Result<u64, RaisonInconnu> {
    o.get(k)
        .and_then(Value::as_u64)
        .ok_or(RaisonInconnu::ChampInvalide(k))
}

/// Évalue le contenu d'un `etat-<pid>.json` (fonction pure, testée).
pub fn evaluer(
    octets: &[u8],
    pid_fichier: u32,
    hote_vivant: bool,
    maintenant: DateTime<Utc>,
) -> EtatCompagnon {
    match evaluer_r(octets, pid_fichier, hote_vivant, maintenant) {
        Ok(e) => EtatCompagnon::Valide(e),
        Err(r) => EtatCompagnon::Inconnu(r),
    }
}

fn evaluer_r(
    octets: &[u8],
    pid_fichier: u32,
    hote_vivant: bool,
    maintenant: DateTime<Utc>,
) -> Result<EtatFenetre, RaisonInconnu> {
    let b = octets.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(octets);
    let v: Value = serde_json::from_slice(b).map_err(|_| RaisonInconnu::JsonIncomplet)?;
    let o = v.as_object().ok_or(RaisonInconnu::JsonIncomplet)?;
    match o.get("version") {
        Some(Value::Number(n)) if n.as_u64() == Some(VERSION_PROTOCOLE) => {}
        Some(x) => return Err(RaisonInconnu::VersionInconnue(x.to_string())),
        None => return Err(RaisonInconnu::VersionInconnue("absente".into())),
    }
    let pid = o
        .get("pid_hote")
        .and_then(Value::as_u64)
        .ok_or(RaisonInconnu::ChampInvalide("pid_hote"))?;
    if pid != pid_fichier as u64 {
        return Err(RaisonInconnu::PidIncoherent);
    }
    if !hote_vivant {
        return Err(RaisonInconnu::HoteMort);
    }
    let ecrit_le = o
        .get("ecrit_le")
        .and_then(Value::as_str)
        .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        .map(|d| d.with_timezone(&Utc))
        .ok_or(RaisonInconnu::ChampInvalide("ecrit_le"))?;
    let age = maintenant.signed_duration_since(ecrit_le);
    // Horloge changée ou état ancien : dans les deux sens, au-delà de 30 s, l'état est périmé.
    if age.num_milliseconds().abs() > FRAICHEUR.as_millis() as i64 {
        return Err(RaisonInconnu::Perime {
            age_s: age.num_seconds(),
        });
    }
    let dossiers = match o.get("dossiers") {
        Some(Value::Array(a)) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(str::to_string)
                    .ok_or(RaisonInconnu::ChampInvalide("dossiers"))
            })
            .collect::<Result<Vec<_>, _>>()?,
        _ => return Err(RaisonInconnu::ChampInvalide("dossiers")),
    };
    let term = o
        .get("terminaux")
        .and_then(Value::as_object)
        .ok_or(RaisonInconnu::ChampInvalide("terminaux"))?;
    let declare = match o.get("verdict").and_then(Value::as_str) {
        Some("repos") => Verdict::Repos,
        Some("occupe") => Verdict::Occupe,
        Some("inconnu") => Verdict::Inconnu,
        _ => return Err(RaisonInconnu::ChampInvalide("verdict")),
    };
    let debogage = o
        .get("debogage")
        .and_then(Value::as_bool)
        .ok_or(RaisonInconnu::ChampInvalide("debogage"))?;
    let mut e = EtatFenetre {
        pid_hote: pid_fichier,
        sequence: o.get("sequence").and_then(Value::as_u64).unwrap_or(0),
        ecrit_le,
        vscode: o.get("vscode").and_then(Value::as_str).map(str::to_string),
        compagnon: o
            .get("compagnon")
            .and_then(Value::as_str)
            .map(str::to_string),
        dossiers,
        focalisee: o.get("focalisee").and_then(Value::as_bool).unwrap_or(false),
        documents_modifies: compteur(o, "documents_modifies")?,
        sans_titre_non_vides: compteur(o, "sans_titre_non_vides")?,
        terminaux_total: compteur(term, "total")?,
        commande_en_cours: compteur(term, "commande_en_cours")?,
        sans_integration_shell: compteur(term, "sans_integration_shell")?,
        // Ajout rétrocompatible du 2026-11-29 : absent = 0 ; présent mais invalide = état invalide.
        anterieurs_activation: match term.get("anterieurs_activation") {
            None => 0,
            Some(v) => v
                .as_u64()
                .ok_or(RaisonInconnu::ChampInvalide("anterieurs_activation"))?,
        },
        taches: compteur(o, "taches")?,
        debogage,
        verdict: declare,
        causes: o
            .get("causes")
            .and_then(Value::as_array)
            .map(|a| {
                a.iter()
                    .filter_map(Value::as_str)
                    .map(|s| crate::formats_claude::tronquer(s, 120))
                    .collect()
            })
            .unwrap_or_default(),
    };
    // Défense en profondeur : verdict recalculé depuis les compteurs, le plus prudent gagne
    // (priorité `occupe` sur `inconnu`, protocole du 2026-11-29).
    let recalcule = if e.documents_modifies > 0
        || e.sans_titre_non_vides > 0
        || e.commande_en_cours > 0
        || e.taches > 0
        || e.debogage
    {
        Verdict::Occupe
    } else if e.sans_integration_shell > 0 || e.anterieurs_activation > 0 {
        Verdict::Inconnu
    } else {
        Verdict::Repos
    };
    if recalcule.rang() > e.verdict.rang() {
        e.verdict = recalcule;
        if e.causes.is_empty() {
            e.causes
                .push("compteurs non nuls malgré le verdict publié".into());
        }
    }
    Ok(e)
}

pub fn chemin_etat(dossier: &Path, pid: u32) -> PathBuf {
    dossier.join(format!("etat-{pid}.json"))
}
pub fn chemin_demande(dossier: &Path, pid: u32) -> PathBuf {
    dossier.join(format!("demande-{pid}.json"))
}
pub fn chemin_reponse(dossier: &Path, pid: u32) -> PathBuf {
    dossier.join(format!("reponse-{pid}.json"))
}

fn pid_de(nom: &str, prefixe: &str) -> Option<u32> {
    let t = nom.strip_prefix(prefixe)?.strip_suffix(".json")?;
    (!t.is_empty() && t.bytes().all(|c| c.is_ascii_digit()))
        .then(|| t.parse().ok())
        .flatten()
}

/// Un état écrit (`ecrit_le`) plus d'1 s avant la naissance du processus qui porte aujourd'hui son PID
/// ne peut pas venir de ce processus : son hôte est mort et Windows a repris le PID.
/// Même règle que pour les hôtes tirés des journaux de VS Code (`decouverte.rs`).
pub fn ecrit_avant_naissance(ecrit_le: DateTime<Utc>, naissance_filetime: u64) -> bool {
    crate::processus::ne_apres(naissance_filetime, ecrit_le.timestamp_millis())
}

/// Le PID vivant de cet état a-t-il été repris par un autre processus ? Champ `ecrit_le` du protocole
/// comparé à l'heure de création du processus ; heure inconnue ou `ecrit_le` illisible : non.
fn pid_repris(octets: &[u8], pid: u32, instantane: &Instantane) -> bool {
    let Some(naissance) = instantane.debut(pid) else {
        return false;
    };
    let b = octets.strip_prefix(&[0xEF, 0xBB, 0xBF]).unwrap_or(octets);
    serde_json::from_slice::<Value>(b)
        .ok()
        .and_then(|v| {
            v.get("ecrit_le")
                .and_then(Value::as_str)
                .and_then(|s| DateTime::parse_from_rfc3339(s).ok())
        })
        .is_some_and(|e| ecrit_avant_naissance(e.with_timezone(&Utc), naissance))
}

/// État d'une fenêtre (une seule relecture si le JSON est incomplet). PID repris : hôte mort.
pub fn lire_etat(
    dossier: &Path,
    pid: u32,
    instantane: &Instantane,
    maintenant: DateTime<Utc>,
) -> EtatCompagnon {
    let f = chemin_etat(dossier, pid);
    for essai in 0..2 {
        match atomique::lire_discret(&f, Discretion::COMPAGNON) {
            Lecture::Absent => return EtatCompagnon::Inconnu(RaisonInconnu::Absent),
            Lecture::Instable => return EtatCompagnon::Inconnu(RaisonInconnu::EcritureEnCours),
            Lecture::Erreur(_) => return EtatCompagnon::Inconnu(RaisonInconnu::JsonIncomplet),
            Lecture::Contenu(b) => {
                let vivant = instantane.vivant(pid) && !pid_repris(&b, pid, instantane);
                let e = evaluer(&b, pid, vivant, maintenant);
                if e == EtatCompagnon::Inconnu(RaisonInconnu::JsonIncomplet) && essai == 0 {
                    std::thread::sleep(Duration::from_millis(50));
                    continue;
                }
                return e;
            }
        }
    }
    EtatCompagnon::Inconnu(RaisonInconnu::JsonIncomplet)
}

/// Tous les états publiés. Un état dont l'hôte est mort est supprimé (règle du protocole) et omis ;
/// de même pour un état dont le PID a été repris par un processus né après lui (`pid_repris`).
pub fn lire_etats(
    dossier: &Path,
    instantane: &Instantane,
    maintenant: DateTime<Utc>,
) -> HashMap<u32, EtatCompagnon> {
    let mut m = HashMap::new();
    let Ok(it) = fs::read_dir(dossier) else {
        return m;
    };
    for e in it.flatten() {
        let n = e.file_name().to_string_lossy().into_owned();
        let Some(pid) = pid_de(&n, "etat-") else {
            continue;
        };
        if !instantane.vivant(pid) {
            let _ = fs::remove_file(e.path());
            continue;
        }
        let etat = lire_etat(dossier, pid, instantane, maintenant);
        if etat == EtatCompagnon::Inconnu(RaisonInconnu::HoteMort) {
            // PID vivant mais repris (lire_etat) : l'hôte d'origine est mort.
            let _ = fs::remove_file(e.path());
            continue;
        }
        m.insert(pid, etat);
    }
    m
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct SessionDemande {
    pub pid: u32,
    pub session_id: String,
}

#[derive(Debug, Clone, Serialize, PartialEq, Eq)]
pub struct Demande {
    pub version: u64,
    pub action: String,
    pub jeton: String,
    pub demande_le: String,
    pub pid_hote: u32,
    pub sessions_claude: Vec<SessionDemande>,
}

pub fn horodatage(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::Millis, true)
}

impl Demande {
    pub fn fermer(
        pid_hote: u32,
        sessions: Vec<SessionDemande>,
        maintenant: DateTime<Utc>,
    ) -> Demande {
        Demande {
            version: VERSION_PROTOCOLE,
            action: "fermer".into(),
            jeton: uuid::Uuid::new_v4().to_string(),
            demande_le: horodatage(maintenant),
            pid_hote,
            sessions_claude: sessions,
        }
    }
}

/// Dépose une demande (écriture atomique). Une réponse ancienne de la même fenêtre est d'abord retirée.
pub fn ecrire_demande(dossier: &Path, d: &Demande) -> io::Result<()> {
    fs::create_dir_all(dossier)?;
    let _ = fs::remove_file(chemin_reponse(dossier, d.pid_hote));
    let mut texte = serde_json::to_vec_pretty(d).map_err(io::Error::other)?;
    texte.push(b'\n');
    atomique::ecrire_atomique(&chemin_demande(dossier, d.pid_hote), &texte).map(|_| ())
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultatReponse {
    Fermeture,
    Refus,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Reponse {
    pub resultat: ResultatReponse,
    pub causes: Vec<String>,
}

/// Lit la réponse à la demande `jeton`. `None` : absente, en cours d'écriture, ou d'une autre demande
/// (ignorée). Une réponse lue pour ce jeton est supprimée (règle du protocole).
pub fn lire_reponse(dossier: &Path, pid: u32, jeton: &str) -> Option<Reponse> {
    let f = chemin_reponse(dossier, pid);
    let Lecture::Contenu(b) = atomique::lire_discret(&f, Discretion::COMPAGNON) else {
        return None;
    };
    let v: Value = serde_json::from_slice(&b).ok()?;
    if v.get("version").and_then(Value::as_u64) != Some(VERSION_PROTOCOLE) {
        return None;
    }
    if v.get("jeton").and_then(Value::as_str) != Some(jeton) {
        return None;
    }
    let causes: Vec<String> = v
        .get("causes")
        .and_then(Value::as_array)
        .map(|a| {
            a.iter()
                .filter_map(Value::as_str)
                .map(str::to_string)
                .collect()
        })
        .unwrap_or_default();
    let resultat = match v.get("resultat").and_then(Value::as_str) {
        Some("fermeture") => ResultatReponse::Fermeture,
        // Toute autre valeur vaut refus : on ne ferme rien sur une réponse ambiguë.
        _ => ResultatReponse::Refus,
    };
    let _ = fs::remove_file(&f);
    Some(Reponse { resultat, causes })
}

/// Attend la réponse au plus `delai`, en relisant tous les `pas`.
pub fn attendre_reponse(
    dossier: &Path,
    pid: u32,
    jeton: &str,
    delai: Duration,
    pas: Duration,
) -> Option<Reponse> {
    let t0 = Instant::now();
    loop {
        if let Some(r) = lire_reponse(dossier, pid, jeton) {
            return Some(r);
        }
        if t0.elapsed() >= delai {
            return None;
        }
        std::thread::sleep(pas);
    }
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;

    pub(crate) fn etat_json(
        pid: u32,
        ecrit_le: &str,
        verdict: &str,
        modifies: u64,
        sans_integ: u64,
    ) -> String {
        format!(
            r#"{{"version":1,"pid_hote":{pid},"sequence":42,"ecrit_le":"{ecrit_le}","vscode":"1.143.1","compagnon":"0.1.0","dossiers":["D:\\Projets\\exemple"],"focalisee":false,"documents_modifies":{modifies},"sans_titre_non_vides":0,"terminaux":{{"total":2,"commande_en_cours":0,"sans_integration_shell":{sans_integ}}},"taches":0,"debogage":false,"verdict":"{verdict}","causes":[]}}"#
        )
    }

    fn t(s: &str) -> DateTime<Utc> {
        DateTime::parse_from_rfc3339(s).unwrap().with_timezone(&Utc)
    }

    const ECRIT: &str = "2026-11-29T00:00:00.000Z";

    #[test]
    fn etat_frais_valide() {
        let e = evaluer(
            etat_json(12345, ECRIT, "repos", 0, 0).as_bytes(),
            12345,
            true,
            t("2026-11-29T00:00:10Z"),
        );
        let EtatCompagnon::Valide(e) = e else {
            panic!("{e:?}")
        };
        assert_eq!(e.verdict, Verdict::Repos);
        assert_eq!(e.dossiers, vec!["D:\\Projets\\exemple".to_string()]);
        assert_eq!(e.terminaux_total, 2);
    }

    #[test]
    fn etat_perime_mort_version_pid() {
        let b = etat_json(12345, ECRIT, "repos", 0, 0);
        assert_eq!(
            evaluer(b.as_bytes(), 12345, true, t("2026-11-29T00:00:31Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::Perime { age_s: 31 })
        );
        // horloge reculée
        assert!(matches!(
            evaluer(b.as_bytes(), 12345, true, t("2026-11-28T23:59:00Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::Perime { .. })
        ));
        assert_eq!(
            evaluer(b.as_bytes(), 12345, false, t("2026-11-29T00:00:01Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::HoteMort)
        );
        assert_eq!(
            evaluer(b.as_bytes(), 999, true, t("2026-11-29T00:00:01Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::PidIncoherent)
        );
        let v2 = b.replace("\"version\":1", "\"version\":2");
        assert_eq!(
            evaluer(v2.as_bytes(), 12345, true, t("2026-11-29T00:00:01Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::VersionInconnue("2".into()))
        );
        let sans = b.replace("\"version\":1,", "");
        assert_eq!(
            evaluer(sans.as_bytes(), 12345, true, t("2026-11-29T00:00:01Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::VersionInconnue("absente".into()))
        );
        assert_eq!(
            evaluer(&b.as_bytes()[..40], 12345, true, t("2026-11-29T00:00:01Z")),
            EtatCompagnon::Inconnu(RaisonInconnu::JsonIncomplet)
        );
        let sans_compteur = b.replace("\"taches\":0,", "");
        assert_eq!(
            evaluer(
                sans_compteur.as_bytes(),
                12345,
                true,
                t("2026-11-29T00:00:01Z")
            ),
            EtatCompagnon::Inconnu(RaisonInconnu::ChampInvalide("taches"))
        );
    }

    #[test]
    fn verdict_recalcule_le_plus_prudent() {
        let m = t("2026-11-29T00:00:01Z");
        // publié « repos » mais 2 documents modifiés : occupé
        let e = evaluer(etat_json(1, ECRIT, "repos", 2, 0).as_bytes(), 1, true, m);
        assert_eq!(e.verdict(), Verdict::Occupe);
        // terminal sans intégration shell : inconnu
        let e = evaluer(etat_json(1, ECRIT, "repos", 0, 1).as_bytes(), 1, true, m);
        assert_eq!(e.verdict(), Verdict::Inconnu);
        // publié « occupe » avec compteurs à 0 : reste occupé
        let e = evaluer(etat_json(1, ECRIT, "occupe", 0, 0).as_bytes(), 1, true, m);
        assert_eq!(e.verdict(), Verdict::Occupe);
        let e = evaluer(etat_json(1, ECRIT, "autre", 0, 0).as_bytes(), 1, true, m);
        assert_eq!(
            e,
            EtatCompagnon::Inconnu(RaisonInconnu::ChampInvalide("verdict"))
        );
        // protocole du 2026-11-29 : terminaux antérieurs à l'activation -> inconnu
        let base = etat_json(1, ECRIT, "repos", 0, 0);
        let ant = base.replace(
            "\"sans_integration_shell\":0}",
            "\"sans_integration_shell\":0,\"anterieurs_activation\":1}",
        );
        assert_ne!(ant, base);
        let e = evaluer(ant.as_bytes(), 1, true, m);
        assert_eq!(e.verdict(), Verdict::Inconnu);
        // à 0 : repos ; absent (ancien compagnon) : repos
        let zero = ant.replace("\"anterieurs_activation\":1", "\"anterieurs_activation\":0");
        assert_eq!(
            evaluer(zero.as_bytes(), 1, true, m).verdict(),
            Verdict::Repos
        );
        assert_eq!(
            evaluer(base.as_bytes(), 1, true, m).verdict(),
            Verdict::Repos
        );
        // invalide : état invalide
        let inv = ant.replace(
            "\"anterieurs_activation\":1",
            "\"anterieurs_activation\":\"x\"",
        );
        assert_eq!(
            evaluer(inv.as_bytes(), 1, true, m),
            EtatCompagnon::Inconnu(RaisonInconnu::ChampInvalide("anterieurs_activation"))
        );
        // occupé ET inconnu : occupé (priorité), publié « inconnu »
        let les_deux = etat_json(1, ECRIT, "inconnu", 1, 1);
        assert_eq!(
            evaluer(les_deux.as_bytes(), 1, true, m).verdict(),
            Verdict::Occupe
        );
        // champs inconnus ignorés
        let futur = base.replace("\"taches\":0,", "\"taches\":0,\"champ_futur\":{\"a\":1},");
        assert_eq!(
            evaluer(futur.as_bytes(), 1, true, m).verdict(),
            Verdict::Repos
        );
    }

    #[test]
    fn lecture_du_dossier_et_suppression_des_morts() {
        let d = tempfile::tempdir().unwrap();
        let maintenant = Utc::now();
        let ecrit = horodatage(maintenant);
        fs::write(
            chemin_etat(d.path(), 10),
            etat_json(10, &ecrit, "repos", 0, 0),
        )
        .unwrap();
        fs::write(
            chemin_etat(d.path(), 11),
            etat_json(11, &ecrit, "repos", 0, 0),
        )
        .unwrap();
        fs::write(d.path().join("etat-x.json"), "{}").unwrap();
        let inst = Instantane::fictif(&[(10, 1, "Code.exe", None)]);
        let m = lire_etats(d.path(), &inst, maintenant);
        assert_eq!(m.len(), 1);
        assert_eq!(m[&10].verdict(), Verdict::Repos);
        assert!(
            !chemin_etat(d.path(), 11).exists(),
            "état d'un hôte mort supprimé"
        );
        assert_eq!(
            lire_etat(d.path(), 12, &inst, maintenant),
            EtatCompagnon::Inconnu(RaisonInconnu::Absent)
        );
        // .tmp voisin récent : écriture en cours
        fs::write(d.path().join("etat-10.json.ab12.tmp"), "{").unwrap();
        assert_eq!(
            lire_etat(d.path(), 10, &inst, maintenant),
            EtatCompagnon::Inconnu(RaisonInconnu::EcritureEnCours)
        );
    }

    /// Date UTC en FILETIME (100 ns depuis 1601), comme `GetProcessTimes`.
    fn ft(d: DateTime<Utc>) -> u64 {
        d.timestamp_millis() as u64 * 10_000 + crate::processus::FILETIME_UNIX
    }

    #[test]
    fn ecrit_avant_naissance_tolere_une_seconde() {
        let naissance = ft(t("2026-11-29T13:48:08Z"));
        // état d'un hôte fermé à 12:32, PID repris à 14:48 (heure de Paris, UTC+1) : pas ce processus
        assert!(ecrit_avant_naissance(t("2026-11-29T11:32:40Z"), naissance));
        assert!(ecrit_avant_naissance(
            t("2026-11-29T13:48:06.900Z"),
            naissance
        ));
        // écrit après la naissance, ou moins d'1 s avant (grain des horloges) : même processus
        assert!(!ecrit_avant_naissance(t("2026-11-29T13:48:10Z"), naissance));
        assert!(!ecrit_avant_naissance(
            t("2026-11-29T13:48:07.500Z"),
            naissance
        ));
        // FILETIME antérieur à 1970 (illisible) : on ne conclut rien
        assert!(!ecrit_avant_naissance(t("2026-11-29T00:00:00Z"), 5));
    }

    #[test]
    fn etat_dont_le_pid_a_ete_repris_supprime() {
        let d = tempfile::tempdir().unwrap();
        let maintenant = Utc::now();
        let il_y_a = |s: i64| maintenant - chrono::TimeDelta::try_seconds(s).unwrap();
        // 59976 : état écrit il y a 2 h ; le PID est porté par un processus né il y a 10 min
        fs::write(
            chemin_etat(d.path(), 59976),
            etat_json(59976, &horodatage(il_y_a(7200)), "repos", 0, 0),
        )
        .unwrap();
        // 10 : hôte né il y a 1 h, état frais : gardé
        fs::write(
            chemin_etat(d.path(), 10),
            etat_json(10, &horodatage(maintenant), "repos", 0, 0),
        )
        .unwrap();
        // 12 : heure de création inconnue : on garde l'état (périmé), comme avant
        fs::write(
            chemin_etat(d.path(), 12),
            etat_json(12, &horodatage(il_y_a(7200)), "repos", 0, 0),
        )
        .unwrap();
        let inst = Instantane::fictif(&[
            (59976, 1, "Code.exe", Some(ft(il_y_a(600)))),
            (10, 1, "Code.exe", Some(ft(il_y_a(3600)))),
            (12, 1, "Code.exe", None),
        ]);
        assert_eq!(
            lire_etat(d.path(), 59976, &inst, maintenant),
            EtatCompagnon::Inconnu(RaisonInconnu::HoteMort)
        );
        let m = lire_etats(d.path(), &inst, maintenant);
        assert!(!m.contains_key(&59976), "PID repris : état omis");
        assert!(
            !chemin_etat(d.path(), 59976).exists(),
            "PID repris : état supprimé"
        );
        assert_eq!(m[&10].verdict(), Verdict::Repos);
        assert!(matches!(
            m[&12],
            EtatCompagnon::Inconnu(RaisonInconnu::Perime { .. })
        ));
        assert!(chemin_etat(d.path(), 12).exists());
    }

    #[test]
    fn demande_et_reponse() {
        let d = tempfile::tempdir().unwrap();
        let dem = Demande::fermer(
            12345,
            vec![SessionDemande {
                pid: 23456,
                session_id: "1104bd32-9575-4723-a257-ace5e130eca1".into(),
            }],
            t("2026-11-29T00:00:05Z"),
        );
        assert!(crate::lien::est_uuid(&dem.jeton));
        // réponse ancienne retirée au dépôt d'une demande
        fs::write(chemin_reponse(d.path(), 12345), "{}").unwrap();
        ecrire_demande(d.path(), &dem).unwrap();
        assert!(!chemin_reponse(d.path(), 12345).exists());
        let v: Value =
            serde_json::from_slice(&fs::read(chemin_demande(d.path(), 12345)).unwrap()).unwrap();
        assert_eq!(v["version"], 1);
        assert_eq!(v["action"], "fermer");
        assert_eq!(v["demande_le"], "2026-11-29T00:00:05.000Z");
        assert_eq!(v["pid_hote"], 12345);
        assert_eq!(v["sessions_claude"][0]["pid"], 23456);
        // réponse d'une autre demande : ignorée et gardée
        let autre = r#"{"version":1,"jeton":"00000000-0000-4000-8000-000000000000","repondu_le":"2026-11-29T00:00:05.120Z","resultat":"fermeture","causes":[]}"#;
        fs::write(chemin_reponse(d.path(), 12345), autre).unwrap();
        assert_eq!(lire_reponse(d.path(), 12345, &dem.jeton), None);
        assert!(chemin_reponse(d.path(), 12345).exists());
        // bonne réponse : lue puis supprimée
        let bonne = autre.replace("00000000-0000-4000-8000-000000000000", &dem.jeton);
        fs::write(chemin_reponse(d.path(), 12345), &bonne).unwrap();
        assert_eq!(
            lire_reponse(d.path(), 12345, &dem.jeton),
            Some(Reponse {
                resultat: ResultatReponse::Fermeture,
                causes: vec![]
            })
        );
        assert!(!chemin_reponse(d.path(), 12345).exists());
        // refus avec causes ; valeur inattendue = refus
        let refus = bonne.replace(
            "\"fermeture\",\"causes\":[]",
            "\"refus\",\"causes\":[\"1 document modifié\"]",
        );
        fs::write(chemin_reponse(d.path(), 12345), &refus).unwrap();
        let r = lire_reponse(d.path(), 12345, &dem.jeton).unwrap();
        assert_eq!(r.resultat, ResultatReponse::Refus);
        assert_eq!(r.causes, vec!["1 document modifié".to_string()]);
        fs::write(
            chemin_reponse(d.path(), 12345),
            bonne.replace("\"fermeture\"", "\"peut-etre\""),
        )
        .unwrap();
        assert_eq!(
            lire_reponse(d.path(), 12345, &dem.jeton).unwrap().resultat,
            ResultatReponse::Refus
        );
        // pas de réponse : None au bout du délai
        let t0 = Instant::now();
        assert_eq!(
            attendre_reponse(
                d.path(),
                12345,
                &dem.jeton,
                Duration::from_millis(200),
                Duration::from_millis(20)
            ),
            None
        );
        assert!(t0.elapsed() >= Duration::from_millis(200));
    }
}
