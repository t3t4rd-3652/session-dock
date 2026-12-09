//! Ligne de commande sur un jeu synthétique : liste sans titre ni message, refus motivés, code de
//! sortie. Aucun appel à VS Code : `--code-exe` désigne un fichier absent.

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
