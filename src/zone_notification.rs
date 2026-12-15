//! Zone de notification (Windows) : icône de Session Dock près de l'horloge, avec info-bulle et menu
//! « Ouvrir Session Dock » / « Quitter ». Fermer la fenêtre la masque (réglage `zone_notification`) ; un
//! clic sur l'icône la réaffiche. Relancer Session Dock depuis un raccourci réaffiche l'instance en cours.
//!
//! La fenêtre est masquée et réaffichée par Win32 (`ShowWindow`) : une fenêtre masquée ne reçoit plus
//! d'image d'egui, donc rien ne peut l'y réafficher de l'intérieur.

use eframe::egui;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

/// Icône vivante tant que cette valeur existe (retirée de la zone à sa destruction).
pub struct Zone {
    _icone: tray_icon::TrayIcon,
    /// « Quitter » choisi dans le menu : la fermeture qui suit n'est plus annulée.
    pub quitter: Arc<AtomicBool>,
}

#[cfg(windows)]
mod win {
    use windows_sys::Win32::Foundation::{HWND, LPARAM};
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsIconic, PostMessageW, SW_HIDE,
        SW_RESTORE, SW_SHOW, SetForegroundWindow, ShowWindow, WM_CLOSE,
    };

    pub fn masquer(hwnd: isize) {
        // SAFETY : handle de notre propre fenêtre, ou d'une fenêtre disparue (appel sans effet).
        unsafe { ShowWindow(hwnd as HWND, SW_HIDE) };
    }

    pub fn afficher(hwnd: isize) {
        // SAFETY : idem ; restaurée si réduite, puis mise au premier plan.
        unsafe {
            let h = hwnd as HWND;
            ShowWindow(
                h,
                if IsIconic(h) != 0 {
                    SW_RESTORE
                } else {
                    SW_SHOW
                },
            );
            SetForegroundWindow(h);
        }
    }

    /// Voile DWM : la fenêtre reste « visible » pour Windows et eframe mais n'est pas composée à
    /// l'écran. Sert au démarrage réduit, qu'eframe montre de force après sa première image.
    pub fn voiler(hwnd: isize, oui: bool) {
        use windows_sys::Win32::Graphics::Dwm::{DWMWA_CLOAK, DwmSetWindowAttribute};
        let v: i32 = oui.into();
        // SAFETY : notre propre fenêtre ; `v` vit pendant l'appel, 4 octets.
        unsafe {
            DwmSetWindowAttribute(
                hwnd as HWND,
                DWMWA_CLOAK as u32,
                (&v as *const i32).cast(),
                4,
            )
        };
    }

    pub fn fermer(hwnd: isize) {
        // SAFETY : message posté à notre propre fenêtre.
        unsafe { PostMessageW(hwnd as HWND, WM_CLOSE, 0, 0) };
    }

    /// Fenêtre « Session Dock » du processus `pid` (masquée comprise).
    pub fn fenetre_du_processus(pid: u32) -> Option<isize> {
        struct Quete {
            pid: u32,
            trouve: Option<isize>,
        }
        unsafe extern "system" fn rappel(h: HWND, l: LPARAM) -> i32 {
            // SAFETY : `l` pointe sur la quête, vivante pendant tout EnumWindows.
            let q = unsafe { &mut *(l as *mut Quete) };
            let mut p = 0u32;
            let mut titre = [0u16; 64];
            // SAFETY : tampons de taille donnée.
            let n = unsafe {
                GetWindowThreadProcessId(h, &mut p);
                GetWindowTextW(h, titre.as_mut_ptr(), titre.len() as i32)
            };
            if p == q.pid && String::from_utf16_lossy(&titre[..n.max(0) as usize]) == super::TITRE {
                q.trouve = Some(h as isize);
                return 0;
            }
            1
        }
        let mut q = Quete { pid, trouve: None };
        // SAFETY : rappel et quête valides pendant l'appel.
        unsafe { EnumWindows(Some(rappel), &mut q as *mut Quete as LPARAM) };
        q.trouve
    }
}

#[cfg(not(windows))]
mod win {
    pub fn masquer(_: isize) {}
    pub fn afficher(_: isize) {}
    pub fn fermer(_: isize) {}
    pub fn voiler(_: isize, _: bool) {}
    pub fn fenetre_du_processus(_: u32) -> Option<isize> {
        None
    }
}

pub use win::{afficher, masquer, voiler};

/// Titre de la fenêtre de Session Dock (sert aussi à la retrouver).
pub const TITRE: &str = "Session Dock";

/// Handle Win32 de la fenêtre d'eframe.
pub fn hwnd(cc: &eframe::CreationContext<'_>) -> Option<isize> {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match cc.window_handle().ok()?.as_raw() {
        RawWindowHandle::Win32(h) => Some(h.hwnd.get()),
        _ => None,
    }
}

/// Instance déjà ouverte (verrou des données tenu par un autre processus vivant) : réaffiche sa
/// fenêtre si `montrer` (pas pour un démarrage réduit). Rend `true` si l'instance existe : ce
/// processus n'a plus qu'à s'arrêter.
pub fn reveiller_instance(pid: u32, montrer: bool) -> bool {
    match win::fenetre_du_processus(pid) {
        Some(h) => {
            if montrer {
                win::afficher(h);
            }
            true
        }
        None => false,
    }
}

/// Libellé de l'entrée du menu qui sauvegarde l'état du bureau puis redémarre Windows.
pub const LIBELLE_SAUVER: &str = "Sauvegarder l'état et redémarrer";

/// Lance `"<exe>" sauver-et-redemarrer --donnees <D>` dans un processus à part : la capture, la boîte de
/// confirmation et le redémarrage ne bloquent pas l'interface. Un échec de lancement est journalisé.
#[cfg(windows)]
fn lancer_sauvegarde(donnees: &std::path::Path) {
    let r = std::env::current_exe().and_then(|exe| {
        std::process::Command::new(exe)
            .arg(crate::redemarrage::ARG_SAUVER)
            .arg("--donnees")
            .arg(donnees)
            .spawn()
    });
    if let Err(e) = r {
        let mut entree = crate::journal::Entree::nouvelle(crate::redemarrage::ARG_SAUVER, "echec");
        entree.details = vec![format!("lancement impossible ({:?})", e.kind())];
        let _ = crate::journal::Journal::nouveau(donnees).ecrire(&entree);
    }
}

/// Pose l'icône dans la zone de notification. `donnees` : dossier de données de cette instance, passé
/// au processus de sauvegarde.
pub fn creer(ctx: egui::Context, hwnd: isize, donnees: std::path::PathBuf) -> Result<Zone, String> {
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};
    let i = crate::apparence::icone_fenetre().ok_or("icône illisible")?;
    let icone = tray_icon::Icon::from_rgba(i.rgba, i.width, i.height).map_err(|e| e.to_string())?;
    let ouvrir = MenuItem::new("Ouvrir Session Dock", true, None);
    let sauver = MenuItem::new(LIBELLE_SAUVER, cfg!(windows), None);
    let quitter_item = MenuItem::new("Quitter", true, None);
    let menu = Menu::new();
    menu.append_items(&[
        &ouvrir,
        &PredefinedMenuItem::separator(),
        &sauver,
        &PredefinedMenuItem::separator(),
        &quitter_item,
    ])
    .map_err(|e| e.to_string())?;
    let icone = TrayIconBuilder::new()
        .with_tooltip(TITRE)
        .with_icon(icone)
        .with_menu(Box::new(menu))
        .with_menu_on_left_click(false)
        .build()
        .map_err(|e| e.to_string())?;
    let quitter = Arc::new(AtomicBool::new(false));
    let c2 = ctx.clone();
    TrayIconEvent::set_event_handler(Some(move |e: TrayIconEvent| {
        let montrer = matches!(
            e,
            TrayIconEvent::Click {
                button: MouseButton::Left,
                button_state: MouseButtonState::Up,
                ..
            } | TrayIconEvent::DoubleClick {
                button: MouseButton::Left,
                ..
            }
        );
        if montrer {
            win::afficher(hwnd);
            c2.request_repaint();
        }
    }));
    let (id_ouvrir, id_sauver, id_quitter, q2) = (
        ouvrir.id().clone(),
        sauver.id().clone(),
        quitter_item.id().clone(),
        quitter.clone(),
    );
    MenuEvent::set_event_handler(Some(Arc::new(move |e: MenuEvent| {
        if e.id == id_ouvrir {
            win::afficher(hwnd);
            ctx.request_repaint();
        } else if e.id == id_sauver {
            #[cfg(windows)]
            lancer_sauvegarde(&donnees);
            #[cfg(not(windows))]
            let _ = &donnees;
        } else if e.id == id_quitter {
            q2.store(true, Ordering::SeqCst);
            win::fermer(hwnd);
            ctx.request_repaint();
        }
    })));
    Ok(Zone {
        _icone: icone,
        quitter,
    })
}
