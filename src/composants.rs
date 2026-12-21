//! Composants de l'interface, dessinés à la main pour un rendu soigné et animé : boutons, puces,
//! touches de clavier, avatars de projet, champ de recherche, sélecteur à indicateur glissant et
//! surlignage qui glisse d'une ligne à l'autre. Couleurs : `apparence::Palette` seulement.

use crate::apparence::{Palette, melange, police, police_forte};
use crate::icones::{self, Icone};
use eframe::egui::{
    self, Align2, Color32, FontId, Galley, Id, Pos2, Rect, Response, Sense, Shape, Stroke,
    StrokeKind, Vec2, epaint::text::LayoutJob, layers::ShapeIdx, text::TextWrapping,
};
use std::sync::Arc;

/// Durée des transitions (s).
pub const TRANSITION: f32 = 0.15;

/// Texte sur une ligne, tronqué par « … » au-delà de `largeur`.
pub fn tronque(
    ui: &egui::Ui,
    texte: &str,
    font: FontId,
    couleur: Color32,
    largeur: f32,
) -> Arc<Galley> {
    let mut job = LayoutJob::simple_singleline(texte.to_string(), font, couleur);
    job.wrap = TextWrapping {
        max_width: largeur.max(10.0),
        max_rows: 1,
        break_anywhere: true,
        overflow_character: Some('…'),
    };
    ui.painter().layout_job(job)
}

/// Avancement d'une transition liée à un état (0 à 1).
pub fn transition(ui: &egui::Ui, id: Id, etat: bool) -> f32 {
    ui.ctx().animate_bool_with_time(id, etat, TRANSITION)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Genre {
    /// Action principale : fond d'accent.
    Principal,
    /// Bouton encadré.
    Secondaire,
    /// Sans cadre (barres d'outils, menus).
    Discret,
    /// Succès passager (coche verte).
    Succes,
    /// Échec passager.
    Danger,
}

/// Bouton maison : icône facultative et texte, survol animé, désactivable.
pub fn bouton(
    ui: &mut egui::Ui,
    genre: Genre,
    icone: Option<Icone>,
    texte: &str,
    actif: bool,
) -> Response {
    bouton_large(ui, genre, icone, texte, actif, None)
}

/// Bouton de largeur fixe (`largeur`), contenu centré : la colonne « Reprendre » ne bouge pas.
pub fn bouton_large(
    ui: &mut egui::Ui,
    genre: Genre,
    icone: Option<Icone>,
    texte: &str,
    actif: bool,
    largeur: Option<f32>,
) -> Response {
    let p = Palette::de(ui);
    let font = if genre == Genre::Principal {
        police_forte(13.5)
    } else {
        police(13.5)
    };
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), font, Color32::PLACEHOLDER);
    let ti = if icone.is_some() { 16.0 } else { 0.0 };
    let ecart = if icone.is_some() && !texte.is_empty() {
        7.0
    } else {
        0.0
    };
    let contenu = ti + ecart + galley.size().x;
    let l = largeur.unwrap_or(contenu + 24.0).max(30.0);
    let (rect, rep) = ui.allocate_exact_size(
        Vec2::new(l, 30.0),
        if actif {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if !ui.is_rect_visible(rect) {
        return rep;
    }
    let survol = transition(ui, rep.id.with("survol"), actif && rep.hovered());
    let appui = actif && rep.is_pointer_button_down_on();
    let (fond, bord, texte_c) = match genre {
        Genre::Principal => (
            melange(
                p.accent,
                if p.sombre {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                },
                0.10 * survol + if appui { 0.08 } else { 0.0 },
            ),
            Color32::TRANSPARENT,
            p.sur_accent,
        ),
        Genre::Secondaire => (
            melange(p.surface, p.surface_survol, survol),
            p.bord,
            p.texte,
        ),
        Genre::Discret => (
            melange(Color32::TRANSPARENT, p.surface_survol, survol),
            Color32::TRANSPARENT,
            p.texte,
        ),
        Genre::Succes => (p.succes_doux, Color32::TRANSPARENT, p.succes),
        Genre::Danger => (p.danger_doux, Color32::TRANSPARENT, p.danger),
    };
    let alpha = if actif { 1.0 } else { 0.45 };
    let painter = ui.painter();
    if genre == Genre::Principal && actif {
        // ombre légère sous le bouton principal
        painter.rect_filled(rect.translate(Vec2::new(0.0, 1.5)), 7.0, p.ombre);
    }
    painter.rect(
        rect,
        7.0,
        fond.gamma_multiply(alpha),
        Stroke::new(1.0, bord.gamma_multiply(alpha)),
        StrokeKind::Inside,
    );
    let mut x = rect.center().x - contenu / 2.0;
    if let Some(i) = icone {
        let r = Rect::from_center_size(Pos2::new(x + 8.0, rect.center().y), Vec2::splat(16.0));
        icones::dessiner(painter, i, r, texte_c.gamma_multiply(alpha));
        x += ti + ecart;
    }
    painter.galley(
        Pos2::new(x, rect.center().y - galley.size().y / 2.0),
        galley,
        texte_c.gamma_multiply(alpha),
    );
    if actif {
        rep.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        rep
    }
}

/// Bouton à icône seule (logo d'un éditeur), de largeur fixe. Couleurs **opaques**, même désactivé :
/// les logos superposent des formes pleines, qu'une couleur translucide assombrirait aux recouvrements.
/// Désactivé, il reste survolable (`Sense::hover`) pour montrer son info-bulle.
pub fn bouton_logo(
    ui: &mut egui::Ui,
    genre: Genre,
    icone: Icone,
    actif: bool,
    largeur: f32,
) -> Response {
    let p = Palette::de(ui);
    let (rect, rep) = ui.allocate_exact_size(
        Vec2::new(largeur, 30.0),
        if actif {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if !ui.is_rect_visible(rect) {
        return rep;
    }
    let survol = transition(ui, rep.id.with("survol"), actif && rep.hovered());
    let appui = actif && rep.is_pointer_button_down_on();
    let (fond, bord, trait_) = match genre {
        Genre::Principal => (
            melange(
                p.accent,
                if p.sombre {
                    Color32::WHITE
                } else {
                    Color32::BLACK
                },
                0.10 * survol + if appui { 0.08 } else { 0.0 },
            ),
            Color32::TRANSPARENT,
            p.sur_accent,
        ),
        Genre::Secondaire => (
            melange(p.surface, p.surface_survol, survol),
            p.bord,
            melange(p.texte_doux, p.texte, survol),
        ),
        Genre::Discret => (
            melange(Color32::TRANSPARENT, p.surface_survol, survol),
            Color32::TRANSPARENT,
            p.texte,
        ),
        Genre::Succes => (p.succes_doux, Color32::TRANSPARENT, p.succes),
        Genre::Danger => (p.danger_doux, Color32::TRANSPARENT, p.danger),
    };
    // désactivé : cadre neutre et logo estompé par mélange opaque avec le fond
    let (fond, bord, trait_) = if actif {
        (fond, bord, trait_)
    } else {
        (p.surface, p.bord, melange(p.surface, p.texte_doux, 0.45))
    };
    let painter = ui.painter();
    if genre == Genre::Principal && actif {
        painter.rect_filled(rect.translate(Vec2::new(0.0, 1.5)), 7.0, p.ombre);
    }
    painter.rect(rect, 7.0, fond, Stroke::new(1.0, bord), StrokeKind::Inside);
    icones::dessiner(
        painter,
        icone,
        Rect::from_center_size(rect.center(), Vec2::splat(18.0)),
        trait_,
    );
    if actif {
        rep.on_hover_cursor(egui::CursorIcon::PointingHand)
    } else {
        rep
    }
}

/// Bouton carré à icône seule, avec info-bulle.
pub fn bouton_icone(ui: &mut egui::Ui, icone: Icone, info: &str, actif: bool) -> Response {
    let p = Palette::de(ui);
    let (rect, rep) = ui.allocate_exact_size(
        Vec2::splat(30.0),
        if actif {
            Sense::click()
        } else {
            Sense::hover()
        },
    );
    if ui.is_rect_visible(rect) {
        let survol = transition(ui, rep.id.with("survol"), actif && rep.hovered());
        ui.painter().rect_filled(
            rect,
            7.0,
            melange(Color32::TRANSPARENT, p.surface_survol, survol),
        );
        let c =
            melange(p.texte_doux, p.texte, survol).gamma_multiply(if actif { 1.0 } else { 0.45 });
        icones::dessiner(
            ui.painter(),
            icone,
            Rect::from_center_size(rect.center(), Vec2::splat(17.0)),
            c,
        );
    }
    rep.on_hover_text(info)
}

/// Puce (badge) : texte court sur fond teinté, icône facultative.
pub fn puce(
    ui: &mut egui::Ui,
    texte: &str,
    icone: Option<Icone>,
    fond: Color32,
    couleur: Color32,
) -> Response {
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police_forte(11.5), couleur);
    let ti = if icone.is_some() { 15.0 } else { 0.0 };
    let taille = Vec2::new(galley.size().x + ti + 16.0, 21.0);
    let (rect, rep) = ui.allocate_exact_size(taille, Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect, 10.5, fond);
        let mut x = rect.left() + 8.0;
        if let Some(i) = icone {
            icones::dessiner(
                painter,
                i,
                Rect::from_center_size(Pos2::new(x + 6.0, rect.center().y), Vec2::splat(12.5)),
                couleur,
            );
            x += ti;
        }
        painter.galley(
            Pos2::new(x, rect.center().y - galley.size().y / 2.0),
            galley,
            couleur,
        );
    }
    rep
}

/// Touche de clavier (« Ctrl+F », « Entrée »).
pub fn touche(ui: &mut egui::Ui, texte: &str) -> Response {
    let p = Palette::de(ui);
    let galley = ui
        .painter()
        .layout_no_wrap(texte.to_string(), police(11.0), p.texte_doux);
    let (rect, rep) = ui.allocate_exact_size(galley.size() + Vec2::new(10.0, 5.0), Sense::hover());
    if ui.is_rect_visible(rect) {
        let painter = ui.painter();
        painter.rect_filled(rect.translate(Vec2::new(0.0, 1.0)), 4.0, p.bord);
        painter.rect(
            rect,
            4.0,
            p.surface,
            Stroke::new(1.0, p.bord),
            StrokeKind::Inside,
        );
        painter.galley(rect.center() - galley.size() / 2.0, galley, p.texte_doux);
    }
    rep
}

/// Couleur stable d'un projet, tirée de son nom.
pub fn teinte(nom: &str) -> Color32 {
    const TEINTES: [u32; 8] = [
        0x2563EB, 0x7C3AED, 0xDB2777, 0xEA580C, 0x059669, 0x0891B2, 0xB45309, 0x4F46E5,
    ];
    // FNV-1a : même nom, même couleur d'un lancement à l'autre
    let h = nom.bytes().fold(0x811C_9DC5u32, |h, b| {
        (h ^ b as u32).wrapping_mul(0x0100_0193)
    });
    let c = TEINTES[(h % TEINTES.len() as u32) as usize];
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}

/// Initiales d'un projet : deux premières lettres des deux premiers mots (« api-facturation » → « AF »),
/// sinon deux premières lettres (« homelab » → « HO »).
pub fn initiales(nom: &str) -> String {
    let mots: Vec<&str> = nom
        .split(|c: char| !c.is_alphanumeric())
        .filter(|m| !m.is_empty())
        .collect();
    let s: String = match mots.as_slice() {
        [] => "?".into(),
        [un] => un.chars().take(2).collect(),
        [a, b, ..] => a.chars().take(1).chain(b.chars().take(1)).collect(),
    };
    s.to_uppercase()
}

/// Avatar de projet : carré arrondi coloré et initiales ; point vert si une session est ouverte.
pub fn avatar(ui: &egui::Ui, rect: Rect, nom: &str, ouvert: bool, fond_autour: Color32) {
    let p = Palette::de(ui);
    let painter = ui.painter();
    let c = teinte(nom);
    // pastel : fond très clair de la teinte, initiales foncées de la même teinte
    let fond = melange(c, Color32::WHITE, 0.82);
    let encre = melange(c, Color32::BLACK, 0.25);
    painter.rect(
        rect,
        rect.width() * 0.24,
        fond,
        Stroke::new(1.0, melange(c, Color32::WHITE, 0.6)),
        StrokeKind::Inside,
    );
    painter.text(
        rect.center(),
        Align2::CENTER_CENTER,
        initiales(nom),
        police_forte(rect.height() * 0.40),
        encre,
    );
    if ouvert {
        let centre = Pos2::new(rect.max.x - 1.0, rect.max.y - 1.0);
        painter.circle_filled(centre, rect.width() * 0.17 + 1.5, fond_autour);
        painter.circle_filled(centre, rect.width() * 0.17, p.succes);
    }
}

/// Champ de recherche : icône, texte, touche « Ctrl+F » quand il est vide, croix pour l'effacer.
/// Rend la réponse du champ de texte.
pub fn champ_recherche(
    ui: &mut egui::Ui,
    texte: &mut String,
    largeur: f32,
    focus: bool,
) -> Response {
    let p = Palette::de(ui);
    let id = Id::unique("champ-recherche");
    let a_focus = ui.memory(|m| m.has_focus(id));
    let t = transition(ui, id.with("focus"), a_focus);
    let (rect, _) = ui.allocate_exact_size(Vec2::new(largeur, 32.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect(
        rect,
        8.0,
        melange(p.surface_survol, p.surface, t),
        Stroke::new(1.0 + t, melange(p.bord, p.accent, t)),
        StrokeKind::Inside,
    );
    icones::dessiner(
        &painter,
        Icone::Recherche,
        Rect::from_center_size(
            Pos2::new(rect.left() + 18.0, rect.center().y),
            Vec2::splat(16.0),
        ),
        melange(p.texte_faible, p.accent, t),
    );
    let droite = if texte.is_empty() { 58.0 } else { 30.0 };
    let zone = Rect::from_min_max(
        Pos2::new(rect.left() + 32.0, rect.top()),
        Pos2::new(rect.right() - droite, rect.bottom()),
    );
    let mut enfant = ui.new_child(
        egui::UiBuilder::new()
            .max_rect(zone)
            .layout(egui::Layout::left_to_right(egui::Align::Center)),
    );
    let rep = enfant.add(
        egui::TextEdit::singleline(texte)
            .id(id)
            .frame(egui::Frame::NONE)
            .hint_text("Rechercher une session, un projet, un message…")
            .desired_width(zone.width())
            .font(police(13.5))
            .text_color(p.texte),
    );
    if focus {
        rep.request_focus();
    }
    if texte.is_empty() {
        if !a_focus {
            let mut k = ui.new_child(
                egui::UiBuilder::new()
                    .max_rect(Rect::from_min_max(
                        Pos2::new(rect.right() - 52.0, rect.top()),
                        rect.max,
                    ))
                    .layout(egui::Layout::left_to_right(egui::Align::Center)),
            );
            touche(&mut k, "Ctrl+F");
        }
    } else {
        let r = Rect::from_center_size(
            Pos2::new(rect.right() - 16.0, rect.center().y),
            Vec2::splat(22.0),
        );
        let croix = ui
            .interact(r, id.with("effacer"), Sense::click())
            .on_hover_text("Effacer la recherche (Échap)");
        let s = transition(ui, croix.id, croix.hovered());
        painter.circle_filled(r.center(), 10.0, melange(Color32::TRANSPARENT, p.bord, s));
        icones::dessiner(
            &painter,
            Icone::Croix,
            Rect::from_center_size(r.center(), Vec2::splat(13.0)),
            p.texte_doux,
        );
        if croix.clicked() {
            texte.clear();
        }
    }
    rep
}

/// Sélecteur segmenté (filtres) : l'indicateur glisse vers le segment choisi. Rend `true` si la valeur
/// a changé.
pub fn segments<T: PartialEq + Copy>(
    ui: &mut egui::Ui,
    id: Id,
    valeur: &mut T,
    options: &[(T, &str, Option<Icone>, Option<usize>)],
) -> bool {
    let p = Palette::de(ui);
    let font = police(13.0);
    let largeurs: Vec<f32> = options
        .iter()
        .map(|(_, t, i, n)| {
            let g = ui
                .painter()
                .layout_no_wrap(t.to_string(), font.clone(), Color32::PLACEHOLDER);
            let n = n.map_or(0.0, |n| {
                10.0 + ui
                    .painter()
                    .layout_no_wrap(n.to_string(), police(11.0), Color32::PLACEHOLDER)
                    .size()
                    .x
            });
            g.size().x + 24.0 + if i.is_some() { 22.0 } else { 0.0 } + n
        })
        .collect();
    let total: f32 = largeurs.iter().sum::<f32>() + 6.0;
    let (rect, _) = ui.allocate_exact_size(Vec2::new(total, 32.0), Sense::hover());
    let painter = ui.painter().clone();
    painter.rect_filled(rect, 9.0, p.surface_survol);
    let fond_indic = painter.add(Shape::Noop);
    let mut x = rect.left() + 3.0;
    let mut change = false;
    let mut cible = None;
    for ((v, texte, icone, n), l) in options.iter().zip(&largeurs) {
        let r = Rect::from_min_size(
            Pos2::new(x, rect.top() + 3.0),
            Vec2::new(*l, rect.height() - 6.0),
        );
        let rep = ui
            .interact(r, id.with(texte), Sense::click())
            .on_hover_cursor(egui::CursorIcon::PointingHand);
        let choisi = *valeur == *v;
        if rep.clicked() && !choisi {
            *valeur = *v;
            change = true;
        }
        if *valeur == *v {
            cible = Some(r);
        }
        let s = transition(ui, rep.id, choisi);
        let survol = transition(ui, rep.id.with("survol"), rep.hovered());
        let c = melange(melange(p.texte_doux, p.texte, survol), p.accent, s);
        let mut cx = r.left() + 12.0;
        if let Some(i) = icone {
            icones::dessiner(
                &painter,
                *i,
                Rect::from_center_size(Pos2::new(cx + 7.0, r.center().y), Vec2::splat(15.0)),
                c,
            );
            cx += 22.0;
        }
        let g = painter.layout_no_wrap(
            texte.to_string(),
            if choisi {
                police_forte(13.0)
            } else {
                font.clone()
            },
            c,
        );
        let gl = g.size().x;
        painter.galley(Pos2::new(cx, r.center().y - g.size().y / 2.0), g, c);
        if let Some(n) = n {
            let g = painter.layout_no_wrap(
                n.to_string(),
                police(11.0),
                melange(p.texte_faible, p.accent, s),
            );
            let pr = Rect::from_min_size(
                Pos2::new(cx + gl + 6.0, r.center().y - 9.0),
                Vec2::new(g.size().x + 10.0, 18.0),
            );
            painter.rect_filled(pr, 9.0, melange(p.bord, p.accent_doux, s));
            painter.galley(
                pr.center() - g.size() / 2.0,
                g,
                melange(p.texte_doux, p.accent, s),
            );
        }
        x += l;
    }
    // l'indicateur (ombre et fond), sous les libellés : posé à la place réservée avant eux
    if let Some(c) = glisser(ui, id.with("indicateur"), cible) {
        painter.set(
            fond_indic,
            Shape::Vec(vec![
                Shape::rect_filled(c.translate(Vec2::new(0.0, 1.0)), 7.0, p.ombre),
                Shape::rect_filled(c, 7.0, p.surface),
            ]),
        );
    }
    change
}

/// Rectangle animé qui suit `cible` (glisse d'une position à l'autre) ; apparaît sur place la première
/// fois. `None` : rien à surligner.
pub fn glisser(ui: &egui::Ui, id: Id, cible: Option<Rect>) -> Option<Rect> {
    let ctx = ui.ctx();
    let deja = ctx.data(|d| d.get_temp::<bool>(id)).unwrap_or(false);
    let Some(c) = cible else {
        ctx.data_mut(|d| d.insert_temp(id, false));
        return None;
    };
    ctx.data_mut(|d| d.insert_temp(id, true));
    let duree = if deja { 0.18 } else { 0.0 };
    let v = |k: &str, x: f32| ctx.animate_value_with_time(id.with(k), x, duree);
    Some(Rect::from_min_max(
        Pos2::new(v("x0", c.min.x), v("y0", c.min.y)),
        Pos2::new(v("x1", c.max.x), v("y1", c.max.y)),
    ))
}

/// Réserve une place dans la pile de dessin (sous ce qui suit) : le surlignage, connu après la mise en
/// page, y est posé par `poser`.
pub fn reserver(ui: &egui::Ui) -> ShapeIdx {
    ui.painter().add(Shape::Noop)
}

pub fn poser(ui: &egui::Ui, idx: ShapeIdx, forme: Shape) {
    ui.painter().set(idx, forme);
}

/// Petit titre de section en capitales espacées (« ÉPINGLÉS »).
pub fn titre_section(ui: &mut egui::Ui, texte: &str) {
    let p = Palette::de(ui);
    ui.add_space(10.0);
    ui.horizontal(|ui| {
        ui.add_space(10.0);
        ui.label(
            egui::RichText::new(texte.to_uppercase())
                .font(police_forte(10.5))
                .color(p.texte_faible)
                .extra_letter_spacing(0.8),
        );
    });
    ui.add_space(2.0);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn initiales_des_projets() {
        assert_eq!(initiales("api-facturation"), "AF");
        assert_eq!(initiales("homelab"), "HO");
        assert_eq!(initiales("session dock v2"), "SD");
        assert_eq!(initiales("été"), "ÉT");
        assert_eq!(initiales("--"), "?");
    }

    #[test]
    fn teinte_stable() {
        assert_eq!(teinte("homelab"), teinte("homelab"));
        let differentes: std::collections::HashSet<_> = [
            "site-vitrine",
            "api-facturation",
            "notes-perso",
            "homelab",
            "session-dock",
        ]
        .iter()
        .map(|n| teinte(n))
        .collect();
        assert!(differentes.len() >= 3, "trop peu de couleurs distinctes");
    }
}
