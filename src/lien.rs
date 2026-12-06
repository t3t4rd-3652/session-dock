//! Liens `vscode://anthropic.claude-code/open?session=<uuid>[&windowId=<n>]`.
//!
//! Session Dock ne construit que ce lien : jamais `prompt=`, jamais `install-plugin`, jamais d'autre
//! paramètre. L'identifiant de session est validé comme UUID (forme 8-4-4-4-12, hexadécimal) ; le seul
//! paramètre ajouté est `windowId`, entier positif (routeur de VS Code 1.143).

use std::fmt;

pub const PREFIXE: &str = "vscode://anthropic.claude-code/open?session=";

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ErreurLien {
    IdentifiantInvalide,
    FenetreInvalide,
    LienRefuse,
}

impl fmt::Display for ErreurLien {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            ErreurLien::IdentifiantInvalide => {
                write!(f, "identifiant de session invalide (UUID attendu)")
            }
            ErreurLien::FenetreInvalide => write!(f, "numéro de fenêtre invalide"),
            ErreurLien::LienRefuse => write!(
                f,
                "lien refusé : seul open?session=<uuid>[&windowId=<n>] est admis"
            ),
        }
    }
}

/// UUID sous la forme canonique 8-4-4-4-12 (hexadécimal, casse indifférente).
pub fn est_uuid(s: &str) -> bool {
    let b = s.as_bytes();
    if b.len() != 36 {
        return false;
    }
    b.iter().enumerate().all(|(i, c)| match i {
        8 | 13 | 18 | 23 => *c == b'-',
        _ => c.is_ascii_hexdigit(),
    })
}

/// Lien de reprise validé. Ne se construit que par [`LienSession::nouveau`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LienSession {
    session: String,
    window_id: Option<u32>,
}

impl LienSession {
    pub fn nouveau(session_id: &str, window_id: Option<u32>) -> Result<Self, ErreurLien> {
        if !est_uuid(session_id) {
            return Err(ErreurLien::IdentifiantInvalide);
        }
        if window_id == Some(0) {
            return Err(ErreurLien::FenetreInvalide);
        }
        Ok(LienSession {
            session: session_id.to_ascii_lowercase(),
            window_id,
        })
    }

    pub fn session(&self) -> &str {
        &self.session
    }

    pub fn window_id(&self) -> Option<u32> {
        self.window_id
    }

    pub fn url(&self) -> String {
        match self.window_id {
            Some(n) => format!("{PREFIXE}{}&windowId={n}", self.session),
            None => format!("{PREFIXE}{}", self.session),
        }
    }
}

/// Contrôle d'un lien quelconque avant envoi : il doit avoir exactement la forme admise.
pub fn valider_url(url: &str) -> Result<LienSession, ErreurLien> {
    let reste = url.strip_prefix(PREFIXE).ok_or(ErreurLien::LienRefuse)?;
    let (id, fenetre) = match reste.split_once('&') {
        None => (reste, None),
        Some((id, p)) => {
            let n = p.strip_prefix("windowId=").ok_or(ErreurLien::LienRefuse)?;
            if n.is_empty() || !n.bytes().all(|c| c.is_ascii_digit()) || n.len() > 9 {
                return Err(ErreurLien::LienRefuse);
            }
            (
                id,
                Some(n.parse::<u32>().map_err(|_| ErreurLien::LienRefuse)?),
            )
        }
    };
    let l = LienSession::nouveau(id, fenetre).map_err(|_| ErreurLien::LienRefuse)?;
    // Relecture : la forme reconstruite doit être celle reçue (pas de majuscules cachées, rien en plus).
    if l.url() != url {
        return Err(ErreurLien::LienRefuse);
    }
    Ok(l)
}

#[cfg(test)]
mod tests {
    use super::*;

    const ID: &str = "1104bd32-9575-4723-a257-ace5e130eca1";

    #[test]
    fn construction() {
        let l = LienSession::nouveau(ID, None).unwrap();
        assert_eq!(l.url(), format!("{PREFIXE}{ID}"));
        let l = LienSession::nouveau(&ID.to_uppercase(), Some(2)).unwrap();
        assert_eq!(l.url(), format!("{PREFIXE}{ID}&windowId=2"));
        assert_eq!(l.session(), ID);
        assert_eq!(l.window_id(), Some(2));
    }

    #[test]
    fn uuid_valide_seulement() {
        for mauvais in [
            "",
            "1104bd32957547231257ace5e130eca1",
            "{1104bd32-9575-4723-a257-ace5e130eca1}",
            "urn:uuid:1104bd32-9575-4723-a257-ace5e130eca1",
            "1104bd32-9575-4723-a257-ace5e130eca1&prompt=x",
            "1104bd32-9575-4723-a257-ace5e130ecaz",
            "../../etc",
            "1104bd32-9575-4723-a257-ace5e130eca1 ",
        ] {
            assert_eq!(
                LienSession::nouveau(mauvais, None),
                Err(ErreurLien::IdentifiantInvalide),
                "{mauvais:?}"
            );
        }
        assert_eq!(
            LienSession::nouveau(ID, Some(0)),
            Err(ErreurLien::FenetreInvalide)
        );
    }

    #[test]
    fn validation_d_url() {
        assert!(valider_url(&format!("{PREFIXE}{ID}")).is_ok());
        assert_eq!(
            valider_url(&format!("{PREFIXE}{ID}&windowId=12"))
                .unwrap()
                .window_id(),
            Some(12)
        );
        for mauvais in [
            format!("vscode://anthropic.claude-code/open?prompt=rm&session={ID}"),
            format!("{PREFIXE}{ID}&prompt=bonjour"),
            format!("{PREFIXE}{ID}&windowId=2&prompt=x"),
            format!("{PREFIXE}{ID}&windowId=-1"),
            format!("{PREFIXE}{ID}&windowId="),
            format!("{PREFIXE}{ID}&windowId=0"),
            format!("{PREFIXE}{}", ID.to_uppercase()),
            "vscode://anthropic.claude-code/install-plugin?name=x".to_string(),
            format!("vscode://autre.extension/open?session={ID}"),
            format!("{PREFIXE}{ID}#x"),
        ] {
            assert_eq!(
                valider_url(&mauvais),
                Err(ErreurLien::LienRefuse),
                "{mauvais}"
            );
        }
    }
}
