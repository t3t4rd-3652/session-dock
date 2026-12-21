//! Ligne de commande sur un jeu synthétique : liste sans titre ni message, refus motivés, code de
//! sortie. Aucun appel à VS Code : `--code-exe` désigne un fichier absent.
//!
//! Sauvegarde et restauration du bureau : jamais de vrai redémarrage (`--sans-redemarrer`), jamais la
//! vraie clé RunOnce (`--cle-runonce` vers une base de test), jamais de restauration réelle (dossier
//! vide, ou `--a-blanc` sur un instantané synthétique dont l'exe n'existe pas).

use std::fs;
use std::path::Path;
use std::process::Command;

const S1: &str = "1104bd32-9575-4723-a257-ace5e130eca1";

fn jeu(racine: &Path, projet: &Path) {
    let p = racine.join("projects").join("synthetique");
    fs::create_dir_all(&p).unwrap();
    fs::create_dir_all(racine.join("sessions")).unwrap();
    fs::create_dir_all(projet).unwrap();
    let cwd = projet.to_string_lossy().replace('\\', "\\\\");
    let l = format!(
        "{{\"parentUuid\":null,\"isSidechain\":false,\"cwd\":\"{cwd}\",\"sessionId\":\"{S1}\",\"entrypoint\":\"claude-vscode\",\"type\":\"user\",\"message\":{{\"role\":\"user\",\"content\":\"MESSAGE-SECRET-FACTICE\"}},\"timestamp\":\"2026-11-28T20:23:00.000Z\"}}\n{{\"type\":\"ai-title\",\"aiTitle\":\"TITRE-FACTICE\",\"sessionId\":\"{S1}\"}}\n"
    );
    fs::write(p.join(format!("{S1}.jsonl")), l).unwrap();
    // la lecture discrète exige 250 ms de calme
    std::thread::sleep(std::time::Duration::from_millis(300));
}

fn session_dock(t: &Path, args: &[&str]) -> std::process::Output {
    commande(t, args).output().unwrap()
}

fn commande(t: &Path, args: &[&str]) -> Command {
    let mut c = Command::new(env!("CARGO_BIN_EXE_session-dock"));
    c.args([
        "--racine-claude",
        &t.join("claude").to_string_lossy(),
        "--donnees",
        &t.join("donnees").to_string_lossy(),
        "--compagnon",
        &t.join("compagnon").to_string_lossy(),
        "--logs-vscode",
        &t.join("logs").to_string_lossy(),
        "--code-exe",
        &t.join("absent").join("Code.exe").to_string_lossy(),
    ])
    .args(args);
    // jamais le vrai Zed : CLI imposée absente, sauf si le test en donne une autre (la dernière gagne)
    if !args.contains(&"--zed-exe") {
        c.args([
            "--zed-exe",
            &t.join("absent").join("zed.exe").to_string_lossy(),
        ]);
    }
    // jamais la vraie base de Zed ni le vrai état de VS Code (synchro des fils)
    c.args([
        "--zed-donnees",
        &t.join("zed").to_string_lossy(),
        "--stockage-vscode",
        &t.join("vscode-stockage").to_string_lossy(),
    ]);
    c
}

/// Sortie standard refermée par l'appelant avant l'écriture (PowerShell qui capture la sortie d'un
/// exe fenêtré sans l'attendre) : la ligne est perdue, mais pas de panique et code de sortie normal.
#[test]
fn sortie_fermee_sans_panique() {
    let t = tempfile::tempdir().unwrap();
    let mut enfant = commande(t.path(), &["version"])
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    drop(enfant.stdout.take());
    let o = enfant.wait_with_output().unwrap();
    let erreur = String::from_utf8_lossy(&o.stderr);
    assert!(!erreur.contains("panicked"), "{erreur}");
    assert!(o.status.success(), "code {:?} : {erreur}", o.status.code());
}

#[test]
fn liste_json_sans_contenu_de_conversation() {
    let t = tempfile::tempdir().unwrap();
    // dossier de projet hors du nom « Temp » n'est pas garanti : --tout-afficher
    jeu(&t.path().join("claude"), &t.path().join("Projet été"));
    let o = session_dock(t.path(), &["liste", "--json", "--tout-afficher"]);
    assert!(o.status.success(), "{}", String::from_utf8_lossy(&o.stderr));
    let s = String::from_utf8(o.stdout).unwrap();
    assert!(s.contains(S1), "{s}");
    assert!(
        !s.contains("TITRE-FACTICE"),
        "titre affiché par la ligne de commande"
    );
    assert!(
        !s.contains("MESSAGE-SECRET-FACTICE"),
        "message affiché par la ligne de commande"
    );
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    let p = &v["projets"][0];
    assert!(p["dossier"].as_str().unwrap().ends_with("Projet été"));
    assert_eq!(p["sessions"][0]["etat"], "fermée");
    assert_eq!(p["sessions"][0]["a_un_titre"], true);
    // catalogue écrit (version 1), journal sans contenu
    let c: serde_json::Value =
        serde_json::from_slice(&fs::read(t.path().join("donnees").join("catalogue.json")).unwrap())
            .unwrap();
    assert_eq!(c["version"], 1);
    assert_eq!(c["reglages"]["fermeture_automatique"], false);
}

#[test]
fn refus_et_codes_de_sortie() {
    let t = tempfile::tempdir().unwrap();
    jeu(&t.path().join("claude"), &t.path().join("P"));
    // identifiant invalide : refus, code 1, aucun lancement
    let o = session_dock(
        t.path(),
        &["reprendre", "pas-un-uuid", "--dossier", "C:\\x"],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("refus"));
    // dossier introuvable : refus avant tout lancement de VS Code
    let o = session_dock(
        t.path(),
        &[
            "reprendre",
            S1,
            "--dossier",
            &t.path().join("absent").to_string_lossy(),
        ],
    );
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("dossier introuvable"));
    let o = session_dock(
        t.path(),
        &["ouvrir", &t.path().join("absent").to_string_lossy()],
    );
    assert_eq!(o.status.code(), Some(1));
    // fermeture sans compagnon : refusée
    let o = session_dock(t.path(), &["fermer", "4000000000"]);
    assert_eq!(o.status.code(), Some(1));
    // option inconnue : code 2
    let o = session_dock(t.path(), &["--inconnue"]);
    assert_eq!(o.status.code(), Some(2));
    let o = session_dock(t.path(), &["version"]);
    assert!(o.status.success());
    assert!(String::from_utf8_lossy(&o.stdout).contains("session-dock"));
    // le journal des actions ne contient ni titre ni message
    let j = fs::read_to_string(t.path().join("donnees").join("journal-actions.jsonl"))
        .unwrap_or_default();
    assert!(!j.contains("TITRE-FACTICE") && !j.contains("MESSAGE-SECRET-FACTICE"));
}

/// « Reprendre dans Zed » et « Ouvrir dans Zed » : refus motivés avant tout lancement, code de sortie.
/// Jamais le vrai Zed : CLI absente, ou un faux `zed.exe` (fichier texte, qui ne peut pas démarrer).
#[test]
fn zed_refus_et_codes_de_sortie() {
    let t = tempfile::tempdir().unwrap();
    let projet = t.path().join("P");
    jeu(&t.path().join("claude"), &projet);
    // Zed absent : refus, code 1
    let o = session_dock(t.path(), &["reprendre", S1, "--zed"]);
    assert_eq!(o.status.code(), Some(1));
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("Zed introuvable"),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    let o = session_dock(t.path(), &["ouvrir", &projet.to_string_lossy(), "--zed"]);
    assert_eq!(o.status.code(), Some(1));
    // faux zed.exe présent : les contrôles passent avant le lancement
    let faux = t.path().join("faux").join("zed.exe");
    fs::create_dir_all(faux.parent().unwrap()).unwrap();
    fs::write(&faux, b"pas un exe").unwrap();
    let faux = faux.to_string_lossy().into_owned();
    let avec_faux = |args: &[&str]| {
        let mut a = args.to_vec();
        a.extend(["--zed-exe", faux.as_str()]);
        session_dock(t.path(), &a)
    };
    let o = avec_faux(&[
        "reprendre",
        S1,
        "--zed",
        "--dossier",
        "\\\\wsl.localhost\\Debian\\home\\u\\p",
    ]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("WSL"));
    let absent = t.path().join("absent").to_string_lossy().into_owned();
    let o = avec_faux(&["reprendre", S1, "--zed", "--dossier", &absent]);
    assert_eq!(o.status.code(), Some(1));
    assert!(String::from_utf8_lossy(&o.stdout).contains("dossier introuvable"));
    // tous les contrôles passent : le lancement est tenté et son échec est signalé (code 1)
    let o = avec_faux(&["reprendre", S1, "--zed", "--json"]);
    assert_eq!(o.status.code(), Some(1));
    let s = String::from_utf8_lossy(&o.stdout);
    assert!(
        s.contains("zed-echec") && s.contains("Zed ne se lance pas"),
        "{s}"
    );
    // le journal des actions ne contient ni titre ni message
    let j = fs::read_to_string(t.path().join("donnees").join("journal-actions.jsonl"))
        .unwrap_or_default();
    assert!(j.contains("reprendre-zed"));
    assert!(!j.contains("TITRE-FACTICE") && !j.contains("MESSAGE-SECRET-FACTICE"));
    // la synchro faite avant l'ouverture vise la base de test (absente ici) : refus motivé, journalisé
    assert!(
        j.contains("synchro-zed") && j.contains("zed-synchro-refus"),
        "{j}"
    );
    assert!(!t.path().join("zed").exists(), "aucune base créée");
}

/// Base de Zed de test : table `sidebar_threads` au schéma final de Zed 1.33.0 et ses 12 migrations.
fn base_zed(base: &Path, projet_zed: &str) {
    fs::create_dir_all(base.parent().unwrap()).unwrap();
    let c = rusqlite::Connection::open(base).unwrap();
    c.pragma_update(None, "journal_mode", "WAL").unwrap();
    c.execute_batch(
        "CREATE TABLE migrations (domain TEXT, step INTEGER, migration TEXT);
         CREATE TABLE sidebar_threads(thread_id BLOB PRIMARY KEY, session_id TEXT, agent_id TEXT,
           title TEXT NOT NULL, updated_at TEXT NOT NULL, created_at TEXT, folder_paths TEXT,
           folder_paths_order TEXT, archived INTEGER DEFAULT 0, main_worktree_paths TEXT,
           main_worktree_paths_order TEXT, remote_connection TEXT, interacted_at TEXT,
           title_override TEXT, delta_clones TEXT) STRICT;",
    )
    .unwrap();
    for i in 0..12 {
        c.execute(
            "INSERT INTO migrations VALUES ('ThreadMetadataDb', ?1, 'x')",
            [i],
        )
        .unwrap();
    }
    c.execute(
        "INSERT INTO sidebar_threads(thread_id, session_id, agent_id, title, updated_at, folder_paths, \
         folder_paths_order, archived, main_worktree_paths, main_worktree_paths_order) \
         VALUES (randomblob(16), ?1, 'claude-acp', 'TITRE-FACTICE', '2026-11-28T20:23:00+00:00', ?2, '0', 1, ?2, '0')",
        [S1, projet_zed],
    )
    .unwrap();
}

/// État d'espace de travail de VS Code de test : un onglet Claude Code sur la session `S1`.
fn espace_vscode(stockage: &Path, projet: &Path) {
    let d = stockage.join("empreinte");
    fs::create_dir_all(&d).unwrap();
    let uri = format!(
        "file:///{}",
        projet
            .to_string_lossy()
            .replace('\\', "/")
            .replacen(':', "%3A", 1)
    );
    fs::write(
        d.join("workspace.json"),
        serde_json::json!({ "folder": uri }).to_string(),
    )
    .unwrap();
    let etat = serde_json::json!({ "sessionID": S1 }).to_string();
    let valeur =
        serde_json::json!({ "viewType": "mainThreadWebview-claudeVSCodePanel", "state": etat })
            .to_string();
    let disposition = serde_json::json!({ "editorpart.state": { "serializedGrid": { "root": {
        "type": "leaf", "data": { "editors": [ { "id": "workbench.editors.webviewInput", "value": valeur } ] } } } } })
    .to_string();
    let c = rusqlite::Connection::open(d.join("state.vscdb")).unwrap();
    c.execute_batch("CREATE TABLE ItemTable (key TEXT UNIQUE ON CONFLICT REPLACE, value BLOB);")
        .unwrap();
    c.execute(
        "INSERT INTO ItemTable VALUES ('memento/workbench.parts.editor', ?1)",
        [disposition],
    )
    .unwrap();
}

fn archivee(base: &Path) -> i64 {
    rusqlite::Connection::open(base)
        .unwrap()
        .query_row(
            "SELECT archived FROM sidebar_threads WHERE session_id = ?1",
            [S1],
            |r| r.get(0),
        )
        .unwrap()
}

/// `synchro-zed` sur une base de Zed et un état de VS Code synthétiques : simulation sans écriture,
/// puis désarchivage de la session ouverte dans VS Code (sauf si un Zed tourne sur le poste : refus
/// sans écriture), sortie sans titre.
#[test]
fn synchro_zed_simulation_puis_ecriture() {
    let t = tempfile::tempdir().unwrap();
    let projet = t.path().join("P");
    jeu(&t.path().join("claude"), &projet);
    let canon = fs::canonicalize(&projet).unwrap();
    let canon = canon.to_string_lossy();
    let projet_zed = canon.strip_prefix("\\\\?\\").unwrap_or(&canon);
    let base = t
        .path()
        .join("zed")
        .join("db")
        .join("0-stable")
        .join("db.sqlite");
    base_zed(&base, projet_zed);
    espace_vscode(&t.path().join("vscode-stockage"), &projet);
    let dossier = projet.to_string_lossy().into_owned();
    let o = session_dock(
        t.path(),
        &[
            "synchro-zed",
            "--dossier",
            &dossier,
            "--simulation",
            "--json",
        ],
    );
    let s = String::from_utf8_lossy(&o.stdout);
    assert_eq!(o.status.code(), Some(0), "{s}");
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    assert_eq!(v["issue"], "zed-synchro-simulation");
    assert_eq!(v["ouvertes_dans_vscode"], 1);
    assert_eq!(v["desarchivees"], 1);
    assert_eq!(archivee(&base), 1, "simulation : rien écrit");
    assert!(!s.contains("TITRE-FACTICE"));
    let o = session_dock(t.path(), &["synchro-zed", "--dossier", &dossier, "--json"]);
    let s = String::from_utf8_lossy(&o.stdout);
    let v: serde_json::Value = serde_json::from_str(&s).unwrap();
    if v["issue"] == "zed-synchro-zed-ouvert" {
        // un Zed tourne sur ce poste : refus sans écriture, code 1
        assert_eq!(o.status.code(), Some(1));
        assert_eq!(archivee(&base), 1);
        return;
    }
    assert_eq!(v["issue"], "zed-synchro-ecrite", "{s}");
    assert_eq!(o.status.code(), Some(0));
    assert_eq!(archivee(&base), 0);
    assert!(t.path().join("donnees").join("zed-synchro.json").is_file());
    // idempotent
    let o = session_dock(t.path(), &["synchro-zed", "--dossier", &dossier, "--json"]);
    let v: serde_json::Value = serde_json::from_slice(&o.stdout).unwrap();
    assert_eq!(v["issue"], "zed-synchro-a-jour");
    let j = fs::read_to_string(t.path().join("donnees").join("journal-actions.jsonl")).unwrap();
    assert!(j.contains("zed-synchro-ecrite") && !j.contains("TITRE-FACTICE"));
}

#[test]
fn aide_cite_les_commandes_du_bureau() {
    let t = tempfile::tempdir().unwrap();
    let o = session_dock(t.path(), &["--help"]);
    assert!(o.status.success());
    let s = String::from_utf8_lossy(&o.stdout);
    for c in [
        "sauver-et-redemarrer",
        "sauver-etat",
        "--sans-redemarrer",
        "restaurer-etat",
        "--a-blanc",
        "--cle-runonce",
    ] {
        assert!(s.contains(c), "{c} absent de l'aide");
    }
}

/// Les noms passés par le menu de l'icône et par RunOnce sont ceux que la ligne de commande comprend.
#[cfg(windows)]
#[test]
fn arguments_du_menu_et_de_runonce() {
    assert_eq!(
        session_dock::redemarrage::ARG_SAUVER,
        "sauver-et-redemarrer"
    );
    assert_eq!(session_dock::redemarrage::ARG_RESTAURER, "restaurer-etat");
}

#[cfg(windows)]
#[test]
fn restaurer_sans_instantane_rien_a_restaurer() {
    use session_dock::bureau;
    let t = tempfile::tempdir().unwrap();
    let o = session_dock(t.path(), &["restaurer-etat"]);
    assert!(
        o.status.success(),
        "code {:?} : {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(
        String::from_utf8_lossy(&o.stdout).contains("rien à restaurer"),
        "{}",
        String::from_utf8_lossy(&o.stdout)
    );
    let donnees = t.path().join("donnees");
    assert!(!bureau::chemin(&donnees).exists());
    assert!(!bureau::chemin_consomme(&donnees).exists());
}

/// `HKCU\<base>` existe-t-elle ? (`reg.exe` : code 0 si la clé existe)
#[cfg(windows)]
fn cle_hkcu_existe(base: &str) -> bool {
    Command::new("reg")
        .args(["query", &format!(r"HKCU\{base}")])
        .output()
        .map(|o| o.status.success())
        .unwrap_or(false)
}

/// Capture du vrai bureau (lecture seule) écrite dans un dossier temporaire : instantané version 1,
/// aucune clé RunOnce, ni titre de fenêtre ni ligne de commande dans les sorties. Les messages d'échec
/// ne citent que des compteurs (le bureau de l'utilisateur n'apparaît jamais dans le rapport de test).
#[cfg(windows)]
#[test]
fn sauver_etat_sans_redemarrer_ecrit_un_instantane_sans_titre() {
    use session_dock::bureau;
    let t = tempfile::tempdir().unwrap();
    let base = format!(r"Software\session-dock-test-cli-{}", std::process::id());
    let o = session_dock(
        t.path(),
        &["sauver-etat", "--sans-redemarrer", "--cle-runonce", &base],
    );
    let cle_creee = cle_hkcu_existe(&base);
    if cle_creee {
        // nettoyage avant l'échec : seule la base de test de ce processus est visée
        let _ = Command::new("reg")
            .args(["delete", &format!(r"HKCU\{base}"), "/f"])
            .output();
    }
    assert!(
        o.status.success(),
        "code {:?} : {}",
        o.status.code(),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(!cle_creee, "clé RunOnce écrite sans redémarrage demandé");
    let donnees = t.path().join("donnees");
    let etat = bureau::lire(&donnees)
        .expect("instantané lisible")
        .expect("instantané écrit");
    assert_eq!(etat.version, 1);
    assert!(!bureau::chemin_consomme(&donnees).exists());
    // le chemin du dossier temporaire peut être cité : retiré avant la recherche (un titre court
    // comme « Temp » s'y trouverait) ; titres de moins de 8 caractères ignorés (faux positifs)
    let sorties = format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    )
    .replace(&*t.path().to_string_lossy(), "<tmp>");
    let fuite = |x: &str| {
        let x = x.trim();
        x.chars().count() >= 8 && sorties.contains(x)
    };
    let titres = etat.fenetres.iter().filter(|f| fuite(&f.titre)).count();
    let lignes = etat
        .fenetres
        .iter()
        .filter(|f| f.ligne_commande.as_deref().is_some_and(fuite))
        .count();
    assert_eq!(
        (titres, lignes),
        (0, 0),
        "(titres, lignes de commande) affichés sur {} fenêtres",
        etat.fenetres.len()
    );
}

/// `--a-blanc` sur un instantané synthétique (jamais celui du vrai bureau) : plan avec le nom de l'exe
/// seul, ni titre ni arguments ; rien lancé (l'exe n'existe pas), fichier ni consommé ni modifié.
#[cfg(windows)]
#[test]
fn restaurer_a_blanc_affiche_le_plan_sans_consommer() {
    use session_dock::bureau::{self, EtatBureau, FenetreSauvee, Genre, Placement, Rect};
    let t = tempfile::tempdir().unwrap();
    let donnees = t.path().join("donnees");
    let mut etat = EtatBureau::vide("2026-12-15T10:00:00Z".into());
    etat.fenetres.push(FenetreSauvee {
        hwnd: 0x1234,
        pid: 4242,
        exe: r"C:\absent-session-dock\FACTICE.exe".into(),
        ligne_commande: Some(
            r#""C:\absent-session-dock\FACTICE.exe" --jeton ARGUMENT-FACTICE"#.into(),
        ),
        aumid: None,
        titre: "TITRE-FENETRE-FACTICE".into(),
        classe: "ClasseFactice".into(),
        placement: Placement {
            show_cmd: 1,
            drapeaux: 0,
            min: (-1, -1),
            max: (-1, -1),
            normal: Rect {
                gauche: 10,
                haut: 20,
                droite: 410,
                bas: 320,
            },
        },
        ordre_z: 0,
        genre: Genre::Appli,
    });
    bureau::ecrire(&donnees, &etat).unwrap();
    let avant = fs::read(bureau::chemin(&donnees)).unwrap();
    let o = session_dock(t.path(), &["restaurer-etat", "--a-blanc"]);
    let sorties = format!(
        "{}\n{}",
        String::from_utf8_lossy(&o.stdout),
        String::from_utf8_lossy(&o.stderr)
    );
    assert!(o.status.success(), "code {:?} : {sorties}", o.status.code());
    assert!(sorties.contains("FACTICE.exe"), "{sorties}");
    assert!(!sorties.contains("TITRE-FENETRE-FACTICE"), "{sorties}");
    assert!(!sorties.contains("ARGUMENT-FACTICE"), "{sorties}");
    assert!(!sorties.contains("absent-session-dock"), "{sorties}");
    assert!(!bureau::chemin_consomme(&donnees).exists());
    assert_eq!(fs::read(bureau::chemin(&donnees)).unwrap(), avant);
}
