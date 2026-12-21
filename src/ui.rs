//! Interface egui (français, thèmes clair et sombre, clavier, animations). Rien de résident : la fenêtre
//! fermée, le processus s'arrête. Le travail (lecture, actions) se fait sur des fils séparés ; l'interface
//! ne fait qu'afficher la dernière vue et envoyer des commandes.
//!
//! Disposition : barre d'outils (recherche, filtres, tri, réglages) ; à gauche les projets ; à droite
//! l'en-tête du projet, la liste des sessions et la carte de détail de la session choisie ; barre d'état ;
//! notifications animées en bas à droite.

use crate::apparence::{self, Palette, melange, police, police_forte};
use crate::catalogue::{EtatSession, Reglages};
use crate::compagnon::Verdict;
use crate::composants::{self as c, Genre};
use crate::config::Sources;
use crate::decouverte::{Fenetre, Presence, ProjetVue, SessionVue, Vue};
use crate::fermeture::{self, IssueFermeture};
use crate::filtre::{self, FiltreEtat, Recherche, Tri};
use crate::icones::{self, Icone};
use crate::journal::Entree;
use crate::moteur::{self, Moteur};
use crate::reprise::Issue;
use chrono::{DateTime, Local, Timelike, Utc};
use eframe::egui::{
    self, Align, Align2, Color32, Id, Key, Layout, Modifiers, Pos2, Rect, RichText, Sense, Shape,
    Stroke, StrokeKind, Vec2,
};
use std::collections::{HashMap, HashSet};
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{self, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// Titre de la fenêtre (retrouvée par ce titre au relancement).
const TITRE: &str = "Session Dock";
/// Période d'actualisation de l'état vivant.
const PERIODE: Duration = Duration::from_secs(3);
/// Hauteur d'une ligne de session (constante : défilement par lignes visibles seulement).
const LIGNE: f32 = 40.0;
/// Largeur de la colonne « Reprendre » (les boutons ne bougent pas d'une ligne à l'autre).
const COLONNE_ACTION: f32 = 116.0;
/// Deux boutons à logo (VS Code, Zed) dans la colonne « Reprendre ».
const ECART_BOUTONS: f32 = 6.0;
const LARGEUR_BOUTON: f32 = (COLONNE_ACTION - ECART_BOUTONS) / 2.0;
/// Colonnes « Activité » et « État » du tableau des sessions.
const COL_ACTIVITE: f32 = 116.0;
const COL_ETAT: f32 = 178.0;

/// Abscisses des colonnes du tableau des sessions, pour l'en-tête et chaque ligne.
struct Colonnes {
    titre: f32,
    activite: f32,
    etat: f32,
    action: f32,
}

impl Colonnes {
    fn de(r: Rect) -> Colonnes {
        let action = r.right() - 8.0 - COLONNE_ACTION;
        let etat = action - 10.0 - COL_ETAT;
        let activite = etat - 8.0 - COL_ACTIVITE;
        Colonnes {
            titre: r.left() + 46.0,
            activite,
            etat,
            action,
        }
    }
}

/// Éditeur où reprendre une session (un bouton à logo par éditeur dans chaque ligne).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Editeur {
    VsCode,
    Zed,
}

#[derive(Debug, Clone)]
pub enum Commande {
    Actualiser,
    Ouvrir(String),
    OuvrirZed(String),
    Reprendre {
        session_id: String,
        dossier: String,
    },
    /// Dossier de la session ouvert dans Zed ; `titre` sert à la marche à suivre affichée.
    ReprendreZed {
        session_id: String,
        dossier: String,
        titre: Option<String>,
    },
    Fermer(u32),
    FermerAuRepos,
    Exporter,
    Epingler(String, bool),
    Retirer(String, bool),
    Reglages(Reglages),
}

/// Ton d'une notification.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Ton {
    Succes,
    Erreur,
    Info,
}

#[derive(Debug, Clone)]
pub struct Toast {
    pub id: u64,
    pub ton: Ton,
    pub titre: String,
    pub texte: String,
    pub cree: Instant,
}

impl Toast {
    /// Durée d'affichage : plus longue pour une erreur, qu'on a le temps de lire.
    pub fn duree(&self) -> f32 {
        match self.ton {
            Ton::Erreur => 9.0,
            _ => 5.0,
        }
    }
}

#[derive(Default)]
pub struct Partage {
    pub vue: Option<Vue>,
    /// Dernière action (barre d'état).
    pub message: String,
    pub progression: Option<(usize, usize)>,
    /// Actions en cours (sessions, avec l'éditeur visé ; hôtes) : boutons désactivés.
    pub sessions_en_cours: HashMap<String, Editeur>,
    pub hotes_en_cours: HashSet<u32>,
    /// Notifications en cours d'affichage.
    pub toasts: Vec<Toast>,
    n_toasts: u64,
    /// Dernière issue de « Reprendre » par session (éditeur, réussie ?, quand) : coche ou croix
    /// passagère sur le bouton de cet éditeur.
    pub issues: HashMap<String, (Editeur, bool, Instant)>,
}

impl Partage {
    /// Notification et dernière action.
    pub fn annoncer(&mut self, ton: Ton, titre: &str, texte: &str) {
        self.n_toasts += 1;
        self.toasts.push(Toast {
            id: self.n_toasts,
            ton,
            titre: titre.into(),
            texte: texte.into(),
            cree: Instant::now(),
        });
        // au plus quatre à la fois : les plus anciennes partent
        let n = self.toasts.len();
        if n > 4 {
            self.toasts.drain(..n - 4);
        }
        self.message = if texte.is_empty() {
            titre.into()
        } else {
            format!("{titre} : {texte}")
        };
    }
}

/// Options d'affichage passées par la ligne de commande.
#[derive(Debug, Clone, Default)]
pub struct OptionsUi {
    pub theme: Option<String>,
    pub tout_afficher: bool,
    pub filtre: Option<String>,
    pub capture: Option<PathBuf>,
    pub taille: Option<(f32, f32)>,
    /// Famille de couleurs imposée (`cuivre`, `cobalt`, `jardin`, `graphite`).
    pub palette: Option<String>,
    /// Démarrage caché : icône seule dans la zone de notification (`--reduit`).
    pub reduit: bool,
    /// Menu des réglages ouvert d'office (captures).
    pub reglages_ouverts: bool,
    /// Démarrage avec Windows lu et écrit sous `HKCU\<base>\Run` au lieu de la vraie clé (tests, captures).
    pub cle_demarrage: Option<String>,
    /// Captures seulement : pointeur simulé à cette position (points), pour montrer un survol.
    pub pointeur: Option<(f32, f32)>,
    /// Captures seulement : clic simulé à cette position (ouvre un menu), le pointeur y reste.
    pub clic: Option<(f32, f32)>,
}

fn verrou<T>(m: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Fil de travail : actualise toutes les 3 s, exécute les commandes (actions longues sur leur propre fil).
fn travailleur(
    moteur: Arc<Mutex<Moteur>>,
    partage: Arc<Mutex<Partage>>,
    rx: Receiver<Commande>,
    tx: Sender<Commande>,
    ctx: egui::Context,
) {
    let actualiser = |moteur: &Arc<Mutex<Moteur>>| {
        let p2 = partage.clone();
        let c2 = ctx.clone();
        let vue = verrou(moteur).actualiser(&mut |n, t| {
            if t > 200 {
                verrou(&p2).progression = Some((n, t));
                c2.request_repaint();
            }
        });
        let mut p = verrou(&partage);
        p.progression = None;
        p.vue = Some(vue);
        drop(p);
        ctx.request_repaint();
    };
    actualiser(&moteur);
    loop {
        let cmd = match rx.recv_timeout(PERIODE) {
            Ok(c) => c,
            Err(mpsc::RecvTimeoutError::Timeout) => Commande::Actualiser,
            Err(mpsc::RecvTimeoutError::Disconnected) => return,
        };
        let annoncer = |ton: Ton, titre: &str, texte: &str| {
            verrou(&partage).annoncer(ton, titre, texte);
            ctx.request_repaint();
        };
        match cmd {
            Commande::Actualiser => actualiser(&moteur),
            Commande::Ouvrir(dossier) => {
                let sources = verrou(&moteur).sources.clone();
                let (m2, tx2, p2, c2) = (moteur.clone(), tx.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let r = moteur::ouvrir(&sources, &dossier);
                    let mut e =
                        Entree::nouvelle("ouvrir", if r.is_ok() { "ouvert" } else { "refus" });
                    e.dossier = Some(crate::chemins::normaliser(&dossier));
                    if let Err(m) = &r {
                        e.details = vec![m.clone()];
                    }
                    verrou(&m2).ecrire_journal(&e);
                    match r {
                        Ok(m) => {
                            verrou(&p2).annoncer(Ton::Succes, "Dossier ouvert dans VS Code", &m)
                        }
                        Err(m) => verrou(&p2).annoncer(Ton::Erreur, "Ouverture refusée", &m),
                    }
                    c2.request_repaint();
                    let _ = tx2.send(Commande::Actualiser);
                });
            }
            Commande::Reprendre {
                session_id,
                dossier,
            } => {
                {
                    let mut m = verrou(&moteur);
                    if !m.sessions_en_cours.insert(session_id.clone()) {
                        annoncer(
                            Ton::Info,
                            "Déjà en cours",
                            "une action est déjà en cours sur cette session",
                        );
                        continue;
                    }
                }
                {
                    let mut p = verrou(&partage);
                    p.sessions_en_cours
                        .insert(session_id.clone(), Editeur::VsCode);
                    p.message = format!("Reprise de {} en cours…", court_id(&session_id));
                }
                ctx.request_repaint();
                let (sources, delais) = {
                    let m = verrou(&moteur);
                    (m.sources.clone(), m.catalogue.reglages.delais_reprise())
                };
                let (m2, tx2, p2, c2) = (moteur.clone(), tx.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let r = moteur::reprendre(&sources, &session_id, &dossier, delais);
                    {
                        let mut m = verrou(&m2);
                        m.sessions_en_cours.remove(&session_id);
                        m.noter_reprise(&r);
                    }
                    let ok = matches!(r.issue, Issue::Verifiee | Issue::DejaOuverte);
                    let mut p = verrou(&p2);
                    p.sessions_en_cours.remove(&session_id);
                    p.issues
                        .insert(session_id.clone(), (Editeur::VsCode, ok, Instant::now()));
                    let titre = match (&r.issue, ok) {
                        (Issue::DejaOuverte, _) => "Session déjà ouverte",
                        (_, true) => "Session reprise dans VS Code",
                        (_, false) => "Reprise impossible",
                    };
                    p.annoncer(
                        if ok { Ton::Succes } else { Ton::Erreur },
                        titre,
                        &premiere_majuscule(&r.message()),
                    );
                    drop(p);
                    c2.request_repaint();
                    let _ = tx2.send(Commande::Actualiser);
                });
            }
            Commande::OuvrirZed(dossier) => {
                let sources = verrou(&moteur).sources.clone();
                let (m2, p2, c2) = (moteur.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    // vue courante : sessions vivantes de VS Code pour la synchro des fils de Zed
                    let vue = verrou(&p2).vue.clone();
                    let r = moteur::ouvrir_zed(&sources, &dossier, vue.as_ref());
                    let mut e =
                        Entree::nouvelle("ouvrir-zed", if r.is_ok() { "ouvert" } else { "refus" });
                    e.dossier = Some(crate::chemins::normaliser(&dossier));
                    if let Err(m) = &r {
                        e.details = vec![m.clone()];
                    }
                    verrou(&m2).ecrire_journal(&e);
                    match r {
                        Ok((m, s)) if s.a_signaler() => verrou(&p2).annoncer(
                            Ton::Info,
                            "Dossier ouvert dans Zed, conversations non synchronisées",
                            &format!("{m}. {}", premiere_majuscule(&s.message())),
                        ),
                        Ok((m, s)) => verrou(&p2).annoncer(
                            Ton::Succes,
                            "Dossier ouvert dans Zed",
                            &format!("{m}. {}", premiere_majuscule(&s.message())),
                        ),
                        Err(m) => verrou(&p2).annoncer(
                            Ton::Erreur,
                            "Ouverture dans Zed refusée",
                            &premiere_majuscule(&m),
                        ),
                    }
                    c2.request_repaint();
                });
            }
            Commande::ReprendreZed {
                session_id,
                dossier,
                titre,
            } => {
                if !verrou(&moteur).sessions_en_cours.insert(session_id.clone()) {
                    annoncer(
                        Ton::Info,
                        "Déjà en cours",
                        "une action est déjà en cours sur cette session",
                    );
                    continue;
                }
                {
                    let mut p = verrou(&partage);
                    p.sessions_en_cours.insert(session_id.clone(), Editeur::Zed);
                    p.message = format!("Ouverture de {} dans Zed…", court_id(&session_id));
                }
                ctx.request_repaint();
                let sources = verrou(&moteur).sources.clone();
                let (m2, tx2, p2, c2) = (moteur.clone(), tx.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    // vue courante : sessions vivantes de VS Code pour la synchro des fils de Zed
                    let vue = verrou(&p2).vue.clone();
                    let r = moteur::reprendre_zed(&sources, &session_id, &dossier, vue);
                    {
                        let mut m = verrou(&m2);
                        m.sessions_en_cours.remove(&session_id);
                        let mut e = Entree::nouvelle("reprendre-zed", r.issue.code());
                        e.session_id = Some(r.session_id.clone());
                        e.dossier = Some(r.dossier.clone());
                        e.details = vec![r.message()];
                        m.ecrire_journal(&e);
                    }
                    let mut p = verrou(&p2);
                    p.sessions_en_cours.remove(&session_id);
                    match &r.issue {
                        crate::zed::IssueZed::DossierOuvert => {
                            p.issues
                                .insert(session_id.clone(), (Editeur::Zed, true, Instant::now()));
                            let mut texte = crate::zed::marche_a_suivre(titre.as_deref());
                            if let Some(s) = &r.synchro {
                                texte = format!("{}. {texte}", premiere_majuscule(s));
                            }
                            p.annoncer(Ton::Succes, "Projet ouvert dans Zed", &texte);
                        }
                        // Zed a peut-être ouvert le dossier : ni coche ni croix, une information
                        crate::zed::IssueZed::NonVerifie(_) => p.annoncer(
                            Ton::Info,
                            "Ouverture dans Zed non confirmée",
                            &premiere_majuscule(&r.message()),
                        ),
                        _ => {
                            p.issues
                                .insert(session_id.clone(), (Editeur::Zed, false, Instant::now()));
                            p.annoncer(
                                Ton::Erreur,
                                "Reprise dans Zed impossible",
                                &premiere_majuscule(&r.message()),
                            );
                        }
                    }
                    drop(p);
                    c2.request_repaint();
                    let _ = tx2.send(Commande::Actualiser);
                });
            }
            Commande::Fermer(pid) => {
                {
                    let mut p = verrou(&partage);
                    p.hotes_en_cours.insert(pid);
                    p.message =
                        format!("Fermeture de la fenêtre (hôte {pid}) : demande au compagnon…");
                }
                ctx.request_repaint();
                let (m2, tx2, p2, c2) = (moteur.clone(), tx.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    let issue = moteur::fermer(&m2, pid);
                    let mut p = verrou(&p2);
                    p.hotes_en_cours.remove(&pid);
                    match issue {
                        IssueFermeture::Confirmee { .. } => p.annoncer(
                            Ton::Succes,
                            "Fenêtre fermée sans perte",
                            &premiere_majuscule(&issue.message()),
                        ),
                        _ => p.annoncer(
                            Ton::Erreur,
                            "Fenêtre non fermée",
                            &premiere_majuscule(&issue.message()),
                        ),
                    }
                    drop(p);
                    c2.request_repaint();
                    let _ = tx2.send(Commande::Actualiser);
                });
            }
            Commande::FermerAuRepos => {
                let auto = verrou(&moteur).catalogue.reglages.fermeture_automatique;
                if let Err(r) = fermeture::autoriser_groupe(auto) {
                    annoncer(
                        Ton::Erreur,
                        "Fermeture des fenêtres au repos refusée",
                        &r.to_string(),
                    );
                    continue;
                }
                let cibles: Vec<u32> = verrou(&partage)
                    .vue
                    .as_ref()
                    .map(|v| {
                        v.fenetres
                            .iter()
                            .filter(|f| f.peut_fermer())
                            .map(|f| f.pid_hote)
                            .collect()
                    })
                    .unwrap_or_default();
                let (m2, tx2, p2, c2) = (moteur.clone(), tx.clone(), partage.clone(), ctx.clone());
                std::thread::spawn(move || {
                    // une par une, chaque vérification attendue avant la suivante (protocole)
                    let mut bilan = Vec::new();
                    let mut toutes = true;
                    for pid in cibles {
                        let issue = moteur::fermer(&m2, pid);
                        let arret = !matches!(issue, IssueFermeture::Confirmee { .. });
                        bilan.push(format!("{pid} : {}", issue.code()));
                        if arret {
                            toutes = false;
                            break;
                        }
                    }
                    verrou(&p2).annoncer(
                        if toutes { Ton::Succes } else { Ton::Erreur },
                        "Fermeture des fenêtres au repos",
                        &if bilan.is_empty() {
                            "aucune fenêtre au repos".into()
                        } else {
                            bilan.join(", ")
                        },
                    );
                    c2.request_repaint();
                    let _ = tx2.send(Commande::Actualiser);
                });
            }
            Commande::Exporter => {
                let r = {
                    let m = verrou(&moteur);
                    let h = Utc::now().format("%Y%m%d-%H%M%S").to_string();
                    m.magasin.exporter(&m.catalogue, &h)
                };
                match r {
                    Ok(f) => annoncer(Ton::Succes, "Catalogue exporté", &f.display().to_string()),
                    Err(e) => annoncer(Ton::Erreur, "Export impossible", &e.to_string()),
                }
            }
            Commande::Epingler(cle, v) => {
                let mut m = verrou(&moteur);
                if let Some(p) = m.catalogue.projet_mut(&cle) {
                    p.epingle = v;
                }
                m.enregistrer();
                drop(m);
                annoncer(
                    Ton::Info,
                    if v {
                        "Projet épinglé"
                    } else {
                        "Projet désépinglé"
                    },
                    "",
                );
                actualiser(&moteur);
            }
            Commande::Retirer(cle, v) => {
                let mut m = verrou(&moteur);
                if let Some(p) = m.catalogue.projet_mut(&cle) {
                    p.masque = v;
                }
                m.enregistrer();
                drop(m);
                if v {
                    annoncer(
                        Ton::Info,
                        "Projet retiré de la liste",
                        "Réglages > Tout afficher pour le revoir",
                    );
                } else {
                    annoncer(Ton::Info, "Projet remis dans la liste", "");
                }
                actualiser(&moteur);
            }
            Commande::Reglages(r) => {
                let mut m = verrou(&moteur);
                m.catalogue.reglages = r;
                m.enregistrer();
            }
        }
    }
}

fn court_id(id: &str) -> &str {
    &id[..8.min(id.len())]
}

fn premiere_majuscule(s: &str) -> String {
    let mut c = s.chars();
    match c.next() {
        Some(p) => p.to_uppercase().chain(c).collect(),
        None => String::new(),
    }
}

pub struct Appli {
    /// Gardé pendant toute la vie de la fenêtre ; rendu à la fermeture.
    _verrou: Option<crate::catalogue::VerrouInstance>,
    partage: Arc<Mutex<Partage>>,
    tx: Sender<Commande>,
    recherche: String,
    selection: Option<String>,
    /// Déplacement au clavier : la ligne choisie défile jusqu'à être visible.
    defiler: bool,
    reglages: Reglages,
    options: OptionsUi,
    images: u64,
    capture_faite: Arc<AtomicBool>,
    capture_demandee: bool,
    focus_recherche: bool,
    a_propos: bool,
    /// Actualisation demandée à la main : icône qui tourne jusqu'à la vue suivante.
    actualisation: Option<(DateTime<Utc>, Instant)>,
    /// Changement de session choisie : fondu de la carte de détail.
    detail_depuis: Instant,
    bandeau_ferme: bool,
    logo: Option<egui::TextureHandle>,
    /// Icône de la zone de notification et handle de la fenêtre (Windows, hors capture).
    #[cfg(windows)]
    zone: Option<crate::zone_notification::Zone>,
    hwnd: Option<isize>,
    /// Choix « démarrer réduit », gardé pendant que le démarrage avec Windows est coupé.
    reduit_choisi: bool,
    /// Démarrage réduit en cours : la fenêtre voilée sera masquée après la première image.
    depart_cache: bool,
    donnees: PathBuf,
    /// CLI de Zed trouvée au lancement : bouton et entrée de menu « Zed » actifs.
    zed: bool,
}

fn theme_pref(t: &str) -> egui::ThemePreference {
    match t {
        "clair" => egui::ThemePreference::Light,
        "sombre" => egui::ThemePreference::Dark,
        _ => egui::ThemePreference::System,
    }
}

/// Dossier où reprendre une session : son `cwd`, sinon le dossier du projet.
fn dossier_session(pv: &ProjetVue, s: &SessionVue) -> String {
    s.s.cwd.clone().unwrap_or_else(|| pv.p.dossier.clone())
}

/// Bouton « en cours » de la colonne « Reprendre » : roue sur fond d'accent, à la place du bouton cliqué.
fn bouton_en_cours(ui: &mut egui::Ui) {
    let p = Palette::de(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(LARGEUR_BOUTON, 30.0), Sense::hover());
    ui.painter().rect(
        r,
        7.0,
        p.accent_doux,
        Stroke::new(1.0, p.accent.gamma_multiply(0.4)),
        StrokeKind::Inside,
    );
    let mut k = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(r)
            .layout(Layout::centered_and_justified(egui::Direction::LeftToRight)),
    );
    icones::roue(&mut k, 16.0, p.accent).on_hover_text("En cours…");
}

/// « il y a 5 min », « il y a 3 j »…
pub fn il_y_a(iso: Option<&str>, maintenant: DateTime<Utc>) -> String {
    let Some(d) = iso.and_then(|s| DateTime::parse_from_rfc3339(s).ok()) else {
        return String::new();
    };
    let s = maintenant
        .signed_duration_since(d.with_timezone(&Utc))
        .num_seconds()
        .max(0);
    match s {
        0..60 => "à l'instant".into(),
        60..3600 => format!("il y a {} min", s / 60),
        3600..86_400 => format!("il y a {} h", s / 3600),
        _ => format!("il y a {} j", s / 86_400),
    }
}

/// « 2027-12-03 » → « 3 déc. 2027 ».
pub fn date_fr(iso: &str) -> String {
    const MOIS: [&str; 12] = [
        "janv.", "févr.", "mars", "avr.", "mai", "juin", "juil.", "août", "sept.", "oct.", "nov.",
        "déc.",
    ];
    let mut it = iso.get(..10).unwrap_or("").split('-');
    match (
        it.next(),
        it.next().and_then(|m| m.parse::<usize>().ok()),
        it.next().and_then(|j| j.parse::<u32>().ok()),
    ) {
        (Some(a), Some(m @ 1..=12), Some(j)) => format!("{j} {} {a}", MOIS[m - 1]),
        _ => iso.to_string(),
    }
}

/// « Bonjour » le jour, « Bonsoir » à partir de 18 h et la nuit.
pub fn salutation(heure: u32) -> &'static str {
    if (5..18).contains(&heure) {
        "Bonjour"
    } else {
        "Bonsoir"
    }
}

/// Pluriel simple : « 1 session », « 3 sessions ».
fn n_mot(n: usize, mot: &str) -> String {
    if n > 1 {
        format!("{n} {mot}s")
    } else {
        format!("{n} {mot}")
    }
}

fn adoucir(t: f32) -> f32 {
    1.0 - (1.0 - t.clamp(0.0, 1.0)).powi(3)
}

impl Appli {
    pub fn nouvelle(
        cc: &eframe::CreationContext<'_>,
        sources: Sources,
        options: OptionsUi,
    ) -> Result<Appli, String> {
        let mut moteur = Moteur::ouvrir(sources);
        // Une seule instance de Session Dock (verrou par fichier) : une seconde reste en lecture seule.
        let verrou_instance = match crate::catalogue::VerrouInstance::prendre(
            &moteur.sources.donnees,
            &crate::processus::Instantane::prendre(),
        ) {
            Ok(v) => Some(v),
            Err(e) => {
                moteur.magasin.lecture_seule =
                    Some(format!("{e} : cette fenêtre est en lecture seule"));
                None
            }
        };
        let mut reglages = moteur.catalogue.reglages.clone();
        if let Some(t) = &options.theme {
            reglages.theme = t.clone();
        }
        if options.tout_afficher {
            reglages.tout_afficher = true;
        }
        if let Some(f) = &options.palette {
            reglages.palette = f.clone();
        }
        moteur.catalogue.reglages = reglages.clone();
        apparence::appliquer(&cc.egui_ctx, &reglages.palette);
        cc.egui_ctx.set_theme(theme_pref(&reglages.theme));
        let logo = apparence::icone_fenetre().map(|i| {
            cc.egui_ctx.load_texture(
                "logo",
                egui::ColorImage::from_rgba_unmultiplied(
                    [i.width as usize, i.height as usize],
                    &i.rgba,
                ),
                egui::TextureOptions::LINEAR,
            )
        });
        let donnees = moteur.sources.donnees.clone();
        let zed = moteur.sources.zed.is_some();
        #[cfg(windows)]
        let hwnd = if options.capture.is_none() {
            crate::zone_notification::hwnd(cc)
        } else {
            None
        };
        #[cfg(not(windows))]
        let hwnd: Option<isize> = None;
        #[cfg(windows)]
        let zone = hwnd.and_then(|h| {
            crate::zone_notification::creer(cc.egui_ctx.clone(), h, donnees.clone()).ok()
        });
        // démarrage réduit : voilée tout de suite, masquée après la 1re image (qu'eframe montre de
        // force) ; sans icône possible, la fenêtre s'ouvre normalement pour ne pas rester introuvable
        #[cfg(windows)]
        let depart_cache = match (options.reduit, &zone, hwnd) {
            (true, Some(_), Some(h)) => {
                crate::zone_notification::voiler(h, true);
                true
            }
            _ => false,
        };
        #[cfg(not(windows))]
        let depart_cache = false;
        #[cfg(windows)]
        let reduit_choisi = crate::demarrage::lire(&cles_demarrage(&options))
            .map(|d| d.reduit)
            .unwrap_or(false);
        #[cfg(not(windows))]
        let reduit_choisi = false;
        let partage = Arc::new(Mutex::new(Partage::default()));
        let (tx, rx) = mpsc::channel();
        let m = Arc::new(Mutex::new(moteur));
        let (p2, tx2, ctx) = (partage.clone(), tx.clone(), cc.egui_ctx.clone());
        std::thread::Builder::new()
            .name("travailleur".into())
            .spawn(move || travailleur(m, p2, rx, tx2, ctx))
            .map_err(|e| e.to_string())?;
        Ok(Appli {
            _verrou: verrou_instance,
            partage,
            tx,
            recherche: options.filtre.clone().unwrap_or_default(),
            selection: None,
            defiler: false,
            reglages,
            options,
            images: 0,
            capture_faite: Arc::new(AtomicBool::new(false)),
            capture_demandee: false,
            focus_recherche: false,
            a_propos: false,
            actualisation: None,
            detail_depuis: Instant::now(),
            bandeau_ferme: false,
            logo,
            #[cfg(windows)]
            zone,
            hwnd,
            reduit_choisi,
            depart_cache,
            donnees,
            zed,
        })
    }

    /// Zone de notification disponible (Windows, hors capture).
    fn a_une_zone(&self) -> bool {
        #[cfg(windows)]
        return self.zone.is_some();
        #[cfg(not(windows))]
        return false;
    }

    /// Fermeture de la fenêtre : masquée dans la zone de notification (réglage), sauf après « Quitter ».
    fn fermeture_vers_la_zone(&mut self, ctx: &egui::Context) {
        #[cfg(windows)]
        if ctx.input(|i| i.viewport().close_requested())
            && self.reglages.zone_notification
            && let (Some(z), Some(h)) = (&self.zone, self.hwnd)
            && !z.quitter.load(Ordering::SeqCst)
        {
            ctx.send_viewport_cmd(egui::ViewportCommand::CancelClose);
            crate::zone_notification::masquer(h);
        }
        #[cfg(not(windows))]
        let _ = (ctx, self.hwnd);
    }

    fn envoyer(&self, c: Commande) {
        let _ = self.tx.send(c);
    }

    fn reglages_changes(&self) {
        self.envoyer(Commande::Reglages(self.reglages.clone()));
    }

    fn choisir(&mut self, id: Option<String>) {
        if self.selection != id {
            self.selection = id;
            self.detail_depuis = Instant::now();
        }
    }

    fn choisir_projet(&mut self, cle: Option<String>) {
        if self.reglages.projet_choisi != cle {
            self.reglages.projet_choisi = cle;
            self.reglages_changes();
        }
    }

    fn reprendre(&mut self, p: &ProjetVue, s: &SessionVue) {
        self.choisir(Some(s.s.session_id.clone()));
        self.envoyer(Commande::Reprendre {
            session_id: s.s.session_id.clone(),
            dossier: s.s.cwd.clone().unwrap_or_else(|| p.p.dossier.clone()),
        });
    }

    fn reprendre_zed(&mut self, p: &ProjetVue, s: &SessionVue) {
        self.choisir(Some(s.s.session_id.clone()));
        self.envoyer(Commande::ReprendreZed {
            session_id: s.s.session_id.clone(),
            dossier: s.s.cwd.clone().unwrap_or_else(|| p.p.dossier.clone()),
            titre: s.s.titre.clone(),
        });
    }

    /// Raison pour laquelle Zed ne peut pas ouvrir ce dossier, `None` s'il le peut.
    fn zed_impossible(&self, dossier: &str) -> Option<&'static str> {
        if !self.zed {
            Some(
                "Zed introuvable : ni %LOCALAPPDATA%\\Programs\\Zed\\bin\\zed.exe ni zed.exe dans le PATH",
            )
        } else if matches!(
            crate::chemins::hote(&crate::chemins::normaliser(dossier)),
            crate::chemins::Hote::Wsl { .. }
        ) {
            Some(
                "Projet WSL : non pris en charge dans Zed (Claude Agent y lit les sessions de Windows)",
            )
        } else {
            None
        }
    }

    fn actualiser(&mut self, vue: Option<&Vue>) {
        if let Some(v) = vue {
            self.actualisation = Some((v.maj, Instant::now()));
        }
        self.envoyer(Commande::Actualiser);
    }

    /// Clavier : ⬆⬇ choisir, Entrée reprendre, Ctrl+⬆⬇ changer de projet, Ctrl+F rechercher,
    /// Échap effacer la recherche, F5 actualiser.
    fn clavier(
        &mut self,
        ctx: &egui::Context,
        ordre: &[(&ProjetVue, &SessionVue)],
        projets: &[Option<String>],
        vue: Option<&Vue>,
    ) {
        let recherche_active = ctx.memory(|m| m.has_focus(Id::unique("champ-recherche")));
        let (bas, haut, pbas, phaut, entree, ctrl_f, echap, f5) = ctx.input_mut(|i| {
            (
                i.consume_key(Modifiers::NONE, Key::ArrowDown),
                i.consume_key(Modifiers::NONE, Key::ArrowUp),
                i.consume_key(Modifiers::COMMAND, Key::ArrowDown),
                i.consume_key(Modifiers::COMMAND, Key::ArrowUp),
                i.consume_key(Modifiers::NONE, Key::Enter),
                i.consume_key(Modifiers::COMMAND, Key::F),
                i.consume_key(Modifiers::NONE, Key::Escape),
                i.consume_key(Modifiers::NONE, Key::F5),
            )
        });
        if ctrl_f {
            self.focus_recherche = true;
        }
        if echap {
            if self.a_propos {
                self.a_propos = false;
            } else {
                self.recherche.clear();
            }
        }
        if f5 {
            self.actualiser(vue);
        }
        if pbas || phaut {
            let pos = projets
                .iter()
                .position(|p| *p == self.reglages.projet_choisi)
                .unwrap_or(0);
            let n = if pbas {
                (pos + 1).min(projets.len().saturating_sub(1))
            } else {
                pos.saturating_sub(1)
            };
            if let Some(p) = projets.get(n) {
                self.choisir_projet(p.clone());
            }
        }
        if ordre.is_empty() {
            return;
        }
        let pos = self
            .selection
            .as_ref()
            .and_then(|s| ordre.iter().position(|(_, x)| &x.s.session_id == s));
        if bas || haut {
            let n = match (pos, bas) {
                (None, _) => 0,
                (Some(p), true) => (p + 1).min(ordre.len() - 1),
                (Some(p), false) => p.saturating_sub(1),
            };
            self.choisir(Some(ordre[n].1.s.session_id.clone()));
            self.defiler = true;
        }
        if entree {
            if recherche_active {
                // Entrée dans la recherche : première session choisie, focus rendu à la liste
                self.choisir(Some(ordre[0].1.s.session_id.clone()));
                self.defiler = true;
                ctx.memory_mut(|m| m.surrender_focus(Id::unique("champ-recherche")));
            } else if let Some(p) = pos {
                let (pr, s) = ordre[p];
                if s.s.transcription.presente || s.s.etat == EtatSession::Ouverte {
                    self.reprendre(pr, s);
                }
            }
        }
    }

    // ───────────────────────────── barre du haut ─────────────────────────────

    fn barre(&mut self, ui: &mut egui::Ui, vue: Option<&Vue>, compte: [usize; 3]) {
        let p = Palette::de(ui);
        ui.horizontal_centered(|ui| {
            ui.add_space(4.0);
            if let Some(l) = &self.logo {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(26.0), Sense::hover());
                ui.painter().image(
                    l.id(),
                    r,
                    Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)),
                    Color32::WHITE,
                );
            }
            ui.label(
                RichText::new("Session Dock")
                    .font(police_forte(15.0))
                    .color(p.texte),
            );
            ui.add_space(14.0);
            let largeur = (ui.available_width() - 520.0).clamp(220.0, 420.0);
            c::champ_recherche(
                ui,
                &mut self.recherche,
                largeur,
                std::mem::take(&mut self.focus_recherche),
            );
            ui.add_space(6.0);
            let mut f = self.reglages.filtre_etat;
            let options = [
                (FiltreEtat::Toutes, "Toutes", None, None),
                (FiltreEtat::Ouvertes, "Ouvertes", None, Some(compte[1])),
                (
                    FiltreEtat::ARisque,
                    "À risque",
                    Some(Icone::Alerte),
                    Some(compte[2]),
                ),
            ];
            if c::segments(ui, Id::unique("filtres"), &mut f, &options) {
                self.reglages.filtre_etat = f;
                self.reglages_changes();
            }
            ui.add_space(2.0);
            let tri = c::bouton(
                ui,
                Genre::Discret,
                Some(Icone::Tri),
                self.reglages.tri.libelle(),
                true,
            )
            .on_hover_text("Ordre des sessions");
            egui::Popup::menu(&tri).show(|ui| {
                ui.set_min_width(190.0);
                for t in [Tri::Recentes, Tri::Nom] {
                    let i = if t == Tri::Recentes {
                        Icone::Horloge
                    } else {
                        Icone::Liste
                    };
                    if ligne_menu(ui, i, t.libelle(), self.reglages.tri == t).clicked() {
                        self.reglages.tri = t;
                        self.reglages_changes();
                        ui.close();
                    }
                }
            });
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.add_space(2.0);
                let reg = c::bouton_icone(ui, Icone::Reglages, "Réglages", true);
                if self.options.reglages_ouverts {
                    egui::Popup::open_id(ui.ctx(), egui::Popup::default_response_id(&reg));
                }
                self.menu_reglages(ui, &reg);
                let tourne = self.actualisation.is_some_and(|(maj, depuis)| {
                    vue.is_some_and(|v| v.maj == maj) && depuis.elapsed() < Duration::from_secs(10)
                });
                if tourne {
                    c::bouton_icone(ui, Icone::Actualiser, "Actualisation…", false);
                    let r = ui.min_rect();
                    let centre = Pos2::new(r.left() + 15.0, r.center().y);
                    // roue par-dessus l'icône grisée
                    let _ = centre;
                    ui.ctx().request_repaint();
                } else {
                    self.actualisation = None;
                    if c::bouton_icone(ui, Icone::Actualiser, "Actualiser (F5)", true).clicked() {
                        self.actualiser(vue);
                    }
                }
            });
        });
    }

    fn menu_reglages(&mut self, ui: &mut egui::Ui, bouton: &egui::Response) {
        let ctx = ui.ctx().clone();
        egui::Popup::menu(bouton).show(|ui| {
            ui.set_min_width(340.0);
            let p = Palette::de(ui);
            ui.label(RichText::new("COULEURS").font(police_forte(10.5)).color(p.texte_faible));
            for f in apparence::Famille::TOUTES {
                if ligne_famille(ui, f, self.reglages.palette == f.code()).clicked()
                    && self.reglages.palette != f.code()
                {
                    self.reglages.palette = f.code().into();
                    apparence::changer_famille(&ctx, f.code());
                    self.reglages_changes();
                }
            }
            ui.separator();
            ui.label(RichText::new("MODE").font(police_forte(10.5)).color(p.texte_faible));
            for (v, l, i) in [
                ("systeme", "Suivre Windows", Icone::Ecran),
                ("clair", "Clair", Icone::Soleil),
                ("sombre", "Sombre", Icone::Lune),
            ] {
                if ligne_menu(ui, i, l, self.reglages.theme == v).clicked() && self.reglages.theme != v {
                    self.reglages.theme = v.into();
                    ctx.set_theme(theme_pref(v));
                    self.reglages_changes();
                }
            }
            ui.separator();
            let mut tout = self.reglages.tout_afficher;
            if ligne_interrupteur(ui, Icone::Oeil, "Tout afficher", &mut tout)
                .on_hover_text("Montre aussi les dossiers temporaires, les claude -p, les sous-agents et les projets retirés")
                .changed()
            {
                self.reglages.tout_afficher = tout;
                self.reglages_changes();
            }
            // en capture, montrés aussi (sans icône de zone) pour être vus
            if self.a_une_zone() || self.options.capture.is_some() {
                let mut z = self.reglages.zone_notification;
                if ligne_interrupteur(ui, Icone::Ecran, "Garder dans la zone de notification", &mut z)
                    .on_hover_text("Fermer la fenêtre la range près de l'horloge ; « Quitter » depuis son icône")
                    .changed()
                {
                    self.reglages.zone_notification = z;
                    self.reglages_changes();
                }
                #[cfg(windows)]
                self.reglages_demarrage(ui);
            }
            ui.separator();
            if ligne_menu(ui, Icone::Exporter, "Exporter le catalogue (JSON)", false).clicked() {
                self.envoyer(Commande::Exporter);
                ui.close();
            }
            if self.reglages.fermeture_automatique
                && ligne_menu(ui, Icone::FermerFenetre, "Fermer les fenêtres au repos", false).clicked()
            {
                self.envoyer(Commande::FermerAuRepos);
                ui.close();
            }
            ui.separator();
            if ligne_menu(ui, Icone::Info, "À propos", false).clicked() {
                self.a_propos = true;
                ui.close();
            }
        });
    }

    /// Deux interrupteurs liés : démarrage avec Windows, et en retrait, démarrage réduit (actif
    /// seulement avec le premier). Lus dans le registre à chaque image où le menu est ouvert : un
    /// changement fait dans le Gestionnaire des tâches s'y voit aussitôt.
    #[cfg(windows)]
    fn reglages_demarrage(&mut self, ui: &mut egui::Ui) {
        use crate::demarrage::{self, Demarrage};
        let cles = cles_demarrage(&self.options);
        let etat = demarrage::lire(&cles).unwrap_or_default();
        if etat.actif {
            self.reduit_choisi = etat.reduit;
        }
        let mut actif = etat.actif;
        let r1 = ligne_interrupteur(ui, Icone::Windows, "Lancer au démarrage de Windows", &mut actif)
            .on_hover_text("Pour votre compte seulement ; visible aussi dans le Gestionnaire des tâches, onglet Démarrage");
        let mut reduit = self.reduit_choisi;
        let r2 = ui
            .add_enabled_ui(actif, |ui| {
                ui.horizontal(|ui| {
                    ui.add_space(22.0);
                    ligne_interrupteur(ui, Icone::Horloge, "Démarrer réduit dans la zone de notification", &mut reduit)
                })
                .inner
            })
            .inner
            .on_hover_text("Au démarrage de Windows, seule l'icône près de l'horloge apparaît ; un clic ouvre la fenêtre");
        if !(r1.changed() || r2.changed()) {
            return;
        }
        self.reduit_choisi = reduit;
        let voulu = Demarrage { actif, reduit };
        let resultat = std::env::current_exe()
            .map_err(|e| e.to_string())
            .and_then(|exe| demarrage::ecrire(&cles, &exe, voulu));
        let mut p = verrou(&self.partage);
        match resultat {
            Ok(()) if !actif => p.annoncer(
                Ton::Info,
                "Démarrage avec Windows coupé",
                "Session Dock ne s'ouvrira plus à l'ouverture de session.",
            ),
            Ok(()) if reduit => p.annoncer(
                Ton::Succes,
                "Démarrage avec Windows",
                "À l'ouverture de session, seule l'icône près de l'horloge apparaîtra.",
            ),
            Ok(()) => p.annoncer(
                Ton::Succes,
                "Démarrage avec Windows",
                "Session Dock s'ouvrira à l'ouverture de session.",
            ),
            Err(e) => p.annoncer(Ton::Erreur, "Démarrage avec Windows inchangé", &e),
        }
    }

    // ───────────────────────────── volet des projets ─────────────────────────────

    fn volet(&mut self, ui: &mut egui::Ui, vue: &Vue, entrees: &[filtre::EntreeProjet<'_>]) {
        let p = Palette::de(ui);
        // fenêtres VS Code, en bas du volet
        egui::Panel::bottom("volet-fenetres")
            .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                left: 4,
                right: 4,
                top: 10,
                bottom: 2,
            }))
            .show(ui, |ui| {
                let cpt = &vue.compteurs;
                ui.horizontal(|ui| {
                    icones::icone(ui, Icone::Ecran, 15.0, p.volet_texte_doux);
                    ui.label(
                        RichText::new("Fenêtres VS Code")
                            .font(police_forte(12.5))
                            .color(p.volet_texte),
                    );
                });
                ui.horizontal(|ui| {
                    ui.spacing_mut().item_spacing.x = 4.0;
                    if cpt.fenetres == 0 {
                        ui.label(
                            RichText::new("aucune ouverte")
                                .small()
                                .color(p.volet_texte_doux),
                        );
                    } else {
                        icones::icone(ui, Icone::Coche, 12.0, p.volet_texte_doux);
                        ui.label(
                            RichText::new(format!("{} au repos", cpt.repos))
                                .small()
                                .color(p.volet_texte_doux),
                        );
                        ui.add_space(6.0);
                        icones::icone(ui, Icone::Alerte, 12.0, p.volet_texte_doux);
                        ui.label(
                            RichText::new(format!(
                                "{} occupée{}",
                                cpt.occupees,
                                if cpt.occupees > 1 { "s" } else { "" }
                            ))
                            .small()
                            .color(p.volet_texte_doux),
                        );
                    }
                });
            });
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| self.liste_projets(ui, entrees));
    }

    /// Ligne d'accueil au-dessus de l'en-tête : « Bonsoir · 2 sessions ouvertes, 1 à risque ».
    fn accueil(&self, ui: &mut egui::Ui, vue: &Vue, entrees: &[filtre::EntreeProjet<'_>]) {
        let p = Palette::de(ui);
        let ouvertes = vue.compteurs.ouvertes;
        let risque: usize = entrees.iter().map(|e| e.a_risque).sum();
        ui.horizontal(|ui| {
            ui.spacing_mut().item_spacing.x = 6.0;
            let heure = Local::now().hour();
            let i = if (7..19).contains(&heure) {
                Icone::Soleil
            } else {
                Icone::Lune
            };
            icones::icone(ui, i, 16.0, p.texte_doux);
            ui.label(
                RichText::new(salutation(heure))
                    .font(police_forte(16.0))
                    .color(p.texte),
            );
            ui.label(RichText::new("·").color(p.texte_faible));
            let mut t = format!(
                "{} ouverte{}",
                n_mot(ouvertes, "session"),
                if ouvertes > 1 { "s" } else { "" }
            );
            if risque > 0 {
                t.push_str(&format!(", {risque} à risque d'effacement"));
            }
            ui.label(RichText::new(t).color(p.texte_doux));
        });
        ui.add_space(6.0);
    }

    fn liste_projets(&mut self, ui: &mut egui::Ui, entrees: &[filtre::EntreeProjet<'_>]) {
        let p = Palette::de(ui);
        let surlignage = c::reserver(ui);
        let mut cible = None;
        let total: usize = entrees.iter().map(|e| e.n).sum();
        let choisi = self.reglages.projet_choisi.clone();
        let r = entree_volet(
            ui,
            Id::unique("projet-tous"),
            None,
            "Toutes les sessions",
            total,
            0,
            choisi.is_none(),
            false,
        );
        if r.clicked() {
            self.choisir_projet(None);
        }
        if choisi.is_none() {
            cible = Some(r.rect);
        }
        let (epingles, autres): (Vec<_>, Vec<_>) = entrees.iter().partition(|e| e.p.p.epingle);
        for (titre, icone, groupe) in [
            ("Épinglés", Icone::Epingle, epingles),
            ("Projets récents", Icone::Horloge, autres),
        ] {
            if groupe.is_empty() {
                continue;
            }
            ui.add_space(10.0);
            ui.horizontal(|ui| {
                ui.add_space(8.0);
                ui.spacing_mut().item_spacing.x = 6.0;
                icones::icone(ui, icone, 13.0, p.volet_texte_doux);
                ui.label(
                    RichText::new(titre)
                        .font(police_forte(12.0))
                        .color(p.volet_texte_doux),
                );
            });
            ui.add_space(2.0);
            for e in groupe {
                let est = choisi.as_deref() == Some(e.p.p.cle.as_str());
                let r = entree_volet(
                    ui,
                    Id::unique(("projet", &e.p.p.cle)),
                    Some(&e.p.p.nom),
                    &e.p.p.nom,
                    e.n,
                    e.a_risque,
                    est,
                    e.ouvertes > 0,
                );
                let r = r.on_hover_text(&e.p.p.dossier);
                if r.clicked() {
                    self.choisir_projet(Some(e.p.p.cle.clone()));
                }
                r.context_menu(|ui| self.menu_projet(ui, e.p));
                if est {
                    cible = Some(r.rect);
                }
            }
        }
        if let Some(r) = c::glisser(ui, Id::unique("surlignage-volet"), cible) {
            c::poser(
                ui,
                surlignage,
                Shape::Vec(vec![
                    Shape::Rect(egui::epaint::RectShape::new(
                        r,
                        6.0,
                        p.volet_actif,
                        Stroke::new(1.0, p.volet_bord),
                        StrokeKind::Inside,
                    )),
                    Shape::rect_filled(
                        Rect::from_min_size(
                            Pos2::new(r.left() + 1.0, r.top() + 8.0),
                            Vec2::new(3.0, r.height() - 16.0),
                        ),
                        1.5,
                        p.volet_accent,
                    ),
                ]),
            );
        }
    }

    fn menu_projet(&mut self, ui: &mut egui::Ui, pv: &ProjetVue) {
        ui.set_min_width(220.0);
        if ligne_menu(ui, Icone::VsCode, "Ouvrir dans VS Code", false).clicked() {
            self.envoyer(Commande::Ouvrir(pv.p.dossier.clone()));
            ui.close();
        }
        let refus_zed = self.zed_impossible(&pv.p.dossier);
        let r = ligne_menu_active(
            ui,
            Icone::Zed,
            "Ouvrir dans Zed",
            false,
            refus_zed.is_none(),
        );
        match refus_zed {
            Some(raison) => {
                r.on_hover_text(raison);
            }
            None => {
                if r.on_hover_text("Ouvre le dossier dans Zed (ou met sa fenêtre au premier plan)")
                    .clicked()
                {
                    self.envoyer(Commande::OuvrirZed(pv.p.dossier.clone()));
                    ui.close();
                }
            }
        }
        let ep = if pv.p.epingle {
            "Désépingler"
        } else {
            "Épingler"
        };
        if ligne_menu(ui, Icone::Epingle, ep, false).clicked() {
            self.envoyer(Commande::Epingler(pv.p.cle.clone(), !pv.p.epingle));
            ui.close();
        }
        if ligne_menu(ui, Icone::Dossier, "Copier le chemin du dossier", false).clicked() {
            ui.ctx().copy_text(pv.p.dossier.clone());
            ui.close();
        }
        ui.separator();
        let re = if pv.p.masque {
            "Remettre dans la liste"
        } else {
            "Retirer de la liste"
        };
        if ligne_menu(ui, Icone::Croix, re, false)
            .on_hover_text("La fiche reste dans le catalogue")
            .clicked()
        {
            self.envoyer(Commande::Retirer(pv.p.cle.clone(), !pv.p.masque));
            ui.close();
        }
    }

    // ───────────────────────────── en-tête du projet ─────────────────────────────

    fn entete(
        &mut self,
        ui: &mut egui::Ui,
        projet: Option<&ProjetVue>,
        n_sessions: usize,
        n_projets: usize,
    ) {
        let p = Palette::de(ui);
        carte(ui, p).inner_margin(egui::Margin::symmetric(14, 8)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let (r, _) = ui.allocate_exact_size(Vec2::splat(36.0), Sense::hover());
                match projet {
                    Some(pv) => c::avatar(ui, r, &pv.p.nom, false, p.surface),
                    None => {
                        ui.painter().rect_filled(r, 9.0, p.accent_doux);
                        icones::dessiner(ui.painter(), Icone::Liste, r.shrink(9.0), p.accent);
                    }
                }
                ui.add_space(4.0);
                ui.vertical(|ui| {
                    ui.add_space(1.0);
                    ui.horizontal(|ui| match projet {
                        Some(pv) => {
                            ui.label(RichText::new(&pv.p.nom).font(police_forte(17.0)).color(p.texte));
                            let wsl = pv.p.hote != "Windows";
                            c::puce(ui, &pv.p.hote, Some(if wsl { Icone::Terminal } else { Icone::Windows }), p.accent_doux, p.accent)
                                .on_hover_text("Hôte du dossier (distingue deux projets de même nom)");
                            if pv.p.epingle {
                                icones::icone(ui, Icone::Epingle, 15.0, p.texte_faible).on_hover_text("Épinglé");
                            }
                            match pv.presence {
                                Presence::Introuvable => {
                                    c::puce(ui, "dossier introuvable", Some(Icone::Alerte), p.danger_doux, p.danger);
                                }
                                Presence::NonVerifie if wsl => {
                                    c::puce(ui, "vérifié à l'ouverture", None, p.surface_survol, p.texte_doux)
                                        .on_hover_text("Chemin UNC : vérifié au moment d'ouvrir, pour ne pas démarrer WSL inutilement");
                                }
                                _ => {}
                            }
                        }
                        None => {
                            ui.label(RichText::new("Toutes les sessions").font(police_forte(17.0)).color(p.texte));
                        }
                    });
                    ui.horizontal(|ui| {
                        ui.spacing_mut().item_spacing.x = 5.0;
                        match projet {
                            Some(pv) => {
                                icones::icone(ui, Icone::Dossier, 13.0, p.texte_faible);
                                let l = (ui.available_width() - 260.0).max(120.0);
                                let g = c::tronque(ui, &pv.p.dossier, egui::FontId::monospace(12.0), p.texte_doux, l);
                                ui.label(g).on_hover_text(&pv.p.dossier);
                                if let Some(r) = &pv.p.point_de_reprise {
                                    ui.label(RichText::new("·").color(p.texte_faible));
                                    ui.label(RichText::new(format!("point de reprise : {}", crate::formats_claude::tronquer(r, 40))).small().color(p.texte_faible));
                                }
                            }
                            None => {
                                ui.label(
                                    RichText::new(format!("{} dans {}", n_mot(n_sessions, "session"), n_mot(n_projets, "projet")))
                                        .color(p.texte_doux),
                                );
                            }
                        }
                    });
                });
                if let Some(pv) = projet {
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        let m = c::bouton_icone(ui, Icone::Menu, "Plus d'actions", true);
                        egui::Popup::menu(&m).show(|ui| self.menu_projet(ui, pv));
                        if c::bouton(ui, Genre::Principal, Some(Icone::VsCode), "Ouvrir dans VS Code", pv.presence != Presence::Introuvable)
                            .on_hover_text("Ouvre le dossier dans VS Code (ou met sa fenêtre au premier plan)")
                            .clicked()
                        {
                            self.envoyer(Commande::Ouvrir(pv.p.dossier.clone()));
                        }
                    });
                }
            });
        });
    }

    // ───────────────────────────── liste des sessions ─────────────────────────────

    fn liste(
        &mut self,
        ui: &mut egui::Ui,
        vue: &Vue,
        lignes: &[(&ProjetVue, &SessionVue)],
        tous: bool,
        partage: &Partage,
    ) {
        let p = Palette::de(ui);
        let maintenant = vue.maj;
        let defiler = std::mem::take(&mut self.defiler);
        let sel = self.selection.clone();
        let mut action: Option<(usize, Editeur)> = None; // (ligne, éditeur où reprendre)
        let mut choix: Option<usize> = None;
        // en-tête du tableau
        let (h, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 30.0), Sense::hover());
        let col = Colonnes::de(h);
        let painter = ui.painter();
        let entete = |x: f32, a: Align2, t: &str| {
            painter.text(
                Pos2::new(x, h.center().y),
                a,
                t,
                police_forte(10.5),
                p.texte_faible,
            );
        };
        icones::dessiner(
            painter,
            Icone::Liste,
            Rect::from_center_size(Pos2::new(h.left() + 24.0, h.center().y), Vec2::splat(14.0)),
            p.texte_faible,
        );
        entete(
            col.titre,
            Align2::LEFT_CENTER,
            &n_mot(lignes.len(), "session").to_uppercase(),
        );
        entete(col.activite, Align2::LEFT_CENTER, "ACTIVITÉ");
        entete(col.etat, Align2::LEFT_CENTER, "ÉTAT");
        entete(h.right() - 12.0, Align2::RIGHT_CENTER, "ACTION");
        painter.hline(h.x_range(), h.bottom(), Stroke::new(1.0, p.bord));
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show_rows(ui, LIGNE, lignes.len(), |ui, rangs| {
                ui.spacing_mut().item_spacing.y = 0.0;
                let surlignage = c::reserver(ui);
                let mut cible = None;
                for i in rangs {
                    let (pv, s) = lignes[i];
                    let (rect, _) = ui.allocate_exact_size(
                        Vec2::new(ui.available_width(), LIGNE),
                        Sense::hover(),
                    );
                    let id = Id::unique(("session", &s.s.session_id));
                    let rep = ui.interact(rect.shrink2(Vec2::new(0.0, 2.0)), id, Sense::click());
                    let choisie = sel.as_deref() == Some(s.s.session_id.as_str());
                    if choisie {
                        cible = Some(rect.shrink2(Vec2::new(4.0, 3.0)));
                        if defiler {
                            ui.scroll_to_rect(rect, None);
                        }
                    }
                    if rep.clicked() {
                        choix = Some(i);
                    }
                    if rep.double_clicked() {
                        action = Some((i, Editeur::VsCode));
                    }
                    let survol = c::transition(ui, id.with("survol"), rep.hovered() && !choisie);
                    if survol > 0.0 {
                        ui.painter().rect_filled(
                            rect.shrink2(Vec2::new(4.0, 3.0)),
                            8.0,
                            p.surface_survol.gamma_multiply(survol),
                        );
                    }
                    if let Some(e) = self.ligne_session(
                        ui,
                        rect,
                        pv,
                        s,
                        choisie,
                        rep.hovered(),
                        tous,
                        maintenant,
                        partage,
                    ) {
                        action = Some((i, e));
                    }
                    rep.context_menu(|ui| {
                        ui.set_min_width(220.0);
                        if ligne_menu(ui, Icone::Reprendre, "Reprendre", false).clicked() {
                            action = Some((i, Editeur::VsCode));
                            ui.close();
                        }
                        if ligne_menu(ui, Icone::Ouvrir, "Ouvrir le dossier dans VS Code", false)
                            .clicked()
                        {
                            self.envoyer(Commande::Ouvrir(pv.p.dossier.clone()));
                            ui.close();
                        }
                        if ligne_menu(ui, Icone::Liste, "Copier l'identifiant", false).clicked() {
                            ui.ctx().copy_text(s.s.session_id.clone());
                            ui.close();
                        }
                    });
                }
                if let Some(r) = c::glisser(ui, Id::unique("surlignage-liste"), cible) {
                    c::poser(
                        ui,
                        surlignage,
                        Shape::Vec(vec![
                            Shape::rect_filled(r, 8.0, p.accent_doux),
                            Shape::rect_filled(
                                Rect::from_min_size(
                                    Pos2::new(r.left(), r.top() + 10.0),
                                    Vec2::new(3.0, r.height() - 20.0),
                                ),
                                1.5,
                                p.accent,
                            ),
                        ]),
                    );
                }
            });
        if let Some(i) = choix {
            self.choisir(Some(lignes[i].1.s.session_id.clone()));
        }
        if let Some((i, editeur)) = action {
            let (pv, s) = lignes[i];
            match editeur {
                Editeur::VsCode
                    if s.s.transcription.presente || s.s.etat == EtatSession::Ouverte =>
                {
                    self.reprendre(pv, s)
                }
                Editeur::Zed
                    if s.s.transcription.presente
                        && s.s.etat != EtatSession::Ouverte
                        && self.zed_impossible(&dossier_session(pv, s)).is_none() =>
                {
                    self.reprendre_zed(pv, s)
                }
                _ => {}
            }
        }
    }

    /// Une ligne de session ; rend l'éditeur dont le bouton « Reprendre » a été cliqué.
    #[allow(clippy::too_many_arguments)]
    fn ligne_session(
        &mut self,
        ui: &mut egui::Ui,
        rect: Rect,
        pv: &ProjetVue,
        s: &SessionVue,
        choisie: bool,
        survolee: bool,
        tous: bool,
        maintenant: DateTime<Utc>,
        partage: &Partage,
    ) -> Option<Editeur> {
        let p = Palette::de(ui);
        if !ui.is_rect_visible(rect) {
            return None;
        }
        let col = Colonnes::de(rect);
        let painter = ui.painter().clone();
        let y = rect.center().y;
        // icône d'état
        let i = Rect::from_center_size(Pos2::new(rect.left() + 24.0, y), Vec2::splat(22.0));
        match s.s.etat {
            EtatSession::Ouverte => {
                // pastille vivante : halo qui respire
                let t = ui.input(|i| i.time) as f32;
                let halo = 0.5 + 0.5 * (t * 2.4).sin();
                painter.rect_filled(i, 6.0, p.succes_doux);
                painter.circle_filled(i.center(), 4.0 + 2.5 * halo, p.succes.gamma_multiply(0.25));
                painter.circle_filled(i.center(), 3.5, p.succes);
                ui.ctx().request_repaint_after(Duration::from_millis(50));
            }
            EtatSession::Fermee => {
                let (fond, trait_) = if s.alerte {
                    (p.alerte_doux, p.alerte)
                } else if choisie {
                    (p.surface, p.accent_texte)
                } else {
                    (p.saisie, p.texte_doux)
                };
                painter.rect_filled(i, 6.0, fond);
                let ic = if s.alerte {
                    Icone::Alerte
                } else {
                    Icone::Conversation
                };
                icones::dessiner(&painter, ic, i.shrink(4.0), trait_);
            }
            EtatSession::Effacee => {
                painter.rect_filled(i, 6.0, p.danger_doux);
                icones::dessiner(&painter, Icone::Croix, i.shrink(5.5), p.danger);
            }
        }
        // titre (et projet dans « Toutes les sessions »)
        let effacee = s.s.etat == EtatSession::Effacee;
        let couleur_titre = if choisie {
            p.accent_texte
        } else if effacee {
            p.texte_faible
        } else {
            p.texte
        };
        let titre = s.s.titre.clone().unwrap_or_else(|| "(sans titre)".into());
        let mut x = col.titre;
        let fin_titre = col.activite - 14.0;
        let mut place = fin_titre - x;
        if pv.p.session_preferee.as_deref() == Some(s.s.session_id.as_str()) {
            icones::dessiner(
                &painter,
                Icone::Etoile,
                Rect::from_center_size(Pos2::new(x + 7.0, y), Vec2::splat(14.0)),
                p.alerte,
            );
            x += 20.0;
            place -= 20.0;
        }
        let projet = if tous {
            Some(c::tronque(
                ui,
                &pv.p.nom,
                police(12.0),
                p.texte_faible,
                (place * 0.35).max(60.0),
            ))
        } else {
            None
        };
        let reserve = projet.as_ref().map_or(0.0, |g| g.size().x + 12.0);
        let g = c::tronque(
            ui,
            &titre,
            police_forte(13.5),
            couleur_titre,
            place - reserve,
        );
        let lt = g.size().x;
        painter.galley(Pos2::new(x, y - g.size().y / 2.0), g, couleur_titre);
        if let Some(g) = projet {
            painter.galley(
                Pos2::new(x + lt + 10.0, y - g.size().y / 2.0),
                g,
                p.texte_faible,
            );
        }
        // activité
        let quand = il_y_a(s.s.derniere_activite.as_deref(), maintenant);
        if !quand.is_empty() {
            icones::dessiner(
                &painter,
                Icone::Horloge,
                Rect::from_center_size(Pos2::new(col.activite + 7.0, y), Vec2::splat(13.0)),
                p.texte_faible,
            );
            let g = c::tronque(ui, &quand, police(12.0), p.texte_doux, COL_ACTIVITE - 20.0);
            painter.galley(
                Pos2::new(col.activite + 19.0, y - g.size().y / 2.0),
                g,
                p.texte_doux,
            );
        }
        // état
        let mut etat = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(col.etat, rect.top()),
                    Pos2::new(col.action - 8.0, rect.bottom()),
                ))
                .layout(Layout::left_to_right(Align::Center)),
        );
        match (s.s.etat, s.jours_restants) {
            (EtatSession::Ouverte, _) => {
                let lib = match &s.s.statut {
                    Some(st) => format!("ouverte, {st}"),
                    None => "ouverte".into(),
                };
                c::puce(&mut etat, &lib, None, p.succes_doux, p.succes);
            }
            (EtatSession::Effacee, _) => {
                c::puce(&mut etat, "effacée", None, p.saisie, p.texte_faible).on_hover_text(
                    "Conversation effacée par Claude (rétention) : seul « Ouvrir » reste possible",
                );
            }
            (_, Some(j)) if s.alerte => {
                c::puce(
                    &mut etat,
                    &format!("effacement dans {} j", j.max(0)),
                    Some(Icone::Alerte),
                    p.alerte_doux,
                    p.alerte,
                )
                .on_hover_text(format!(
                    "Claude effacera cette conversation le {}",
                    date_fr(s.s.transcription.efface_le.as_deref().unwrap_or(""))
                ));
            }
            _ => {
                if let Some(o) = &s.s.origine {
                    etat.label(RichText::new(o).small().color(p.texte_faible));
                }
            }
        }
        if s.s.format_non_reconnu.is_some() {
            c::puce(
                &mut etat,
                "format inconnu",
                Some(Icone::Alerte),
                p.danger_doux,
                p.danger,
            );
        }
        // action
        let mut action = ui.new_child(
            egui::UiBuilder::new()
                .max_rect(Rect::from_min_max(
                    Pos2::new(col.action, rect.top()),
                    Pos2::new(rect.right() - 8.0, rect.bottom()),
                ))
                .layout(Layout::right_to_left(Align::Center)),
        );
        let refus_zed = self.zed_impossible(&dossier_session(pv, s));
        self.boutons_reprendre(&mut action, s, choisie || survolee, partage, refus_zed)
    }

    /// Boutons « Reprendre » côte à côte, logo de VS Code puis logo de Zed, chacun avec ses états :
    /// repos, en cours (roue), succès (coche), échec (croix), indisponible (estompé, info-bulle).
    /// Rend l'éditeur cliqué.
    fn boutons_reprendre(
        &self,
        ui: &mut egui::Ui,
        s: &SessionVue,
        mis_en_avant: bool,
        partage: &Partage,
        refus_zed: Option<&str>,
    ) -> Option<Editeur> {
        let id = &s.s.session_id;
        let en_cours = partage.sessions_en_cours.get(id).copied();
        let issue = partage
            .issues
            .get(id)
            .filter(|(_, ok, quand)| quand.elapsed().as_secs_f32() < if *ok { 2.5 } else { 5.0 });
        if issue.is_some() {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
        }
        let ouverte = s.s.etat == EtatSession::Ouverte;
        let presente = s.s.transcription.presente;
        let genre = if mis_en_avant {
            Genre::Principal
        } else {
            Genre::Secondaire
        };
        ui.spacing_mut().item_spacing.x = ECART_BOUTONS;
        let mut clic = None;
        // mise en page de droite à gauche : Zed d'abord, VS Code à sa gauche
        for editeur in [Editeur::Zed, Editeur::VsCode] {
            if en_cours == Some(editeur) {
                bouton_en_cours(ui);
                continue;
            }
            if let Some((e, ok, _)) = issue
                && *e == editeur
            {
                let (g, i, info) = match (editeur, *ok) {
                    (Editeur::VsCode, true) => {
                        (Genre::Succes, Icone::Coche, "Reprise dans VS Code")
                    }
                    (Editeur::Zed, true) => (Genre::Succes, Icone::Coche, "Projet ouvert dans Zed"),
                    (_, false) => (
                        Genre::Danger,
                        Icone::Croix,
                        "Échec (détail dans la notification)",
                    ),
                };
                c::bouton_logo(ui, g, i, true, LARGEUR_BOUTON).on_hover_text(info);
                continue;
            }
            // une action en cours sur la session désactive l'autre bouton
            let occupe = en_cours.is_some();
            let (actif, info): (bool, &str) = match editeur {
                Editeur::VsCode if !(presente || ouverte) => (
                    false,
                    "Transcription effacée : la conversation ne peut plus être reprise",
                ),
                Editeur::VsCode if ouverte => (
                    !occupe,
                    "Afficher dans VS Code : met sa fenêtre au premier plan (session déjà ouverte)",
                ),
                Editeur::VsCode => (
                    !occupe,
                    "Reprendre dans VS Code : rouvre la conversation dans la fenêtre de son dossier, puis vérifie",
                ),
                Editeur::Zed if !presente => (
                    false,
                    "Transcription effacée : la conversation ne peut plus être reprise",
                ),
                Editeur::Zed if ouverte => (
                    false,
                    "Session ouverte dans un autre programme (VS Code, terminal…) : fermez-la avant \
                     de la reprendre dans Zed (sinon deux programmes écriraient la même conversation)",
                ),
                Editeur::Zed => match refus_zed {
                    Some(raison) => (false, raison),
                    None => (
                        !occupe,
                        "Reprendre dans Zed : ouvre le dossier de la session dans Zed ; la conversation \
                         se rouvre depuis l'historique de Claude Agent (horloge « Show Thread History »)",
                    ),
                },
            };
            let icone = match editeur {
                Editeur::VsCode => Icone::VsCode,
                Editeur::Zed => Icone::Zed,
            };
            // inactif, le bouton reste survolable : l'info-bulle donne la raison
            let r = c::bouton_logo(ui, genre, icone, actif, LARGEUR_BOUTON).on_hover_text(info);
            if actif && r.clicked() {
                clic = Some(editeur);
            }
        }
        clic
    }

    /// Liste vide : illustration et sortie utile.
    fn liste_vide(&mut self, ui: &mut egui::Ui) {
        let p = Palette::de(ui);
        ui.vertical_centered(|ui| {
            ui.add_space((ui.available_height() * 0.22).max(20.0));
            let (r, _) = ui.allocate_exact_size(Vec2::splat(76.0), Sense::hover());
            ui.painter().circle_filled(r.center(), 38.0, p.accent_doux);
            let i = if self.recherche.is_empty() { Icone::Conversation } else { Icone::Recherche };
            icones::dessiner(ui.painter(), i, r.shrink(21.0), p.accent);
            ui.add_space(10.0);
            if self.recherche.is_empty() {
                ui.label(RichText::new("Aucune session ici").font(police_forte(16.0)).color(p.texte));
                ui.label(RichText::new("Changez de filtre, ou affichez aussi les sessions masquées (Réglages > Tout afficher).").color(p.texte_doux));
            } else {
                ui.label(RichText::new(format!("Aucune session trouvée pour « {} »", self.recherche)).font(police_forte(16.0)).color(p.texte));
                ui.label(RichText::new("Essayez un autre mot : la recherche porte sur les titres, les messages et les projets.").color(p.texte_doux));
            }
            ui.add_space(12.0);
            ui.horizontal(|ui| {
                let l = if self.recherche.is_empty() { 0.0 } else { 190.0 }
                    + if self.reglages.filtre_etat != FiltreEtat::Toutes { 190.0 } else { 0.0 };
                ui.add_space(((ui.available_width() - l) / 2.0).max(0.0));
                if !self.recherche.is_empty() && c::bouton(ui, Genre::Secondaire, Some(Icone::Croix), "Effacer la recherche", true).clicked() {
                    self.recherche.clear();
                }
                if self.reglages.filtre_etat != FiltreEtat::Toutes
                    && c::bouton(ui, Genre::Secondaire, Some(Icone::Liste), "Voir toutes les sessions", true).clicked()
                {
                    self.reglages.filtre_etat = FiltreEtat::Toutes;
                    self.reglages_changes();
                }
            });
        });
    }

    // ───────────────────────────── carte de détail ─────────────────────────────

    fn detail(
        &mut self,
        ui: &mut egui::Ui,
        vue: &Vue,
        pv: &ProjetVue,
        s: &SessionVue,
        partage: &Partage,
    ) {
        let p = Palette::de(ui);
        let t = adoucir(self.detail_depuis.elapsed().as_secs_f32() / 0.22);
        if t < 1.0 {
            ui.ctx().request_repaint();
        }
        ui.multiply_opacity(t);
        carte(ui, p).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                let l = ui.available_width() - 120.0;
                let titre = s.s.titre.clone().unwrap_or_else(|| "(sans titre)".into());
                let g = c::tronque(ui, &titre, police_forte(15.5), p.texte, l);
                ui.label(g);
                ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                    let r = c::puce(
                        ui,
                        &format!("ID  {}", court_id(&s.s.session_id)),
                        None,
                        p.surface_survol,
                        p.texte_doux,
                    )
                    .interact(Sense::click())
                    .on_hover_text("Copier l'identifiant complet");
                    if r.clicked() {
                        ui.ctx().copy_text(s.s.session_id.clone());
                        verrou(&self.partage).annoncer(
                            Ton::Info,
                            "Identifiant copié",
                            court_id(&s.s.session_id),
                        );
                    }
                });
            });
            ui.add_space(6.0);
            // messages à gauche, quatre informations à droite : dimensions fixes, rien ne se replie
            let largeur = ui.available_width();
            let gauche = (largeur * 0.56).floor();
            let (zone, _) = ui.allocate_exact_size(Vec2::new(largeur, 90.0), Sense::hover());
            let painter = ui.painter().clone();
            let mut y = zone.top();
            let messages: Vec<(&str, &str)> = [
                ("Premier message", s.s.premier_message.as_deref()),
                (
                    "Dernier message",
                    s.s.dernier_message
                        .as_deref()
                        .filter(|d| Some(*d) != s.s.premier_message.as_deref()),
                ),
            ]
            .into_iter()
            .filter_map(|(l, m)| m.map(|m| (l, m)))
            .collect();
            if messages.is_empty() {
                painter.text(
                    Pos2::new(zone.left(), y + 4.0),
                    Align2::LEFT_TOP,
                    "Aucun message lisible",
                    police(12.5),
                    p.texte_faible,
                );
            }
            for (lib, m) in messages {
                painter.text(
                    Pos2::new(zone.left(), y),
                    Align2::LEFT_TOP,
                    lib,
                    police(11.5),
                    p.texte_faible,
                );
                let bloc = Rect::from_min_size(
                    Pos2::new(zone.left(), y + 17.0),
                    Vec2::new(gauche - 16.0, 25.0),
                );
                painter.rect_filled(bloc, 6.0, p.surface_survol);
                painter.rect_filled(
                    Rect::from_min_size(bloc.min, Vec2::new(3.0, bloc.height())),
                    1.5,
                    p.accent.gamma_multiply(0.7),
                );
                let g = c::tronque(
                    ui,
                    &format!("« {m} »"),
                    police(12.5),
                    p.texte_doux,
                    bloc.width() - 20.0,
                );
                painter.galley(
                    Pos2::new(bloc.left() + 11.0, bloc.center().y - g.size().y / 2.0),
                    g,
                    p.texte_doux,
                );
                y += 45.0;
            }
            let efface = match (s.s.etat, &s.s.transcription.efface_le, s.jours_restants) {
                (EtatSession::Effacee, _, _) => "déjà effacée".to_string(),
                (_, Some(d), Some(j)) => format!("{} (dans {} j)", date_fr(d), j.max(0)),
                (_, Some(d), None) => date_fr(d),
                _ => "—".into(),
            };
            let mut faits = vec![
                (
                    Icone::Horloge,
                    "Dernière activité",
                    il_y_a(s.s.derniere_activite.as_deref(), vue.maj),
                    p.texte,
                ),
                (
                    Icone::Alerte,
                    "Effacement prévu",
                    efface,
                    if s.alerte { p.alerte } else { p.texte },
                ),
                (
                    Icone::Terminal,
                    "Origine",
                    s.s.origine.clone().unwrap_or_else(|| "—".into()),
                    p.texte,
                ),
            ];
            // phase publiée par un battement `fleet` facultatif : montrée seulement si elle existe
            if let Some(phase) = &s.s.phase_plan {
                faits.push((Icone::Liste, "Phase de plan", phase.clone(), p.texte));
            }
            let cellule = Vec2::new((largeur - gauche) / 2.0, 45.0);
            for (k, (icone, lib, valeur, couleur)) in faits.into_iter().enumerate() {
                let o = Pos2::new(
                    zone.left() + gauche + cellule.x * (k % 2) as f32,
                    zone.top() + cellule.y * (k / 2) as f32,
                );
                icones::dessiner(
                    &painter,
                    icone,
                    Rect::from_min_size(o + Vec2::new(0.0, 1.0), Vec2::splat(14.0)),
                    p.texte_faible,
                );
                painter.text(
                    o + Vec2::new(20.0, 0.0),
                    Align2::LEFT_TOP,
                    lib,
                    police(11.5),
                    p.texte_faible,
                );
                let g = c::tronque(ui, &valeur, police(13.0), couleur, cellule.x - 28.0);
                painter.galley(o + Vec2::new(20.0, 17.0), g, couleur);
            }
            let mut notes = Vec::new();
            if let Some(d) = &s.s.lecture.cwd_deplace {
                notes.push((format!("Déplacée par /cd vers {d}"), p.texte_faible));
            }
            if let Some(f) = &s.s.format_non_reconnu {
                notes.push((
                    format!("Format de transcription non reconnu ({f})"),
                    p.danger,
                ));
            }
            for (n, coul) in notes {
                ui.label(RichText::new(n).small().color(coul));
            }
            // fenêtre VS Code du projet
            let fenetre = pv.fenetre.and_then(|i| vue.fenetres.get(i));
            ui.add_space(6.0);
            egui::Frame::new()
                .fill(p.surface_survol)
                .corner_radius(8.0)
                .inner_margin(egui::Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| match fenetre {
                        Some(f) => self.ligne_fenetre(ui, f, !partage.hotes_en_cours.is_empty()),
                        None => {
                            icones::icone(ui, Icone::Ecran, 16.0, p.texte_faible);
                            ui.label(
                                RichText::new("Aucune fenêtre VS Code ouverte sur ce dossier")
                                    .color(p.texte_doux),
                            );
                        }
                    });
                });
        });
    }

    /// `en_cours` : une fermeture est déjà en cours (une fenêtre à la fois) : « Fermer » grisé.
    fn ligne_fenetre(&self, ui: &mut egui::Ui, f: &Fenetre, en_cours: bool) {
        let p = Palette::de(ui);
        icones::icone(ui, Icone::Ecran, 16.0, p.texte_doux);
        let num = f
            .window_id
            .map(|n| format!("Fenêtre VS Code n° {n}"))
            .unwrap_or_else(|| "Fenêtre VS Code".into());
        ui.label(RichText::new(num).font(police_forte(13.0)).color(p.texte));
        ui.label(
            RichText::new(format!("hôte {}", f.pid_hote))
                .small()
                .color(p.texte_faible),
        );
        let (fond, coul, lib) = match f.verdict() {
            Verdict::Repos => (p.succes_doux, p.succes, "au repos"),
            Verdict::Occupe => (p.alerte_doux, p.alerte, "occupée"),
            Verdict::Inconnu => (p.surface, p.texte_doux, "état inconnu"),
        };
        c::puce(ui, lib, None, fond, coul);
        ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
            match &f.decision {
                Ok(_) => {
                    if c::bouton(
                        ui,
                        Genre::Secondaire,
                        Some(Icone::FermerFenetre),
                        "Fermer la fenêtre",
                        !en_cours,
                    )
                    .on_hover_text(
                        "Demande au compagnon de fermer cette fenêtre (il revérifie avant)",
                    )
                    .clicked()
                    {
                        self.envoyer(Commande::Fermer(f.pid_hote));
                    }
                }
                Err(refus) => {
                    let causes: Vec<String> = refus.iter().map(|r| r.to_string()).collect();
                    c::bouton(
                        ui,
                        Genre::Secondaire,
                        Some(Icone::FermerFenetre),
                        "Fermer la fenêtre",
                        false,
                    )
                    .on_disabled_hover_text(format!("Fermeture refusée : {}", causes.join(" ; ")));
                }
            }
        });
    }

    // ───────────────────────────── barre d'état, bandeau, notifications ─────────────────────────────

    fn barre_etat(&self, ui: &mut egui::Ui, vue: Option<&Vue>, message: &str, risque: usize) {
        let p = Palette::de(ui);
        ui.horizontal_centered(|ui| {
            ui.spacing_mut().item_spacing.x = 5.0;
            if let Some(v) = vue {
                let cpt = &v.compteurs;
                point(ui, p.succes);
                ui.label(
                    RichText::new(format!(
                        "{} ouverte{}",
                        cpt.ouvertes,
                        if cpt.ouvertes > 1 { "s" } else { "" }
                    ))
                    .small()
                    .color(p.texte_doux),
                );
                ui.label(
                    RichText::new(format!(
                        "·  {} fermée{}  ·  {} effacée{}",
                        cpt.fermees,
                        if cpt.fermees > 1 { "s" } else { "" },
                        cpt.effacees,
                        if cpt.effacees > 1 { "s" } else { "" }
                    ))
                    .small()
                    .color(p.texte_faible),
                );
                if risque > 0 {
                    ui.label(RichText::new("·").small().color(p.texte_faible));
                    ui.label(
                        RichText::new(format!("{risque} à risque"))
                            .small()
                            .color(p.alerte),
                    );
                }
                ui.label(
                    RichText::new(format!(
                        "·  fenêtres VS Code : {} ({} au repos)",
                        cpt.fenetres, cpt.repos
                    ))
                    .small()
                    .color(p.texte_faible),
                )
                .on_hover_text(format!(
                    "au repos {}, occupées {}, inconnues {} · fermeture automatique {}",
                    cpt.repos,
                    cpt.occupees,
                    cpt.inconnues,
                    if v.reglages.fermeture_automatique {
                        "activée"
                    } else {
                        "désactivée"
                    }
                ));
            }
            if !message.is_empty() {
                ui.add_space(8.0);
                let l = (ui.available_width() - 420.0).max(80.0);
                let g = c::tronque(ui, message, police(11.5), p.texte_faible, l);
                ui.label(g).on_hover_text(message);
            }
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                ui.spacing_mut().item_spacing.x = 4.0;
                for (touches, lib) in [
                    (&["F5"][..], "actualiser"),
                    (&["Ctrl+F"], "rechercher"),
                    (&["Entrée"], "reprendre"),
                    (&["⬇", "⬆"], "choisir"),
                ] {
                    ui.label(RichText::new(lib).small().color(p.texte_faible));
                    for t in touches {
                        c::touche(ui, t);
                    }
                    ui.add_space(6.0);
                }
            });
        });
    }

    fn bandeau(&mut self, ui: &mut egui::Ui, avertissements: &[String]) {
        let p = Palette::de(ui);
        egui::Frame::new()
            .fill(p.alerte_doux)
            .inner_margin(egui::Margin::symmetric(14, 6))
            .show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.horizontal(|ui| {
                    icones::icone(ui, Icone::Alerte, 15.0, p.alerte);
                    let l = ui.available_width() - 60.0;
                    let g = c::tronque(ui, &avertissements[0], police(12.5), p.texte, l);
                    ui.label(g).on_hover_text(avertissements.join("\n"));
                    if avertissements.len() > 1 {
                        ui.label(
                            RichText::new(format!("+{}", avertissements.len() - 1))
                                .small()
                                .color(p.alerte),
                        );
                    }
                    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                        if c::bouton_icone(
                            ui,
                            Icone::Croix,
                            "Masquer jusqu'au prochain lancement",
                            true,
                        )
                        .clicked()
                        {
                            self.bandeau_ferme = true;
                        }
                    });
                });
            });
    }

    fn notifications(&self, ctx: &egui::Context) {
        let mut p = verrou(&self.partage);
        p.toasts
            .retain(|t| t.cree.elapsed().as_secs_f32() < t.duree());
        if p.toasts.is_empty() {
            return;
        }
        let toasts = p.toasts.clone();
        drop(p);
        ctx.request_repaint();
        let palette = Palette::du_contexte(ctx);
        let mut fermer = None;
        egui::Area::new(Id::unique("notifications"))
            .order(egui::Order::Foreground)
            .anchor(Align2::RIGHT_BOTTOM, Vec2::new(-16.0, -44.0))
            .interactable(true)
            .show(ctx, |ui| {
                ui.set_width(340.0);
                for t in toasts.iter().rev() {
                    let age = t.cree.elapsed().as_secs_f32();
                    let entree = adoucir(age / 0.25);
                    let sortie = ((t.duree() - age) / 0.3).clamp(0.0, 1.0);
                    if let Some(f) = toast(
                        ui,
                        &palette,
                        t,
                        entree * sortie,
                        (1.0 - entree) * 40.0,
                        age / t.duree(),
                    ) {
                        fermer = Some(f);
                    }
                    ui.add_space(8.0);
                }
            });
        if let Some(id) = fermer {
            verrou(&self.partage).toasts.retain(|t| t.id != id);
        }
    }

    fn fenetre_a_propos(&mut self, ctx: &egui::Context) {
        let p = Palette::du_contexte(ctx);
        let r = egui::Modal::new(Id::unique("a-propos")).show(ctx, |ui| {
            ui.set_width(400.0);
            ui.vertical_centered(|ui| {
                ui.add_space(6.0);
                if let Some(l) = &self.logo {
                    let (r, _) = ui.allocate_exact_size(Vec2::splat(76.0), Sense::hover());
                    ui.painter().image(l.id(), r, Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0)), Color32::WHITE);
                }
                ui.add_space(6.0);
                ui.label(RichText::new("Session Dock").font(police_forte(20.0)).color(p.texte));
                ui.label(RichText::new(format!("Version {}", crate::version())).color(p.texte_doux));
                ui.add_space(6.0);
                ui.label(
                    RichText::new("Retrouve, reprend et ferme sans perte vos conversations Claude Code dans VS Code.")
                        .color(p.texte_doux),
                );
            });
            ui.add_space(10.0);
            egui::Grid::new("a-propos-faits").num_columns(2).spacing([14.0, 6.0]).show(ui, |ui| {
                ui.label(RichText::new("Formats reconnus").small().color(p.texte_faible));
                ui.label(RichText::new(crate::formats_claude::MATRICE_VERSIONS).small().color(p.texte_doux));
                ui.end_row();
                ui.label(RichText::new("Données").small().color(p.texte_faible));
                ui.label(RichText::new(self.donnees.display().to_string()).small().color(p.texte_doux));
                ui.end_row();
                ui.label(RichText::new("Clavier").small().color(p.texte_faible));
                ui.label(
                    RichText::new("⬆⬇ choisir · Entrée reprendre · Ctrl+⬆⬇ changer de projet · Ctrl+F rechercher · Échap effacer · F5 actualiser")
                        .small()
                        .color(p.texte_doux),
                );
                ui.end_row();
            });
            ui.add_space(12.0);
            ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
                if c::bouton(ui, Genre::Principal, None, "Fermer", true).clicked() {
                    ui.close();
                }
            });
        });
        if r.should_close() {
            self.a_propos = false;
        }
    }
}

/// Carte : surface, bordure fine, coins arrondis, ombre douce.
fn carte(_ui: &egui::Ui, p: Palette) -> egui::Frame {
    egui::Frame::new()
        .fill(p.surface)
        .stroke(Stroke::new(1.0, p.bord))
        .corner_radius(12.0)
        .inner_margin(egui::Margin::symmetric(16, 12))
        .shadow(egui::Shadow {
            offset: [0, 2],
            blur: 10,
            spread: 0,
            color: p.ombre,
        })
}

/// Petit point de couleur (compteurs).
fn point(ui: &mut egui::Ui, couleur: Color32) {
    let (r, _) = ui.allocate_exact_size(Vec2::new(8.0, 12.0), Sense::hover());
    ui.painter().circle_filled(r.center(), 3.5, couleur);
}

/// Ligne de menu : icône, libellé, coche si choisie, survol animé.
fn ligne_menu(ui: &mut egui::Ui, icone: Icone, texte: &str, coche: bool) -> egui::Response {
    ligne_menu_active(ui, icone, texte, coche, true)
}

/// Ligne de menu, désactivable : inactive, elle reste survolable (info-bulle de la raison) et ses
/// couleurs sont estompées par mélange opaque (les logos superposent des formes pleines).
fn ligne_menu_active(
    ui: &mut egui::Ui,
    icone: Icone,
    texte: &str,
    coche: bool,
    actif: bool,
) -> egui::Response {
    let p = Palette::de(ui);
    let l = ui.available_width().max(180.0);
    let (r, rep) = ui.allocate_exact_size(
        Vec2::new(l, 30.0),
        if actif {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    let s = c::transition(ui, rep.id.with("survol"), actif && rep.hovered());
    let painter = ui.painter();
    painter.rect_filled(r, 6.0, melange(Color32::TRANSPARENT, p.surface_survol, s));
    let estomper = |c: Color32| {
        if actif {
            c
        } else {
            melange(p.surface, c, 0.45)
        }
    };
    let coul = estomper(if coche { p.accent } else { p.texte });
    icones::dessiner(
        painter,
        icone,
        Rect::from_center_size(Pos2::new(r.left() + 16.0, r.center().y), Vec2::splat(16.0)),
        estomper(if coche { p.accent } else { p.texte_doux }),
    );
    painter.text(
        Pos2::new(r.left() + 34.0, r.center().y),
        Align2::LEFT_CENTER,
        texte,
        police(13.5),
        coul,
    );
    if coche {
        icones::dessiner(
            painter,
            Icone::Coche,
            Rect::from_center_size(Pos2::new(r.right() - 14.0, r.center().y), Vec2::splat(15.0)),
            p.accent,
        );
    }
    if actif {
        rep.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        rep
    }
}

/// Ligne de menu d'une famille de couleurs : aperçu (volet, surface, accent) dans le mode affiché.
fn ligne_famille(ui: &mut egui::Ui, f: apparence::Famille, coche: bool) -> egui::Response {
    let p = Palette::de(ui);
    let q = f.palette(p.sombre);
    let l = ui.available_width().max(180.0);
    let (r, rep) = ui.allocate_exact_size(Vec2::new(l, 32.0), Sense::click());
    let s = c::transition(ui, rep.id.with("survol"), rep.hovered());
    let painter = ui.painter();
    painter.rect_filled(r, 6.0, melange(Color32::TRANSPARENT, p.surface_survol, s));
    // aperçu : volet à gauche, surface à droite, pastille d'accent
    let a = Rect::from_min_size(
        Pos2::new(r.left() + 6.0, r.center().y - 10.0),
        Vec2::new(30.0, 20.0),
    );
    painter.rect(
        a,
        5.0,
        q.surface,
        Stroke::new(1.0, p.bord_fort),
        StrokeKind::Inside,
    );
    painter.rect_filled(
        Rect::from_min_size(a.min, Vec2::new(11.0, a.height())),
        egui::CornerRadius {
            nw: 5,
            sw: 5,
            ne: 0,
            se: 0,
        },
        q.volet,
    );
    painter.circle_filled(Pos2::new(a.right() - 9.0, a.center().y), 4.5, q.accent);
    let coul = if coche { p.accent_texte } else { p.texte };
    painter.text(
        Pos2::new(r.left() + 46.0, r.center().y),
        Align2::LEFT_CENTER,
        f.libelle(),
        if coche {
            police_forte(13.5)
        } else {
            police(13.5)
        },
        coul,
    );
    if coche {
        icones::dessiner(
            painter,
            Icone::Coche,
            Rect::from_center_size(Pos2::new(r.right() - 14.0, r.center().y), Vec2::splat(15.0)),
            p.accent_texte,
        );
    }
    rep.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Ligne de menu à interrupteur animé.
fn ligne_interrupteur(
    ui: &mut egui::Ui,
    icone: Icone,
    texte: &str,
    valeur: &mut bool,
) -> egui::Response {
    let p = Palette::de(ui);
    let l = ui.available_width().max(180.0);
    let (r, mut rep) = ui.allocate_exact_size(Vec2::new(l, 30.0), Sense::click());
    if rep.clicked() {
        *valeur = !*valeur;
        rep.mark_changed();
    }
    let s = c::transition(ui, rep.id.with("survol"), rep.hovered());
    let t = c::transition(ui, rep.id.with("valeur"), *valeur);
    let painter = ui.painter();
    painter.rect_filled(r, 6.0, melange(Color32::TRANSPARENT, p.surface_survol, s));
    icones::dessiner(
        painter,
        icone,
        Rect::from_center_size(Pos2::new(r.left() + 16.0, r.center().y), Vec2::splat(16.0)),
        p.texte_doux,
    );
    painter.text(
        Pos2::new(r.left() + 34.0, r.center().y),
        Align2::LEFT_CENTER,
        texte,
        police(13.5),
        p.texte,
    );
    let rail = Rect::from_center_size(
        Pos2::new(r.right() - 24.0, r.center().y),
        Vec2::new(34.0, 18.0),
    );
    painter.rect(
        rail,
        9.0,
        melange(p.surface_survol, p.accent, t),
        Stroke::new(1.0, melange(p.bord, p.accent, t)),
        StrokeKind::Inside,
    );
    let x = egui::lerp(rail.left() + 9.0..=rail.right() - 9.0, t);
    painter.circle_filled(
        Pos2::new(x, rail.center().y),
        6.0,
        melange(p.texte_doux, p.sur_accent, t),
    );
    rep.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Entrée du volet des projets ; `nom_avatar` : `None` pour « Toutes les sessions ».
#[allow(clippy::too_many_arguments)]
fn entree_volet(
    ui: &mut egui::Ui,
    id: Id,
    nom_avatar: Option<&str>,
    texte: &str,
    n: usize,
    risque: usize,
    choisie: bool,
    ouvert: bool,
) -> egui::Response {
    let p = Palette::de(ui);
    let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), 36.0), Sense::hover());
    let rep = ui.interact(r, id, Sense::click());
    let s = c::transition(ui, id.with("survol"), rep.hovered() && !choisie);
    let painter = ui.painter().clone();
    painter.rect_filled(r, 6.0, melange(Color32::TRANSPARENT, p.volet_survol, s));
    let a = Rect::from_center_size(Pos2::new(r.left() + 20.0, r.center().y), Vec2::splat(24.0));
    match nom_avatar {
        Some(nom) => c::avatar(
            ui,
            a,
            nom,
            ouvert,
            if choisie { p.volet_actif } else { p.volet },
        ),
        None => {
            painter.rect_filled(a, 6.0, p.volet_compteur);
            icones::dessiner(&painter, Icone::Liste, a.shrink(5.0), p.volet_texte);
        }
    }
    // compteur à droite
    let g = painter.layout_no_wrap(n.to_string(), police_forte(11.0), p.volet_texte_doux);
    let pr = Rect::from_center_size(
        Pos2::new(r.right() - 8.0 - (g.size().x + 12.0) / 2.0, r.center().y),
        Vec2::new(g.size().x + 12.0, 19.0),
    );
    painter.rect_filled(pr, 9.5, p.volet_compteur);
    painter.galley(pr.center() - g.size() / 2.0, g, Color32::PLACEHOLDER);
    let mut fin = pr.left() - 6.0;
    if risque > 0 {
        let ri = Rect::from_center_size(Pos2::new(fin - 7.0, r.center().y), Vec2::splat(14.0));
        icones::dessiner(&painter, Icone::Alerte, ri, p.volet_accent);
        fin -= 20.0;
    }
    let font = if choisie {
        police_forte(13.5)
    } else {
        police(13.5)
    };
    let g = c::tronque(ui, texte, font, p.volet_texte, fin - (r.left() + 40.0));
    painter.galley(
        Pos2::new(r.left() + 40.0, r.center().y - g.size().y / 2.0),
        g,
        p.volet_texte,
    );
    rep.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Une notification ; rend son identifiant si l'utilisateur la ferme.
fn toast(
    ui: &mut egui::Ui,
    p: &Palette,
    t: &Toast,
    opacite: f32,
    decalage: f32,
    ecoule: f32,
) -> Option<u64> {
    let (coul, fond, icone) = match t.ton {
        Ton::Succes => (p.succes, p.succes_doux, Icone::Coche),
        Ton::Erreur => (p.danger, p.danger_doux, Icone::Croix),
        Ton::Info => (p.accent, p.accent_doux, Icone::Info),
    };
    let mut ferme = None;
    let largeur = 340.0;
    // mise en page du texte d'abord, pour la hauteur de la carte
    let titre = ui
        .painter()
        .layout(t.titre.clone(), police_forte(13.5), p.texte, largeur - 84.0);
    let texte = (!t.texte.is_empty()).then(|| {
        ui.painter()
            .layout(t.texte.clone(), police(12.5), p.texte_doux, largeur - 84.0)
    });
    let h = 26.0 + titre.size().y + texte.as_ref().map_or(0.0, |g| g.size().y + 3.0);
    let (r0, _) = ui.allocate_exact_size(Vec2::new(largeur, h), Sense::hover());
    let r = r0.translate(Vec2::new(decalage, 0.0));
    let painter = ui.painter().with_clip_rect(ui.ctx().content_rect());
    let a = |c: Color32| c.gamma_multiply(opacite);
    painter.rect_filled(
        r.translate(Vec2::new(0.0, 4.0)).expand(2.0),
        12.0,
        a(p.ombre),
    );
    painter.rect(
        r,
        10.0,
        a(p.surface),
        Stroke::new(1.0, a(p.bord)),
        StrokeKind::Inside,
    );
    let ci = Pos2::new(r.left() + 26.0, r.top() + 13.0 + titre.size().y / 2.0);
    painter.circle_filled(ci, 13.0, a(fond));
    icones::dessiner(
        &painter,
        icone,
        Rect::from_center_size(ci, Vec2::splat(15.0)),
        a(coul),
    );
    painter.galley(
        Pos2::new(r.left() + 48.0, r.top() + 13.0),
        titre.clone(),
        a(p.texte),
    );
    if let Some(g) = texte {
        painter.galley(
            Pos2::new(r.left() + 48.0, r.top() + 16.0 + titre.size().y),
            g,
            a(p.texte_doux),
        );
    }
    // barre de temps restant
    let reste = (1.0 - ecoule).clamp(0.0, 1.0);
    let barre = Rect::from_min_size(
        Pos2::new(r.left() + 10.0, r.bottom() - 4.0),
        Vec2::new((largeur - 20.0) * reste, 2.0),
    );
    painter.rect_filled(barre, 1.0, a(coul));
    // croix de fermeture
    let rc = Rect::from_center_size(
        Pos2::new(r.right() - 18.0, r.top() + 18.0),
        Vec2::splat(22.0),
    );
    let rep = ui.interact(rc, Id::unique(("toast", t.id)), Sense::click());
    if rep.hovered() {
        painter.circle_filled(rc.center(), 11.0, a(p.surface_survol));
    }
    icones::dessiner(&painter, Icone::Croix, rc.shrink(5.0), a(p.texte_faible));
    if rep.clicked() {
        ferme = Some(t.id);
    }
    ferme
}

/// Lignes « squelette » scintillantes pendant la première lecture.
fn squelette(ui: &mut egui::Ui, progression: Option<(usize, usize)>) {
    let p = Palette::de(ui);
    let t = ui.input(|i| i.time) as f32;
    ui.ctx().request_repaint();
    ui.horizontal(|ui| {
        icones::roue(ui, 16.0, p.accent);
        ui.label(
            RichText::new(match progression {
                Some((n, t)) => format!("Lecture des transcriptions : {n} / {t}…"),
                None => "Lecture des sessions…".into(),
            })
            .color(p.texte_doux),
        );
    });
    ui.add_space(8.0);
    for i in 0..7 {
        let (r, _) = ui.allocate_exact_size(Vec2::new(ui.available_width(), LIGNE), Sense::hover());
        let onde = 0.55 + 0.45 * ((t * 2.2 - i as f32 * 0.35).sin() * 0.5 + 0.5);
        let c = p.surface_survol.gamma_multiply(onde);
        ui.painter()
            .circle_filled(Pos2::new(r.left() + 30.0, r.center().y), 16.0, c);
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(r.left() + 58.0, r.top() + 12.0),
                Vec2::new(r.width() * 0.45, 12.0),
            ),
            6.0,
            c,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(r.left() + 58.0, r.top() + 31.0),
                Vec2::new(r.width() * 0.25, 9.0),
            ),
            4.5,
            c,
        );
        ui.painter().rect_filled(
            Rect::from_min_size(
                Pos2::new(r.right() - 12.0 - COLONNE_ACTION, r.center().y - 15.0),
                Vec2::new(COLONNE_ACTION, 30.0),
            ),
            7.0,
            c,
        );
    }
}

impl eframe::App for Appli {
    /// Captures seulement (`--pointeur`, `--clic`) : pointeur et clic simulés, pour montrer un survol,
    /// une info-bulle ou un menu ouvert. Rien n'est simulé hors capture.
    fn raw_input_hook(&mut self, _ctx: &egui::Context, raw: &mut egui::RawInput) {
        if self.options.capture.is_none()
            || (self.options.pointeur.is_none() && self.options.clic.is_none())
        {
            return;
        }
        // le vrai pointeur (souris de l'utilisateur au-dessus de la fenêtre) est ignoré : seul le
        // pointeur simulé compte, envoyé une fois (un déplacement par image empêcherait l'info-bulle)
        raw.events.retain(|e| {
            !matches!(
                e,
                egui::Event::PointerMoved(_)
                    | egui::Event::MouseMoved(_)
                    | egui::Event::PointerButton { .. }
                    | egui::Event::PointerGone
                    | egui::Event::MouseWheel { .. }
            )
        });
        if !self.capture_demandee {
            return;
        }
        let pos = |(x, y): (f32, f32)| Pos2::new(x, y);
        if self.images == 3
            && let Some(p) = self.options.pointeur.or(self.options.clic)
        {
            raw.events.push(egui::Event::PointerMoved(pos(p)));
        }
        if let Some(p) = self.options.clic
            && (self.images == 5 || self.images == 6)
        {
            raw.events.push(egui::Event::PointerButton {
                pos: pos(p),
                button: egui::PointerButton::Primary,
                pressed: self.images == 5,
                modifiers: Modifiers::NONE,
            });
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        let ctx = ui.ctx().clone();
        self.images += 1;
        if self.depart_cache {
            if self.images >= 2 {
                #[cfg(windows)]
                if let Some(h) = self.hwnd {
                    crate::zone_notification::masquer(h);
                    crate::zone_notification::voiler(h, false);
                }
                self.depart_cache = false;
            } else {
                ctx.request_repaint();
            }
        }
        let partage = self.partage.clone();
        let pg = verrou(&partage);
        let vue = pg.vue.clone();
        let message = pg.message.clone();
        let progression = pg.progression;
        let etat = Partage {
            sessions_en_cours: pg.sessions_en_cours.clone(),
            hotes_en_cours: pg.hotes_en_cours.clone(),
            issues: pg.issues.clone(),
            ..Default::default()
        };
        drop(pg);

        // capture interne (--capture) : relit l'image rendue par le moteur graphique, puis ferme
        if let Some(chemin) = self.options.capture.clone() {
            if vue.is_some() && !self.capture_demandee {
                self.images = self.images.min(1);
                self.capture_demandee = true;
            }
            // pointeur simulé : attendre l'info-bulle (délai d'egui 0,5 s, puis fondu) et les transitions
            let image_capture = if self.options.pointeur.is_some() || self.options.clic.is_some() {
                180
            } else {
                15
            };
            if self.capture_demandee && self.images == image_capture {
                let fait = self.capture_faite.clone();
                ctx.request_screenshot(move |img| {
                    let _ = ecrire_png(&chemin, &img);
                    fait.store(true, Ordering::SeqCst);
                });
            }
            if self.capture_faite.load(Ordering::SeqCst) {
                ctx.send_viewport_cmd(egui::ViewportCommand::Close);
            }
            ctx.request_repaint();
        }

        let recherche = Recherche::nouvelle(&self.recherche);
        let tout = self.reglages.tout_afficher;
        let f = self.reglages.filtre_etat;
        let entrees = vue
            .as_ref()
            .map(|v| filtre::projets(v, &recherche, f, tout))
            .unwrap_or_default();
        // projet choisi encore visible ? sinon « Toutes les sessions »
        if let (Some(v), Some(cle)) = (&vue, &self.reglages.projet_choisi)
            && !v
                .projets
                .iter()
                .any(|p| &p.p.cle == cle && (tout || !p.p.masque))
        {
            self.reglages.projet_choisi = None;
        }
        let projet_cle = self.reglages.projet_choisi.clone();
        let lignes: Vec<(&ProjetVue, &SessionVue)> = vue
            .as_ref()
            .map(|v| {
                filtre::sessions(
                    v,
                    projet_cle.as_deref(),
                    &recherche,
                    f,
                    self.reglages.tri,
                    tout,
                )
            })
            .unwrap_or_default();
        // compteurs des filtres, dans la portée courante (projet choisi ou tout)
        let compte = vue.as_ref().map_or([0; 3], |v| {
            let n = |f| {
                filtre::sessions(v, projet_cle.as_deref(), &recherche, f, Tri::Recentes, tout).len()
            };
            [
                n(FiltreEtat::Toutes),
                n(FiltreEtat::Ouvertes),
                n(FiltreEtat::ARisque),
            ]
        });
        // choix par défaut : première session visible
        if !lignes.is_empty()
            && !self
                .selection
                .as_ref()
                .is_some_and(|s| lignes.iter().any(|(_, x)| &x.s.session_id == s))
        {
            self.choisir(Some(lignes[0].1.s.session_id.clone()));
        }
        let ordre_projets: Vec<Option<String>> = std::iter::once(None)
            .chain(entrees.iter().map(|e| Some(e.p.p.cle.clone())))
            .collect();
        self.clavier(&ctx, &lignes, &ordre_projets, vue.as_ref());

        let p = Palette::de(ui);
        egui::Panel::top("barre")
            .frame(
                egui::Frame::new()
                    .fill(p.barre)
                    .inner_margin(egui::Margin::symmetric(12, 10))
                    .stroke(Stroke::new(1.0, p.bord)),
            )
            .show(ui, |ui| self.barre(ui, vue.as_ref(), compte));
        if let Some(v) = &vue
            && !v.avertissements.is_empty()
            && !self.bandeau_ferme
        {
            egui::Panel::top("bandeau")
                .frame(egui::Frame::NONE)
                .show(ui, |ui| self.bandeau(ui, &v.avertissements));
        }
        let risque: usize = entrees.iter().map(|e| e.a_risque).sum();
        egui::Panel::bottom("etat")
            .frame(
                egui::Frame::new()
                    .fill(p.barre)
                    .inner_margin(egui::Margin::symmetric(14, 5))
                    .stroke(Stroke::new(1.0, p.bord)),
            )
            .show(ui, |ui| self.barre_etat(ui, vue.as_ref(), &message, risque));
        egui::Panel::left("projets")
            .resizable(true)
            .default_size(320.0)
            .size_range(210.0..=400.0)
            .frame(
                egui::Frame::new()
                    .fill(p.volet)
                    .inner_margin(egui::Margin::symmetric(10, 12))
                    .stroke(Stroke::new(1.0, p.bord)),
            )
            .show(ui, |ui| match &vue {
                Some(v) => self.volet(ui, v, &entrees),
                None => {
                    ui.add_space(4.0);
                    icones::roue(ui, 18.0, p.volet_accent);
                }
            });
        egui::CentralPanel::default()
            .frame(
                egui::Frame::new()
                    .fill(p.fond)
                    .inner_margin(egui::Margin::same(14)),
            )
            .show(ui, |ui| {
                let Some(v) = &vue else {
                    squelette(ui, progression);
                    return;
                };
                let projet = projet_cle
                    .as_deref()
                    .and_then(|k| v.projets.iter().find(|p| p.p.cle == k));
                let n_projets = lignes
                    .iter()
                    .map(|(p, _)| &p.p.cle)
                    .collect::<HashSet<_>>()
                    .len();
                self.accueil(ui, v, &entrees);
                self.entete(ui, projet, lignes.len(), n_projets);
                ui.add_space(10.0);
                let choisie = self
                    .selection
                    .as_ref()
                    .and_then(|s| lignes.iter().find(|(_, x)| &x.s.session_id == s))
                    .copied();
                if let Some((pv, s)) = choisie {
                    egui::Panel::bottom("detail")
                        .frame(egui::Frame::NONE.inner_margin(egui::Margin {
                            left: 0,
                            right: 0,
                            top: 10,
                            bottom: 0,
                        }))
                        .show(ui, |ui| self.detail(ui, v, pv, s, &etat));
                }
                carte(ui, p)
                    .inner_margin(egui::Margin::same(4))
                    .show(ui, |ui| {
                        ui.set_width(ui.available_width());
                        ui.set_min_height(ui.available_height());
                        if lignes.is_empty() {
                            self.liste_vide(ui);
                        } else {
                            self.liste(ui, v, &lignes, projet.is_none(), &etat);
                        }
                    });
            });
        self.fermeture_vers_la_zone(&ctx);
        self.notifications(&ctx);
        if self.a_propos {
            self.fenetre_a_propos(&ctx);
        }
    }
}

/// Écrit une image egui en PNG (captures d'écran internes).
pub fn ecrire_png(chemin: &std::path::Path, img: &egui::ColorImage) -> std::io::Result<()> {
    let f = std::fs::File::create(chemin)?;
    let mut enc = png::Encoder::new(
        std::io::BufWriter::new(f),
        img.size[0] as u32,
        img.size[1] as u32,
    );
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let mut w = enc.write_header().map_err(std::io::Error::other)?;
    let octets: Vec<u8> = img.pixels.iter().flat_map(|c| c.to_array()).collect();
    w.write_image_data(&octets).map_err(std::io::Error::other)?;
    Ok(())
}

/// Clés du démarrage avec Windows : les vraies, sauf `--cle-demarrage`.
#[cfg(windows)]
fn cles_demarrage(o: &OptionsUi) -> crate::demarrage::Cles {
    match &o.cle_demarrage {
        Some(b) => crate::demarrage::Cles::sous(b),
        None => crate::demarrage::Cles::windows(),
    }
}

/// Retire la liste de raccourcis du bouton de la barre des tâches qu'une version précédente posait (la
/// commande est désormais dans le menu de l'icône près de l'horloge), dans un fil d'arrière-plan : jamais
/// bloquant ; un échec (étape et code, sans chemin) n'est que journalisé.
#[cfg(windows)]
fn retirer_liste_sauts(donnees: std::path::PathBuf) {
    let journaliser = |donnees: &std::path::Path, detail: String| {
        let mut e = Entree::nouvelle("liste-sauts", "echec");
        e.details = vec![detail];
        let _ = crate::journal::Journal::nouveau(donnees).ecrire(&e);
    };
    let d = donnees.clone();
    let fil = std::thread::Builder::new()
        .name("liste-sauts".into())
        .spawn(move || {
            if let Err(m) = crate::liste_sauts::retirer() {
                journaliser(&d, m);
            }
        });
    if let Err(e) = fil {
        journaliser(&donnees, format!("fil non créé ({:?})", e.kind()));
    }
}

/// Lance l'interface.
pub fn lancer(sources: Sources, options: OptionsUi) -> Result<(), String> {
    // déjà ouvert (souvent masqué dans la zone de notification) : on réaffiche cette fenêtre-là
    #[cfg(windows)]
    if options.capture.is_none()
        && let Some(pid) = crate::catalogue::pid_verrou(&sources.donnees)
        && pid != std::process::id()
        && crate::zone_notification::reveiller_instance(pid, !options.reduit)
    {
        return Ok(());
    }
    // ancienne liste de raccourcis retirée : pas pendant une capture (essais, jeu de démonstration)
    #[cfg(windows)]
    if options.capture.is_none() {
        retirer_liste_sauts(sources.donnees.clone());
    }
    let (l, h) = options.taille.unwrap_or((1180.0, 760.0));
    let mut vp = egui::ViewportBuilder::default()
        .with_inner_size([l, h])
        .with_min_inner_size([860.0, 540.0])
        .with_title(TITRE)
        .with_app_id("session-dock");
    if let Some(i) = apparence::icone_fenetre() {
        vp = vp.with_icon(i);
    }
    // capture ou taille imposée : fenêtre fixe, ni lue ni gardée
    let fixe = options.capture.is_some() || options.taille.is_some();
    if options.capture.is_some() {
        vp = vp.with_always_on_top();
    }
    let native = eframe::NativeOptions {
        viewport: vp,
        persist_window: !fixe,
        centered: true,
        ..Default::default()
    };
    eframe::run_native(
        "Session Dock",
        native,
        Box::new(move |cc| {
            Appli::nouvelle(cc, sources, options)
                .map(|a| Box::new(a) as Box<dyn eframe::App>)
                .map_err(|e| e.into())
        }),
    )
    .map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Tous les caractères non ASCII des textes de l'interface (ce fichier et ses composants) existent
    /// dans les polices embarquées : pas de carré vide à l'écran, même sans Segoe UI.
    #[test]
    fn glyphes_presents_dans_les_polices() {
        let ctx = egui::Context::default();
        let mut sortie = ctx.run_ui(Default::default(), |_| {});
        sortie.textures_delta.clear();
        let id = egui::FontId::proportional(14.0);
        let mut manquants: Vec<char> = Vec::new();
        for source in [include_str!("ui.rs"), include_str!("composants.rs")] {
            let fin = source.find("#[cfg(test)]").unwrap_or(source.len());
            manquants.extend(
                source[..fin]
                    .lines()
                    .filter(|l| !l.trim_start().starts_with("//"))
                    .flat_map(|l| l.chars())
                    .filter(|c| !c.is_ascii())
                    .filter(|c| !ctx.fonts_mut(|f| f.has_glyph(&id, *c))),
            );
        }
        manquants.sort();
        manquants.dedup();
        assert!(
            manquants.is_empty(),
            "glyphes absents des polices : {manquants:?}"
        );
    }

    #[test]
    fn ages_en_francais() {
        let m = DateTime::parse_from_rfc3339("2026-11-29T12:00:00Z")
            .unwrap()
            .with_timezone(&Utc);
        assert_eq!(il_y_a(Some("2026-11-29T11:59:30Z"), m), "à l'instant");
        assert_eq!(il_y_a(Some("2026-11-29T11:55:00Z"), m), "il y a 5 min");
        assert_eq!(il_y_a(Some("2026-11-29T09:00:00Z"), m), "il y a 3 h");
        assert_eq!(il_y_a(Some("2026-11-26T12:00:00Z"), m), "il y a 3 j");
        assert_eq!(il_y_a(None, m), "");
        assert_eq!(theme_pref("sombre"), egui::ThemePreference::Dark);
        assert_eq!(theme_pref("clair"), egui::ThemePreference::Light);
        assert_eq!(theme_pref("x"), egui::ThemePreference::System);
    }

    #[test]
    fn dates_et_salutations() {
        assert_eq!(date_fr("2027-12-03"), "3 déc. 2027");
        assert_eq!(date_fr("2026-02-14T10:00:00Z"), "14 févr. 2026");
        assert_eq!(date_fr("n'importe"), "n'importe");
        assert_eq!(salutation(9), "Bonjour");
        assert_eq!(salutation(18), "Bonsoir");
        assert_eq!(salutation(2), "Bonsoir");
        assert_eq!(n_mot(1, "session"), "1 session");
        assert_eq!(n_mot(3, "projet"), "3 projets");
        assert_eq!(premiere_majuscule("échec : x"), "Échec : x");
    }

    #[test]
    fn notifications_bornees_et_message() {
        let mut p = Partage::default();
        for i in 0..6 {
            p.annoncer(Ton::Info, &format!("t{i}"), "");
        }
        assert_eq!(p.toasts.len(), 4);
        assert_eq!(p.toasts[0].titre, "t2");
        assert_eq!(p.message, "t5");
        p.annoncer(Ton::Erreur, "Reprise impossible", "refus : x");
        assert_eq!(p.message, "Reprise impossible : refus : x");
        assert!(p.toasts.last().unwrap().duree() > 5.0);
    }
}
