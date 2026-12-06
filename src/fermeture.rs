//! Décision et exécution d'une fermeture « sans perte » (protocole du compagnon, version 1).
//!
//! Session Dock ne ferme rien lui-même : il décide s'il **peut demander** la fermeture, écrit le catalogue,
//! dépose `demande-<pid>.json`, puis vérifie. Refus dès qu'un signal n'est pas « repos » (un seul
//! inconnu ou périmé suffit) :
//! - compagnon injoignable, état périmé, hôte mort, version inconnue, verdict `occupe` ou `inconnu` ;
//! - une session Claude de la fenêtre pas `idle` (`busy`, `waiting`, statut inconnu) ;
//! - un `claude.exe` de la fenêtre sans fichier de session lisible (état inconnu) ;
//! - battement `fleet` qui montre des agents ou des tâches de fond, ou battement illisible ;
//! - une action déjà en cours sur cette fenêtre (verrou).

use crate::compagnon::{
    self, EtatCompagnon, RaisonInconnu, Reponse, ResultatReponse, SessionDemande, Verdict,
};
use crate::formats_claude::{LectureBattement, Statut};
use crate::processus::Instantane;
use chrono::Utc;
use std::io;
use std::path::Path;
use std::time::{Duration, Instant};

/// Session Claude vivante d'une fenêtre, telle que relue juste avant la décision.
#[derive(Debug, Clone, PartialEq)]
pub struct SessionFenetre {
    pub pid: u32,
    pub session_id: Option<String>,
    pub statut: Statut,
    pub battement: LectureBattement,
}

#[derive(Debug, Clone, PartialEq)]
pub enum Refus {
    Compagnon(RaisonInconnu),
    Occupee(Vec<String>),
    Inconnue(Vec<String>),
    SessionPasAuRepos { pid: u32, statut: String },
    SessionSansIdentifiant { pid: u32 },
    ClaudeSansFichier { pid: u32 },
    AgentsOuTachesDeFond { pid: u32, agents: u64, taches: u64 },
    BattementIllisible { pid: u32 },
    ActionEnCours,
    AutomatiqueDesactivee,
}

impl std::fmt::Display for Refus {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let causes = |v: &Vec<String>| {
            if v.is_empty() {
                String::new()
            } else {
                format!(" : {}", v.join(", "))
            }
        };
        match self {
            Refus::Compagnon(r) => write!(f, "{r}"),
            Refus::Occupee(c) => write!(f, "fenêtre occupée{}", causes(c)),
            Refus::Inconnue(c) => write!(f, "activité de la fenêtre inconnue{}", causes(c)),
            Refus::SessionPasAuRepos { pid, statut } => {
                write!(f, "session Claude {pid} pas au repos ({statut})")
            }
            Refus::SessionSansIdentifiant { pid } => {
                write!(f, "session Claude {pid} sans identifiant valide")
            }
            Refus::ClaudeSansFichier { pid } => {
                write!(
                    f,
                    "processus Claude {pid} sans fichier de session lisible (état inconnu)"
                )
            }
            Refus::AgentsOuTachesDeFond {
                pid,
                agents,
                taches,
            } => write!(
                f,
                "session Claude {pid} : {agents} agent(s) et {taches} tâche(s) de fond en cours"
            ),
            Refus::BattementIllisible { pid } => {
                write!(
                    f,
                    "battement de la session Claude {pid} illisible (agents et tâches inconnus)"
                )
            }
            Refus::ActionEnCours => write!(f, "une action est déjà en cours sur cette fenêtre"),
            Refus::AutomatiqueDesactivee => write!(
                f,
                "fermeture groupée désactivée (réglage fermeture_automatique = false)"
            ),
        }
    }
}

/// Décide si la fermeture d'une fenêtre peut être demandée. `Ok` : les sessions à joindre à la demande.
pub fn decider(
    compagnon: &EtatCompagnon,
    sessions: &[SessionFenetre],
    claude_sans_fichier: &[u32],
    action_en_cours: bool,
) -> Result<Vec<SessionDemande>, Vec<Refus>> {
    let mut refus = Vec::new();
    if action_en_cours {
        refus.push(Refus::ActionEnCours);
    }
    match compagnon {
        EtatCompagnon::Inconnu(r) => refus.push(Refus::Compagnon(r.clone())),
        EtatCompagnon::Valide(e) => match e.verdict {
            Verdict::Repos => {}
            Verdict::Occupe => refus.push(Refus::Occupee(e.causes.clone())),
            Verdict::Inconnu => refus.push(Refus::Inconnue(e.causes.clone())),
        },
    }
    let mut demande = Vec::new();
    for s in sessions {
        if !s.statut.est_repos() {
            refus.push(Refus::SessionPasAuRepos {
                pid: s.pid,
                statut: s.statut.libelle(),
            });
        }
        match &s.battement {
            LectureBattement::Lu(b) => {
                let (a, t) = (b.agents_en_cours.unwrap_or(0), b.taches_fond.unwrap_or(0));
                if a > 0 || t > 0 {
                    refus.push(Refus::AgentsOuTachesDeFond {
                        pid: s.pid,
                        agents: a,
                        taches: t,
                    });
                }
            }
            LectureBattement::Illisible => refus.push(Refus::BattementIllisible { pid: s.pid }),
            // Hook absent pour cette session : aucun signal de plus (le statut et le compagnon décident).
            LectureBattement::Absent => {}
        }
        match &s.session_id {
            Some(id) => demande.push(SessionDemande {
                pid: s.pid,
                session_id: id.clone(),
            }),
            None => refus.push(Refus::SessionSansIdentifiant { pid: s.pid }),
        }
    }
    for p in claude_sans_fichier {
        refus.push(Refus::ClaudeSansFichier { pid: *p });
    }
    if refus.is_empty() {
        Ok(demande)
    } else {
        Err(refus)
    }
}

/// Réserve la fermeture de `pid_hote` : refus si une fermeture est déjà en cours (une fenêtre à la fois,
/// sinon la vérification de l'une verrait disparaître l'hôte de l'autre).
pub fn reserver(en_cours: &mut std::collections::HashSet<u32>, pid_hote: u32) -> Result<(), Refus> {
    if en_cours.is_empty() {
        en_cours.insert(pid_hote);
        Ok(())
    } else {
        Err(Refus::ActionEnCours)
    }
}

/// Action groupée « Fermer les fenêtres au repos » : seulement si `fermeture_automatique = true`.
pub fn autoriser_groupe(fermeture_automatique: bool) -> Result<(), Refus> {
    if fermeture_automatique {
        Ok(())
    } else {
        Err(Refus::AutomatiqueDesactivee)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub enum IssueFermeture {
    /// Hôte disparu, autres fenêtres intactes.
    Confirmee { duree_ms: u64 },
    /// Le compagnon a revérifié et refusé.
    Refusee(Vec<String>),
    /// Pas de réponse en 5 s : rien n'est retenté.
    Muet,
    /// Réponse `fermeture` mais vérification négative.
    NonConfirmee(String),
    /// Rien n'a été envoyé (catalogue non écrit, demande impossible).
    Annulee(String),
}

impl IssueFermeture {
    pub fn code(&self) -> &'static str {
        match self {
            IssueFermeture::Confirmee { .. } => "confirmee",
            IssueFermeture::Refusee(_) => "refus-compagnon",
            IssueFermeture::Muet => "compagnon-muet",
            IssueFermeture::NonConfirmee(_) => "non-confirmee",
            IssueFermeture::Annulee(_) => "annulee",
        }
    }
    pub fn message(&self) -> String {
        match self {
            IssueFermeture::Confirmee { duree_ms } => {
                format!("fermeture confirmée en {:.1} s", *duree_ms as f64 / 1000.0)
            }
            IssueFermeture::Refusee(c) if c.is_empty() => "le compagnon a refusé".into(),
            IssueFermeture::Refusee(c) => format!("le compagnon a refusé : {}", c.join(", ")),
            IssueFermeture::Muet => {
                "compagnon muet (aucune réponse en 5 s), rien n'est retenté".into()
            }
            IssueFermeture::NonConfirmee(r) => format!("fermeture non confirmée : {r}"),
            IssueFermeture::Annulee(r) => format!("fermeture annulée : {r}"),
        }
    }
}

#[derive(Debug, Clone, Copy)]
pub struct DelaisFermeture {
    pub reponse: Duration,
    pub disparition: Duration,
    pub pas: Duration,
}

impl Default for DelaisFermeture {
    fn default() -> Self {
        DelaisFermeture {
            reponse: compagnon::DELAI_REPONSE,
            disparition: compagnon::DELAI_DISPARITION,
            pas: Duration::from_millis(250),
        }
    }
}

/// Exécute une fermeture déjà décidée : `avant_envoi` (écriture du catalogue) d'abord, puis demande,
/// réponse, vérification (hôte disparu en 30 s, autres hôtes intacts).
pub fn executer(
    dossier: &Path,
    pid_hote: u32,
    sessions: Vec<SessionDemande>,
    autres_hotes: &[u32],
    avant_envoi: impl FnOnce() -> io::Result<()>,
    instantane: impl Fn() -> Instantane,
    delais: DelaisFermeture,
) -> IssueFermeture {
    let t0 = Instant::now();
    if let Err(e) = avant_envoi() {
        return IssueFermeture::Annulee(format!("catalogue non enregistré ({e})"));
    }
    let d = compagnon::Demande::fermer(pid_hote, sessions, Utc::now());
    if let Err(e) = compagnon::ecrire_demande(dossier, &d) {
        return IssueFermeture::Annulee(format!("demande impossible à déposer ({e})"));
    }
    let rep = compagnon::attendre_reponse(dossier, pid_hote, &d.jeton, delais.reponse, delais.pas);
    match rep {
        None => {
            // notre demande, jamais traitée : retirée (le compagnon l'ignorerait au-delà de 10 s)
            let _ = std::fs::remove_file(compagnon::chemin_demande(dossier, pid_hote));
            IssueFermeture::Muet
        }
        Some(Reponse {
            resultat: ResultatReponse::Refus,
            causes,
        }) => IssueFermeture::Refusee(causes),
        Some(Reponse {
            resultat: ResultatReponse::Fermeture,
            ..
        }) => {
            let fin = Instant::now() + delais.disparition;
            loop {
                let i = instantane();
                if !i.vivant(pid_hote) {
                    let disparus: Vec<String> = autres_hotes
                        .iter()
                        .filter(|p| !i.vivant(**p))
                        .map(|p| p.to_string())
                        .collect();
                    return if disparus.is_empty() {
                        IssueFermeture::Confirmee {
                            duree_ms: t0.elapsed().as_millis() as u64,
                        }
                    } else {
                        IssueFermeture::NonConfirmee(format!(
                            "d'autres fenêtres ont disparu (hôtes {})",
                            disparus.join(", ")
                        ))
                    };
                }
                if Instant::now() >= fin {
                    return IssueFermeture::NonConfirmee(format!(
                        "l'hôte d'extensions {pid_hote} est toujours vivant après {} s",
                        delais.disparition.as_secs()
                    ));
                }
                std::thread::sleep(delais.pas);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::compagnon::tests::etat_json;
    use crate::compagnon::{EtatFenetre, chemin_demande, chemin_reponse, evaluer};
    use crate::formats_claude::Battement;
    use std::fs;
    use std::sync::{Arc, Mutex};

    const ID: &str = "1104bd32-9575-4723-a257-ace5e130eca1";

    fn repos() -> EtatCompagnon {
        let m = Utc::now();
        evaluer(
            etat_json(500, &compagnon::horodatage(m), "repos", 0, 0).as_bytes(),
            500,
            true,
            m,
        )
    }

    fn idle(pid: u32) -> SessionFenetre {
        SessionFenetre {
            pid,
            session_id: Some(ID.into()),
            statut: Statut::Idle,
            battement: LectureBattement::Absent,
        }
    }

    #[test]
    fn accord_si_tout_dit_repos() {
        let r = decider(&repos(), &[idle(7)], &[], false).unwrap();
        assert_eq!(
            r,
            vec![SessionDemande {
                pid: 7,
                session_id: ID.into()
            }]
        );
        // battement lu sans agents ni tâches : accord
        let mut s = idle(7);
        s.battement = LectureBattement::Lu(Battement {
            agents_en_cours: Some(0),
            taches_fond: Some(0),
            ..Default::default()
        });
        assert!(decider(&repos(), &[s], &[], false).is_ok());
        // fenêtre sans session Claude au repos : accord
        assert_eq!(decider(&repos(), &[], &[], false), Ok(vec![]));
    }

    #[test]
    fn refus_pour_chaque_cause() {
        let un = |c: &EtatCompagnon, s: &[SessionFenetre], sf: &[u32], ec: bool| {
            let e = decider(c, s, sf, ec).unwrap_err();
            assert_eq!(e.len(), 1, "{e:?}");
            e.into_iter().next().unwrap()
        };
        // compagnon : absent, périmé, hôte mort, version inconnue
        for r in [
            RaisonInconnu::Absent,
            RaisonInconnu::Perime { age_s: 45 },
            RaisonInconnu::HoteMort,
            RaisonInconnu::VersionInconnue("2".into()),
            RaisonInconnu::JsonIncomplet,
        ] {
            assert_eq!(
                un(&EtatCompagnon::Inconnu(r.clone()), &[idle(7)], &[], false),
                Refus::Compagnon(r)
            );
        }
        // verdicts occupé et inconnu
        let m = Utc::now();
        let h = compagnon::horodatage(m);
        let occ = evaluer(etat_json(500, &h, "occupe", 1, 0).as_bytes(), 500, true, m);
        assert!(matches!(
            un(&occ, &[idle(7)], &[], false),
            Refus::Occupee(_)
        ));
        let inc = evaluer(etat_json(500, &h, "inconnu", 0, 1).as_bytes(), 500, true, m);
        assert!(matches!(
            un(&inc, &[idle(7)], &[], false),
            Refus::Inconnue(_)
        ));
        // sessions busy, waiting, statut inconnu ou absent
        for st in [
            Statut::Busy,
            Statut::Waiting,
            Statut::Autre("x".into()),
            Statut::Absent,
        ] {
            let mut s = idle(7);
            s.statut = st.clone();
            assert_eq!(
                un(&repos(), &[s], &[], false),
                Refus::SessionPasAuRepos {
                    pid: 7,
                    statut: st.libelle()
                }
            );
        }
        // identifiant invalide, claude.exe sans fichier
        let mut s = idle(7);
        s.session_id = None;
        assert_eq!(
            un(&repos(), &[s], &[], false),
            Refus::SessionSansIdentifiant { pid: 7 }
        );
        assert_eq!(
            un(&repos(), &[], &[9], false),
            Refus::ClaudeSansFichier { pid: 9 }
        );
        // agents ou tâches de fond, battement illisible
        let mut s = idle(7);
        s.battement = LectureBattement::Lu(Battement {
            agents_en_cours: Some(1),
            taches_fond: Some(2),
            ..Default::default()
        });
        assert_eq!(
            un(&repos(), &[s], &[], false),
            Refus::AgentsOuTachesDeFond {
                pid: 7,
                agents: 1,
                taches: 2
            }
        );
        let mut s = idle(7);
        s.battement = LectureBattement::Illisible;
        assert_eq!(
            un(&repos(), &[s], &[], false),
            Refus::BattementIllisible { pid: 7 }
        );
        // action en cours
        assert_eq!(un(&repos(), &[idle(7)], &[], true), Refus::ActionEnCours);
        // une seule fermeture à la fois
        let mut en_cours = std::collections::HashSet::new();
        assert_eq!(reserver(&mut en_cours, 500), Ok(()));
        assert_eq!(reserver(&mut en_cours, 600), Err(Refus::ActionEnCours));
        assert_eq!(reserver(&mut en_cours, 500), Err(Refus::ActionEnCours));
        en_cours.remove(&500);
        assert_eq!(reserver(&mut en_cours, 600), Ok(()));
        // fermeture groupée désactivée par défaut
        assert_eq!(autoriser_groupe(false), Err(Refus::AutomatiqueDesactivee));
        assert_eq!(autoriser_groupe(true), Ok(()));
        // causes cumulées
        let e = decider(
            &EtatCompagnon::Inconnu(RaisonInconnu::Absent),
            &[{
                let mut s = idle(7);
                s.statut = Statut::Busy;
                s
            }],
            &[9],
            true,
        )
        .unwrap_err();
        assert_eq!(e.len(), 4);
        for r in &e {
            assert!(!r.to_string().is_empty());
        }
    }

    fn delais_courts() -> DelaisFermeture {
        DelaisFermeture {
            reponse: Duration::from_millis(400),
            disparition: Duration::from_millis(600),
            pas: Duration::from_millis(20),
        }
    }

    /// Compagnon simulé : lit la demande, écrit la réponse ; « ferme » en retirant l'hôte vivant.
    fn compagnon_simule(
        d: &Path,
        pid: u32,
        resultat: &'static str,
        vivants: Arc<Mutex<Vec<u32>>>,
        fermer: bool,
    ) -> std::thread::JoinHandle<()> {
        let d = d.to_path_buf();
        std::thread::spawn(move || {
            for _ in 0..100 {
                if let Ok(b) = fs::read(chemin_demande(&d, pid)) {
                    let v: serde_json::Value = serde_json::from_slice(&b).unwrap();
                    let rep = serde_json::json!({"version":1,"jeton":v["jeton"],"repondu_le":"2026-11-29T00:00:05.120Z","resultat":resultat,"causes": if resultat == "refus" { vec!["1 document modifié"] } else { vec![] }});
                    fs::remove_file(chemin_demande(&d, pid)).unwrap();
                    crate::atomique::ecrire_atomique(
                        &chemin_reponse(&d, pid),
                        rep.to_string().as_bytes(),
                    )
                    .unwrap();
                    if fermer {
                        std::thread::sleep(Duration::from_millis(50));
                        vivants.lock().unwrap().retain(|p| *p != pid);
                    }
                    return;
                }
                std::thread::sleep(Duration::from_millis(10));
            }
        })
    }

    fn inst(v: &Arc<Mutex<Vec<u32>>>) -> impl Fn() -> Instantane + use<> {
        let v = v.clone();
        move || {
            let l: Vec<(u32, u32, &str, Option<u64>)> = v
                .lock()
                .unwrap()
                .iter()
                .map(|p| (*p, 1, "Code.exe", None))
                .collect();
            Instantane::fictif(&l)
        }
    }

    #[test]
    fn execution_confirmee_refusee_muette_non_confirmee() {
        let d = tempfile::tempdir().unwrap();
        // confirmée : le catalogue est écrit AVANT la demande
        let vivants = Arc::new(Mutex::new(vec![500, 600]));
        let ordre = Arc::new(Mutex::new(Vec::<&str>::new()));
        let o2 = ordre.clone();
        let dd = d.path().to_path_buf();
        let h = compagnon_simule(d.path(), 500, "fermeture", vivants.clone(), true);
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[600],
            move || {
                assert!(!chemin_demande(&dd, 500).exists());
                o2.lock().unwrap().push("catalogue");
                Ok(())
            },
            inst(&vivants),
            delais_courts(),
        );
        h.join().unwrap();
        assert!(
            matches!(issue, IssueFermeture::Confirmee { .. }),
            "{issue:?}"
        );
        assert_eq!(*ordre.lock().unwrap(), vec!["catalogue"]);
        assert!(
            !chemin_reponse(d.path(), 500).exists(),
            "réponse supprimée après lecture"
        );
        // refus du compagnon (revérification)
        let vivants = Arc::new(Mutex::new(vec![500, 600]));
        let h = compagnon_simule(d.path(), 500, "refus", vivants.clone(), false);
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[600],
            || Ok(()),
            inst(&vivants),
            delais_courts(),
        );
        h.join().unwrap();
        assert_eq!(
            issue,
            IssueFermeture::Refusee(vec!["1 document modifié".into()])
        );
        // muet : demande retirée
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[600],
            || Ok(()),
            inst(&vivants),
            delais_courts(),
        );
        assert_eq!(issue, IssueFermeture::Muet);
        assert!(!chemin_demande(d.path(), 500).exists());
        // « fermeture » mais l'hôte reste vivant : non confirmée
        let h = compagnon_simule(d.path(), 500, "fermeture", vivants.clone(), false);
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[600],
            || Ok(()),
            inst(&vivants),
            delais_courts(),
        );
        h.join().unwrap();
        assert!(
            matches!(issue, IssueFermeture::NonConfirmee(_)),
            "{issue:?}"
        );
        // une autre fenêtre disparaît en même temps : non confirmée
        let vivants = Arc::new(Mutex::new(vec![500]));
        let h = compagnon_simule(d.path(), 500, "fermeture", vivants.clone(), true);
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[600],
            || Ok(()),
            inst(&vivants),
            delais_courts(),
        );
        h.join().unwrap();
        assert!(
            matches!(issue, IssueFermeture::NonConfirmee(ref m) if m.contains("600")),
            "{issue:?}"
        );
        // catalogue impossible à écrire : rien n'est envoyé
        let issue = executer(
            d.path(),
            500,
            vec![],
            &[],
            || Err(io::Error::other("disque plein")),
            inst(&vivants),
            delais_courts(),
        );
        assert!(matches!(issue, IssueFermeture::Annulee(_)));
        assert!(!chemin_demande(d.path(), 500).exists());
        let _ = EtatFenetre::clone;
    }
}
