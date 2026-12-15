//! Fenêtres de l'Explorateur : dossier affiché par chaque fenêtre, et réouverture d'une fenêtre sur un
//! dossier.
//!
//! Lecture ([`dossiers_ouverts`]) : pour chaque entrée de `IShellWindows`, `IWebBrowserApp::HWND`
//! donne la fenêtre de premier niveau (`CabinetWClass`). La chaîne `IServiceProvider` →
//! `IShellBrowser` → `IShellView` → `IFolderView` → `IPersistFolder2::GetCurFolder` donne le dossier
//! courant. Celui-ci est nommé par `SHGetNameFromIDList(SIGDN_DESKTOPABSOLUTEPARSING)` :
//! - chemin complet pour un dossier du disque ;
//! - nom d'analyse `::{CLSID}…` pour « Ce PC », l'accueil, la corbeille, le panneau de configuration…
//!
//! [`ouvrir`] sait rouvrir les deux formes.
//!
//! Onglets (Windows 11) : chaque onglet est une entrée distincte de `IShellWindows`, et toutes portent
//! le hwnd de leur fenêtre de premier niveau. On garde UN dossier par fenêtre, celui de l'onglet actif
//! (voir [`choisir_onglets`]). Les autres onglets sont perdus, car `bureau::Genre::Explorateur` ne porte
//! qu'un dossier. Ordre de choix :
//! 1. l'onglet dont la fenêtre `ShellTabWindowClass` (rendue par `IOleWindow::GetWindow` de son
//!    `IShellBrowser`) est la première fille de ce nom dans l'ordre Z de la fenêtre ;
//! 2. à défaut, la première entrée.
//!
//! Constaté sur ce poste (build 26300) : un onglet neuf, actif, est au rang 0 et il est retenu. Le cas
//! d'un onglet plus ancien réactivé par l'utilisateur n'a pas pu être essayé sans entrée simulée : la
//! barre d'onglets (îlot XAML) n'est pas exposée à l'UI Automation de .NET, et l'Explorateur refuse
//! `Navigate2(navOpenInBackgroundTab)`. Méthode admise par ailleurs (première `ShellTabWindowClass` =
//! onglet actif), non prouvée ici pour ce cas.
//!
//! `WM_CLOSE` posté à une fenêtre à plusieurs onglets ne ferme que l'onglet actif (constaté).
//!
//! Une fenêtre dont la vue n'est pas lisible (en cours de création, vue sans `IFolderView`) est absente
//! du résultat : son dossier reste inconnu.
//!
//! Ouverture ([`ouvrir`]) : depuis Windows 11 (build 22635.4580 et suivantes), un dossier ouvert de
//! l'extérieur par `explorer.exe <dossier>` s'ouvre par défaut dans un NOUVEL ONGLET d'une fenêtre
//! existante. C'est le réglage « Ouvrir les dossiers du bureau et les liens de dossiers externes dans un
//! nouvel onglet » (valeur `OpenFolderInNewTab`, absente = activé). Or la restauration veut une fenêtre
//! par dossier. [`ouvrir`] invoque donc le verbe `opennewwindow` (« Ouvrir dans une nouvelle fenêtre »,
//! `HKCR\Folder\shell`) sur l'identifiant du dossier (`SHParseDisplayName`, `ShellExecuteExW`).
//! Repli, si le verbe échoue : `explorer.exe <dossier>`, qui PEUT ouvrir un onglet dans une fenêtre déjà
//! ouverte plutôt qu'une fenêtre neuve ; l'appelant ne verra alors aucune fenêtre neuve.
//!
//! Vie privée : ce module n'imprime ni dossier ni titre.

use std::collections::HashMap;
use std::ffi::c_void;
use std::io;
use std::path::Path;
use std::process::{Command, Stdio};

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::System::Com::{
    CLSCTX_ALL, COINIT_APARTMENTTHREADED, COINIT_DISABLE_OLE1DDE, CoCreateInstance, CoInitializeEx,
    CoTaskMemFree, CoUninitialize, IDispatch, IServiceProvider,
};
use windows::Win32::System::Variant::VARIANT;
use windows::Win32::UI::Shell::Common::ITEMIDLIST;
use windows::Win32::UI::Shell::{
    IFolderView, IPersistFolder2, IShellBrowser, IShellWindows, IWebBrowserApp,
    SHGetNameFromIDList, SHParseDisplayName, SID_STopLevelBrowser, SIGDN_DESKTOPABSOLUTEPARSING,
    ShellWindows,
};
use windows::core::{HSTRING, Interface, PCWSTR, PWSTR};
use windows_sys::Win32::Foundation::HWND;
use windows_sys::Win32::UI::Shell::{
    SEE_MASK_FLAG_NO_UI, SEE_MASK_INVOKEIDLIST, SEE_MASK_NOASYNC, SHELLEXECUTEINFOW,
    ShellExecuteExW,
};
use windows_sys::Win32::UI::WindowsAndMessaging::{FindWindowExW, GetClassNameW, SW_SHOWNORMAL};

/// Classe des fenêtres de premier niveau de l'Explorateur.
pub const CLASSE_EXPLORATEUR: &str = "CabinetWClass";
/// Classe de la fenêtre d'un onglet (fille directe de la fenêtre de premier niveau).
const CLASSE_ONGLET: &str = "ShellTabWindowClass";
/// Verbe du Shell « Ouvrir dans une nouvelle fenêtre » (`HKCR\Folder\shell\opennewwindow`).
const VERBE_NOUVELLE_FENETRE: &str = "opennewwindow";

/// Un onglet d'une fenêtre de l'Explorateur (une entrée de `IShellWindows`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Onglet {
    /// Fenêtre de premier niveau (`CabinetWClass`).
    pub hwnd: isize,
    /// Fenêtre de l'onglet (`ShellTabWindowClass`) ; 0 si inconnue.
    pub fenetre_onglet: isize,
    /// Dossier rouvrable (chemin, ou nom d'analyse `::{CLSID}…`).
    pub dossier: String,
}

/// Un dossier par fenêtre de premier niveau. Pour une fenêtre à plusieurs onglets, garde celui dont la
/// fenêtre est `onglet_actif(hwnd)` ; sinon (actif inconnu ou introuvable parmi les onglets) le premier
/// dans l'ordre de `IShellWindows`. Une fenêtre à un seul onglet garde celui-là sans consulter
/// `onglet_actif`.
pub fn choisir_onglets(
    onglets: Vec<Onglet>,
    onglet_actif: impl Fn(isize) -> Option<isize>,
) -> HashMap<isize, String> {
    let mut par_fenetre: HashMap<isize, Vec<Onglet>> = HashMap::new();
    for o in onglets {
        par_fenetre.entry(o.hwnd).or_default().push(o);
    }
    par_fenetre
        .into_iter()
        .filter_map(|(hwnd, mut liste)| {
            let rang = if liste.len() > 1 {
                onglet_actif(hwnd)
                    .filter(|&a| a != 0)
                    .and_then(|a| liste.iter().position(|o| o.fenetre_onglet == a))
                    .unwrap_or(0)
            } else {
                0
            };
            (rang < liste.len()).then(|| (hwnd, liste.swap_remove(rang).dossier))
        })
        .collect()
}

/// Le dossier est-il un nom de l'espace de noms du Shell (`::{CLSID}…`) plutôt qu'un chemin ?
pub fn est_espace_de_noms(dossier: &str) -> bool {
    dossier.starts_with("::")
}

/// hwnd (`CabinetWClass`) → dossier rouvrable, pour chaque fenêtre de l'Explorateur ouverte (onglet
/// actif). Vide si COM ou `IShellWindows` est indisponible. Une fenêtre illisible est absente.
pub fn dossiers_ouverts() -> HashMap<isize, String> {
    let Some(_com) = Com::initialiser() else {
        return HashMap::new();
    };
    // Toutes les interfaces COM vivent dans `lire_onglets` : libérées avant `_com` (CoUninitialize).
    let onglets = lire_onglets();
    choisir_onglets(onglets, onglet_actif)
}

/// Ouvre une fenêtre NEUVE de l'Explorateur sur `dossier` (chemin ou nom d'analyse `::{CLSID}…`), sans
/// attendre son apparition. Verbe `opennewwindow` ; repli `explorer.exe <dossier>` (peut ouvrir un
/// onglet, voir la doc du module). Un chemin du disque inexistant rend `NotFound` sans rien ouvrir.
pub fn ouvrir(dossier: &str) -> io::Result<()> {
    if dossier.trim().is_empty() {
        return Err(io::Error::new(io::ErrorKind::InvalidInput, "dossier vide"));
    }
    // Le verbe passe par un DelegateExecute (objet COM) : COM initialisé pour l'appel. Échec
    // d'initialisation : on tente quand même, le repli suit.
    let _com = Com::initialiser();
    match identifiant(dossier) {
        Some(pidl) => {
            if nouvelle_fenetre(&pidl) {
                return Ok(());
            }
        }
        None => {
            if !est_espace_de_noms(dossier) && !Path::new(dossier).exists() {
                return Err(io::Error::new(
                    io::ErrorKind::NotFound,
                    "dossier introuvable",
                ));
            }
        }
    }
    lancer_explorer(dossier)
}

/// COM initialisé (STA) pour la durée de vie de la valeur. `CoUninitialize` seulement si notre appel
/// a réussi (`S_OK` ou `S_FALSE`) ; un fil déjà en MTA (`RPC_E_CHANGED_MODE`) garde son initialisation.
pub(crate) struct Com {
    a_liberer: bool,
}

impl Com {
    pub(crate) fn initialiser() -> Option<Com> {
        // SAFETY : appel sans pointeur (réservé = None) ; équilibré par `CoUninitialize` dans `drop`
        // seulement en cas de succès.
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED | COINIT_DISABLE_OLE1DDE) };
        if hr.is_ok() {
            Some(Com { a_liberer: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Some(Com { a_liberer: false })
        } else {
            None
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.a_liberer {
            // SAFETY : équilibre un `CoInitializeEx` réussi sur ce même fil ; toutes les interfaces
            // obtenues sous cette initialisation ont été libérées avant (portées imbriquées).
            unsafe { CoUninitialize() };
        }
    }
}

/// Mémoire allouée par le Shell (identifiant de dossier, chaîne), libérée par `CoTaskMemFree`.
struct MemoireCom(*mut c_void);

impl Drop for MemoireCom {
    fn drop(&mut self) {
        if !self.0.is_null() {
            // SAFETY : pointeur rendu par le Shell (allocateur COM), libéré une seule fois ici.
            unsafe { CoTaskMemFree(Some(self.0)) };
        }
    }
}

/// Toutes les entrées de `IShellWindows` qui sont des fenêtres de l'Explorateur lisibles. COM doit être
/// initialisé par l'appelant.
fn lire_onglets() -> Vec<Onglet> {
    // SAFETY : COM initialisé par l'appelant ; pas d'agrégation (None).
    let fenetres: IShellWindows = match unsafe { CoCreateInstance(&ShellWindows, None, CLSCTX_ALL) }
    {
        Ok(f) => f,
        Err(_) => return Vec::new(),
    };
    // SAFETY : appel COM sur une interface valide.
    let n = unsafe { fenetres.Count() }.unwrap_or(0);
    (0..n)
        .filter_map(|i| {
            // SAFETY : appel COM sur une interface valide ; le VARIANT (VT_I4) vit le temps de l'appel.
            let entree = unsafe { fenetres.Item(&VARIANT::from(i)) }.ok()?;
            lire_onglet(&entree)
        })
        .collect()
}

/// Une entrée de `IShellWindows` → onglet, si c'est une fenêtre de l'Explorateur dont le dossier est
/// lisible.
fn lire_onglet(entree: &IDispatch) -> Option<Onglet> {
    let appli: IWebBrowserApp = entree.cast().ok()?;
    // SAFETY : appel COM sur une interface valide.
    let hwnd = unsafe { appli.HWND() }.ok()?.0;
    if hwnd == 0 || classe(hwnd) != CLASSE_EXPLORATEUR {
        return None;
    }
    let services: IServiceProvider = entree.cast().ok()?;
    // SAFETY : appel COM ; le GUID de service est une constante statique.
    let navigateur: IShellBrowser = unsafe { services.QueryService(&SID_STopLevelBrowser) }.ok()?;
    // SAFETY : appel COM (`IOleWindow::GetWindow`) sur une interface valide.
    let fenetre_onglet = unsafe { navigateur.GetWindow() }
        .map(|h| h.0 as isize)
        .unwrap_or(0);
    // SAFETY : appels COM sur des interfaces valides.
    let vue = unsafe { navigateur.QueryActiveShellView() }.ok()?;
    let vue_dossier: IFolderView = vue.cast().ok()?;
    // SAFETY : appel COM ; l'interface demandée est fixée par le type.
    let dossier: IPersistFolder2 = unsafe { vue_dossier.GetFolder() }.ok()?;
    // SAFETY : appel COM ; l'identifiant rendu appartient à l'appelant (libéré par `MemoireCom`).
    let pidl = MemoireCom(unsafe { dossier.GetCurFolder() }.ok()?.cast());
    if pidl.0.is_null() {
        return None;
    }
    // SAFETY : identifiant valide et non nul ; la chaîne rendue appartient à l'appelant.
    let nom =
        unsafe { SHGetNameFromIDList(pidl.0 as *const ITEMIDLIST, SIGDN_DESKTOPABSOLUTEPARSING) }
            .ok()?;
    let nom = MemoireCom(nom.0.cast());
    if nom.0.is_null() {
        return None;
    }
    // SAFETY : chaîne UTF-16 terminée par zéro, allouée par le Shell, vivante jusqu'à la fin du bloc.
    let texte = unsafe { PWSTR(nom.0.cast()).to_string() }.ok()?;
    if texte.is_empty() {
        return None;
    }
    Some(Onglet {
        hwnd,
        fenetre_onglet,
        dossier: texte,
    })
}

/// Classe Win32 d'une fenêtre (vide si illisible).
fn classe(hwnd: isize) -> String {
    let mut tampon = [0u16; 128];
    // SAFETY : tampon passé avec sa taille ; un hwnd invalide rend 0.
    let n = unsafe { GetClassNameW(hwnd as HWND, tampon.as_mut_ptr(), tampon.len() as i32) };
    let n = usize::try_from(n).unwrap_or(0).min(tampon.len());
    String::from_utf16_lossy(&tampon[..n])
}

/// Fenêtre de l'onglet actif d'une fenêtre de l'Explorateur : la PREMIÈRE fille `ShellTabWindowClass`
/// dans l'ordre Z (`FindWindowExW`). Constaté (build 26300) : toutes les fenêtres d'onglet sont
/// visibles (`IsWindowVisible` ne départage pas) et l'onglet actif est au rang 0. `None` sans fille
/// de cette classe (Explorateur sans onglets).
fn onglet_actif(hwnd: isize) -> Option<isize> {
    let classe: Vec<u16> = CLASSE_ONGLET.encode_utf16().chain([0]).collect();
    // SAFETY : classe terminée par zéro et vivante pendant l'appel ; recherche sans effet.
    let h = unsafe {
        FindWindowExW(
            hwnd as HWND,
            std::ptr::null_mut(),
            classe.as_ptr(),
            std::ptr::null(),
        )
    };
    (!h.is_null()).then_some(h as isize)
}

/// Identifiant Shell (pidl) d'un dossier, `None` si le nom n'est pas analysable (dossier disparu…).
fn identifiant(dossier: &str) -> Option<MemoireCom> {
    let nom = HSTRING::from(dossier);
    let mut pidl: *mut ITEMIDLIST = std::ptr::null_mut();
    // SAFETY : nom terminé par zéro, vivant pendant l'appel ; le pidl rendu appartient à l'appelant.
    unsafe { SHParseDisplayName(PCWSTR(nom.as_ptr()), None, &mut pidl, 0, None) }.ok()?;
    let pidl = MemoireCom(pidl.cast());
    (!pidl.0.is_null()).then_some(pidl)
}

/// Invoque « Ouvrir dans une nouvelle fenêtre » sur le dossier. `true` si le Shell a accepté.
fn nouvelle_fenetre(pidl: &MemoireCom) -> bool {
    let verbe: Vec<u16> = VERBE_NOUVELLE_FENETRE.encode_utf16().chain([0]).collect();
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // NOASYNC : l'exécution est terminée au retour (l'appelant peut sortir aussitôt) ;
        // FLAG_NO_UI : aucune boîte d'erreur au démarrage de la session.
        fMask: SEE_MASK_INVOKEIDLIST | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
        lpVerb: verbe.as_ptr(),
        lpIDList: pidl.0,
        nShow: SW_SHOWNORMAL,
        ..Default::default()
    };
    // SAFETY : structure initialisée avec sa taille ; verbe et pidl vivants pendant l'appel (NOASYNC).
    unsafe { ShellExecuteExW(&mut info) != 0 }
}

/// Repli : `explorer.exe <dossier>`, sans attendre (son code de sortie 1 est normal).
fn lancer_explorer(dossier: &str) -> io::Result<()> {
    let racine = std::env::var_os("SystemRoot").unwrap_or_else(|| r"C:\Windows".into());
    Command::new(Path::new(&racine).join("explorer.exe"))
        .arg(dossier)
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn o(hwnd: isize, fenetre_onglet: isize, dossier: &str) -> Onglet {
        Onglet {
            hwnd,
            fenetre_onglet,
            dossier: dossier.into(),
        }
    }

    #[test]
    fn un_seul_onglet_sans_consulter_l_actif() {
        let r = choisir_onglets(vec![o(1, 10, r"C:\a")], |_| {
            panic!("onglet actif consulté pour une fenêtre à un onglet")
        });
        assert_eq!(r.len(), 1);
        assert_eq!(r[&1], r"C:\a");
    }

    #[test]
    fn deux_fenetres_distinctes() {
        let r = choisir_onglets(
            vec![
                o(1, 10, r"C:\a"),
                o(2, 20, "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"),
            ],
            |_| None,
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[&1], r"C:\a");
        assert_eq!(r[&2], "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}");
    }

    #[test]
    fn onglet_actif_retenu() {
        let r = choisir_onglets(
            vec![o(1, 10, r"C:\a"), o(1, 11, r"C:\b"), o(1, 12, r"C:\c")],
            |h| (h == 1).then_some(11),
        );
        assert_eq!(r.len(), 1);
        assert_eq!(r[&1], r"C:\b");
    }

    #[test]
    fn onglet_actif_inconnu_ou_introuvable_premier_retenu() {
        let onglets = vec![o(1, 10, r"C:\a"), o(1, 11, r"C:\b")];
        assert_eq!(choisir_onglets(onglets.clone(), |_| None)[&1], r"C:\a");
        assert_eq!(choisir_onglets(onglets.clone(), |_| Some(99))[&1], r"C:\a");
        // Une fenêtre d'onglet inconnue (0) ne s'apparie pas à un actif 0.
        let sans_fenetre = vec![o(1, 0, r"C:\a"), o(1, 0, r"C:\b")];
        assert_eq!(choisir_onglets(sans_fenetre, |_| Some(0))[&1], r"C:\a");
    }

    #[test]
    fn plusieurs_fenetres_a_onglets() {
        let r = choisir_onglets(
            vec![
                o(1, 10, r"C:\a"),
                o(2, 20, r"D:\x"),
                o(1, 11, r"C:\b"),
                o(2, 21, r"D:\y"),
            ],
            |h| match h {
                1 => Some(11),
                _ => None,
            },
        );
        assert_eq!(r.len(), 2);
        assert_eq!(r[&1], r"C:\b");
        assert_eq!(r[&2], r"D:\x");
    }

    #[test]
    fn espace_de_noms_reconnu() {
        assert!(est_espace_de_noms(
            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}"
        ));
        assert!(est_espace_de_noms(
            r"::{26EE0668-A00A-44D7-9371-BEB064C98683}\0"
        ));
        assert!(!est_espace_de_noms(r"C:\Users"));
        assert!(!est_espace_de_noms(r"\\serveur\partage"));
    }

    #[test]
    fn ouvrir_refuse_un_dossier_vide_ou_absent() {
        // Aucune fenêtre ouverte : refus avant tout appel au Shell, ou dossier introuvable.
        assert_eq!(
            ouvrir("  ").unwrap_err().kind(),
            io::ErrorKind::InvalidInput
        );
        let d = tempfile::tempdir().unwrap();
        let absent = d.path().join("absent é");
        assert_eq!(
            ouvrir(absent.to_str().unwrap()).unwrap_err().kind(),
            io::ErrorKind::NotFound
        );
    }

    // ---- Essai réel (poste uniquement, `--ignored`) ----

    use std::time::{Duration, Instant};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        IsWindow, IsWindowVisible, PostMessageW, WM_CLOSE, WM_COMMAND,
    };

    /// Commande « nouvel onglet » de l'Explorateur de Windows 11 (non documentée), postée à la fenêtre
    /// d'onglet d'UNE de nos fenêtres d'essai.
    const COMMANDE_NOUVEL_ONGLET: usize = 0xA21B;

    fn pause(ms: u64) {
        std::thread::sleep(Duration::from_millis(ms));
    }

    fn compter(onglets: &[Onglet]) -> HashMap<isize, usize> {
        let mut c = HashMap::new();
        for o in onglets {
            *c.entry(o.hwnd).or_insert(0) += 1;
        }
        c
    }

    fn vivante(h: isize) -> bool {
        // SAFETY : lecture sans effet.
        unsafe { IsWindow(h as HWND) != 0 }
    }

    /// Nos fenêtres d'essai (hwnd vérifiés neufs et à une seule entrée) ; refermées même si l'essai
    /// échoue. Aucune autre fenêtre n'y entre.
    struct Fermeture(Vec<isize>);

    impl Fermeture {
        /// `WM_CLOSE` à chacune, par tours : sur une fenêtre à plusieurs onglets, `WM_CLOSE` ne ferme
        /// que l'onglet actif (constaté sur ce poste), d'où jusqu'à 6 tours de 2 s. Rend celles qui
        /// restent.
        fn fermer(&mut self) -> Vec<isize> {
            for _ in 0..6 {
                let vivantes: Vec<isize> = self
                    .0
                    .iter()
                    .copied()
                    .filter(|&h| vivante(h) && classe(h) == CLASSE_EXPLORATEUR)
                    .collect();
                if vivantes.is_empty() {
                    break;
                }
                for &h in &vivantes {
                    // SAFETY : message de fermeture posté à une fenêtre d'essai que nous avons ouverte.
                    unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
                }
                let debut = Instant::now();
                while debut.elapsed() < Duration::from_secs(2)
                    && vivantes.iter().any(|&h| vivante(h))
                {
                    pause(100);
                }
            }
            let restent = self.0.iter().copied().filter(|&h| vivante(h)).collect();
            self.0.clear();
            restent
        }
    }

    /// Filles `ShellTabWindowClass` d'une fenêtre, dans l'ordre de `FindWindowExW` (ordre Z).
    fn filles_onglets(hwnd: isize) -> Vec<isize> {
        let classe_onglet: Vec<u16> = CLASSE_ONGLET.encode_utf16().chain([0]).collect();
        let mut v = Vec::new();
        let mut precedente: HWND = std::ptr::null_mut();
        for _ in 0..64 {
            // SAFETY : recherche sans effet ; classe terminée par zéro.
            let h = unsafe {
                FindWindowExW(
                    hwnd as HWND,
                    precedente,
                    classe_onglet.as_ptr(),
                    std::ptr::null(),
                )
            };
            if h.is_null() {
                break;
            }
            v.push(h as isize);
            precedente = h;
        }
        v
    }

    impl Drop for Fermeture {
        fn drop(&mut self) {
            if !self.0.is_empty() {
                let _ = self.fermer();
            }
        }
    }

    /// Garde : panique (sans rien fermer d'autre que nos fenêtres) si une fenêtre qui existait dans
    /// `avant` a gagné une entrée, c.-à-d. si un dossier s'est ouvert en onglet chez l'utilisateur.
    fn verifier_garde(avant: &HashMap<isize, usize>, compte: &HashMap<isize, usize>, sauf: isize) {
        let gagnantes = compte
            .iter()
            .filter(|(h, n)| **h != sauf && avant.get(*h).is_some_and(|m| *n > m))
            .count();
        assert_eq!(
            gagnantes, 0,
            "{gagnantes} fenêtre(s) préexistante(s) de l'Explorateur ont gagné un onglet : essai \
             arrêté, rien n'y est fermé"
        );
    }

    /// Attend (≤ 15 s) une fenêtre NEUVE (absente de `avant`, une seule entrée) ouverte sur `dossier`
    /// (comparaison sans casse ici ; l'égalité exacte est vérifiée par l'appelant après inscription
    /// de la fenêtre pour fermeture). Rend (hwnd, dossier lu).
    fn attendre_neuve(avant: &HashMap<isize, usize>, dossier: &str) -> (isize, String) {
        let debut = Instant::now();
        loop {
            let maintenant = lire_onglets();
            let compte = compter(&maintenant);
            verifier_garde(avant, &compte, 0);
            if let Some(o) = maintenant.iter().find(|o| {
                !avant.contains_key(&o.hwnd)
                    && compte[&o.hwnd] == 1
                    && o.dossier.to_lowercase() == dossier.to_lowercase()
            }) {
                return (o.hwnd, o.dossier.clone());
            }
            assert!(
                debut.elapsed() < Duration::from_secs(15),
                "aucune fenêtre neuve sur le dossier d'essai en 15 s"
            );
            pause(200);
        }
    }

    /// Essai réel, sous garde : ouvre deux fenêtres de l'Explorateur sur des dossiers d'essai
    /// (`%TEMP%\sd-P1.2\…`, noms avec espace et accent), relit leurs dossiers par
    /// `dossiers_ouverts`, ajoute un 2e onglet (actif) à la 1re pour observer le choix de l'onglet
    /// actif, puis ne referme que ces deux fenêtres (`WM_CLOSE` sur leur hwnd, par tours). N'affiche
    /// que nos chemins d'essai et des compteurs.
    #[test]
    #[ignore = "essai réel : ouvre puis referme deux fenêtres de l'Explorateur d'essai"]
    fn essai_reel_deux_fenetres() {
        let base = std::env::temp_dir().join("sd-P1.2");
        let d1 = base.join("dossier é 1");
        let d2 = base.join("dossier ü 2");
        std::fs::create_dir_all(&d1).unwrap();
        std::fs::create_dir_all(&d2).unwrap();
        let c1 = d1.to_str().unwrap().to_string();
        let c2 = d2.to_str().unwrap().to_string();
        let racine = base.to_str().unwrap().to_string();
        let decrire = |d: &str| {
            if d.starts_with(&racine) {
                d.replacen(&racine, r"%TEMP%\sd-P1.2", 1)
            } else if est_espace_de_noms(d) {
                d.to_string()
            } else {
                "<autre chemin>".to_string()
            }
        };

        let _com = Com::initialiser().expect("COM");
        let mut fermeture = Fermeture(Vec::new());

        // 1) Deux fenêtres neuves, chacune sous garde.
        let mut miennes = Vec::new();
        for c in [&c1, &c2] {
            let avant = compter(&lire_onglets());
            println!(
                "avant ouverture : {} fenêtre(s) de l'Explorateur",
                avant.len()
            );
            ouvrir(c).expect("ouvrir");
            let (h, lu) = attendre_neuve(&avant, c);
            fermeture.0.push(h);
            assert_eq!(&lu, c, "dossier relu différent (casse ?)");
            println!(
                "fenêtre neuve hwnd={h:#x} classe={} -> {}",
                classe(h),
                decrire(&lu)
            );
            miennes.push(h);
        }
        let (h1, h2) = (miennes[0], miennes[1]);

        // 1 b) Noms d'espace de noms (« Ce PC », accueil) : fenêtre neuve, nom relu identique.
        for c in [
            "::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            "::{F874310E-B6B7-47DC-BC84-B9E6B38F5903}",
        ] {
            let avant = compter(&lire_onglets());
            ouvrir(c).expect("ouvrir (espace de noms)");
            let (h, lu) = attendre_neuve(&avant, c);
            fermeture.0.push(h);
            assert_eq!(lu, c);
            assert_eq!(dossiers_ouverts().get(&h).map(String::as_str), Some(c));
            println!("fenêtre neuve hwnd={h:#x} -> {lu}");
        }

        // 2) dossiers_ouverts : nos deux hwnd donnent exactement nos chemins.
        let carte = dossiers_ouverts();
        assert_eq!(carte.get(&h1), Some(&c1));
        assert_eq!(carte.get(&h2), Some(&c2));
        println!(
            "dossiers_ouverts : {} fenêtre(s) ; h1 -> {} ; h2 -> {} ; autres : {} (non affichées)",
            carte.len(),
            decrire(&carte[&h1]),
            decrire(&carte[&h2]),
            carte.len().saturating_sub(fermeture.0.len())
        );

        // 3) Onglets, dans NOTRE fenêtre h1 seulement.
        let onglets_h1 = || {
            lire_onglets()
                .into_iter()
                .filter(|o| o.hwnd == h1)
                .collect::<Vec<_>>()
        };
        let t0 = onglets_h1()[0].fenetre_onglet;
        println!(
            "h1 : 1 onglet ; fenêtre d'onglet {} (classe {}), onglet_actif = {}",
            if t0 != 0 { "lue" } else { "inconnue" },
            classe(t0),
            onglet_actif(h1) == Some(t0)
        );
        let rang_z = |f: isize| filles_onglets(h1).iter().position(|&x| x == f);
        let montrer = |etape: &str, v: &[Onglet]| {
            let actif = onglet_actif(h1);
            for (i, o) in v.iter().enumerate() {
                // SAFETY : lecture sans effet.
                let visible = unsafe { IsWindowVisible(o.fenetre_onglet as HWND) != 0 };
                println!(
                    "{etape} : h1 onglet {i} : visible={visible} rang Z={:?} actif={} -> {}",
                    rang_z(o.fenetre_onglet),
                    Some(o.fenetre_onglet) == actif,
                    decrire(&o.dossier)
                );
            }
        };
        // Attend (≤ 10 s) que h1 compte `n` entrées ; garde sur les fenêtres préexistantes.
        let attendre_onglets = |avant: &HashMap<isize, usize>, n: usize| -> Vec<Onglet> {
            let debut = Instant::now();
            let mut v = onglets_h1();
            while v.len() < n && debut.elapsed() < Duration::from_secs(10) {
                pause(200);
                v = onglets_h1();
            }
            let apres = compter(&lire_onglets());
            verifier_garde(avant, &apres, h1);
            let neuves = apres.keys().filter(|h| !avant.contains_key(h)).count();
            if neuves > 0 {
                println!("fenêtre(s) neuve(s) inattendue(s) : {neuves} (non fermées)");
            }
            v
        };

        // Nouvel onglet ACTIF (commande « nouvel onglet ») : il l'emporte sur l'ancien. (Le cas
        // inverse, ancien onglet réactivé, n'est pas provocable sans entrée simulée : voir la doc du
        // module.)
        let n_avant = onglets_h1().len();
        let cible = filles_onglets(h1).first().copied().unwrap_or(t0);
        if cible != 0 {
            let avant = compter(&lire_onglets());
            // SAFETY : commande postée à une fenêtre d'onglet de notre fenêtre d'essai h1.
            unsafe { PostMessageW(cible as HWND, WM_COMMAND, COMMANDE_NOUVEL_ONGLET, 0) };
            let v = attendre_onglets(&avant, n_avant + 1);
            if v.len() > n_avant {
                montrer("nouvel onglet", &v);
                let actif = onglet_actif(h1);
                let attendu = v
                    .iter()
                    .find(|o| Some(o.fenetre_onglet) == actif)
                    .map(|o| o.dossier.clone());
                let carte = dossiers_ouverts();
                println!(
                    "nouvel onglet : dossiers_ouverts[h1] -> {}",
                    decrire(&carte[&h1])
                );
                assert!(
                    attendu.as_deref().is_some_and(est_espace_de_noms),
                    "le nouvel onglet (accueil) doit être l'actif"
                );
                assert_eq!(carte.get(&h1).cloned(), attendu);
            } else {
                println!("nouvel onglet non vu en 10 s");
            }
        }
        assert_eq!(dossiers_ouverts().get(&h2), Some(&c2));

        // 4) Fermeture de nos deux fenêtres seulement.
        let restent = fermeture.fermer();
        println!(
            "fermeture : {} fenêtre(s) d'essai restante(s)",
            restent.len()
        );
        assert!(restent.is_empty());
        assert!(!vivante(h1) && !vivante(h2));

        // 5) Dossier d'essai supprimé par son chemin exact (l'Explorateur peut le tenir un instant).
        let debut = Instant::now();
        while std::fs::remove_dir_all(&base).is_err() && debut.elapsed() < Duration::from_secs(10) {
            pause(300);
        }
        println!("dossier d'essai supprimé : {}", !base.exists());
    }
}
