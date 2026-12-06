//! Journal des actions (`donnees\journal-actions.jsonl`) : ouvrir, reprendre, fermer, refus motivés,
//! résultat vérifié, durées. Jamais de titre, de message ni de contenu de conversation :
//! la structure [`Entree`] n'a pas de champ pour cela.

use chrono::Utc;
use serde::Serialize;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

pub const NOM_JOURNAL: &str = "journal-actions.jsonl";
/// Au-delà, le journal est renommé en `journal-actions.1.jsonl` (une génération gardée).
pub const TAILLE_MAX: u64 = 5 * 1024 * 1024;

#[derive(Debug, Clone, Serialize, Default, PartialEq)]
pub struct Entree {
    pub horodatage: String,
    pub action: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub session_id: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dossier: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub pid_hote: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_id: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub branche: Option<String>,
    pub resultat: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub duree_ms: Option<u64>,
    /// Causes ou erreurs produites par Session Dock ou le compagnon (phrases courtes, sans contenu).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub details: Vec<String>,
}

impl Entree {
    pub fn nouvelle(action: &str, resultat: &str) -> Entree {
        Entree {
            horodatage: crate::compagnon::horodatage(Utc::now()),
            action: action.into(),
            resultat: resultat.into(),
            ..Default::default()
        }
    }
}

#[derive(Debug, Clone)]
pub struct Journal {
    pub chemin: PathBuf,
}

impl Journal {
    pub fn nouveau(dossier_donnees: &Path) -> Journal {
        Journal {
            chemin: dossier_donnees.join(NOM_JOURNAL),
        }
    }

    pub fn ecrire(&self, e: &Entree) -> io::Result<()> {
        if let Some(d) = self.chemin.parent() {
            fs::create_dir_all(d)?;
        }
        if fs::metadata(&self.chemin)
            .map(|m| m.len() > TAILLE_MAX)
            .unwrap_or(false)
        {
            let _ = fs::rename(
                &self.chemin,
                self.chemin.with_file_name("journal-actions.1.jsonl"),
            );
        }
        let mut ligne = serde_json::to_vec(e).map_err(io::Error::other)?;
        ligne.push(b'\n');
        let mut f = fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(&self.chemin)?;
        f.write_all(&ligne)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn une_ligne_json_par_action_sans_contenu() {
        let t = tempfile::tempdir().unwrap();
        let j = Journal::nouveau(t.path());
        let mut e = Entree::nouvelle("reprendre", "verifiee");
        e.session_id = Some("1104bd32-9575-4723-a257-ace5e130eca1".into());
        e.window_id = Some(2);
        e.branche = Some("fenetre-ouverte-lien-windowid".into());
        e.duree_ms = Some(4200);
        j.ecrire(&e).unwrap();
        j.ecrire(&Entree::nouvelle("fermer", "refus")).unwrap();
        let texte = fs::read_to_string(&j.chemin).unwrap();
        let lignes: Vec<_> = texte.lines().collect();
        assert_eq!(lignes.len(), 2);
        let v: serde_json::Value = serde_json::from_str(lignes[0]).unwrap();
        assert_eq!(v["action"], "reprendre");
        assert_eq!(v["window_id"], 2);
        let cles: Vec<_> = v.as_object().unwrap().keys().cloned().collect();
        for interdit in [
            "titre",
            "premier_message",
            "dernier_message",
            "message",
            "prompt",
        ] {
            assert!(!cles.iter().any(|k| k == interdit), "{interdit} journalisé");
        }
    }
}
