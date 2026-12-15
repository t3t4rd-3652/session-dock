//! Capture du bureau avant un redémarrage : énumère les fenêtres de premier niveau utiles dans l'ordre
//! Z (dessus d'abord), lit leur placement, l'exe, la ligne de commande et l'AppUserModelID de leur
//! processus, et rend un [`bureau::EtatBureau`]. Les fenêtres vues mais écartées (élevées, UWP,
//! système, Session Dock, exe illisible) sont comptées dans `ecartees` avec leur raison.
//!
//! Le filtre est une fonction pure ([`decider`]) testée sans Win32 ; [`fenetres_visibles`] applique
//! exactement le même filtre (la restauration s'en sert pour reconnaître une fenêtre neuve).
//!
//! Aucun titre ni ligne de commande n'est affiché ni journalisé ici : seuls des noms d'exe et des
//! compteurs sortent de ce module (hors de l'instantané lui-même).
//!
//! Limites connues :
//! - une fenêtre d'un autre bureau virtuel est voilée par l'interpréteur de commandes
//!   (`DWMWA_CLOAKED`) : elle est ignorée comme toute fenêtre voilée, donc pas sauvegardée ;
//! - un processus dont le jeton est illisible (élevé, autre compte) est classé « élevé » ;
//! - le titre est lu par `InternalGetWindowText` (aucun message envoyé : pas de blocage sur une
//!   fenêtre figée), tronqué à 1 023 caractères ;
//! - une fenêtre ancrée (Aero Snap) est sauvegardée à sa position réelle (voir [`corriger_ancrage`]),
//!   mais rouverte comme fenêtre normale, plus ancrée ; ancrée PUIS réduite, elle garde son rectangle
//!   d'avant l'ancrage (seul connu).

use crate::bureau::{
    self, Ecartee, EtatBureau, FenetreSauvee, FenetreVue, Genre, Placement, RaisonEcart, Rect,
};

/// Classes de fenêtres du bureau et de la barre des tâches : jamais sauvegardées.
pub const CLASSES_SYSTEME: &[&str] = &[
    "Progman",
    "WorkerW",
    "Shell_TrayWnd",
    "Shell_SecondaryTrayWnd",
    "Windows.UI.Core.CoreWindow",
    "XamlExplorerHostIslandWindow",
    "TopLevelWindowForOverflowXamlIsland",
    "NotifyIconOverflowWindow",
    "Shell_InputSwitchTopLevelWindow",
    "MultitaskingViewFrame",
    "ForegroundStaging",
];

/// Exes de l'interpréteur de commandes de Windows (menu Démarrer, recherche, clavier tactile…).
/// `explorer.exe` n'y figure pas : ses fenêtres `CabinetWClass` sont des dossiers à sauvegarder (ses
/// autres fenêtres sont traitées à part dans [`decider`]).
pub const EXES_SYSTEME: &[&str] = &[
    "TextInputHost.exe",
    "SearchHost.exe",
    "SearchApp.exe",
    "StartMenuExperienceHost.exe",
    "ShellExperienceHost.exe",
    "ShellHost.exe",
    "LockApp.exe",
    "Widgets.exe",
];

/// Classe des fenêtres de l'Explorateur (dossiers).
pub const CLASSE_EXPLORATEUR: &str = "CabinetWClass";
const EXE_EXPLORATEUR: &str = "explorer.exe";
/// Cadre des applications UWP.
const CLASSE_UWP: &str = "ApplicationFrameWindow";
const EXE_UWP: &str = "ApplicationFrameHost.exe";
const EXE_SESSION_DOCK: &str = "session-dock.exe";
/// Exes de VS Code (stable et Insiders).
pub const EXES_VSCODE: &[&str] = &["Code.exe", "Code - Insiders.exe"];

/// `WS_EX_TOOLWINDOW` : fenêtre outil (palette flottante), absente de la barre des tâches.
const WS_EX_TOOLWINDOW: u32 = 0x0000_0080;
/// `WS_EX_APPWINDOW` : forcée dans la barre des tâches, même fenêtre outil.
const WS_EX_APPWINDOW: u32 = 0x0004_0000;

/// Ce que le filtre sait d'une fenêtre de premier niveau (rempli par Win32, ou à la main en test).
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct InfosFenetre {
    /// `IsWindowVisible`.
    pub visible: bool,
    /// Voilée par DWM (`DWMWA_CLOAKED` non nul) : appli suspendue, autre bureau virtuel…
    pub voilee: bool,
    /// A une fenêtre propriétaire (`GetWindow(GW_OWNER)`) : boîte de dialogue, palette…
    pub proprietaire: bool,
    /// Styles étendus (`GWL_EXSTYLE`).
    pub styles_etendus: u32,
    /// Classe de la fenêtre (`GetClassNameW`).
    pub classe: String,
    /// Titre vide (ou fait seulement d'espaces).
    pub titre_vide: bool,
    /// Nom de l'exe seul (p. ex. `Code.exe`) ; `None` si illisible.
    pub nom_exe: Option<String>,
    /// Processus élevé : `OpenProcess` refusé, jeton illisible ou `TokenElevation` vrai.
    pub eleve: bool,
    /// Fenêtre de notre propre processus.
    pub processus_courant: bool,
    /// Voilée parce qu'elle est sur un autre bureau virtuel (`IVirtualDesktopManager`) : comptée
    /// comme écartée au lieu d'être ignorée, pour que la confirmation le dise.
    pub autre_bureau: bool,
}

/// Sort d'une fenêtre de premier niveau.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// Sauvegardée.
    Retenir,
    /// Vue mais non sauvegardée : comptée dans `ecartees` avec sa raison.
    Ecarter(RaisonEcart),
    /// Ni sauvegardée ni comptée (invisible, voilée, possédée, outil, sans titre).
    Ignorer,
}

fn egal(a: &str, b: &str) -> bool {
    a.eq_ignore_ascii_case(b)
}

fn dans(liste: &[&str], x: &str) -> bool {
    liste.iter().any(|e| egal(e, x))
}

/// Fenêtre qui n'est pas une « vraie » fenêtre d'application pour l'utilisateur.
fn est_ignoree(i: &InfosFenetre) -> bool {
    let outil = i.styles_etendus & WS_EX_TOOLWINDOW != 0 && i.styles_etendus & WS_EX_APPWINDOW == 0;
    !i.visible || (i.voilee && !i.autre_bureau) || i.proprietaire || outil || i.titre_vide
}

/// Filtre de la capture (fonction pure).
///
/// Ordre : fenêtres ignorées ; notre processus → `SessionDock` ; classes système → `Systeme` ; cadre
/// UWP → `Uwp` ; processus élevé → `Eleve` ; exe illisible → `ExeInconnu` ; puis d'après le nom de
/// l'exe : `session-dock.exe` → `SessionDock`, `ApplicationFrameHost.exe` → `Uwp`, exes de
/// l'interpréteur de commandes → `Systeme`, `explorer.exe` hors `CabinetWClass` (boîtes « Exécuter »,
/// « Propriétés »…, qu'une relance d'`explorer.exe` ne rouvrirait pas) → `Systeme`.
pub fn decider(i: &InfosFenetre) -> Decision {
    if est_ignoree(i) {
        return Decision::Ignorer;
    }
    if i.processus_courant {
        return Decision::Ecarter(RaisonEcart::SessionDock);
    }
    let classe = i.classe.as_str();
    if dans(CLASSES_SYSTEME, classe) {
        return Decision::Ecarter(RaisonEcart::Systeme);
    }
    if egal(classe, CLASSE_UWP) {
        return Decision::Ecarter(RaisonEcart::Uwp);
    }
    if i.voilee && i.autre_bureau {
        return Decision::Ecarter(RaisonEcart::AutreBureau);
    }
    if i.eleve {
        return Decision::Ecarter(RaisonEcart::Eleve);
    }
    let Some(exe) = i.nom_exe.as_deref() else {
        return Decision::Ecarter(RaisonEcart::ExeInconnu);
    };
    if egal(exe, EXE_SESSION_DOCK) {
        return Decision::Ecarter(RaisonEcart::SessionDock);
    }
    if egal(exe, EXE_UWP) {
        return Decision::Ecarter(RaisonEcart::Uwp);
    }
    if dans(EXES_SYSTEME, exe) || (egal(exe, EXE_EXPLORATEUR) && !egal(classe, CLASSE_EXPLORATEUR))
    {
        return Decision::Ecarter(RaisonEcart::Systeme);
    }
    Decision::Retenir
}

/// Genre d'une fenêtre retenue (fonction pure) : VS Code d'après le nom de l'exe, Explorateur
/// d'après la classe, sinon application ordinaire. Dossier et sessions sont complétés ailleurs.
pub fn genre_de(nom_exe: &str, classe: &str) -> Genre {
    if dans(EXES_VSCODE, nom_exe) {
        Genre::VsCode {
            dossier: None,
            sessions: Vec::new(),
        }
    } else if egal(classe, CLASSE_EXPLORATEUR) {
        Genre::Explorateur { dossier: None }
    } else {
        Genre::Appli
    }
}

/// `SW_SHOWNORMAL` : seul état où le rectangle affiché d'une fenêtre est son rectangle « normal ».
const SW_NORMALE: u32 = 1;

/// Placement d'une fenêtre ancrée (Aero Snap) corrigé (fonction pure).
///
/// Pour une fenêtre ancrée, `GetWindowPlacement` rend dans `rcNormalPosition` le rectangle d'AVANT
/// l'ancrage, alors qu'elle s'affiche ailleurs : la rouvrir à ce rectangle la replacerait mal. Si la
/// fenêtre est normale (`show_cmd` = `SW_SHOWNORMAL`) et que son rectangle réel `fenetre`
/// (`GetWindowRect`, coordonnées écran), ramené dans le repère de `rcNormalPosition`, en diffère, ce
/// rectangle réel devient `normal`. Sinon (rectangles égaux, fenêtre agrandie ou réduite, rectangle réel
/// vide) le placement est rendu tel quel.
///
/// Repère : `rcNormalPosition` est en coordonnées de l'espace de travail, c'est-à-dire les coordonnées
/// écran moins le décalage du coin haut-gauche de la zone de travail (`travail`, `rcWork`) par rapport
/// à celui du moniteur (`moniteur`, `rcMonitor`) de la fenêtre : non nul quand la barre des tâches est
/// à gauche ou en haut. Fenêtre outil (`WS_EX_TOOLWINDOW`, `outil`) : coordonnées écran, décalage nul.
pub fn corriger_ancrage(
    p: Placement,
    fenetre: Rect,
    travail: Rect,
    moniteur: Rect,
    outil: bool,
) -> Placement {
    if p.show_cmd != SW_NORMALE || fenetre.droite <= fenetre.gauche || fenetre.bas <= fenetre.haut {
        return p;
    }
    let (dx, dy) = if outil {
        (0, 0)
    } else {
        (
            travail.gauche.saturating_sub(moniteur.gauche),
            travail.haut.saturating_sub(moniteur.haut),
        )
    };
    let reel = Rect {
        gauche: fenetre.gauche.saturating_sub(dx),
        haut: fenetre.haut.saturating_sub(dy),
        droite: fenetre.droite.saturating_sub(dx),
        bas: fenetre.bas.saturating_sub(dy),
    };
    if reel == p.normal {
        return p;
    }
    Placement { normal: reel, ..p }
}

/// Rend le processus conscient du DPI par écran (v2), pour que placements lus et posés soient en
/// pixels physiques sur tous les écrans. Erreur ignorée : réglage déjà fait (manifeste, eframe) ou
/// impossible ; sans effet si déjà dans ce mode.
pub fn activer_dpi_par_ecran() {
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetProcessDpiAwarenessContext,
    };
    // SAFETY : appel sans pointeur ; un échec (mode déjà fixé) est sans conséquence.
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
    }
}

/// Fenêtres de premier niveau retenues par le filtre de la capture, dans l'ordre Z (dessus d'abord).
pub fn fenetres_visibles() -> Vec<FenetreVue> {
    let mut procs = win::Processus::default();
    win::examiner(&mut procs)
        .into_iter()
        .filter(|e| e.decision == Decision::Retenir)
        .map(|e| FenetreVue {
            hwnd: e.hwnd,
            pid: e.pid,
            exe: e.exe,
            titre: e.titre,
            classe: e.classe,
        })
        .collect()
}

/// Capture l'état du bureau : chaque fenêtre retenue en [`FenetreSauvee`] (ordre Z : 0 = dessus),
/// les écartées comptées avec leur raison. Rend d'abord le processus conscient du DPI par écran.
pub fn capturer(pris_le: String) -> EtatBureau {
    activer_dpi_par_ecran();
    let mut etat = EtatBureau::vide(pris_le);
    let mut procs = win::Processus::default();
    for e in win::examiner(&mut procs) {
        match e.decision {
            Decision::Ignorer => {}
            Decision::Ecarter(raison) => etat.ecartees.push(Ecartee {
                exe: e.exe.as_deref().map(bureau::nom_exe),
                raison,
            }),
            Decision::Retenir => {
                // Retenue ⇒ exe lisible (sinon `ExeInconnu`).
                let Some(exe) = e.exe else { continue };
                // Fenêtre disparue entre l'énumération et la lecture : rien à sauvegarder.
                let Some(placement) = win::placement_corrige(e.hwnd) else {
                    continue;
                };
                let (ligne_commande, aumid) = procs.details(e.pid);
                let genre = genre_de(&bureau::nom_exe(&exe), &e.classe);
                let ordre_z = etat.fenetres.len() as u32;
                etat.fenetres.push(FenetreSauvee {
                    hwnd: e.hwnd,
                    pid: e.pid,
                    exe,
                    ligne_commande,
                    aumid,
                    titre: e.titre,
                    classe: e.classe,
                    placement,
                    ordre_z,
                    genre,
                });
            }
        }
    }
    etat
}

/// Lectures Win32 (le module entier est `#[cfg(windows)]`).
mod win {
    use super::{Decision, InfosFenetre, WS_EX_TOOLWINDOW, corriger_ancrage, decider, est_ignoree};
    use crate::bureau::{Placement, Rect};
    use std::collections::HashMap;
    use windows_sys::Wdk::System::Threading::{
        NtQueryInformationProcess, ProcessCommandLineInformation,
    };
    use windows_sys::Win32::Foundation::RECT;
    use windows_sys::Win32::Foundation::{
        APPMODEL_ERROR_NO_APPLICATION, CloseHandle, ERROR_ACCESS_DENIED, ERROR_INSUFFICIENT_BUFFER,
        ERROR_SUCCESS, GetLastError, HANDLE, HWND, LPARAM, S_OK, UNICODE_STRING,
    };
    use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAKED, DwmGetWindowAttribute};
    use windows_sys::Win32::Graphics::Gdi::{
        GetMonitorInfoW, MONITOR_DEFAULTTONEAREST, MONITORINFO, MonitorFromWindow,
    };
    use windows_sys::Win32::Security::{
        GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation,
    };
    use windows_sys::Win32::Storage::Packaging::Appx::{
        APPLICATION_USER_MODEL_ID_MAX_LENGTH, GetApplicationUserModelId,
    };
    use windows_sys::Win32::System::Threading::{
        OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION,
        QueryFullProcessImageNameW,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::GetWindowRect;
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GWL_EXSTYLE, GetClassNameW, GetWindow, GetWindowLongW,
        GetWindowPlacement, GetWindowThreadProcessId, InternalGetWindowText, IsWindowVisible,
        WINDOWPLACEMENT,
    };

    /// Fenêtre examinée (avant lecture du placement et des détails du processus).
    pub struct Examinee {
        pub hwnd: isize,
        pub pid: u32,
        /// Chemin complet de l'exe, si lisible.
        pub exe: Option<String>,
        pub titre: String,
        pub classe: String,
        pub decision: Decision,
    }

    /// Handle Win32 fermé à la destruction.
    struct Poignee(HANDLE);

    impl Drop for Poignee {
        fn drop(&mut self) {
            // SAFETY : handle valide obtenu par OpenProcess / OpenProcessToken, fermé une seule fois.
            unsafe { CloseHandle(self.0) };
        }
    }

    /// Ouvre un processus en lecture limitée ; `Err(code)` = `GetLastError`.
    fn ouvrir(pid: u32) -> Result<Poignee, u32> {
        // SAFETY : appel sans pointeur ; le handle rendu est confié à `Poignee`.
        let h = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if h.is_null() {
            // SAFETY : lecture de l'erreur du fil courant, juste après l'échec.
            Err(unsafe { GetLastError() })
        } else {
            Ok(Poignee(h))
        }
    }

    /// Ce qu'on sait d'un processus (lu une fois par pid).
    #[derive(Clone, Default)]
    struct Base {
        exe: Option<String>,
        eleve: bool,
    }

    /// Cache des lectures par processus pour une capture.
    #[derive(Default)]
    pub struct Processus {
        bases: HashMap<u32, Base>,
        details: HashMap<u32, (Option<String>, Option<String>)>,
    }

    impl Processus {
        fn base(&mut self, pid: u32) -> Base {
            self.bases
                .entry(pid)
                .or_insert_with(|| lire_base(pid))
                .clone()
        }

        /// Ligne de commande et AppUserModelID (lus seulement pour les fenêtres retenues).
        pub fn details(&mut self, pid: u32) -> (Option<String>, Option<String>) {
            self.details
                .entry(pid)
                .or_insert_with(|| match ouvrir(pid) {
                    Ok(p) => (ligne_commande(&p), aumid(&p)),
                    Err(_) => (None, None),
                })
                .clone()
        }
    }

    fn lire_base(pid: u32) -> Base {
        match ouvrir(pid) {
            // Refus d'accès en lecture limitée : processus protégé ou d'un niveau supérieur.
            Err(code) => Base {
                exe: None,
                eleve: code == ERROR_ACCESS_DENIED,
            },
            Ok(p) => Base {
                exe: exe(&p),
                eleve: jeton_eleve(&p),
            },
        }
    }

    fn exe(p: &Poignee) -> Option<String> {
        for capacite in [1024usize, 32_768] {
            let mut tampon = vec![0u16; capacite];
            let mut n = capacite as u32;
            // SAFETY : tampon de `n` caractères, vivant pendant l'appel ; `n` reçoit la longueur écrite.
            let ok = unsafe { QueryFullProcessImageNameW(p.0, 0, tampon.as_mut_ptr(), &mut n) };
            if ok != 0 {
                let n = (n as usize).min(capacite);
                return Some(String::from_utf16_lossy(&tampon[..n])).filter(|s| !s.is_empty());
            }
            // SAFETY : lecture de l'erreur du fil courant, juste après l'échec.
            if unsafe { GetLastError() } != ERROR_INSUFFICIENT_BUFFER {
                return None;
            }
        }
        None
    }

    /// Élévation du jeton ; jeton illisible (processus élevé vu d'un processus normal, autre compte)
    /// → considéré élevé.
    fn jeton_eleve(p: &Poignee) -> bool {
        let mut jeton: HANDLE = std::ptr::null_mut();
        // SAFETY : `jeton` reçoit un handle confié aussitôt à `Poignee`.
        if unsafe { OpenProcessToken(p.0, TOKEN_QUERY, &mut jeton) } == 0 || jeton.is_null() {
            return true;
        }
        let jeton = Poignee(jeton);
        let mut e = TOKEN_ELEVATION { TokenIsElevated: 0 };
        let mut lu = 0u32;
        // SAFETY : structure de la taille annoncée, vivante pendant l'appel.
        let ok = unsafe {
            GetTokenInformation(
                jeton.0,
                TokenElevation,
                (&mut e as *mut TOKEN_ELEVATION).cast(),
                std::mem::size_of::<TOKEN_ELEVATION>() as u32,
                &mut lu,
            )
        };
        ok == 0 || e.TokenIsElevated != 0
    }

    /// Ligne de commande (`NtQueryInformationProcess`, classe `ProcessCommandLineInformation`) ; rend
    /// `None` si illisible ou vide.
    fn ligne_commande(p: &Poignee) -> Option<String> {
        /// Borne de sécurité : une ligne de commande Windows fait au plus 32 767 caractères.
        const TAILLE_MAX: u32 = 1 << 20;
        let mut taille = 0u32;
        // SAFETY : premier appel sans tampon, pour connaître la taille nécessaire.
        unsafe {
            NtQueryInformationProcess(
                p.0,
                ProcessCommandLineInformation,
                std::ptr::null_mut(),
                0,
                &mut taille,
            )
        };
        if taille == 0 || taille > TAILLE_MAX {
            return None;
        }
        // Tampon de u64 : alignement garanti pour `UNICODE_STRING` (pointeur en tête).
        let mut tampon = vec![0u64; (taille as usize).div_ceil(8)];
        let octets = (tampon.len() * 8) as u32;
        // SAFETY : tampon de `octets` octets, vivant pendant l'appel.
        let statut = unsafe {
            NtQueryInformationProcess(
                p.0,
                ProcessCommandLineInformation,
                tampon.as_mut_ptr().cast(),
                octets,
                &mut taille,
            )
        };
        if statut < 0 || (octets as usize) < std::mem::size_of::<UNICODE_STRING>() {
            return None;
        }
        // SAFETY : le tampon, aligné sur 8 et plus grand que la structure, commence par elle.
        let us = unsafe { &*(tampon.as_ptr() as *const UNICODE_STRING) };
        let longueur = us.Length as usize;
        let debut = us.Buffer as usize;
        let base = tampon.as_ptr() as usize;
        let fin = base + octets as usize;
        if us.Buffer.is_null()
            || longueur == 0
            || !longueur.is_multiple_of(2)
            || !debut.is_multiple_of(2)
            || debut < base
            || debut.checked_add(longueur).is_none_or(|f| f > fin)
        {
            return None;
        }
        // SAFETY : `Buffer..Buffer+Length` vérifié dans notre tampon et aligné sur 2.
        let texte = unsafe { std::slice::from_raw_parts(us.Buffer, longueur / 2) };
        Some(String::from_utf16_lossy(texte)).filter(|s| !s.is_empty())
    }

    /// AppUserModelID d'une application empaquetée ; `None` pour une appli classique.
    fn aumid(p: &Poignee) -> Option<String> {
        let mut capacite = APPLICATION_USER_MODEL_ID_MAX_LENGTH + 1;
        for _ in 0..2 {
            let mut tampon = vec![0u16; capacite as usize];
            let mut n = capacite;
            // SAFETY : tampon de `n` caractères, vivant pendant l'appel.
            let r = unsafe { GetApplicationUserModelId(p.0, &mut n, tampon.as_mut_ptr()) };
            match r {
                ERROR_SUCCESS => {
                    let fin = tampon.iter().position(|c| *c == 0).unwrap_or(tampon.len());
                    return Some(String::from_utf16_lossy(&tampon[..fin]))
                        .filter(|s| !s.is_empty());
                }
                ERROR_INSUFFICIENT_BUFFER if n > capacite => capacite = n,
                // `APPMODEL_ERROR_NO_APPLICATION` : appli classique (non empaquetée) ; autre code :
                // illisible. Dans les deux cas, pas d'aumid.
                APPMODEL_ERROR_NO_APPLICATION => return None,
                _ => return None,
            }
        }
        None
    }

    /// Tous les handles de premier niveau, dans l'ordre Z (dessus d'abord).
    pub fn tous_les_hwnd() -> Vec<isize> {
        unsafe extern "system" fn rappel(h: HWND, l: LPARAM) -> i32 {
            // SAFETY : `l` pointe sur le Vec de `tous_les_hwnd`, vivant pendant tout EnumWindows ;
            // un simple `push` (pas de panique attendue hors manque de mémoire).
            let v = unsafe { &mut *(l as *mut Vec<isize>) };
            v.push(h as isize);
            1
        }
        let mut v: Vec<isize> = Vec::new();
        // SAFETY : rappel et Vec valides pendant l'appel.
        unsafe { EnumWindows(Some(rappel), &mut v as *mut Vec<isize> as LPARAM) };
        v
    }

    fn classe(h: HWND) -> String {
        let mut t = [0u16; 256];
        // SAFETY : tampon de taille donnée.
        let n = unsafe { GetClassNameW(h, t.as_mut_ptr(), t.len() as i32) };
        String::from_utf16_lossy(&t[..(n.max(0) as usize).min(t.len())])
    }

    /// Titre sans message envoyé à la fenêtre (pas de blocage sur une fenêtre figée ni sur une
    /// fenêtre de notre propre fil).
    fn titre(h: HWND) -> String {
        let mut t = vec![0u16; 1024];
        // SAFETY : tampon de taille donnée.
        let n = unsafe { InternalGetWindowText(h, t.as_mut_ptr(), t.len() as i32) };
        String::from_utf16_lossy(&t[..(n.max(0) as usize).min(t.len())])
    }

    /// Bureaux virtuels (`IVirtualDesktopManager`, COM) ; sans service, toute fenêtre voilée reste
    /// ignorée. Champs dans l'ordre de libération : l'interface avant `CoUninitialize`.
    struct Bureaux {
        gestionnaire: Option<windows::Win32::UI::Shell::IVirtualDesktopManager>,
        _com: Option<crate::explorateur::Com>,
    }

    impl Bureaux {
        fn ouvrir() -> Bureaux {
            use windows::Win32::System::Com::{CLSCTX_ALL, CoCreateInstance};
            use windows::Win32::UI::Shell::VirtualDesktopManager;
            let com = crate::explorateur::Com::initialiser();
            // SAFETY : COM initialisé sur ce fil (ou déjà en MTA) ; CLSID public de Windows.
            let gestionnaire = com.as_ref().and_then(|_| {
                unsafe { CoCreateInstance(&VirtualDesktopManager, None, CLSCTX_ALL) }.ok()
            });
            Bureaux {
                gestionnaire,
                _com: com,
            }
        }

        /// Fenêtre sur un autre bureau virtuel que le bureau courant (faux si on ne sait pas).
        fn autre_bureau(&self, h: HWND) -> bool {
            let Some(g) = &self.gestionnaire else {
                return false;
            };
            // SAFETY : lecture sur un handle éventuellement disparu (erreur rendue, pas d'effet).
            unsafe { g.IsWindowOnCurrentVirtualDesktop(windows::Win32::Foundation::HWND(h)) }
                .map(|sur_courant| !sur_courant.as_bool())
                .unwrap_or(false)
        }
    }

    fn voilee(h: HWND) -> bool {
        let mut v = 0u32;
        // SAFETY : `v` de 4 octets, vivant pendant l'appel.
        let r = unsafe {
            DwmGetWindowAttribute(h, DWMWA_CLOAKED as u32, (&mut v as *mut u32).cast(), 4)
        };
        r == S_OK && v != 0
    }

    /// Examine toutes les fenêtres de premier niveau (ordre Z) et décide de leur sort ; les
    /// fenêtres ignorées ne coûtent aucune ouverture de processus.
    pub fn examiner(procs: &mut Processus) -> Vec<Examinee> {
        let courant = std::process::id();
        let bureaux = Bureaux::ouvrir();
        let mut sortie = Vec::new();
        for hwnd in tous_les_hwnd() {
            let h = hwnd as HWND;
            let mut pid = 0u32;
            // SAFETY : lectures sans effet sur un handle éventuellement disparu (résultats neutres).
            let (visible, proprietaire, styles) = unsafe {
                GetWindowThreadProcessId(h, &mut pid);
                (
                    IsWindowVisible(h) != 0,
                    !GetWindow(h, GW_OWNER).is_null(),
                    GetWindowLongW(h, GWL_EXSTYLE) as u32,
                )
            };
            if !visible {
                continue;
            }
            let titre = titre(h);
            let est_voilee = voilee(h);
            let mut infos = InfosFenetre {
                visible,
                voilee: est_voilee,
                autre_bureau: est_voilee && bureaux.autre_bureau(h),
                proprietaire,
                styles_etendus: styles,
                classe: classe(h),
                titre_vide: titre.trim().is_empty(),
                nom_exe: None,
                eleve: false,
                processus_courant: pid == courant,
            };
            if est_ignoree(&infos) {
                continue;
            }
            let base = procs.base(pid);
            infos.nom_exe = base.exe.as_deref().map(crate::bureau::nom_exe);
            infos.eleve = base.eleve;
            let decision = decider(&infos);
            sortie.push(Examinee {
                hwnd,
                pid,
                exe: base.exe,
                titre,
                classe: infos.classe,
                decision,
            });
        }
        sortie
    }

    /// Placement actuel (`GetWindowPlacement`) ; `None` si la fenêtre a disparu.
    pub fn placement(hwnd: isize) -> Option<Placement> {
        let mut wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            ..Default::default()
        };
        // SAFETY : structure initialisée avec sa taille, vivante pendant l'appel.
        if unsafe { GetWindowPlacement(hwnd as HWND, &mut wp) } == 0 {
            return None;
        }
        Some(Placement {
            show_cmd: wp.showCmd,
            drapeaux: wp.flags,
            min: (wp.ptMinPosition.x, wp.ptMinPosition.y),
            max: (wp.ptMaxPosition.x, wp.ptMaxPosition.y),
            normal: Rect {
                gauche: wp.rcNormalPosition.left,
                haut: wp.rcNormalPosition.top,
                droite: wp.rcNormalPosition.right,
                bas: wp.rcNormalPosition.bottom,
            },
        })
    }

    fn rect(r: &RECT) -> Rect {
        Rect {
            gauche: r.left,
            haut: r.top,
            droite: r.right,
            bas: r.bottom,
        }
    }

    /// Géométrie d'une fenêtre pour [`corriger_ancrage`] : rectangle réel (`GetWindowRect`, écran),
    /// zone de travail et zone de son moniteur (le plus proche), style outil. `None` si illisible.
    pub fn geometrie(hwnd: isize) -> Option<(Rect, Rect, Rect, bool)> {
        let h = hwnd as HWND;
        let mut r = RECT::default();
        // SAFETY : `r` vivant pendant l'appel ; handle éventuellement disparu → échec sans effet.
        if unsafe { GetWindowRect(h, &mut r) } == 0 {
            return None;
        }
        // SAFETY : appel sans pointeur ; `MONITOR_DEFAULTTONEAREST` rend toujours un moniteur.
        let m = unsafe { MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST) };
        if m.is_null() {
            return None;
        }
        let mut mi = MONITORINFO {
            cbSize: std::mem::size_of::<MONITORINFO>() as u32,
            ..Default::default()
        };
        // SAFETY : structure initialisée avec sa taille, vivante pendant l'appel.
        if unsafe { GetMonitorInfoW(m, &mut mi) } == 0 {
            return None;
        }
        // SAFETY : lecture sans effet.
        let styles = unsafe { GetWindowLongW(h, GWL_EXSTYLE) } as u32;
        Some((
            rect(&r),
            rect(&mi.rcWork),
            rect(&mi.rcMonitor),
            styles & WS_EX_TOOLWINDOW != 0,
        ))
    }

    /// Placement actuel corrigé pour une fenêtre ancrée (Aero Snap, voir [`corriger_ancrage`]) ;
    /// géométrie illisible : placement brut. `None` si la fenêtre a disparu.
    pub fn placement_corrige(hwnd: isize) -> Option<Placement> {
        let p = placement(hwnd)?;
        Some(match geometrie(hwnd) {
            Some((fenetre, travail, moniteur, outil)) => {
                corriger_ancrage(p, fenetre, travail, moniteur, outil)
            }
            None => p,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Fenêtre d'application ordinaire, retenue.
    fn ordinaire() -> InfosFenetre {
        InfosFenetre {
            visible: true,
            voilee: false,
            proprietaire: false,
            styles_etendus: 0x0000_0100, // WS_EX_WINDOWEDGE
            classe: "Notepad".into(),
            titre_vide: false,
            nom_exe: Some("notepad.exe".into()),
            eleve: false,
            processus_courant: false,
            autre_bureau: false,
        }
    }

    #[test]
    fn autre_bureau_virtuel_ecartee_et_comptee() {
        let autre = |f: fn(&mut InfosFenetre)| {
            avec(|i| {
                i.voilee = true;
                i.autre_bureau = true;
                f(i);
            })
        };
        assert_eq!(autre(|_| {}), Decision::Ecarter(RaisonEcart::AutreBureau));
        // Les filtres de « vraie » fenêtre s'appliquent encore : possédée ou sans titre → ignorée.
        assert_eq!(autre(|i| i.proprietaire = true), Decision::Ignorer);
        assert_eq!(autre(|i| i.titre_vide = true), Decision::Ignorer);
        // Classes système et UWP gardent leur raison propre.
        assert_eq!(
            autre(|i| i.classe = CLASSE_UWP.into()),
            Decision::Ecarter(RaisonEcart::Uwp)
        );
        // Voilée sur le bureau courant (appli suspendue…) : ignorée comme avant.
        assert_eq!(avec(|i| i.voilee = true), Decision::Ignorer);
    }

    fn avec(f: impl FnOnce(&mut InfosFenetre)) -> Decision {
        let mut i = ordinaire();
        f(&mut i);
        decider(&i)
    }

    #[test]
    fn ordinaire_retenue() {
        assert_eq!(decider(&ordinaire()), Decision::Retenir);
    }

    #[test]
    fn invisible_voilee_possedee_sans_titre_ignorees() {
        assert_eq!(avec(|i| i.visible = false), Decision::Ignorer);
        assert_eq!(avec(|i| i.voilee = true), Decision::Ignorer);
        assert_eq!(avec(|i| i.proprietaire = true), Decision::Ignorer);
        assert_eq!(avec(|i| i.titre_vide = true), Decision::Ignorer);
        // Ignorée avant tout le reste : même élevée ou de notre processus, elle n'est pas comptée.
        assert_eq!(
            avec(|i| {
                i.voilee = true;
                i.eleve = true;
                i.processus_courant = true;
            }),
            Decision::Ignorer
        );
    }

    #[test]
    fn fenetre_outil_ignoree_sauf_appwindow() {
        assert_eq!(
            avec(|i| i.styles_etendus |= WS_EX_TOOLWINDOW),
            Decision::Ignorer
        );
        assert_eq!(
            avec(|i| i.styles_etendus |= WS_EX_TOOLWINDOW | WS_EX_APPWINDOW),
            Decision::Retenir
        );
        assert_eq!(
            avec(|i| i.styles_etendus |= WS_EX_APPWINDOW),
            Decision::Retenir
        );
    }

    #[test]
    fn classes_systeme_ecartees() {
        for c in [
            "Progman",
            "WorkerW",
            "Shell_TrayWnd",
            "Shell_SecondaryTrayWnd",
            "Windows.UI.Core.CoreWindow",
        ] {
            assert_eq!(
                avec(|i| {
                    i.classe = c.into();
                    i.nom_exe = Some("explorer.exe".into());
                }),
                Decision::Ecarter(RaisonEcart::Systeme),
                "{c}"
            );
        }
    }

    #[test]
    fn exes_systeme_ecartes_casse_indifferente() {
        for e in [
            "TextInputHost.exe",
            "searchhost.exe",
            "STARTMENUEXPERIENCEHOST.EXE",
            "ShellExperienceHost.exe",
        ] {
            assert_eq!(
                avec(|i| i.nom_exe = Some(e.into())),
                Decision::Ecarter(RaisonEcart::Systeme),
                "{e}"
            );
        }
    }

    #[test]
    fn explorateur_dossier_retenu_autres_fenetres_systeme() {
        assert_eq!(
            avec(|i| {
                i.classe = "CabinetWClass".into();
                i.nom_exe = Some("explorer.exe".into());
            }),
            Decision::Retenir
        );
        // Boîte « Exécuter » ou « Propriétés » de l'interpréteur de commandes.
        assert_eq!(
            avec(|i| {
                i.classe = "#32770".into();
                i.nom_exe = Some("Explorer.EXE".into());
            }),
            Decision::Ecarter(RaisonEcart::Systeme)
        );
    }

    #[test]
    fn uwp_par_classe_ou_par_exe() {
        assert_eq!(
            avec(|i| {
                i.classe = "ApplicationFrameWindow".into();
                i.nom_exe = Some("ApplicationFrameHost.exe".into());
            }),
            Decision::Ecarter(RaisonEcart::Uwp)
        );
        assert_eq!(
            avec(|i| i.nom_exe = Some("applicationframehost.exe".into())),
            Decision::Ecarter(RaisonEcart::Uwp)
        );
        // Cadre UWP d'un processus illisible : reste UWP (la classe suffit).
        assert_eq!(
            avec(|i| {
                i.classe = "ApplicationFrameWindow".into();
                i.nom_exe = None;
            }),
            Decision::Ecarter(RaisonEcart::Uwp)
        );
    }

    #[test]
    fn processus_eleve_ecarte_avant_exe_inconnu() {
        assert_eq!(
            avec(|i| i.eleve = true),
            Decision::Ecarter(RaisonEcart::Eleve)
        );
        // OpenProcess refusé : exe illisible mais élevé → Eleve.
        assert_eq!(
            avec(|i| {
                i.eleve = true;
                i.nom_exe = None;
            }),
            Decision::Ecarter(RaisonEcart::Eleve)
        );
    }

    #[test]
    fn exe_illisible_ecarte() {
        assert_eq!(
            avec(|i| i.nom_exe = None),
            Decision::Ecarter(RaisonEcart::ExeInconnu)
        );
    }

    #[test]
    fn session_dock_par_pid_ou_par_exe() {
        assert_eq!(
            avec(|i| i.processus_courant = true),
            Decision::Ecarter(RaisonEcart::SessionDock)
        );
        // Notre processus passe avant tout autre écart (exe illisible compris).
        assert_eq!(
            avec(|i| {
                i.processus_courant = true;
                i.nom_exe = None;
            }),
            Decision::Ecarter(RaisonEcart::SessionDock)
        );
        assert_eq!(
            avec(|i| i.nom_exe = Some("Session-Dock.exe".into())),
            Decision::Ecarter(RaisonEcart::SessionDock)
        );
    }

    #[test]
    fn genres() {
        assert_eq!(
            genre_de("Code.exe", "Chrome_WidgetWin_1"),
            Genre::VsCode {
                dossier: None,
                sessions: vec![]
            }
        );
        assert_eq!(
            genre_de("code - insiders.exe", "Chrome_WidgetWin_1"),
            Genre::VsCode {
                dossier: None,
                sessions: vec![]
            }
        );
        assert_eq!(
            genre_de("explorer.exe", "CabinetWClass"),
            Genre::Explorateur { dossier: None }
        );
        assert_eq!(genre_de("notepad.exe", "Notepad"), Genre::Appli);
        assert_eq!(genre_de("Codex.exe", "Chrome_WidgetWin_1"), Genre::Appli);
    }

    // ---- fenêtres ancrées (Aero Snap) -------------------------------------------------------------

    fn r(gauche: i32, haut: i32, droite: i32, bas: i32) -> Rect {
        Rect {
            gauche,
            haut,
            droite,
            bas,
        }
    }

    fn normale(n: Rect) -> Placement {
        Placement {
            show_cmd: 1,
            drapeaux: 0,
            min: (-1, -1),
            max: (-1, -1),
            normal: n,
        }
    }

    const ECRAN: Rect = Rect {
        gauche: 0,
        haut: 0,
        droite: 1920,
        bas: 1080,
    };

    #[test]
    fn ancrage_barre_en_bas() {
        let travail = r(0, 0, 1920, 1032);
        let avant = normale(r(100, 100, 900, 700));
        // Pas ancrée : rectangle réel = rectangle normal → inchangé.
        assert_eq!(
            corriger_ancrage(avant, r(100, 100, 900, 700), travail, ECRAN, false),
            avant
        );
        // Ancrée à gauche : le rectangle réel remplace celui d'avant l'ancrage, le reste est gardé.
        let p = corriger_ancrage(avant, r(0, 0, 960, 1032), travail, ECRAN, false);
        assert_eq!(p, normale(r(0, 0, 960, 1032)));
    }

    #[test]
    fn ancrage_barre_a_gauche() {
        let travail = r(48, 0, 1920, 1080);
        let avant = normale(r(100, 100, 900, 700));
        // Pas ancrée : à l'écran, décalée de la largeur de la barre → aucune correction.
        assert_eq!(
            corriger_ancrage(avant, r(148, 100, 948, 700), travail, ECRAN, false),
            avant
        );
        let p = corriger_ancrage(avant, r(48, 0, 984, 1080), travail, ECRAN, false);
        assert_eq!(p.normal, r(0, 0, 936, 1080));
    }

    #[test]
    fn ancrage_barre_en_haut() {
        let travail = r(0, 48, 1920, 1080);
        let avant = normale(r(100, 100, 900, 700));
        assert_eq!(
            corriger_ancrage(avant, r(100, 148, 900, 748), travail, ECRAN, false),
            avant
        );
        let p = corriger_ancrage(avant, r(960, 48, 1920, 1080), travail, ECRAN, false);
        assert_eq!(p.normal, r(960, 0, 1920, 1032));
    }

    #[test]
    fn ancrage_moniteur_secondaire_a_gauche_avec_barre() {
        let moniteur = r(-1920, 0, 0, 1080);
        let travail = r(-1872, 0, 0, 1080);
        let avant = normale(r(-1800, 100, -1000, 700));
        assert_eq!(
            corriger_ancrage(avant, r(-1752, 100, -952, 700), travail, moniteur, false),
            avant
        );
        let p = corriger_ancrage(avant, r(-960, 0, 0, 1080), travail, moniteur, false);
        assert_eq!(p.normal, r(-1008, 0, -48, 1080));
    }

    #[test]
    fn ancrage_fenetre_outil_en_coordonnees_ecran() {
        let travail = r(48, 0, 1920, 1080);
        let avant = normale(r(148, 100, 948, 700));
        assert_eq!(
            corriger_ancrage(avant, r(148, 100, 948, 700), travail, ECRAN, true),
            avant
        );
        let p = corriger_ancrage(avant, r(48, 0, 984, 1080), travail, ECRAN, true);
        assert_eq!(p.normal, r(48, 0, 984, 1080));
    }

    #[test]
    fn ancrage_agrandie_reduite_ou_rectangle_vide_inchangees() {
        let travail = r(0, 0, 1920, 1032);
        for show_cmd in [2u32, 3] {
            let p = Placement {
                show_cmd,
                ..normale(r(100, 100, 900, 700))
            };
            // Réduite : GetWindowRect vaut -32000 ; agrandie : le rectangle de l'écran.
            for reel in [r(-32000, -32000, -31840, -31972), r(-8, -8, 1928, 1040)] {
                assert_eq!(corriger_ancrage(p, reel, travail, ECRAN, false), p);
            }
        }
        let p = normale(r(100, 100, 900, 700));
        assert_eq!(
            corriger_ancrage(p, r(10, 10, 10, 500), travail, ECRAN, false),
            p
        );
    }

    /// Capture réelle en lecture seule : invariants seulement, rien n'est affiché.
    #[test]
    fn capture_coherente() {
        let e = capturer("2026-12-14T00:00:00Z".into());
        assert_eq!(e.version, bureau::VERSION_FORMAT);
        for (rang, f) in e.fenetres.iter().enumerate() {
            assert_eq!(f.ordre_z, rang as u32);
            assert!(!f.exe.is_empty());
            assert!(!f.titre.trim().is_empty());
            assert_ne!(f.pid, std::process::id());
        }
        let mut vus: Vec<isize> = e.fenetres.iter().map(|f| f.hwnd).collect();
        vus.sort_unstable();
        vus.dedup();
        assert_eq!(vus.len(), e.fenetres.len());
        let visibles = fenetres_visibles();
        assert!(visibles.iter().all(|v| v.exe.is_some()));
    }

    // ---- Essai réel (à lancer à la main : `-- --ignored --nocapture essai_reel_capture`) ----

    use std::time::{Duration, Instant};
    use windows_sys::Win32::Foundation::{HWND, POINT, RECT};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        CreateWindowExW, DestroyWindow, DispatchMessageW, GetMessageW, IsWindow, KillTimer, MSG,
        PostMessageW, SW_SHOWMAXIMIZED, SW_SHOWNOACTIVATE, SetTimer, SetWindowPlacement,
        ShowWindow, WINDOWPLACEMENT, WM_CLOSE, WS_OVERLAPPEDWINDOW,
    };

    /// Variable d'environnement qui fait de `fenetre_enfant` une fenêtre d'essai (titre donné).
    const VAR_ENFANT: &str = "SD_P11_FENETRE_ESSAI";
    /// Un processus enfant oublié se referme seul au bout de ce délai.
    const VIE_MAX_ENFANT: Duration = Duration::from_secs(120);

    fn large(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Côté enfant : une fenêtre classique (classe système `STATIC`, cadre redimensionnable) dans un
    /// processus à part, refermée par WM_CLOSE ou au bout de `VIE_MAX_ENFANT`. Sans la variable
    /// d'environnement (lancement normal des tests), ne fait rien.
    #[test]
    #[ignore = "fenêtre d'essai lancée par essai_reel_capture"]
    fn fenetre_enfant() {
        let Ok(titre) = std::env::var(VAR_ENFANT) else {
            return;
        };
        activer_dpi_par_ecran();
        let classe = large("STATIC");
        let titre = large(&titre);
        // SAFETY : chaînes terminées par zéro vivantes pendant l'appel ; pas de parent ni de menu.
        let h = unsafe {
            CreateWindowExW(
                0,
                classe.as_ptr(),
                titre.as_ptr(),
                WS_OVERLAPPEDWINDOW,
                100,
                100,
                500,
                350,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                std::ptr::null(),
            )
        };
        assert!(!h.is_null());
        // SAFETY : notre fenêtre ; minuterie du fil (WM_TIMER), réveille la boucle chaque seconde.
        let minuterie = unsafe {
            ShowWindow(h, SW_SHOWNOACTIVATE);
            SetTimer(std::ptr::null_mut(), 0, 1000, None)
        };
        let debut = Instant::now();
        // SAFETY : MSG entièrement écrit par GetMessageW ; notre fenêtre, notre fil.
        unsafe {
            let mut msg: MSG = std::mem::zeroed();
            while IsWindow(h) != 0 {
                if debut.elapsed() > VIE_MAX_ENFANT {
                    DestroyWindow(h);
                    break;
                }
                if GetMessageW(&mut msg, std::ptr::null_mut(), 0, 0) <= 0 {
                    break;
                }
                DispatchMessageW(&msg);
            }
            KillTimer(std::ptr::null_mut(), minuterie);
        }
    }

    /// Fenêtres d'essai et processus enfants, refermés quoi qu'il arrive (même sur échec).
    struct Essai {
        enfants: Vec<std::process::Child>,
        fenetres: Vec<isize>,
    }

    impl Drop for Essai {
        fn drop(&mut self) {
            for &h in &self.fenetres {
                // SAFETY : uniquement les fenêtres créées par nos processus enfants.
                unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
            }
            for c in &mut self.enfants {
                let fin = Instant::now() + Duration::from_secs(10);
                loop {
                    match c.try_wait() {
                        Ok(Some(_)) => break,
                        Ok(None) if Instant::now() < fin => {
                            std::thread::sleep(Duration::from_millis(100))
                        }
                        _ => {
                            // Arrêt par le PID exact de notre enfant.
                            let _ = c.kill();
                            let _ = c.wait();
                            break;
                        }
                    }
                }
            }
        }
    }

    fn poser(h: isize, show_cmd: i32, r: (i32, i32, i32, i32)) {
        let wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            flags: 0,
            showCmd: show_cmd as u32,
            ptMinPosition: POINT { x: -1, y: -1 },
            ptMaxPosition: POINT { x: -1, y: -1 },
            rcNormalPosition: RECT {
                left: r.0,
                top: r.1,
                right: r.2,
                bottom: r.3,
            },
        };
        // SAFETY : fenêtre d'un de nos processus enfants ; structure complète, vivante.
        let ok = unsafe { SetWindowPlacement(h as HWND, &wp) };
        assert_ne!(ok, 0, "SetWindowPlacement");
    }

    /// Essai réel : deux fenêtres d'essai dans deux processus enfants (l'exe de test relancé),
    /// placées (une normale à une position connue, une agrandie), puis capturées ; les placements
    /// relus doivent être ceux posés. N'affiche que nom d'exe, genre, placement, longueur de la ligne
    /// de commande et présence d'un aumid.
    #[test]
    #[ignore = "essai réel : ouvre deux fenêtres d'essai sur le bureau"]
    fn essai_reel_capture() {
        activer_dpi_par_ecran();
        let exe = std::env::current_exe().expect("exe de test");
        let avant: std::collections::HashSet<isize> = win::tous_les_hwnd().into_iter().collect();
        let titres = ["sd-P1.1 essai 1", "sd-P1.1 essai 2"];
        let mut essai = Essai {
            enfants: Vec::new(),
            fenetres: Vec::new(),
        };
        for t in titres {
            let c = std::process::Command::new(&exe)
                .args([
                    "--exact",
                    "capture_bureau::tests::fenetre_enfant",
                    "--ignored",
                    "--test-threads=1",
                ])
                .env(VAR_ENFANT, t)
                .stdout(std::process::Stdio::null())
                .stderr(std::process::Stdio::null())
                .spawn()
                .expect("lancement de l'enfant");
            essai.enfants.push(c);
        }
        // Attente bornée de la fenêtre NEUVE de chaque enfant (pid exact, titre attendu, hwnd absent
        // avant les lancements). Titres comparés sans être affichés.
        let fin = Instant::now() + Duration::from_secs(30);
        let pids: Vec<u32> = essai.enfants.iter().map(|c| c.id()).collect();
        let mut trouves: Vec<Option<isize>> = vec![None; titres.len()];
        while trouves.iter().any(Option::is_none) && Instant::now() < fin {
            for v in fenetres_visibles() {
                for (k, (pid, t)) in pids.iter().zip(titres).enumerate() {
                    if trouves[k].is_none()
                        && v.pid == *pid
                        && v.titre == t
                        && !avant.contains(&v.hwnd)
                    {
                        trouves[k] = Some(v.hwnd);
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(200));
        }
        essai.fenetres = trouves.iter().flatten().copied().collect();
        assert_eq!(essai.fenetres.len(), 2, "fenêtres d'essai non apparues");
        let (h1, h2) = (essai.fenetres[0], essai.fenetres[1]);

        // Une fenêtre normale à une position connue (sans activation), une agrandie.
        let r1 = (160, 120, 760, 520);
        let r2 = (220, 180, 980, 700);
        poser(h1, SW_SHOWNOACTIVATE, r1);
        poser(h2, SW_SHOWMAXIMIZED, r2);
        std::thread::sleep(Duration::from_millis(500));

        let etat = capturer(chrono::Utc::now().to_rfc3339());
        let attendus = [(h1, 1u32, r1), (h2, 3u32, r2)];
        for (h, show_cmd, r) in attendus {
            let f = etat
                .fenetres
                .iter()
                .find(|f| f.hwnd == h)
                .expect("fenêtre d'essai absente de la capture");
            let p = f.placement;
            println!(
                "essai : exe={} genre={} show_cmd={} normal=({},{},{},{}) drapeaux={} ordre_z={} \
                 ligne_commande={} car. aumid={}",
                bureau::nom_exe(&f.exe),
                match f.genre {
                    Genre::VsCode { .. } => "vs-code",
                    Genre::Explorateur { .. } => "explorateur",
                    Genre::Appli => "appli",
                },
                p.show_cmd,
                p.normal.gauche,
                p.normal.haut,
                p.normal.droite,
                p.normal.bas,
                p.drapeaux,
                f.ordre_z,
                f.ligne_commande.as_ref().map_or(0, |l| l.chars().count()),
                if f.aumid.is_some() { "oui" } else { "non" },
            );
            assert_eq!(p.show_cmd, show_cmd, "show_cmd relu");
            assert_eq!(
                (
                    p.normal.gauche,
                    p.normal.haut,
                    p.normal.droite,
                    p.normal.bas
                ),
                r,
                "rectangle normal relu"
            );
            assert!(f.genre == Genre::Appli);
            assert!(f.aumid.is_none());
            assert!(
                f.ligne_commande
                    .as_ref()
                    .is_some_and(|l| l.contains("fenetre_enfant"))
            );
        }
        // Les deux fenêtres sont aussi vues par `fenetres_visibles`, avec leur exe.
        let vues = fenetres_visibles();
        for h in [h1, h2] {
            assert!(vues.iter().any(|v| v.hwnd == h && v.exe.is_some()));
        }
        drop(essai);
        std::thread::sleep(Duration::from_millis(300));
        // SAFETY : simple test d'existence des handles de nos fenêtres d'essai.
        let restantes = [h1, h2]
            .iter()
            .filter(|&&h| unsafe { IsWindow(h as HWND) } != 0)
            .count();
        println!("essai : fenêtres d'essai restantes après fermeture = {restantes}");
        assert_eq!(restantes, 0);
    }

    /// Capture réelle du bureau en lecture seule : compteurs et noms d'exe seulement.
    #[test]
    #[ignore = "essai réel : lit les fenêtres du bureau (lecture seule)"]
    fn capture_lecture_seule() {
        use std::collections::BTreeMap;
        let e = capturer(chrono::Utc::now().to_rfc3339());
        let mut genres: BTreeMap<&str, usize> = BTreeMap::new();
        let mut exes: BTreeMap<String, usize> = BTreeMap::new();
        for f in &e.fenetres {
            let g = match f.genre {
                Genre::VsCode { .. } => "vs-code",
                Genre::Explorateur { .. } => "explorateur",
                Genre::Appli => "appli",
            };
            *genres.entry(g).or_default() += 1;
            let marque = if f.aumid.is_some() { " (aumid)" } else { "" };
            *exes
                .entry(format!("{}{marque}", bureau::nom_exe(&f.exe)))
                .or_default() += 1;
        }
        let mut raisons: BTreeMap<String, usize> = BTreeMap::new();
        for c in &e.ecartees {
            let exe = c.exe.as_deref().unwrap_or("?");
            *raisons.entry(format!("{:?}:{exe}", c.raison)).or_default() += 1;
        }
        println!("lecture seule : {} fenêtres retenues", e.fenetres.len());
        println!("  par genre : {genres:?}");
        println!(
            "  avec aumid : {} ; avec ligne de commande : {}",
            e.fenetres.iter().filter(|f| f.aumid.is_some()).count(),
            e.fenetres
                .iter()
                .filter(|f| f.ligne_commande.is_some())
                .count()
        );
        println!("  exes : {exes:?}");
        println!("  écartées : {} {raisons:?}", e.ecartees.len());
        println!("  fenetres_visibles : {}", fenetres_visibles().len());
        // Fenêtres normales dont le rectangle affiché diffère du rectangle normal (ancrées).
        let corrigees = e
            .fenetres
            .iter()
            .filter(|f| win::placement(f.hwnd).is_some_and(|brut| brut != f.placement))
            .count();
        let normales = e
            .fenetres
            .iter()
            .filter(|f| f.placement.show_cmd == SW_NORMALE)
            .count();
        println!(
            "  ancrage : {corrigees} placement(s) corrigé(s) sur {normales} fenêtre(s) normale(s)"
        );
    }
}
