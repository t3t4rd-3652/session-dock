//! Zed : « Reprendre dans Zed » et « Ouvrir dans Zed », par la CLI `zed.exe` de l'installation.
//!
//! Ce que Zed 1.33.0 permet depuis l'extérieur (sources du tag `v1.33.0` de zed-industries/zed) :
//! - aucun lien ni option ne vise un fil d'agent donné : les liens `zed://agent` n'acceptent que
//!   `?prompt=` et créent un fil **neuf** (`crates/zed/src/zed/open_listener.rs:177`, `:230-241` ;
//!   `crates/zed/src/main.rs:1511-1531`) ; la CLI n'a aucune option d'agent ni de session ;
//! - une session Claude Code n'entre dans l'historique du panneau d'agent qu'après « Import Threads »
//!   (`crates/agent_ui/src/thread_import.rs:352-388`, `:855-889`) ; le fil importé s'ouvre ensuite par
//!   `session/load`, historique compris (`crates/agent_ui/src/conversation_view.rs:1464-1478`).
//!
//! Session Dock ouvre donc le **dossier** de la session dans Zed, et la conversation se rouvre depuis
//! l'historique de Zed. Toute cette politique tient dans [`reprendre`] : c'est elle qu'il faudra
//! changer le jour où Zed acceptera un identifiant de session.
//!
//! Juste avant l'ouverture, la synchro des fils (`zed_synchro`) range dans la barre des fils de Zed les
//! conversations ouvertes dans VS Code pour ce dossier, et seulement elles (Zed fermé seulement).
//!
//! Lancement : `zed.exe [arguments propres] --existing <dossier>`. Le drapeau est explicite : sans
//! lui, quand une fenêtre de Zed est ouverte et que `cli_default_open_behavior` n'est pas réglé, Zed
//! **écrit** ce réglage dans le `settings.json` de l'utilisateur (`open_listener.rs:648`, `:773-798`).
//! `--existing` est le comportement par défaut documenté de Zed (dossier ajouté à la fenêtre
//! courante, ou fenêtre déjà ouverte sur ce dossier réutilisée). La CLI rend le code de sortie de
//! l'ouverture (`open_listener.rs:689`) : il est attendu, avec un délai borné.

use crate::chemins::{self, Hote};
use crate::lien::est_uuid;
use crate::reprise::PresenceAction;
use std::ffi::OsStr;
use std::fmt;
use std::io;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::{Duration, Instant};

/// Attente maximale de la réponse de Zed (premier démarrage compris).
pub const DELAI_REPONSE: Duration = Duration::from_secs(30);

/// Chemin, à partir d'une racine d'installation, de la CLI de Zed.
const CLI: [&str; 2] = ["bin", "zed.exe"];

/// Préfixes que la CLI de Zed traite comme des liens et non comme des chemins.
const PREFIXES_LIENS: [&str; 5] = ["zed://", "http://", "https://", "file://", "ssh://"];

/// Commande de lancement de Zed (CLI et arguments ajoutés à chaque appel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandeZed {
    pub exe: PathBuf,
    /// Ex. `--user-data-dir <d>` pour une instance isolée (essais).
    pub args: Vec<String>,
}

/// Emplacements où chercher la CLI, dans l'ordre : installation utilisateur, installation machine,
/// puis chaque dossier du PATH.
pub fn candidats(
    localappdata: Option<&OsStr>,
    programfiles: Option<&OsStr>,
    path: Option<&OsStr>,
) -> Vec<PathBuf> {
    let mut v = Vec::new();
    if let Some(l) = localappdata.filter(|x| !x.is_empty()) {
        v.push(
            PathBuf::from(l)
                .join("Programs")
                .join("Zed")
                .join(CLI[0])
                .join(CLI[1]),
        );
    }
    if let Some(p) = programfiles.filter(|x| !x.is_empty()) {
        v.push(PathBuf::from(p).join("Zed").join(CLI[0]).join(CLI[1]));
    }
    if let Some(path) = path {
        v.extend(std::env::split_paths(path).map(|d| d.join(CLI[1])));
    }
    v
}

/// La CLI de Zed telle que l'installe Zed : `<racine>\bin\zed.exe` à côté de `<racine>\Zed.exe`.
/// (Sous Windows, `<racine>\zed.exe` désigne aussi l'éditeur lui-même, qui n'a pas les options de la
/// CLI : un dossier du PATH qui ne contient que l'éditeur est écarté.)
pub fn est_cli_zed(p: &Path) -> bool {
    p.is_file()
        && p.parent()
            .filter(|b| {
                b.file_name()
                    .is_some_and(|n| n.eq_ignore_ascii_case(CLI[0]))
            })
            .and_then(Path::parent)
            .is_some_and(|racine| racine.join("Zed.exe").is_file())
}

impl CommandeZed {
    /// CLI imposée (`--zed-exe`, `SESSION_DOCK_ZED_EXE`) si le fichier existe, sinon la première CLI
    /// trouvée parmi les [`candidats`] de l'environnement. `None` : Zed n'est pas installé.
    pub fn trouver(exe_impose: Option<PathBuf>, args: Vec<String>) -> Option<CommandeZed> {
        let exe = match exe_impose {
            Some(e) => e.is_file().then_some(e)?,
            None => candidats(
                std::env::var_os("LOCALAPPDATA").as_deref(),
                std::env::var_os("ProgramFiles").as_deref(),
                std::env::var_os("PATH").as_deref(),
            )
            .into_iter()
            .find(|c| est_cli_zed(c))?,
        };
        Some(CommandeZed { exe, args })
    }

    /// Arguments complets pour ouvrir un dossier (ou mettre au premier plan sa fenêtre).
    pub fn args_ouvrir(&self, dossier: &str) -> Vec<String> {
        let mut a = self.args.clone();
        a.push("--existing".into());
        a.push(dossier.to_string());
        a
    }

    /// `zed.exe --existing <dossier>`, puis attente du code de sortie de la CLI (au plus `delai`).
    pub fn ouvrir_dossier(&self, dossier: &str, delai: Duration) -> Result<(), ErreurZed> {
        if !dossier_admis(dossier) {
            return Err(ErreurZed::DossierRefuse);
        }
        let mut c = Command::new(&self.exe);
        c.args(self.args_ouvrir(dossier))
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // CREATE_NO_WINDOW | CREATE_NEW_PROCESS_GROUP : la CLI est une application console, sans
            // fenêtre ici ; Zed (lancé par elle) ne dépend pas de la vie de Session Dock.
            c.creation_flags(0x0800_0000 | 0x0000_0200);
            crate::vscode::proteger_entrees_sorties();
        }
        let mut enfant = c.spawn().map_err(ErreurZed::Lancement)?;
        let t0 = Instant::now();
        loop {
            match enfant.try_wait() {
                Ok(Some(st)) if st.success() => return Ok(()),
                Ok(Some(st)) => return Err(ErreurZed::Code(st.code())),
                Ok(None) if t0.elapsed() >= delai => return Err(ErreurZed::DelaiDepasse),
                Ok(None) => std::thread::sleep(Duration::from_millis(100)),
                Err(e) => return Err(ErreurZed::Lancement(e)),
            }
        }
    }
}

/// Échec de `zed.exe --existing <dossier>`.
#[derive(Debug)]
pub enum ErreurZed {
    DossierRefuse,
    Lancement(io::Error),
    Code(Option<i32>),
    /// La CLI n'a pas rendu la main à temps : rien n'est arrêté, l'ouverture n'est pas vérifiée.
    DelaiDepasse,
}

impl fmt::Display for ErreurZed {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErreurZed::DossierRefuse => write!(f, "chemin refusé (chemin absolu attendu)"),
            ErreurZed::Lancement(e) => write!(f, "Zed ne se lance pas ({e})"),
            ErreurZed::Code(Some(n)) => write!(f, "Zed a refusé l'ouverture (code {n})"),
            ErreurZed::Code(None) => write!(f, "Zed a refusé l'ouverture"),
            ErreurZed::DelaiDepasse => write!(
                f,
                "Zed n'a pas confirmé l'ouverture en {} s",
                DELAI_REPONSE.as_secs()
            ),
        }
    }
}

/// Dossier transmis à la CLI : chemin absolu Windows (`X:\…`) ou UNC (`\\serveur\…`), sans caractère de
/// contrôle. Il vient d'une transcription : ni option (`-…`), ni lien (`zed://…`, `file://…`).
pub fn dossier_admis(d: &str) -> bool {
    let b = d.as_bytes();
    let lecteur = b.len() >= 3 && b[0].is_ascii_alphabetic() && b[1] == b':' && b[2] == b'\\';
    let unc = d.starts_with("\\\\") && d.len() > 2;
    (lecteur || unc)
        && !d.chars().any(char::is_control)
        && !PREFIXES_LIENS.iter().any(|p| d.starts_with(p))
}

/// Ce dont « Reprendre dans Zed » a besoin du monde réel (doublé dans les tests).
pub trait EnvironnementZed {
    /// Processus `claude` qui tient la session, si elle est ouverte quelque part (VS Code, terminal).
    fn session_ouverte(&mut self, session_id: &str) -> Option<u32>;
    fn presence(&mut self, dossier: &str) -> PresenceAction;
    fn transcription_presente(&mut self, session_id: &str) -> bool;
    fn ouvrir_dans_zed(&mut self, dossier: &str) -> Result<(), ErreurZed>;
    /// Synchro des fils du dossier dans la base de Zed (`zed_synchro`), juste avant l'ouverture ; rend
    /// son compte rendu (compteurs seulement).
    fn synchroniser(&mut self, dossier: &str) -> Option<String>;
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum IssueZed {
    /// Zed a confirmé l'ouverture du dossier (code de sortie 0 de la CLI).
    DossierOuvert,
    /// Rien n'a été lancé.
    Refus(String),
    Echec(String),
    /// Zed lancé, sans confirmation dans le délai.
    NonVerifie(String),
}

impl IssueZed {
    pub fn code(&self) -> &'static str {
        match self {
            IssueZed::DossierOuvert => "zed-dossier-ouvert",
            IssueZed::Refus(_) => "zed-refus",
            IssueZed::Echec(_) => "zed-echec",
            IssueZed::NonVerifie(_) => "zed-non-verifie",
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RapportZed {
    pub session_id: String,
    pub dossier: String,
    pub issue: IssueZed,
    /// Compte rendu de la synchro des fils, faite avant l'ouverture (`None` : pas faite, refus).
    pub synchro: Option<String>,
}

impl RapportZed {
    pub fn message(&self) -> String {
        let m = match &self.issue {
            IssueZed::DossierOuvert => format!("dossier ouvert dans Zed : {}", self.dossier),
            IssueZed::Refus(m) => format!("refus : {m}"),
            IssueZed::Echec(m) => format!("échec : {m}"),
            IssueZed::NonVerifie(m) => format!("non vérifié : {m}"),
        };
        match &self.synchro {
            Some(s) => format!("{m} ; {s}"),
            None => m,
        }
    }
}

/// Marche à suivre dans Zed 1.33 pour rouvrir la conversation, une fois le dossier ouvert.
pub fn marche_a_suivre(titre: Option<&str>) -> String {
    let fil = match titre {
        Some(t) if !t.trim().is_empty() => {
            format!("« {} »", crate::formats_claude::tronquer(t, 60))
        }
        _ => "la conversation".into(),
    };
    format!(
        "Dans Zed : barre des fils › horloge (Show Thread History), puis {fil}. \
         Absente ? « Import Threads » › Claude Agent, une fois par nouvelle session."
    )
}

/// « Reprendre dans Zed » : contrôles, puis ouverture du dossier de la session dans Zed.
///
/// 1. Identifiant valide ; dossier sur l'hôte Windows (Claude Agent de Zed lit le `~/.claude` de
///    Windows ; un projet WSL n'y est pas pris en charge) et de forme admise.
/// 2. Session ouverte ailleurs → refus : claude-agent-acp n'empêche pas un second écrivain pour un
///    client qui ne le demande pas, et Zed 1.33 ne le demande pas ; la conversation serait écrite par
///    deux processus.
/// 3. Dossier joignable et transcription présente (sinon il n'y a rien à rouvrir).
/// 4. Synchro des fils du dossier (`zed_synchro` : conversations ouvertes dans VS Code affichées dans
///    la barre des fils de Zed, Zed fermé seulement), quelle qu'en soit l'issue.
/// 5. `zed.exe --existing <dossier>` ; code de sortie 0 → dossier ouvert.
pub fn reprendre<E: EnvironnementZed>(env: &mut E, session_id: &str, dossier: &str) -> RapportZed {
    let dossier = chemins::normaliser(dossier);
    let fin = |issue: IssueZed| RapportZed {
        session_id: session_id.to_string(),
        dossier: dossier.clone(),
        issue,
        synchro: None,
    };
    if !est_uuid(session_id) {
        return fin(IssueZed::Refus(
            "identifiant de session invalide (UUID attendu)".into(),
        ));
    }
    if matches!(chemins::hote(&dossier), Hote::Wsl { .. }) {
        return fin(IssueZed::Refus(
            "projet WSL : non pris en charge dans Zed (Claude Agent y lit les sessions de Windows)"
                .into(),
        ));
    }
    if !dossier_admis(&dossier) {
        return fin(IssueZed::Refus(
            "dossier refusé (chemin absolu attendu)".into(),
        ));
    }
    let id = session_id.to_ascii_lowercase();
    if let Some(pid) = env.session_ouverte(&id) {
        return fin(IssueZed::Refus(format!(
            "session ouverte ailleurs (claude {pid}) : fermez-la avant de la reprendre dans Zed"
        )));
    }
    match env.presence(&dossier) {
        PresenceAction::Present => {}
        PresenceAction::Introuvable => return fin(IssueZed::Refus("dossier introuvable".into())),
        PresenceAction::HoteWslIndisponible => {
            return fin(IssueZed::Refus("hôte WSL indisponible".into()));
        }
        PresenceAction::DelaiDepasse => {
            return fin(IssueZed::Refus(
                "dossier injoignable (délai dépassé)".into(),
            ));
        }
    }
    if !env.transcription_presente(&id) {
        return fin(IssueZed::Refus(
            "conversation effacée : rien à rouvrir dans Zed".into(),
        ));
    }
    let synchro = env.synchroniser(&dossier);
    let mut r = match env.ouvrir_dans_zed(&dossier) {
        Ok(()) => fin(IssueZed::DossierOuvert),
        Err(e @ ErreurZed::DelaiDepasse) => fin(IssueZed::NonVerifie(e.to_string())),
        Err(e) => fin(IssueZed::Echec(e.to_string())),
    };
    r.synchro = synchro;
    r
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::ffi::OsString;
    use std::fs;

    /// Identifiant synthétique (aucune vraie session).
    const ID: &str = "00000000-0000-4000-8000-000000000001";

    fn installer(racine: &Path) -> PathBuf {
        fs::create_dir_all(racine.join("bin")).unwrap();
        fs::write(racine.join("Zed.exe"), b"").unwrap();
        fs::write(racine.join("bin").join("zed.exe"), b"").unwrap();
        racine.join("bin").join("zed.exe")
    }

    #[test]
    fn commande_ouvrir_explicite() {
        let z = CommandeZed {
            exe: PathBuf::from("C:\\Z\\bin\\zed.exe"),
            args: vec![],
        };
        assert_eq!(
            z.args_ouvrir("D:\\Projets\\demo"),
            vec!["--existing", "D:\\Projets\\demo"]
        );
        // arguments propres (instance isolée) en tête, drapeau explicite juste avant le dossier
        let z = CommandeZed {
            args: vec!["--user-data-dir".into(), "C:\\T\\zed".into()],
            ..z
        };
        assert_eq!(
            z.args_ouvrir("\\\\srv\\partage\\p"),
            vec![
                "--user-data-dir",
                "C:\\T\\zed",
                "--existing",
                "\\\\srv\\partage\\p"
            ]
        );
    }

    #[test]
    fn candidats_dans_l_ordre() {
        let path = std::env::join_paths(["C:\\a", "C:\\b"]).unwrap();
        let v = candidats(
            Some(OsStr::new("C:\\L")),
            Some(OsStr::new("C:\\PF")),
            Some(&path),
        );
        assert_eq!(
            v,
            vec![
                PathBuf::from("C:\\L\\Programs\\Zed\\bin\\zed.exe"),
                PathBuf::from("C:\\PF\\Zed\\bin\\zed.exe"),
                PathBuf::from("C:\\a\\zed.exe"),
                PathBuf::from("C:\\b\\zed.exe"),
            ]
        );
        // variables absentes ou vides : rien
        assert!(candidats(None, Some(&OsString::new()), None).is_empty());
    }

    #[test]
    fn detection_installation_utilisateur() {
        let t = tempfile::tempdir().unwrap();
        let cli = installer(&t.path().join("Programs").join("Zed"));
        let trouve = candidats(Some(t.path().as_os_str()), None, None)
            .into_iter()
            .find(|c| est_cli_zed(c));
        assert_eq!(trouve, Some(cli));
    }

    #[test]
    fn detection_par_le_path_et_editeur_seul_ecarte() {
        let t = tempfile::tempdir().unwrap();
        let cli = installer(&t.path().join("Zed"));
        // dossier de l'éditeur dans le PATH : `zed.exe` y désigne Zed.exe, pas la CLI
        let path =
            std::env::join_paths([t.path().join("Zed"), t.path().join("Zed").join("bin")]).unwrap();
        let v = candidats(None, None, Some(&path));
        assert!(!est_cli_zed(&v[0]), "l'éditeur n'est pas la CLI");
        assert_eq!(v.into_iter().find(|c| est_cli_zed(c)), Some(cli));
    }

    #[test]
    fn zed_absent() {
        let t = tempfile::tempdir().unwrap();
        let path = std::env::join_paths([t.path()]).unwrap();
        assert!(
            candidats(Some(t.path().as_os_str()), None, Some(&path))
                .iter()
                .all(|c| !est_cli_zed(c))
        );
        // CLI imposée absente : Zed considéré comme non installé (bouton désactivé)
        assert_eq!(
            CommandeZed::trouver(Some(t.path().join("absent").join("zed.exe")), vec![]),
            None
        );
        // CLI imposée présente : retenue telle quelle
        let cli = installer(&t.path().join("Zed"));
        assert_eq!(
            CommandeZed::trouver(Some(cli.clone()), vec!["--x".into()]),
            Some(CommandeZed {
                exe: cli,
                args: vec!["--x".into()]
            })
        );
    }

    #[test]
    fn dossiers_admis_et_refuses() {
        for bon in [
            "C:\\p",
            "d:\\Projets\\a b",
            "\\\\wsl.localhost\\Debian\\x",
            "\\\\srv\\s",
        ] {
            assert!(dossier_admis(bon), "{bon}");
        }
        for mauvais in [
            "",
            "-n",
            "--existing",
            "relatif\\p",
            "C:",
            "C:p",
            "\\\\",
            "zed://agent",
            "file://C:/x",
            "C:\\p\nC:\\q",
        ] {
            assert!(!dossier_admis(mauvais), "{mauvais:?}");
        }
    }

    #[test]
    fn lancement_impossible_signale() {
        let t = tempfile::tempdir().unwrap();
        // fichier présent mais pas un exécutable : échec de lancement, pas de panique
        let faux = t.path().join("zed.exe");
        fs::write(&faux, b"pas un exe").unwrap();
        let z = CommandeZed {
            exe: faux,
            args: vec![],
        };
        let e = z
            .ouvrir_dossier(&t.path().to_string_lossy(), Duration::from_secs(2))
            .unwrap_err();
        assert!(matches!(e, ErreurZed::Lancement(_)), "{e:?}");
        assert!(matches!(
            z.ouvrir_dossier("-n", Duration::from_secs(2)),
            Err(ErreurZed::DossierRefuse)
        ));
    }

    /// Double de l'environnement : ce qui est vu, et ce qui a été lancé.
    struct Double {
        ouverte: Option<u32>,
        presence: PresenceAction,
        transcription: bool,
        reponse: Option<ErreurZed>,
        lances: Vec<String>,
        /// Appels dans l'ordre : `synchro <dossier>` puis `ouvrir <dossier>`.
        appels: Vec<String>,
    }

    impl Double {
        fn neuf() -> Double {
            Double {
                ouverte: None,
                presence: PresenceAction::Present,
                transcription: true,
                reponse: None,
                lances: vec![],
                appels: vec![],
            }
        }
    }

    impl EnvironnementZed for Double {
        fn session_ouverte(&mut self, _id: &str) -> Option<u32> {
            self.ouverte
        }
        fn presence(&mut self, _d: &str) -> PresenceAction {
            self.presence.clone()
        }
        fn transcription_presente(&mut self, _id: &str) -> bool {
            self.transcription
        }
        fn ouvrir_dans_zed(&mut self, d: &str) -> Result<(), ErreurZed> {
            self.lances.push(d.to_string());
            self.appels.push(format!("ouvrir {d}"));
            match self.reponse.take() {
                None => Ok(()),
                Some(e) => Err(e),
            }
        }
        fn synchroniser(&mut self, d: &str) -> Option<String> {
            self.appels.push(format!("synchro {d}"));
            Some("Zed : 1 conversation affichée de VS Code".into())
        }
    }

    #[test]
    fn synchro_juste_avant_l_ouverture_et_jamais_sur_refus() {
        let mut e = Double::neuf();
        let r = reprendre(&mut e, ID, "D:\\p");
        assert_eq!(e.appels, vec!["synchro D:\\p", "ouvrir D:\\p"]);
        assert!(
            r.message().contains("1 conversation affichée"),
            "{}",
            r.message()
        );
        // ouverture en échec : la synchro faite est quand même rapportée
        let mut e = Double::neuf();
        e.reponse = Some(ErreurZed::Code(Some(1)));
        assert!(reprendre(&mut e, ID, "D:\\p").synchro.is_some());
        // refus : ni synchro ni ouverture
        let mut e = Double::neuf();
        e.ouverte = Some(4242);
        let r = reprendre(&mut e, ID, "D:\\p");
        assert!(e.appels.is_empty());
        assert_eq!(r.synchro, None);
    }

    #[test]
    fn reprise_ouvre_le_dossier_normalise() {
        let mut e = Double::neuf();
        let r = reprendre(&mut e, &ID.to_uppercase(), "D:/Projets/demo/");
        assert_eq!(r.issue, IssueZed::DossierOuvert);
        assert_eq!(e.lances, vec![chemins::normaliser("D:/Projets/demo/")]);
        assert_eq!(r.issue.code(), "zed-dossier-ouvert");
    }

    /// Réglage du double propre à un cas de test.
    type Regler = Box<dyn Fn(&mut Double)>;

    #[test]
    fn reprise_refusee_sans_rien_lancer() {
        let cas: Vec<(&str, &str, Regler)> = vec![
            ("pas-un-uuid", "D:\\p", Box::new(|_| {})),
            (
                ID,
                "\\\\wsl.localhost\\Debian\\home\\u\\p",
                Box::new(|_| {}),
            ),
            (ID, "relatif", Box::new(|_| {})),
            (ID, "D:\\p", Box::new(|e| e.ouverte = Some(4242))),
            (
                ID,
                "D:\\p",
                Box::new(|e| e.presence = PresenceAction::Introuvable),
            ),
            (ID, "D:\\p", Box::new(|e| e.transcription = false)),
        ];
        for (id, d, regler) in cas {
            let mut e = Double::neuf();
            regler(&mut e);
            let r = reprendre(&mut e, id, d);
            assert!(matches!(r.issue, IssueZed::Refus(_)), "{id} {d} : {r:?}");
            assert!(e.lances.is_empty(), "{id} {d} : Zed lancé");
        }
        let mut e = Double::neuf();
        e.ouverte = Some(4242);
        assert!(reprendre(&mut e, ID, "D:\\p").message().contains("4242"));
    }

    #[test]
    fn reprise_echec_et_delai() {
        let mut e = Double::neuf();
        e.reponse = Some(ErreurZed::Code(Some(1)));
        assert!(matches!(
            reprendre(&mut e, ID, "D:\\p").issue,
            IssueZed::Echec(_)
        ));
        let mut e = Double::neuf();
        e.reponse = Some(ErreurZed::DelaiDepasse);
        assert!(matches!(
            reprendre(&mut e, ID, "D:\\p").issue,
            IssueZed::NonVerifie(_)
        ));
    }

    #[test]
    fn marche_a_suivre_nomme_le_fil() {
        let m = marche_a_suivre(Some("Export CSV"));
        assert!(
            m.contains("« Export CSV »") && m.contains("Import Threads"),
            "{m}"
        );
        assert!(marche_a_suivre(None).contains("la conversation"));
    }
}
