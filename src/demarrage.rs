//! Démarrage avec Windows, pour l'utilisateur seul et sans élévation : valeur « Session Dock »
//! de `HKCU\Software\Microsoft\Windows\CurrentVersion\Run`. Le registre est la seule source du
//! réglage : l'option `--reduit` dans la commande inscrite dit « démarrer réduit dans la zone de
//! notification ». Une désactivation faite dans le Gestionnaire des tâches (onglet Démarrage, clé
//! `StartupApproved\Run`) compte comme « pas de démarrage » ; réactiver depuis Session Dock l'efface.

use std::path::Path;

/// Nom de la valeur inscrite (le même que celui du raccourci).
pub const VALEUR: &str = "Session Dock";
/// Option de ligne de commande : fenêtre cachée au lancement, icône seule près de l'horloge.
pub const OPTION_REDUIT: &str = "--reduit";

/// État du démarrage avec Windows.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct Demarrage {
    pub actif: bool,
    pub reduit: bool,
}

/// Commande inscrite pour `exe`.
pub fn commande(exe: &Path, reduit: bool) -> String {
    let mut c = format!("\"{}\"", exe.display());
    if reduit {
        c.push(' ');
        c.push_str(OPTION_REDUIT);
    }
    c
}

/// État lu : `valeur` de la clé Run (absente : `None`) et octets de `StartupApproved\Run`.
pub fn analyser(valeur: Option<&str>, approbation: Option<&[u8]>) -> Demarrage {
    match valeur {
        Some(v) if approuve(approbation) => Demarrage {
            actif: true,
            reduit: v.split_whitespace().any(|m| m == OPTION_REDUIT),
        },
        Some(v) => Demarrage {
            actif: false,
            reduit: v.split_whitespace().any(|m| m == OPTION_REDUIT),
        },
        None => Demarrage::default(),
    }
}

/// Gestionnaire des tâches : premier octet pair = activé (02, 06), impair = désactivé (03, 07) ;
/// pas de valeur = activé.
pub fn approuve(octets: Option<&[u8]>) -> bool {
    match octets {
        Some([premier, ..]) => premier & 1 == 0,
        _ => true,
    }
}

/// Clés lues et écrites (sous HKCU) ; autres que celles de Windows dans les tests.
#[derive(Debug, Clone)]
pub struct Cles {
    pub run: String,
    pub approbation: String,
}

impl Cles {
    /// Clés `<base>\Run` et `<base>\Approbation` sous HKCU (tests et captures).
    pub fn sous(base: &str) -> Self {
        Cles {
            run: format!(r"{base}\Run"),
            approbation: format!(r"{base}\Approbation"),
        }
    }

    pub fn windows() -> Self {
        Cles {
            run: r"Software\Microsoft\Windows\CurrentVersion\Run".into(),
            approbation: r"Software\Microsoft\Windows\CurrentVersion\Explorer\StartupApproved\Run"
                .into(),
        }
    }
}

#[cfg(windows)]
pub(crate) mod registre {
    use windows_sys::Win32::Foundation::{ERROR_FILE_NOT_FOUND, ERROR_SUCCESS};
    use windows_sys::Win32::System::Registry::{
        HKEY, HKEY_CURRENT_USER, KEY_SET_VALUE, REG_OPTION_NON_VOLATILE, REG_SZ, RRF_RT_REG_BINARY,
        RRF_RT_REG_SZ, RegCloseKey, RegCreateKeyExW, RegDeleteKeyValueW, RegGetValueW,
        RegSetValueExW,
    };

    fn large(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    /// Octets d'une valeur (type demandé par `drapeaux`), `None` si la clé ou la valeur manque.
    fn lire_octets(cle: &str, nom: &str, drapeaux: u32) -> Result<Option<Vec<u8>>, String> {
        let (c, n) = (large(cle), large(nom));
        let mut taille = 0u32;
        // SAFETY : chaînes terminées par 0 ; premier appel sans tampon pour connaître la taille.
        let e = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                c.as_ptr(),
                n.as_ptr(),
                drapeaux,
                std::ptr::null_mut(),
                std::ptr::null_mut(),
                &mut taille,
            )
        };
        if e == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if e != ERROR_SUCCESS {
            return Err(format!("lecture de {cle}\\{nom} : erreur {e}"));
        }
        let mut tampon = vec![0u8; taille as usize];
        // SAFETY : tampon de `taille` octets.
        let e = unsafe {
            RegGetValueW(
                HKEY_CURRENT_USER,
                c.as_ptr(),
                n.as_ptr(),
                drapeaux,
                std::ptr::null_mut(),
                tampon.as_mut_ptr().cast(),
                &mut taille,
            )
        };
        if e == ERROR_FILE_NOT_FOUND {
            return Ok(None);
        }
        if e != ERROR_SUCCESS {
            return Err(format!("lecture de {cle}\\{nom} : erreur {e}"));
        }
        tampon.truncate(taille as usize);
        Ok(Some(tampon))
    }

    pub fn lire_texte(cle: &str, nom: &str) -> Result<Option<String>, String> {
        Ok(lire_octets(cle, nom, RRF_RT_REG_SZ)?.map(|o| {
            let u: Vec<u16> = o
                .as_chunks::<2>()
                .0
                .iter()
                .map(|p| u16::from_le_bytes(*p))
                .take_while(|&c| c != 0)
                .collect();
            String::from_utf16_lossy(&u)
        }))
    }

    pub fn lire_binaire(cle: &str, nom: &str) -> Result<Option<Vec<u8>>, String> {
        lire_octets(cle, nom, RRF_RT_REG_BINARY)
    }

    pub fn ecrire_texte(cle: &str, nom: &str, valeur: &str) -> Result<(), String> {
        let (c, n, v) = (large(cle), large(nom), large(valeur));
        let mut h: HKEY = std::ptr::null_mut();
        // SAFETY : chaînes terminées par 0 ; la clé ouverte est refermée plus bas.
        let e = unsafe {
            RegCreateKeyExW(
                HKEY_CURRENT_USER,
                c.as_ptr(),
                0,
                std::ptr::null(),
                REG_OPTION_NON_VOLATILE,
                KEY_SET_VALUE,
                std::ptr::null(),
                &mut h,
                std::ptr::null_mut(),
            )
        };
        if e != ERROR_SUCCESS {
            return Err(format!("ouverture de {cle} : erreur {e}"));
        }
        // SAFETY : `v` vit pendant l'appel ; taille en octets, 0 final compris.
        let e = unsafe {
            RegSetValueExW(
                h,
                n.as_ptr(),
                0,
                REG_SZ,
                v.as_ptr().cast(),
                (v.len() * 2) as u32,
            )
        };
        // SAFETY : clé ouverte ci-dessus.
        unsafe { RegCloseKey(h) };
        if e != ERROR_SUCCESS {
            return Err(format!("écriture de {cle}\\{nom} : erreur {e}"));
        }
        Ok(())
    }

    /// Retire une valeur ; absente (clé comprise) : rien à faire.
    pub fn effacer(cle: &str, nom: &str) -> Result<(), String> {
        let (c, n) = (large(cle), large(nom));
        // SAFETY : chaînes terminées par 0.
        let e = unsafe { RegDeleteKeyValueW(HKEY_CURRENT_USER, c.as_ptr(), n.as_ptr()) };
        if e == ERROR_SUCCESS || e == ERROR_FILE_NOT_FOUND {
            Ok(())
        } else {
            Err(format!("effacement de {cle}\\{nom} : erreur {e}"))
        }
    }
}

/// État actuel du démarrage avec Windows.
#[cfg(windows)]
pub fn lire(cles: &Cles) -> Result<Demarrage, String> {
    let v = registre::lire_texte(&cles.run, VALEUR)?;
    let a = match v {
        Some(_) => registre::lire_binaire(&cles.approbation, VALEUR)?,
        None => None,
    };
    Ok(analyser(v.as_deref(), a.as_deref()))
}

/// Inscrit (`actif`) ou retire le démarrage de `exe`. Inscrire efface une désactivation faite dans
/// le Gestionnaire des tâches, sans quoi l'interrupteur resterait sans effet.
#[cfg(windows)]
pub fn ecrire(cles: &Cles, exe: &Path, d: Demarrage) -> Result<(), String> {
    if d.actif {
        registre::ecrire_texte(&cles.run, VALEUR, &commande(exe, d.reduit))?;
    } else {
        registre::effacer(&cles.run, VALEUR)?;
    }
    registre::effacer(&cles.approbation, VALEUR)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::path::PathBuf;

    #[test]
    fn commande_et_lecture() {
        let exe = PathBuf::from(r"C:\Users\u\AppData\Local\Programs\session dock\session-dock.exe");
        let c = commande(&exe, false);
        assert_eq!(c, format!("\"{}\"", exe.display()));
        assert_eq!(
            analyser(Some(&c), None),
            Demarrage {
                actif: true,
                reduit: false
            }
        );
        let c = commande(&exe, true);
        assert!(c.ends_with(" --reduit"));
        assert_eq!(
            analyser(Some(&c), None),
            Demarrage {
                actif: true,
                reduit: true
            }
        );
        // un chemin qui contient « --reduit » sans être l'option ne compte pas
        let piege = commande(Path::new(r"C:\x--reduit\l.exe"), false);
        assert!(!analyser(Some(&piege), None).reduit);
        assert_eq!(analyser(None, Some(&[2, 0])), Demarrage::default());
    }

    #[test]
    fn gestionnaire_des_taches() {
        let c = commande(Path::new(r"C:\l.exe"), true);
        for (octets, actif) in [
            (vec![2u8, 0, 0, 0], true),
            (vec![6u8, 0], true),
            (vec![3u8, 0, 0, 0], false),
            (vec![7u8], false),
            (vec![], true),
        ] {
            let d = analyser(Some(&c), Some(&octets));
            assert_eq!(d.actif, actif, "{octets:?}");
            assert!(d.reduit, "le choix « réduit » reste lisible même désactivé");
        }
    }

    /// Aller-retour dans une clé de test de HKCU (jamais la vraie clé Run), effacée à la fin.
    #[cfg(windows)]
    #[test]
    fn registre_aller_retour() {
        let base = format!(r"Software\session-dock-tests\{}", uuid::Uuid::new_v4());
        let cles = Cles::sous(&base);
        let exe = PathBuf::from(r"C:\Programmes\session-dock.exe");
        let resultat = std::panic::catch_unwind(|| {
            assert_eq!(lire(&cles).unwrap(), Demarrage::default());
            let d = Demarrage {
                actif: true,
                reduit: true,
            };
            ecrire(&cles, &exe, d).unwrap();
            assert_eq!(lire(&cles).unwrap(), d);
            // désactivé dans le Gestionnaire des tâches : lu inactif, puis réactivé par Session Dock
            registre::ecrire_texte(&cles.run, "autre", "x").unwrap();
            registre::ecrire_texte(&cles.approbation, "autre", "x").unwrap();
            ecrire_binaire_test(&cles.approbation, &[3, 0, 0, 0]);
            assert!(!lire(&cles).unwrap().actif);
            let d = Demarrage {
                actif: true,
                reduit: false,
            };
            ecrire(&cles, &exe, d).unwrap();
            assert_eq!(lire(&cles).unwrap(), d);
            ecrire(&cles, &exe, Demarrage::default()).unwrap();
            assert_eq!(lire(&cles).unwrap(), Demarrage::default());
            // effacer ce qui manque déjà n'est pas une erreur
            ecrire(&cles, &exe, Demarrage::default()).unwrap();
            assert_eq!(
                registre::lire_texte(&cles.run, "autre").unwrap().as_deref(),
                Some("x")
            );
        });
        supprimer_arbre_test(r"Software\session-dock-tests");
        resultat.unwrap();
    }

    #[cfg(windows)]
    fn ecrire_binaire_test(cle: &str, octets: &[u8]) {
        use windows_sys::Win32::System::Registry::{
            HKEY_CURRENT_USER, REG_BINARY, RegSetKeyValueW,
        };
        let c: Vec<u16> = cle.encode_utf16().chain([0]).collect();
        let n: Vec<u16> = VALEUR.encode_utf16().chain([0]).collect();
        // SAFETY : chaînes terminées par 0, octets vivants pendant l'appel.
        let e = unsafe {
            RegSetKeyValueW(
                HKEY_CURRENT_USER,
                c.as_ptr(),
                n.as_ptr(),
                REG_BINARY,
                octets.as_ptr().cast(),
                octets.len() as u32,
            )
        };
        assert_eq!(e, 0, "RegSetKeyValueW");
    }

    #[cfg(windows)]
    fn supprimer_arbre_test(cle: &str) {
        use windows_sys::Win32::System::Registry::{HKEY_CURRENT_USER, RegDeleteTreeW};
        let c: Vec<u16> = cle.encode_utf16().chain([0]).collect();
        // SAFETY : chaîne terminée par 0 ; clé propre aux tests.
        unsafe { RegDeleteTreeW(HKEY_CURRENT_USER, c.as_ptr()) };
    }
}
