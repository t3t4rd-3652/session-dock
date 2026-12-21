//! Synchro VS Code → Zed des conversations Claude Code, dossier par dossier.
//!
//! But : quand un dossier s'ouvre dans Zed, sa barre des fils montre les conversations Claude Code qui
//! étaient ouvertes dans VS Code pour ce dossier, et pas les autres (comme VS Code rouvre ses onglets).
//! Zed 1.33 n'offre aucun moyen officiel : Session Dock écrit dans la base interne de Zed
//! (`<données de Zed>\db\0-stable\db.sqlite`, table `sidebar_threads`). Sources (tag `v1.33.0` de
//! zed-industries/zed) :
//! - la barre des fils affiche, pour un groupe de projet, les lignes **non archivées** dont
//!   `main_worktree_paths` ou `folder_paths` égale la liste des racines de l'espace de travail
//!   (`crates/sidebar/src/sidebar.rs:1842-1923`, filtre `!archived` dans
//!   `crates/agent_ui/src/thread_metadata_store.rs:679-713`), triées par `interacted_at`, sinon
//!   `updated_at`, décroissant (`sidebar.rs:2007-2011`, `:6095-6097`). La clé est
//!   `PathList::new(root_paths)` (`sidebar.rs:554-556`) : égalité de `PathBuf` (`util/src/path_list.rs:27-39`),
//!   donc lettre de lecteur indifférente mais casse des autres composants exacte. Les racines viennent de
//!   `canonicalize()` (`util/src/paths.rs:758-762`) sans préfixe `\\?\` (`util/src/paths.rs:244-251`) :
//!   voir [`chemin_zed`] et [`egal_zed`] ;
//! - le fil actif d'un espace est rouvert au démarrage s'il n'est pas archivé
//!   (`crates/agent_ui/src/agent_panel.rs:1432-1457`, magasin clé-valeur de Zed, jamais écrit ici) ;
//! - Zed charge toute la table **une fois** au démarrage dans un cache (`thread_metadata_store.rs:1384-1454`,
//!   `reload` `:715-746`), puis réécrit chaque ligne entière depuis ce cache à chaque changement
//!   (`:1715-1791`, `ON CONFLICT DO UPDATE SET … archived = excluded.archived`) : une écriture faite
//!   pendant que Zed tourne serait ignorée puis écrasée. D'où la règle : **écriture seulement quand aucun
//!   processus Zed ne tourne** ;
//! - une ligne illisible fait échouer toute la liste (`:1706-1708`, `?` sur les dates `:1951-1962`) et
//!   vide la barre : les lignes touchées sont relues et validées dans la transaction ([`valider`]) ;
//! - format d'une ligne importée (« Import Threads », `crates/agent_ui/src/thread_import.rs:855-889`,
//!   écrite par `save` `thread_metadata_store.rs:1715-1791`) : `thread_id` = UUID v4 en BLOB de 16 octets
//!   (`crates/sqlez/src/bindable.rs:360-371`), `agent_id` `claude-acp`, `title` jamais NULL (vide = titre
//!   par défaut), dates RFC 3339 (`to_rfc3339`), `folder_paths` et `main_worktree_paths` = le dossier,
//!   ordres `0` (`util/src/path_list.rs:120-139`), `archived` 1 ; le reste NULL. Constaté sur la base du
//!   poste après import : 867 lignes de ce format, toutes archivées.
//!
//! Règles (voir [`planifier`]) :
//! - session ouverte dans VS Code pour le dossier, ligne archivée → désarchivée ; ligne absente et
//!   transcription présente → insérée au format de l'import, non archivée ;
//! - ligne que Session Dock avait désarchivée ou insérée, et qui n'est plus ouverte dans VS Code →
//!   réarchivée. Seules ces lignes-là : un registre ([`NOM_REGISTRE`], dans les données de Session Dock)
//!   garde ce que Session Dock a fait. Si l'utilisateur a repris la ligne dans Zed (archivée, supprimée, ou
//!   `interacted_at` changé depuis), elle sort du registre pour toujours (« rendue »). Réarchivage
//!   seulement si l'état de VS Code du dossier a été lu ([`Cible::fiable`]) ;
//! - jamais un autre agent, jamais une ligne non archivée que Session Dock n'a pas désarchivée, jamais
//!   une ligne archivée déjà utilisée dans Zed (`interacted_at` non NULL : l'import le laisse NULL),
//!   jamais une suppression, jamais une autre colonne que `archived` sur une ligne existante.
//!
//! Garde-fous (voir [`synchroniser`]) : une synchro à la fois (verrou fichier), schéma exact (colonnes
//! et dernière migration), table entière lisible par Zed, sauvegarde horodatée des fichiers de la base
//! avant toute écriture (la première et les plus récentes gardées), une seule transaction `IMMEDIATE`,
//! contrôle « Zed fermé » (liste des processus lue) juste avant, relecture validée avant validation ;
//! idempotent.

use crate::atomique;
use chrono::{DateTime, SecondsFormat, Utc};
use rusqlite::{Connection, OpenFlags, TransactionBehavior, params};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashSet};
use std::fs;
use std::io;
use std::path::{Path, PathBuf};
use std::time::Duration;

/// Agent « Claude Agent » de Zed (claude-agent-acp).
pub const AGENT_CLAUDE: &str = "claude-acp";
/// Registre de ce que Session Dock a fait dans la base de Zed (dossier des données de Session Dock).
pub const NOM_REGISTRE: &str = "zed-synchro.json";
/// Sauvegardes de la base de Zed (dossier des données de Session Dock).
pub const DOSSIER_SAUVEGARDES: &str = "sauvegardes-zed";
/// Nombre de sauvegardes gardées (les plus récentes).
pub const SAUVEGARDES_GARDEES: usize = 8;
/// Dernière migration du domaine `ThreadMetadataDb` dans Zed 1.33.0 (12 migrations, étapes 0 à 11 :
/// `thread_metadata_store.rs:1582-1677`).
pub const DERNIERE_MIGRATION: i64 = 11;
/// Domaine des migrations de la table.
const DOMAINE: &str = "ThreadMetadataDb";
/// Attente maximale d'un verrou de la base.
const ATTENTE_VERROU: Duration = Duration::from_millis(2000);

/// Colonnes de `sidebar_threads` dans Zed 1.33.0, dans l'ordre : (nom, type, NOT NULL, clé primaire).
pub const COLONNES: [(&str, &str, bool, bool); 15] = [
    ("thread_id", "BLOB", true, true),
    ("session_id", "TEXT", false, false),
    ("agent_id", "TEXT", false, false),
    ("title", "TEXT", true, false),
    ("updated_at", "TEXT", true, false),
    ("created_at", "TEXT", false, false),
    ("folder_paths", "TEXT", false, false),
    ("folder_paths_order", "TEXT", false, false),
    ("archived", "INTEGER", false, false),
    ("main_worktree_paths", "TEXT", false, false),
    ("main_worktree_paths_order", "TEXT", false, false),
    ("remote_connection", "TEXT", false, false),
    ("interacted_at", "TEXT", false, false),
    ("title_override", "TEXT", false, false),
    ("delta_clones", "TEXT", false, false),
];

/// Base de Zed sous son dossier de données (`%LOCALAPPDATA%\Zed`, ou `--user-data-dir`) :
/// `db\0-stable\db.sqlite` (`crates/db/src/db.rs:139`, `:185-198`).
pub fn base_sous(donnees_zed: &Path) -> PathBuf {
    donnees_zed.join("db").join("0-stable").join("db.sqlite")
}

/// Chemin tel que Zed le voit : `canonicalize` puis sans préfixe `\\?\` (`\\?\UNC\` → `\\`). Dossier
/// absent ou non dossier : `None`.
pub fn chemin_zed(dossier: &str) -> Option<String> {
    let c = fs::canonicalize(dossier).ok()?;
    if !c.is_dir() {
        return None;
    }
    Some(simplifier(&c.to_string_lossy()))
}

/// Retire le préfixe de chemin étendu, comme `SanitizedPath` de Zed.
pub fn simplifier(s: &str) -> String {
    if let Some(r) = s.strip_prefix(r"\\?\UNC\") {
        return format!(r"\\{r}");
    }
    if let Some(r) = s.strip_prefix(r"\\?\")
        && r.as_bytes().get(1) == Some(&b':')
    {
        return r.to_string();
    }
    s.to_string()
}

/// Égalité de deux chemins au sens de Zed (égalité de `std::path::Path` sous Windows) : composants
/// séparés par `\` ou `/`, sans composant vide ni `.`, lettre de lecteur indifférente à la casse, le
/// reste exact.
pub fn egal_zed(a: &str, b: &str) -> bool {
    composants(a) == composants(b)
}

fn composants(p: &str) -> Vec<String> {
    let mut v: Vec<String> = p
        .split(['\\', '/'])
        .filter(|c| !c.is_empty() && *c != ".")
        .map(str::to_string)
        .collect();
    if let Some(premier) = v.first_mut()
        && premier.len() == 2
        && premier.as_bytes()[1] == b':'
    {
        *premier = premier.to_ascii_uppercase();
    }
    if p.starts_with("\\\\") || p.starts_with("//") {
        v.insert(0, "\\\\".into());
    }
    v
}

/// Ligne de `sidebar_threads`, colonnes utiles à la synchro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ligne {
    pub thread_id: Vec<u8>,
    pub session_id: Option<String>,
    pub agent_id: Option<String>,
    pub folder_paths: Option<String>,
    pub archived: bool,
    pub interacted_at: Option<String>,
}

/// Session que VS Code a ouverte pour le dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SessionVoulue {
    /// UUID en minuscules.
    pub id: String,
    /// Titre connu de Session Dock (ligne insérée seulement ; jamais journalisé).
    pub titre: Option<String>,
    /// Dernière activité (ordre d'affichage d'une ligne insérée).
    pub activite: Option<DateTime<Utc>>,
    /// Transcription présente sur le disque (`None` : session inconnue du catalogue).
    pub transcription: Option<bool>,
}

/// Un dossier à synchroniser.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Cible {
    /// Dossier tel que Zed le voit ([`chemin_zed`]).
    pub dossier: String,
    pub voulues: Vec<SessionVoulue>,
    /// Liste `voulues` complète : l'état de VS Code du dossier a été trouvé et lu. Sinon (illisible,
    /// verrouillé, espace introuvable, dossier disparu), rien n'est réarchivé pour ce dossier : une
    /// absence de la liste ne prouve pas qu'un onglet est fermé.
    pub fiable: bool,
}

/// Ligne désarchivée ou insérée par Session Dock.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Geree {
    /// `thread_id` en hexadécimal (32 caractères).
    pub thread_id: String,
    pub session_id: String,
    pub dossier: String,
    /// `desarchivee` ou `inseree`.
    pub action: String,
    /// `interacted_at` de la ligne juste après l'écriture : s'il change, l'utilisateur a repris le fil.
    pub interacted_at: Option<String>,
    pub le: String,
}

/// Session que Session Dock ne touche plus (l'utilisateur l'a reprise dans Zed).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rendue {
    pub session_id: String,
    pub raison: String,
    pub le: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct RegistreBase {
    pub geres: Vec<Geree>,
    pub rendus: Vec<Rendue>,
}

/// Registre : une section par base de Zed (clé : chemin de la base en minuscules).
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Registre {
    pub version: u32,
    pub bases: BTreeMap<String, RegistreBase>,
}

pub fn cle_base(base: &Path) -> String {
    base.to_string_lossy().to_lowercase()
}

/// Lecture du registre ; absent : vide ; illisible : erreur (rien n'est écrit sans lui).
pub fn lire_registre(chemin: &Path) -> Result<Registre, String> {
    match fs::read(chemin) {
        Ok(b) => serde_json::from_slice(&b)
            .map_err(|e| format!("registre de la synchro Zed illisible ({e})")),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(Registre {
            version: 1,
            ..Default::default()
        }),
        Err(e) => Err(format!("registre de la synchro Zed illisible ({e})")),
    }
}

pub fn ecrire_registre(chemin: &Path, r: &Registre) -> io::Result<()> {
    let json = serde_json::to_vec_pretty(r).map_err(io::Error::other)?;
    atomique::ecrire_atomique(chemin, &json).map(|_| ())
}

fn hex(b: &[u8]) -> String {
    b.iter().map(|x| format!("{x:02x}")).collect()
}

/// Opération sur la base de Zed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Operation {
    Desarchiver {
        thread_id: Vec<u8>,
        session_id: String,
        dossier: String,
    },
    Inserer {
        thread_id: Vec<u8>,
        session_id: String,
        dossier: String,
        titre: String,
        updated_at: String,
    },
    Rearchiver {
        thread_id: Vec<u8>,
        session_id: String,
    },
}

/// Pourquoi une session voulue n'est pas touchée.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub enum Ecart {
    /// Ligne déjà non archivée (par l'utilisateur ou par une synchro précédente).
    DejaVisible,
    /// L'utilisateur a repris la session dans Zed : Session Dock ne la touche plus.
    Rendue,
    /// La ligne de Zed vise un autre dossier (ou une autre casse que celle du disque).
    AutreDossier,
    /// La ligne appartient à un autre agent, ou plusieurs lignes portent la session.
    AutreAgent,
    /// Absente de Zed et transcription absente ou inconnue : rien à rouvrir.
    SansTranscription,
    /// Archivée et déjà utilisée dans Zed (`interacted_at` renseigné ; l'import le laisse toujours
    /// NULL, `thread_import.rs:881`) : archivée par l'utilisateur, jamais désarchivée.
    ArchiveeParVous,
}

impl Ecart {
    pub fn libelle(&self) -> &'static str {
        match self {
            Ecart::DejaVisible => "déjà visibles",
            Ecart::Rendue => "gérées dans Zed par vous",
            Ecart::ArchiveeParVous => "utilisées puis archivées dans Zed par vous",
            Ecart::AutreDossier => "rangées sous un autre dossier dans Zed",
            Ecart::AutreAgent => "portées par un autre agent",
            Ecart::SansTranscription => "sans transcription",
        }
    }
}

/// Ce que la synchro fera.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Plan {
    pub operations: Vec<Operation>,
    /// Sessions à sortir du registre pour toujours (reprises par l'utilisateur).
    pub rendre: Vec<Rendue>,
    /// Lignes à oublier sans plus (session remplacée).
    pub oublier: Vec<String>,
    /// Sessions voulues non touchées, par raison.
    pub ecarts: BTreeMap<Ecart, usize>,
    /// Sessions ouvertes dans VS Code pour les cibles.
    pub voulues: usize,
    /// Lignes gérées qui seraient réarchivées, laissées telles quelles faute d'état de VS Code fiable.
    pub non_rangees: usize,
    /// Cibles dont l'état de VS Code n'a pas pu être lu ([`Cible::fiable`] faux).
    pub sources_incompletes: usize,
}

impl Plan {
    pub fn compter(&self) -> (usize, usize, usize) {
        let mut d = 0;
        let mut i = 0;
        let mut r = 0;
        for o in &self.operations {
            match o {
                Operation::Desarchiver { .. } => d += 1,
                Operation::Inserer { .. } => i += 1,
                Operation::Rearchiver { .. } => r += 1,
            }
        }
        (d, i, r)
    }

    pub fn registre_change(&self) -> bool {
        !self.rendre.is_empty() || !self.oublier.is_empty()
    }
}

/// Date au format de Zed (`DateTime<Utc>::to_rfc3339`).
pub fn date_zed(t: DateTime<Utc>) -> String {
    t.to_rfc3339_opts(SecondsFormat::AutoSi, false)
}

/// Plan de la synchro des `cibles`, d'après les lignes de la base et le registre de cette base.
pub fn planifier(
    lignes: &[Ligne],
    cibles: &[Cible],
    reg: &RegistreBase,
    maintenant: DateTime<Utc>,
) -> Plan {
    let le = date_zed(maintenant);
    let mut plan = Plan::default();
    let rendus: HashSet<&str> = reg.rendus.iter().map(|r| r.session_id.as_str()).collect();
    let par_thread = |h: &str| lignes.iter().find(|l| hex(&l.thread_id) == h);
    let mut rendues_ici: HashSet<String> = HashSet::new();
    plan.sources_incompletes = cibles.iter().filter(|c| !c.fiable).count();

    // 1. Lignes déjà gérées des dossiers visés : reprises par l'utilisateur, ou plus ouvertes dans VS Code.
    for g in &reg.geres {
        let Some(c) = cibles.iter().find(|c| egal_zed(&c.dossier, &g.dossier)) else {
            continue;
        };
        let voulue = c.voulues.iter().any(|v| v.id == g.session_id);
        let rendre = |raison: &str, plan: &mut Plan, rendues_ici: &mut HashSet<String>| {
            plan.rendre.push(Rendue {
                session_id: g.session_id.clone(),
                raison: raison.into(),
                le: le.clone(),
            });
            rendues_ici.insert(g.session_id.clone());
        };
        match par_thread(&g.thread_id) {
            None => rendre("fil supprimé dans Zed", &mut plan, &mut rendues_ici),
            Some(l) if l.session_id.as_deref() != Some(g.session_id.as_str()) => {
                plan.oublier.push(g.thread_id.clone())
            }
            Some(l) if l.archived => rendre("fil archivé dans Zed", &mut plan, &mut rendues_ici),
            Some(l) if l.interacted_at != g.interacted_at => {
                rendre("fil utilisé dans Zed", &mut plan, &mut rendues_ici)
            }
            // état de VS Code illisible ou introuvable : l'absence ne prouve pas la fermeture
            Some(_) if !voulue && !c.fiable => plan.non_rangees += 1,
            Some(l) if !voulue => plan.operations.push(Operation::Rearchiver {
                thread_id: l.thread_id.clone(),
                session_id: g.session_id.clone(),
            }),
            Some(_) => {}
        }
    }

    // 2. Sessions ouvertes dans VS Code.
    let geres: HashSet<&str> = reg.geres.iter().map(|g| g.session_id.as_str()).collect();
    let mut vues: HashSet<&str> = HashSet::new();
    for c in cibles {
        for v in &c.voulues {
            if !vues.insert(v.id.as_str()) {
                continue;
            }
            plan.voulues += 1;
            let ecart = |e: Ecart, plan: &mut Plan| *plan.ecarts.entry(e).or_insert(0) += 1;
            if rendus.contains(v.id.as_str()) || rendues_ici.contains(&v.id) {
                ecart(Ecart::Rendue, &mut plan);
                continue;
            }
            let portees: Vec<&Ligne> = lignes
                .iter()
                .filter(|l| l.session_id.as_deref() == Some(v.id.as_str()))
                .collect();
            match portees.as_slice() {
                [] => match v.transcription {
                    Some(true) => plan.operations.push(Operation::Inserer {
                        thread_id: uuid::Uuid::new_v4().as_bytes().to_vec(),
                        session_id: v.id.clone(),
                        dossier: c.dossier.clone(),
                        titre: v.titre.clone().unwrap_or_default(),
                        updated_at: date_zed(v.activite.unwrap_or(maintenant)),
                    }),
                    _ => ecart(Ecart::SansTranscription, &mut plan),
                },
                [l] if l.agent_id.as_deref() != Some(AGENT_CLAUDE) => {
                    ecart(Ecart::AutreAgent, &mut plan)
                }
                [l] if !l
                    .folder_paths
                    .as_deref()
                    .is_some_and(|f| egal_zed(f, &c.dossier)) =>
                {
                    ecart(Ecart::AutreDossier, &mut plan)
                }
                [l] if !l.archived => ecart(Ecart::DejaVisible, &mut plan),
                // déjà traitée au point 1 (archivée par l'utilisateur) : jamais deux opérations
                [_] if geres.contains(v.id.as_str()) => ecart(Ecart::Rendue, &mut plan),
                // déjà utilisée dans Zed puis archivée : c'est l'utilisateur qui l'a rangée
                [l] if l.interacted_at.is_some() => ecart(Ecart::ArchiveeParVous, &mut plan),
                [_] if v.transcription == Some(false) => ecart(Ecart::SansTranscription, &mut plan),
                [l] => plan.operations.push(Operation::Desarchiver {
                    thread_id: l.thread_id.clone(),
                    session_id: v.id.clone(),
                    dossier: c.dossier.clone(),
                }),
                _ => ecart(Ecart::AutreAgent, &mut plan),
            }
        }
    }
    plan
}

/// Ouverture sans création (un mauvais chemin ne crée jamais de base vide).
fn ouvrir(base: &Path, ecriture: bool) -> Result<Connection, String> {
    let drapeaux = if ecriture {
        OpenFlags::SQLITE_OPEN_READ_WRITE
    } else {
        OpenFlags::SQLITE_OPEN_READ_ONLY
    } | OpenFlags::SQLITE_OPEN_NO_MUTEX;
    let c = Connection::open_with_flags(base, drapeaux)
        .map_err(|e| format!("base de Zed illisible ({e})"))?;
    c.busy_timeout(ATTENTE_VERROU)
        .map_err(|e| format!("base de Zed illisible ({e})"))?;
    Ok(c)
}

/// Schéma exact de Zed 1.33.0, sinon refus (une autre version de Zed pourrait lire autrement).
pub fn verifier_schema(c: &Connection) -> Result<(), String> {
    let mut st = c
        .prepare("SELECT name, type, \"notnull\", pk FROM pragma_table_info('sidebar_threads')")
        .map_err(|e| format!("schéma illisible ({e})"))?;
    let colonnes: Vec<(String, String, bool, bool)> = st
        .query_map([], |r| {
            Ok((
                r.get::<_, String>(0)?,
                r.get::<_, String>(1)?,
                r.get::<_, i64>(2)? != 0,
                r.get::<_, i64>(3)? != 0,
            ))
        })
        .and_then(|it| it.collect())
        .map_err(|e| format!("schéma illisible ({e})"))?;
    let attendues: Vec<(String, String, bool, bool)> = COLONNES
        .iter()
        .map(|(n, t, nn, pk)| (n.to_string(), t.to_string(), *nn, *pk))
        .collect();
    if colonnes != attendues {
        return Err(if colonnes.is_empty() {
            "table des fils absente de la base de Zed".into()
        } else {
            "colonnes de la table des fils inattendues (autre version de Zed ?)".into()
        });
    }
    let etape: Option<i64> = c
        .query_row(
            "SELECT max(step) FROM migrations WHERE domain = ?1",
            [DOMAINE],
            |r| r.get(0),
        )
        .map_err(|e| format!("migrations illisibles ({e})"))?;
    if etape != Some(DERNIERE_MIGRATION) {
        return Err(format!(
            "migration de la table des fils inattendue ({}, attendu {DERNIERE_MIGRATION} : autre version de Zed ?)",
            etape
                .map(|e| e.to_string())
                .unwrap_or_else(|| "aucune".into())
        ));
    }
    Ok(())
}

pub fn lire_lignes(c: &Connection) -> Result<Vec<Ligne>, String> {
    let mut st = c
        .prepare(
            "SELECT thread_id, session_id, agent_id, folder_paths, archived, interacted_at \
             FROM sidebar_threads",
        )
        .map_err(|e| format!("fils illisibles ({e})"))?;
    st.query_map([], |r| {
        Ok(Ligne {
            thread_id: r.get(0)?,
            session_id: r.get(1)?,
            agent_id: r.get(2)?,
            folder_paths: r.get(3)?,
            archived: r.get::<_, Option<i64>>(4)?.unwrap_or(0) != 0,
            interacted_at: r.get(5)?,
        })
    })
    .and_then(|it| it.collect())
    .map_err(|e| format!("fils illisibles ({e})"))
}

/// Une ligne touchée, relue : telle que Zed la lira sans échec (`thread_metadata_store.rs:1925-2002`).
fn valider(c: &Connection, thread_id: &[u8], archivee: bool) -> Result<(), String> {
    type Colonnes = (
        Vec<u8>,
        Option<String>,
        String,
        String,
        Option<String>,
        Option<String>,
        Option<i64>,
        Option<String>,
    );
    let (tid, agent, _titre, maj, cree, interagi, archived, distante): Colonnes = c
        .query_row(
            "SELECT thread_id, agent_id, title, updated_at, created_at, interacted_at, archived, \
             remote_connection FROM sidebar_threads WHERE thread_id = ?1",
            [thread_id],
            |r| {
                Ok((
                    r.get(0)?,
                    r.get(1)?,
                    r.get(2)?,
                    r.get(3)?,
                    r.get(4)?,
                    r.get(5)?,
                    r.get(6)?,
                    r.get(7)?,
                ))
            },
        )
        .map_err(|e| format!("ligne écrite introuvable à la relecture ({e})"))?;
    let date = |s: &str| DateTime::parse_from_rfc3339(s).is_ok();
    if tid.len() != 16
        || agent.as_deref() != Some(AGENT_CLAUDE)
        || !date(&maj)
        || !cree.as_deref().is_none_or(date)
        || !interagi.as_deref().is_none_or(date)
        || archived != Some(i64::from(archivee))
        || distante.is_some()
    {
        return Err("ligne écrite invalide à la relecture : annulée".into());
    }
    Ok(())
}

/// Nombre de lignes de **toute** la table que Zed ne pourrait pas lire. Une seule suffit pour que
/// `list()` échoue (sans filtre : toutes les lignes, `thread_metadata_store.rs:1691-1707`) et que la
/// barre des fils reste vide : `thread_id` lu en `Uuid` de 16 octets exactement (`:1927`,
/// `sqlez/src/bindable.rs:63-69` et `:366-369`), dates RFC 3339 (`:1951-1962`), `remote_connection`
/// JSON (`:1964-1968`) d'un `RemoteConnectionOptions`, enum à étiquette externe
/// (`remote/src/remote_client.rs:1407-1414`) : objet d'une seule clé `Ssh`, `Wsl` ou `Docker` (le
/// contenu de la variante n'est pas contrôlé). Les chemins et `delta_clones` sont lus sans échec
/// (`:207-231`).
/// `remote_connection` que Zed désérialiserait : objet d'une seule clé `Ssh`, `Wsl` ou `Docker`.
fn connexion_lisible(j: &str) -> bool {
    match serde_json::from_str::<serde_json::Value>(j) {
        Ok(serde_json::Value::Object(o)) => {
            o.len() == 1
                && o.keys()
                    .all(|k| matches!(k.as_str(), "Ssh" | "Wsl" | "Docker"))
        }
        _ => false,
    }
}

pub fn illisibles_par_zed(c: &Connection) -> Result<usize, String> {
    let mut st = c
        .prepare(
            "SELECT thread_id, updated_at, created_at, interacted_at, remote_connection \
             FROM sidebar_threads",
        )
        .map_err(|e| format!("fils illisibles ({e})"))?;
    let date = |s: &str| DateTime::parse_from_rfc3339(s).is_ok();
    let mut n = 0;
    let mut lignes = st.query([]).map_err(|e| format!("fils illisibles ({e})"))?;
    while let Some(r) = lignes
        .next()
        .map_err(|e| format!("fils illisibles ({e})"))?
    {
        let tid = r.get::<_, Vec<u8>>(0).ok();
        let maj = r.get::<_, String>(1).ok();
        let cree = r.get::<_, Option<String>>(2).ok();
        let interagi = r.get::<_, Option<String>>(3).ok();
        let distante = r.get::<_, Option<String>>(4).ok();
        let lisible = tid.is_some_and(|t| t.len() == 16)
            && maj.as_deref().is_some_and(date)
            && cree.is_some_and(|d| d.as_deref().is_none_or(date))
            && interagi.is_some_and(|d| d.as_deref().is_none_or(date))
            && distante.is_some_and(|j| j.as_deref().is_none_or(connexion_lisible));
        if !lisible {
            n += 1;
        }
    }
    Ok(n)
}

/// Refus si une ligne existante est illisible par Zed : la synchro ne réparerait rien.
fn table_lisible(c: &Connection) -> Result<(), String> {
    match illisibles_par_zed(c)? {
        0 => Ok(()),
        n => Err(format!(
            "{n} fil(s) de la base de Zed déjà illisible(s) par Zed (date ou identifiant invalide) : \
             sa barre des fils ne peut pas s'afficher ; rien n'est écrit"
        )),
    }
}

/// Applique le plan dans la transaction : chaque opération touche exactement une ligne, puis chaque
/// ligne touchée est relue et validée. Rend l'`interacted_at` de chaque ligne désarchivée ou insérée.
pub fn appliquer(
    tx: &rusqlite::Transaction<'_>,
    plan: &Plan,
) -> Result<Vec<Option<String>>, String> {
    let avant: i64 = tx
        .query_row("SELECT count(*) FROM sidebar_threads", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    let mut inserees = 0;
    let mut interactions = Vec::new();
    let une = |n: usize, quoi: &str| -> Result<(), String> {
        if n == 1 {
            Ok(())
        } else {
            Err(format!(
                "{quoi} : {n} ligne(s) au lieu d'une, rien n'est écrit"
            ))
        }
    };
    for o in &plan.operations {
        match o {
            Operation::Desarchiver {
                thread_id,
                session_id,
                ..
            } => {
                let n = tx
                    .execute(
                        "UPDATE sidebar_threads SET archived = 0 WHERE thread_id = ?1 \
                         AND session_id = ?2 AND agent_id = ?3 AND archived = 1",
                        params![thread_id, session_id, AGENT_CLAUDE],
                    )
                    .map_err(|e| e.to_string())?;
                une(n, "désarchivage")?;
                valider(tx, thread_id, false)?;
            }
            Operation::Rearchiver {
                thread_id,
                session_id,
            } => {
                let n = tx
                    .execute(
                        "UPDATE sidebar_threads SET archived = 1 WHERE thread_id = ?1 \
                         AND session_id = ?2 AND agent_id = ?3 AND archived = 0",
                        params![thread_id, session_id, AGENT_CLAUDE],
                    )
                    .map_err(|e| e.to_string())?;
                une(n, "réarchivage")?;
                valider(tx, thread_id, true)?;
            }
            Operation::Inserer {
                thread_id,
                session_id,
                dossier,
                titre,
                updated_at,
            } => {
                let deja: i64 = tx
                    .query_row(
                        "SELECT count(*) FROM sidebar_threads WHERE session_id = ?1",
                        [session_id],
                        |r| r.get(0),
                    )
                    .map_err(|e| e.to_string())?;
                if deja != 0 {
                    return Err("insertion : la session est déjà dans Zed, rien n'est écrit".into());
                }
                let n = tx
                    .execute(
                        "INSERT INTO sidebar_threads(thread_id, session_id, agent_id, title, \
                         updated_at, created_at, folder_paths, folder_paths_order, archived, \
                         main_worktree_paths, main_worktree_paths_order, remote_connection, \
                         interacted_at, title_override, delta_clones) \
                         VALUES (?1, ?2, ?3, ?4, ?5, NULL, ?6, '0', 0, ?6, '0', NULL, NULL, NULL, NULL)",
                        params![thread_id, session_id, AGENT_CLAUDE, titre, updated_at, dossier],
                    )
                    .map_err(|e| e.to_string())?;
                une(n, "insertion")?;
                valider(tx, thread_id, false)?;
                inserees += 1;
            }
        }
        if let Operation::Desarchiver { thread_id, .. } | Operation::Inserer { thread_id, .. } = o {
            let ia: Option<String> = tx
                .query_row(
                    "SELECT interacted_at FROM sidebar_threads WHERE thread_id = ?1",
                    [thread_id],
                    |r| r.get(0),
                )
                .map_err(|e| e.to_string())?;
            interactions.push(ia);
        }
    }
    let apres: i64 = tx
        .query_row("SELECT count(*) FROM sidebar_threads", [], |r| r.get(0))
        .map_err(|e| e.to_string())?;
    if apres != avant + inserees {
        return Err("nombre de fils inattendu après écriture : annulée".into());
    }
    Ok(interactions)
}

/// Copie horodatée des fichiers de la base (`db.sqlite`, `-wal`, `-shm` présents), puis rotation.
/// À faire **avant** toute ouverture de la base en écriture.
pub fn sauvegarder(base: &Path, dossier: &Path, maintenant: DateTime<Utc>) -> io::Result<PathBuf> {
    let d = dossier.join(maintenant.format("%Y%m%d-%H%M%S-%3f").to_string());
    fs::create_dir_all(&d)?;
    let nom = base
        .file_name()
        .ok_or_else(|| io::Error::other("nom de base invalide"))?
        .to_string_lossy()
        .into_owned();
    for suffixe in ["", "-wal", "-shm"] {
        let src = base.with_file_name(format!("{nom}{suffixe}"));
        if src.is_file() {
            fs::copy(&src, d.join(format!("{nom}{suffixe}")))?;
        } else if suffixe.is_empty() {
            return Err(io::Error::new(io::ErrorKind::NotFound, "base absente"));
        }
    }
    rotation(dossier, SAUVEGARDES_GARDEES)?;
    Ok(d)
}

/// Nom d'une sauvegarde : `AAAAMMJJ-HHMMSS-mmm`.
fn est_nom_sauvegarde(n: &str) -> bool {
    let b = n.as_bytes();
    b.len() == 19
        && b.iter().enumerate().all(|(i, c)| match i {
            8 | 15 => *c == b'-',
            _ => c.is_ascii_digit(),
        })
}

/// Garde la toute première sauvegarde (l'état d'avant la première synchro) et les `garder` plus
/// récentes ; supprime les autres par leur chemin exact (seuls les dossiers au nom de sauvegarde sont
/// visés).
pub fn rotation(dossier: &Path, garder: usize) -> io::Result<()> {
    let mut noms: Vec<String> = fs::read_dir(dossier)?
        .flatten()
        .filter(|e| e.path().is_dir())
        .filter_map(|e| e.file_name().to_str().map(str::to_string))
        .filter(|n| est_nom_sauvegarde(n))
        .collect();
    noms.sort();
    if noms.len() > garder + 1 {
        let fin = noms.len() - garder;
        for vieux in &noms[1..fin] {
            fs::remove_dir_all(dossier.join(vieux))?;
        }
    }
    Ok(())
}

/// Issue d'une synchro.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueSynchro {
    /// Base modifiée (une transaction validée).
    Ecrite,
    /// Rien à changer dans la base.
    AJour,
    /// Plan seul, rien écrit (`--simulation`).
    Simulation,
    /// Un processus Zed tourne : rien écrit.
    ZedOuvert,
    /// Refus motivé, rien écrit (base absente, schéma inattendu, registre illisible).
    Refus(String),
    /// Échec pendant l'écriture : transaction annulée (base inchangée).
    Echec(String),
}

impl IssueSynchro {
    pub fn code(&self) -> &'static str {
        match self {
            IssueSynchro::Ecrite => "zed-synchro-ecrite",
            IssueSynchro::AJour => "zed-synchro-a-jour",
            IssueSynchro::Simulation => "zed-synchro-simulation",
            IssueSynchro::ZedOuvert => "zed-synchro-zed-ouvert",
            IssueSynchro::Refus(_) => "zed-synchro-refus",
            IssueSynchro::Echec(_) => "zed-synchro-echec",
        }
    }
}

/// Compte rendu d'une synchro : compteurs seulement (jamais de titre).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RapportSynchro {
    pub issue: IssueSynchro,
    pub voulues: usize,
    pub desarchivees: usize,
    pub inserees: usize,
    pub rearchivees: usize,
    pub ecarts: BTreeMap<Ecart, usize>,
    pub rendues: usize,
    /// Lignes gérées laissées affichées faute d'état de VS Code fiable ([`Cible::fiable`]).
    pub non_rangees: usize,
    /// Dossiers dont l'état de VS Code est illisible ou introuvable.
    pub sources_incompletes: usize,
    pub sauvegarde: Option<PathBuf>,
}

impl RapportSynchro {
    pub fn depuis(issue: IssueSynchro, plan: Option<&Plan>) -> RapportSynchro {
        let (d, i, r) = plan.map(Plan::compter).unwrap_or_default();
        RapportSynchro {
            issue,
            voulues: plan.map(|p| p.voulues).unwrap_or(0),
            desarchivees: d,
            inserees: i,
            rearchivees: r,
            ecarts: plan.map(|p| p.ecarts.clone()).unwrap_or_default(),
            rendues: plan.map(|p| p.rendre.len()).unwrap_or(0),
            non_rangees: plan.map(|p| p.non_rangees).unwrap_or(0),
            sources_incompletes: plan.map(|p| p.sources_incompletes).unwrap_or(0),
            sauvegarde: None,
        }
    }

    /// Phrase pour l'utilisateur (compteurs seulement).
    pub fn message(&self) -> String {
        let n = |k: usize, un: &str, plusieurs: &str| {
            format!("{k} {}", if k > 1 { plusieurs } else { un })
        };
        let changements = || {
            let mut v = Vec::new();
            if self.desarchivees + self.inserees > 0 {
                v.push(format!(
                    "{} de VS Code",
                    n(
                        self.desarchivees + self.inserees,
                        "conversation affichée",
                        "conversations affichées"
                    )
                ));
            }
            if self.rearchivees > 0 {
                v.push(n(
                    self.rearchivees,
                    "fermée dans VS Code rangée",
                    "fermées dans VS Code rangées",
                ));
            }
            v.join(", ")
        };
        let ecarts = || {
            self.ecarts
                .iter()
                .filter(|(e, _)| **e != Ecart::DejaVisible)
                .map(|(e, k)| format!("{k} {}", e.libelle()))
                .collect::<Vec<_>>()
                .join(", ")
        };
        let avec_ecarts = |s: String| {
            let e = ecarts();
            let s = if e.is_empty() {
                s
            } else {
                format!("{s} ({e})")
            };
            // état de VS Code illisible ou introuvable : rien n'a été rangé pour ces dossiers
            if self.non_rangees > 0 {
                format!(
                    "{s} ; {} non rangée(s) : état de VS Code illisible ou introuvable",
                    self.non_rangees
                )
            } else {
                s
            }
        };
        match &self.issue {
            IssueSynchro::Ecrite => avec_ecarts(format!("Zed : {}", changements())),
            // des fils gérés seraient rangés si l'état de VS Code avait pu être lu
            IssueSynchro::AJour if self.voulues == 0 && self.non_rangees > 0 => {
                avec_ecarts("Zed : rien n'est rangé".into())
            }
            IssueSynchro::AJour if self.voulues == 0 => {
                "Zed : aucune conversation ouverte dans VS Code pour ce dossier".into()
            }
            IssueSynchro::AJour => avec_ecarts(format!(
                "Zed : déjà à jour ({} ouverte(s) dans VS Code)",
                self.voulues
            )),
            IssueSynchro::Simulation => {
                let c = changements();
                avec_ecarts(format!(
                    "simulation, rien écrit : {}",
                    if c.is_empty() {
                        "rien à changer".into()
                    } else {
                        c
                    }
                ))
            }
            IssueSynchro::ZedOuvert => {
                "Zed était déjà ouvert : sa liste de conversations n'a pas été \
                 modifiée (fermez Zed, puis rouvrez le dossier depuis Session Dock)"
                    .into()
            }
            IssueSynchro::Refus(m) => format!("synchro Zed refusée : {m}"),
            IssueSynchro::Echec(m) => format!("synchro Zed annulée, base de Zed inchangée : {m}"),
        }
    }
}

/// Paramètres d'une synchro.
pub struct Parametres<'a> {
    /// `db.sqlite` de Zed.
    pub base: &'a Path,
    /// Données de Session Dock (registre et sauvegardes).
    pub donnees: &'a Path,
    pub simulation: bool,
    /// Un processus Zed tourne-t-il ? (consulté avant la sauvegarde et juste avant d'écrire ;
    /// `None` : liste des processus illisible, donc écriture refusée)
    pub zed_tourne: &'a dyn Fn() -> Option<bool>,
    pub maintenant: DateTime<Utc>,
    /// Attente maximale du verrou de la synchro (une autre synchro en cours : interface, CLI).
    pub attente_verrou: Duration,
}

/// Liste des processus illisible : impossible de savoir si Zed est fermé, donc rien n'est écrit.
const PROCESSUS_ILLISIBLES: &str =
    "liste des processus illisible : Zed est peut-être ouvert, rien n'est écrit";

/// Verrou de la synchro (dans les données de Session Dock) : deux synchros (interface et ligne de
/// commande) ne lisent ni n'écrivent jamais le registre et la base en même temps.
pub const NOM_VERROU: &str = "zed-synchro.verrou";

/// Verrou tenu tant que la valeur vit. Sous Windows : fichier ouvert sans partage (`share_mode(0)`),
/// que le système libère avec le processus (jamais de verrou orphelin à reprendre).
pub struct Verrou {
    _f: fs::File,
    #[cfg(not(windows))]
    chemin: PathBuf,
}

#[cfg(not(windows))]
impl Drop for Verrou {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.chemin);
    }
}

/// Prend le verrou, en réessayant toutes les 100 ms pendant au plus `attente`.
pub fn verrouiller(donnees: &Path, attente: Duration) -> Result<Verrou, String> {
    fs::create_dir_all(donnees).map_err(|e| format!("données de Session Dock ({e})"))?;
    let chemin = donnees.join(NOM_VERROU);
    let t0 = std::time::Instant::now();
    loop {
        #[cfg(windows)]
        let essai = {
            use std::os::windows::fs::OpenOptionsExt;
            fs::OpenOptions::new()
                .read(true)
                .write(true)
                .create(true)
                .truncate(false)
                .share_mode(0)
                .open(&chemin)
        };
        #[cfg(not(windows))]
        let essai = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&chemin);
        match essai {
            Ok(f) => {
                return Ok(Verrou {
                    _f: f,
                    #[cfg(not(windows))]
                    chemin,
                });
            }
            Err(_) if t0.elapsed() < attente => std::thread::sleep(Duration::from_millis(100)),
            Err(e) => {
                return Err(format!(
                    "une autre synchro Zed est en cours (verrou {NOM_VERROU} : {e})"
                ));
            }
        }
    }
}

fn appliquer_au_registre(
    reg: &mut RegistreBase,
    plan: &Plan,
    interactions: &[Option<String>],
    le: &str,
) {
    let mut ia = interactions.iter();
    for o in &plan.operations {
        match o {
            Operation::Desarchiver {
                thread_id,
                session_id,
                dossier,
            }
            | Operation::Inserer {
                thread_id,
                session_id,
                dossier,
                ..
            } => reg.geres.push(Geree {
                thread_id: hex(thread_id),
                session_id: session_id.clone(),
                dossier: dossier.clone(),
                action: if matches!(o, Operation::Inserer { .. }) {
                    "inseree".into()
                } else {
                    "desarchivee".into()
                },
                interacted_at: ia.next().cloned().flatten(),
                le: le.into(),
            }),
            Operation::Rearchiver { thread_id, .. } => {
                let h = hex(thread_id);
                reg.geres.retain(|g| g.thread_id != h);
            }
        }
    }
    retirer_du_registre(reg, plan);
}

/// Sorties du registre : rendues (pour toujours) et oubliées.
fn retirer_du_registre(reg: &mut RegistreBase, plan: &Plan) {
    for r in &plan.rendre {
        reg.geres.retain(|g| g.session_id != r.session_id);
        if !reg.rendus.iter().any(|x| x.session_id == r.session_id) {
            reg.rendus.push(r.clone());
        }
    }
    reg.geres.retain(|g| !plan.oublier.contains(&g.thread_id));
}

/// Synchro des `cibles` dans la base `p.base`.
///
/// 0. Verrou de la synchro ([`verrouiller`]), tenu jusqu'à la fin.
/// 1. Base et registre lus, schéma contrôlé, toute la table relue comme Zed la lit ([`illisibles_par_zed`] :
///    une ligne illisible → refus), plan établi en lecture seule (Zed peut tourner).
/// 2. Rien à changer, simulation, Zed ouvert ou liste des processus illisible : rien n'est écrit dans
///    la base (le registre note seulement les fils repris par l'utilisateur, sauf en simulation).
/// 3. Sinon : sauvegarde des fichiers de la base, Zed toujours fermé, transaction `IMMEDIATE`,
///    schéma et table recontrôlés, lignes relues, plan refait, opérations appliquées et relues,
///    validation, puis registre écrit.
pub fn synchroniser(p: &Parametres<'_>, cibles: &[Cible]) -> RapportSynchro {
    // registre et base lus puis écrits sous le même verrou, du début à la fin
    let verrou = match verrouiller(p.donnees, p.attente_verrou) {
        Ok(v) => v,
        Err(e) => return RapportSynchro::depuis(IssueSynchro::Refus(e), None),
    };
    synchroniser_sous_verrou(p, cibles, &verrou)
}

/// Comme [`synchroniser`], le verrou déjà pris par l'appelant : il a choisi les `cibles` d'après le
/// registre lu sous ce même verrou ([`dossiers_geres`]).
pub fn synchroniser_sous_verrou(
    p: &Parametres<'_>,
    cibles: &[Cible],
    _verrou: &Verrou,
) -> RapportSynchro {
    let chemin_reg = p.donnees.join(NOM_REGISTRE);
    let mut registre = match lire_registre(&chemin_reg) {
        Ok(r) => r,
        Err(e) => return RapportSynchro::depuis(IssueSynchro::Refus(e), None),
    };
    if !p.base.is_file() {
        return RapportSynchro::depuis(
            IssueSynchro::Refus("base de Zed introuvable (Zed jamais lancé ?)".into()),
            None,
        );
    }
    let cle = cle_base(p.base);
    let le = date_zed(p.maintenant);
    let lecture = ouvrir(p.base, false).and_then(|c| {
        verifier_schema(&c)?;
        table_lisible(&c)?;
        lire_lignes(&c)
    });
    let lignes = match lecture {
        Ok(l) => l,
        Err(e) => return RapportSynchro::depuis(IssueSynchro::Refus(e), None),
    };
    let reg_base = registre.bases.get(&cle).cloned().unwrap_or_default();
    let plan = planifier(&lignes, cibles, &reg_base, p.maintenant);
    let noter_rendus = |registre: &mut Registre, plan: &Plan| -> Result<(), String> {
        if !plan.registre_change() {
            return Ok(());
        }
        retirer_du_registre(registre.bases.entry(cle.clone()).or_default(), plan);
        registre.version = 1;
        ecrire_registre(&chemin_reg, registre).map_err(|e| format!("registre non enregistré ({e})"))
    };
    if p.simulation {
        return RapportSynchro::depuis(IssueSynchro::Simulation, Some(&plan));
    }
    if plan.operations.is_empty() {
        let issue = match noter_rendus(&mut registre, &plan) {
            Ok(()) => IssueSynchro::AJour,
            Err(e) => IssueSynchro::Echec(e),
        };
        return RapportSynchro::depuis(issue, Some(&plan));
    }
    match (p.zed_tourne)() {
        Some(false) => {}
        Some(true) => {
            let _ = noter_rendus(&mut registre, &plan);
            return RapportSynchro::depuis(IssueSynchro::ZedOuvert, Some(&plan));
        }
        None => {
            return RapportSynchro::depuis(
                IssueSynchro::Refus(PROCESSUS_ILLISIBLES.into()),
                Some(&plan),
            );
        }
    }
    let sauvegarde = match sauvegarder(p.base, &p.donnees.join(DOSSIER_SAUVEGARDES), p.maintenant) {
        Ok(d) => d,
        Err(e) => {
            return RapportSynchro::depuis(
                IssueSynchro::Refus(format!("sauvegarde de la base de Zed impossible ({e})")),
                Some(&plan),
            );
        }
    };
    let echec = |m: String, plan: &Plan| {
        let mut r = RapportSynchro::depuis(IssueSynchro::Echec(m), Some(plan));
        r.sauvegarde = Some(sauvegarde.clone());
        r
    };
    let tourne = (p.zed_tourne)();
    if tourne != Some(false) {
        let issue = match tourne {
            Some(true) => IssueSynchro::ZedOuvert,
            _ => IssueSynchro::Refus(PROCESSUS_ILLISIBLES.into()),
        };
        let mut r = RapportSynchro::depuis(issue, Some(&plan));
        r.sauvegarde = Some(sauvegarde.clone());
        return r;
    }
    let mut c = match ouvrir(p.base, true) {
        Ok(c) => c,
        Err(e) => return echec(e, &plan),
    };
    let ecrit = (|| -> Result<(Plan, Vec<Option<String>>), String> {
        let tx = c
            .transaction_with_behavior(TransactionBehavior::Immediate)
            .map_err(|e| format!("base de Zed occupée ({e})"))?;
        verifier_schema(&tx)?;
        table_lisible(&tx)?;
        let lignes = lire_lignes(&tx)?;
        let plan = planifier(&lignes, cibles, &reg_base, p.maintenant);
        let interactions = appliquer(&tx, &plan)?;
        tx.commit().map_err(|e| e.to_string())?;
        Ok((plan, interactions))
    })();
    drop(c);
    let (plan, interactions) = match ecrit {
        Ok(x) => x,
        Err(e) => return echec(e, &plan),
    };
    appliquer_au_registre(
        registre.bases.entry(cle).or_default(),
        &plan,
        &interactions,
        &le,
    );
    registre.version = 1;
    let mut r = RapportSynchro::depuis(IssueSynchro::Ecrite, Some(&plan));
    r.sauvegarde = Some(sauvegarde);
    if let Err(e) = ecrire_registre(&chemin_reg, &registre) {
        // base écrite, registre non : ces lignes ne seront jamais réarchivées (repli prudent)
        r.issue = IssueSynchro::Echec(format!(
            "base de Zed écrite mais registre non enregistré ({e}) : ces conversations resteront affichées"
        ));
    }
    r
}

/// Dossiers que le registre gère pour une base (pour une synchro de tous les dossiers).
pub fn dossiers_geres(donnees: &Path, base: &Path) -> Vec<String> {
    let mut v: Vec<String> = Vec::new();
    if let Ok(r) = lire_registre(&donnees.join(NOM_REGISTRE))
        && let Some(b) = r.bases.get(&cle_base(base))
    {
        for g in &b.geres {
            if !v.iter().any(|d| egal_zed(d, &g.dossier)) {
                v.push(g.dossier.clone());
            }
        }
    }
    v
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Schéma de Zed 1.33.0 : migrations du domaine `ThreadMetadataDb` rejouées telles quelles
    /// (`crates/agent_ui/src/thread_metadata_store.rs:1582-1677`), plus la table `migrations` de sqlez.
    const MIGRATIONS_ZED: [&str; 12] = [
        "CREATE TABLE IF NOT EXISTS sidebar_threads(session_id TEXT PRIMARY KEY, agent_id TEXT, title TEXT NOT NULL, updated_at TEXT NOT NULL, created_at TEXT, folder_paths TEXT, folder_paths_order TEXT) STRICT;",
        "ALTER TABLE sidebar_threads ADD COLUMN archived INTEGER DEFAULT 0;",
        "ALTER TABLE sidebar_threads ADD COLUMN main_worktree_paths TEXT;",
        "ALTER TABLE sidebar_threads ADD COLUMN main_worktree_paths_order TEXT;",
        "CREATE TABLE IF NOT EXISTS archived_git_worktrees(id INTEGER PRIMARY KEY, worktree_path TEXT NOT NULL, main_repo_path TEXT NOT NULL, branch_name TEXT, staged_commit_hash TEXT, unstaged_commit_hash TEXT, original_commit_hash TEXT) STRICT; CREATE TABLE IF NOT EXISTS thread_archived_worktrees(session_id TEXT NOT NULL, archived_worktree_id INTEGER NOT NULL REFERENCES archived_git_worktrees(id), PRIMARY KEY (session_id, archived_worktree_id)) STRICT;",
        "ALTER TABLE sidebar_threads ADD COLUMN remote_connection TEXT;",
        "ALTER TABLE sidebar_threads ADD COLUMN thread_id BLOB;",
        "UPDATE sidebar_threads SET thread_id = randomblob(16) WHERE thread_id IS NULL; CREATE TABLE thread_archived_worktrees_v2(thread_id BLOB NOT NULL, archived_worktree_id INTEGER NOT NULL REFERENCES archived_git_worktrees(id), PRIMARY KEY (thread_id, archived_worktree_id)) STRICT; INSERT INTO thread_archived_worktrees_v2(thread_id, archived_worktree_id) SELECT s.thread_id, t.archived_worktree_id FROM thread_archived_worktrees t JOIN sidebar_threads s ON s.session_id = t.session_id; DROP TABLE thread_archived_worktrees; ALTER TABLE thread_archived_worktrees_v2 RENAME TO thread_archived_worktrees; CREATE TABLE sidebar_threads_v2(thread_id BLOB PRIMARY KEY, session_id TEXT, agent_id TEXT, title TEXT NOT NULL, updated_at TEXT NOT NULL, created_at TEXT, folder_paths TEXT, folder_paths_order TEXT, archived INTEGER DEFAULT 0, main_worktree_paths TEXT, main_worktree_paths_order TEXT, remote_connection TEXT) STRICT; INSERT INTO sidebar_threads_v2(thread_id, session_id, agent_id, title, updated_at, created_at, folder_paths, folder_paths_order, archived, main_worktree_paths, main_worktree_paths_order, remote_connection) SELECT thread_id, session_id, agent_id, title, updated_at, created_at, folder_paths, folder_paths_order, archived, main_worktree_paths, main_worktree_paths_order, remote_connection FROM sidebar_threads; DROP TABLE sidebar_threads; ALTER TABLE sidebar_threads_v2 RENAME TO sidebar_threads;",
        "DELETE FROM thread_archived_worktrees WHERE thread_id IN (SELECT thread_id FROM sidebar_threads WHERE session_id IS NULL); DELETE FROM sidebar_threads WHERE session_id IS NULL; DELETE FROM archived_git_worktrees WHERE id NOT IN (SELECT archived_worktree_id FROM thread_archived_worktrees);",
        "ALTER TABLE sidebar_threads ADD COLUMN interacted_at TEXT;",
        "ALTER TABLE sidebar_threads ADD COLUMN title_override TEXT;",
        "ALTER TABLE sidebar_threads ADD COLUMN delta_clones TEXT;",
    ];

    /// Dossiers et identifiants fictifs.
    const D1: &str = "D:\\Projets\\demo";
    const D2: &str = "D:\\Projets\\autre";
    const S1: &str = "00000000-0000-4000-8000-000000000001";
    const S2: &str = "00000000-0000-4000-8000-000000000002";
    const S3: &str = "00000000-0000-4000-8000-000000000003";
    const S4: &str = "00000000-0000-4000-8000-000000000004";
    const S5: &str = "00000000-0000-4000-8000-000000000005";

    fn maintenant() -> DateTime<Utc> {
        DateTime::parse_from_rfc3339("2026-12-01T10:00:00Z")
            .unwrap()
            .with_timezone(&Utc)
    }

    /// Base au schéma de Zed, en mode WAL comme celle de Zed (`crates/db/src/db.rs:131`).
    fn base_zed(chemin: &Path) -> Connection {
        let c = Connection::open(chemin).unwrap();
        c.pragma_update(None, "journal_mode", "WAL").unwrap();
        c.execute_batch("CREATE TABLE migrations (domain TEXT, step INTEGER, migration TEXT);")
            .unwrap();
        for (i, m) in MIGRATIONS_ZED.iter().enumerate() {
            c.execute_batch(m).unwrap();
            c.execute(
                "INSERT INTO migrations(domain, step, migration) VALUES (?1, ?2, ?3)",
                params![DOMAINE, i as i64, m],
            )
            .unwrap();
        }
        c
    }

    /// Ligne au format de l'import de Zed (`thread_import.rs:873-885`).
    fn importer(c: &Connection, n: u8, session: &str, agent: &str, dossier: &str, archive: bool) {
        let mut tid = [0u8; 16];
        tid[15] = n;
        c.execute(
            "INSERT INTO sidebar_threads(thread_id, session_id, agent_id, title, updated_at, created_at, \
             folder_paths, folder_paths_order, archived, main_worktree_paths, main_worktree_paths_order) \
             VALUES (?1, ?2, ?3, 'Titre fictif', '2026-11-30T12:00:00.123+00:00', NULL, ?4, '0', ?5, ?4, '0')",
            params![tid.to_vec(), session, agent, dossier, archive as i64],
        )
        .unwrap();
    }

    fn voulue(id: &str, transcription: Option<bool>) -> SessionVoulue {
        SessionVoulue {
            id: id.into(),
            titre: Some("Titre fictif inséré".into()),
            activite: Some(maintenant() - chrono::Duration::hours(1)),
            transcription,
        }
    }

    fn cible(dossier: &str, ids: &[&str]) -> Cible {
        Cible {
            dossier: dossier.into(),
            voulues: ids.iter().map(|i| voulue(i, Some(true))).collect(),
            fiable: true,
        }
    }

    struct Banc {
        _t: tempfile::TempDir,
        base: PathBuf,
        donnees: PathBuf,
    }

    fn banc() -> Banc {
        let t = tempfile::tempdir().unwrap();
        let base = base_sous(&t.path().join("zed"));
        fs::create_dir_all(base.parent().unwrap()).unwrap();
        let c = base_zed(&base);
        importer(&c, 1, S1, AGENT_CLAUDE, D1, true);
        importer(&c, 2, S2, AGENT_CLAUDE, "d:\\Projets\\demo", true); // lecteur en minuscule
        importer(&c, 3, S3, AGENT_CLAUDE, D2, true);
        importer(&c, 4, S4, "antigravity-acp", D1, true);
        drop(c);
        let donnees = t.path().join("donnees");
        Banc {
            base,
            donnees,
            _t: t,
        }
    }

    fn synchro(b: &Banc, cibles: &[Cible], zed: bool) -> RapportSynchro {
        synchro_avec(b, cibles, Some(zed))
    }

    /// `tourne` : réponse du contrôle des processus (`None` : liste illisible).
    fn synchro_avec(b: &Banc, cibles: &[Cible], tourne: Option<bool>) -> RapportSynchro {
        let tourne = move || tourne;
        synchroniser(
            &Parametres {
                base: &b.base,
                donnees: &b.donnees,
                simulation: false,
                zed_tourne: &tourne,
                maintenant: maintenant(),
                attente_verrou: Duration::from_millis(300),
            },
            cibles,
        )
    }

    /// (session, archivée) de toutes les lignes, triées.
    fn etat(b: &Banc) -> Vec<(String, String, bool)> {
        let c = Connection::open(&b.base).unwrap();
        let mut v: Vec<(String, String, bool)> = c
            .prepare("SELECT session_id, agent_id, archived FROM sidebar_threads")
            .unwrap()
            .query_map([], |r| Ok((r.get(0)?, r.get(1)?, r.get::<_, i64>(2)? != 0)))
            .unwrap()
            .collect::<Result<_, _>>()
            .unwrap();
        v.sort();
        v
    }

    fn archivee(b: &Banc, s: &str) -> bool {
        etat(b).iter().find(|x| x.0 == s).unwrap().2
    }

    #[test]
    fn egalite_des_chemins_comme_zed() {
        assert!(egal_zed("d:\\Projets\\demo", "D:\\Projets\\demo\\"));
        assert!(egal_zed("D:/Projets/demo", "D:\\Projets\\.\\demo"));
        assert!(!egal_zed("D:\\projets\\demo", "D:\\Projets\\demo"));
        assert!(!egal_zed("\\\\srv\\p\\x", "D:\\p\\x"));
        assert!(egal_zed("\\\\srv\\p\\x", "\\\\srv\\p\\x\\"));
        // même verdict que std::path::Path sous Windows, dont Zed se sert
        #[cfg(windows)]
        for (a, b) in [
            ("d:\\Projets\\demo", "D:\\Projets\\demo"),
            ("D:\\projets\\demo", "D:\\Projets\\demo"),
            ("D:\\Projets\\demo\\", "D:\\Projets\\demo"),
            ("D:/Projets/demo", "D:\\Projets\\demo"),
        ] {
            assert_eq!(egal_zed(a, b), Path::new(a) == Path::new(b), "{a} {b}");
        }
        assert_eq!(simplifier("\\\\?\\D:\\x"), "D:\\x");
        assert_eq!(simplifier("\\\\?\\UNC\\srv\\p"), "\\\\srv\\p");
        assert_eq!(simplifier("D:\\x"), "D:\\x");
    }

    #[test]
    fn chemin_zed_canonique() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("Projet");
        fs::create_dir_all(&d).unwrap();
        let z = chemin_zed(&d.to_string_lossy()).unwrap();
        assert!(!z.starts_with("\\\\?\\"), "{z}");
        assert!(z.ends_with("Projet"), "{z}");
        assert!(chemin_zed(&t.path().join("absent").to_string_lossy()).is_none());
    }

    #[test]
    fn schema_exact_sinon_refus() {
        let t = tempfile::tempdir().unwrap();
        let c = base_zed(&t.path().join("db.sqlite"));
        assert_eq!(verifier_schema(&c), Ok(()));
        // une migration de plus (autre version de Zed) : refus
        c.execute(
            "INSERT INTO migrations(domain, step, migration) VALUES (?1, 12, 'x')",
            [DOMAINE],
        )
        .unwrap();
        assert!(verifier_schema(&c).unwrap_err().contains("migration"));
        // une colonne de plus : refus
        let c = base_zed(&t.path().join("db2.sqlite"));
        c.execute_batch("ALTER TABLE sidebar_threads ADD COLUMN nouveau TEXT;")
            .unwrap();
        assert!(verifier_schema(&c).unwrap_err().contains("colonnes"));
        // table absente
        let c = Connection::open(t.path().join("db3.sqlite")).unwrap();
        assert!(verifier_schema(&c).unwrap_err().contains("absente"));
    }

    #[test]
    fn desarchive_les_ouvertes_du_dossier_seulement() {
        let b = banc();
        let r = synchro(&b, &[cible(D1, &[S1, S2])], false);
        assert_eq!(r.issue, IssueSynchro::Ecrite, "{}", r.message());
        assert_eq!((r.desarchivees, r.inserees, r.rearchivees), (2, 0, 0));
        assert!(!archivee(&b, S1) && !archivee(&b, S2));
        // autre dossier et autre agent intacts
        assert!(archivee(&b, S3) && archivee(&b, S4));
        // sauvegarde des fichiers avant écriture
        let s = r.sauvegarde.unwrap();
        assert!(s.join("db.sqlite").is_file());
        // idempotent : second passage, rien à faire, aucune nouvelle sauvegarde
        let r2 = synchro(&b, &[cible(D1, &[S1, S2])], false);
        assert_eq!(r2.issue, IssueSynchro::AJour);
        assert_eq!(r2.ecarts.get(&Ecart::DejaVisible), Some(&2));
        assert_eq!(
            fs::read_dir(b.donnees.join(DOSSIER_SAUVEGARDES))
                .unwrap()
                .count(),
            1
        );
    }

    #[test]
    fn rearchive_seulement_ce_que_le_dock_a_desarchive() {
        let b = banc();
        // l'utilisateur a lui-même désarchivé S3 dans Zed (dossier D2)
        Connection::open(&b.base)
            .unwrap()
            .execute(
                "UPDATE sidebar_threads SET archived = 0 WHERE session_id = ?1",
                [S3],
            )
            .unwrap();
        synchro(&b, &[cible(D1, &[S1, S2])], false);
        // S2 fermée dans VS Code : réarchivée ; S1 reste
        let r = synchro(&b, &[cible(D1, &[S1]), cible(D2, &[])], false);
        assert_eq!(r.issue, IssueSynchro::Ecrite);
        assert_eq!(r.rearchivees, 1);
        assert!(!archivee(&b, S1) && archivee(&b, S2));
        // S3, gérée par l'utilisateur, jamais touchée même si fermée dans VS Code
        assert!(!archivee(&b, S3));
        // une synchro d'un autre dossier ne réarchive pas S1
        let r = synchro(&b, &[cible(D2, &[])], false);
        assert_eq!(r.issue, IssueSynchro::AJour);
        assert!(!archivee(&b, S1));
    }

    #[test]
    fn insere_au_format_de_l_import() {
        let b = banc();
        let mut c = cible(D1, &[S5]);
        c.voulues
            .push(voulue("00000000-0000-4000-8000-000000000006", Some(false)));
        c.voulues
            .push(voulue("00000000-0000-4000-8000-000000000007", None));
        let r = synchro(&b, &[c], false);
        assert_eq!(r.issue, IssueSynchro::Ecrite);
        assert_eq!(r.inserees, 1);
        assert_eq!(r.ecarts.get(&Ecart::SansTranscription), Some(&2));
        let c = Connection::open(&b.base).unwrap();
        use rusqlite::types::Value as V;
        let v: Vec<V> = c
            .query_row(
                "SELECT thread_id, agent_id, title, updated_at, created_at, folder_paths, \
                 folder_paths_order, main_worktree_paths, main_worktree_paths_order, archived, \
                 remote_connection, interacted_at, title_override, delta_clones \
                 FROM sidebar_threads WHERE session_id = ?1",
                [S5],
                |r| (0..14).map(|i| r.get::<_, V>(i)).collect(),
            )
            .unwrap();
        let texte = |s: &str| V::Text(s.into());
        let V::Blob(tid) = &v[0] else {
            panic!("thread_id doit être un BLOB : {:?}", v[0])
        };
        assert_eq!(tid.len(), 16);
        assert_eq!(uuid::Uuid::from_slice(tid).unwrap().get_version_num(), 4);
        assert_eq!(v[1], texte(AGENT_CLAUDE));
        assert_eq!(v[2], texte("Titre fictif inséré"));
        assert_eq!(v[3], texte("2026-12-01T09:00:00+00:00"));
        assert!(DateTime::parse_from_rfc3339("2026-12-01T09:00:00+00:00").is_ok());
        assert_eq!(v[4], V::Null);
        assert_eq!(&v[5..9], &[texte(D1), texte("0"), texte(D1), texte("0")]);
        assert_eq!(v[9], V::Integer(0));
        assert_eq!(&v[10..14], &[V::Null, V::Null, V::Null, V::Null]);
        // fermée dans VS Code : réarchivée, jamais supprimée
        let r = synchro(&b, &[cible(D1, &[])], false);
        assert_eq!(r.rearchivees, 1);
        assert!(archivee(&b, S5));
        assert_eq!(etat(&b).len(), 5);
    }

    #[test]
    fn zed_ouvert_rien_ecrit() {
        let b = banc();
        let avant = fs::read(&b.base).unwrap();
        let r = synchro(&b, &[cible(D1, &[S1])], true);
        assert_eq!(r.issue, IssueSynchro::ZedOuvert);
        assert!(r.message().contains("fermez Zed"));
        assert!(archivee(&b, S1));
        assert_eq!(fs::read(&b.base).unwrap(), avant);
        assert!(!b.donnees.join(DOSSIER_SAUVEGARDES).exists());
    }

    #[test]
    fn simulation_rien_ecrit() {
        let b = banc();
        let r = synchroniser(
            &Parametres {
                base: &b.base,
                donnees: &b.donnees,
                simulation: true,
                zed_tourne: &|| Some(false),
                maintenant: maintenant(),
                attente_verrou: Duration::from_millis(300),
            },
            &[cible(D1, &[S1, S5])],
        );
        assert_eq!(r.issue, IssueSynchro::Simulation);
        assert_eq!((r.desarchivees, r.inserees), (1, 1));
        assert!(archivee(&b, S1));
        assert_eq!(etat(&b).len(), 4);
        assert!(!b.donnees.join(NOM_REGISTRE).exists());
    }

    #[test]
    fn reprise_par_l_utilisateur_respectee() {
        let b = banc();
        synchro(&b, &[cible(D1, &[S1, S2])], false);
        let c = Connection::open(&b.base).unwrap();
        // S1 archivée par l'utilisateur dans Zed ; S2 utilisée dans Zed
        c.execute(
            "UPDATE sidebar_threads SET archived = 1 WHERE session_id = ?1",
            [S1],
        )
        .unwrap();
        c.execute(
            "UPDATE sidebar_threads SET interacted_at = '2026-12-01T09:30:00+00:00' WHERE session_id = ?1",
            [S2],
        )
        .unwrap();
        drop(c);
        // toujours ouvertes dans VS Code : S1 n'est pas redésarchivée
        let r = synchro(&b, &[cible(D1, &[S1, S2])], false);
        assert_eq!(r.issue, IssueSynchro::AJour, "{}", r.message());
        assert!(archivee(&b, S1));
        // fermées dans VS Code : S2 n'est pas réarchivée (rendue)
        let r = synchro(&b, &[cible(D1, &[])], false);
        assert_eq!(r.issue, IssueSynchro::AJour);
        assert!(!archivee(&b, S2));
        let reg = lire_registre(&b.donnees.join(NOM_REGISTRE)).unwrap();
        let rb = reg.bases.get(&cle_base(&b.base)).unwrap();
        assert!(rb.geres.is_empty());
        assert_eq!(rb.rendus.len(), 2);
        // fil supprimé dans Zed : jamais réinséré
        let b = banc();
        synchro(&b, &[cible(D1, &[S1])], false);
        Connection::open(&b.base)
            .unwrap()
            .execute("DELETE FROM sidebar_threads WHERE session_id = ?1", [S1])
            .unwrap();
        let r = synchro(&b, &[cible(D1, &[S1])], false);
        assert_eq!(r.inserees, 0);
        assert_eq!(r.ecarts.get(&Ecart::Rendue), Some(&1));
    }

    #[test]
    fn autre_dossier_ou_casse_differente_non_touche() {
        let b = banc();
        // S3 est rangée sous D2 dans Zed, mais son onglet est dans la fenêtre de D1
        let r = synchro(
            &b,
            &[cible("D:\\projets\\DEMO", &[S1]), cible(D1, &[S3])],
            false,
        );
        assert_eq!(r.ecarts.get(&Ecart::AutreDossier), Some(&2));
        assert!(archivee(&b, S1) && archivee(&b, S3));
    }

    #[test]
    fn ligne_invalide_annule_tout() {
        let b = banc();
        let avant = etat(&b);
        // une ligne visée porte une date que Zed ne lirait pas
        let mut c = Connection::open(&b.base).unwrap();
        c.execute(
            "UPDATE sidebar_threads SET updated_at = 'pas une date' WHERE session_id = ?1",
            [S1],
        )
        .unwrap();
        // par la synchro : refus avant toute écriture (table illisible par Zed)
        let r = synchro(&b, &[cible(D1, &[S1, S2])], false);
        assert!(
            matches!(&r.issue, IssueSynchro::Refus(m) if m.contains("illisible")),
            "{r:?}"
        );
        // au cœur de l'écriture (défense en profondeur) : la relecture d'une ligne touchée échoue et
        // la transaction entière est annulée, S2 comprise
        let lignes = lire_lignes(&c).unwrap();
        let plan = planifier(
            &lignes,
            &[cible(D1, &[S2, S1])],
            &RegistreBase::default(),
            maintenant(),
        );
        assert_eq!(plan.compter(), (2, 0, 0));
        let tx = c.transaction().unwrap();
        let e = appliquer(&tx, &plan).unwrap_err();
        assert!(e.contains("annulée"), "{e}");
        drop(tx);
        drop(c);
        let mut apres = etat(&b);
        apres.sort();
        assert_eq!(apres, avant);
        assert!(!b.donnees.join(NOM_REGISTRE).exists());
    }

    #[test]
    fn base_absente_ou_schema_inconnu_refus() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("absente").join("db.sqlite");
        let r = synchroniser(
            &Parametres {
                base: &base,
                donnees: t.path(),
                simulation: false,
                zed_tourne: &|| Some(false),
                maintenant: maintenant(),
                attente_verrou: Duration::from_millis(300),
            },
            &[cible(D1, &[S1])],
        );
        assert!(matches!(r.issue, IssueSynchro::Refus(_)));
        assert!(!base.exists(), "aucune base créée");
        let b = banc();
        Connection::open(&b.base)
            .unwrap()
            .execute_batch("ALTER TABLE sidebar_threads ADD COLUMN nouveau TEXT;")
            .unwrap();
        let r = synchro(&b, &[cible(D1, &[S1])], false);
        assert!(matches!(r.issue, IssueSynchro::Refus(_)));
        assert!(archivee(&b, S1));
    }

    #[test]
    fn rotation_des_sauvegardes() {
        let t = tempfile::tempdir().unwrap();
        let base = t.path().join("db.sqlite");
        fs::write(&base, b"x").unwrap();
        fs::write(t.path().join("db.sqlite-wal"), b"w").unwrap();
        let dossier = t.path().join("s");
        for i in 0..(SAUVEGARDES_GARDEES + 3) {
            sauvegarder(
                &base,
                &dossier,
                maintenant() + chrono::Duration::seconds(i as i64),
            )
            .unwrap();
        }
        // un dossier étranger n'est jamais supprimé
        fs::create_dir_all(dossier.join("autre")).unwrap();
        rotation(&dossier, SAUVEGARDES_GARDEES).unwrap();
        let mut noms: Vec<String> = fs::read_dir(&dossier)
            .unwrap()
            .flatten()
            .map(|e| e.file_name().to_string_lossy().into_owned())
            .collect();
        noms.sort();
        // la toute première (état d'avant la première synchro), les 8 dernières, et le dossier étranger
        assert_eq!(noms.len(), 1 + SAUVEGARDES_GARDEES + 1);
        assert!(noms.contains(&"autre".to_string()));
        assert_eq!(noms[0], "20261201-100000-000");
        assert_eq!(noms[1], "20261201-100003-000");
        assert!(dossier.join(&noms[1]).join("db.sqlite-wal").is_file());
    }

    #[test]
    fn archivee_apres_usage_dans_zed_jamais_desarchivee() {
        let b = banc();
        // S1 utilisée dans Zed puis archivée par l'utilisateur (l'import laisse interacted_at à NULL)
        Connection::open(&b.base)
            .unwrap()
            .execute(
                "UPDATE sidebar_threads SET interacted_at = '2026-11-30T13:00:00+00:00' WHERE session_id = ?1",
                [S1],
            )
            .unwrap();
        let r = synchro(&b, &[cible(D1, &[S1, S2])], false);
        assert_eq!(r.issue, IssueSynchro::Ecrite);
        assert_eq!(r.desarchivees, 1, "seule S2, importée, est désarchivée");
        assert_eq!(r.ecarts.get(&Ecart::ArchiveeParVous), Some(&1));
        assert!(archivee(&b, S1) && !archivee(&b, S2));
        assert!(
            r.message().contains("archivées dans Zed par vous"),
            "{}",
            r.message()
        );
    }

    #[test]
    fn etat_vscode_illisible_rien_rearchive() {
        let b = banc();
        synchro(&b, &[cible(D1, &[S1, S2])], false);
        // état de VS Code du dossier illisible (ou espace introuvable) : liste vide mais non fiable
        let mut c = cible(D1, &[]);
        c.fiable = false;
        let r = synchro(&b, &[c.clone()], false);
        assert_eq!(r.issue, IssueSynchro::AJour, "{}", r.message());
        assert_eq!((r.rearchivees, r.non_rangees), (0, 2));
        assert!(!archivee(&b, S1) && !archivee(&b, S2));
        assert!(
            r.message().contains("illisible ou introuvable"),
            "{}",
            r.message()
        );
        // une session vivante reste affichable même sans état lisible ; le reste n'est pas rangé
        c.voulues.push(voulue(S1, Some(true)));
        let r = synchro(&b, &[c], false);
        assert_eq!((r.rearchivees, r.non_rangees), (0, 1));
        // état relu : rangement normal
        let r = synchro(&b, &[cible(D1, &[])], false);
        assert_eq!(r.rearchivees, 2);
    }

    #[test]
    fn connexion_distante_forme_de_zed() {
        for ok in [
            r#"{"Ssh":{"host":"h"}}"#,
            r#"{"Wsl":{"distro_name":"d"}}"#,
            r#"{"Docker":{}}"#,
        ] {
            assert!(connexion_lisible(ok), "{ok}");
        }
        for ko in [
            "{}",
            "{",
            "null",
            "[]",
            r#""Ssh""#,
            r#"{"Mock":{}}"#,
            r#"{"Ssh":{},"Wsl":{}}"#,
        ] {
            assert!(!connexion_lisible(ko), "{ko}");
        }
    }

    #[test]
    fn ligne_illisible_ailleurs_refus_sans_ecrire() {
        let b = banc();
        // ligne d'un autre dossier, non visée, que Zed ne lirait pas : toute la barre serait vide
        Connection::open(&b.base)
            .unwrap()
            .execute(
                "UPDATE sidebar_threads SET updated_at = 'pas une date' WHERE session_id = ?1",
                [S3],
            )
            .unwrap();
        let r = synchro(&b, &[cible(D1, &[S1])], false);
        assert!(
            matches!(&r.issue, IssueSynchro::Refus(m) if m.contains("illisible")),
            "{r:?}"
        );
        assert!(archivee(&b, S1));
        assert!(!b.donnees.join(DOSSIER_SAUVEGARDES).exists());
        // identifiant de 15 octets : illisible aussi
        let c = Connection::open(&b.base).unwrap();
        c.execute(
            "UPDATE sidebar_threads SET updated_at = '2026-11-30T12:00:00+00:00' WHERE session_id = ?1",
            [S3],
        )
        .unwrap();
        assert_eq!(illisibles_par_zed(&c), Ok(0));
        c.execute(
            "UPDATE sidebar_threads SET thread_id = zeroblob(15) WHERE session_id = ?1",
            [S3],
        )
        .unwrap();
        assert_eq!(illisibles_par_zed(&c), Ok(1));
    }

    #[test]
    fn deux_synchros_jamais_en_meme_temps() {
        let b = banc();
        let tenu = verrouiller(&b.donnees, Duration::from_millis(100)).unwrap();
        let r = synchro(&b, &[cible(D1, &[S1])], false);
        assert!(
            matches!(&r.issue, IssueSynchro::Refus(m) if m.contains("en cours")),
            "{r:?}"
        );
        assert!(archivee(&b, S1));
        drop(tenu);
        let r = synchro(&b, &[cible(D1, &[S1])], false);
        assert_eq!(r.issue, IssueSynchro::Ecrite);
    }

    #[test]
    fn processus_illisibles_rien_ecrit() {
        let b = banc();
        let avant = fs::read(&b.base).unwrap();
        let r = synchro_avec(&b, &[cible(D1, &[S1])], None);
        assert!(
            matches!(&r.issue, IssueSynchro::Refus(m) if m.contains("processus")),
            "{r:?}"
        );
        assert!(archivee(&b, S1));
        assert_eq!(fs::read(&b.base).unwrap(), avant);
        assert!(!b.donnees.join(DOSSIER_SAUVEGARDES).exists());
    }

    #[test]
    fn message_sans_titre() {
        let b = banc();
        let r = synchro(&b, &[cible(D1, &[S1, S5])], false);
        let m = r.message();
        assert!(m.contains("2 conversations affichées"), "{m}");
        assert!(!m.contains("Titre fictif"));
    }
}
