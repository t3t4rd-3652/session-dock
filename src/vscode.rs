//! VS Code : lancement de `Code.exe` et correspondance fenêtre ↔ hôte d'extensions.
//!
//! - Session Dock appelle toujours `Code.exe [arguments propres] <dossier>` et
//!   `Code.exe [arguments propres] --open-url -- <lien>` : jamais le gestionnaire `vscode://` du registre
//!   ni `ShellExecute`, qui viseraient l'instance normale même pendant un essai isolé.
//!   `ELECTRON_RUN_AS_NODE` est retiré de l'environnement (sinon `Code.exe` quitte sans fenêtre).
//! - Aucune fenêtre n'est fermée ni signalée d'ici : ni `WM_CLOSE`, ni aucun message Win32.
//! - Correspondance : `<logs>\<session>\window<N>\exthost\exthost.log` contient
//!   « Extension host with pid P started » : la fenêtre `N` (paramètre `windowId`) a l'hôte `P`, parent des
//!   `claude.exe` de la fenêtre.

use crate::lien::LienSession;
use std::collections::{BTreeSet, HashMap};
use std::fs;
use std::io::{self, BufRead, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

/// Commande de lancement de VS Code (exécutable et arguments ajoutés à chaque appel).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct CommandeCode {
    pub exe: PathBuf,
    /// Ex. `--user-data-dir <d> --extensions-dir <e>` pour une instance isolée (essais).
    pub args: Vec<String>,
}

impl CommandeCode {
    /// `Code.exe` de l'installation utilisateur, sinon machine, sinon déduit de `code.cmd` dans le PATH.
    pub fn trouver(exe_impose: Option<PathBuf>, args: Vec<String>) -> Option<CommandeCode> {
        if let Some(e) = exe_impose {
            return Some(CommandeCode { exe: e, args });
        }
        let mut candidats = Vec::new();
        if let Some(l) = std::env::var_os("LOCALAPPDATA") {
            candidats.push(
                PathBuf::from(l)
                    .join("Programs")
                    .join("Microsoft VS Code")
                    .join("Code.exe"),
            );
        }
        for v in ["ProgramFiles", "ProgramFiles(x86)"] {
            if let Some(p) = std::env::var_os(v) {
                candidats.push(PathBuf::from(p).join("Microsoft VS Code").join("Code.exe"));
            }
        }
        if let Some(path) = std::env::var_os("PATH") {
            for d in std::env::split_paths(&path) {
                if d.join("code.cmd").is_file()
                    && let Some(parent) = d.parent()
                {
                    candidats.push(parent.join("Code.exe"));
                }
            }
        }
        candidats
            .into_iter()
            .find(|c| c.is_file())
            .map(|exe| CommandeCode { exe, args })
    }

    /// Valeur de `--user-data-dir` dans les arguments, si présente.
    pub fn user_data_dir(&self) -> Option<PathBuf> {
        let mut it = self.args.iter();
        while let Some(a) = it.next() {
            if a == "--user-data-dir" {
                return it.next().map(PathBuf::from);
            }
            if let Some(v) = a.strip_prefix("--user-data-dir=") {
                return Some(PathBuf::from(v));
            }
        }
        None
    }

    /// Dossier des journaux : `<user-data-dir>\logs`, sinon `%APPDATA%\Code\logs`.
    pub fn dossier_logs(&self) -> Option<PathBuf> {
        if let Some(u) = self.user_data_dir() {
            return Some(u.join("logs"));
        }
        std::env::var_os("APPDATA").map(|a| PathBuf::from(a).join("Code").join("logs"))
    }

    /// Arguments complets pour ouvrir (ou mettre au premier plan) un dossier : sans `-n`.
    pub fn args_ouvrir(&self, dossier: &str) -> Vec<String> {
        let mut a = self.args.clone();
        a.push(dossier.to_string());
        a
    }

    /// Arguments complets pour envoyer un lien.
    pub fn args_lien(&self, lien: &LienSession) -> Vec<String> {
        let mut a = self.args.clone();
        a.push("--open-url".into());
        a.push("--".into());
        a.push(lien.url());
        a
    }

    pub fn ouvrir_dossier(&self, dossier: &str) -> io::Result<u32> {
        self.lancer(&self.args_ouvrir(dossier))
    }

    pub fn envoyer_lien(&self, lien: &LienSession) -> io::Result<u32> {
        // Dernier contrôle de forme avant envoi.
        crate::lien::valider_url(&lien.url()).map_err(|e| io::Error::other(e.to_string()))?;
        self.lancer(&self.args_lien(lien))
    }

    fn lancer(&self, args: &[String]) -> io::Result<u32> {
        let mut c = Command::new(&self.exe);
        c.args(args)
            .env_remove("ELECTRON_RUN_AS_NODE")
            .stdin(Stdio::null())
            .stdout(Stdio::null())
            .stderr(Stdio::null());
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            // DETACHED_PROCESS | CREATE_NEW_PROCESS_GROUP : VS Code ne dépend pas de la vie de Session Dock.
            c.creation_flags(0x0000_0008 | 0x0000_0200);
            // Nos propres entrées-sorties ne doivent pas être héritées : un Code.exe qui devient le
            // processus principal garderait sinon le tube de l'appelant ouvert (le terminal attendrait).
            proteger_entrees_sorties();
        }
        let enfant = c.spawn()?;
        // Pas d'attente : si ce Code.exe devient le processus principal de VS Code, il reste vivant.
        Ok(enfant.id())
    }
}

/// Retire le drapeau d'héritage des descripteurs standard de Session Dock (lecture seule de leur état sinon).
#[cfg(windows)]
pub(crate) fn proteger_entrees_sorties() {
    use windows_sys::Win32::Foundation::{
        HANDLE_FLAG_INHERIT, INVALID_HANDLE_VALUE, SetHandleInformation,
    };
    use windows_sys::Win32::System::Console::{
        GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
    };
    for n in [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE] {
        // SAFETY : handles standard du processus ; seul le drapeau d'héritage change.
        unsafe {
            let h = GetStdHandle(n);
            if !h.is_null() && h != INVALID_HANDLE_VALUE {
                SetHandleInformation(h, HANDLE_FLAG_INHERIT, 0);
            }
        }
    }
}

/// Dossier de journaux de la session courante du processus principal : le plus récent qui a des
/// sous-dossiers `window*` (les `Code.exe` relais créent des dossiers sans fenêtre).
pub fn session_logs_courante(base: &Path) -> Option<PathBuf> {
    let mut v: Vec<PathBuf> = fs::read_dir(base)
        .ok()?
        .flatten()
        .filter(|e| e.file_type().map(|t| t.is_dir()).unwrap_or(false))
        .map(|e| e.path())
        .filter(|p| !fenetres_existantes(p).is_empty())
        .collect();
    v.sort();
    v.pop()
}

/// Numéros des dossiers `window<N>`.
pub fn fenetres_existantes(session: &Path) -> BTreeSet<u32> {
    let Ok(it) = fs::read_dir(session) else {
        return BTreeSet::new();
    };
    it.flatten()
        .filter_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.strip_prefix("window")?.parse::<u32>().ok()
        })
        .collect()
}

/// PID d'hôte d'extensions annoncés dans une ligne de `exthost.log`.
pub fn pid_hote_dans(ligne: &str) -> Option<u32> {
    let i = ligne.find("Extension host with pid ")?;
    let reste = &ligne[i + "Extension host with pid ".len()..];
    let n: String = reste.chars().take_while(|c| c.is_ascii_digit()).collect();
    if !reste[n.len()..].trim_start().starts_with("started") {
        return None;
    }
    n.parse().ok()
}

/// Heure d'une ligne de journal de VS Code (préfixe « AAAA-MM-JJ HH:MM:SS.mmm », heure locale), en
/// millisecondes depuis l'époque Unix. Préfixe absent ou illisible : `None`.
pub fn heure_ligne_ms(ligne: &str) -> Option<i64> {
    use chrono::TimeZone;
    let p = ligne.get(..23)?;
    let n = chrono::NaiveDateTime::parse_from_str(p, "%Y-%m-%d %H:%M:%S%.3f").ok()?;
    chrono::Local
        .from_local_datetime(&n)
        .earliest()
        .map(|d| d.timestamp_millis())
}

/// Hôtes lus dans un `exthost.log` : (PID de l'hôte, heure de la ligne « started » en ms Unix).
type HotesLus = Vec<(u32, Option<i64>)>;

/// Cache incrémental des journaux `exthost.log` (un fichier n'est relu que pour sa partie neuve).
#[derive(Debug, Default)]
pub struct CacheJournaux {
    /// fichier -> (octets lus, hôtes lus)
    fichiers: HashMap<PathBuf, (u64, HotesLus)>,
}

impl CacheJournaux {
    /// hôte d'extensions -> numéro de fenêtre, pour la session de journaux donnée.
    pub fn fenetres_par_hote(&mut self, session: &Path) -> HashMap<u32, u32> {
        self.hotes_journaux(session)
            .into_iter()
            .map(|(p, (n, _))| (p, n))
            .collect()
    }

    /// hôte d'extensions -> (numéro de fenêtre, heure de la ligne « Extension host with pid P started »).
    /// Les journaux gardent les hôtes des fenêtres fermées jusqu'au redémarrage de VS Code : l'appelant
    /// vérifie l'identité du processus (`decouverte::hote_journal_credible`).
    pub fn hotes_journaux(&mut self, session: &Path) -> HashMap<u32, (u32, Option<i64>)> {
        let mut m = HashMap::new();
        for n in fenetres_existantes(session) {
            let f = session
                .join(format!("window{n}"))
                .join("exthost")
                .join("exthost.log");
            for (p, t) in self.pids(&f) {
                m.insert(p, (n, t));
            }
        }
        m
    }

    fn pids(&mut self, f: &Path) -> HotesLus {
        let taille = fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        let (mut deja, mut pids) = self.fichiers.get(f).cloned().unwrap_or((0, Vec::new()));
        if taille < deja {
            deja = 0;
            pids.clear();
        }
        if taille > deja
            && let Ok(fh) = fs::File::open(f)
        {
            let mut r = io::BufReader::new(fh);
            if r.seek(SeekFrom::Start(deja)).is_ok() {
                let mut lu = deja;
                let mut ligne = String::new();
                loop {
                    ligne.clear();
                    match r.read_line(&mut ligne) {
                        Ok(0) | Err(_) => break,
                        Ok(n) => {
                            if !ligne.ends_with('\n') {
                                break;
                            }
                            lu += n as u64;
                            if let Some(p) = pid_hote_dans(&ligne) {
                                pids.push((p, heure_ligne_ms(&ligne)));
                            }
                        }
                    }
                }
                deja = lu;
            }
        }
        self.fichiers.insert(f.to_path_buf(), (deja, pids.clone()));
        pids
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ligne_exthost() {
        assert_eq!(
            pid_hote_dans("2026-11-28 21:27:39.409 [info] Extension host with pid 9660 started"),
            Some(9660)
        );
        assert_eq!(
            pid_hote_dans("Extension host with pid 9660 exited with code: 0"),
            None
        );
        assert_eq!(pid_hote_dans("rien"), None);
    }

    #[test]
    fn heure_des_lignes_et_hotes_dates() {
        use chrono::TimeZone;
        let attendu = chrono::Local
            .with_ymd_and_hms(2026, 11, 28, 21, 27, 39)
            .earliest()
            .unwrap()
            .timestamp_millis()
            + 409;
        assert_eq!(
            heure_ligne_ms("2026-11-28 21:27:39.409 [info] Extension host with pid 9660 started"),
            Some(attendu)
        );
        assert_eq!(
            heure_ligne_ms("x [info] Extension host with pid 9660 started"),
            None
        );
        assert_eq!(heure_ligne_ms("2026-11"), None);
        let t = tempfile::tempdir().unwrap();
        let d = t.path().join("window3").join("exthost");
        fs::create_dir_all(&d).unwrap();
        fs::write(
            d.join("exthost.log"),
            "2026-11-28 21:27:39.409 [info] Extension host with pid 9660 started\nx [info] Extension host with pid 77 started\n",
        )
        .unwrap();
        let m = CacheJournaux::default().hotes_journaux(t.path());
        assert_eq!(m.get(&9660), Some(&(3, Some(attendu))));
        assert_eq!(m.get(&77), Some(&(3, None)));
    }

    #[test]
    fn correspondance_fenetre_hote() {
        let t = tempfile::tempdir().unwrap();
        let ancienne = t.path().join("20261128T200000");
        let courante = t.path().join("20261128T212000");
        let relais = t.path().join("20261128T213000");
        for (s, n, pid) in [
            (&ancienne, 1, 100),
            (&courante, 1, 9660),
            (&courante, 2, 47612),
        ] {
            let d = s.join(format!("window{n}")).join("exthost");
            fs::create_dir_all(&d).unwrap();
            fs::write(
                d.join("exthost.log"),
                format!("x [info] Extension host with pid {pid} started\n"),
            )
            .unwrap();
        }
        fs::create_dir_all(&relais).unwrap(); // dossier d'un Code.exe relais, sans fenêtre
        assert_eq!(session_logs_courante(t.path()), Some(courante.clone()));
        let mut c = CacheJournaux::default();
        let m = c.fenetres_par_hote(&courante);
        assert_eq!(m.get(&9660), Some(&1));
        assert_eq!(m.get(&47612), Some(&2));
        // redémarrage des extensions de la fenêtre 2 : nouvel hôte ajouté (lecture incrémentale)
        let f = courante.join("window2").join("exthost").join("exthost.log");
        let mut texte = fs::read_to_string(&f).unwrap();
        texte.push_str("y [info] Extension host with pid 50000 started\nligne incompl");
        fs::write(&f, texte).unwrap();
        let m = c.fenetres_par_hote(&courante);
        assert_eq!(m.get(&50000), Some(&2));
        assert_eq!(m.get(&47612), Some(&2));
        assert_eq!(fenetres_existantes(&courante), BTreeSet::from([1, 2]));
    }

    #[test]
    fn arguments_de_lancement() {
        let c = CommandeCode {
            exe: PathBuf::from("C:\\VS Code\\Code.exe"),
            args: vec![
                "--user-data-dir".into(),
                "C:\\T\\ud".into(),
                "--extensions-dir".into(),
                "C:\\T\\ext".into(),
            ],
        };
        assert_eq!(c.user_data_dir(), Some(PathBuf::from("C:\\T\\ud")));
        assert_eq!(
            c.dossier_logs(),
            Some(PathBuf::from("C:\\T\\ud").join("logs"))
        );
        let a = c.args_ouvrir("\\\\wsl.localhost\\Debian\\home\\x");
        assert_eq!(a.last().unwrap(), "\\\\wsl.localhost\\Debian\\home\\x");
        assert!(
            !a.iter().any(|x| x == "-n"),
            "jamais -n : VS Code réutilise la fenêtre du dossier"
        );
        let l = LienSession::nouveau("1104bd32-9575-4723-a257-ace5e130eca1", Some(2)).unwrap();
        let a = c.args_lien(&l);
        assert_eq!(&a[4..], ["--open-url", "--", &l.url()]);
        assert_eq!(&a[..4], &c.args[..]);
    }
}
