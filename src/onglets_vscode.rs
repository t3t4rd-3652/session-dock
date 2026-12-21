//! Onglets Claude Code que VS Code rouvrirait pour un dossier (lecture seule).
//!
//! Source : l'état que VS Code garde pour chaque espace de travail, sous
//! `<user-data-dir>\User\workspaceStorage\<empreinte>\` (`%APPDATA%\Code\User\workspaceStorage` par défaut) :
//! - `workspace.json` : `{"folder": "file:///d%3A/…"}` pour un dossier ; `{"workspace": …}` désigne un
//!   espace multi-racine (`.code-workspace`), ignoré et compté ; une URI autre que `file:` (distante) aussi ;
//! - `state.vscdb` (SQLite, table `ItemTable(key, value)`), clé `memento/workbench.parts.editor` : la
//!   disposition des éditeurs que VS Code restaure à la réouverture du dossier. Un onglet Claude Code y est
//!   un éditeur `workbench.editors.webviewInput` dont la valeur (JSON en texte) porte
//!   `"viewType": "mainThreadWebview-claudeVSCodePanel"` et `"state"`, lui-même un JSON en texte qui
//!   contient `"sessionID"` (l'UUID de la session de Claude Code).
//!
//! Format non documenté, constaté le 2026-12-21 sur ce poste (105 espaces, 71 onglets Claude, journal
//! SQLite `delete`) : tout écart (JSON illisible, identifiant non UUID) écarte l'onglet sans deviner.
//! La vue `claudeVSCodeSidebarSecondary` (barre latérale secondaire, clé `memento/webviewView.…`) n'est
//! pas un onglet : elle n'est pas lue.
//!
//! VS Code écrit cet état par intervalles et à la fermeture : quand VS Code est ouvert, l'appelant y
//! ajoute les sessions vivantes de ses fenêtres (`restauration_vscode::depuis_vue`). Plusieurs empreintes
//! peuvent viser le même dossier (dossier recréé, lettre de lecteur en majuscule ou non) : la plus récente
//! (date de `state.vscdb`) est celle que VS Code utilise, les autres sont ignorées.
//!
//! Lecture : `SQLITE_OPEN_READ_ONLY` sans création, délai d'attente court ; jamais d'écriture, jamais
//! `immutable=1` (une écriture de VS Code en cours serait lue à moitié).

use crate::chemins;
use crate::lien::est_uuid;
use rusqlite::{Connection, OpenFlags, OptionalExtension};
use serde_json::Value;
use std::collections::HashMap;
use std::fs;
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Clé de la disposition des éditeurs dans `state.vscdb`.
pub const CLE_EDITEURS: &str = "memento/workbench.parts.editor";
/// Éditeur d'une vue web (l'onglet Claude Code en est une).
pub const EDITEUR_WEBVIEW: &str = "workbench.editors.webviewInput";
/// Type de vue web des onglets Claude Code.
pub const VUE_CLAUDE: &str = "mainThreadWebview-claudeVSCodePanel";
/// Attente maximale d'un verrou posé par VS Code pendant une écriture.
const ATTENTE_VERROU: Duration = Duration::from_millis(1000);

/// Dossier local désigné par une URI `file:` de VS Code : `file:///d%3A/A/b` → `d:\A\b`,
/// `file://serveur/partage/x` → `\\serveur\partage\x`. Autre schéma ou encodage invalide : `None`.
pub fn dossier_de_uri(uri: &str) -> Option<String> {
    let reste = uri.strip_prefix("file://")?;
    let texte = decoder_pourcent(reste)?;
    let chemin = match texte.strip_prefix('/') {
        // file:///d:/… : chemin à lettre de lecteur
        Some(local) => {
            let b = local.as_bytes();
            if b.len() < 2 || !b[0].is_ascii_alphabetic() || b[1] != b':' {
                return None;
            }
            local.replace('/', "\\")
        }
        // file://serveur/partage/… : partage réseau
        None if !texte.is_empty() => format!("\\\\{}", texte.replace('/', "\\")),
        None => return None,
    };
    if chemin.chars().any(char::is_control) {
        return None;
    }
    Some(chemins::normaliser(&chemin))
}

/// `%XX` → octet ; le résultat doit être de l'UTF-8 valide.
fn decoder_pourcent(s: &str) -> Option<String> {
    let b = s.as_bytes();
    let mut v = Vec::with_capacity(b.len());
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'%' {
            let h = s.get(i + 1..i + 3)?;
            v.push(u8::from_str_radix(h, 16).ok()?);
            i += 3;
        } else {
            v.push(b[i]);
            i += 1;
        }
    }
    String::from_utf8(v).ok()
}

/// Onglets Claude Code d'une disposition d'éditeurs.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Editeurs {
    /// Sessions, en minuscules, sans doublon, dans l'ordre de la disposition.
    pub sessions: Vec<String>,
    /// Onglets Claude dont l'état ne se lit pas (JSON invalide, identifiant non UUID).
    pub illisibles: usize,
    /// Onglets Claude sans conversation enregistrée (onglet neuf : pas d'état, ou état sans
    /// `sessionID`) : rien à afficher dans Zed.
    pub sans_session: usize,
}

/// Onglets Claude Code d'une disposition d'éditeurs (valeur de [`CLE_EDITEURS`]).
pub fn sessions_des_editeurs(json: &str) -> Result<Editeurs, String> {
    let v: Value =
        serde_json::from_str(json).map_err(|_| "disposition des éditeurs illisible".to_string())?;
    let mut r = Editeurs::default();
    parcourir(&v, &mut |editeur| match onglet_claude(editeur) {
        Some(OngletClaude::Session(id)) => {
            if !r.sessions.contains(&id) {
                r.sessions.push(id);
            }
        }
        Some(OngletClaude::SansSession) => r.sans_session += 1,
        Some(OngletClaude::Illisible) => r.illisibles += 1,
        None => {}
    });
    Ok(r)
}

/// Appelle `f` sur chaque élément d'un tableau `editors`, à toute profondeur (grille d'éditeurs).
fn parcourir(v: &Value, f: &mut dyn FnMut(&Value)) {
    match v {
        Value::Object(o) => {
            for (k, x) in o {
                if k == "editors"
                    && let Value::Array(a) = x
                {
                    a.iter().for_each(&mut *f);
                } else {
                    parcourir(x, f);
                }
            }
        }
        Value::Array(a) => a.iter().for_each(|x| parcourir(x, f)),
        _ => {}
    }
}

/// Ce que porte un onglet Claude Code.
enum OngletClaude {
    Session(String),
    SansSession,
    Illisible,
}

/// `None` : autre éditeur qu'un onglet Claude Code.
fn onglet_claude(e: &Value) -> Option<OngletClaude> {
    if e.get("id").and_then(Value::as_str) != Some(EDITEUR_WEBVIEW) {
        return None;
    }
    let valeur = e
        .get("value")
        .and_then(Value::as_str)
        .and_then(|s| serde_json::from_str::<Value>(s).ok())?;
    if valeur.get("viewType").and_then(Value::as_str) != Some(VUE_CLAUDE) {
        return None;
    }
    // onglet neuf : la vue web n'a encore rien enregistré
    let etat = match valeur.get("state") {
        None | Some(Value::Null) => return Some(OngletClaude::SansSession),
        Some(Value::String(s)) => match serde_json::from_str::<Value>(s) {
            Ok(v) => v,
            Err(_) => return Some(OngletClaude::Illisible),
        },
        Some(_) => return Some(OngletClaude::Illisible),
    };
    if !etat.is_object() {
        return Some(OngletClaude::Illisible);
    }
    Some(match etat.get("sessionID") {
        None | Some(Value::Null) => OngletClaude::SansSession,
        Some(Value::String(s)) if s.is_empty() => OngletClaude::SansSession,
        Some(Value::String(s)) if est_uuid(s) => OngletClaude::Session(s.to_ascii_lowercase()),
        Some(_) => OngletClaude::Illisible,
    })
}

/// Valeur de [`CLE_EDITEURS`] dans un `state.vscdb`, en lecture seule. `Ok(None)` : clé absente (aucun
/// éditeur jamais enregistré).
pub fn lire_disposition(base: &Path) -> Result<Option<String>, String> {
    let c = Connection::open_with_flags(
        base,
        OpenFlags::SQLITE_OPEN_READ_ONLY | OpenFlags::SQLITE_OPEN_NO_MUTEX,
    )
    .map_err(|e| format!("état de VS Code illisible ({e})"))?;
    c.busy_timeout(ATTENTE_VERROU)
        .map_err(|e| format!("état de VS Code illisible ({e})"))?;
    let v: Option<rusqlite::types::Value> = c
        .query_row(
            "SELECT value FROM ItemTable WHERE key = ?1",
            [CLE_EDITEURS],
            |r| r.get(0),
        )
        .optional()
        .map_err(|e| format!("état de VS Code illisible ({e})"))?;
    Ok(match v {
        Some(rusqlite::types::Value::Text(t)) => Some(t),
        Some(rusqlite::types::Value::Blob(b)) => String::from_utf8(b).ok(),
        _ => None,
    })
}

/// Espace de travail de VS Code consacré à un dossier.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Espace {
    /// Dossier (forme de `chemins::normaliser`).
    pub dossier: String,
    /// `…\workspaceStorage\<empreinte>\state.vscdb`.
    pub base: PathBuf,
    pub modifie: SystemTime,
}

/// Bilan de l'inventaire des espaces de travail.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Inventaire {
    /// Un espace par dossier (le plus récent), dans l'ordre des clés de dossier.
    pub espaces: Vec<Espace>,
    /// Espaces multi-racines (`.code-workspace`) ou distants : ignorés.
    pub ignores: usize,
    /// Espaces plus anciens qu'un autre du même dossier.
    pub remplaces: usize,
}

/// Inventaire de `stockage` (`…\User\workspaceStorage`). Dossier absent : inventaire vide.
pub fn inventorier(stockage: &Path) -> Inventaire {
    let mut inv = Inventaire::default();
    let Ok(entrees) = fs::read_dir(stockage) else {
        return inv;
    };
    let mut par_cle: HashMap<String, Espace> = HashMap::new();
    for e in entrees.flatten() {
        let d = e.path();
        let base = d.join("state.vscdb");
        let Ok(meta) = fs::metadata(&base) else {
            continue;
        };
        let Some(w) = fs::read(d.join("workspace.json"))
            .ok()
            .and_then(|b| serde_json::from_slice::<Value>(&b).ok())
        else {
            continue;
        };
        let Some(dossier) = w
            .get("folder")
            .and_then(Value::as_str)
            .and_then(dossier_de_uri)
        else {
            inv.ignores += 1;
            continue;
        };
        let esp = Espace {
            dossier,
            base,
            modifie: meta.modified().unwrap_or(SystemTime::UNIX_EPOCH),
        };
        let cle = chemins::cle(&esp.dossier);
        match par_cle.get(&cle) {
            Some(x) if x.modifie >= esp.modifie => inv.remplaces += 1,
            Some(_) => {
                inv.remplaces += 1;
                par_cle.insert(cle, esp);
            }
            None => {
                par_cle.insert(cle, esp);
            }
        }
    }
    let mut v: Vec<(String, Espace)> = par_cle.into_iter().collect();
    v.sort_by(|a, b| a.0.cmp(&b.0));
    inv.espaces = v.into_iter().map(|(_, e)| e).collect();
    inv
}

/// Onglets Claude Code d'un dossier.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct OngletsDossier {
    /// Sessions des onglets, en minuscules, sans doublon.
    pub sessions: Vec<String>,
    /// Onglets Claude dont l'état ne se lit pas.
    pub ecartes: usize,
    /// Onglets Claude neufs, sans conversation enregistrée.
    pub sans_session: usize,
    /// Erreur de lecture de l'état (base verrouillée plus d'une seconde, illisible).
    pub erreur: Option<String>,
    /// Un espace de travail de VS Code existe pour ce dossier.
    pub trouve: bool,
    /// Sa disposition des éditeurs a été lue (clé présente et JSON valide).
    pub lu: bool,
}

impl OngletsDossier {
    /// La liste dit-elle tout ce que VS Code rouvrirait ? Faux si l'espace est introuvable, l'état
    /// illisible ou verrouillé, la disposition jamais enregistrée ou un onglet Claude illisible (sa
    /// session reste inconnue) : alors l'absence d'une session ne prouve pas que son onglet est fermé
    /// (rien n'est réarchivé).
    pub fn fiable(&self) -> bool {
        self.trouve && self.lu && self.erreur.is_none() && self.ecartes == 0
    }
}

/// Onglets Claude Code de l'espace d'un dossier de l'inventaire (aucun espace : liste vide, non fiable).
pub fn onglets(inv: &Inventaire, dossier: &str) -> OngletsDossier {
    let cle = chemins::cle(dossier);
    let Some(esp) = inv.espaces.iter().find(|e| chemins::cle(&e.dossier) == cle) else {
        return OngletsDossier::default();
    };
    onglets_de(esp)
}

/// Onglets Claude Code d'un espace.
pub fn onglets_de(esp: &Espace) -> OngletsDossier {
    let trouve = OngletsDossier {
        trouve: true,
        ..Default::default()
    };
    match lire_disposition(&esp.base) {
        Ok(None) => trouve,
        Ok(Some(json)) => match sessions_des_editeurs(&json) {
            Ok(e) => OngletsDossier {
                sessions: e.sessions,
                ecartes: e.illisibles,
                sans_session: e.sans_session,
                lu: true,
                ..trouve
            },
            Err(e) => OngletsDossier {
                erreur: Some(e),
                ..trouve
            },
        },
        Err(e) => OngletsDossier {
            erreur: Some(e),
            ..trouve
        },
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Identifiants synthétiques (aucune vraie session).
    const A: &str = "00000000-0000-4000-8000-00000000000a";
    const B: &str = "00000000-0000-4000-8000-00000000000b";

    /// Valeur d'un éditeur webview telle que VS Code l'enregistre (JSON dans du JSON dans du JSON).
    fn editeur_claude(id: &str) -> Value {
        let etat = serde_json::json!({"isFullEditor": false, "sessionID": id}).to_string();
        let valeur = serde_json::json!({
            "origin": "00000000-0000-4000-8000-0000000000ff",
            "viewType": VUE_CLAUDE,
            "providedId": "claudeVSCodePanel",
            "title": "Titre fictif",
            "state": etat,
        })
        .to_string();
        serde_json::json!({"id": EDITEUR_WEBVIEW, "value": valeur})
    }

    fn disposition(groupes: Vec<Vec<Value>>) -> String {
        let feuilles: Vec<Value> = groupes
            .into_iter()
            .enumerate()
            .map(|(i, eds)| {
                serde_json::json!({"type": "leaf", "data": {"id": i, "editors": eds, "mru": [0]}})
            })
            .collect();
        serde_json::json!({"editorpart.state": {"serializedGrid": {"root": {"type": "branch", "data": feuilles}}, "activeGroup": 0}})
        .to_string()
    }

    fn base_vscode(chemin: &Path, valeur: Option<&str>) {
        let c = Connection::open(chemin).unwrap();
        c.execute_batch(
            "CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);",
        )
        .unwrap();
        if let Some(v) = valeur {
            c.execute(
                "INSERT INTO ItemTable(key, value) VALUES (?1, ?2)",
                [CLE_EDITEURS, v],
            )
            .unwrap();
        }
    }

    #[test]
    fn uri_de_dossier() {
        assert_eq!(
            dossier_de_uri("file:///d%3A/Documents/Projet%20A").as_deref(),
            Some("D:\\Documents\\Projet A")
        );
        assert_eq!(
            dossier_de_uri("file:///c:/x/%C3%A9t%C3%A9").as_deref(),
            Some("C:\\x\\été")
        );
        assert_eq!(
            dossier_de_uri("file://serveur/partage/p").as_deref(),
            Some("\\\\serveur\\partage\\p")
        );
        for mauvaise in [
            "vscode-remote://wsl%2Bdebian/home/u/p",
            "file:///home/u",
            "file:///d%3",
            "file:///d%3A/x%0Ay",
            "file://",
            "https://exemple",
        ] {
            assert_eq!(dossier_de_uri(mauvaise), None, "{mauvaise}");
        }
    }

    #[test]
    fn sessions_des_onglets_claude_seulement() {
        let autre =
            serde_json::json!({"id": "workbench.editors.files.fileEditorInput", "value": "{}"});
        let markdown = serde_json::json!({"id": EDITEUR_WEBVIEW, "value": serde_json::json!({"viewType": "mainThreadWebview-markdown.preview", "state": "{}"}).to_string()});
        let json = disposition(vec![
            vec![editeur_claude(A), autre, markdown],
            vec![editeur_claude(&B.to_uppercase()), editeur_claude(A)],
        ]);
        let e = sessions_des_editeurs(&json).unwrap();
        assert_eq!(e.sessions, vec![A.to_string(), B.to_string()]);
        assert_eq!((e.illisibles, e.sans_session), (0, 0));
    }

    #[test]
    fn onglet_claude_neuf_ou_illisible_compte_a_part() {
        let claude = |etat: Option<&str>| {
            let mut v = serde_json::json!({"viewType": VUE_CLAUDE});
            if let Some(s) = etat {
                v["state"] = serde_json::Value::String(s.into());
            }
            serde_json::json!({"id": EDITEUR_WEBVIEW, "value": v.to_string()})
        };
        // onglets neufs : pas d'état, état sans sessionID, sessionID vide ou nul
        let neufs = [
            claude(None),
            claude(Some("{\"isFullEditor\":true}")),
            claude(Some("{\"sessionID\":\"\"}")),
            claude(Some("{\"sessionID\":null}")),
        ];
        // illisibles : JSON cassé, identifiant non UUID, état qui n'est pas un objet
        let illisibles = [
            claude(Some("{")),
            editeur_claude("pas-un-uuid"),
            claude(Some("[1]")),
        ];
        let mut eds: Vec<Value> = neufs.into_iter().chain(illisibles).collect();
        eds.push(editeur_claude(A));
        let e = sessions_des_editeurs(&disposition(vec![eds])).unwrap();
        assert_eq!(e.sessions, vec![A.to_string()]);
        assert_eq!((e.sans_session, e.illisibles), (4, 3));
        assert!(sessions_des_editeurs("{").is_err());
    }

    #[test]
    fn onglet_illisible_liste_non_fiable() {
        let lue = OngletsDossier {
            sessions: vec![A.to_string()],
            trouve: true,
            lu: true,
            ..Default::default()
        };
        assert!(lue.fiable());
        // un onglet Claude illisible peut tenir une session gérée : rien ne doit être réarchivé
        let un_illisible = OngletsDossier {
            ecartes: 1,
            ..lue.clone()
        };
        assert!(!un_illisible.fiable());
        // un onglet neuf (sans conversation) ne cache aucune session : la liste reste fiable
        let un_neuf = OngletsDossier {
            sans_session: 1,
            ..lue
        };
        assert!(un_neuf.fiable());
    }

    fn espace(stockage: &Path, nom: &str, uri_cle: &str, uri: &str, valeur: Option<&str>) {
        let d = stockage.join(nom);
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("workspace.json"),
            serde_json::json!({ uri_cle: uri }).to_string(),
        )
        .unwrap();
        base_vscode(&d.join("state.vscdb"), valeur);
    }

    #[test]
    fn inventaire_et_onglets_par_dossier() {
        let t = tempfile::tempdir().unwrap();
        let s = t.path();
        let avec_a = disposition(vec![vec![editeur_claude(A)]]);
        let avec_b = disposition(vec![vec![editeur_claude(B)]]);
        espace(
            s,
            "h1",
            "folder",
            "file:///d%3A/Projets/demo",
            Some(&avec_a),
        );
        // même dossier, autre casse de lecteur, plus récent : c'est lui que VS Code utilise
        std::thread::sleep(Duration::from_millis(50));
        espace(
            s,
            "h2",
            "folder",
            "file:///D%3A/Projets/Demo",
            Some(&avec_b),
        );
        espace(s, "h3", "workspace", "file:///d%3A/x.code-workspace", None);
        espace(
            s,
            "h4",
            "folder",
            "vscode-remote://wsl%2Bdebian/home/u",
            None,
        );
        espace(s, "h5", "folder", "file:///c%3A/vide", None);
        let inv = inventorier(s);
        assert_eq!(inv.ignores, 2);
        assert_eq!(inv.remplaces, 1);
        assert_eq!(inv.espaces.len(), 2);
        let o = onglets(&inv, "d:\\projets\\DEMO\\");
        assert_eq!(o.sessions, vec![B.to_string()]);
        assert_eq!(o.erreur, None);
        assert!(o.fiable());
        // espace sans disposition enregistrée, dossier inconnu : rien, et liste non fiable (rien à
        // réarchiver d'après elle)
        let vide = onglets(&inv, "C:\\vide");
        assert!(vide.sessions.is_empty() && vide.trouve && !vide.fiable());
        assert_eq!(onglets(&inv, "C:\\inconnu"), OngletsDossier::default());
        assert!(!onglets(&inv, "C:\\inconnu").fiable());
        // disposition enregistrée sans aucun onglet Claude : fiable (tous fermés)
        espace(
            s,
            "h6",
            "folder",
            "file:///c%3A/sans-claude",
            Some(&disposition(vec![vec![]])),
        );
        let o = onglets(&inventorier(s), "C:\\sans-claude");
        assert!(o.sessions.is_empty() && o.fiable());
        // stockage absent : inventaire vide
        assert_eq!(inventorier(&s.join("absent")), Inventaire::default());
    }

    #[test]
    fn base_illisible_signalee() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("h");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("workspace.json"), r#"{"folder":"file:///c%3A/p"}"#).unwrap();
        fs::write(
            d.join("state.vscdb"),
            b"pas une base SQLite, assez long pour l'en-tete",
        )
        .unwrap();
        let o = onglets(&inventorier(t.path()), "C:\\p");
        assert!(o.sessions.is_empty());
        assert!(o.erreur.is_some());
        assert!(!o.fiable(), "état illisible : rien ne doit être réarchivé");
    }

    #[test]
    fn base_verrouillee_signalee_non_fiable() {
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("h");
        fs::create_dir_all(&d).unwrap();
        fs::write(d.join("workspace.json"), r#"{"folder":"file:///c%3A/p"}"#).unwrap();
        base_vscode(
            &d.join("state.vscdb"),
            Some(&disposition(vec![vec![editeur_claude(A)]])),
        );
        // VS Code en pleine écriture : verrou exclusif tenu plus longtemps que l'attente (1 s)
        let c = Connection::open(d.join("state.vscdb")).unwrap();
        c.execute_batch("BEGIN EXCLUSIVE;").unwrap();
        let o = onglets(&inventorier(t.path()), "C:\\p");
        assert!(o.erreur.is_some() && !o.fiable(), "{o:?}");
        c.execute_batch("COMMIT;").unwrap();
        assert!(onglets(&inventorier(t.path()), "C:\\p").fiable());
    }
}
