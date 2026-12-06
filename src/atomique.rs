//! Écriture atomique et lecture discrète (règles communes à Session Dock et au compagnon).
//!
//! - Écriture : fichier temporaire unique dans le même dossier (`<nom>.<aléa>.tmp`), puis renommage
//!   par-dessus la cible, repris jusqu'à 15 fois avec une attente progressive (10 ms, ×1,5, plafond 500 ms)
//!   si la cible est verrouillée par un lecteur.
//! - Lecture discrète : un fichier modifié il y a moins de `calme`, ou dont un `.tmp` voisin a moins de
//!   `delai_tmp`, est « instable » : on le relira plus tard. Jamais de verrou exclusif tenu en lecture.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::time::{Duration, SystemTime};

/// Nombre de tentatives de renommage.
pub const TENTATIVES: u32 = 15;

/// Attentes successives entre deux tentatives : 10 ms, puis ×1,5, plafond 500 ms.
pub fn attentes() -> Vec<Duration> {
    let mut v = Vec::new();
    let mut ms = 10.0_f64;
    for _ in 0..TENTATIVES - 1 {
        v.push(Duration::from_millis(ms.round() as u64));
        ms = (ms * 1.5).min(500.0);
    }
    v
}

/// Nom du fichier temporaire unique pour `cible`.
pub fn nom_temporaire(cible: &Path) -> PathBuf {
    let nom = cible
        .file_name()
        .map(|n| n.to_string_lossy().into_owned())
        .unwrap_or_else(|| "fichier".into());
    let alea = uuid::Uuid::new_v4().simple().to_string();
    cible.with_file_name(format!("{nom}.{}.tmp", &alea[..12]))
}

/// Renomme `de` vers `vers` (remplace la cible), avec les reprises du protocole.
pub fn renommer_avec_reprises(de: &Path, vers: &Path) -> io::Result<u32> {
    let mut derniere = None;
    let att = attentes();
    for essai in 0..TENTATIVES {
        match fs::rename(de, vers) {
            Ok(()) => return Ok(essai + 1),
            Err(e) => {
                derniere = Some(e);
                if let Some(d) = att.get(essai as usize) {
                    std::thread::sleep(*d);
                }
            }
        }
    }
    Err(derniere.unwrap_or_else(|| io::Error::other("renommage impossible")))
}

/// Écrit `contenu` dans `cible` de façon atomique. Rend le nombre de tentatives de renommage.
pub fn ecrire_atomique(cible: &Path, contenu: &[u8]) -> io::Result<u32> {
    if let Some(parent) = cible.parent()
        && !parent.as_os_str().is_empty()
    {
        fs::create_dir_all(parent)?;
    }
    let tmp = nom_temporaire(cible);
    let r = (|| {
        let mut f = fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&tmp)?;
        f.write_all(contenu)?;
        f.sync_all()?;
        drop(f);
        renommer_avec_reprises(&tmp, cible)
    })();
    if r.is_err() {
        let _ = fs::remove_file(&tmp);
    }
    r
}

/// Résultat d'une lecture discrète.
#[derive(Debug, PartialEq, Eq)]
pub enum Lecture {
    Contenu(Vec<u8>),
    Absent,
    /// Écriture en cours ou trop récente : relire plus tard.
    Instable,
    Erreur(String),
}

/// Paramètres de lecture discrète.
#[derive(Debug, Clone, Copy)]
pub struct Discretion {
    /// Calme exigé depuis la dernière modification du fichier.
    pub calme: Duration,
    /// Âge en dessous duquel un `.tmp` voisin rend le fichier instable.
    pub delai_tmp: Duration,
}

impl Discretion {
    /// Fichiers de Claude : 250 ms de calme, aucun `.tmp` de moins de 2 s.
    pub const CLAUDE: Discretion = Discretion {
        calme: Duration::from_millis(250),
        delai_tmp: Duration::from_secs(2),
    };
    /// Fichiers du compagnon (protocole) : `.tmp` voisin de moins de 2 s ; pas d'exigence de calme
    /// (le renommage est atomique, un JSON incomplet est relu).
    pub const COMPAGNON: Discretion = Discretion {
        calme: Duration::ZERO,
        delai_tmp: Duration::from_secs(2),
    };
}

/// Âge d'un fichier d'après sa date de modification (0 si dans le futur).
pub fn age(meta: &fs::Metadata, maintenant: SystemTime) -> Duration {
    meta.modified()
        .ok()
        .and_then(|m| maintenant.duration_since(m).ok())
        .unwrap_or(Duration::ZERO)
}

/// Un `.tmp` voisin de `chemin` (nom commençant par le nom du fichier, ou par son nom sans extension
/// suivi d'un point) a-t-il moins de `delai` ?
pub fn tmp_recent(chemin: &Path, delai: Duration, maintenant: SystemTime) -> bool {
    let (Some(dossier), Some(nom)) = (chemin.parent(), chemin.file_name()) else {
        return false;
    };
    let nom = nom.to_string_lossy().to_lowercase();
    let tige = chemin
        .file_stem()
        .map(|s| s.to_string_lossy().to_lowercase())
        .unwrap_or_default();
    let Ok(it) = fs::read_dir(dossier) else {
        return false;
    };
    for e in it.flatten() {
        let n = e.file_name().to_string_lossy().to_lowercase();
        if !n.ends_with(".tmp") || n == nom {
            continue;
        }
        if (n.starts_with(&nom) || n.starts_with(&format!("{tige}.")))
            && let Ok(m) = e.metadata()
            && age(&m, maintenant) < delai
        {
            return true;
        }
    }
    false
}

/// Lecture discrète de `chemin`.
pub fn lire_discret(chemin: &Path, d: Discretion) -> Lecture {
    let maintenant = SystemTime::now();
    let meta = match fs::metadata(chemin) {
        Ok(m) => m,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Lecture::Absent,
        Err(e) => return Lecture::Erreur(e.kind().to_string()),
    };
    if age(&meta, maintenant) < d.calme {
        return Lecture::Instable;
    }
    if tmp_recent(chemin, d.delai_tmp, maintenant) {
        return Lecture::Instable;
    }
    match fs::read(chemin) {
        Ok(v) => Lecture::Contenu(v),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Lecture::Absent,
        Err(e) => Lecture::Erreur(e.kind().to_string()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn attentes_progressives() {
        let a = attentes();
        assert_eq!(a.len(), 14);
        assert_eq!(a[0], Duration::from_millis(10));
        assert_eq!(a[1], Duration::from_millis(15));
        assert!(a.iter().all(|d| *d <= Duration::from_millis(500)));
        assert_eq!(*a.last().unwrap(), Duration::from_millis(500));
    }

    #[test]
    fn ecriture_atomique_remplace_et_ne_laisse_pas_de_tmp() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("sous").join("f.json");
        ecrire_atomique(&c, b"{\"a\":1}").unwrap();
        ecrire_atomique(&c, b"{\"a\":2}").unwrap();
        assert_eq!(fs::read(&c).unwrap(), b"{\"a\":2}");
        let restes: Vec<_> = fs::read_dir(c.parent().unwrap())
            .unwrap()
            .flatten()
            .filter(|e| e.file_name().to_string_lossy().ends_with(".tmp"))
            .collect();
        assert!(restes.is_empty());
        let n = nom_temporaire(&c);
        let s = n.file_name().unwrap().to_string_lossy().into_owned();
        assert!(s.starts_with("f.json.") && s.ends_with(".tmp"), "{s}");
    }

    #[test]
    fn lecture_discrete() {
        let t = tempfile::tempdir().unwrap();
        let c = t.path().join("etat-1.json");
        assert_eq!(lire_discret(&c, Discretion::COMPAGNON), Lecture::Absent);
        fs::write(&c, b"{}").unwrap();
        // fichier tout juste écrit : instable avec 250 ms de calme exigé
        assert_eq!(lire_discret(&c, Discretion::CLAUDE), Lecture::Instable);
        assert_eq!(
            lire_discret(&c, Discretion::COMPAGNON),
            Lecture::Contenu(b"{}".to_vec())
        );
        // .tmp voisin récent : instable
        fs::write(t.path().join("etat-1.json.ab12.tmp"), b"{").unwrap();
        assert_eq!(lire_discret(&c, Discretion::COMPAGNON), Lecture::Instable);
        // .tmp d'un autre fichier : sans effet
        fs::remove_file(t.path().join("etat-1.json.ab12.tmp")).unwrap();
        fs::write(t.path().join("etat-12.json.cd34.tmp"), b"{").unwrap();
        assert_eq!(
            lire_discret(&c, Discretion::COMPAGNON),
            Lecture::Contenu(b"{}".to_vec())
        );
        std::thread::sleep(Duration::from_millis(300));
        // forme « <tige>.<aléa>.tmp » reconnue aussi
        fs::write(t.path().join("etat-1.x9.tmp"), b"{").unwrap();
        assert_eq!(lire_discret(&c, Discretion::CLAUDE), Lecture::Instable);
    }
}
