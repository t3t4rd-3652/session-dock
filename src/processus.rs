//! Instantané des processus (lecture seule) : PID, parent, nom, heure de création.
//!
//! Session Dock n'arrête, ne signale et ne ferme aucun processus : ce module ne fait que lire
//! (`CreateToolhelp32Snapshot`, puis `OpenProcess` en lecture limitée et `GetProcessTimes`).
//! Identité d'une session vivante : PID présent ET heure de création égale à `procStart` à 1 s près
//! (`procStart` est un FILETIME, en unités de 100 ns depuis 1601) ; sans `procStart`, le processus doit
//! s'appeler `claude` ou `node` (mêmes règles que l'extension `progression-sessions`).

use std::collections::HashMap;
use std::sync::Mutex;

/// 1 s en unités de 100 ns.
pub const TOLERANCE_FILETIME: u64 = 10_000_000;
/// Écart entre l'époque FILETIME (1601-01-01) et l'époque Unix, en unités de 100 ns.
pub const FILETIME_UNIX: u64 = 116_444_736_000_000_000;

/// Le processus né à `naissance` (FILETIME) est-il né plus d'1 s après l'instant `ms` (millisecondes
/// depuis l'époque Unix) ? Alors il ne peut pas être celui qui écrivait à cet instant : Windows a repris
/// le PID d'un processus mort. Naissance antérieure à 1970 : non.
pub fn ne_apres(naissance: u64, ms: i64) -> bool {
    match naissance.checked_sub(FILETIME_UNIX) {
        Some(u) => ms + 1_000 < (u / 10_000) as i64,
        None => false,
    }
}

/// Fenêtre au premier plan (lecture seule : `GetForegroundWindow`, `GetWindowThreadProcessId`,
/// `GetWindowTextW`). Sert au repli focus de « Reprendre » : le lien sans `windowId` part dans la
/// fenêtre ACTIVE de VS Code, il n'est envoyé que si cette fenêtre est vérifiée.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FenetrePremierPlan {
    pub hwnd: u64,
    pub pid: u32,
    pub titre: String,
}

/// Fenêtre au premier plan, ou `None` (aucune, ou système non Windows).
pub fn premier_plan() -> Option<FenetrePremierPlan> {
    systeme::premier_plan()
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InfoProcessus {
    pub pid: u32,
    pub ppid: u32,
    pub nom: String,
}

/// Instantané des processus vivants.
#[derive(Debug, Default)]
pub struct Instantane {
    procs: HashMap<u32, InfoProcessus>,
    /// Heures de création : relevées à la demande (réel) ou fixées (jeux d'essai).
    debuts: Mutex<HashMap<u32, Option<u64>>>,
    fictif: bool,
}

impl Instantane {
    /// Jeu d'essai : (pid, ppid, nom, heure de création FILETIME).
    pub fn fictif(liste: &[(u32, u32, &str, Option<u64>)]) -> Instantane {
        let mut procs = HashMap::new();
        let mut debuts = HashMap::new();
        for (pid, ppid, nom, debut) in liste {
            procs.insert(
                *pid,
                InfoProcessus {
                    pid: *pid,
                    ppid: *ppid,
                    nom: nom.to_string(),
                },
            );
            debuts.insert(*pid, *debut);
        }
        Instantane {
            procs,
            debuts: Mutex::new(debuts),
            fictif: true,
        }
    }

    /// Instantané réel vérifié : `None` si la liste des processus est illisible ou incomplète (un
    /// contrôle « tel programme est fermé » ne doit pas conclure sur une liste vide).
    pub fn prendre_verifie() -> Option<Instantane> {
        Some(Instantane {
            procs: systeme::lister_verifie()?,
            debuts: Mutex::new(HashMap::new()),
            fictif: false,
        })
    }

    /// Instantané réel du système.
    pub fn prendre() -> Instantane {
        Instantane {
            procs: systeme::lister(),
            debuts: Mutex::new(HashMap::new()),
            fictif: false,
        }
    }

    pub fn vivant(&self, pid: u32) -> bool {
        self.procs.contains_key(&pid)
    }

    pub fn parent(&self, pid: u32) -> Option<u32> {
        self.procs.get(&pid).map(|p| p.ppid)
    }

    pub fn nom(&self, pid: u32) -> Option<&str> {
        self.procs.get(&pid).map(|p| p.nom.as_str())
    }

    pub fn tous(&self) -> impl Iterator<Item = &InfoProcessus> {
        self.procs.values()
    }

    /// Heure de création (FILETIME) d'un PID vivant.
    pub fn debut(&self, pid: u32) -> Option<u64> {
        if !self.vivant(pid) {
            return None;
        }
        let mut cache = self.debuts.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(v) = cache.get(&pid) {
            return *v;
        }
        if self.fictif {
            return None;
        }
        let v = systeme::debut(pid);
        cache.insert(pid, v);
        v
    }

    /// Le PID est-il vivant et bien le processus attendu ?
    pub fn correspond(&self, pid: u32, proc_start: Option<u64>) -> bool {
        if !self.vivant(pid) {
            return false;
        }
        match (proc_start, self.debut(pid)) {
            (Some(attendu), Some(reel)) => attendu.abs_diff(reel) <= TOLERANCE_FILETIME,
            _ => {
                let n = self.nom(pid).unwrap_or("").to_ascii_lowercase();
                let n = n.strip_suffix(".exe").unwrap_or(&n);
                n == "claude" || n == "node"
            }
        }
    }
}

#[cfg(windows)]
mod systeme {
    use super::InfoProcessus;
    use std::collections::HashMap;
    use windows_sys::Win32::Foundation::{CloseHandle, FILETIME, INVALID_HANDLE_VALUE};
    use windows_sys::Win32::System::Diagnostics::ToolHelp::{
        CreateToolhelp32Snapshot, PROCESSENTRY32W, Process32FirstW, Process32NextW,
        TH32CS_SNAPPROCESS,
    };
    use windows_sys::Win32::System::Threading::{
        GetProcessTimes, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION,
    };

    pub fn lister() -> HashMap<u32, InfoProcessus> {
        enumerer().unwrap_or_default()
    }

    /// Liste complète, ou `None` si l'instantané échoue ou ne contient pas ce processus (liste
    /// tronquée ou illisible).
    pub fn lister_verifie() -> Option<HashMap<u32, InfoProcessus>> {
        // une énumération complète contient forcément ce processus
        enumerer().filter(|m| m.contains_key(&std::process::id()))
    }

    /// Énumération brute ; `None` si l'instantané ne s'ouvre pas.
    fn enumerer() -> Option<HashMap<u32, InfoProcessus>> {
        let mut m = HashMap::new();
        // SAFETY : appels Win32 documentés ; la structure est initialisée avec sa taille, le handle fermé.
        unsafe {
            let h = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0);
            if h == INVALID_HANDLE_VALUE || h.is_null() {
                return None;
            }
            let mut e: PROCESSENTRY32W = std::mem::zeroed();
            e.dwSize = std::mem::size_of::<PROCESSENTRY32W>() as u32;
            let mut ok = Process32FirstW(h, &mut e);
            while ok != 0 {
                let len = e
                    .szExeFile
                    .iter()
                    .position(|c| *c == 0)
                    .unwrap_or(e.szExeFile.len());
                let nom = String::from_utf16_lossy(&e.szExeFile[..len]);
                m.insert(
                    e.th32ProcessID,
                    InfoProcessus {
                        pid: e.th32ProcessID,
                        ppid: e.th32ParentProcessID,
                        nom,
                    },
                );
                ok = Process32NextW(h, &mut e);
            }
            CloseHandle(h);
        }
        Some(m)
    }

    pub fn debut(pid: u32) -> Option<u64> {
        // SAFETY : handle ouvert en lecture limitée, fermé avant de sortir.
        unsafe {
            let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
            if h.is_null() {
                return None;
            }
            let z = FILETIME {
                dwLowDateTime: 0,
                dwHighDateTime: 0,
            };
            let (mut c, mut e, mut k, mut u) = (z, z, z, z);
            let ok = GetProcessTimes(h, &mut c, &mut e, &mut k, &mut u);
            CloseHandle(h);
            if ok == 0 {
                return None;
            }
            Some(((c.dwHighDateTime as u64) << 32) | c.dwLowDateTime as u64)
        }
    }

    pub fn premier_plan() -> Option<super::FenetrePremierPlan> {
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            GetForegroundWindow, GetWindowTextW, GetWindowThreadProcessId,
        };
        // SAFETY : lectures Win32 sans effet ; tampon de titre passé avec sa taille.
        unsafe {
            let h = GetForegroundWindow();
            if h.is_null() {
                return None;
            }
            let mut pid = 0u32;
            GetWindowThreadProcessId(h, &mut pid);
            let mut tampon = [0u16; 512];
            let n = GetWindowTextW(h, tampon.as_mut_ptr(), tampon.len() as i32);
            let titre = String::from_utf16_lossy(&tampon[..n.max(0) as usize]);
            Some(super::FenetrePremierPlan {
                hwnd: h as usize as u64,
                pid,
                titre,
            })
        }
    }
}

#[cfg(not(windows))]
mod systeme {
    use super::InfoProcessus;
    use std::collections::HashMap;
    pub fn lister() -> HashMap<u32, InfoProcessus> {
        HashMap::new()
    }
    pub fn lister_verifie() -> Option<HashMap<u32, InfoProcessus>> {
        None
    }
    pub fn premier_plan() -> Option<super::FenetrePremierPlan> {
        None
    }
    pub fn debut(_pid: u32) -> Option<u64> {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn identite_par_proc_start() {
        let i = Instantane::fictif(&[
            (10, 1, "claude.exe", Some(134_367_262_546_962_213)),
            (11, 1, "notepad.exe", Some(5)),
            (12, 1, "node.exe", None),
        ]);
        assert!(i.correspond(10, Some(134_367_262_546_962_213)));
        // écart de 0,9 s : même processus ; 1,1 s : PID recyclé
        assert!(i.correspond(10, Some(134_367_262_546_962_213 - 9_000_000)));
        assert!(!i.correspond(10, Some(134_367_262_546_962_213 + 11_000_000)));
        // sans procStart : repli sur le nom
        assert!(i.correspond(12, None));
        assert!(!i.correspond(11, None));
        assert!(!i.correspond(99, None));
        assert_eq!(i.parent(10), Some(1));
        assert_eq!(i.nom(11), Some("notepad.exe"));
    }

    #[cfg(windows)]
    #[test]
    fn instantane_verifie_contient_ce_processus() {
        let i = Instantane::prendre_verifie().expect("liste des processus lisible");
        assert!(i.vivant(std::process::id()));
    }

    #[cfg(windows)]
    #[test]
    fn instantane_reel_contient_ce_processus() {
        let i = Instantane::prendre();
        let moi = std::process::id();
        assert!(i.vivant(moi));
        assert!(i.debut(moi).is_some());
        assert!(i.correspond(moi, i.debut(moi)));
    }
}
