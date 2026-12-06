//! Ressource Windows de l'exe : icône (Explorateur, barre des tâches, raccourci) et informations de
//! version (nom, version, éditeur), lues par Windows dans Propriétés > Détails.

fn main() {
    println!("cargo:rerun-if-changed=assets/icone.ico");
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(windows)]
    {
        if std::env::var("CARGO_CFG_TARGET_OS").as_deref() != Ok("windows") {
            return;
        }
        let version = env!("CARGO_PKG_VERSION");
        let mut r = winresource::WindowsResource::new();
        r.set_icon("assets/icone.ico")
            .set("ProductName", "Session Dock")
            .set("FileDescription", "Session Dock")
            .set("CompanyName", "t3t4rd-3652")
            .set("LegalCopyright", "© 2026 t3t4rd-3652")
            .set("OriginalFilename", "session-dock.exe")
            .set("InternalName", "session-dock")
            .set("ProductVersion", version)
            .set("FileVersion", version)
            .set_language(0x040C); // français (France)
        // sans rc.exe (SDK Windows absent), échec franc : un exe sans icône ne doit pas passer
        if let Err(e) = r.compile() {
            panic!("ressource Windows non compilée (rc.exe du SDK Windows ?) : {e}");
        }
    }
}
