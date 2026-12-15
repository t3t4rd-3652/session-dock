//! Fenêtres VS Code de l'instantané du bureau.
//!
//! À la capture, [`completer`] remplit le dossier ouvert et les sessions Claude Code de chaque fenêtre
//! VS Code d'après ce que Session Dock voit ([`depuis_vue`]). À la restauration, [`restaurer`] rouvre
//! chaque dossier par le flux existant (`code <dossier>`), replace sa fenêtre par
//! [`bureau::Systeme::placer`], puis reprend ses sessions par « Reprendre » (qui évite déjà les
//! doublons). Jamais de relance par la ligne de commande sauvegardée.
//!
//! Sessions orphelines : sessions vivantes qu'aucune fenêtre sauvegardée ne porte (fenêtre VS Code
//! sans dossier publié, titre ambigu, fenêtre d'un autre bureau virtuel…). [`completer`] les range dans
//! `EtatBureau::sessions_orphelines` ; [`restaurer`] les reprend après les fenêtres, sans placement.
//! Toute la restauration est bornée par un plafond de durée ([`PLAFOND_TOTAL`] dans le flux réel).
//!
//! Appariement par titre : toutes les fenêtres VS Code appartiennent au même processus `Code.exe`, le
//! PID ne les départage pas ; le titre « [● ][<fichier> - ]<dossier> - Visual Studio Code » désigne le
//! dossier (`reprise::titre_designe_dossier`). Ambiguïté → rien (pas de devinette).
//!
//! Vie privée : les issues ne contiennent ni titre, ni chemin, ni identifiant de session complet
//! (8 premiers caractères au plus).

use crate::bureau::{
    self, EtatBureau, FenetreSauvee, FenetreVue, Genre, Issue, ResultatFenetre, SessionSauvee,
};
use crate::chemins;
use crate::config::Sources;
use crate::decouverte::Vue;
use crate::lien::est_uuid;
use crate::moteur;
use crate::reprise::{self, DelaisReprise};
use std::collections::{HashMap, HashSet};
use std::time::Duration;

/// Pas du sondage des fenêtres pendant l'attente d'une fenêtre rouverte.
pub const PAS_SONDAGE: Duration = Duration::from_millis(500);

/// Attente maximale de la fenêtre d'un dossier rouvert dans le flux réel (premier lancement de VS Code
/// après un démarrage de Windows compris).
pub const DELAI_FENETRE: Duration = Duration::from_secs(60);

/// Plafond de durée de toute la restauration VS Code dans le flux réel (ouvertures et reprises,
/// orphelines comprises). Une reprise réelle peut durer ~55 s quand elle échoue (délais de
/// `DelaisReprise`) : 10 min couvrent une dizaine de reprises lentes. Au-delà, plus rien n'est ouvert
/// ni repris ; chaque fenêtre ou session sautée a son issue.
pub const PLAFOND_TOTAL: Duration = Duration::from_secs(600);

/// Exe cité dans le résultat d'une session orpheline (aucune fenêtre ne la porte).
pub const EXE_ORPHELINE: &str = "Code.exe";

/// Longueur maximale d'un détail d'issue (caractères).
const DETAIL_MAX: usize = 200;
const DELAI_TOTAL_DEPASSE: &str = "délai total dépassé";

/// Fenêtre VS Code vue par Session Dock : dossiers ouverts et sessions Claude Code vivantes.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct FenetreVsCodeVue {
    /// Dossiers ouverts (normalisés, sans doublon), dans l'ordre publié par le compagnon ou déduit des
    /// `cwd` des sessions.
    pub dossiers: Vec<String>,
    /// Sessions vivantes de la fenêtre (identifiant connu), avec leur dossier de reprise.
    pub sessions: Vec<SessionSauvee>,
}

/// Fenêtres VS Code de la vue de Session Dock (une par hôte d'extensions).
///
/// Sessions : les processus Claude vivants de la fenêtre dont l'identifiant est connu. Dossier de
/// reprise : même règle que « Reprendre » (interface, ligne de commande) : `cwd` de la session au
/// catalogue, sinon dossier de son projet ; session absente du catalogue : dossier de la fenêtre s'il
/// est unique, sinon ignorée (pas de devinette).
pub fn depuis_vue(v: &Vue) -> Vec<FenetreVsCodeVue> {
    let mut dossier_de: HashMap<String, String> = HashMap::new();
    for p in &v.projets {
        for s in &p.sessions {
            let d = s.s.cwd.clone().unwrap_or_else(|| p.p.dossier.clone());
            dossier_de
                .entry(s.s.session_id.to_ascii_lowercase())
                .or_insert(d);
        }
    }
    v.fenetres
        .iter()
        .map(|f| {
            let mut dossiers: Vec<String> = Vec::new();
            for d in &f.dossiers {
                let n = chemins::normaliser(d);
                if !n.is_empty() && !dossiers.iter().any(|x| chemins::cle(x) == chemins::cle(&n)) {
                    dossiers.push(n);
                }
            }
            let mut sessions: Vec<SessionSauvee> = Vec::new();
            for s in &f.sessions {
                let Some(id) = s.session_id.as_deref() else {
                    continue;
                };
                let id = id.to_ascii_lowercase();
                if sessions.iter().any(|x| x.id == id) {
                    continue;
                }
                let dossier = match (dossier_de.get(&id), dossiers.as_slice()) {
                    (Some(d), _) => chemins::normaliser(d),
                    (None, [seul]) => seul.clone(),
                    (None, _) => continue,
                };
                sessions.push(SessionSauvee { id, dossier });
            }
            FenetreVsCodeVue { dossiers, sessions }
        })
        .collect()
}

/// Complète chaque fenêtre `Genre::VsCode` de l'instantané : la vue dont un dossier est désigné par le
/// titre de la fenêtre donne `dossier` (celui qui correspond) et `sessions`.
///
/// Aucun candidat, deux candidats (dossiers homonymes dans deux fenêtres), ou une même vue revendiquée
/// par deux fenêtres sauvegardées (titres identiques) → `dossier: None` et aucune session.
///
/// `etat.sessions_orphelines` est refait : sessions des vues qu'aucune fenêtre n'a revendiquées
/// (exactement une fois), sauf celles qu'une fenêtre complétée porte déjà ; sans doublon, dans l'ordre
/// des vues. Une session sans dossier fiable est déjà écartée par [`depuis_vue`] (pas de devinette).
pub fn completer(etat: &mut EtatBureau, vues: &[FenetreVsCodeVue]) {
    let choix: Vec<Option<(usize, String)>> = etat
        .fenetres
        .iter()
        .map(|f| {
            if !matches!(f.genre, Genre::VsCode { .. }) {
                return None;
            }
            let candidats: Vec<(usize, &String)> = vues
                .iter()
                .enumerate()
                .filter_map(|(i, v)| {
                    v.dossiers
                        .iter()
                        .find(|d| reprise::titre_designe_dossier(&f.titre, d))
                        .map(|d| (i, d))
                })
                .collect();
            match candidats.as_slice() {
                [(i, d)] => Some((*i, (*d).clone())),
                _ => None,
            }
        })
        .collect();
    let mut revendications: HashMap<usize, usize> = HashMap::new();
    for (i, _) in choix.iter().flatten() {
        *revendications.entry(*i).or_default() += 1;
    }
    for (f, c) in etat.fenetres.iter_mut().zip(choix) {
        let Genre::VsCode { dossier, sessions } = &mut f.genre else {
            continue;
        };
        match c {
            Some((i, d)) if revendications.get(&i) == Some(&1) => {
                *dossier = Some(d);
                *sessions = vues[i].sessions.clone();
            }
            _ => {
                *dossier = None;
                sessions.clear();
            }
        }
    }
    let mut portees: HashSet<String> = etat
        .fenetres
        .iter()
        .filter_map(|f| match &f.genre {
            Genre::VsCode { sessions, .. } => Some(sessions.iter().map(|s| s.id.clone())),
            _ => None,
        })
        .flatten()
        .collect();
    etat.sessions_orphelines = vues
        .iter()
        .enumerate()
        .filter(|(i, _)| revendications.get(i) != Some(&1))
        .flat_map(|(_, v)| v.sessions.iter())
        // `insert` vrai = ni portée par une fenêtre, ni déjà rangée.
        .filter(|s| portees.insert(s.id.clone()))
        .cloned()
        .collect();
}

/// Ce dont la restauration des fenêtres VS Code a besoin de Session Dock (réel : [`OuvreurReel`] ;
/// simulé dans les tests).
pub trait OuvreurVsCode {
    /// Ouvre `dossier` dans VS Code (`code <dossier>` : VS Code focalise la fenêtre s'il l'a déjà).
    fn ouvrir(&mut self, dossier: &str) -> Result<(), String>;
    /// Reprend la session `session_id` dans `dossier` (flux « Reprendre », sans doublon).
    fn reprendre(&mut self, session_id: &str, dossier: &str) -> Result<(), String>;
}

/// Ouvreur réel : `moteur::ouvrir` et `moteur::reprendre` (délais par défaut de la reprise).
pub struct OuvreurReel {
    pub sources: Sources,
}

impl OuvreurVsCode for OuvreurReel {
    fn ouvrir(&mut self, dossier: &str) -> Result<(), String> {
        // Le message de succès cite le dossier : jeté.
        moteur::ouvrir(&self.sources, dossier).map(|_| ())
    }

    fn reprendre(&mut self, session_id: &str, dossier: &str) -> Result<(), String> {
        let r = moteur::reprendre(&self.sources, session_id, dossier, DelaisReprise::default());
        issue_reprise(&r)
    }
}

/// Issue d'une reprise : vérifiée ou déjà ouverte → `Ok`. Toute autre → `Err(message)`, y compris
/// « autre fenêtre » (la session tourne, mais pas dans la fenêtre ou le dossier visés : la fenêtre
/// restaurée n'a pas retrouvé sa session).
fn issue_reprise(r: &reprise::Rapport) -> Result<(), String> {
    match r.issue {
        reprise::Issue::Verifiee | reprise::Issue::DejaOuverte => Ok(()),
        _ => Err(r.message()),
    }
}

/// Rouvre, replace et reprend les fenêtres `Genre::VsCode` de l'instantané, du dernier dans l'ordre Z
/// au premier (la fenêtre du dessus est traitée en dernier). Les autres genres sont ignorés ici (sans
/// résultat : `restauration` les rapporte).
///
/// Pour chaque fenêtre au dossier connu :
/// - une fenêtre VS Code dont le titre désigne déjà ce dossier (VS Code rouvre ses fenêtres lui-même)
///   est reprise telle quelle, sans `ouvrir` ; sinon `ouvrir`, puis attente bornée par
///   `delai_fenetre` (sondage de `sys.fenetres()`) ;
/// - `placer`, puis `reprendre` chaque session.
///
/// Une fenêtre déjà attribuée n'est jamais reprise pour une autre (dossiers homonymes). Fenêtre jamais
/// apparue : `NonRestauree`, sessions non reprises (elles restent dans le catalogue de Session Dock).
/// Placement ou reprise en échec : `RouverteNonPlacee` (détail court).
///
/// Puis chaque session de `etat.sessions_orphelines` est reprise, sans placement : un résultat chacune
/// (exe [`EXE_ORPHELINE`]), `Restauree` si la reprise réussit, `NonRestauree` sinon.
///
/// `plafond` borne la durée de tout l'appel (mesurée par `sys.ecoule()`) : une fois atteint, plus
/// aucune ouverture ni reprise (une fenêtre déjà ouverte est encore replacée) ; l'attente d'une fenêtre
/// ne le dépasse pas. Fenêtre non ouverte : `NonRestauree("délai total dépassé…")` ; sessions sautées
/// d'une fenêtre rouverte : `RouverteNonPlacee` ; orpheline sautée : `NonRestauree`.
pub fn restaurer<S: bureau::Systeme, O: OuvreurVsCode>(
    sys: &mut S,
    ouvreur: &mut O,
    etat: &EtatBureau,
    delai_fenetre: Duration,
    plafond: Duration,
) -> Vec<ResultatFenetre> {
    let echeance = sys.ecoule().saturating_add(plafond);
    let mut a_rouvrir: Vec<&FenetreSauvee> = etat
        .fenetres
        .iter()
        .filter(|f| matches!(f.genre, Genre::VsCode { .. }))
        .collect();
    a_rouvrir.sort_by_key(|f| std::cmp::Reverse(f.ordre_z));
    let mut prises: HashSet<isize> = HashSet::new();
    let mut resultats: Vec<ResultatFenetre> = a_rouvrir
        .into_iter()
        .map(|f| ResultatFenetre {
            exe: bureau::nom_exe(&f.exe),
            issue: restaurer_une(sys, ouvreur, f, delai_fenetre, echeance, &mut prises),
        })
        .collect();
    for s in &etat.sessions_orphelines {
        let issue = if sys.ecoule() >= echeance {
            Issue::NonRestauree(format!(
                "{DELAI_TOTAL_DEPASSE} : reprise {} non tentée",
                prefixe_id(&s.id)
            ))
        } else {
            match ouvreur.reprendre(&s.id, &s.dossier) {
                Ok(()) => Issue::Restauree,
                Err(e) => {
                    Issue::NonRestauree(detail(&format!("reprise {} : {e}", prefixe_id(&s.id))))
                }
            }
        };
        resultats.push(ResultatFenetre {
            exe: EXE_ORPHELINE.into(),
            issue,
        });
    }
    resultats
}

fn restaurer_une<S: bureau::Systeme, O: OuvreurVsCode>(
    sys: &mut S,
    ouvreur: &mut O,
    f: &FenetreSauvee,
    delai_fenetre: Duration,
    echeance: Duration,
    prises: &mut HashSet<isize>,
) -> Issue {
    let Genre::VsCode { dossier, sessions } = &f.genre else {
        return Issue::Ignoree("pas une fenêtre VS Code".into());
    };
    let Some(dossier) = dossier.as_deref() else {
        return Issue::NonRestauree("dossier VS Code inconnu".into());
    };
    let exe = bureau::nom_exe(&f.exe);
    let deja = chercher(&sys.fenetres(), &exe, dossier, prises);
    let hwnd = match deja {
        Some(h) => h,
        None => {
            let reste = echeance.saturating_sub(sys.ecoule());
            if reste.is_zero() {
                return Issue::NonRestauree(format!(
                    "{DELAI_TOTAL_DEPASSE} ; {} session(s) non reprise(s)",
                    sessions.len()
                ));
            }
            if let Err(e) = ouvreur.ouvrir(dossier) {
                return Issue::NonRestauree(detail(&format!(
                    "ouverture refusée : {e} ; {} session(s) non reprise(s)",
                    sessions.len()
                )));
            }
            let delai = delai_fenetre.min(reste);
            match attendre_fenetre(sys, &exe, dossier, prises, delai) {
                Some(h) => h,
                None => {
                    return Issue::NonRestauree(format!(
                        "fenêtre VS Code non apparue en {:.1} s ; {} session(s) non reprise(s)",
                        delai.as_secs_f64(),
                        sessions.len()
                    ));
                }
            }
        }
    };
    prises.insert(hwnd);
    let mut ecarts: Vec<String> = Vec::new();
    if let Err(e) = sys.placer(hwnd, &f.placement) {
        ecarts.push(format!("placement impossible : {e}"));
    }
    let mut sautees = 0usize;
    for s in sessions {
        if sys.ecoule() >= echeance {
            sautees += 1;
            continue;
        }
        if let Err(e) = ouvreur.reprendre(&s.id, &s.dossier) {
            ecarts.push(format!("reprise {} : {e}", prefixe_id(&s.id)));
        }
    }
    if sautees > 0 {
        ecarts.push(format!(
            "{DELAI_TOTAL_DEPASSE} : {sautees} session(s) non reprise(s)"
        ));
    }
    if ecarts.is_empty() {
        Issue::Restauree
    } else {
        Issue::RouverteNonPlacee(detail(&ecarts.join(" ; ")))
    }
}

/// Fenêtre VS Code non attribuée dont le titre désigne `dossier` (exe illisible : le titre suffit).
fn chercher(
    vues: &[FenetreVue],
    exe: &str,
    dossier: &str,
    prises: &HashSet<isize>,
) -> Option<isize> {
    vues.iter()
        .find(|v| {
            !prises.contains(&v.hwnd)
                && v.exe
                    .as_deref()
                    .is_none_or(|e| bureau::nom_exe(e).eq_ignore_ascii_case(exe))
                && reprise::titre_designe_dossier(&v.titre, dossier)
        })
        .map(|v| v.hwnd)
}

/// Sonde les fenêtres jusqu'à celle du dossier, au plus `delai` (mesuré depuis l'appel).
fn attendre_fenetre<S: bureau::Systeme>(
    sys: &mut S,
    exe: &str,
    dossier: &str,
    prises: &HashSet<isize>,
    delai: Duration,
) -> Option<isize> {
    let t0 = sys.ecoule();
    loop {
        if let Some(h) = chercher(&sys.fenetres(), exe, dossier, prises) {
            return Some(h);
        }
        let ecoule = sys.ecoule().saturating_sub(t0);
        if ecoule >= delai {
            return None;
        }
        sys.attendre(PAS_SONDAGE.min(delai - ecoule));
    }
}

/// 8 premiers caractères d'un identifiant de session (jamais de découpe d'octets : donnée externe).
fn prefixe_id(id: &str) -> String {
    id.chars().take(8).collect()
}

/// Détail d'issue : tout UUID réduit à ses 8 premiers caractères, longueur bornée.
fn detail(s: &str) -> String {
    let m = masquer_uuids(s);
    if m.chars().count() <= DETAIL_MAX {
        return m;
    }
    let mut t: String = m.chars().take(DETAIL_MAX - 1).collect();
    t.push('…');
    t
}

/// Remplace chaque UUID canonique (8-4-4-4-12) par ses 8 premiers caractères suivis de « … ».
fn masquer_uuids(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    let mut i = 0;
    while i < s.len() {
        if let Some(c) = s.get(i..i + 36)
            && est_uuid(c)
        {
            // UUID validé : ASCII seul, 8 octets = 8 caractères.
            out.push_str(&c[..8]);
            out.push('…');
            i += 36;
            continue;
        }
        let Some(ch) = s[i..].chars().next() else {
            break;
        };
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bureau::{Placement, Rect};
    use std::cell::RefCell;
    use std::io;
    use std::rc::Rc;

    const S1: &str = "0b966552-77f9-4cb4-83a6-c4990c0dce8e";
    const S2: &str = "1104bd32-9575-4723-a257-ace5e130eca1";
    const S3: &str = "2f6c3a10-1d2e-4f5a-9b8c-7d6e5f4a3b2c";
    const CODE: &str = r"C:\Users\u\AppData\Local\Programs\Microsoft VS Code\Code.exe";
    const ALPHA: &str = r"D:\Projets\alpha";
    const BETA: &str = r"D:\Projets\beta";

    fn placement(x: i32) -> Placement {
        Placement {
            show_cmd: 1,
            drapeaux: 0,
            min: (-1, -1),
            max: (-1, -1),
            normal: Rect {
                gauche: x,
                haut: 10,
                droite: x + 800,
                bas: 610,
            },
        }
    }

    fn ss(id: &str, dossier: &str) -> SessionSauvee {
        SessionSauvee {
            id: id.into(),
            dossier: dossier.into(),
        }
    }

    fn sauvee(
        titre: &str,
        ordre_z: u32,
        dossier: Option<&str>,
        sessions: Vec<SessionSauvee>,
    ) -> FenetreSauvee {
        FenetreSauvee {
            hwnd: 0x100 + ordre_z as isize,
            pid: 4242,
            exe: CODE.into(),
            ligne_commande: Some(format!("\"{CODE}\"")),
            aumid: None,
            titre: titre.into(),
            classe: "Chrome_WidgetWin_1".into(),
            placement: placement(ordre_z as i32 * 100),
            ordre_z,
            genre: Genre::VsCode {
                dossier: dossier.map(str::to_string),
                sessions,
            },
        }
    }

    fn appli(ordre_z: u32) -> FenetreSauvee {
        FenetreSauvee {
            hwnd: 0x900,
            pid: 77,
            exe: r"C:\Windows\notepad.exe".into(),
            ligne_commande: None,
            aumid: None,
            titre: "alpha - Visual Studio Code".into(),
            classe: "Notepad".into(),
            placement: placement(5),
            ordre_z,
            genre: Genre::Appli,
        }
    }

    fn etat(fenetres: Vec<FenetreSauvee>) -> EtatBureau {
        let mut e = EtatBureau::vide("2026-12-14T18:00:00Z".into());
        e.fenetres = fenetres;
        e
    }

    fn vue_code(hwnd: isize, titre: &str) -> FenetreVue {
        FenetreVue {
            hwnd,
            pid: 4242,
            exe: Some(CODE.into()),
            titre: titre.into(),
            classe: "Chrome_WidgetWin_1".into(),
        }
    }

    fn genre_vscode(f: &FenetreSauvee) -> (Option<&str>, &[SessionSauvee]) {
        match &f.genre {
            Genre::VsCode { dossier, sessions } => (dossier.as_deref(), sessions.as_slice()),
            g => panic!("genre inattendu : {g:?}"),
        }
    }

    // ---- complétion -------------------------------------------------------------------------------

    fn vues_alpha_beta() -> Vec<FenetreVsCodeVue> {
        vec![
            FenetreVsCodeVue {
                dossiers: vec![ALPHA.into()],
                sessions: vec![ss(S1, ALPHA)],
            },
            FenetreVsCodeVue {
                dossiers: vec![BETA.into()],
                sessions: vec![ss(S2, BETA), ss(S3, BETA)],
            },
        ]
    }

    #[test]
    fn completer_un_candidat() {
        let mut e = etat(vec![
            sauvee("● main.rs - beta - Visual Studio Code", 0, None, vec![]),
            appli(1),
        ]);
        let avant_appli = e.fenetres[1].clone();
        completer(&mut e, &vues_alpha_beta());
        let (d, s) = genre_vscode(&e.fenetres[0]);
        assert_eq!(d, Some(BETA));
        assert_eq!(s, &[ss(S2, BETA), ss(S3, BETA)]);
        // Une appli au titre trompeur n'est pas touchée.
        assert_eq!(e.fenetres[1], avant_appli);
    }

    #[test]
    fn completer_aucun_candidat_efface() {
        let mut e = etat(vec![sauvee(
            "gamma - Visual Studio Code",
            0,
            Some(r"D:\ancien"),
            vec![ss(S1, r"D:\ancien")],
        )]);
        completer(&mut e, &vues_alpha_beta());
        assert_eq!(genre_vscode(&e.fenetres[0]), (None, &[][..]));
    }

    #[test]
    fn completer_deux_candidats_ambigus() {
        let vues = vec![
            FenetreVsCodeVue {
                dossiers: vec![r"D:\a\proj".into()],
                sessions: vec![ss(S1, r"D:\a\proj")],
            },
            FenetreVsCodeVue {
                dossiers: vec![r"E:\b\proj".into()],
                sessions: vec![ss(S2, r"E:\b\proj")],
            },
        ];
        let mut e = etat(vec![sauvee("proj - Visual Studio Code", 0, None, vec![])]);
        completer(&mut e, &vues);
        assert_eq!(genre_vscode(&e.fenetres[0]), (None, &[][..]));
    }

    #[test]
    fn completer_vue_revendiquee_par_deux_fenetres() {
        let mut e = etat(vec![
            sauvee("alpha - Visual Studio Code", 0, None, vec![]),
            sauvee("a.txt - alpha - Visual Studio Code", 1, None, vec![]),
            sauvee("beta - Visual Studio Code", 2, None, vec![]),
        ]);
        completer(&mut e, &vues_alpha_beta());
        assert_eq!(genre_vscode(&e.fenetres[0]), (None, &[][..]));
        assert_eq!(genre_vscode(&e.fenetres[1]), (None, &[][..]));
        assert_eq!(genre_vscode(&e.fenetres[2]).0, Some(BETA));
    }

    #[test]
    fn completer_fenetre_a_plusieurs_dossiers() {
        let vues = vec![FenetreVsCodeVue {
            dossiers: vec![r"D:\x\un".into(), r"D:\x\deux".into()],
            sessions: vec![ss(S1, r"D:\x\un")],
        }];
        let mut e = etat(vec![sauvee("deux - Visual Studio Code", 0, None, vec![])]);
        completer(&mut e, &vues);
        let (d, s) = genre_vscode(&e.fenetres[0]);
        assert_eq!(d, Some(r"D:\x\deux"));
        assert_eq!(s, &[ss(S1, r"D:\x\un")]);
    }

    // ---- vue de Session Dock ----------------------------------------------------------------------

    fn fenetre_vue(
        pid_hote: u32,
        dossiers: &[&str],
        ids: &[Option<&str>],
    ) -> crate::decouverte::Fenetre {
        use crate::compagnon::{EtatCompagnon, RaisonInconnu};
        use crate::fermeture::SessionFenetre;
        use crate::formats_claude::{LectureBattement, Statut};
        crate::decouverte::Fenetre {
            pid_hote,
            window_id: Some(1),
            dossiers: dossiers.iter().map(|d| d.to_string()).collect(),
            source_dossiers: "compagnon",
            compagnon: EtatCompagnon::Inconnu(RaisonInconnu::Absent),
            sessions: ids
                .iter()
                .enumerate()
                .map(|(i, id)| SessionFenetre {
                    pid: 5000 + i as u32,
                    session_id: id.map(str::to_string),
                    statut: Statut::Idle,
                    battement: LectureBattement::Absent,
                })
                .collect(),
            claude_sans_fichier: vec![],
            decision: Ok(vec![]),
        }
    }

    fn projet_vue(
        dossier: &str,
        sessions: &[(&str, Option<&str>)],
    ) -> crate::decouverte::ProjetVue {
        use crate::catalogue::{Projet, SessionCatalogue};
        use crate::decouverte::{Presence, ProjetVue, SessionVue};
        let cat: Vec<SessionCatalogue> = sessions
            .iter()
            .map(|(id, cwd)| SessionCatalogue {
                session_id: id.to_string(),
                cwd: cwd.map(str::to_string),
                ..Default::default()
            })
            .collect();
        ProjetVue {
            p: Projet {
                cle: chemins::cle(dossier),
                dossier: dossier.into(),
                sessions: cat.clone(),
                ..Default::default()
            },
            presence: Presence::Present,
            fenetre: None,
            masque_par_defaut: false,
            sessions: cat
                .into_iter()
                .map(|s| SessionVue {
                    s,
                    fenetre: None,
                    jours_restants: None,
                    alerte: false,
                    masquee_par_defaut: false,
                })
                .collect(),
        }
    }

    #[test]
    fn depuis_vue_dossiers_et_sessions() {
        let s1_majuscules = S1.to_uppercase();
        let v = Vue {
            projets: vec![
                // S1 : cwd au catalogue (sous-dossier) ; S2 : sans cwd → dossier du projet.
                projet_vue(ALPHA, &[(S1, Some(r"d:/Projets/alpha/sous"))]),
                projet_vue(BETA, &[(S2, None)]),
            ],
            fenetres: vec![
                // Doublon de dossier après normalisation, doublon de session, session sans
                // identifiant, S3 absente du catalogue (dossier unique → celui de la fenêtre).
                fenetre_vue(
                    10,
                    &["d:/Projets/alpha", r"d:\Projets\alpha"],
                    &[Some(S1), Some(s1_majuscules.as_str()), None, Some(S3)],
                ),
                // Deux dossiers : S3 absente du catalogue est ignorée ; S2 a son projet.
                fenetre_vue(11, &[BETA, r"D:\Projets\gamma"], &[Some(S3), Some(S2)]),
                // Fenêtre sans dossier connu ni session.
                fenetre_vue(12, &[], &[]),
            ],
            compteurs: Default::default(),
            reglages: Default::default(),
            maj: chrono::DateTime::from_timestamp(0, 0).expect("époque"),
            avertissements: vec![],
        };
        let vues = depuis_vue(&v);
        assert_eq!(vues.len(), 3);
        let alpha = chemins::normaliser("d:/Projets/alpha");
        assert_eq!(vues[0].dossiers, vec![alpha.clone()]);
        assert_eq!(
            vues[0].sessions,
            vec![
                ss(S1, &chemins::normaliser(r"d:/Projets/alpha/sous")),
                ss(S3, &alpha),
            ]
        );
        assert_eq!(
            vues[1].dossiers,
            vec![BETA.to_string(), r"D:\Projets\gamma".to_string()]
        );
        assert_eq!(vues[1].sessions, vec![ss(S2, BETA)]);
        assert_eq!(vues[2], FenetreVsCodeVue::default());
    }

    // ---- restauration -----------------------------------------------------------------------------

    /// Monde simulé partagé par le `Systeme` et l'`OuvreurVsCode` doubles : une ouverture fait
    /// apparaître la fenêtre prévue après son délai (causalité vérifiable).
    #[derive(Default)]
    struct Monde {
        t: Duration,
        fenetres: Vec<FenetreVue>,
        a_venir: Vec<(Duration, FenetreVue)>,
        /// `ouvrir(dossier)` → fenêtre qui apparaît après le délai.
        sur_ouverture: Vec<(String, Duration, FenetreVue)>,
        refus_ouverture: Option<String>,
        refus_placement: HashSet<isize>,
        echecs_reprise: HashMap<String, String>,
        /// Durée simulée de chaque reprise (le temps avance pendant `reprendre`).
        duree_reprise: Duration,
        ouvertures: Vec<String>,
        placements: Vec<(isize, Placement)>,
        reprises: Vec<(String, String)>,
        /// Ordre des actions (« ouvrir D », « placer 0x10 », « reprendre 0b966552 »).
        actions: Vec<String>,
    }

    struct SysSimule(Rc<RefCell<Monde>>);

    impl bureau::Systeme for SysSimule {
        fn fenetres(&mut self) -> Vec<FenetreVue> {
            let mut m = self.0.borrow_mut();
            let t = m.t;
            let (pretes, reste): (Vec<_>, Vec<_>) = std::mem::take(&mut m.a_venir)
                .into_iter()
                .partition(|(quand, _)| *quand <= t);
            m.a_venir = reste;
            m.fenetres.extend(pretes.into_iter().map(|(_, f)| f));
            m.fenetres.clone()
        }
        fn lancer(&mut self, _: &str, _: Option<&str>) -> io::Result<u32> {
            panic!("VS Code ne se relance jamais par sa ligne de commande")
        }
        fn ouvrir_explorateur(&mut self, _: &str) -> io::Result<()> {
            panic!("l'Explorateur ne relève pas de ce module")
        }
        fn placer(&mut self, hwnd: isize, p: &Placement) -> Result<(), String> {
            let mut m = self.0.borrow_mut();
            m.actions.push(format!("placer {hwnd:#x}"));
            if m.refus_placement.contains(&hwnd) {
                return Err("SetWindowPlacement refusé (5)".into());
            }
            m.placements.push((hwnd, *p));
            Ok(())
        }
        fn attendre(&mut self, d: Duration) {
            self.0.borrow_mut().t += d;
        }
        fn ecoule(&self) -> Duration {
            self.0.borrow().t
        }
    }

    struct OuvreurSimule(Rc<RefCell<Monde>>);

    impl OuvreurVsCode for OuvreurSimule {
        fn ouvrir(&mut self, dossier: &str) -> Result<(), String> {
            let mut m = self.0.borrow_mut();
            m.ouvertures.push(dossier.into());
            m.actions.push(format!("ouvrir {dossier}"));
            if let Some(e) = &m.refus_ouverture {
                return Err(e.clone());
            }
            let t = m.t;
            let prevues: Vec<(Duration, FenetreVue)> = m
                .sur_ouverture
                .iter()
                .filter(|(d, _, _)| chemins::cle(d) == chemins::cle(dossier))
                .map(|(_, delai, f)| (t + *delai, f.clone()))
                .collect();
            m.a_venir.extend(prevues);
            Ok(())
        }
        fn reprendre(&mut self, session_id: &str, dossier: &str) -> Result<(), String> {
            let mut m = self.0.borrow_mut();
            m.reprises.push((session_id.into(), dossier.into()));
            m.actions
                .push(format!("reprendre {}", prefixe_id(session_id)));
            let d = m.duree_reprise;
            m.t += d;
            match m.echecs_reprise.get(session_id) {
                Some(e) => Err(e.clone()),
                None => Ok(()),
            }
        }
    }

    fn doubles(m: Monde) -> (Rc<RefCell<Monde>>, SysSimule, OuvreurSimule) {
        let m = Rc::new(RefCell::new(m));
        (m.clone(), SysSimule(m.clone()), OuvreurSimule(m))
    }

    const DELAI: Duration = Duration::from_secs(10);
    /// Plafond jamais atteint (tests qui ne portent pas sur lui).
    const PLAFOND: Duration = Duration::from_secs(3600);

    #[test]
    fn fenetre_deja_rouverte_par_vscode_pas_d_ouverture() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "lib.rs - alpha - Visual Studio Code")],
            ..Default::default()
        });
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA)],
        );
        let p = f.placement;
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        assert_eq!(
            r,
            vec![ResultatFenetre {
                exe: "Code.exe".into(),
                issue: Issue::Restauree
            }]
        );
        let m = m.borrow();
        assert!(m.ouvertures.is_empty());
        assert_eq!(m.placements, vec![(0x10, p)]);
        assert_eq!(m.reprises, vec![(S1.to_string(), ALPHA.to_string())]);
        assert_eq!(m.t, Duration::ZERO);
    }

    #[test]
    fn ouverture_placement_puis_deux_reprises() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            // Une fenêtre VS Code d'un autre dossier est déjà là : elle n'est pas prise.
            fenetres: vec![vue_code(0x11, "beta - Visual Studio Code")],
            sur_ouverture: vec![(
                ALPHA.into(),
                Duration::from_secs(2),
                vue_code(0x20, "alpha - Visual Studio Code"),
            )],
            ..Default::default()
        });
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA), ss(S2, r"D:\Projets\alpha\sous")],
        );
        let p = f.placement;
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        assert_eq!(r[0].issue, Issue::Restauree);
        let m = m.borrow();
        assert_eq!(m.ouvertures, vec![ALPHA.to_string()]);
        assert_eq!(m.placements, vec![(0x20, p)]);
        assert_eq!(
            m.reprises,
            vec![
                (S1.to_string(), ALPHA.to_string()),
                (S2.to_string(), r"D:\Projets\alpha\sous".to_string()),
            ]
        );
        assert_eq!(
            m.actions,
            vec![
                format!("ouvrir {ALPHA}"),
                "placer 0x20".to_string(),
                "reprendre 0b966552".to_string(),
                "reprendre 1104bd32".to_string(),
            ]
        );
        // Attente bornée : la fenêtre est prise dès son apparition.
        assert!(m.t >= Duration::from_secs(2) && m.t < Duration::from_secs(3));
    }

    #[test]
    fn dossier_inconnu_non_restauree() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "alpha - Visual Studio Code")],
            ..Default::default()
        });
        let r = restaurer(
            &mut sys,
            &mut ouv,
            &etat(vec![sauvee("alpha - Visual Studio Code", 0, None, vec![])]),
            DELAI,
            PLAFOND,
        );
        assert!(matches!(&r[0].issue, Issue::NonRestauree(d) if d.contains("inconnu")));
        let m = m.borrow();
        assert!(m.ouvertures.is_empty() && m.placements.is_empty() && m.reprises.is_empty());
    }

    #[test]
    fn fenetre_jamais_apparue_non_restauree() {
        let (m, mut sys, mut ouv) = doubles(Monde::default());
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA), ss(S2, ALPHA)],
        );
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        match &r[0].issue {
            Issue::NonRestauree(d) => {
                assert!(
                    d.contains("non apparue") && d.contains("2 session(s)"),
                    "{d}"
                );
            }
            i => panic!("issue inattendue : {i:?}"),
        }
        let m = m.borrow();
        assert_eq!(m.ouvertures, vec![ALPHA.to_string()]);
        assert!(m.placements.is_empty() && m.reprises.is_empty());
        // Délai respecté, sans attente au-delà.
        assert_eq!(m.t, DELAI);
    }

    #[test]
    fn ouverture_refusee_non_restauree() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            refus_ouverture: Some("dossier introuvable".into()),
            ..Default::default()
        });
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA)],
        );
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        assert!(
            matches!(&r[0].issue, Issue::NonRestauree(d) if d.contains("ouverture refusée : dossier introuvable"))
        );
        let m = m.borrow();
        assert!(m.placements.is_empty() && m.reprises.is_empty());
        assert_eq!(m.t, Duration::ZERO);
    }

    #[test]
    fn echec_de_reprise_detail_court_sans_identifiant_complet() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "alpha - Visual Studio Code")],
            echecs_reprise: HashMap::from([(
                S2.to_string(),
                format!("échec : aucune session {S2} vivante après 30 s"),
            )]),
            ..Default::default()
        });
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA), ss(S2, ALPHA)],
        );
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        let Issue::RouverteNonPlacee(d) = &r[0].issue else {
            panic!("issue inattendue : {:?}", r[0].issue);
        };
        assert!(d.starts_with("reprise 1104bd32 : "), "{d}");
        assert!(
            !d.contains(S2) && !d.contains(S1) && !d.contains(ALPHA),
            "{d}"
        );
        assert!(d.chars().count() <= DETAIL_MAX);
        // La fenêtre est placée et l'autre session reprise malgré l'échec.
        let m = m.borrow();
        assert_eq!(m.placements.len(), 1);
        assert_eq!(m.reprises.len(), 2);
    }

    #[test]
    fn placement_refuse_rouverte_non_placee_et_sessions_reprises() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "alpha - Visual Studio Code")],
            refus_placement: HashSet::from([0x10]),
            ..Default::default()
        });
        let f = sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA)],
        );
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        assert!(
            matches!(&r[0].issue, Issue::RouverteNonPlacee(d) if d.starts_with("placement impossible"))
        );
        assert_eq!(m.borrow().reprises.len(), 1);
    }

    #[test]
    fn ordre_z_inverse_et_autres_genres_sans_resultat() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![
                vue_code(0x10, "alpha - Visual Studio Code"),
                vue_code(0x11, "beta - Visual Studio Code"),
            ],
            ..Default::default()
        });
        let e = etat(vec![
            sauvee(
                "alpha - Visual Studio Code",
                0,
                Some(ALPHA),
                vec![ss(S1, ALPHA)],
            ),
            appli(1),
            sauvee(
                "beta - Visual Studio Code",
                2,
                Some(BETA),
                vec![ss(S2, BETA)],
            ),
        ]);
        let r = restaurer(&mut sys, &mut ouv, &e, DELAI, PLAFOND);
        assert_eq!(r.len(), 2, "l'appli n'a pas de résultat ici");
        assert!(
            r.iter()
                .all(|x| x.exe == "Code.exe" && x.issue == Issue::Restauree)
        );
        // beta (Z = 2, en dessous) d'abord ; alpha (Z = 0, au-dessus) en dernier.
        assert_eq!(
            m.borrow().actions,
            vec![
                "placer 0x11".to_string(),
                "reprendre 1104bd32".to_string(),
                "placer 0x10".to_string(),
                "reprendre 0b966552".to_string(),
            ]
        );
    }

    #[test]
    fn dossiers_homonymes_ne_prennent_pas_la_meme_fenetre() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x30, "proj - Visual Studio Code")],
            sur_ouverture: vec![(
                r"E:\b\proj".into(),
                Duration::from_secs(1),
                vue_code(0x31, "proj - Visual Studio Code"),
            )],
            ..Default::default()
        });
        let e = etat(vec![
            sauvee("proj - Visual Studio Code", 0, Some(r"E:\b\proj"), vec![]),
            sauvee("proj - Visual Studio Code", 1, Some(r"D:\a\proj"), vec![]),
        ]);
        let r = restaurer(&mut sys, &mut ouv, &e, DELAI, PLAFOND);
        assert!(r.iter().all(|x| x.issue == Issue::Restauree), "{r:?}");
        let m = m.borrow();
        // D:\a\proj (Z = 1) d'abord : la fenêtre présente ; E:\b\proj : ouverte, nouvelle fenêtre.
        assert_eq!(m.ouvertures, vec![r"E:\b\proj".to_string()]);
        let hwnds: Vec<isize> = m.placements.iter().map(|(h, _)| *h).collect();
        assert_eq!(hwnds, vec![0x30, 0x31]);
    }

    #[test]
    fn fenetre_d_un_autre_exe_ignoree() {
        let mut autre = vue_code(0x40, "alpha - Visual Studio Code");
        autre.exe = Some(r"C:\Windows\notepad.exe".into());
        let mut illisible = vue_code(0x41, "alpha - Visual Studio Code");
        illisible.exe = None;
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![autre, illisible],
            ..Default::default()
        });
        let f = sauvee("alpha - Visual Studio Code", 0, Some(ALPHA), vec![]);
        let r = restaurer(&mut sys, &mut ouv, &etat(vec![f]), DELAI, PLAFOND);
        assert_eq!(r[0].issue, Issue::Restauree);
        // L'exe illisible est admis sur son titre ; l'autre exe jamais.
        assert_eq!(m.borrow().placements[0].0, 0x41);
    }

    // ---- sessions orphelines et plafond -----------------------------------------------------------

    const S4: &str = "3a7d9e21-4b5c-4d6e-8f70-112233445566";

    #[test]
    fn completer_vue_sans_dossier_sessions_orphelines() {
        // Mesuré sur le poste : une fenêtre VS Code sans dossier publié porte des sessions.
        let vues = vec![
            FenetreVsCodeVue {
                dossiers: vec![ALPHA.into()],
                sessions: vec![ss(S1, ALPHA)],
            },
            FenetreVsCodeVue {
                dossiers: vec![],
                sessions: vec![ss(S2, BETA), ss(S3, r"D:\Projets\gamma")],
            },
        ];
        let mut e = etat(vec![sauvee("alpha - Visual Studio Code", 0, None, vec![])]);
        // Un reste d'un appel précédent est remplacé.
        e.sessions_orphelines = vec![ss(S4, ALPHA)];
        completer(&mut e, &vues);
        assert_eq!(genre_vscode(&e.fenetres[0]).1, &[ss(S1, ALPHA)]);
        assert_eq!(
            e.sessions_orphelines,
            vec![ss(S2, BETA), ss(S3, r"D:\Projets\gamma")]
        );
        // Deuxième appel : même résultat.
        let avant = e.clone();
        completer(&mut e, &vues);
        assert_eq!(e, avant);
    }

    #[test]
    fn completer_vue_revendiquee_deux_fois_sessions_orphelines() {
        let mut e = etat(vec![
            sauvee("alpha - Visual Studio Code", 0, None, vec![]),
            sauvee("a.txt - alpha - Visual Studio Code", 1, None, vec![]),
            sauvee("beta - Visual Studio Code", 2, None, vec![]),
        ]);
        completer(&mut e, &vues_alpha_beta());
        // Les sessions d'alpha ne sont portées par aucune fenêtre ; celles de beta le sont.
        assert_eq!(e.sessions_orphelines, vec![ss(S1, ALPHA)]);
    }

    #[test]
    fn completer_session_deja_portee_ni_doublon() {
        let vues = vec![
            FenetreVsCodeVue {
                dossiers: vec![ALPHA.into()],
                sessions: vec![ss(S1, ALPHA)],
            },
            FenetreVsCodeVue {
                dossiers: vec![],
                sessions: vec![ss(S1, ALPHA), ss(S2, BETA)],
            },
            FenetreVsCodeVue {
                dossiers: vec![r"D:\Projets\gamma".into()],
                sessions: vec![ss(S2, BETA)],
            },
        ];
        let mut e = etat(vec![sauvee("alpha - Visual Studio Code", 0, None, vec![])]);
        completer(&mut e, &vues);
        assert_eq!(e.sessions_orphelines, vec![ss(S2, BETA)]);
        // Aucune fenêtre VS Code sauvegardée : toutes les sessions sont orphelines, sans doublon.
        let mut vide = etat(vec![appli(0)]);
        completer(&mut vide, &vues);
        assert_eq!(vide.sessions_orphelines, vec![ss(S1, ALPHA), ss(S2, BETA)]);
    }

    #[test]
    fn orphelines_reprises_apres_les_fenetres_sans_placement() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "alpha - Visual Studio Code")],
            echecs_reprise: HashMap::from([(
                S3.to_string(),
                format!("échec : aucune session {S3} vivante"),
            )]),
            ..Default::default()
        });
        let mut e = etat(vec![sauvee(
            "alpha - Visual Studio Code",
            0,
            Some(ALPHA),
            vec![ss(S1, ALPHA)],
        )]);
        e.sessions_orphelines = vec![ss(S2, BETA), ss(S3, BETA)];
        let r = restaurer(&mut sys, &mut ouv, &e, DELAI, PLAFOND);
        assert_eq!(r.len(), 3);
        assert_eq!(r[0].issue, Issue::Restauree);
        assert_eq!(
            r[1],
            ResultatFenetre {
                exe: EXE_ORPHELINE.into(),
                issue: Issue::Restauree
            }
        );
        let Issue::NonRestauree(d) = &r[2].issue else {
            panic!("issue inattendue : {:?}", r[2].issue);
        };
        assert!(
            d.starts_with("reprise 2f6c3a10 : ") && !d.contains(S3),
            "{d}"
        );
        let m = m.borrow();
        assert_eq!(
            m.actions,
            vec![
                "placer 0x10".to_string(),
                "reprendre 0b966552".to_string(),
                "reprendre 1104bd32".to_string(),
                "reprendre 2f6c3a10".to_string(),
            ]
        );
        assert_eq!(m.reprises[1], (S2.to_string(), BETA.to_string()));
        assert!(m.ouvertures.is_empty());
    }

    #[test]
    fn plafond_total_borne_ouvertures_et_reprises() {
        let (m, mut sys, mut ouv) = doubles(Monde {
            fenetres: vec![vue_code(0x10, "alpha - Visual Studio Code")],
            sur_ouverture: vec![(
                BETA.into(),
                Duration::from_secs(1),
                vue_code(0x20, "beta - Visual Studio Code"),
            )],
            duree_reprise: Duration::from_secs(40),
            ..Default::default()
        });
        let mut e = etat(vec![
            sauvee(
                "beta - Visual Studio Code",
                0,
                Some(BETA),
                vec![ss(S3, BETA)],
            ),
            sauvee(
                "alpha - Visual Studio Code",
                1,
                Some(ALPHA),
                vec![ss(S1, ALPHA), ss(S2, ALPHA)],
            ),
        ]);
        e.sessions_orphelines = vec![ss(S4, ALPHA)];
        let r = restaurer(&mut sys, &mut ouv, &e, DELAI, Duration::from_secs(30));
        // alpha (dessous) d'abord : placée, S1 reprise (40 s), S2 sautée.
        let Issue::RouverteNonPlacee(d) = &r[0].issue else {
            panic!("issue inattendue : {:?}", r[0].issue);
        };
        assert_eq!(d, "délai total dépassé : 1 session(s) non reprise(s)");
        // beta : plus d'ouverture.
        assert_eq!(
            r[1].issue,
            Issue::NonRestauree("délai total dépassé ; 1 session(s) non reprise(s)".into())
        );
        // Orpheline : sautée, avec son issue.
        assert_eq!(
            r[2],
            ResultatFenetre {
                exe: EXE_ORPHELINE.into(),
                issue: Issue::NonRestauree(
                    "délai total dépassé : reprise 3a7d9e21 non tentée".into()
                )
            }
        );
        let m = m.borrow();
        assert!(m.ouvertures.is_empty());
        assert_eq!(m.reprises, vec![(S1.to_string(), ALPHA.to_string())]);
        assert_eq!(m.placements.len(), 1);
        assert_eq!(m.t, Duration::from_secs(40));
    }

    #[test]
    fn attente_de_fenetre_bornee_par_le_plafond() {
        let (m, mut sys, mut ouv) = doubles(Monde::default());
        let f = sauvee("alpha - Visual Studio Code", 0, Some(ALPHA), vec![]);
        let r = restaurer(
            &mut sys,
            &mut ouv,
            &etat(vec![f]),
            DELAI,
            Duration::from_secs(4),
        );
        assert!(
            matches!(&r[0].issue, Issue::NonRestauree(d) if d.starts_with("fenêtre VS Code non apparue en 4.0 s")),
            "{r:?}"
        );
        assert_eq!(m.borrow().t, Duration::from_secs(4));
    }

    // ---- outils -----------------------------------------------------------------------------------

    #[test]
    fn issue_de_la_reprise_convertie() {
        let r = |issue| reprise::Rapport {
            session_id: S1.into(),
            dossier: ALPHA.into(),
            branche: None,
            issue,
            window_id: None,
            pid_hote: None,
            pid_claude: None,
            duree_ms: 1200,
            etapes: vec![],
        };
        assert_eq!(issue_reprise(&r(reprise::Issue::Verifiee)), Ok(()));
        assert_eq!(issue_reprise(&r(reprise::Issue::DejaOuverte)), Ok(()));
        for i in [
            reprise::Issue::AutreFenetre("cwd différent du dossier".into()),
            reprise::Issue::ConversationNeuve("claude 12 dans ce dossier".into()),
            reprise::Issue::Echec("lien non envoyé".into()),
            reprise::Issue::Refus("dossier introuvable".into()),
        ] {
            assert!(issue_reprise(&r(i)).is_err());
        }
    }

    #[test]
    fn uuids_masques_et_detail_borne() {
        assert_eq!(
            masquer_uuids(&format!("é {S1}, {}", S2.to_uppercase())),
            "é 0b966552…, 1104BD32…"
        );
        assert_eq!(masquer_uuids("sans identifiant"), "sans identifiant");
        assert_eq!(masquer_uuids(&S1[..35]), &S1[..35]);
        assert_eq!(prefixe_id("abc"), "abc");
        assert_eq!(prefixe_id(S1), "0b966552");
        let long = "é".repeat(500);
        let d = detail(&long);
        assert_eq!(d.chars().count(), DETAIL_MAX);
        assert!(d.ends_with('…'));
    }

    // ---- essai réel (poste) -----------------------------------------------------------------------

    /// Essai réel en lecture seule : vue de Session Dock et titres des fenêtres VS Code à l'écran,
    /// catalogue reconstruit dans `%TEMP%\sd-P1.5\donnees` (le catalogue réel n'est pas écrit).
    /// N'affiche que des compteurs.
    /// `cargo test --lib restauration_vscode -- --ignored --nocapture`
    #[cfg(windows)]
    #[test]
    #[ignore = "poste réel : lit les fenêtres VS Code et les sessions de l'utilisateur"]
    fn essai_reel_lecture_seule() {
        let donnees = std::env::temp_dir().join("sd-P1.5").join("donnees");
        let sources = crate::config::Reglage {
            donnees: Some(donnees),
            ..Default::default()
        }
        .resoudre();
        let mut moteur = crate::moteur::Moteur::ouvrir(sources);
        let v = moteur.actualiser(&mut |_, _| {});
        let vues = depuis_vue(&v);
        println!(
            "vue : {} fenêtre(s) VS Code, {} avec dossier, {} dossier(s), {} session(s)",
            vues.len(),
            vues.iter().filter(|x| !x.dossiers.is_empty()).count(),
            vues.iter().map(|x| x.dossiers.len()).sum::<usize>(),
            vues.iter().map(|x| x.sessions.len()).sum::<usize>()
        );
        for (i, (x, f)) in vues.iter().zip(&v.fenetres).enumerate() {
            println!(
                "  vue {i} : source {}, {} dossier(s), {} session(s) vivante(s) dont {} avec identifiant",
                f.source_dossiers,
                x.dossiers.len(),
                f.sessions.len(),
                x.sessions.len()
            );
        }
        let titres = titres_code();
        for (i, t) in titres.iter().enumerate() {
            let candidats = vues
                .iter()
                .filter(|x| {
                    x.dossiers
                        .iter()
                        .any(|d| reprise::titre_designe_dossier(t, d))
                })
                .count();
            let par_sessions = vues
                .iter()
                .filter(|x| {
                    x.sessions
                        .iter()
                        .any(|s| reprise::titre_designe_dossier(t, &s.dossier))
                })
                .count();
            println!(
                "  écran {i} : titre VS Code {}, {candidats} vue(s) candidate(s) par dossier, {par_sessions} par dossier de session, {} segment(s)",
                if t.ends_with("Visual Studio Code") {
                    "standard"
                } else {
                    "non standard"
                },
                t.split(" - ").count()
            );
        }
        let mut e = EtatBureau::vide("essai".into());
        for (i, t) in titres.into_iter().enumerate() {
            e.fenetres.push(FenetreSauvee {
                hwnd: i as isize,
                pid: 0,
                exe: "Code.exe".into(),
                ligne_commande: None,
                aumid: None,
                titre: t,
                classe: String::new(),
                placement: Placement::default(),
                ordre_z: i as u32,
                genre: Genre::VsCode {
                    dossier: None,
                    sessions: vec![],
                },
            });
        }
        completer(&mut e, &vues);
        let completees: Vec<&[SessionSauvee]> = e
            .fenetres
            .iter()
            .filter_map(|f| match &f.genre {
                Genre::VsCode {
                    dossier: Some(_),
                    sessions,
                } => Some(sessions.as_slice()),
                _ => None,
            })
            .collect();
        println!(
            "écran : {} fenêtre(s) Code.exe titrée(s), {} complétée(s), {} sans dossier, {} session(s) rattachée(s)",
            e.fenetres.len(),
            completees.len(),
            e.fenetres.len() - completees.len(),
            completees.iter().map(|s| s.len()).sum::<usize>()
        );
    }

    /// Titres des fenêtres de premier niveau visibles de `Code.exe` (jamais affichés).
    #[cfg(windows)]
    fn titres_code() -> Vec<String> {
        use windows_sys::Win32::Foundation::{HWND, LPARAM};
        use windows_sys::Win32::UI::WindowsAndMessaging::{
            EnumWindows, GetWindowTextW, GetWindowThreadProcessId, IsWindowVisible,
        };
        unsafe extern "system" fn rappel(h: HWND, l: LPARAM) -> i32 {
            // SAFETY : `l` pointe sur le vecteur de `titres_code`, vivant pendant tout EnumWindows.
            let v = unsafe { &mut *(l as *mut Vec<(u32, String)>) };
            let mut pid = 0u32;
            let mut t = [0u16; 512];
            // SAFETY : `h` vient d'EnumWindows ; tampons de taille donnée.
            let (visible, n) = unsafe {
                GetWindowThreadProcessId(h, &mut pid);
                (
                    IsWindowVisible(h) != 0,
                    GetWindowTextW(h, t.as_mut_ptr(), t.len() as i32),
                )
            };
            if visible && n > 0 {
                v.push((pid, String::from_utf16_lossy(&t[..n as usize])));
            }
            1
        }
        let inst = crate::processus::Instantane::prendre();
        let mut brutes: Vec<(u32, String)> = Vec::new();
        // SAFETY : rappel et vecteur valides pendant l'appel.
        unsafe {
            EnumWindows(
                Some(rappel),
                &mut brutes as *mut Vec<(u32, String)> as LPARAM,
            )
        };
        brutes
            .into_iter()
            .filter(|(p, _)| {
                inst.nom(*p)
                    .is_some_and(|n| n.eq_ignore_ascii_case("Code.exe"))
            })
            .map(|(_, t)| t)
            .collect()
    }
}
