//! Normalisation des chemins Windows et UNC (projets WSL ouverts en `\\wsl.localhost\<distribution>\…`).
//!
//! Deux formes :
//! - [`normaliser`] : forme affichée et passée à VS Code (séparateurs `\`, lettre de lecteur en majuscule,
//!   `\\wsl$\` réécrit en `\\wsl.localhost\`, texte en NFC, sans `\` final sauf à la racine) ;
//! - [`cle`] : clé de comparaison d'un projet. Insensible à la casse pour un chemin Windows ou un
//!   partage réseau ; pour un chemin WSL, seuls l'hôte et la distribution sont insensibles à la casse,
//!   la partie Linux garde sa casse (deux dossiers `Projet` et `projet` sont distincts sous Linux).

use unicode_normalization::UnicodeNormalization;

/// Hôte d'un chemin : Windows local, distribution WSL (en UNC) ou autre partage réseau.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Hote {
    Windows,
    Wsl { distribution: String },
    Reseau { serveur: String },
}

impl Hote {
    /// Libellé court en français, pour distinguer deux projets homonymes.
    pub fn libelle(&self) -> String {
        match self {
            Hote::Windows => "Windows".to_string(),
            Hote::Wsl { distribution } => format!("WSL {distribution}"),
            Hote::Reseau { serveur } => format!("réseau {serveur}"),
        }
    }
}

/// Forme affichée et utilisée pour ouvrir le dossier.
pub fn normaliser(brut: &str) -> String {
    let mut s: String = brut.trim().trim_matches('"').nfc().collect();
    s = s.replace('/', "\\");
    // Préfixes de chemins étendus.
    if let Some(r) = strip_prefix_ci(&s, "\\\\?\\UNC\\") {
        s = format!("\\\\{r}");
    } else if let Some(r) = strip_prefix_ci(&s, "\\\\?\\") {
        s = r.to_string();
    }
    let unc = s.starts_with("\\\\");
    // Séparateurs répétés (le préfixe UNC `\\` est gardé).
    let corps: String = {
        let base = if unc { &s[2..] } else { &s[..] };
        let mut out = String::with_capacity(base.len());
        let mut prec = false;
        for c in base.chars() {
            if c == '\\' {
                if !prec {
                    out.push(c);
                }
                prec = true;
            } else {
                out.push(c);
                prec = false;
            }
        }
        out
    };
    if unc {
        let mut parts: Vec<String> = corps.split('\\').map(str::to_string).collect();
        if let Some(h) = parts.first_mut() {
            let hl = h.to_lowercase();
            if hl == "wsl$" || hl == "wsl.localhost" {
                *h = "wsl.localhost".to_string();
            }
        }
        while parts.len() > 2 && parts.last().is_some_and(|p| p.is_empty()) {
            parts.pop();
        }
        format!("\\\\{}", parts.join("\\"))
    } else {
        let mut c = corps;
        // Lettre de lecteur en majuscule : `c:\x` -> `C:\x` ; `C:` seul -> `C:\`.
        let b = c.as_bytes();
        if b.len() >= 2 && b[1] == b':' && b[0].is_ascii_alphabetic() {
            let lettre = (b[0] as char).to_ascii_uppercase();
            c = format!("{lettre}{}", &c[1..]);
            if c.len() == 2 {
                c.push('\\');
            }
        }
        while c.len() > 3 && c.ends_with('\\') {
            c.pop();
        }
        c
    }
}

/// Clé de comparaison : jamais le slug du dossier de transcription.
pub fn cle(brut: &str) -> String {
    let n = normaliser(brut);
    match hote(&n) {
        Hote::Wsl { .. } => {
            // \\wsl.localhost\<distribution>\<partie Linux, casse gardée>
            let reste = &n[2..];
            let mut it = reste.splitn(3, '\\');
            let h = it.next().unwrap_or("").to_lowercase();
            let d = it.next().unwrap_or("").to_lowercase();
            match it.next() {
                Some(linux) if !linux.is_empty() => format!("\\\\{h}\\{d}\\{linux}"),
                _ => format!("\\\\{h}\\{d}"),
            }
        }
        _ => n.to_lowercase(),
    }
}

/// Hôte d'un chemin déjà normalisé ou brut.
pub fn hote(chemin: &str) -> Hote {
    let n = if chemin.starts_with("\\\\wsl.localhost\\") {
        chemin.to_string()
    } else {
        normaliser(chemin)
    };
    if let Some(reste) = n.strip_prefix("\\\\") {
        let mut it = reste.split('\\');
        let serveur = it.next().unwrap_or("").to_string();
        if serveur.eq_ignore_ascii_case("wsl.localhost") {
            return Hote::Wsl {
                distribution: it.next().unwrap_or("").to_string(),
            };
        }
        return Hote::Reseau { serveur };
    }
    Hote::Windows
}

/// Racine d'une distribution WSL (`\\wsl.localhost\Debian`), pour distinguer « hôte WSL indisponible »
/// de « dossier introuvable ».
pub fn racine_wsl(chemin: &str) -> Option<String> {
    match hote(chemin) {
        Hote::Wsl { distribution } if !distribution.is_empty() => {
            Some(format!("\\\\wsl.localhost\\{distribution}"))
        }
        _ => None,
    }
}

/// Le chemin est-il sous un dossier temporaire (`…\AppData\Local\Temp\…`) ? Ces sessions (agents, essais)
/// sont masquées par défaut.
pub fn est_temporaire(chemin: &str) -> bool {
    let c = cle(chemin);
    c.contains("\\appdata\\local\\temp\\") || c.ends_with("\\appdata\\local\\temp")
}

/// Dernier composant (nom affiché du projet).
pub fn nom_court(chemin: &str) -> String {
    let n = normaliser(chemin);
    n.trim_end_matches('\\')
        .rsplit('\\')
        .next()
        .filter(|s| !s.is_empty())
        .unwrap_or(&n)
        .to_string()
}

/// `a` est-il égal à `b` ou un sous-dossier de `b` ? (comparaison sur les clés)
pub fn est_sous(a: &str, b: &str) -> bool {
    let (ka, kb) = (cle(a), cle(b));
    ka == kb || ka.starts_with(&format!("{}\\", kb.trim_end_matches('\\')))
}

fn strip_prefix_ci<'a>(s: &'a str, p: &str) -> Option<&'a str> {
    if s.len() >= p.len() && s.is_char_boundary(p.len()) && s[..p.len()].eq_ignore_ascii_case(p) {
        Some(&s[p.len()..])
    } else {
        None
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn casse_du_lecteur_et_separateurs() {
        assert_eq!(
            normaliser("c:/Users/alice/Projet/"),
            "C:\\Users\\alice\\Projet"
        );
        assert_eq!(normaliser("C:\\\\Users\\\\x\\"), "C:\\Users\\x");
        assert_eq!(normaliser("d:"), "D:\\");
        assert_eq!(normaliser("D:\\"), "D:\\");
        assert_eq!(cle("c:\\Users\\X"), cle("C:\\users\\x\\"));
        assert_eq!(cle("d:\\Projets"), "d:\\projets");
    }

    #[test]
    fn prefixes_etendus() {
        assert_eq!(normaliser("\\\\?\\C:\\x\\y"), "C:\\x\\y");
        assert_eq!(
            normaliser("\\\\?\\UNC\\wsl.localhost\\Debian\\home"),
            "\\\\wsl.localhost\\Debian\\home"
        );
    }

    #[test]
    fn accents_nfc_et_casse() {
        // « é » composé (NFC) et décomposé (e + accent combinant) donnent la même clé.
        let compose = "D:\\Téléchargements";
        let decompose = "D:\\Te\u{301}le\u{301}chargements";
        assert_ne!(compose, decompose);
        assert_eq!(normaliser(decompose), compose);
        assert_eq!(cle(compose), cle(decompose));
        // Majuscule accentuée : clé insensible à la casse.
        assert_eq!(cle("C:\\ÉTÉ"), cle("c:\\été"));
    }

    #[test]
    fn unc_wsl() {
        let a = "\\\\wsl$\\Debian\\home\\dev\\Projet\\";
        assert_eq!(
            normaliser(a),
            "\\\\wsl.localhost\\Debian\\home\\dev\\Projet"
        );
        assert_eq!(
            hote(a),
            Hote::Wsl {
                distribution: "Debian".into()
            }
        );
        assert_eq!(racine_wsl(a).as_deref(), Some("\\\\wsl.localhost\\Debian"));
        // hôte et distribution insensibles à la casse, partie Linux sensible
        assert_eq!(
            cle("\\\\WSL.LOCALHOST\\debian\\home\\dev\\Projet"),
            cle("//wsl.localhost/Debian/home/dev/Projet")
        );
        assert_ne!(
            cle("\\\\wsl.localhost\\Debian\\home\\dev\\Projet"),
            cle("\\\\wsl.localhost\\Debian\\home\\dev\\projet")
        );
        assert_eq!(hote("C:\\x"), Hote::Windows);
        assert_eq!(
            hote("\\\\nas\\partage\\x"),
            Hote::Reseau {
                serveur: "nas".into()
            }
        );
        assert_eq!(
            Hote::Wsl {
                distribution: "Debian".into()
            }
            .libelle(),
            "WSL Debian"
        );
    }

    #[test]
    fn temporaire_nom_sous_dossier() {
        assert!(est_temporaire(
            "C:\\Users\\alice\\AppData\\Local\\Temp\\claude\\x"
        ));
        assert!(!est_temporaire("D:\\Projets\\x"));
        assert_eq!(nom_court("D:\\Projets\\Mon projet\\"), "Mon projet");
        assert_eq!(nom_court("\\\\wsl.localhost\\Debian\\home\\dev\\p"), "p");
        assert!(est_sous("D:\\A\\b\\c", "d:\\a\\B"));
        assert!(est_sous("D:\\A", "d:\\a\\"));
        assert!(!est_sous("D:\\Ab", "D:\\A"));
    }
}
