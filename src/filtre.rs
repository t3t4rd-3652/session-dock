//! Recherche, filtre par état et tri des sessions affichées (logique pure de l'interface, testée).
//!
//! La recherche ignore la casse et les accents (« regles » trouve « Règles ») ; plusieurs mots doivent
//! tous figurer, dans le projet ou dans la session (titre, messages, début d'identifiant).

use crate::catalogue::EtatSession;
use crate::decouverte::{ProjetVue, SessionVue, Vue};
use chrono::{DateTime, Utc};
use serde::{Deserialize, Serialize};
use std::cmp::Ordering;
use unicode_normalization::UnicodeNormalization;

/// Filtre rapide par état (barre du haut).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FiltreEtat {
    #[default]
    Toutes,
    Ouvertes,
    /// Effacement de la transcription par Claude dans moins de `alerte_jours`.
    ARisque,
}

impl FiltreEtat {
    pub const TOUS: [FiltreEtat; 3] = [
        FiltreEtat::Toutes,
        FiltreEtat::Ouvertes,
        FiltreEtat::ARisque,
    ];

    pub fn libelle(self) -> &'static str {
        match self {
            FiltreEtat::Toutes => "Toutes",
            FiltreEtat::Ouvertes => "Ouvertes",
            FiltreEtat::ARisque => "À risque",
        }
    }

    pub fn garde(self, s: &SessionVue) -> bool {
        match self {
            FiltreEtat::Toutes => true,
            FiltreEtat::Ouvertes => s.s.etat == EtatSession::Ouverte,
            FiltreEtat::ARisque => s.alerte && s.s.etat != EtatSession::Effacee,
        }
    }
}

/// Ordre des sessions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Tri {
    #[default]
    Recentes,
    Nom,
}

impl Tri {
    pub fn libelle(self) -> &'static str {
        match self {
            Tri::Recentes => "Récentes d'abord",
            Tri::Nom => "Par nom",
        }
    }
}

/// Minuscules sans accents : « Règles É » → « regles e ».
pub fn plier(s: &str) -> String {
    s.nfd()
        .filter(|c| !unicode_normalization::char::is_combining_mark(*c))
        .flat_map(char::to_lowercase)
        .collect()
}

/// Recherche prête à l'emploi (mots pliés).
#[derive(Debug, Clone, Default)]
pub struct Recherche {
    mots: Vec<String>,
}

impl Recherche {
    pub fn nouvelle(texte: &str) -> Recherche {
        Recherche {
            mots: plier(texte)
                .split_whitespace()
                .map(str::to_string)
                .collect(),
        }
    }

    pub fn vide(&self) -> bool {
        self.mots.is_empty()
    }

    /// Tous les mots figurent dans le projet ou dans la session.
    pub fn correspond(&self, p: &ProjetVue, s: Option<&SessionVue>) -> bool {
        if self.mots.is_empty() {
            return true;
        }
        let mut champs = vec![plier(&p.p.nom), plier(&p.p.dossier)];
        if let Some(s) = s {
            for t in [&s.s.titre, &s.s.premier_message, &s.s.dernier_message]
                .into_iter()
                .flatten()
            {
                champs.push(plier(t));
            }
        }
        self.mots.iter().all(|m| {
            champs.iter().any(|c| c.contains(m.as_str()))
                || s.is_some_and(|s| s.s.session_id.starts_with(m.as_str()))
        })
    }
}

fn date(iso: Option<&str>) -> Option<DateTime<Utc>> {
    iso.and_then(|t| DateTime::parse_from_rfc3339(t).ok())
        .map(|d| d.with_timezone(&Utc))
}

/// Projet visible dans le volet de gauche.
pub fn projet_visible(p: &ProjetVue, tout_afficher: bool) -> bool {
    tout_afficher || (!p.p.masque && !p.masque_par_defaut)
}

/// Sessions d'un projet retenues par l'affichage, la recherche et le filtre.
pub fn sessions_retenues<'a>(
    p: &'a ProjetVue,
    r: &Recherche,
    f: FiltreEtat,
    tout_afficher: bool,
) -> Vec<&'a SessionVue> {
    p.sessions
        .iter()
        .filter(|s| tout_afficher || !s.masquee_par_defaut)
        .filter(|s| f.garde(s))
        .filter(|s| r.correspond(p, Some(s)))
        .collect()
}

/// Ordre de deux sessions.
pub fn comparer(t: Tri, a: &SessionVue, b: &SessionVue) -> Ordering {
    let recent = || {
        date(b.s.derniere_activite.as_deref())
            .cmp(&date(a.s.derniere_activite.as_deref()))
            .then_with(|| a.s.session_id.cmp(&b.s.session_id))
    };
    match t {
        Tri::Recentes => recent(),
        Tri::Nom => {
            let n = |s: &SessionVue| s.s.titre.as_deref().map(plier);
            // sans titre en dernier
            match (n(a), n(b)) {
                (Some(x), Some(y)) => x.cmp(&y).then_with(recent),
                (Some(_), None) => Ordering::Less,
                (None, Some(_)) => Ordering::Greater,
                (None, None) => recent(),
            }
        }
    }
}

/// Entrée du volet des projets : le projet et le nombre de ses sessions retenues.
pub struct EntreeProjet<'a> {
    pub p: &'a ProjetVue,
    pub n: usize,
    pub ouvertes: usize,
    pub a_risque: usize,
}

/// Volet de gauche : projets visibles ayant au moins une session retenue (ou dont le nom correspond,
/// sans filtre d'état), épinglés d'abord, puis du plus récent au plus ancien.
pub fn projets<'a>(
    vue: &'a Vue,
    r: &Recherche,
    f: FiltreEtat,
    tout_afficher: bool,
) -> Vec<EntreeProjet<'a>> {
    let mut v: Vec<EntreeProjet<'a>> = vue
        .projets
        .iter()
        .filter(|p| projet_visible(p, tout_afficher))
        .filter_map(|p| {
            let ss = sessions_retenues(p, r, f, tout_afficher);
            let garde = !ss.is_empty() || (f == FiltreEtat::Toutes && r.correspond(p, None));
            garde.then(|| EntreeProjet {
                p,
                n: ss.len(),
                ouvertes: ss
                    .iter()
                    .filter(|s| s.s.etat == EtatSession::Ouverte)
                    .count(),
                a_risque: ss.iter().filter(|s| FiltreEtat::ARisque.garde(s)).count(),
            })
        })
        .collect();
    v.sort_by(|a, b| {
        b.p.p
            .epingle
            .cmp(&a.p.p.epingle)
            .then_with(|| {
                date(b.p.p.derniere_activite.as_deref())
                    .cmp(&date(a.p.p.derniere_activite.as_deref()))
            })
            .then_with(|| plier(&a.p.p.nom).cmp(&plier(&b.p.p.nom)))
    });
    v
}

/// Liste de droite : sessions retenues du projet choisi (`None` : tous les projets visibles), triées.
pub fn sessions<'a>(
    vue: &'a Vue,
    projet: Option<&str>,
    r: &Recherche,
    f: FiltreEtat,
    t: Tri,
    tout_afficher: bool,
) -> Vec<(&'a ProjetVue, &'a SessionVue)> {
    let mut v: Vec<(&ProjetVue, &SessionVue)> = vue
        .projets
        .iter()
        .filter(|p| projet.is_none_or(|c| p.p.cle == c))
        .filter(|p| projet.is_some() || projet_visible(p, tout_afficher))
        .flat_map(|p| {
            sessions_retenues(p, r, f, tout_afficher)
                .into_iter()
                .map(move |s| (p, s))
        })
        .collect();
    v.sort_by(|a, b| comparer(t, a.1, b.1));
    v
}

#[cfg(test)]
pub(crate) mod essais {
    use super::*;
    use crate::catalogue::{Projet, Reglages, SessionCatalogue};
    use crate::decouverte::{Compteurs, Presence};

    pub fn session(id: &str, titre: Option<&str>, quand: &str, etat: EtatSession) -> SessionVue {
        SessionVue {
            s: SessionCatalogue {
                session_id: id.into(),
                titre: titre.map(Into::into),
                derniere_activite: Some(quand.into()),
                etat,
                ..Default::default()
            },
            fenetre: None,
            jours_restants: None,
            alerte: false,
            masquee_par_defaut: false,
        }
    }

    pub fn projet(cle: &str, nom: &str, quand: &str, sessions: Vec<SessionVue>) -> ProjetVue {
        ProjetVue {
            p: Projet {
                cle: cle.into(),
                dossier: format!("D:\\Projets\\{nom}"),
                nom: nom.into(),
                hote: "Windows".into(),
                derniere_activite: Some(quand.into()),
                ..Default::default()
            },
            presence: Presence::Present,
            fenetre: None,
            masque_par_defaut: false,
            sessions,
        }
    }

    pub fn vue(projets: Vec<ProjetVue>) -> Vue {
        Vue {
            projets,
            fenetres: Vec::new(),
            compteurs: Compteurs::default(),
            reglages: Reglages::default(),
            maj: Utc::now(),
            avertissements: Vec::new(),
        }
    }

    /// Deux projets : « site » (épinglé, ancien) et « api » (récent), cinq sessions variées.
    pub fn exemple() -> Vue {
        let mut risque = session(
            "c3",
            Some("Règles de facturation"),
            "2026-11-01T10:00:00Z",
            EtatSession::Fermee,
        );
        risque.alerte = true;
        let mut cachee = session(
            "c9",
            Some("claude -p"),
            "2026-12-01T10:00:00Z",
            EtatSession::Fermee,
        );
        cachee.masquee_par_defaut = true;
        let mut site = projet(
            "k-site",
            "site-vitrine",
            "2026-11-20T10:00:00Z",
            vec![
                session(
                    "a1",
                    Some("Page d'accueil"),
                    "2026-11-20T10:00:00Z",
                    EtatSession::Ouverte,
                ),
                session("a2", None, "2026-11-10T10:00:00Z", EtatSession::Fermee),
            ],
        );
        site.p.epingle = true;
        let api = projet(
            "k-api",
            "api-facturation",
            "2026-12-02T10:00:00Z",
            vec![
                session(
                    "c1",
                    Some("Export CSV"),
                    "2026-12-02T10:00:00Z",
                    EtatSession::Fermee,
                ),
                risque,
                session(
                    "c4",
                    Some("ancienne"),
                    "2026-01-01T10:00:00Z",
                    EtatSession::Effacee,
                ),
                cachee,
            ],
        );
        vue(vec![api, site])
    }

    fn ids(v: &[(&ProjetVue, &SessionVue)]) -> Vec<String> {
        v.iter().map(|(_, s)| s.s.session_id.clone()).collect()
    }

    #[test]
    fn etat_de_l_interface_memorise() {
        let mut r = Reglages::default();
        assert_eq!(
            (r.filtre_etat, r.tri, r.projet_choisi.clone()),
            (FiltreEtat::Toutes, Tri::Recentes, None)
        );
        r.filtre_etat = FiltreEtat::ARisque;
        r.tri = Tri::Nom;
        r.projet_choisi = Some("k-api".into());
        let j = serde_json::to_string(&r).unwrap();
        assert!(
            j.contains("\"filtre_etat\":\"a_risque\"") && j.contains("\"tri\":\"nom\""),
            "{j}"
        );
        let relu: Reglages = serde_json::from_str(&j).unwrap();
        assert_eq!(relu, r);
        // catalogue d'avant (sans ces champs) : valeurs par défaut, rien de perdu
        let ancien: Reglages =
            serde_json::from_str(r#"{"theme":"sombre","retention_jours":365}"#).unwrap();
        assert_eq!(
            (ancien.theme.as_str(), ancien.filtre_etat, ancien.tri),
            ("sombre", FiltreEtat::Toutes, Tri::Recentes)
        );
    }

    #[test]
    fn plier_ignore_casse_et_accents() {
        assert_eq!(plier("Règles É Ça"), "regles e ca");
        assert_eq!(plier("ŒUVRE"), "œuvre");
    }

    #[test]
    fn recherche_sans_accents_et_mots_multiples() {
        let v = exemple();
        let r = Recherche::nouvelle("regles FACTU");
        assert_eq!(
            ids(&sessions(
                &v,
                None,
                &r,
                FiltreEtat::Toutes,
                Tri::Recentes,
                false
            )),
            ["c3"]
        );
        // un mot dans le projet, l'autre dans la session
        let r = Recherche::nouvelle("vitrine accueil");
        assert_eq!(
            ids(&sessions(
                &v,
                None,
                &r,
                FiltreEtat::Toutes,
                Tri::Recentes,
                false
            )),
            ["a1"]
        );
        // début d'identifiant
        let r = Recherche::nouvelle("a2");
        assert_eq!(
            ids(&sessions(
                &v,
                None,
                &r,
                FiltreEtat::Toutes,
                Tri::Recentes,
                false
            )),
            ["a2"]
        );
        assert!(Recherche::nouvelle("   ").vide());
    }

    #[test]
    fn filtres_par_etat() {
        let v = exemple();
        let r = Recherche::default();
        let s = |f| ids(&sessions(&v, None, &r, f, Tri::Recentes, false));
        assert_eq!(s(FiltreEtat::Ouvertes), ["a1"]);
        assert_eq!(s(FiltreEtat::ARisque), ["c3"]);
        assert_eq!(s(FiltreEtat::Toutes), ["c1", "a1", "a2", "c3", "c4"]);
    }

    #[test]
    fn masquees_seulement_avec_tout_afficher() {
        let v = exemple();
        let r = Recherche::default();
        let s = sessions(&v, None, &r, FiltreEtat::Toutes, Tri::Recentes, true);
        assert_eq!(ids(&s), ["c1", "c9", "a1", "a2", "c3", "c4"]);
        let mut v2 = exemple();
        v2.projets[1].p.masque = true;
        let s = sessions(&v2, None, &r, FiltreEtat::Toutes, Tri::Recentes, false);
        assert_eq!(ids(&s), ["c1", "c3", "c4"]);
        // projet retiré, mais choisi explicitement : ses sessions restent lisibles
        let s = sessions(
            &v2,
            Some("k-site"),
            &r,
            FiltreEtat::Toutes,
            Tri::Recentes,
            false,
        );
        assert_eq!(ids(&s), ["a1", "a2"]);
    }

    #[test]
    fn tri_par_nom_sans_titre_en_dernier() {
        let v = exemple();
        let r = Recherche::default();
        let s = sessions(&v, None, &r, FiltreEtat::Toutes, Tri::Nom, false);
        assert_eq!(ids(&s), ["c4", "c1", "a1", "c3", "a2"]);
    }

    #[test]
    fn projets_epingles_d_abord_avec_compteurs() {
        let v = exemple();
        let r = Recherche::default();
        let p = projets(&v, &r, FiltreEtat::Toutes, false);
        let noms: Vec<&str> = p.iter().map(|e| e.p.p.nom.as_str()).collect();
        assert_eq!(noms, ["site-vitrine", "api-facturation"]);
        assert_eq!((p[0].n, p[0].ouvertes), (2, 1));
        assert_eq!((p[1].n, p[1].a_risque), (3, 1));
        // filtre « Ouvertes » : le projet sans session ouverte disparaît
        let p = projets(&v, &r, FiltreEtat::Ouvertes, false);
        assert_eq!(p.len(), 1);
        // recherche sur le nom du projet seul : projet gardé, avec ses sessions
        let p = projets(
            &v,
            &Recherche::nouvelle("vitrine"),
            FiltreEtat::Toutes,
            false,
        );
        assert_eq!((p.len(), p[0].n), (1, 2));
    }
}
