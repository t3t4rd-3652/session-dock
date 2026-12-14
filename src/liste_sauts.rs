//! Liste de raccourcis (jump list) du bouton de Session Dock dans la barre des tâches : une tâche
//! « Sauvegarder l'état et redémarrer » qui relance l'exe avec l'argument [`ARG_TACHE`].
//!
//! Séquence `ICustomDestinationList` : `BeginList`, `AddUserTasks` (un `IShellLinkW` titré par
//! `PKEY_Title`), `CommitList`. Aucun `SetAppID` : la liste suit l'AUMID par défaut du processus,
//! dérivé du chemin de l'exe, qui est celui du raccourci épinglé (ni le dépôt, ni eframe, ni winit
//! n'en posent un explicite). La liste n'est visible que si Session Dock est épinglé ou ouvert.

use std::mem::ManuallyDrop;
use std::path::Path;

use windows::Win32::Foundation::RPC_E_CHANGED_MODE;
use windows::Win32::Storage::EnhancedStorage::PKEY_Title;
use windows::Win32::System::Com::StructuredStorage::{
    PROPVARIANT, PROPVARIANT_0, PROPVARIANT_0_0, PROPVARIANT_0_0_0, PropVariantClear,
};
use windows::Win32::System::Com::{
    CLSCTX_INPROC_SERVER, COINIT_APARTMENTTHREADED, CoCreateInstance, CoInitializeEx,
    CoUninitialize,
};
use windows::Win32::System::Variant::VT_LPWSTR;
use windows::Win32::UI::Shell::Common::{IObjectArray, IObjectCollection};
use windows::Win32::UI::Shell::PropertiesSystem::IPropertyStore;
use windows::Win32::UI::Shell::{
    DestinationList, EnumerableObjectCollection, ICustomDestinationList, IShellLinkW, SHStrDupW,
    ShellLink,
};
use windows::core::{HSTRING, Interface, PCWSTR};

/// Argument passé à l'exe par la tâche de la liste de raccourcis.
pub const ARG_TACHE: &str = "sauver-et-redemarrer";
/// Titre de la tâche affiché dans la liste de raccourcis.
pub const LIBELLE_TACHE: &str = "Sauvegarder l'état et redémarrer";
/// Info-bulle de la tâche (courte : au plus `INFOTIPSIZE`, 1 024 caractères).
const DESCRIPTION: &str =
    "Mémorise les fenêtres ouvertes, redémarre Windows puis les rouvre à la même place";

/// Pose (ou remplace) la liste de raccourcis du processus courant : une seule tâche qui lance
/// `exe` avec [`ARG_TACHE`], icône de `exe` (index 0). `exe` doit être un chemin absolu.
/// Erreur : étape et code HRESULT, jamais de chemin.
pub fn poser(exe: &Path) -> Result<(), String> {
    if !exe.is_absolute() {
        return Err("liste de raccourcis : chemin de l'exe non absolu".into());
    }
    let _com = Com::initialiser()?;
    // Les interfaces vivent dans `poser_dans` : libérées avant `CoUninitialize` (garde `_com`).
    poser_dans(exe)
}

/// Supprime la liste de raccourcis de l'AUMID du processus courant (désinstallation, essais).
/// N'atteint que la liste de l'exe qui l'appelle : à appeler depuis Session Dock lui-même, pas
/// depuis le script d'installation.
pub fn retirer() -> Result<(), String> {
    let _com = Com::initialiser()?;
    retirer_dans()
}

fn poser_dans(exe: &Path) -> Result<(), String> {
    // SAFETY : COM est initialisé sur ce fil (garde `Com` du parent) ; CLSID et interface sont
    // ceux du Shell, sans agrégation.
    let liste: ICustomDestinationList =
        unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER) }
            .map_err(echec("création de la liste"))?;
    // Tout ce qui peut échouer est préparé avant `BeginList` : rien à abandonner jusque-là.
    let lien = lien_tache(exe)?;
    // SAFETY : COM initialisé sur ce fil ; collection du Shell, sans agrégation.
    let taches: IObjectCollection =
        unsafe { CoCreateInstance(&EnumerableObjectCollection, None, CLSCTX_INPROC_SERVER) }
            .map_err(echec("création de la collection"))?;
    // SAFETY : `lien` est un objet COM valide ; la collection en prend une référence.
    unsafe { taches.AddObject(&lien) }.map_err(echec("ajout de la tâche"))?;

    let mut places = 0u32;
    // SAFETY : `places` est un u32 vivant pendant l'appel ; l'objet rendu (destinations retirées
    // par l'utilisateur) ne sert pas aux tâches et est libéré à la fin de la portée.
    let _retirees: IObjectArray =
        unsafe { liste.BeginList(&mut places) }.map_err(echec("ouverture de la liste"))?;
    // SAFETY : la liste est ouverte par `BeginList` ; `taches` (IObjectArray) est valide.
    let pose = unsafe { liste.AddUserTasks(&taches) }
        // SAFETY : même liste ouverte ; `CommitList` la ferme.
        .and_then(|()| unsafe { liste.CommitList() });
    if let Err(e) = pose {
        // SAFETY : abandonne la liste ouverte par `BeginList` ; son propre échec n'ajoute rien.
        let _ = unsafe { liste.AbortList() };
        return Err(echec("pose des tâches")(e));
    }
    Ok(())
}

/// Lien de la tâche : `exe` + [`ARG_TACHE`], icône de l'exe, titre [`LIBELLE_TACHE`].
fn lien_tache(exe: &Path) -> Result<IShellLinkW, String> {
    let chemin = HSTRING::from(exe);
    // SAFETY : COM initialisé sur ce fil ; objet lien du Shell, sans agrégation.
    let lien: IShellLinkW = unsafe { CoCreateInstance(&ShellLink, None, CLSCTX_INPROC_SERVER) }
        .map_err(echec("création du lien"))?;
    // SAFETY : chaînes HSTRING terminées par un nul, vivantes pendant chaque appel ; le lien les
    // copie.
    unsafe {
        lien.SetPath(&chemin).map_err(echec("chemin du lien"))?;
        lien.SetArguments(&HSTRING::from(ARG_TACHE))
            .map_err(echec("arguments du lien"))?;
        lien.SetIconLocation(&chemin, 0)
            .map_err(echec("icône du lien"))?;
        lien.SetDescription(&HSTRING::from(DESCRIPTION))
            .map_err(echec("description du lien"))?;
    }
    let proprietes: IPropertyStore = lien.cast().map_err(echec("propriétés du lien"))?;
    ecrire_titre(&proprietes, LIBELLE_TACHE)?;
    // SAFETY : magasin de propriétés valide, obtenu du lien.
    unsafe { proprietes.Commit() }.map_err(echec("enregistrement du titre"))?;
    Ok(lien)
}

/// `PKEY_Title` en VT_LPWSTR (équivalent de `InitPropVariantFromString`, en ligne dans le SDK).
fn ecrire_titre(proprietes: &IPropertyStore, titre: &str) -> Result<(), String> {
    // SAFETY : chaîne HSTRING terminée par un nul ; la copie rendue est allouée par
    // `CoTaskMemAlloc` et libérée plus bas par `PropVariantClear`.
    let texte = unsafe { SHStrDupW(&HSTRING::from(titre)) }.map_err(echec("copie du titre"))?;
    let mut valeur = PROPVARIANT {
        Anonymous: PROPVARIANT_0 {
            Anonymous: ManuallyDrop::new(PROPVARIANT_0_0 {
                vt: VT_LPWSTR,
                wReserved1: 0,
                wReserved2: 0,
                wReserved3: 0,
                Anonymous: PROPVARIANT_0_0_0 { pwszVal: texte },
            }),
        },
    };
    // SAFETY : clé et valeur valides pendant l'appel ; le magasin copie la valeur.
    let ecrit = unsafe { proprietes.SetValue(&PKEY_Title, &valeur) };
    // Libération dans tous les cas (le PROPVARIANT de cette version n'a pas de `Drop`).
    // SAFETY : `valeur` est un VT_LPWSTR dont la chaîne vient de `SHStrDupW` (CoTaskMemAlloc).
    let _ = unsafe { PropVariantClear(&mut valeur) };
    ecrit.map_err(echec("titre du lien"))
}

fn retirer_dans() -> Result<(), String> {
    // SAFETY : COM initialisé sur ce fil (garde `Com` du parent) ; objet du Shell.
    let liste: ICustomDestinationList =
        unsafe { CoCreateInstance(&DestinationList, None, CLSCTX_INPROC_SERVER) }
            .map_err(echec("création de la liste"))?;
    // SAFETY : un AUMID nul désigne celui du processus courant.
    unsafe { liste.DeleteList(PCWSTR::null()) }.map_err(echec("suppression de la liste"))
}

/// Erreur COM réduite à l'étape et au code HRESULT.
fn echec(etape: &'static str) -> impl Fn(windows::core::Error) -> String {
    move |e| {
        format!(
            "liste de raccourcis, {etape} : HRESULT {:#010x}",
            e.code().0 as u32
        )
    }
}

/// COM en appartement monothread sur le fil courant, le temps de la garde. Déjà initialisé en
/// multithread (`RPC_E_CHANGED_MODE`) : utilisé tel quel, sans `CoUninitialize`.
struct Com {
    a_liberer: bool,
}

impl Com {
    fn initialiser() -> Result<Self, String> {
        // SAFETY : aucun pointeur réservé ; appel équilibré par `CoUninitialize` dans `Drop`
        // quand il réussit (S_OK ou S_FALSE).
        let hr = unsafe { CoInitializeEx(None, COINIT_APARTMENTTHREADED) };
        if hr.is_ok() {
            Ok(Com { a_liberer: true })
        } else if hr == RPC_E_CHANGED_MODE {
            Ok(Com { a_liberer: false })
        } else {
            Err(format!(
                "liste de raccourcis, initialisation COM : HRESULT {:#010x}",
                hr.0 as u32
            ))
        }
    }
}

impl Drop for Com {
    fn drop(&mut self) {
        if self.a_liberer {
            // SAFETY : équilibre le `CoInitializeEx` réussi de ce fil ; les interfaces ont été
            // libérées avant (fonctions `*_dans`).
            unsafe { CoUninitialize() };
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;
    use std::path::PathBuf;
    use std::time::Duration;

    #[test]
    fn argument_en_un_seul_mot_sans_guillemets() {
        // `SetArguments` ne met pas de guillemets : l'argument doit rester un seul mot.
        assert!(!ARG_TACHE.is_empty());
        assert!(ARG_TACHE.is_ascii());
        assert!(
            !ARG_TACHE
                .chars()
                .any(|c| c.is_whitespace() || c == '"' || c == '\'')
        );
        assert!(!ARG_TACHE.starts_with('-'));
    }

    #[test]
    fn libelles_non_vides_et_courts() {
        assert!(!LIBELLE_TACHE.trim().is_empty());
        assert!(LIBELLE_TACHE.encode_utf16().count() < 260);
        assert!(!DESCRIPTION.trim().is_empty());
        assert!(DESCRIPTION.encode_utf16().count() < 1024);
    }

    #[test]
    fn chemin_relatif_refuse_sans_toucher_a_com() {
        let e = poser(Path::new("session-dock.exe")).expect_err("chemin relatif");
        assert!(e.contains("non absolu"));
        assert!(!e.contains("session-dock.exe"));
    }

    #[test]
    fn erreur_reduite_a_l_etape_et_au_code() {
        let e = echec("étape")(windows::core::Error::from_hresult(RPC_E_CHANGED_MODE));
        assert_eq!(e, "liste de raccourcis, étape : HRESULT 0x80010106");
    }

    fn dossier_listes() -> PathBuf {
        PathBuf::from(std::env::var_os("APPDATA").expect("APPDATA"))
            .join(r"Microsoft\Windows\Recent\CustomDestinations")
    }

    /// Contenu de chaque liste du dossier, par nom de fichier (comparé, jamais affiché : les
    /// listes des autres applis portent des données privées).
    fn instantane() -> HashMap<String, Vec<u8>> {
        let mut vus = HashMap::new();
        for entree in std::fs::read_dir(dossier_listes()).expect("dossier des listes") {
            let entree = entree.expect("entrée");
            let nom = entree.file_name().to_string_lossy().into_owned();
            if nom.ends_with(".customDestinations-ms")
                && let Ok(octets) = std::fs::read(entree.path())
            {
                vus.insert(nom, octets);
            }
        }
        vus
    }

    /// Noms des fichiers créés, modifiés ou supprimés entre deux instantanés (triés).
    fn differences(
        avant: &HashMap<String, Vec<u8>>,
        apres: &HashMap<String, Vec<u8>>,
    ) -> Vec<String> {
        let mut noms: Vec<String> = avant
            .keys()
            .chain(apres.keys())
            .filter(|n| avant.get(*n) != apres.get(*n))
            .cloned()
            .collect();
        noms.sort();
        noms.dedup();
        noms
    }

    fn contient_utf16(octets: &[u8], texte: &str) -> bool {
        let motif: Vec<u8> = texte.encode_utf16().flat_map(u16::to_le_bytes).collect();
        octets.windows(motif.len()).any(|f| f == motif.as_slice())
    }

    /// Retire la liste de l'exe de test même si l'essai panique.
    struct Retrait;
    impl Drop for Retrait {
        fn drop(&mut self) {
            let _ = retirer();
        }
    }

    /// Essai réel (poste Windows) : pose la liste de l'exe de test (AUMID propre à son chemin sous
    /// `target`), vérifie le fichier écrit, puis la retire.
    /// `cargo test --lib liste_sauts -- --ignored --test-threads=1 --nocapture`
    #[test]
    #[ignore = "écrit la liste de raccourcis réelle de l'exe de test"]
    fn pose_puis_retrait_reels() {
        let exe = std::env::current_exe().expect("exe de test");
        let avant = instantane();
        let _retrait = Retrait;

        poser(&exe).expect("pose");
        let mut apres = instantane();
        let mut changes = differences(&avant, &apres);
        let mut a_nous: Vec<String> = Vec::new();
        for _ in 0..30 {
            a_nous = changes
                .iter()
                .filter(|n| apres.get(*n).is_some_and(|o| contient_utf16(o, ARG_TACHE)))
                .cloned()
                .collect();
            if !a_nous.is_empty() {
                break;
            }
            std::thread::sleep(Duration::from_millis(100));
            apres = instantane();
            changes = differences(&avant, &apres);
        }
        println!(
            "listes avant : {} ; après pose : {}",
            avant.len(),
            apres.len()
        );
        for n in &changes {
            let etat = match (avant.contains_key(n), apres.contains_key(n)) {
                (false, true) => "créée",
                (true, false) => "supprimée",
                _ => "modifiée",
            };
            let qui = if a_nous.contains(n) {
                "exe de test"
            } else {
                "AUTRE appli"
            };
            println!("  pose : {n} {etat} ({qui})");
        }
        assert_eq!(a_nous.len(), 1, "une seule liste porte la tâche");
        let notre = a_nous[0].clone();
        assert!(
            contient_utf16(&apres[&notre], LIBELLE_TACHE),
            "titre présent dans la liste"
        );
        assert!(
            !avant
                .get(&notre)
                .is_some_and(|o| contient_utf16(o, ARG_TACHE)),
            "la tâche n'existait pas avant l'essai"
        );

        retirer().expect("retrait");
        let fin = instantane();
        for n in differences(&apres, &fin) {
            let qui = if n == notre {
                "exe de test"
            } else {
                "AUTRE appli"
            };
            let etat = if fin.contains_key(&n) {
                "modifiée"
            } else {
                "supprimée"
            };
            println!("  retrait : {n} {etat} ({qui})");
        }
        assert!(
            !fin.get(&notre)
                .is_some_and(|o| contient_utf16(o, ARG_TACHE)),
            "la tâche a disparu après le retrait"
        );
        // Retrait d'une liste absente : doit rester sans erreur (désinstallation répétée).
        let second = retirer();
        println!("second retrait : {second:?}");
        assert!(second.is_ok());
    }
}
