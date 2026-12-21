//! Sauvegarde de l'état du bureau, redémarrage de Windows et restauration au démarrage suivant.
//!
//! Tâche « Sauvegarder l'état et redémarrer » ([`sauver_et_redemarrer`]) : capture complète
//! ([`capturer_tout`]), instantané écrit (`bureau::ecrire`), UNE confirmation (compteurs seulement),
//! valeur RunOnce posée puis relue, enfin `shutdown.exe /r /t 0`, jamais `/f` : une appli qui a des
//! modifications non enregistrées peut bloquer le redémarrage, l'utilisateur garde la main. Tout échec
//! après la pose retire la valeur RunOnce.
//!
//! Au démarrage suivant, Windows lance une seule fois la commande RunOnce
//! (`"<exe>" restaurer-etat [--donnees "<D>"]`, valeur effacée par Windows avant le lancement) :
//! [`restaurer`] attend le bureau, rouvre les fenêtres VS Code et reprend leurs sessions Claude, puis
//! les autres applis et l'Explorateur, et marque l'instantané consommé.
//!
//! Vie privée : messages, boîtes, journal et récapitulatifs ne citent que des compteurs et des noms
//! d'exe ; jamais un titre, une ligne de commande ni un dossier.

use std::collections::BTreeMap;
use std::ffi::OsStr;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use crate::bureau::{
    self, EtatBureau, FenetreVue, Genre, Issue, Placement, ResultatFenetre, Systeme,
};
use crate::demarrage::registre;
use crate::journal::{Entree, Journal};
use crate::moteur::Moteur;
use crate::restauration::{self, Delais};
use crate::restauration_vscode::{self, OuvreurReel};
use crate::{capture_bureau, chemins, config, explorateur};

/// Nom de la valeur posée sous la clé RunOnce.
pub const VALEUR_RUNONCE: &str = "Session Dock - restaurer";
/// Sous-commande lancée par l'entrée « Sauvegarder l'état et redémarrer » du menu de l'icône près de
/// l'horloge.
pub const ARG_SAUVER: &str = "sauver-et-redemarrer";
/// Sous-commande lancée par RunOnce au démarrage suivant.
pub const ARG_RESTAURER: &str = "restaurer-etat";

/// Longueur maximale d'une commande RunOnce (documentation Microsoft « Run and RunOnce Registry
/// Keys » : « a command line no longer than 260 characters »).
const LIMITE_RUNONCE: usize = 260;
/// Message de [`restaurer`] quand il n'y a pas d'instantané en attente.
const RIEN_A_RESTAURER: &str = "rien à restaurer : aucun instantané en attente";
/// Classe de la barre des tâches : sa présence dit que le bureau est prêt.
const CLASSE_BARRE: &str = "Shell_TrayWnd";
/// Attente maximale de la barre des tâches au démarrage.
const ATTENTE_BUREAU_MAX: Duration = Duration::from_secs(120);
/// Pause après l'apparition de la barre (programmes du démarrage, réseau, VS Code qui rouvre seul).
const PAUSE_APRES_BUREAU: Duration = Duration::from_secs(10);
const PAS_BUREAU: Duration = Duration::from_millis(500);
/// Écart maximal entre la capture et le démarrage de Windows : au-delà, l'instantané vient d'un
/// redémarrage annulé ou bloqué (la valeur RunOnce est restée posée) et n'est pas restauré. Large, pour
/// couvrir un arrêt lent ou des mises à jour installées pendant le redémarrage.
const ECART_DEMARRAGE_MAX: Duration = Duration::from_secs(2 * 3600);

/// L'instantané pris à `pris_le` (RFC 3339) est-il celui du redémarrage qui a eu lieu à `demarrage` ?
/// Non s'il est illisible, postérieur au démarrage, ou pris plus de [`ECART_DEMARRAGE_MAX`] avant.
fn perime(pris_le: &str, demarrage: chrono::DateTime<chrono::Utc>) -> bool {
    let Ok(pris) = chrono::DateTime::parse_from_rfc3339(pris_le) else {
        return true;
    };
    let ecart = demarrage.signed_duration_since(pris.with_timezone(&chrono::Utc));
    match ecart.to_std() {
        Ok(e) => e > ECART_DEMARRAGE_MAX,
        Err(_) => true, // capture postérieure au démarrage
    }
}

/// Heure de démarrage de Windows : maintenant moins le temps écoulé depuis le démarrage.
fn heure_demarrage() -> chrono::DateTime<chrono::Utc> {
    use windows_sys::Win32::System::SystemInformation::GetTickCount64;
    // SAFETY : aucun argument, aucune précondition.
    let ms = unsafe { GetTickCount64() };
    chrono::Utc::now() - chrono::Duration::milliseconds(ms as i64)
}

/// Clé RunOnce visée (paramétrable : base de test sous HKCU dans les tests, jamais la vraie clé).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CleRunOnce {
    /// Chemin sous HKCU, p. ex. `Software\Microsoft\Windows\CurrentVersion\RunOnce`.
    pub cle: String,
}

impl CleRunOnce {
    /// La vraie clé RunOnce de l'utilisateur.
    pub fn windows() -> Self {
        CleRunOnce {
            cle: r"Software\Microsoft\Windows\CurrentVersion\RunOnce".to_string(),
        }
    }

    /// Clé de test sous `HKCU\<base>\RunOnce`.
    pub fn sous(base: &str) -> Self {
        CleRunOnce {
            cle: format!(r"{base}\RunOnce"),
        }
    }
}

/// Argument entre guillemets selon les règles de `CommandLineToArgvW` et de `std::env::args` : les
/// antislashs qui précèdent le guillemet fermant sont doublés (`D:\` → `"D:\\"`), sinon `\"` serait lu
/// comme un guillemet littéral. Un chemin Windows ne contient pas de guillemet.
fn citer(arg: &str) -> String {
    let finaux = arg.len() - arg.trim_end_matches('\\').len();
    format!("\"{arg}{}\"", "\\".repeat(finaux))
}

/// Commande posée sous RunOnce : `"<exe>" restaurer-etat [--donnees "<D>"]`.
pub fn commande_runonce(exe: &Path, donnees: Option<&Path>) -> String {
    let mut c = format!("{} {ARG_RESTAURER}", crate::demarrage::commande(exe, false));
    if let Some(d) = donnees {
        c.push_str(" --donnees ");
        c.push_str(&citer(&d.to_string_lossy()));
    }
    c
}

/// Écrit la valeur RunOnce puis la relit (égalité exigée). Commande de plus de 260 caractères :
/// refusée sans rien écrire.
pub fn poser_runonce(cle: &CleRunOnce, commande: &str) -> Result<(), String> {
    let n = commande.encode_utf16().count();
    if n > LIMITE_RUNONCE {
        return Err(format!(
            "commande RunOnce trop longue ({n} caractères, limite {LIMITE_RUNONCE})"
        ));
    }
    registre::ecrire_texte(&cle.cle, VALEUR_RUNONCE, commande)?;
    match registre::lire_texte(&cle.cle, VALEUR_RUNONCE)? {
        Some(v) if v == commande => Ok(()),
        Some(_) => Err("valeur RunOnce relue différente de celle écrite".into()),
        None => Err("valeur RunOnce absente à la relecture".into()),
    }
}

/// Retire la valeur RunOnce (absente = succès).
pub fn retirer_runonce(cle: &CleRunOnce) -> Result<(), String> {
    registre::effacer(&cle.cle, VALEUR_RUNONCE)
}

/// Dossier de données à écrire dans la commande RunOnce : `None` quand la restauration, lancée sans
/// option, retrouvera d'elle-même `donnees`, c'est-à-dire quand c'est le dossier par défaut
/// (`defaut`, `%LOCALAPPDATA%\session-dock\donnees`) et qu'aucune variable `SESSION_DOCK_DONNEES`
/// (`env`) ne le remplace ; sinon `Some(donnees)`. Fonction pure.
fn donnees_a_passer<'a>(
    donnees: &'a Path,
    defaut: Option<&Path>,
    env: Option<&OsStr>,
) -> Option<&'a Path> {
    let cle = |p: &Path| chemins::cle(&p.to_string_lossy());
    let par_defaut = defaut.is_some_and(|d| cle(d) == cle(donnees));
    let remplace = env.is_some_and(|v| !v.is_empty());
    if par_defaut && !remplace {
        None
    } else {
        Some(donnees)
    }
}

/// `%LOCALAPPDATA%\session-dock\donnees` (même règle que `config::Reglage::resoudre`, sans variable
/// d'environnement propre à Session Dock).
fn donnees_par_defaut() -> Option<PathBuf> {
    let non_vide = |v: &str| {
        std::env::var_os(v)
            .filter(|x| !x.is_empty())
            .map(PathBuf::from)
    };
    let local = non_vide("LOCALAPPDATA")
        .or_else(|| non_vide("USERPROFILE").map(|p| p.join("AppData").join("Local")))?;
    Some(local.join(config::DOSSIER_APPLI).join("donnees"))
}

/// Implémentation réelle de [`bureau::Systeme`].
pub struct SystemeReel {
    debut: Instant,
}

impl SystemeReel {
    pub fn new() -> Self {
        SystemeReel {
            debut: Instant::now(),
        }
    }
}

impl Default for SystemeReel {
    fn default() -> Self {
        Self::new()
    }
}

impl Systeme for SystemeReel {
    fn fenetres(&mut self) -> Vec<FenetreVue> {
        capture_bureau::fenetres_visibles()
    }
    fn lancer(&mut self, exe: &str, ligne_commande: Option<&str>) -> std::io::Result<u32> {
        restauration::lancer(exe, ligne_commande)
    }
    fn ouvrir_explorateur(&mut self, dossier: &str) -> std::io::Result<()> {
        explorateur::ouvrir(dossier)
    }
    fn placer(&mut self, hwnd: isize, placement: &Placement) -> Result<(), String> {
        restauration::placer(hwnd, placement)
    }
    fn attendre(&mut self, duree: Duration) {
        std::thread::sleep(duree);
    }
    fn ecoule(&self) -> Duration {
        self.debut.elapsed()
    }
}

/// Capture complète : fenêtres, dossiers de l'Explorateur, fenêtres VS Code complétées, sessions orphelines.
///
/// Les dossiers de l'Explorateur sont appariés par hwnd ; les fenêtres VS Code et les sessions
/// orphelines viennent de la vue de Session Dock (`Moteur::actualiser`, qui met aussi à jour le
/// catalogue de `sources.donnees`, comme l'interface).
pub fn capturer_tout(sources: &config::Sources) -> EtatBureau {
    capture_bureau::activer_dpi_par_ecran();
    let mut etat = capture_bureau::capturer(crate::compagnon::horodatage(chrono::Utc::now()));
    let dossiers = explorateur::dossiers_ouverts();
    for f in &mut etat.fenetres {
        if let Genre::Explorateur { dossier } = &mut f.genre {
            *dossier = dossiers.get(&f.hwnd).cloned();
        }
    }
    let vue = Moteur::ouvrir(sources.clone()).actualiser(&mut |_, _| {});
    restauration_vscode::completer(&mut etat, &restauration_vscode::depuis_vue(&vue));
    etat
}

/// Texte UTF-16 terminé par zéro.
fn large(s: &str) -> Vec<u16> {
    s.encode_utf16().chain(std::iter::once(0)).collect()
}

/// Boîte de message au premier plan, au-dessus des autres fenêtres ; rend le bouton choisi.
fn boite(message: &str, style: u32) -> i32 {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_SETFOREGROUND, MB_TOPMOST, MessageBoxW};
    let (texte, titre) = (large(message), large("Session Dock"));
    // SAFETY : chaînes terminées par zéro, vivantes pendant l'appel ; pas de fenêtre propriétaire.
    unsafe {
        MessageBoxW(
            std::ptr::null_mut(),
            texte.as_ptr(),
            titre.as_ptr(),
            style | MB_SETFOREGROUND | MB_TOPMOST,
        )
    }
}

/// Boîte Oui/Non (icône question, premier plan). `true` = Oui. « Non » est le bouton par défaut : une
/// touche Entrée réflexe ne redémarre pas la machine.
pub fn confirmer(message: &str) -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IDYES, MB_DEFBUTTON2, MB_ICONQUESTION, MB_YESNO,
    };
    boite(message, MB_YESNO | MB_ICONQUESTION | MB_DEFBUTTON2) == IDYES
}

/// Boîte d'erreur (pour les flux sans console, p. ex. lancés par la jump list).
pub fn afficher_erreur(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONERROR, MB_OK};
    boite(message, MB_OK | MB_ICONERROR);
}

/// Boîte d'avertissement (restauration incomplète au démarrage, sans console).
pub fn afficher_avertissement(message: &str) {
    use windows_sys::Win32::UI::WindowsAndMessaging::{MB_ICONWARNING, MB_OK};
    boite(message, MB_OK | MB_ICONWARNING);
}

/// `shutdown.exe /r /t 0` (jamais `/f`), code de sortie vérifié. Sous `cfg(test)` (tests unitaires de
/// la bibliothèque) : erreur, rien n'est lancé.
pub fn redemarrer() -> Result<(), String> {
    #[cfg(test)]
    {
        Err("redémarrage interdit dans les tests".into())
    }
    #[cfg(not(test))]
    {
        use std::os::windows::process::CommandExt;
        /// Pas de console fugace quand le flux est lancé par la jump list.
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        let systeme = std::env::var_os("SystemRoot")
            .filter(|v| !v.is_empty())
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        let statut = std::process::Command::new(systeme.join("System32").join("shutdown.exe"))
            .args(["/r", "/t", "0"])
            .creation_flags(CREATE_NO_WINDOW)
            .stdin(std::process::Stdio::null())
            .stdout(std::process::Stdio::null())
            .stderr(std::process::Stdio::null())
            .status()
            .map_err(|e| format!("shutdown.exe ne se lance pas ({e})"))?;
        if statut.success() {
            Ok(())
        } else {
            Err(format!(
                "shutdown.exe a échoué (code {})",
                statut.code().map_or_else(|| "?".into(), |c| c.to_string())
            ))
        }
    }
}

/// Compteurs d'un instantané (aucun titre).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
struct Compteurs {
    fenetres: usize,
    vscode: usize,
    explorateur: usize,
    applis: usize,
    sessions: usize,
    orphelines: usize,
    ecartees: usize,
}

fn compter(etat: &EtatBureau) -> Compteurs {
    let mut c = Compteurs {
        fenetres: etat.fenetres.len(),
        orphelines: etat.sessions_orphelines.len(),
        ecartees: etat.ecartees.len(),
        ..Default::default()
    };
    for f in &etat.fenetres {
        match &f.genre {
            Genre::VsCode { sessions, .. } => {
                c.vscode += 1;
                c.sessions += sessions.len();
            }
            Genre::Explorateur { .. } => c.explorateur += 1,
            Genre::Appli => c.applis += 1,
        }
    }
    c
}

/// Résumé d'un instantané : compteurs seulement.
fn resume_capture(etat: &EtatBureau) -> String {
    let c = compter(etat);
    format!(
        "{} fenêtre(s) sauvegardée(s) dont {} VS Code ({} session(s) Claude), {} Explorateur, \
         {} autre(s) appli(s) ; {} session(s) Claude sans fenêtre ; {} fenêtre(s) écartée(s)",
        c.fenetres, c.vscode, c.sessions, c.explorateur, c.applis, c.orphelines, c.ecartees
    )
}

/// Message de la boîte de confirmation (compteurs seulement).
fn message_confirmation(resume: &str) -> String {
    format!(
        "Session Dock va redémarrer Windows.\n\nÉtat sauvegardé : {resume}.\n\nAu prochain \
         démarrage, ces fenêtres seront rouvertes et replacées. Les applications qui ont des \
         modifications non enregistrées peuvent bloquer le redémarrage.\n\nRedémarrer maintenant ?"
    )
}

/// Noms d'exe avec leur nombre, triés (« a.exe, b.exe ×2 »).
fn liste_exes<'a>(noms: impl Iterator<Item = &'a str>) -> String {
    let mut n: BTreeMap<String, usize> = BTreeMap::new();
    for x in noms {
        *n.entry(x.to_string()).or_default() += 1;
    }
    n.into_iter()
        .map(|(x, k)| if k > 1 { format!("{x} ×{k}") } else { x })
        .collect::<Vec<_>>()
        .join(", ")
}

/// Plan d'une restauration à blanc : compteurs par genre et noms d'exe seuls.
fn plan(etat: &EtatBureau) -> String {
    let noms: Vec<String> = etat
        .fenetres
        .iter()
        .map(|f| bureau::nom_exe(&f.exe))
        .collect();
    let mut p = format!(
        "plan de restauration (à blanc : rien n'est lancé ni consommé), instantané pris le {} : {}",
        etat.pris_le,
        resume_capture(etat)
    );
    if !noms.is_empty() {
        p.push_str("\nexes : ");
        p.push_str(&liste_exes(noms.iter().map(String::as_str)));
    }
    p
}

/// Compteurs par issue.
fn compter_issues(resultats: &[ResultatFenetre]) -> [usize; 4] {
    let mut n = [0usize; 4];
    for r in resultats {
        n[match r.issue {
            Issue::Restauree => 0,
            Issue::RouverteNonPlacee(_) => 1,
            Issue::NonRestauree(_) => 2,
            Issue::Ignoree(_) => 3,
        }] += 1;
    }
    n
}

/// Récapitulatif d'une restauration : compteurs par issue et noms d'exe des non restaurées.
fn recapitulatif(resultats: &[ResultatFenetre], bureau_pret: bool) -> String {
    let [r, p, n, i] = compter_issues(resultats);
    let mut s = format!(
        "restauration : {r} restaurée(s), {p} rouverte(s) mais non placée(s) ou sessions non \
         reprises, {n} non restaurée(s), {i} ignorée(s)"
    );
    if n > 0 {
        s.push_str("\nnon restaurées : ");
        s.push_str(&liste_exes(
            resultats
                .iter()
                .filter(|x| matches!(x.issue, Issue::NonRestauree(_)))
                .map(|x| x.exe.as_str()),
        ));
    }
    if !bureau_pret {
        s.push_str("\nbarre des tâches non trouvée en 2 min : restauration lancée quand même");
    }
    s
}

fn noter(donnees: &Path, action: &str, resultat: &str, details: Vec<String>, debut: Instant) {
    let mut e = Entree::nouvelle(action, resultat);
    e.details = details;
    e.duree_ms = Some(debut.elapsed().as_millis() as u64);
    // Journal indisponible : sans conséquence sur le flux.
    let _ = Journal::nouveau(donnees).ecrire(&e);
}

/// Flux complet. `redemarrer == false` : capture et écriture seules (pas de boîte, pas de RunOnce,
/// pas de redémarrage). Rend un message récapitulatif (compteurs, jamais de titre).
pub fn sauver_et_redemarrer(
    sources: &config::Sources,
    exe: &Path,
    cle: &CleRunOnce,
    redemarrer: bool,
) -> Result<String, String> {
    let etat = capturer_tout(sources);
    sauver_avec(
        sources,
        exe,
        cle,
        &etat,
        redemarrer,
        &mut confirmer,
        &mut self::redemarrer,
    )
}

/// Corps de [`sauver_et_redemarrer`] sur un instantané déjà capturé ; boîte et redémarrage injectés
/// (tests).
fn sauver_avec(
    sources: &config::Sources,
    exe: &Path,
    cle: &CleRunOnce,
    etat: &EtatBureau,
    redemarrer: bool,
    confirmer: &mut dyn FnMut(&str) -> bool,
    lancer_redemarrage: &mut dyn FnMut() -> Result<(), String>,
) -> Result<String, String> {
    let debut = Instant::now();
    let action = if redemarrer {
        "sauver-et-redemarrer"
    } else {
        "sauver-etat"
    };
    let resume = resume_capture(etat);
    if let Err(e) = bureau::ecrire(&sources.donnees, etat) {
        let m = format!("instantané non écrit ({e})");
        noter(&sources.donnees, action, "echec", vec![m.clone()], debut);
        return Err(m);
    }
    if !redemarrer {
        noter(
            &sources.donnees,
            action,
            "ecrit",
            vec![resume.clone()],
            debut,
        );
        return Ok(format!("instantané écrit : {resume}"));
    }
    if !confirmer(&message_confirmation(&resume)) {
        // Une valeur RunOnce restée d'un redémarrage précédent bloqué restaurerait cet état refusé.
        if let Err(r) = retirer_runonce(cle) {
            let m = format!(
                "redémarrage annulé, mais la valeur RunOnce d'un redémarrage précédent n'a pas pu être \
                 retirée ({r}) : cet état serait restauré au prochain démarrage ({resume})"
            );
            noter(
                &sources.donnees,
                action,
                "annule-runonce-reste",
                vec![m.clone()],
                debut,
            );
            return Err(m);
        }
        noter(
            &sources.donnees,
            action,
            "annule",
            vec![resume.clone()],
            debut,
        );
        return Ok(format!(
            "redémarrage annulé : instantané gardé, aucune restauration programmée ({resume})"
        ));
    }
    // Instantané redaté au « Oui » : la boîte a pu rester ouverte longtemps, et la règle de
    // péremption compare cette heure à celle du démarrage.
    let mut etat = etat.clone();
    etat.pris_le = crate::compagnon::horodatage(chrono::Utc::now());
    if let Err(e) = bureau::ecrire(&sources.donnees, &etat) {
        let m = format!("instantané non redaté ({e})");
        noter(&sources.donnees, action, "echec", vec![m.clone()], debut);
        return Err(m);
    }
    let defaut = donnees_par_defaut();
    let env = std::env::var_os("SESSION_DOCK_DONNEES");
    let commande = commande_runonce(
        exe,
        donnees_a_passer(&sources.donnees, defaut.as_deref(), env.as_deref()),
    );
    if let Err(e) = poser_runonce(cle, &commande).and_then(|()| lancer_redemarrage()) {
        let mut m = format!("redémarrage impossible : {e}");
        if let Err(r) = retirer_runonce(cle) {
            m.push_str(&format!(" ; valeur RunOnce non retirée : {r}"));
        }
        noter(&sources.donnees, action, "echec", vec![m.clone()], debut);
        return Err(m);
    }
    noter(
        &sources.donnees,
        action,
        "redemarrage-demande",
        vec![resume.clone()],
        debut,
    );
    Ok(format!(
        "redémarrage demandé ; restauration au prochain démarrage ({resume})"
    ))
}

/// Attend que le bureau soit prêt : la barre des tâches présente (`barre_presente`, sondée toutes les
/// 500 ms, au plus 2 min), puis 10 s. Rend `false` si la barre n'est pas apparue à temps.
fn attendre_bureau<S: Systeme>(sys: &mut S, mut barre_presente: impl FnMut() -> bool) -> bool {
    let t0 = sys.ecoule();
    loop {
        if barre_presente() {
            sys.attendre(PAUSE_APRES_BUREAU);
            return true;
        }
        let ecoule = sys.ecoule().saturating_sub(t0);
        if ecoule >= ATTENTE_BUREAU_MAX {
            return false;
        }
        sys.attendre(PAS_BUREAU.min(ATTENTE_BUREAU_MAX - ecoule));
    }
}

/// Fenêtre `Shell_TrayWnd` présente ?
fn barre_des_taches() -> bool {
    use windows_sys::Win32::UI::WindowsAndMessaging::FindWindowW;
    let classe = large(CLASSE_BARRE);
    // SAFETY : chaîne terminée par zéro, vivante pendant l'appel ; titre non filtré (nul).
    !unsafe { FindWindowW(classe.as_ptr(), std::ptr::null()) }.is_null()
}

/// Restauration (lancée par RunOnce). `a_blanc` : plan seul, rien lancé ni consommé.
///
/// Sans instantané : « rien à restaurer », succès (sans attendre le bureau). Sinon : attente du
/// bureau, fenêtres VS Code et sessions Claude (`restauration_vscode`, plafond
/// `restauration_vscode::PLAFOND_TOTAL`), puis applis et Explorateur (`restauration`), instantané
/// marqué consommé, journal (compteurs), récapitulatif. Instantané non marqué consommé : erreur (avec
/// le récapitulatif), car il serait restauré de nouveau.
pub fn restaurer(sources: &config::Sources, a_blanc: bool) -> Result<String, String> {
    restaurer_detaille(sources, a_blanc).map(|(m, _)| m)
}

/// Comme [`restaurer`], avec en plus `true` quand la restauration est incomplète (au moins une fenêtre
/// rouverte mais non placée, ou non restaurée) : l'appelant sans console l'affiche alors dans une boîte.
pub fn restaurer_detaille(
    sources: &config::Sources,
    a_blanc: bool,
) -> Result<(String, bool), String> {
    let debut = Instant::now();
    let Some(etat) = bureau::lire(&sources.donnees)? else {
        return Ok((RIEN_A_RESTAURER.into(), false));
    };
    let est_perime = perime(&etat.pris_le, heure_demarrage());
    if a_blanc {
        let p = plan(&etat);
        let p = if est_perime {
            format!(
                "{p}\ninstantané périmé : pris avant un redémarrage annulé, il ne serait pas restauré"
            )
        } else {
            p
        };
        return Ok((p, false));
    }
    if est_perime {
        let consomme = bureau::marquer_consomme(&sources.donnees);
        let mut details = vec![resume_capture(&etat)];
        if let Err(e) = &consomme {
            details.push(format!("instantané non marqué consommé ({e})"));
        }
        noter(&sources.donnees, ARG_RESTAURER, "perime", details, debut);
        let message =
            "instantané périmé (redémarrage annulé ou bloqué après la sauvegarde) : rien rouvert";
        return match consomme {
            Ok(()) => Ok((message.into(), false)),
            Err(e) => Err(format!("{message} ; instantané non marqué consommé ({e})")),
        };
    }
    let mut sys = SystemeReel::new();
    let bureau_pret = attendre_bureau(&mut sys, barre_des_taches);
    capture_bureau::activer_dpi_par_ecran();
    let mut ouvreur = OuvreurReel {
        sources: sources.clone(),
    };
    let mut resultats = restauration_vscode::restaurer(
        &mut sys,
        &mut ouvreur,
        &etat,
        restauration_vscode::DELAI_FENETRE,
        restauration_vscode::PLAFOND_TOTAL,
    );
    resultats.extend(restauration::restaurer_applis(
        &mut sys,
        &etat,
        &Delais::default(),
    ));
    let consomme = bureau::marquer_consomme(&sources.donnees);
    let recap = recapitulatif(&resultats, bureau_pret);
    let [r, p, n, i] = compter_issues(&resultats);
    let mut details = vec![
        format!("restaurees={r} rouvertes-non-placees={p} non-restaurees={n} ignorees={i}"),
        resume_capture(&etat),
    ];
    if !bureau_pret {
        details.push("barre des tâches non trouvée en 2 min".into());
    }
    let resultat = if consomme.is_err() {
        "instantane-non-consomme"
    } else if p + n > 0 {
        "partiel"
    } else {
        "restaure"
    };
    if let Err(e) = &consomme {
        details.push(format!("instantané non marqué consommé ({e})"));
    }
    noter(&sources.donnees, ARG_RESTAURER, resultat, details, debut);
    match consomme {
        Ok(()) => Ok((recap, p + n > 0)),
        Err(e) => Err(format!(
            "{recap}\ninstantané non marqué consommé ({e}) : il serait restauré de nouveau"
        )),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bureau::{Ecartee, FenetreSauvee, RaisonEcart, Rect, SessionSauvee};
    use windows_sys::Win32::Foundation::ERROR_FILE_NOT_FOUND;
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_READ, RegCloseKey, RegDeleteTreeW, RegOpenKeyExW,
    };

    const S1: &str = "a1b2c3d4-0000-4000-8000-000000000001";
    const EXE: &str = r"C:\Users\u\AppData\Local\Programs\session-dock\session-dock.exe";
    const TITRE_SECRET: &str = "Titre privé de la fenêtre";
    const LIGNE_SECRETE: &str = r#""C:\x\FACTICE.exe" --jeton-prive"#;

    // ---- outils -----------------------------------------------------------------------------------

    /// La clé `HKCU\<cle>` existe-t-elle ?
    fn cle_existe(cle: &str) -> bool {
        let c = large(cle);
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY : chaîne terminée par zéro ; clé refermée si ouverte.
        let e = unsafe { RegOpenKeyExW(HKEY_CURRENT_USER, c.as_ptr(), 0, KEY_READ, &mut h) };
        if e == 0 {
            // SAFETY : clé ouverte ci-dessus.
            unsafe { RegCloseKey(h) };
            return true;
        }
        assert_eq!(e, ERROR_FILE_NOT_FOUND, "RegOpenKeyExW");
        false
    }

    /// Supprime `HKCU\<base>` et tout son contenu (base propre aux tests).
    fn supprimer_base(base: &str) {
        assert!(base.starts_with(r"Software\session-dock-test-"));
        let c = large(base);
        // SAFETY : chaîne terminée par zéro ; clé propre aux tests.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, c.as_ptr()) };
    }

    /// Découpe une ligne de commande comme Windows (`CommandLineToArgvW`).
    fn decouper(ligne: &str) -> Vec<String> {
        use windows_sys::Win32::Foundation::LocalFree;
        use windows_sys::Win32::UI::Shell::CommandLineToArgvW;
        let l = large(ligne);
        let mut n = 0i32;
        // SAFETY : chaîne terminée par zéro ; tableau rendu libéré par LocalFree.
        unsafe {
            let argv = CommandLineToArgvW(l.as_ptr(), &mut n);
            assert!(!argv.is_null());
            let v = (0..n as usize)
                .map(|i| {
                    let p = *argv.add(i);
                    let mut k = 0;
                    while *p.add(k) != 0 {
                        k += 1;
                    }
                    String::from_utf16_lossy(std::slice::from_raw_parts(p, k))
                })
                .collect();
            LocalFree(argv.cast());
            v
        }
    }

    fn sources(racine: &Path) -> config::Sources {
        config::Sources {
            racine_claude: racine.join("claude"),
            dossier_compagnon: racine.join("compagnon"),
            logs_vscode: None,
            donnees: racine.join("d"),
            code: None,
            zed: None,
            zed_donnees: racine.join("zed"),
            stockage_vscode: racine.join("ws"),
        }
    }

    fn fenetre(exe: &str, genre: Genre, ordre_z: u32) -> FenetreSauvee {
        FenetreSauvee {
            hwnd: 0x100 + ordre_z as isize,
            pid: 40 + ordre_z,
            exe: exe.into(),
            ligne_commande: Some(LIGNE_SECRETE.into()),
            aumid: None,
            titre: TITRE_SECRET.into(),
            classe: "Classe".into(),
            placement: Placement {
                show_cmd: 1,
                drapeaux: 0,
                min: (-1, -1),
                max: (-1, -1),
                normal: Rect {
                    gauche: 10,
                    haut: 20,
                    droite: 810,
                    bas: 620,
                },
            },
            ordre_z,
            genre,
        }
    }

    /// Instantané synthétique : une appli, deux VS Code (2 sessions), un Explorateur, une orpheline,
    /// une écartée.
    fn exemple() -> EtatBureau {
        let mut e = EtatBureau::vide("2026-12-15T08:00:00.000Z".into());
        let vscode = |sessions: Vec<SessionSauvee>| Genre::VsCode {
            dossier: Some(r"D:\Projets\prive".into()),
            sessions,
        };
        let s = |id: &str| SessionSauvee {
            id: id.into(),
            dossier: r"D:\Projets\prive".into(),
        };
        e.fenetres = vec![
            fenetre(r"C:\x\FACTICE.exe", Genre::Appli, 0),
            fenetre(r"C:\VS\Code.exe", vscode(vec![s(S1)]), 1),
            fenetre(
                r"C:\VS\Code.exe",
                vscode(vec![s("1104bd32-9575-4723-a257-ace5e130eca1")]),
                2,
            ),
            fenetre(
                r"C:\Windows\explorer.exe",
                Genre::Explorateur {
                    dossier: Some(r"D:\Projets\prive".into()),
                },
                3,
            ),
        ];
        e.sessions_orphelines = vec![s("2f6c3a10-1d2e-4f5a-9b8c-7d6e5f4a3b2c")];
        e.ecartees = vec![Ecartee {
            exe: Some("Taskmgr.exe".into()),
            raison: RaisonEcart::Eleve,
        }];
        e
    }

    fn sans_secret(texte: &str) {
        for interdit in [TITRE_SECRET, "jeton-prive", "prive", S1] {
            assert!(!texte.contains(interdit), "« {interdit} » cité");
        }
    }

    // ---- commande et RunOnce ----------------------------------------------------------------------

    #[test]
    fn commande_runonce_et_decoupage_windows() {
        let exe = Path::new(EXE);
        let c = commande_runonce(exe, None);
        assert_eq!(c, format!("\"{EXE}\" restaurer-etat"));
        assert_eq!(decouper(&c), vec![EXE, ARG_RESTAURER]);
        for d in [
            r"D:\données d'essai\d",
            r"D:\",
            r"\\serveur\partage\d\\",
            r"C:\a b\c",
        ] {
            let c = commande_runonce(exe, Some(Path::new(d)));
            assert_eq!(
                decouper(&c),
                vec![EXE, ARG_RESTAURER, "--donnees", d],
                "{c}"
            );
        }
        assert_eq!(citer(r"D:\"), r#""D:\\""#);
        assert_eq!(citer(r"D:\x"), r#""D:\x""#);
    }

    #[test]
    fn donnees_passees_seulement_hors_defaut() {
        let defaut = Path::new(r"C:\Users\u\AppData\Local\session-dock\donnees");
        let autre = Path::new(r"D:\essai\d");
        let meme = Path::new(r"c:/users/U/AppData/Local/session-dock/donnees/");
        assert_eq!(donnees_a_passer(defaut, Some(defaut), None), None);
        assert_eq!(donnees_a_passer(meme, Some(defaut), None), None);
        assert_eq!(
            donnees_a_passer(defaut, Some(defaut), Some(OsStr::new(""))),
            None
        );
        assert_eq!(donnees_a_passer(autre, Some(defaut), None), Some(autre));
        // Variable d'environnement posée : la restauration sans option irait ailleurs.
        assert_eq!(
            donnees_a_passer(defaut, Some(defaut), Some(OsStr::new(r"E:\x"))),
            Some(defaut)
        );
        assert_eq!(donnees_a_passer(defaut, None, None), Some(defaut));
    }

    /// RunOnce sous `HKCU\Software\session-dock-test-<pid>` : écrit, relu, retiré ; base supprimée.
    #[test]
    fn runonce_aller_retour_sous_cle_de_test() {
        let base = format!(r"Software\session-dock-test-{}", std::process::id());
        let cle = CleRunOnce::sous(&base);
        assert_ne!(cle, CleRunOnce::windows());
        let resultat = std::panic::catch_unwind(|| {
            // Retirer ce qui manque (clé comprise) n'est pas une erreur.
            retirer_runonce(&cle).unwrap();
            let c = commande_runonce(Path::new(EXE), Some(Path::new(r"D:\essai\d")));
            poser_runonce(&cle, &c).unwrap();
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE)
                    .unwrap()
                    .as_deref(),
                Some(c.as_str())
            );
            // Remplacement.
            let c2 = commande_runonce(Path::new(EXE), None);
            poser_runonce(&cle, &c2).unwrap();
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE)
                    .unwrap()
                    .as_deref(),
                Some(c2.as_str())
            );
            retirer_runonce(&cle).unwrap();
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );
            retirer_runonce(&cle).unwrap();
            // Trop longue : refusée sans rien écrire.
            let longue = format!("\"{}\" {ARG_RESTAURER}", "x".repeat(LIMITE_RUNONCE));
            assert!(
                poser_runonce(&cle, &longue)
                    .unwrap_err()
                    .contains("trop longue")
            );
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );
        });
        supprimer_base(&base);
        resultat.unwrap();
        assert!(!cle_existe(&base), "base de test non supprimée");
    }

    /// Flux sans redémarrage sur un dossier temporaire : capture réelle (lecture seule), instantané
    /// écrit en version 1, aucune clé RunOnce créée, message fait de compteurs seulement.
    #[test]
    fn flux_sans_redemarrage_sur_dossier_temporaire() {
        let t = tempfile::tempdir().unwrap();
        let s = sources(t.path());
        let base = format!(r"Software\session-dock-test-{}-sans", std::process::id());
        let cle = CleRunOnce::sous(&base);
        let m = sauver_et_redemarrer(&s, Path::new(EXE), &cle, false).unwrap();
        let lu = bureau::lire(&s.donnees).unwrap().expect("instantané écrit");
        assert_eq!(lu.version, bureau::VERSION_FORMAT);
        assert_eq!(m, format!("instantané écrit : {}", resume_capture(&lu)));
        assert!(!cle_existe(&base), "aucune clé RunOnce attendue");
        assert!(Journal::nouveau(&s.donnees).chemin.is_file());
    }

    /// Flux avec redémarrage simulé (boîte et redémarrage injectés), RunOnce sous une base de test.
    #[test]
    fn flux_avec_confirmation_simulee() {
        let base = format!(r"Software\session-dock-test-{}-flux", std::process::id());
        let cle = CleRunOnce::sous(&base);
        let resultat = std::panic::catch_unwind(|| {
            let t = tempfile::tempdir().unwrap();
            let s = sources(t.path());
            let e = exemple();
            let exe = Path::new(EXE);
            let mut messages: Vec<String> = Vec::new();
            let mut redemarrages = 0;

            // Non : instantané gardé, rien d'autre.
            let m = sauver_avec(
                &s,
                exe,
                &cle,
                &e,
                true,
                &mut |msg| {
                    messages.push(msg.into());
                    false
                },
                &mut || {
                    redemarrages += 1;
                    Ok(())
                },
            )
            .unwrap();
            assert!(m.starts_with("redémarrage annulé"), "{m}");
            assert_eq!(bureau::lire(&s.donnees).unwrap(), Some(e.clone()));
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );
            assert_eq!(redemarrages, 0);
            assert_eq!(messages.len(), 1);
            sans_secret(&messages[0]);
            assert!(messages[0].contains(&resume_capture(&e)));

            // Oui : RunOnce posé (avec --donnees : dossier temporaire), puis redémarrage.
            let m = sauver_avec(&s, exe, &cle, &e, true, &mut |_| true, &mut || {
                redemarrages += 1;
                Ok(())
            })
            .unwrap();
            assert!(m.starts_with("redémarrage demandé"), "{m}");
            assert_eq!(redemarrages, 1);
            let pose = registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap();
            assert_eq!(
                pose.as_deref(),
                Some(commande_runonce(exe, Some(&s.donnees)).as_str())
            );
            // Instantané redaté au « Oui », contenu inchangé sinon.
            let ecrit = bureau::lire(&s.donnees).unwrap().unwrap();
            assert_ne!(ecrit.pris_le, e.pris_le);
            assert!(!perime(&ecrit.pris_le, chrono::Utc::now()));
            assert_eq!(ecrit.fenetres, e.fenetres);

            // Redémarrage resté bloqué (valeur RunOnce encore posée), puis Non : la valeur est retirée,
            // pour que l'état refusé ne soit pas restauré au prochain démarrage.
            sauver_avec(&s, exe, &cle, &e, true, &mut |_| false, &mut || {
                panic!("aucun redémarrage attendu")
            })
            .unwrap();
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );

            // Oui, mais le redémarrage échoue : RunOnce retiré, erreur.
            let err = sauver_avec(&s, exe, &cle, &e, true, &mut |_| true, &mut || {
                Err("shutdown.exe a échoué (code 1190)".into())
            })
            .unwrap_err();
            assert!(err.contains("code 1190"), "{err}");
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );

            // Oui, mais commande trop longue : pas de redémarrage, rien de posé.
            let long = PathBuf::from(format!(r"C:\{}\session-dock.exe", "x".repeat(300)));
            let mut appele = false;
            let err = sauver_avec(&s, &long, &cle, &e, true, &mut |_| true, &mut || {
                appele = true;
                Ok(())
            })
            .unwrap_err();
            assert!(err.contains("trop longue") && !appele, "{err}");
            assert_eq!(
                registre::lire_texte(&cle.cle, VALEUR_RUNONCE).unwrap(),
                None
            );

            // Sans redémarrage : ni boîte ni RunOnce.
            let m = sauver_avec(
                &s,
                exe,
                &cle,
                &e,
                false,
                &mut |_| panic!("aucune boîte attendue"),
                &mut || panic!("aucun redémarrage attendu"),
            )
            .unwrap();
            assert!(m.starts_with("instantané écrit"));
            sans_secret(&m);
            // Journal : compteurs seulement.
            let j = std::fs::read_to_string(Journal::nouveau(&s.donnees).chemin).unwrap();
            assert_eq!(j.lines().count(), 6);
            sans_secret(&j);
        });
        supprimer_base(&base);
        resultat.unwrap();
        assert!(!cle_existe(&base), "base de test non supprimée");
    }

    #[test]
    fn redemarrer_interdit_dans_les_tests() {
        assert!(redemarrer().unwrap_err().contains("interdit"));
    }

    // ---- restauration -----------------------------------------------------------------------------

    #[test]
    fn restaurer_sans_instantane() {
        let t = tempfile::tempdir().unwrap();
        let s = sources(t.path());
        for a_blanc in [true, false] {
            let m = restaurer(&s, a_blanc).unwrap();
            assert!(m.contains("rien à restaurer"), "{m}");
        }
        // Rien n'est créé dans le dossier de données.
        assert!(!s.donnees.exists());
    }

    #[test]
    fn restaurer_a_blanc_plan_sans_consommer() {
        let t = tempfile::tempdir().unwrap();
        let s = sources(t.path());
        bureau::ecrire(&s.donnees, &exemple()).unwrap();
        let avant = std::fs::read(bureau::chemin(&s.donnees)).unwrap();
        let p = restaurer(&s, true).unwrap();
        assert!(p.starts_with("plan de restauration"), "{p}");
        assert!(
            p.contains("4 fenêtre(s) sauvegardée(s) dont 2 VS Code (2 session(s) Claude), 1 Explorateur, 1 autre(s) appli(s) ; 1 session(s) Claude sans fenêtre ; 1 fenêtre(s) écartée(s)"),
            "{p}"
        );
        assert!(
            p.contains("exes : Code.exe ×2, FACTICE.exe, explorer.exe"),
            "{p}"
        );
        sans_secret(&p);
        assert!(!p.contains(LIGNE_SECRETE) && !p.contains(r"C:\x"));
        // Fichier ni consommé ni modifié, aucun journal.
        assert_eq!(std::fs::read(bureau::chemin(&s.donnees)).unwrap(), avant);
        assert!(!bureau::chemin_consomme(&s.donnees).exists());
        assert!(!Journal::nouveau(&s.donnees).chemin.exists());
    }

    #[test]
    fn perime_selon_l_heure_de_demarrage() {
        let demarrage = chrono::DateTime::parse_from_rfc3339("2026-12-15T10:00:00Z")
            .unwrap()
            .with_timezone(&chrono::Utc);
        // Juste avant le démarrage, ou arrêt lent (mises à jour) : restauré.
        assert!(!perime("2026-12-15T09:59:00.000Z", demarrage));
        assert!(!perime("2026-12-15T08:00:01.000Z", demarrage));
        // Plus de 2 h avant (redémarrage annulé, puis redémarrage plus tard) : périmé.
        assert!(perime("2026-12-15T07:59:00.000Z", demarrage));
        assert!(perime("2026-12-13T10:00:00.000Z", demarrage));
        // Pris après ce démarrage, ou illisible : périmé.
        assert!(perime("2026-12-15T10:00:01.000Z", demarrage));
        assert!(perime("pas une date", demarrage));
        // Fuseau quelconque accepté.
        assert!(!perime("2026-12-15T10:58:00+01:00", demarrage));
    }

    #[test]
    fn restaurer_perime_consomme_sans_rien_ouvrir() {
        let t = tempfile::tempdir().unwrap();
        let s = sources(t.path());
        // Daté après ce démarrage (dans une heure) : périmé quel que soit le poste, rien n'est lancé.
        let mut e = exemple();
        e.pris_le = crate::compagnon::horodatage(chrono::Utc::now() + chrono::Duration::hours(1));
        bureau::ecrire(&s.donnees, &e).unwrap();
        let m = restaurer(&s, false).unwrap();
        assert!(m.contains("instantané périmé"), "{m}");
        assert!(!bureau::chemin(&s.donnees).exists());
        assert!(bureau::chemin_consomme(&s.donnees).exists());
        let journal = std::fs::read_to_string(Journal::nouveau(&s.donnees).chemin).unwrap();
        assert!(journal.contains("perime"), "{journal}");
        sans_secret(&journal);
    }

    #[test]
    fn restaurer_instantane_illisible_erreur_sans_contenu() {
        let t = tempfile::tempdir().unwrap();
        let s = sources(t.path());
        std::fs::create_dir_all(&s.donnees).unwrap();
        std::fs::write(bureau::chemin(&s.donnees), TITRE_SECRET).unwrap();
        let e = restaurer(&s, true).unwrap_err();
        assert!(e.contains("instantané invalide"), "{e}");
        sans_secret(&e);
    }

    #[test]
    fn recapitulatif_compteurs_et_exes_non_restaurees() {
        let r = |exe: &str, issue: Issue| ResultatFenetre {
            exe: exe.into(),
            issue,
        };
        let res = vec![
            r("Code.exe", Issue::Restauree),
            r(
                "Code.exe",
                Issue::NonRestauree("délai total dépassé".into()),
            ),
            r(
                "app.exe",
                Issue::RouverteNonPlacee("placement impossible".into()),
            ),
            r("app.exe", Issue::NonRestauree("lancement refusé".into())),
            r("Code.exe", Issue::NonRestauree("x".into())),
            r("b.exe", Issue::Ignoree("déjà ouverte".into())),
        ];
        let s = recapitulatif(&res, true);
        assert_eq!(
            s,
            "restauration : 1 restaurée(s), 1 rouverte(s) mais non placée(s) ou sessions non \
             reprises, 3 non restaurée(s), 1 ignorée(s)\nnon restaurées : Code.exe ×2, app.exe"
        );
        assert!(recapitulatif(&[], false).contains("barre des tâches non trouvée"));
    }

    /// Système simulé pour l'attente du bureau (le temps n'avance que par `attendre`).
    #[derive(Default)]
    struct Horloge(Duration);

    impl Systeme for Horloge {
        fn fenetres(&mut self) -> Vec<FenetreVue> {
            Vec::new()
        }
        fn lancer(&mut self, _: &str, _: Option<&str>) -> std::io::Result<u32> {
            panic!("rien à lancer")
        }
        fn ouvrir_explorateur(&mut self, _: &str) -> std::io::Result<()> {
            panic!("rien à ouvrir")
        }
        fn placer(&mut self, _: isize, _: &Placement) -> Result<(), String> {
            panic!("rien à placer")
        }
        fn attendre(&mut self, d: Duration) {
            self.0 += d;
        }
        fn ecoule(&self) -> Duration {
            self.0
        }
    }

    #[test]
    fn attente_du_bureau_bornee() {
        // Barre présente au bout de 3 s : prête, puis 10 s de pause.
        let mut h = Horloge::default();
        let mut appels = 0;
        let pret = attendre_bureau(&mut h, || {
            appels += 1;
            appels > 6
        });
        assert!(pret);
        assert_eq!(h.0, Duration::from_secs(3) + PAUSE_APRES_BUREAU);
        // Jamais présente : abandon à 2 min pile.
        let mut h = Horloge::default();
        assert!(!attendre_bureau(&mut h, || false));
        assert_eq!(h.0, ATTENTE_BUREAU_MAX);
    }

    #[test]
    fn barre_des_taches_lue_sans_erreur() {
        // Sur un poste ouvert elle existe ; sur un runner sans bureau, `false` : seul l'appel compte.
        let _ = barre_des_taches();
    }

    // ---- essai réel (poste) -----------------------------------------------------------------------

    /// La fenêtre `f` est-elle encore là, identique (même hwnd, pid, classe et titre) ? Un handle
    /// réattribué à une autre fenêtre ne compte pas.
    fn encore_la(f: &FenetreVue, visibles: &[FenetreVue]) -> bool {
        visibles.iter().any(|v| {
            v.hwnd == f.hwnd && v.pid == f.pid && v.classe == f.classe && v.titre == f.titre
        })
    }

    /// `WM_CLOSE` posté aux fenêtres de l'essai encore là, en plusieurs tours (l'Explorateur ne ferme
    /// que l'onglet actif par message), 15 s au plus. Rend le nombre de fenêtres restantes.
    fn fermer_fenetres(fenetres: &[FenetreVue]) -> usize {
        use windows_sys::Win32::UI::WindowsAndMessaging::{PostMessageW, WM_CLOSE};
        let fin = Instant::now() + Duration::from_secs(15);
        loop {
            let visibles = capture_bureau::fenetres_visibles();
            let restantes: Vec<&FenetreVue> = fenetres
                .iter()
                .filter(|f| encore_la(f, &visibles))
                .collect();
            if restantes.is_empty() || Instant::now() >= fin {
                return restantes.len();
            }
            for f in restantes {
                // SAFETY : uniquement des fenêtres ouvertes par l'essai, identité vérifiée ci-dessus.
                unsafe { PostMessageW(f.hwnd as _, WM_CLOSE, 0, 0) };
            }
            std::thread::sleep(Duration::from_millis(1500));
        }
    }

    /// Referme les fenêtres de l'essai quoi qu'il arrive (même sur échec).
    struct MesFenetres(Vec<FenetreVue>);

    impl Drop for MesFenetres {
        fn drop(&mut self) {
            fermer_fenetres(&self.0);
        }
    }

    fn msinfo32_vivant() -> bool {
        crate::processus::Instantane::prendre()
            .tous()
            .any(|p| p.nom.eq_ignore_ascii_case("msinfo32.exe"))
    }

    fn existe(h: isize) -> bool {
        use windows_sys::Win32::UI::WindowsAndMessaging::IsWindow;
        // SAFETY : simple test d'existence d'un handle.
        unsafe { IsWindow(h as _) != 0 }
    }

    /// Attend (30 s au plus) une fenêtre NEUVE (absente de `avant`) de msinfo32 et une de
    /// l'Explorateur sur le dossier `nom` ; `pid_msinfo` : pid exigé, s'il est connu.
    fn attendre_les_deux(
        avant: &std::collections::HashSet<isize>,
        nom: &str,
        pid_msinfo: Option<u32>,
    ) -> (Option<FenetreVue>, Option<FenetreVue>) {
        let fin = Instant::now() + Duration::from_secs(30);
        let (mut m, mut x) = (None, None);
        while (m.is_none() || x.is_none()) && Instant::now() < fin {
            let dossiers = explorateur::dossiers_ouverts();
            for v in capture_bureau::fenetres_visibles() {
                if avant.contains(&v.hwnd) {
                    continue;
                }
                let exe = v.exe.as_deref().map(bureau::nom_exe).unwrap_or_default();
                if m.is_none()
                    && exe.eq_ignore_ascii_case("msinfo32.exe")
                    && pid_msinfo.is_none_or(|p| p == v.pid)
                {
                    m = Some(v);
                } else if x.is_none()
                    && v.classe == restauration::CLASSE_EXPLORATEUR
                    && dossiers
                        .get(&v.hwnd)
                        .is_some_and(|d| bureau::nom_exe(d).eq_ignore_ascii_case(nom))
                {
                    x = Some(v);
                }
            }
            std::thread::sleep(Duration::from_millis(300));
        }
        (m, x)
    }

    fn normale_a(gauche: i32, haut: i32, droite: i32, bas: i32) -> Placement {
        Placement {
            show_cmd: 1,
            drapeaux: 0,
            min: (-1, -1),
            max: (-1, -1),
            normal: Rect {
                gauche,
                haut,
                droite,
                bas,
            },
        }
    }

    /// Placements relus par la capture (même lecture que l'instantané, correction d'ancrage comprise).
    fn placements_lus(hwnds: &[isize]) -> Vec<Option<Placement>> {
        let e = capture_bureau::capturer("essai".into());
        hwnds
            .iter()
            .map(|h| {
                e.fenetres
                    .iter()
                    .find(|f| f.hwnd == *h)
                    .map(|f| f.placement)
            })
            .collect()
    }

    fn meme_place(a: Option<Placement>, b: &Placement) -> bool {
        a.is_some_and(|a| a.show_cmd == b.show_cmd && a.normal == b.normal)
    }

    /// Essai réel : msinfo32 et une fenêtre de l'Explorateur sur `%TEMP%\sd-P1.6a\essai-<pid>`,
    /// placées, capturées (instantané réduit à ces 2 fenêtres, écrit dans `%TEMP%\sd-P1.6a\d`),
    /// fermées par hwnd exact, puis `restaurer` : rouvertes, placement relu égal, instantané consommé,
    /// refermées. N'affiche que des compteurs, des noms d'exe et des rectangles.
    /// `cargo test --lib redemarrage::tests::essai_reel_restaurer -- --exact --ignored --nocapture`
    #[test]
    #[ignore = "essai réel : ouvre msinfo32 et une fenêtre de l'Explorateur, les ferme, les restaure"]
    fn essai_reel_restaurer() {
        use std::collections::HashSet;
        capture_bureau::activer_dpi_par_ecran();
        assert!(
            !msinfo32_vivant(),
            "msinfo32 déjà ouvert : essai annulé (la restauration réclamerait sa fenêtre)"
        );
        let racine = std::env::temp_dir().join("sd-P1.6a");
        let nom = format!("essai-{}", std::process::id());
        let dossier = racine.join(&nom);
        let propres = racine.join(format!("donnees-{}", std::process::id()));
        let s = sources(&propres);
        // Nettoyage par chemins exacts, même si l'essai échoue : dossier d'essai, données propres au
        // pid, puis la racine si elle est vide.
        struct Nettoyage(Vec<PathBuf>, PathBuf);
        impl Drop for Nettoyage {
            fn drop(&mut self) {
                for d in &self.0 {
                    let _ = std::fs::remove_dir_all(d);
                }
                let _ = std::fs::remove_dir(&self.1);
            }
        }
        let _nettoyage = Nettoyage(vec![dossier.clone(), propres.clone()], racine.clone());
        std::fs::create_dir_all(&dossier).unwrap();
        std::fs::create_dir_all(&s.donnees).unwrap();
        for c in [
            bureau::chemin(&s.donnees),
            bureau::chemin_consomme(&s.donnees),
        ] {
            let _ = std::fs::remove_file(c);
        }
        let systeme = PathBuf::from(std::env::var_os("SystemRoot").expect("SystemRoot"));

        // 1. Ouverture des 2 fenêtres d'essai.
        let avant: HashSet<isize> = capture_bureau::fenetres_visibles()
            .into_iter()
            .map(|v| v.hwnd)
            .collect();
        let mut enfant = std::process::Command::new(systeme.join("System32").join("msinfo32.exe"))
            .spawn()
            .expect("msinfo32");
        explorateur::ouvrir(&dossier.to_string_lossy()).expect("Explorateur");
        let (m, x) = attendre_les_deux(&avant, &nom, Some(enfant.id()));
        let mut gardes = MesFenetres(m.iter().chain(x.iter()).cloned().collect());
        let (Some(m), Some(x)) = (m, x) else {
            panic!("fenêtres d'essai non apparues ({} sur 2)", gardes.0.len());
        };
        let poses = [
            normale_a(200, 150, 1000, 700),
            normale_a(300, 220, 1100, 780),
        ];
        restauration::placer(m.hwnd, &poses[0]).expect("placement msinfo32");
        restauration::placer(x.hwnd, &poses[1]).expect("placement Explorateur");
        std::thread::sleep(Duration::from_millis(500));

        // 2. Instantané réduit à ces 2 fenêtres (jamais celles de l'utilisateur).
        let dossiers = explorateur::dossiers_ouverts();
        let mut etat = capture_bureau::capturer(crate::compagnon::horodatage(chrono::Utc::now()));
        etat.fenetres
            .retain(|f| f.hwnd == m.hwnd || f.hwnd == x.hwnd);
        etat.ecartees.clear();
        etat.sessions_orphelines.clear();
        // Instantané daté juste avant le démarrage de Windows, comme après un vrai redémarrage
        // (sinon il serait jugé périmé).
        etat.pris_le =
            crate::compagnon::horodatage(heure_demarrage() - chrono::Duration::minutes(1));
        for (z, f) in etat.fenetres.iter_mut().enumerate() {
            f.ordre_z = z as u32;
            if let Genre::Explorateur { dossier } = &mut f.genre {
                *dossier = dossiers.get(&f.hwnd).cloned();
            }
        }
        assert_eq!(etat.fenetres.len(), 2, "fenêtres d'essai capturées");
        assert!(etat.fenetres.iter().all(|f| match &f.genre {
            Genre::Appli => bureau::nom_exe(&f.exe).eq_ignore_ascii_case("msinfo32.exe"),
            Genre::Explorateur { dossier } => dossier.is_some(),
            Genre::VsCode { .. } => false,
        }));
        let sauves: Vec<Placement> = [m.hwnd, x.hwnd]
            .iter()
            .map(|h| {
                etat.fenetres
                    .iter()
                    .find(|f| f.hwnd == *h)
                    .expect("capturée")
                    .placement
            })
            .collect();
        for (sauve, pose) in sauves.iter().zip(&poses) {
            assert!(
                meme_place(Some(*sauve), pose),
                "capture : {sauve:?} au lieu de {pose:?}"
            );
        }
        bureau::ecrire(&s.donnees, &etat).unwrap();

        // 3. Fermeture par hwnd exact (identité vérifiée), msinfo32 attendu par son pid.
        assert_eq!(
            fermer_fenetres(&gardes.0),
            0,
            "fenêtres d'essai non fermées"
        );
        let fin = Instant::now() + Duration::from_secs(10);
        while enfant.try_wait().ok().flatten().is_none() && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(200));
        }
        if enfant.try_wait().ok().flatten().is_none() {
            // Arrêt par le pid exact de notre enfant.
            let _ = enfant.kill();
            let _ = enfant.wait();
        }
        assert!(!existe(m.hwnd) && !existe(x.hwnd));
        assert!(
            !msinfo32_vivant(),
            "un msinfo32 tourne : restauration annulée"
        );

        // 4. Restauration (attente du bureau comprise).
        let avant: HashSet<isize> = capture_bureau::fenetres_visibles()
            .into_iter()
            .map(|v| v.hwnd)
            .collect();
        let t0 = Instant::now();
        let recap = restaurer(&s, false).expect("restaurer");
        let duree = t0.elapsed();
        let (m2, x2) = attendre_les_deux(&avant, &nom, None);
        gardes.0.extend(m2.iter().chain(x2.iter()).cloned());
        println!(
            "essai : restaurer en {:.1} s ; {recap}",
            duree.as_secs_f64()
        );
        let (Some(m2), Some(x2)) = (m2, x2) else {
            panic!("fenêtres non rouvertes");
        };
        let lus = placements_lus(&[m2.hwnd, x2.hwnd]);
        for (i, (lu, sauve)) in lus.iter().zip(&sauves).enumerate() {
            let n = lu.map(|p| p.normal);
            println!(
                "essai : fenêtre {i} : show_cmd relu {:?} (sauvé {}), normal relu {:?} (sauvé {:?})",
                lu.map(|p| p.show_cmd),
                sauve.show_cmd,
                n.map(|r| (r.gauche, r.haut, r.droite, r.bas)),
                (
                    sauve.normal.gauche,
                    sauve.normal.haut,
                    sauve.normal.droite,
                    sauve.normal.bas
                )
            );
        }
        let egaux = lus
            .iter()
            .zip(&sauves)
            .filter(|(l, s)| meme_place(**l, s))
            .count();
        let consomme =
            !bureau::chemin(&s.donnees).exists() && bureau::chemin_consomme(&s.donnees).is_file();

        // 5. Refermées.
        let restantes = fermer_fenetres(&gardes.0);
        gardes.0.clear();
        let fin = Instant::now() + Duration::from_secs(10);
        while msinfo32_vivant() && Instant::now() < fin {
            std::thread::sleep(Duration::from_millis(200));
        }
        println!(
            "essai : rouvertes 2/2, placements égaux {egaux}/2, instantané consommé {consomme}, \
             fenêtres restantes {restantes}, msinfo32 vivant {}",
            msinfo32_vivant()
        );
        assert_eq!(egaux, 2, "placement relu différent");
        assert!(consomme, "instantané non consommé");
        assert!(
            recap.starts_with("restauration : 2 restaurée(s)"),
            "{recap}"
        );
        assert_eq!(restantes, 0);
    }
}
