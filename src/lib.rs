//! Session Dock : retrouver, rouvrir et reprendre les conversations Claude Code dans VS Code (ou
//! ouvrir leur dossier dans Zed).
//!
//! Liste les projets et leurs sessions Claude, ouvre un dossier, reprend une session par le lien de
//! l'extension, et ne ferme une fenêtre que par le protocole du compagnon (jamais par un message Win32).

pub mod apparence;
pub mod atomique;
pub mod bureau;
#[cfg(windows)]
pub mod capture_bureau;
pub mod catalogue;
pub mod chemins;
pub mod compagnon;
pub mod composants;
pub mod config;
pub mod decouverte;
pub mod demarrage;
#[cfg(windows)]
pub mod explorateur;
pub mod fermeture;
pub mod filtre;
pub mod formats_claude;
pub mod icones;
pub mod journal;
pub mod lien;
#[cfg(windows)]
pub mod liste_sauts;
pub mod moteur;
pub mod onglets_vscode;
pub mod processus;
#[cfg(windows)]
pub mod redemarrage;
pub mod reprise;
pub mod restauration;
pub mod restauration_vscode;
pub mod ui;
pub mod vscode;
pub mod zed;
pub mod zed_synchro;
#[cfg(windows)]
pub mod zone_notification;

pub fn version() -> &'static str {
    env!("CARGO_PKG_VERSION")
}
