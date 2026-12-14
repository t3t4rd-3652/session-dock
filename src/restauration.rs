//! Restauration des fenêtres d'applications et de l'Explorateur d'un instantané du bureau
//! ([`bureau::EtatBureau`]) : relance, attente bornée des fenêtres neuves, appariement, placement.
//!
//! Tout passe par le trait [`bureau::Systeme`] (réel dans `main`, simulé dans les tests). Les fenêtres
//! VS Code relèvent de `restauration_vscode` et ne figurent pas dans les résultats d'ici. Les résultats
//! ne citent que le nom de l'exe : ni titre, ni argument, ni dossier.
//!
//! Déroulé de [`restaurer_applis`] :
//! 1. fenêtres déjà ouvertes avant toute relance (même nom d'exe, même titre non vide, p. ex. appli
//!    lancée avec Windows) : réclamées sans relance, puis simplement replacées ;
//! 2. une relance par unité (processus d'origine pour une appli, fenêtre pour l'Explorateur), puis
//!    attente bornée des fenêtres neuves (hwnd absents avant la relance) et appariement : titre égal,
//!    puis titre le plus proche, puis ordre ;
//! 3. placement de toutes les fenêtres retrouvées, du bas de l'ordre Z vers le haut : la fenêtre du
//!    dessus est placée en dernier.

use crate::bureau::{
    self, EtatBureau, FenetreSauvee, FenetreVue, Genre, Issue, Placement, ResultatFenetre, Systeme,
};
use std::cmp::Reverse;
use std::collections::HashSet;
use std::io;
use std::time::Duration;

/// Classe des fenêtres de l'Explorateur.
pub const CLASSE_EXPLORATEUR: &str = "CabinetWClass";

/// Essais de placement d'une fenêtre (espacés d'un sondage) : une appli qui vient d'ouvrir sa fenêtre
/// peut encore la déplacer elle-même.
const ESSAIS_PLACEMENT: u32 = 3;
const DELAI_TOTAL_DEPASSE: &str = "délai total dépassé";

/// Délais de la restauration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Delais {
    /// Attente maximale des fenêtres neuves après une relance.
    pub fenetre_neuve: Duration,
    /// Intervalle entre deux relevés des fenêtres.
    pub sondage: Duration,
    /// Plafond de toute la restauration : au-delà, plus aucune relance.
    pub total: Duration,
}

impl Default for Delais {
    fn default() -> Delais {
        Delais {
            fenetre_neuve: Duration::from_secs(30),
            sondage: Duration::from_millis(500),
            total: Duration::from_secs(300),
        }
    }
}

/// Sépare une ligne de commande Windows en premier jeton (l'exe, guillemets compris) et reste.
///
/// Règle du premier argument des programmes C (`argv[0]`) : les guillemets ouvrent et ferment une zone
/// où espaces et tabulations ne coupent pas ; aucun échappement. Les blancs de tête sont ignorés, ceux
/// qui séparent le jeton du reste aussi ; le reste est rendu tel quel. Guillemet non fermé : toute la
/// ligne est le premier jeton.
pub fn separer_ligne(ligne: &str) -> (String, String) {
    let l = ligne.trim_start_matches([' ', '\t']);
    let mut entre_guillemets = false;
    let mut fin = l.len();
    for (i, c) in l.char_indices() {
        match c {
            '"' => entre_guillemets = !entre_guillemets,
            ' ' | '\t' if !entre_guillemets => {
                fin = i;
                break;
            }
            _ => {}
        }
    }
    let (premier, reste) = l.split_at(fin);
    (
        premier.to_string(),
        reste.trim_start_matches([' ', '\t']).to_string(),
    )
}

/// Lance un programme pour la restauration. Sans `ligne_commande` : l'exe seul. Avec : l'exe, puis le
/// reste de la ligne (après son premier jeton, voir [`separer_ligne`]) passé tel quel
/// (`CommandExt::raw_arg`), sans nouvelle mise entre guillemets. Répertoire courant : le dossier de l'exe
/// s'il existe. Rend le PID (souvent celui d'un lanceur, pas celui de la fenêtre).
///
/// `CREATE_NEW_CONSOLE` : une appli console retrouve sa propre console ; sans effet sur une appli
/// graphique. Entrées-sorties : sans console ni tube hérités (cas de `RunOnce`), rien n'est transmis et
/// Windows applique son comportement par défaut ; sinon (lancement depuis un terminal ou un tube), `NUL`,
/// pour qu'une appli relancée ne garde pas ouvert le tube de l'appelant.
pub fn lancer(exe: &str, ligne_commande: Option<&str>) -> io::Result<u32> {
    #[cfg(windows)]
    {
        win::lancer(exe, ligne_commande)
    }
    #[cfg(not(windows))]
    {
        let _ = (exe, ligne_commande);
        Err(io::Error::new(
            io::ErrorKind::Unsupported,
            "lancement réservé à Windows",
        ))
    }
}

/// Applique un placement sauvegardé à la fenêtre `hwnd` (`SetWindowPlacement`), puis le relit
/// (`GetWindowPlacement`) : rectangle normal et état (normale, agrandie, réduite) doivent être ceux
/// demandés.
///
/// Normale : `SW_SHOWNORMAL`. Agrandie : rectangle normal posé sans activer, puis `SW_SHOWMAXIMIZED`
/// (l'agrandissement se fait sur l'écran du rectangle). Réduite : idem, puis `SW_SHOWMINNOACTIVE`.
/// Coordonnées en pixels physiques, comme à la capture : le fil passe en DPI « par écran » le temps de
/// l'appel puis retrouve son contexte. Erreur : texte sans titre (codes et nombres seulement).
pub fn placer(hwnd: isize, p: &Placement) -> Result<(), String> {
    #[cfg(windows)]
    {
        win::placer(hwnd, p)
    }
    #[cfg(not(windows))]
    {
        let _ = (hwnd, p);
        Err("placement réservé à Windows".into())
    }
}

/// État d'affichage d'un placement (`GetWindowPlacement` ne rend que 1, 2 ou 3).
#[cfg_attr(not(windows), allow(dead_code))]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Affichage {
    Normale,
    Agrandie,
    Reduite,
}

#[cfg_attr(not(windows), allow(dead_code))]
impl Affichage {
    fn de(show_cmd: u32) -> Affichage {
        match show_cmd {
            // SW_SHOWMAXIMIZED
            3 => Affichage::Agrandie,
            // SW_SHOWMINIMIZED, SW_MINIMIZE, SW_SHOWMINNOACTIVE, SW_FORCEMINIMIZE
            2 | 6 | 7 | 11 => Affichage::Reduite,
            _ => Affichage::Normale,
        }
    }
}

/// Rouvre et replace les fenêtres `Genre::Appli` et `Genre::Explorateur` de `etat` (voir l'en-tête du
/// module). Un résultat par fenêtre de ces genres, du bas de l'ordre Z vers le haut ; aucun pour
/// `Genre::VsCode` (rendu par `restauration_vscode`). Une fenêtre déjà ouverte et replacée est
/// `Restauree`. Au-delà de `d.total`, plus aucune relance : les restantes sont
/// `NonRestauree("délai total dépassé")`.
pub fn restaurer_applis<S: Systeme>(
    sys: &mut S,
    etat: &EtatBureau,
    d: &Delais,
) -> Vec<ResultatFenetre> {
    // Du bas de l'ordre Z vers le haut (tri stable).
    let mut cibles: Vec<&FenetreSauvee> = etat
        .fenetres
        .iter()
        .filter(|f| !matches!(f.genre, Genre::VsCode { .. }))
        .collect();
    if cibles.is_empty() {
        return Vec::new();
    }
    cibles.sort_by_key(|f| Reverse(f.ordre_z));
    let echeance = sys.ecoule().saturating_add(d.total);
    let n = cibles.len();
    let mut issues: Vec<Option<Issue>> = vec![None; n];
    let mut hwnds: Vec<Option<isize>> = vec![None; n];
    let mut unite_de: Vec<Option<usize>> = vec![None; n];
    let mut reclames: HashSet<isize> = HashSet::new();

    // 1. Déjà ouvertes avant toute relance.
    let initiales = sys.fenetres();
    for (i, f) in cibles.iter().enumerate() {
        if f.titre.is_empty() {
            continue;
        }
        let nom = bureau::nom_exe(&f.exe);
        let trouvee = initiales.iter().find(|v| {
            !reclames.contains(&v.hwnd)
                && v.titre == f.titre
                && v.exe
                    .as_deref()
                    .is_some_and(|e| meme_nom(&bureau::nom_exe(e), &nom))
        });
        if let Some(v) = trouvee {
            reclames.insert(v.hwnd);
            hwnds[i] = Some(v.hwnd);
        }
    }

    // 2. Unités de relance : une par processus d'origine (applis), une par fenêtre (Explorateur).
    let mut unites: Vec<Unite> = Vec::new();
    for (i, f) in cibles.iter().enumerate() {
        if hwnds[i].is_some() {
            continue;
        }
        match &f.genre {
            Genre::Appli => {
                let existante = unites
                    .iter_mut()
                    .find(|u| matches!(u.sorte, Sorte::Appli { pid, .. } if pid == f.pid));
                match existante {
                    Some(u) => u.fenetres.push(i),
                    None => unites.push(Unite::nouvelle(
                        i,
                        Sorte::Appli {
                            pid: f.pid,
                            nom_exe: bureau::nom_exe(&f.exe),
                        },
                    )),
                }
            }
            Genre::Explorateur {
                dossier: Some(dossier),
            } => unites.push(Unite::nouvelle(
                i,
                Sorte::Explorateur {
                    dossier: dossier.clone(),
                },
            )),
            Genre::Explorateur { dossier: None } => {
                issues[i] = Some(Issue::NonRestauree("dossier inconnu".into()));
            }
            Genre::VsCode { .. } => {}
        }
    }
    // L'unité qui porte la fenêtre la plus haute est relancée en dernier (indices croissants = plus haut).
    unites.sort_by_key(|u| u.fenetres.last().copied().unwrap_or(0));

    for (k, u) in unites.iter_mut().enumerate() {
        if sys.ecoule() >= echeance {
            for &i in &u.fenetres {
                issues[i] = Some(Issue::NonRestauree(DELAI_TOTAL_DEPASSE.into()));
            }
            continue;
        }
        u.avant = sys.fenetres().into_iter().map(|v| v.hwnd).collect();
        let premiere = cibles[u.fenetres[0]];
        let relance = match &u.sorte {
            Sorte::Appli { .. } => match &premiere.aumid {
                Some(aumid) => sys
                    .lancer(
                        "explorer.exe",
                        Some(&format!("explorer.exe shell:AppsFolder\\{aumid}")),
                    )
                    .map(|_| ()),
                None => sys
                    .lancer(&premiere.exe, premiere.ligne_commande.as_deref())
                    .map(|_| ()),
            },
            Sorte::Explorateur { dossier } => sys.ouvrir_explorateur(dossier),
        };
        if let Err(e) = relance {
            for &i in &u.fenetres {
                issues[i] = Some(Issue::NonRestauree(format!(
                    "lancement impossible ({})",
                    code_erreur(&e)
                )));
            }
            continue;
        }
        let lancee = sys.ecoule();
        let coupee_par_total = lancee.saturating_add(d.fenetre_neuve) > echeance;
        u.limite = lancee.saturating_add(d.fenetre_neuve).min(echeance);
        let neuves = attendre_neuves(sys, u, &reclames, u.fenetres.len(), d.sondage);
        let attendus: Vec<String> = u
            .fenetres
            .iter()
            .map(|&i| titre_attendu(cibles[i]))
            .collect();
        let titres: Vec<&str> = neuves.iter().map(|v| v.titre.as_str()).collect();
        let choix = apparier(&attendus, &titres);
        for (&i, c) in u.fenetres.iter().zip(choix) {
            match c {
                Some(j) => {
                    hwnds[i] = Some(neuves[j].hwnd);
                    reclames.insert(neuves[j].hwnd);
                    unite_de[i] = Some(k);
                }
                None => {
                    let raison = if coupee_par_total {
                        DELAI_TOTAL_DEPASSE
                    } else {
                        "fenêtre neuve non apparue"
                    };
                    issues[i] = Some(Issue::NonRestauree(raison.into()));
                }
            }
        }
    }

    // 3. Placement, du bas de l'ordre Z vers le haut.
    let presentes: HashSet<isize> = sys.fenetres().into_iter().map(|v| v.hwnd).collect();
    for (i, f) in cibles.iter().enumerate() {
        if issues[i].is_some() {
            continue;
        }
        let Some(mut hwnd) = hwnds[i] else {
            issues[i] = Some(Issue::NonRestauree("fenêtre non retrouvée".into()));
            continue;
        };
        if !presentes.contains(&hwnd) {
            // Disparue depuis l'appariement (écran d'accueil, p. ex.) : remplaçante neuve de la même
            // unité, attendue au plus jusqu'à l'échéance de cette unité.
            let remplacante = unite_de[i].and_then(|k| {
                let u = &unites[k];
                let neuves = attendre_neuves(sys, u, &reclames, 1, d.sondage);
                let titres: Vec<&str> = neuves.iter().map(|v| v.titre.as_str()).collect();
                apparier(&[titre_attendu(f)], &titres)
                    .first()
                    .copied()
                    .flatten()
                    .map(|j| neuves[j].hwnd)
            });
            match remplacante {
                Some(h) => {
                    reclames.insert(h);
                    hwnd = h;
                }
                None => {
                    issues[i] = Some(Issue::RouverteNonPlacee(
                        "fenêtre disparue avant placement".into(),
                    ));
                    continue;
                }
            }
        }
        issues[i] = Some(placer_avec_reprises(sys, hwnd, &f.placement, d, echeance));
    }

    cibles
        .iter()
        .zip(issues)
        .map(|(f, issue)| ResultatFenetre {
            exe: bureau::nom_exe(&f.exe),
            issue: issue.unwrap_or_else(|| Issue::NonRestauree("non traitée".into())),
        })
        .collect()
}

/// Unité de relance : un processus d'origine (appli) ou une fenêtre de l'Explorateur.
struct Unite {
    /// Indices des fenêtres sauvegardées (dans l'ordre de traitement : du bas de l'ordre Z vers le haut).
    fenetres: Vec<usize>,
    sorte: Sorte,
    /// Fenêtres visibles juste avant la relance.
    avant: HashSet<isize>,
    /// Échéance de l'attente des fenêtres neuves (relance + `fenetre_neuve`, bornée par le total).
    limite: Duration,
}

enum Sorte {
    /// Les fenêtres neuves sont reconnues au nom de l'exe, pas au PID (lanceurs, applis empaquetées).
    Appli { pid: u32, nom_exe: String },
    /// Les fenêtres neuves sont reconnues à leur classe ([`CLASSE_EXPLORATEUR`]).
    Explorateur { dossier: String },
}

impl Unite {
    fn nouvelle(i: usize, sorte: Sorte) -> Unite {
        Unite {
            fenetres: vec![i],
            sorte,
            avant: HashSet::new(),
            limite: Duration::ZERO,
        }
    }

    /// Fenêtre neuve candidate pour cette unité (hors fenêtres réclamées).
    fn admet(&self, v: &FenetreVue, reclames: &HashSet<isize>) -> bool {
        if self.avant.contains(&v.hwnd) || reclames.contains(&v.hwnd) {
            return false;
        }
        match &self.sorte {
            Sorte::Appli { nom_exe, .. } => v
                .exe
                .as_deref()
                .is_some_and(|e| meme_nom(&bureau::nom_exe(e), nom_exe)),
            Sorte::Explorateur { .. } => v.classe == CLASSE_EXPLORATEUR,
        }
    }
}

/// Sonde les fenêtres jusqu'à en avoir au moins `besoin` neuves pour l'unité, avec un relevé inchangé
/// d'un sondage à l'autre (un écran d'accueil fugace est ainsi écarté), ou jusqu'à l'échéance de
/// l'unité. Rend les fenêtres neuves dans leur ordre d'apparition (titres du dernier relevé).
fn attendre_neuves<S: Systeme>(
    sys: &mut S,
    u: &Unite,
    reclames: &HashSet<isize>,
    besoin: usize,
    sondage: Duration,
) -> Vec<FenetreVue> {
    let pas = sondage.max(Duration::from_millis(1));
    let mut vues: Vec<FenetreVue> = Vec::new();
    let mut precedent: Option<Vec<isize>> = None;
    loop {
        let courantes: Vec<FenetreVue> = sys
            .fenetres()
            .into_iter()
            .filter(|v| u.admet(v, reclames))
            .collect();
        // Les fenêtres déjà vues gardent leur rang (titre rafraîchi), les nouvelles suivent.
        let mut suite: Vec<FenetreVue> = vues
            .iter()
            .filter_map(|a| courantes.iter().find(|c| c.hwnd == a.hwnd).cloned())
            .collect();
        for c in courantes {
            if !suite.iter().any(|s| s.hwnd == c.hwnd) {
                suite.push(c);
            }
        }
        let cles: Vec<isize> = suite.iter().map(|v| v.hwnd).collect();
        let stable = precedent.as_ref() == Some(&cles);
        vues = suite;
        let maintenant = sys.ecoule();
        if (vues.len() >= besoin && stable) || maintenant >= u.limite {
            return vues;
        }
        precedent = Some(cles);
        sys.attendre(pas.min(u.limite - maintenant));
    }
}

/// Titre attendu de la fenêtre rouverte : le titre sauvegardé ; pour l'Explorateur, le dernier
/// composant du dossier (titre d'une fenêtre neuve sur ce dossier).
fn titre_attendu(f: &FenetreSauvee) -> String {
    match &f.genre {
        Genre::Explorateur {
            dossier: Some(dossier),
        } => crate::chemins::nom_court(dossier),
        _ => f.titre.clone(),
    }
}

/// Apparie des titres attendus aux titres de fenêtres neuves : titre égal (casse ignorée), puis titre
/// le plus proche (distance d'édition rapportée à la longueur), puis ordre. Rend, pour chaque titre
/// attendu, l'indice de la fenêtre choisie (`None` s'il n'en reste plus).
fn apparier(attendus: &[String], neuves: &[&str]) -> Vec<Option<usize>> {
    let a: Vec<String> = attendus.iter().map(|t| t.to_lowercase()).collect();
    let b: Vec<String> = neuves.iter().map(|t| t.to_lowercase()).collect();
    let mut choix: Vec<Option<usize>> = vec![None; a.len()];
    let mut prise = vec![false; b.len()];
    // 1. Titre égal.
    for (i, ta) in a.iter().enumerate() {
        if let Some(j) = (0..b.len()).find(|&j| !prise[j] && b[j] == *ta) {
            choix[i] = Some(j);
            prise[j] = true;
        }
    }
    // 2. Titre le plus proche : (distance, longueur, i, j), distance relative croissante.
    let mut paires: Vec<(usize, usize, usize, usize)> = Vec::new();
    for (i, ta) in a.iter().enumerate() {
        if choix[i].is_some() {
            continue;
        }
        for (j, tb) in b.iter().enumerate() {
            if prise[j] {
                continue;
            }
            let longueur = ta.chars().count().max(tb.chars().count());
            let dist = distance(ta, tb);
            if dist < longueur {
                paires.push((dist, longueur, i, j));
            }
        }
    }
    paires.sort_by(|x, y| {
        (x.0 * y.1)
            .cmp(&(y.0 * x.1))
            .then(x.2.cmp(&y.2))
            .then(x.3.cmp(&y.3))
    });
    for (_, _, i, j) in paires {
        if choix[i].is_none() && !prise[j] {
            choix[i] = Some(j);
            prise[j] = true;
        }
    }
    // 3. Ordre.
    let mut libres = (0..b.len())
        .filter(|&j| !prise[j])
        .collect::<Vec<_>>()
        .into_iter();
    for c in choix.iter_mut().filter(|c| c.is_none()) {
        *c = libres.next();
    }
    choix
}

/// Distance d'édition (Levenshtein) entre deux textes, en caractères.
fn distance(a: &str, b: &str) -> usize {
    let b: Vec<char> = b.chars().collect();
    let mut ligne: Vec<usize> = (0..=b.len()).collect();
    for (i, ca) in a.chars().enumerate() {
        let mut diagonale = ligne[0];
        ligne[0] = i + 1;
        for (j, cb) in b.iter().enumerate() {
            let haut = ligne[j + 1];
            ligne[j + 1] = if ca == *cb {
                diagonale
            } else {
                1 + diagonale.min(haut).min(ligne[j])
            };
            diagonale = haut;
        }
    }
    ligne[b.len()]
}

fn placer_avec_reprises<S: Systeme>(
    sys: &mut S,
    hwnd: isize,
    p: &Placement,
    d: &Delais,
    echeance: Duration,
) -> Issue {
    let mut raison = String::new();
    for essai in 1..=ESSAIS_PLACEMENT {
        match sys.placer(hwnd, p) {
            Ok(()) => return Issue::Restauree,
            Err(e) => raison = e,
        }
        if essai == ESSAIS_PLACEMENT || sys.ecoule() >= echeance {
            break;
        }
        sys.attendre(d.sondage);
    }
    Issue::RouverteNonPlacee(raison)
}

/// Noms d'exe égaux, casse ignorée.
fn meme_nom(a: &str, b: &str) -> bool {
    a.to_lowercase() == b.to_lowercase()
}

/// Erreur de lancement réduite à son code (jamais de chemin ni d'argument).
fn code_erreur(e: &io::Error) -> String {
    match e.raw_os_error() {
        Some(c) => format!("code {c}"),
        None => format!("{:?}", e.kind()),
    }
}

#[cfg(windows)]
mod win {
    use super::{Affichage, separer_ligne};
    use crate::bureau::{Placement, Rect};
    use std::io;
    use std::path::Path;
    use windows_sys::Win32::Foundation::{GetLastError, HWND, POINT, RECT};
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT, DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2,
        SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        GetWindowPlacement, IsWindow, SW_SHOWMAXIMIZED, SW_SHOWMINNOACTIVE, SW_SHOWNOACTIVATE,
        SW_SHOWNORMAL, SetWindowPlacement, WINDOWPLACEMENT, WPF_RESTORETOMAXIMIZED,
    };

    pub fn lancer(exe: &str, ligne_commande: Option<&str>) -> io::Result<u32> {
        use std::os::windows::process::CommandExt;
        use std::process::{Command, Stdio};
        use windows_sys::Win32::System::Threading::CREATE_NEW_CONSOLE;

        let mut c = Command::new(exe);
        if let Some(ligne) = ligne_commande {
            let (_, reste) = separer_ligne(ligne);
            if !reste.is_empty() {
                // std place déjà une espace après l'exe (qu'il met entre guillemets).
                c.raw_arg(&reste);
            }
        }
        if let Some(dossier) = Path::new(exe)
            .parent()
            .filter(|d| !d.as_os_str().is_empty() && d.is_dir())
        {
            c.current_dir(dossier);
        }
        c.creation_flags(CREATE_NEW_CONSOLE);
        if entrees_sorties_presentes() {
            c.stdin(Stdio::null())
                .stdout(Stdio::null())
                .stderr(Stdio::null());
        }
        // Pas d'attente : l'appli relancée vit sa vie (le handle du processus est seulement refermé).
        Ok(c.spawn()?.id())
    }

    /// Le processus a-t-il au moins une entrée-sortie standard (console attachée, tube, fichier) ?
    /// Sans aucune, `std` ne transmet rien à l'enfant (comportement par défaut de Windows).
    fn entrees_sorties_presentes() -> bool {
        use windows_sys::Win32::Foundation::INVALID_HANDLE_VALUE;
        use windows_sys::Win32::System::Console::{
            GetStdHandle, STD_ERROR_HANDLE, STD_INPUT_HANDLE, STD_OUTPUT_HANDLE,
        };
        [STD_INPUT_HANDLE, STD_OUTPUT_HANDLE, STD_ERROR_HANDLE]
            .into_iter()
            .any(|n| {
                // SAFETY : lecture du handle standard, sans effet.
                let h = unsafe { GetStdHandle(n) };
                !h.is_null() && h != INVALID_HANDLE_VALUE
            })
    }

    /// Contexte DPI « par écran » du fil courant, rétabli à la destruction.
    struct DpiParEcran(DPI_AWARENESS_CONTEXT);

    impl DpiParEcran {
        fn activer() -> DpiParEcran {
            // SAFETY : constante documentée ; rend le contexte précédent (nul si refus).
            DpiParEcran(unsafe {
                SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2)
            })
        }
    }

    impl Drop for DpiParEcran {
        fn drop(&mut self) {
            if !self.0.is_null() {
                // SAFETY : contexte rendu par l'appel précédent sur ce même fil.
                unsafe {
                    SetThreadDpiAwarenessContext(self.0);
                }
            }
        }
    }

    pub fn placer(hwnd: isize, p: &Placement) -> Result<(), String> {
        let h = hwnd as HWND;
        let _dpi = DpiParEcran::activer();
        // SAFETY : IsWindow accepte n'importe quelle valeur de handle.
        if unsafe { IsWindow(h) } == 0 {
            return Err("fenêtre disparue".into());
        }
        let voulu = Affichage::de(p.show_cmd);
        match voulu {
            Affichage::Normale => poser(h, p, SW_SHOWNORMAL as u32, 0)?,
            Affichage::Agrandie => {
                poser(h, p, SW_SHOWNOACTIVATE as u32, 0)?;
                poser(h, p, SW_SHOWMAXIMIZED as u32, 0)?;
            }
            Affichage::Reduite => {
                poser(h, p, SW_SHOWNOACTIVATE as u32, 0)?;
                poser(
                    h,
                    p,
                    SW_SHOWMINNOACTIVE as u32,
                    p.drapeaux & WPF_RESTORETOMAXIMIZED,
                )?;
            }
        }
        let lu = lire(h)?;
        let r = vers_rect(lu.rcNormalPosition);
        if Affichage::de(lu.showCmd) != voulu || r != p.normal {
            return Err(format!(
                "placement relu différent (état {}, rectangle {},{},{},{})",
                lu.showCmd, r.gauche, r.haut, r.droite, r.bas
            ));
        }
        Ok(())
    }

    fn poser(h: HWND, p: &Placement, show_cmd: u32, drapeaux: u32) -> Result<(), String> {
        let wp = WINDOWPLACEMENT {
            length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
            flags: drapeaux,
            showCmd: show_cmd,
            ptMinPosition: POINT {
                x: p.min.0,
                y: p.min.1,
            },
            ptMaxPosition: POINT {
                x: p.max.0,
                y: p.max.1,
            },
            rcNormalPosition: RECT {
                left: p.normal.gauche,
                top: p.normal.haut,
                right: p.normal.droite,
                bottom: p.normal.bas,
            },
        };
        // SAFETY : structure initialisée avec sa taille, vivante pendant l'appel.
        if unsafe { SetWindowPlacement(h, &wp) } == 0 {
            // SAFETY : lecture de l'erreur du fil, juste après l'échec.
            let code = unsafe { GetLastError() };
            return Err(format!("SetWindowPlacement refusé (code {code})"));
        }
        Ok(())
    }

    /// Placement actuel de la fenêtre (`GetWindowPlacement`), dans le contexte DPI du fil.
    pub(super) fn lire(h: HWND) -> Result<WINDOWPLACEMENT, String> {
        // SAFETY : structure nulle valide pour ce type C ; la taille est renseignée avant l'appel.
        let mut wp: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
        wp.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
        // SAFETY : `wp` vit pendant l'appel et porte sa taille.
        if unsafe { GetWindowPlacement(h, &mut wp) } == 0 {
            // SAFETY : lecture de l'erreur du fil, juste après l'échec.
            let code = unsafe { GetLastError() };
            return Err(format!("GetWindowPlacement refusé (code {code})"));
        }
        Ok(wp)
    }

    pub(super) fn vers_rect(r: RECT) -> Rect {
        Rect {
            gauche: r.left,
            haut: r.top,
            droite: r.right,
            bas: r.bottom,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bureau::Rect;

    // ---------- Double du système ----------

    /// Fenêtres programmées par une relance : (délai d'apparition, durée de vie, fenêtre).
    type Programme = Vec<(Duration, Option<Duration>, FenetreVue)>;

    #[derive(Default)]
    struct Faux {
        temps: Duration,
        /// (apparition, disparition, fenêtre)
        vues: Vec<(Duration, Option<Duration>, FenetreVue)>,
        /// Relances connues : clé = exe lancé ou dossier ouvert.
        programmes: Vec<(String, Programme)>,
        lancements: Vec<(String, Option<String>)>,
        explorateurs: Vec<String>,
        placements: Vec<(isize, Placement)>,
        refus: HashSet<isize>,
        releves: usize,
    }

    impl Faux {
        fn ouverte(&mut self, v: FenetreVue) {
            self.vues.push((Duration::ZERO, None, v));
        }

        fn programme(&mut self, cle: &str, p: Programme) {
            self.programmes.push((cle.to_string(), p));
        }

        fn declencher(&mut self, cle: &str) -> bool {
            let Some(pos) = self.programmes.iter().position(|(k, _)| k == cle) else {
                return false;
            };
            let (_, p) = self.programmes.remove(pos);
            for (delai, vie, v) in p {
                let a = self.temps + delai;
                self.vues.push((a, vie.map(|x| a + x), v));
            }
            true
        }

        fn ordre_places(&self) -> Vec<isize> {
            self.placements.iter().map(|(h, _)| *h).collect()
        }
    }

    impl Systeme for Faux {
        fn fenetres(&mut self) -> Vec<FenetreVue> {
            self.releves += 1;
            let t = self.temps;
            self.vues
                .iter()
                .filter(|(a, f, _)| *a <= t && f.is_none_or(|f| t < f))
                .map(|(_, _, v)| v.clone())
                .collect()
        }

        fn lancer(&mut self, exe: &str, ligne_commande: Option<&str>) -> io::Result<u32> {
            self.lancements
                .push((exe.to_string(), ligne_commande.map(str::to_string)));
            if self.declencher(exe) {
                Ok(4000 + self.lancements.len() as u32)
            } else {
                Err(io::Error::from_raw_os_error(2))
            }
        }

        fn ouvrir_explorateur(&mut self, dossier: &str) -> io::Result<()> {
            self.explorateurs.push(dossier.to_string());
            if self.declencher(dossier) {
                Ok(())
            } else {
                Err(io::Error::from_raw_os_error(2))
            }
        }

        fn placer(&mut self, hwnd: isize, p: &Placement) -> Result<(), String> {
            self.placements.push((hwnd, *p));
            let present = self.fenetres().iter().any(|v| v.hwnd == hwnd);
            if !present {
                Err("fenêtre disparue".into())
            } else if self.refus.contains(&hwnd) {
                Err("SetWindowPlacement refusé (code 5)".into())
            } else {
                Ok(())
            }
        }

        fn attendre(&mut self, d: Duration) {
            self.temps += d;
        }

        fn ecoule(&self) -> Duration {
            self.temps
        }
    }

    // ---------- Fabriques ----------

    fn vue(hwnd: isize, pid: u32, exe: &str, titre: &str, classe: &str) -> FenetreVue {
        FenetreVue {
            hwnd,
            pid,
            exe: Some(exe.to_string()),
            titre: titre.to_string(),
            classe: classe.to_string(),
        }
    }

    /// Placement reconnaissable par son rang Z.
    fn placement(z: u32) -> Placement {
        let z = z as i32;
        Placement {
            show_cmd: 1,
            drapeaux: 0,
            min: (-1, -1),
            max: (-1, -1),
            normal: Rect {
                gauche: 10 * z,
                haut: 20 * z,
                droite: 10 * z + 800,
                bas: 20 * z + 600,
            },
        }
    }

    fn appli(pid: u32, exe: &str, titre: &str, z: u32) -> FenetreSauvee {
        FenetreSauvee {
            hwnd: 0x9000 + z as isize,
            pid,
            exe: exe.to_string(),
            ligne_commande: Some(format!("\"{exe}\" --secret-arg")),
            aumid: None,
            titre: titre.to_string(),
            classe: "Classe".into(),
            placement: placement(z),
            ordre_z: z,
            genre: Genre::Appli,
        }
    }

    fn explorateur(dossier: Option<&str>, titre: &str, z: u32) -> FenetreSauvee {
        FenetreSauvee {
            hwnd: 0x9000 + z as isize,
            pid: 777,
            exe: r"C:\Windows\explorer.exe".into(),
            ligne_commande: Some(r"C:\Windows\Explorer.EXE".into()),
            aumid: None,
            titre: titre.to_string(),
            classe: CLASSE_EXPLORATEUR.into(),
            placement: placement(z),
            ordre_z: z,
            genre: Genre::Explorateur {
                dossier: dossier.map(str::to_string),
            },
        }
    }

    fn etat(fenetres: Vec<FenetreSauvee>) -> EtatBureau {
        let mut e = EtatBureau::vide("2026-12-14T18:00:00Z".into());
        e.fenetres = fenetres;
        e
    }

    fn secondes(s: u64) -> Duration {
        Duration::from_secs(s)
    }

    fn ms(m: u64) -> Duration {
        Duration::from_millis(m)
    }

    const A: &str = r"C:\Program Files\App\App.exe";

    // ---------- separer_ligne ----------

    #[test]
    fn separer_ligne_guillemets_et_espaces() {
        assert_eq!(
            separer_ligne(r#""C:\Program Files\App\app.exe" --x "a b" c"#),
            (
                r#""C:\Program Files\App\app.exe""#.into(),
                r#"--x "a b" c"#.into()
            )
        );
        // Sans guillemets.
        assert_eq!(
            separer_ligne(r"C:\Windows\notepad.exe C:\t\f.txt"),
            (r"C:\Windows\notepad.exe".into(), r"C:\t\f.txt".into())
        );
        // Guillemets au milieu du jeton (règle d'argv[0] des programmes C).
        assert_eq!(
            separer_ligne(r#"C:\"Program Files"\x.exe -a"#),
            (r#"C:\"Program Files"\x.exe"#.into(), "-a".into())
        );
        // Blancs de tête et séparateurs multiples (espaces, tabulations) ; reste rendu tel quel.
        assert_eq!(
            separer_ligne(" \t\"x.exe\" \t  a  b "),
            ("\"x.exe\"".into(), "a  b ".into())
        );
    }

    #[test]
    fn separer_ligne_sans_arguments() {
        assert_eq!(
            separer_ligne(r#""C:\a b\x.exe""#),
            (r#""C:\a b\x.exe""#.into(), String::new())
        );
        assert_eq!(separer_ligne("x.exe"), ("x.exe".into(), String::new()));
        assert_eq!(separer_ligne("x.exe   "), ("x.exe".into(), String::new()));
        assert_eq!(separer_ligne(""), (String::new(), String::new()));
        // Guillemet non fermé : toute la ligne.
        assert_eq!(
            separer_ligne(r#""C:\a b\x.exe -y"#),
            (r#""C:\a b\x.exe -y"#.into(), String::new())
        );
    }

    // ---------- Appariement ----------

    #[test]
    fn apparier_egal_puis_proche_puis_ordre() {
        let attendus: Vec<String> = ["Doc1 - App", "Rapport.txt - App", "zzz"]
            .iter()
            .map(|s| s.to_string())
            .collect();
        // Égal (casse ignorée) pour le 1er, proche pour le 2e, ordre pour le 3e.
        let neuves = ["Sans titre", "Rapport (2).txt - App", "DOC1 - APP"];
        assert_eq!(
            apparier(&attendus, &neuves),
            vec![Some(2), Some(1), Some(0)]
        );
        // Plus de fenêtres attendues que de neuves : la plus proche l'emporte, les autres restent sans.
        assert_eq!(apparier(&attendus, &["x"]), vec![None, Some(0), None]);
        assert_eq!(distance("chat", "chats"), 1);
        assert_eq!(distance("", "abc"), 3);
        assert_eq!(distance("kitten", "sitting"), 3);
    }

    #[test]
    fn affichage_des_codes() {
        assert_eq!(Affichage::de(1), Affichage::Normale);
        assert_eq!(Affichage::de(3), Affichage::Agrandie);
        for c in [2, 6, 7, 11] {
            assert_eq!(Affichage::de(c), Affichage::Reduite);
        }
        assert_eq!(Affichage::de(0), Affichage::Normale);
    }

    // ---------- restaurer_applis ----------

    #[test]
    fn relance_et_placement_simple() {
        let mut sys = Faux::default();
        sys.programme(
            A,
            vec![(secondes(2), None, vue(100, 50, A, "Doc - App", "C"))],
        );
        let e = etat(vec![appli(10, A, "Doc - App", 0)]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(
            sys.lancements,
            vec![(A.to_string(), Some(format!("\"{A}\" --secret-arg")))]
        );
        assert_eq!(sys.placements, vec![(100, placement(0))]);
        assert_eq!(
            r,
            vec![ResultatFenetre {
                exe: "App.exe".into(),
                issue: Issue::Restauree
            }]
        );
        // Attente bornée : fenêtre vue à 2 s, relevé stable un sondage plus tard.
        assert!(
            sys.temps >= secondes(2) && sys.temps <= ms(3000),
            "{:?}",
            sys.temps
        );
    }

    #[test]
    fn appli_a_deux_fenetres_un_seul_lancement() {
        let mut sys = Faux::default();
        // Les fenêtres neuves arrivent dans le désordre et par un autre processus (lanceur).
        sys.programme(
            A,
            vec![
                (secondes(1), None, vue(201, 60, A, "Doc2 - App", "C")),
                (secondes(3), None, vue(202, 60, A, "Doc1 - App", "C")),
            ],
        );
        let e = etat(vec![
            appli(10, A, "Doc1 - App", 0),
            appli(10, A, "Doc2 - App", 1),
        ]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(sys.lancements.len(), 1);
        // Doc2 (z = 1, plus bas) placé d'abord sur 201, puis Doc1 (z = 0) sur 202.
        assert_eq!(
            sys.placements,
            vec![(201, placement(1)), (202, placement(0))]
        );
        assert!(r.iter().all(|x| x.issue == Issue::Restauree));
    }

    #[test]
    fn deja_ouverte_pas_de_relance() {
        let mut sys = Faux::default();
        // Même nom d'exe (casse et chemin différents), même titre : appli lancée avec Windows.
        sys.ouverte(vue(300, 70, r"D:\Autre\APP.EXE", "Doc - App", "C"));
        // Même exe mais autre titre : ne compte pas.
        sys.ouverte(vue(301, 70, A, "Autre - App", "C"));
        sys.programme(
            A,
            vec![(secondes(1), None, vue(302, 71, A, "Doc - App", "C"))],
        );
        let e = etat(vec![appli(10, A, "Doc - App", 0)]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert!(sys.lancements.is_empty());
        assert_eq!(sys.placements, vec![(300, placement(0))]);
        assert_eq!(r[0].issue, Issue::Restauree);
    }

    #[test]
    fn titre_vide_jamais_pris_pour_deja_ouverte() {
        let mut sys = Faux::default();
        sys.ouverte(vue(300, 70, A, "", "C"));
        sys.programme(A, vec![(secondes(1), None, vue(302, 71, A, "", "C"))]);
        let e = etat(vec![appli(10, A, "", 0)]);
        restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(sys.lancements.len(), 1);
        assert_eq!(sys.ordre_places(), vec![302]);
    }

    #[test]
    fn fenetre_jamais_apparue() {
        let mut sys = Faux::default();
        sys.programme(A, vec![]);
        // Une fenêtre d'un autre exe et une fenêtre déjà là ne sont pas prises.
        sys.ouverte(vue(400, 80, A, "Vieille", "C"));
        sys.vues.push((
            secondes(1),
            None,
            vue(401, 81, r"C:\x\Autre.exe", "Doc", "C"),
        ));
        let e = etat(vec![appli(10, A, "Doc", 0)]);
        let d = Delais::default();
        let r = restaurer_applis(&mut sys, &e, &d);
        assert_eq!(
            r[0].issue,
            Issue::NonRestauree("fenêtre neuve non apparue".into())
        );
        assert!(sys.placements.is_empty());
        // Attente bornée par `fenetre_neuve`, pas au-delà.
        assert_eq!(sys.temps, d.fenetre_neuve);
    }

    #[test]
    fn aumid_relance_par_le_shell() {
        let notepad = r"C:\Program Files\WindowsApps\Microsoft.WindowsNotepad_11.2609.11.0_x64__8wekyb3d8bbwe\Notepad\Notepad.exe";
        let aumid = "Microsoft.WindowsNotepad_8wekyb3d8bbwe!App";
        let mut f = appli(10, notepad, "f.txt - Bloc-notes", 0);
        f.aumid = Some(aumid.into());
        let mut sys = Faux::default();
        sys.programme(
            "explorer.exe",
            vec![
                // Le lanceur (explorer.exe) n'est pas une fenêtre de l'appli.
                (
                    ms(100),
                    Some(ms(300)),
                    vue(500, 90, r"C:\Windows\explorer.exe", "", "X"),
                ),
                (
                    secondes(1),
                    None,
                    vue(501, 91, notepad, "f.txt - Bloc-notes", "Notepad"),
                ),
            ],
        );
        let r = restaurer_applis(&mut sys, &etat(vec![f]), &Delais::default());
        assert_eq!(
            sys.lancements,
            vec![(
                "explorer.exe".to_string(),
                Some(format!("explorer.exe shell:AppsFolder\\{aumid}"))
            )]
        );
        assert_eq!(sys.ordre_places(), vec![501]);
        assert_eq!(r[0].exe, "Notepad.exe");
        assert_eq!(r[0].issue, Issue::Restauree);
    }

    #[test]
    fn explorateur_par_dossier() {
        let mut sys = Faux::default();
        // Fenêtre de l'Explorateur déjà ouverte sur un autre dossier : jamais prise.
        sys.ouverte(vue(
            600,
            777,
            r"C:\Windows\explorer.exe",
            "Documents",
            CLASSE_EXPLORATEUR,
        ));
        sys.programme(
            r"D:\Projets\sd",
            vec![
                // Autre fenêtre neuve de l'Explorateur (titre différent) et fenêtre d'une autre classe.
                (
                    ms(200),
                    None,
                    vue(
                        601,
                        777,
                        r"C:\Windows\explorer.exe",
                        "Ce PC",
                        CLASSE_EXPLORATEUR,
                    ),
                ),
                (
                    ms(200),
                    None,
                    vue(602, 777, r"C:\Windows\explorer.exe", "sd", "Shell_TrayWnd"),
                ),
                (
                    ms(400),
                    None,
                    vue(
                        603,
                        777,
                        r"C:\Windows\explorer.exe",
                        "sd",
                        CLASSE_EXPLORATEUR,
                    ),
                ),
            ],
        );
        let e = etat(vec![
            explorateur(Some(r"D:\Projets\sd"), "sd", 0),
            explorateur(None, "Inconnu", 1),
        ]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(sys.explorateurs, vec![r"D:\Projets\sd".to_string()]);
        assert!(sys.lancements.is_empty());
        assert_eq!(sys.ordre_places(), vec![603]);
        // Résultats du bas de l'ordre Z vers le haut : z = 1 (dossier inconnu), puis z = 0.
        assert_eq!(
            r,
            vec![
                ResultatFenetre {
                    exe: "explorer.exe".into(),
                    issue: Issue::NonRestauree("dossier inconnu".into())
                },
                ResultatFenetre {
                    exe: "explorer.exe".into(),
                    issue: Issue::Restauree
                },
            ]
        );
    }

    #[test]
    fn explorateur_sans_fenetre_neuve() {
        // Dossier rouvert en onglet d'une fenêtre existante : aucune fenêtre neuve.
        let mut sys = Faux::default();
        sys.programme(r"D:\p", vec![]);
        let r = restaurer_applis(
            &mut sys,
            &etat(vec![explorateur(Some(r"D:\p"), "p", 0)]),
            &Delais::default(),
        );
        assert_eq!(
            r[0].issue,
            Issue::NonRestauree("fenêtre neuve non apparue".into())
        );
    }

    #[test]
    fn ordre_z_le_dessus_place_en_dernier() {
        const B: &str = r"C:\B\b.exe";
        let mut sys = Faux::default();
        sys.programme(
            A,
            vec![
                (ms(100), None, vue(700, 1, A, "A-haut", "C")),
                (ms(100), None, vue(705, 1, A, "A-bas", "C")),
            ],
        );
        sys.programme(B, vec![(ms(100), None, vue(703, 2, B, "B", "C"))]);
        // A a des fenêtres aux rangs 0 et 5, B au rang 3 ; ordre de l'instantané quelconque.
        let e = etat(vec![
            appli(20, B, "B", 3),
            appli(10, A, "A-haut", 0),
            appli(10, A, "A-bas", 5),
        ]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(sys.ordre_places(), vec![705, 703, 700]);
        assert_eq!(
            sys.placements.iter().map(|(_, p)| *p).collect::<Vec<_>>(),
            vec![placement(5), placement(3), placement(0)]
        );
        // L'unité qui porte la fenêtre du dessus (A) est relancée en dernier.
        assert_eq!(
            sys.lancements
                .iter()
                .map(|(x, _)| x.as_str())
                .collect::<Vec<_>>(),
            vec![B, A]
        );
        assert_eq!(
            r.iter().map(|x| x.exe.as_str()).collect::<Vec<_>>(),
            vec!["App.exe", "b.exe", "App.exe"]
        );
    }

    #[test]
    fn delai_total_respecte() {
        const B: &str = r"C:\B\b.exe";
        const C: &str = r"C:\C\c.exe";
        let mut sys = Faux::default();
        sys.programme(A, vec![]);
        sys.programme(B, vec![]);
        sys.programme(C, vec![]);
        let e = etat(vec![
            appli(1, A, "a", 2),
            appli(2, B, "b", 1),
            appli(3, C, "c", 0),
        ]);
        let d = Delais {
            fenetre_neuve: secondes(30),
            sondage: ms(500),
            total: secondes(40),
        };
        let r = restaurer_applis(&mut sys, &e, &d);
        // A attend 30 s ; B est coupé à 40 s ; C n'est jamais relancé.
        assert_eq!(sys.lancements.len(), 2);
        assert_eq!(
            r.iter().map(|x| x.issue.clone()).collect::<Vec<_>>(),
            vec![
                Issue::NonRestauree("fenêtre neuve non apparue".into()),
                Issue::NonRestauree(DELAI_TOTAL_DEPASSE.into()),
                Issue::NonRestauree(DELAI_TOTAL_DEPASSE.into()),
            ]
        );
        assert_eq!(sys.temps, d.total);
    }

    #[test]
    fn vscode_ignore_et_rien_a_faire() {
        let mut v = appli(10, r"C:\VS\Code.exe", "x - Visual Studio Code", 0);
        v.genre = Genre::VsCode {
            dossier: Some(r"D:\p".into()),
            sessions: vec![],
        };
        let mut sys = Faux::default();
        let r = restaurer_applis(&mut sys, &etat(vec![v]), &Delais::default());
        assert!(r.is_empty());
        assert!(sys.lancements.is_empty() && sys.placements.is_empty());
        assert_eq!(sys.releves, 0);
    }

    #[test]
    fn lancement_impossible_sans_chemin_ni_argument() {
        let mut sys = Faux::default();
        // Aucun programme connu : le double rend l'erreur système 2.
        let r = restaurer_applis(
            &mut sys,
            &etat(vec![appli(10, A, "Doc", 0)]),
            &Delais::default(),
        );
        assert_eq!(
            r,
            vec![ResultatFenetre {
                exe: "App.exe".into(),
                issue: Issue::NonRestauree("lancement impossible (code 2)".into())
            }]
        );
        let texte = format!("{r:?}");
        assert!(
            !texte.contains("Program Files") && !texte.contains("secret") && !texte.contains("Doc")
        );
    }

    #[test]
    fn placement_refuse_apres_reprises() {
        let mut sys = Faux::default();
        sys.programme(A, vec![(ms(100), None, vue(800, 1, A, "Doc", "C"))]);
        sys.refus.insert(800);
        let r = restaurer_applis(
            &mut sys,
            &etat(vec![appli(10, A, "Doc", 0)]),
            &Delais::default(),
        );
        assert_eq!(sys.placements.len(), ESSAIS_PLACEMENT as usize);
        assert_eq!(
            r[0].issue,
            Issue::RouverteNonPlacee("SetWindowPlacement refusé (code 5)".into())
        );
    }

    #[test]
    fn ecran_d_accueil_fugace_ecarte() {
        let mut sys = Faux::default();
        // Écran d'accueil visible 400 ms, puis la vraie fenêtre.
        sys.programme(
            A,
            vec![
                (
                    Duration::ZERO,
                    Some(ms(400)),
                    vue(900, 1, A, "App", "Splash"),
                ),
                (ms(300), None, vue(901, 1, A, "Doc - App", "C")),
            ],
        );
        let r = restaurer_applis(
            &mut sys,
            &etat(vec![appli(10, A, "Doc - App", 0)]),
            &Delais::default(),
        );
        assert_eq!(sys.ordre_places(), vec![901]);
        assert_eq!(r[0].issue, Issue::Restauree);
    }

    #[test]
    fn fenetre_disparue_remplacee_avant_placement() {
        const B: &str = r"C:\B\b.exe";
        let mut sys = Faux::default();
        // A : écran d'accueil durable (2 s), vraie fenêtre à 1,5 s ; B occupe ensuite le temps.
        sys.programme(
            A,
            vec![
                (
                    Duration::ZERO,
                    Some(secondes(2)),
                    vue(910, 1, A, "App", "Splash"),
                ),
                (ms(1500), None, vue(911, 1, A, "Doc - App", "C")),
            ],
        );
        sys.programme(B, vec![(secondes(2), None, vue(920, 2, B, "B", "C"))]);
        let e = etat(vec![appli(10, A, "Doc - App", 1), appli(20, B, "B", 0)]);
        let r = restaurer_applis(&mut sys, &e, &Delais::default());
        assert_eq!(sys.ordre_places(), vec![911, 920]);
        assert!(r.iter().all(|x| x.issue == Issue::Restauree));
    }

    #[test]
    fn delais_par_defaut() {
        let d = Delais::default();
        assert_eq!(d.fenetre_neuve, secondes(30));
        assert_eq!(d.sondage, ms(500));
        assert_eq!(d.total, secondes(300));
    }
}

/// Essais réels sur le poste, à la demande :
/// `cargo test --lib restauration::essai_reel -- --ignored --test-threads=1 --nocapture`.
/// Seulement sur un `msinfo32.exe` lancé pour l'occasion (programme classique, un seul processus,
/// fenêtre redimensionnable), refermé par son hwnd puis, au besoin, par le handle de son PID exact
/// ouvert dès le lancement. Rien n'est affiché que des nombres.
#[cfg(all(test, windows))]
mod essai_reel {
    use super::*;
    use crate::bureau::Rect;
    use std::time::Instant;
    use windows_sys::Win32::Foundation::{CloseHandle, HANDLE, HWND, LPARAM, WAIT_OBJECT_0};
    use windows_sys::Win32::System::Threading::{
        OpenProcess, PROCESS_SYNCHRONIZE, PROCESS_TERMINATE, TerminateProcess, WaitForSingleObject,
    };
    use windows_sys::Win32::UI::HiDpi::{
        DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2, SetThreadDpiAwarenessContext,
    };
    use windows_sys::Win32::UI::WindowsAndMessaging::{
        EnumWindows, GW_OWNER, GetWindow, GetWindowThreadProcessId, IsWindowVisible, PostMessageW,
        WM_CLOSE,
    };
    use windows_sys::core::BOOL;

    const MSINFO: &str = r"C:\Windows\System32\msinfo32.exe";

    /// Fenêtres de premier niveau visibles et sans propriétaire du processus `pid`.
    fn fenetres_du_pid(pid: u32) -> Vec<isize> {
        struct Quete {
            pid: u32,
            trouvees: Vec<isize>,
        }
        unsafe extern "system" fn rappel(h: HWND, l: LPARAM) -> BOOL {
            // SAFETY : `l` pointe sur la quête, vivante pendant tout EnumWindows.
            let q = unsafe { &mut *(l as *mut Quete) };
            let mut p = 0u32;
            // SAFETY : lectures sans effet sur un handle fourni par EnumWindows.
            unsafe {
                GetWindowThreadProcessId(h, &mut p);
                if p == q.pid && IsWindowVisible(h) != 0 && GetWindow(h, GW_OWNER).is_null() {
                    q.trouvees.push(h as isize);
                }
            }
            1
        }
        let mut q = Quete {
            pid,
            trouvees: Vec::new(),
        };
        // SAFETY : rappel et quête valides pendant tout l'appel.
        unsafe { EnumWindows(Some(rappel), &mut q as *mut Quete as LPARAM) };
        q.trouvees
    }

    /// Ce que l'essai a lancé : handle du processus pris dès le lancement (un PID réutilisé ensuite ne
    /// peut donc pas être visé), fenêtre à refermer.
    struct Lance {
        processus: HANDLE,
        pid: u32,
        hwnd: Option<isize>,
    }

    impl Lance {
        fn suivre(pid: u32) -> Lance {
            // SAFETY : processus que l'essai vient de lancer ; handle refermé au Drop.
            let processus = unsafe { OpenProcess(PROCESS_SYNCHRONIZE | PROCESS_TERMINATE, 0, pid) };
            Lance {
                processus,
                pid,
                hwnd: None,
            }
        }

        fn attendre_fin(&self, d: Duration) -> bool {
            // SAFETY : handle valide (vérifié non nul) tant que `self` vit.
            !self.processus.is_null()
                && unsafe { WaitForSingleObject(self.processus, d.as_millis() as u32) }
                    == WAIT_OBJECT_0
        }
    }

    impl Drop for Lance {
        fn drop(&mut self) {
            if let Some(h) = self.hwnd {
                // SAFETY : fenêtre du processus d'essai ; message sans pointeur.
                unsafe { PostMessageW(h as HWND, WM_CLOSE, 0, 0) };
            }
            if self.processus.is_null() {
                return;
            }
            if !self.attendre_fin(Duration::from_secs(10)) {
                // SAFETY : handle du processus lancé par l'essai, ouvert avec PROCESS_TERMINATE.
                unsafe { TerminateProcess(self.processus, 1) };
                eprintln!("essai : PID {} arrêté (pas refermé à temps)", self.pid);
            }
            // SAFETY : handle ouvert par `suivre`, refermé une seule fois.
            unsafe { CloseHandle(self.processus) };
        }
    }

    #[test]
    #[ignore = "essai réel : lance msinfo32.exe, le place, relit, puis le referme"]
    fn placer_et_lancer_en_vrai() {
        // SAFETY : contexte DPI du seul fil de l'essai (pixels physiques, comme la capture).
        unsafe { SetThreadDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2) };
        let pid = lancer(MSINFO, Some(&format!("\"{MSINFO}\""))).expect("lancement");
        let mut lance = Lance::suivre(pid);
        assert!(!lance.processus.is_null(), "processus {pid} déjà terminé");
        let debut = Instant::now();
        let hwnd = loop {
            if let Some(&h) = fenetres_du_pid(pid).first() {
                break h;
            }
            assert!(
                debut.elapsed() < Duration::from_secs(30),
                "aucune fenêtre pour le PID {pid}"
            );
            std::thread::sleep(Duration::from_millis(250));
        };
        lance.hwnd = Some(hwnd);
        eprintln!(
            "essai : PID {pid}, fenêtre vue après {} ms",
            debut.elapsed().as_millis()
        );
        // L'appli finit sa propre mise en place.
        std::thread::sleep(Duration::from_secs(1));
        let etapes = [
            (
                1u32,
                Rect {
                    gauche: 100,
                    haut: 120,
                    droite: 900,
                    bas: 720,
                },
                1u32,
            ),
            (
                3,
                Rect {
                    gauche: 140,
                    haut: 160,
                    droite: 1000,
                    bas: 800,
                },
                3,
            ),
            (
                2,
                Rect {
                    gauche: 180,
                    haut: 200,
                    droite: 980,
                    bas: 760,
                },
                2,
            ),
            (
                1,
                Rect {
                    gauche: 120,
                    haut: 140,
                    droite: 940,
                    bas: 760,
                },
                1,
            ),
        ];
        for (show_cmd, normal, attendu) in etapes {
            let p = Placement {
                show_cmd,
                drapeaux: 0,
                min: (-1, -1),
                max: (-1, -1),
                normal,
            };
            placer(hwnd, &p).unwrap_or_else(|e| panic!("placer (état {show_cmd}) : {e}"));
            let lu = win::lire(hwnd as HWND).expect("relecture");
            let r = win::vers_rect(lu.rcNormalPosition);
            eprintln!(
                "essai : demandé état {show_cmd} {:?} ; relu état {} {:?}",
                normal, lu.showCmd, r
            );
            assert_eq!((lu.showCmd, r), (attendu, normal));
        }
    }

    #[test]
    #[ignore = "essai réel : msinfo32 /report écrit dans le dossier d'essai (chemin à espaces)"]
    fn lancer_passe_le_reste_tel_quel() {
        let base = std::env::temp_dir().join("sd-P1.4");
        let dossier = base.join("dossier essai");
        std::fs::create_dir_all(&dossier).expect("dossier d'essai");
        let rapport = dossier.join("rapport msinfo.txt");
        // Premier jeton différent de l'exe lancé : seul le reste doit être transmis, tel quel.
        let ligne = format!(
            "msinfo32.exe   /report \"{}\" /categories +SystemSummary",
            rapport.display()
        );
        let pid = lancer(MSINFO, Some(&ligne)).expect("lancement");
        let lance = Lance::suivre(pid);
        let fini = lance.attendre_fin(Duration::from_secs(120));
        drop(lance);
        let taille = std::fs::metadata(&rapport).map(|m| m.len()).unwrap_or(0);
        eprintln!("essai : PID {pid}, fini {fini}, rapport de {taille} octets");
        // Ménage par chemins exacts (le rapport décrit le poste : jamais affiché).
        let _ = std::fs::remove_file(&rapport);
        let _ = std::fs::remove_dir(&dossier);
        let _ = std::fs::remove_dir(&base);
        assert!(fini, "msinfo32 /report n'a pas fini");
        assert!(taille > 0, "rapport absent : arguments mal transmis");
    }
}
