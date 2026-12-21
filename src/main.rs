#![cfg_attr(windows, windows_subsystem = "windows")]
//! Session Dock : retrouver, rouvrir et reprendre les conversations Claude Code dans VS Code.
//!
//! Sans sous-commande : interface graphique. Sous-commandes (scripts, essais d'intégration) :
//! `liste`, `fenetres`, `reprendre <uuid> [--dossier D]`, `ouvrir <dossier>`, `fermer <pid_hote>`,
//! `synchro-zed [--dossier D] [--simulation]` (module `zed_synchro`), `exporter`, `version`. Les
//! sorties n'affichent ni titre ni message de conversation.
//!
//! Sauvegarde du bureau et redémarrage (Windows, module `redemarrage`) :
//! - `sauver-et-redemarrer` : entrée du menu de l'icône près de l'horloge (`redemarrage::ARG_SAUVER`) ; capture,
//!   instantané, une confirmation, entrée RunOnce, redémarrage standard ;
//! - `sauver-etat [--sans-redemarrer]` : même flux ; avec l'option, instantané seul (essais) ;
//! - `restaurer-etat [--a-blanc]` : lancé une fois par RunOnce au démarrage suivant
//!   (`redemarrage::ARG_RESTAURER`) ; `--a-blanc` n'affiche que le plan.
//!
//! Ces sorties ne citent que des compteurs et des noms d'exe, jamais un titre de fenêtre ni une ligne de
//! commande. Lancés sans console (menu de l'icône, RunOnce), un échec s'affiche dans une boîte.
//! La vraie clé RunOnce n'est visée que sans `--cle-runonce` (base de test des essais).
//!
//! Exécutable « fenêtré » (sous-système Windows) : aucune console ne s'ouvre au lancement de l'interface.
//! La ligne de commande s'attache à la console du terminal parent (voir `attacher_console`) ; une sortie
//! redirigée (tube, fichier) est écrite telle quelle.

use serde_json::json;
use session_dock::config::Reglage;
use session_dock::decouverte::Vue;
use session_dock::moteur::{self, Moteur};
#[cfg(windows)]
use session_dock::redemarrage::{self, CleRunOnce};
use session_dock::reprise::Issue;
use session_dock::ui::{self, OptionsUi};
use std::path::PathBuf;
use std::process::ExitCode;

const AIDE: &str = "session-dock [options] [commande]

Commandes :
  (aucune)                      interface graphique
  liste [--json]                projets et sessions (identifiants, états ; ni titre ni message)
  fenetres [--json]             fenêtres VS Code, verdict de repos, décision de fermeture
  reprendre <uuid> [--dossier D] [--json] [--zed]
                                --zed : ouvre le dossier de la session dans Zed (la conversation se
                                rouvre depuis l'historique de Claude Agent, dans Zed)
  ouvrir <dossier> [--zed]      dans VS Code, ou dans Zed avec --zed
  synchro-zed [--dossier D] [--simulation] [--json]
                                range dans la barre des fils de Zed les conversations ouvertes dans
                                VS Code pour D (sans --dossier : pour tous les dossiers) ; Zed fermé
                                seulement ; --simulation : plan seul, rien écrit. Aussi fait par
                                « reprendre --zed » et « ouvrir --zed », avant l'ouverture
  fermer <pid_hote>             demande de fermeture au compagnon (fenêtre au repos seulement)
  exporter                      copie lisible du catalogue
  sauver-et-redemarrer          sauvegarde les fenêtres ouvertes, demande confirmation puis redémarre
                                Windows (entrée du menu de l'icône près de l'horloge)
  sauver-etat [--sans-redemarrer]
                                même flux ; --sans-redemarrer : instantané seul (ni confirmation,
                                ni RunOnce, ni redémarrage)
  restaurer-etat [--a-blanc]    rouvre et replace les fenêtres sauvegardées (lancé une fois par
                                RunOnce au démarrage suivant) ; --a-blanc : plan seul, rien lancé
  version

Options :
  --donnees DIR        catalogue et journal (défaut %LOCALAPPDATA%\\session-dock\\donnees)
  --racine-claude DIR  ~/.claude (lecture seule)
  --compagnon DIR      dossier d'échange du compagnon
  --logs-vscode DIR    journaux de VS Code (défaut : <user-data-dir>\\logs ou %APPDATA%\\Code\\logs)
  --code-exe EXE       Code.exe
  --code-arg ARG       argument ajouté à chaque appel de Code.exe (répétable ; instance isolée)
  --zed-exe EXE        CLI de Zed (défaut : %LOCALAPPDATA%\\Programs\\Zed\\bin\\zed.exe, sinon le PATH)
  --zed-arg ARG        argument ajouté à chaque appel de zed.exe (répétable ; instance isolée)
  --zed-donnees DIR    données de Zed, dont la base des fils db\\0-stable\\db.sqlite (défaut :
                       --user-data-dir des --zed-arg, sinon %LOCALAPPDATA%\\Zed)
  --stockage-vscode DIR  états des espaces de travail de VS Code (défaut : <user-data-dir>\\User\\
                       workspaceStorage des --code-arg, sinon %APPDATA%\\Code\\User\\workspaceStorage)
  --theme clair|sombre|systeme   --palette cuivre|cobalt|jardin|graphite
  --reduit                       démarre caché, icône seule dans la zone de notification
  --tout-afficher   --filtre TEXTE
  --capture FICHIER.png --taille LxH    (capture de la fenêtre, puis fermeture)
  --reglages-ouverts   --cle-demarrage BASE    (captures : menu ouvert ; clé HKCU\\BASE\\Run de test)
  --pointeur X,Y   --clic X,Y   (captures : survol ou clic simulé à cette position, en points)
  --cle-runonce BASE   (essais : clé HKCU\\BASE\\RunOnce de test au lieu de la vraie)
";

/// `println!` sans panique : une sortie standard refermée par l'appelant (tube fermé, p. ex. PowerShell
/// qui capture la sortie d'un exe fenêtré sans l'attendre) perd la ligne au lieu d'arrêter le programme.
macro_rules! sortie {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stdout(), $($t)*);
    }};
}

/// `eprintln!` sans panique (même raison, sur la sortie d'erreur).
macro_rules! erreur {
    ($($t:tt)*) => {{
        use std::io::Write as _;
        let _ = writeln!(std::io::stderr(), $($t)*);
    }};
}

/// Ligne de commande d'un exe fenêtré : si la sortie standard n'est pas déjà redirigée (tube, fichier),
/// s'attache à la console du processus parent (terminal) pour que `sortie!` y écrive. Sans console
/// parente : rien (sortie perdue, code de sortie inchangé).
///
/// Rend `true` si la sortie est visible quelque part (sortie redirigée ou console attachée), `false`
/// sans console ni redirection (lancement par le menu de l'icône ou par RunOnce) : seul ce cas
/// affiche ses échecs dans une boîte.
#[cfg(windows)]
fn attacher_console() -> bool {
    use windows_sys::Win32::System::Console::{
        ATTACH_PARENT_PROCESS, AttachConsole, GetStdHandle, STD_OUTPUT_HANDLE,
    };
    // SAFETY : appels sans pointeur ; un handle nul ou invalide signifie « aucune sortie héritée ».
    unsafe {
        let h = GetStdHandle(STD_OUTPUT_HANDLE);
        if h.is_null() || h as isize == -1 {
            AttachConsole(ATTACH_PARENT_PROCESS) != 0
        } else {
            true
        }
    }
}

#[cfg(not(windows))]
fn attacher_console() -> bool {
    true
}

struct Args {
    reglage: Reglage,
    ui: OptionsUi,
    commande: Vec<String>,
    json: bool,
    dossier: Option<String>,
    /// `sauver-etat --sans-redemarrer` : instantané seul.
    sans_redemarrer: bool,
    /// `restaurer-etat --a-blanc` : plan seul.
    a_blanc: bool,
    /// `--cle-runonce BASE` : clé `HKCU\BASE\RunOnce` de test au lieu de la vraie.
    cle_runonce: Option<String>,
    /// `reprendre` et `ouvrir` dans Zed.
    zed: bool,
    /// `synchro-zed --simulation` : plan seul.
    simulation: bool,
}

/// « X,Y » en points (captures).
fn position(v: &str) -> Result<(f32, f32), String> {
    let (x, y) = v.split_once(',').ok_or("position attendue : X,Y")?;
    Ok((
        x.trim().parse().map_err(|_| "abscisse invalide")?,
        y.trim().parse().map_err(|_| "ordonnée invalide")?,
    ))
}

fn analyser(mut it: impl Iterator<Item = String>) -> Result<Args, String> {
    let mut a = Args {
        reglage: Reglage::default(),
        ui: OptionsUi::default(),
        commande: Vec::new(),
        json: false,
        dossier: None,
        sans_redemarrer: false,
        a_blanc: false,
        cle_runonce: None,
        zed: false,
        simulation: false,
    };
    let valeur = |it: &mut dyn Iterator<Item = String>, o: &str| {
        it.next()
            .ok_or_else(|| format!("valeur attendue après {o}"))
    };
    while let Some(x) = it.next() {
        match x.as_str() {
            "--donnees" => a.reglage.donnees = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--racine-claude" => {
                a.reglage.racine_claude = Some(PathBuf::from(valeur(&mut it, &x)?))
            }
            "--compagnon" => {
                a.reglage.dossier_compagnon = Some(PathBuf::from(valeur(&mut it, &x)?))
            }
            "--logs-vscode" => a.reglage.logs_vscode = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--code-exe" => a.reglage.code_exe = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--code-arg" => a.reglage.code_args.push(valeur(&mut it, &x)?),
            "--zed-exe" => a.reglage.zed_exe = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--zed-arg" => a.reglage.zed_args.push(valeur(&mut it, &x)?),
            "--zed" => a.zed = true,
            "--zed-donnees" => a.reglage.zed_donnees = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--stockage-vscode" => {
                a.reglage.stockage_vscode = Some(PathBuf::from(valeur(&mut it, &x)?))
            }
            "--simulation" => a.simulation = true,
            "--pointeur" => a.ui.pointeur = Some(position(&valeur(&mut it, &x)?)?),
            "--clic" => a.ui.clic = Some(position(&valeur(&mut it, &x)?)?),
            "--theme" => {
                let t = valeur(&mut it, &x)?;
                if !["clair", "sombre", "systeme"].contains(&t.as_str()) {
                    return Err(format!("thème inconnu : {t}"));
                }
                a.ui.theme = Some(t);
            }
            "--palette" => {
                let f = valeur(&mut it, &x)?;
                if !["cuivre", "cobalt", "jardin", "graphite"].contains(&f.as_str()) {
                    return Err(format!("palette inconnue : {f}"));
                }
                a.ui.palette = Some(f);
            }
            "--tout-afficher" => a.ui.tout_afficher = true,
            "--reduit" => a.ui.reduit = true,
            "--reglages-ouverts" => a.ui.reglages_ouverts = true,
            "--cle-demarrage" => a.ui.cle_demarrage = Some(valeur(&mut it, &x)?),
            "--filtre" => a.ui.filtre = Some(valeur(&mut it, &x)?),
            "--capture" => a.ui.capture = Some(PathBuf::from(valeur(&mut it, &x)?)),
            "--taille" => {
                let t = valeur(&mut it, &x)?;
                let (l, h) = t.split_once('x').ok_or("taille attendue : LxH")?;
                a.ui.taille = Some((
                    l.parse().map_err(|_| "largeur invalide")?,
                    h.parse().map_err(|_| "hauteur invalide")?,
                ));
            }
            "--json" => a.json = true,
            "--dossier" => a.dossier = Some(valeur(&mut it, &x)?),
            "--sans-redemarrer" => a.sans_redemarrer = true,
            "--a-blanc" => a.a_blanc = true,
            "--cle-runonce" => a.cle_runonce = Some(valeur(&mut it, &x)?),
            "-h" | "--help" | "aide" => a.commande = vec!["aide".into()],
            _ if x.starts_with("--") => return Err(format!("option inconnue : {x}")),
            _ => a.commande.push(x),
        }
    }
    Ok(a)
}

fn liste(v: &Vue, json: bool, tout: bool) {
    if json {
        let projets: Vec<_> = v
            .projets
            .iter()
            .filter(|p| tout || !p.masque_par_defaut)
            .map(|p| {
                json!({
                    "dossier": p.p.dossier, "hote": p.p.hote, "presence": format!("{:?}", p.presence),
                    "fenetre": p.fenetre.and_then(|i| v.fenetres.get(i)).map(|f| json!({"pid_hote": f.pid_hote, "window_id": f.window_id})),
                    "sessions": p.sessions.iter().filter(|s| tout || !s.masquee_par_defaut).map(|s| json!({
                        "session_id": s.s.session_id, "etat": s.s.etat.libelle(), "statut": s.s.statut,
                        "origine": s.s.origine, "jours_avant_effacement": s.jours_restants, "alerte": s.alerte,
                        "a_un_titre": s.s.titre.is_some(), "format_non_reconnu": s.s.format_non_reconnu,
                    })).collect::<Vec<_>>(),
                })
            })
            .collect();
        sortie!("{}", serde_json::to_string_pretty(&json!({"compteurs": format!("{:?}", v.compteurs), "avertissements": v.avertissements, "projets": projets})).unwrap_or_default());
        return;
    }
    let c = &v.compteurs;
    sortie!(
        "ouvertes {} · fermées {} · effacées {} · effacées bientôt {} · fenêtres {}",
        c.ouvertes,
        c.fermees,
        c.effacees,
        c.effacees_bientot,
        c.fenetres
    );
    for a in &v.avertissements {
        sortie!("! {a}");
    }
    for p in v.projets.iter().filter(|p| tout || !p.masque_par_defaut) {
        sortie!("{} [{}] {:?}", p.p.dossier, p.p.hote, p.presence);
        for s in p.sessions.iter().filter(|s| tout || !s.masquee_par_defaut) {
            sortie!(
                "  {} {} {} {}",
                s.s.session_id,
                s.s.etat.libelle(),
                s.s.statut.clone().unwrap_or_default(),
                s.jours_restants
                    .map(|j| format!("effacement dans {j} j"))
                    .unwrap_or_default()
            );
        }
    }
}

fn principal() -> Result<ExitCode, String> {
    let args: Vec<String> = std::env::args().skip(1).collect();
    // avant toute sortie, y compris les erreurs d'options (`erreur : …`)
    let sortie_visible = args.is_empty() || attacher_console();
    let a = analyser(args.into_iter())?;
    let cmd: Vec<&str> = a.commande.iter().map(String::as_str).collect();
    if cmd.is_empty() {
        return ui::lancer(a.reglage.resoudre(), a.ui).map(|_| ExitCode::SUCCESS);
    }
    let sources = a.reglage.resoudre();
    match cmd.as_slice() {
        ["aide"] => {
            {
                use std::io::Write as _;
                let _ = write!(std::io::stdout(), "{AIDE}");
            }
            Ok(ExitCode::SUCCESS)
        }
        ["version"] => {
            sortie!(
                "session-dock {} ({})",
                session_dock::version(),
                session_dock::formats_claude::MATRICE_VERSIONS
            );
            Ok(ExitCode::SUCCESS)
        }
        ["liste"] => {
            let mut m = Moteur::ouvrir(sources);
            let v = m.actualiser(&mut |_, _| {});
            liste(&v, a.json, a.ui.tout_afficher);
            Ok(ExitCode::SUCCESS)
        }
        ["fenetres"] => {
            let mut m = Moteur::ouvrir(sources);
            let v = m.actualiser(&mut |_, _| {});
            for f in &v.fenetres {
                let d = match &f.decision {
                    Ok(_) => "fermeture possible".to_string(),
                    Err(r) => format!(
                        "refus : {}",
                        r.iter()
                            .map(|x| x.to_string())
                            .collect::<Vec<_>>()
                            .join(" ; ")
                    ),
                };
                sortie!(
                    "hôte {} fenêtre {:?} verdict {} dossiers({}) {:?} sessions {} — {d}",
                    f.pid_hote,
                    f.window_id,
                    f.verdict().libelle(),
                    f.source_dossiers,
                    f.dossiers,
                    f.sessions.len()
                );
            }
            Ok(ExitCode::SUCCESS)
        }
        ["reprendre", id] => {
            let mut m = Moteur::ouvrir(sources.clone());
            let vue = m.actualiser(&mut |_, _| {});
            let dossier = match &a.dossier {
                Some(d) => d.clone(),
                None => m
                    .catalogue
                    .session(id)
                    .and_then(|(p, s)| s.cwd.clone().or_else(|| Some(p.dossier.clone())))
                    .ok_or_else(|| {
                        format!("session {id} absente du catalogue (donner --dossier)")
                    })?,
            };
            if a.zed {
                let r = moteur::reprendre_zed(&sources, id, &dossier, Some(vue));
                let mut e =
                    session_dock::journal::Entree::nouvelle("reprendre-zed", r.issue.code());
                e.session_id = Some(r.session_id.clone());
                e.dossier = Some(r.dossier.clone());
                e.details = vec![r.message()];
                m.ecrire_journal(&e);
                if a.json {
                    sortie!(
                        "{}",
                        serde_json::to_string_pretty(&json!({
                            "session_id": r.session_id, "dossier": r.dossier, "editeur": "zed",
                            "issue": r.issue.code(), "message": r.message(),
                        }))
                        .unwrap_or_default()
                    );
                } else {
                    sortie!("{} [{}]", r.message(), r.issue.code());
                }
                return Ok(if r.issue == session_dock::zed::IssueZed::DossierOuvert {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                });
            }
            let r = moteur::reprendre(
                &sources,
                id,
                &dossier,
                m.catalogue.reglages.delais_reprise(),
            );
            m.noter_reprise(&r);
            if a.json {
                sortie!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "session_id": r.session_id, "dossier": r.dossier, "branche": r.branche.map(|b| b.code()),
                        "issue": r.issue.code(), "message": r.message(), "window_id": r.window_id,
                        "pid_hote": r.pid_hote, "pid_claude": r.pid_claude, "duree_ms": r.duree_ms, "etapes": r.etapes,
                    }))
                    .unwrap_or_default()
                );
            } else {
                for e in &r.etapes {
                    sortie!("  {e}");
                }
                sortie!(
                    "{} [{}]",
                    r.message(),
                    r.branche.map(|b| b.code()).unwrap_or("-")
                );
            }
            Ok(if matches!(r.issue, Issue::Verifiee | Issue::DejaOuverte) {
                ExitCode::SUCCESS
            } else {
                ExitCode::from(1)
            })
        }
        ["ouvrir", d] => match if a.zed {
            // vue : sessions vivantes de VS Code, pour la synchro des fils faite avant l'ouverture
            let vue = Moteur::ouvrir(sources.clone()).actualiser(&mut |_, _| {});
            moteur::ouvrir_zed(&sources, d, Some(&vue))
                .map(|(m, s)| format!("{m}\n{}", s.message()))
        } else {
            moteur::ouvrir(&sources, d)
        } {
            Ok(m) => {
                sortie!("{m}");
                let j = session_dock::journal::Journal::nouveau(&sources.donnees);
                let mut e = session_dock::journal::Entree::nouvelle(
                    if a.zed { "ouvrir-zed" } else { "ouvrir" },
                    "ouvert",
                );
                e.dossier = Some(session_dock::chemins::normaliser(d));
                let _ = j.ecrire(&e);
                Ok(ExitCode::SUCCESS)
            }
            Err(m) => {
                erreur!("refus : {m}");
                Ok(ExitCode::from(1))
            }
        },
        ["synchro-zed"] => {
            let vue = Moteur::ouvrir(sources.clone()).actualiser(&mut |_, _| {});
            let s =
                moteur::synchroniser_zed(&sources, Some(&vue), a.dossier.as_deref(), a.simulation);
            if !a.simulation {
                s.journaliser(&sources);
            }
            let r = &s.rapport;
            if a.json {
                sortie!(
                    "{}",
                    serde_json::to_string_pretty(&json!({
                        "issue": r.issue.code(), "message": s.message(),
                        "base": session_dock::zed_synchro::base_sous(&sources.zed_donnees),
                        "dossiers": s.dossiers, "ouvertes_dans_vscode": r.voulues,
                        "desarchivees": r.desarchivees, "inserees": r.inserees,
                        "rearchivees": r.rearchivees, "rendues": r.rendues,
                        "non_rangees": r.non_rangees, "sources_incompletes": r.sources_incompletes,
                        "notes": s.notes,
                        "ecarts": r.ecarts.iter().map(|(e, n)| (e.libelle(), *n)).collect::<std::collections::BTreeMap<_, _>>(),
                        "sauvegarde": r.sauvegarde,
                    }))
                    .unwrap_or_default()
                );
            } else {
                sortie!("{} dossier(s) · {}", s.dossiers.len(), s.message());
                if let Some(d) = &r.sauvegarde {
                    sortie!("sauvegarde de la base de Zed : {}", d.display());
                }
            }
            use session_dock::zed_synchro::IssueSynchro;
            Ok(
                if matches!(
                    r.issue,
                    IssueSynchro::Ecrite | IssueSynchro::AJour | IssueSynchro::Simulation
                ) {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                },
            )
        }
        ["fermer", pid] => {
            let pid: u32 = pid.parse().map_err(|_| "PID d'hôte attendu")?;
            let m = std::sync::Mutex::new(Moteur::ouvrir(sources));
            let issue = moteur::fermer(&m, pid);
            sortie!("{}", issue.message());
            Ok(
                if matches!(
                    issue,
                    session_dock::fermeture::IssueFermeture::Confirmee { .. }
                ) {
                    ExitCode::SUCCESS
                } else {
                    ExitCode::from(1)
                },
            )
        }
        ["exporter"] => {
            let mut m = Moteur::ouvrir(sources);
            let _ = m.actualiser(&mut |_, _| {});
            let h = chrono::Utc::now().format("%Y%m%d-%H%M%S").to_string();
            let f = m
                .magasin
                .exporter(&m.catalogue, &h)
                .map_err(|e| e.to_string())?;
            sortie!("{}", f.display());
            Ok(ExitCode::SUCCESS)
        }
        // entrée du menu de l'icône près de l'horloge, ou la même chose tapée dans un terminal
        #[cfg(windows)]
        [c] if *c == redemarrage::ARG_SAUVER || *c == "sauver-etat" => {
            let r = std::env::current_exe()
                .map_err(|e| format!("chemin de l'exe illisible ({:?})", e.kind()))
                .and_then(|exe| {
                    redemarrage::sauver_et_redemarrer(
                        &sources,
                        &exe,
                        &cle_runonce(a.cle_runonce.as_deref()),
                        !a.sans_redemarrer,
                    )
                });
            Ok(issue_bureau(r, sortie_visible))
        }
        // lancé par RunOnce au démarrage suivant
        #[cfg(windows)]
        [c] if *c == redemarrage::ARG_RESTAURER => {
            let r = redemarrage::restaurer_detaille(&sources, a.a_blanc);
            // Sans console (RunOnce) : une restauration incomplète s'affiche dans une boîte (compteurs et
            // noms d'exe seulement), une restauration complète va au journal seul.
            if let Ok((m, true)) = &r
                && !sortie_visible
            {
                redemarrage::afficher_avertissement(m);
            }
            Ok(issue_bureau(r.map(|(m, _)| m), sortie_visible))
        }
        #[cfg(not(windows))]
        ["sauver-et-redemarrer" | "sauver-etat" | "restaurer-etat"] => {
            let _ = sortie_visible;
            Err("commande disponible sous Windows seulement".into())
        }
        _ => Err(format!(
            "commande inconnue : {}\n\n{AIDE}",
            a.commande.join(" ")
        )),
    }
}

/// Clé RunOnce visée : la vraie, sauf `--cle-runonce BASE` (essais).
#[cfg(windows)]
fn cle_runonce(base: Option<&str>) -> CleRunOnce {
    match base {
        Some(b) => CleRunOnce::sous(b),
        None => CleRunOnce::windows(),
    }
}

/// Issue d'un flux de sauvegarde ou de restauration du bureau : message (compteurs, noms d'exe) sur la
/// sortie, code 0 ; échec sur la sortie d'erreur, code 1, et dans une boîte quand aucune sortie n'est
/// visible (lancement par le menu de l'icône ou par RunOnce, sans console).
#[cfg(windows)]
fn issue_bureau(r: Result<String, String>, sortie_visible: bool) -> ExitCode {
    match r {
        Ok(m) => {
            sortie!("{m}");
            ExitCode::SUCCESS
        }
        Err(e) => {
            erreur!("échec : {e}");
            if !sortie_visible {
                redemarrage::afficher_erreur(&e);
            }
            ExitCode::from(1)
        }
    }
}

fn main() -> ExitCode {
    match principal() {
        Ok(c) => c,
        Err(e) => {
            erreur!("erreur : {e}");
            ExitCode::from(2)
        }
    }
}
