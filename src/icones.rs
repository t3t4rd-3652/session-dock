//! Jeu d'icônes au trait de l'interface, dessinées en tracés vectoriels (aucune police d'icônes ni
//! image) : nettes à toutes les tailles et à toutes les échelles d'affichage, dans la couleur du texte.
//!
//! Chaque icône est décrite sur une grille de 24 × 24 (traits arrondis, épaisseur proportionnelle à la
//! taille), puis ramenée au rectangle demandé.

use eframe::egui::{self, Color32, Pos2, Rect, Shape, Stroke, Vec2, epaint::PathStroke};
use std::f32::consts::TAU;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Icone {
    Recherche,
    Actualiser,
    Reglages,
    Epingle,
    Ouvrir,
    Reprendre,
    FermerFenetre,
    Menu,
    Alerte,
    Horloge,
    Dossier,
    Windows,
    Terminal,
    Info,
    Soleil,
    Lune,
    Ecran,
    Coche,
    Croix,
    Filtre,
    Tri,
    Exporter,
    Conversation,
    Etoile,
    Liste,
    Oeil,
    /// Logo de VS Code, simplifié : formes pleines qui se recouvrent (couleur opaque attendue).
    VsCode,
    /// Logo de Zed, simplifié : un « Z » dont les branches forment le cadre.
    Zed,
}

impl Icone {
    pub const TOUTES: [Icone; 28] = [
        Icone::Recherche,
        Icone::Actualiser,
        Icone::Reglages,
        Icone::Epingle,
        Icone::Ouvrir,
        Icone::Reprendre,
        Icone::FermerFenetre,
        Icone::Menu,
        Icone::Alerte,
        Icone::Horloge,
        Icone::Dossier,
        Icone::Windows,
        Icone::Terminal,
        Icone::Info,
        Icone::Soleil,
        Icone::Lune,
        Icone::Ecran,
        Icone::Coche,
        Icone::Croix,
        Icone::Filtre,
        Icone::Tri,
        Icone::Exporter,
        Icone::Conversation,
        Icone::Etoile,
        Icone::Liste,
        Icone::Oeil,
        Icone::VsCode,
        Icone::Zed,
    ];
}

/// Traceur sur la grille 24 × 24 d'un rectangle.
struct Trace<'a> {
    formes: &'a mut Vec<Shape>,
    origine: Pos2,
    echelle: f32,
    trait_: Stroke,
    couleur: Color32,
}

impl Trace<'_> {
    fn p(&self, x: f32, y: f32) -> Pos2 {
        self.origine + Vec2::new(x, y) * self.echelle
    }
    fn ligne(&mut self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.p(x, y)).collect();
        self.formes
            .push(Shape::line(v, PathStroke::from(self.trait_)));
    }
    fn fermee(&mut self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.p(x, y)).collect();
        self.formes
            .push(Shape::closed_line(v, PathStroke::from(self.trait_)));
    }
    fn pleine(&mut self, pts: &[(f32, f32)]) {
        let v: Vec<Pos2> = pts.iter().map(|&(x, y)| self.p(x, y)).collect();
        self.formes
            .push(Shape::convex_polygon(v, self.couleur, Stroke::NONE));
    }
    fn cercle(&mut self, x: f32, y: f32, r: f32) {
        self.formes.push(Shape::circle_stroke(
            self.p(x, y),
            r * self.echelle,
            self.trait_,
        ));
    }
    fn point(&mut self, x: f32, y: f32, r: f32) {
        self.formes.push(Shape::circle_filled(
            self.p(x, y),
            r * self.echelle,
            self.couleur,
        ));
    }
    /// Arc de `a0` à `a1` (en tours : 0 = droite, 0,25 = bas), sens horaire à l'écran.
    fn arc(&mut self, x: f32, y: f32, r: f32, a0: f32, a1: f32) -> Vec<(f32, f32)> {
        let n = ((a1 - a0).abs() * 48.0).ceil().max(2.0) as usize;
        let pts: Vec<(f32, f32)> = (0..=n)
            .map(|i| {
                let a = (a0 + (a1 - a0) * i as f32 / n as f32) * TAU;
                (x + r * a.cos(), y + r * a.sin())
            })
            .collect();
        self.ligne(&pts);
        pts
    }
    fn rect(&mut self, x0: f32, y0: f32, x1: f32, y1: f32, r: f32) {
        let rect = Rect::from_min_max(self.p(x0, y0), self.p(x1, y1));
        self.formes.push(Shape::rect_stroke(
            rect,
            r * self.echelle,
            self.trait_,
            egui::StrokeKind::Middle,
        ));
    }
}

/// Formes de l'icône dans `rect` (carré conseillé), dans la couleur donnée.
pub fn formes(icone: Icone, rect: Rect, couleur: Color32) -> Vec<Shape> {
    let cote = rect.width().min(rect.height());
    let echelle = cote / 24.0;
    let origine = rect.center() - Vec2::splat(cote / 2.0);
    // trait de 1,75 sur la grille, jamais sous 1,2 px réel (lisibilité en 14 px)
    let epaisseur = (1.75 * echelle).max(1.2);
    let mut formes = Vec::new();
    let mut t = Trace {
        formes: &mut formes,
        origine,
        echelle,
        trait_: Stroke::new(epaisseur, couleur),
        couleur,
    };
    match icone {
        Icone::Recherche => {
            t.cercle(10.5, 10.5, 6.5);
            t.ligne(&[(15.3, 15.3), (20.5, 20.5)]);
        }
        Icone::Actualiser => {
            // arc ouvert en haut à droite, pointe de flèche au bout, dans le sens de rotation
            let fin = 0.86;
            t.arc(12.0, 12.0, 7.5, 0.06, fin);
            let a = fin * TAU;
            let (x, y) = (12.0 + 7.5 * a.cos(), 12.0 + 7.5 * a.sin());
            let (dx, dy) = (-a.sin(), a.cos()); // tangente
            let (nx, ny) = (-dy, dx); // normale
            let pointe = (x + dx * 1.5, y + dy * 1.5);
            t.ligne(&[
                (
                    pointe.0 - dx * 4.5 + nx * 3.8,
                    pointe.1 - dy * 4.5 + ny * 3.8,
                ),
                pointe,
                (
                    pointe.0 - dx * 4.5 - nx * 3.8,
                    pointe.1 - dy * 4.5 - ny * 3.8,
                ),
            ]);
        }
        Icone::Reglages => {
            for (y, k) in [(6.5, 9.0), (12.0, 15.0), (17.5, 7.5)] {
                t.ligne(&[(3.5, y), (20.5, y)]);
                t.point(k, y, 2.6);
            }
        }
        Icone::Epingle => {
            t.ligne(&[(8.5, 3.5), (15.5, 3.5)]);
            t.ligne(&[
                (10.0, 3.5),
                (10.0, 9.0),
                (6.5, 13.5),
                (17.5, 13.5),
                (14.0, 9.0),
                (14.0, 3.5),
            ]);
            t.ligne(&[(12.0, 13.5), (12.0, 20.5)]);
        }
        Icone::Ouvrir => {
            t.ligne(&[
                (11.0, 5.5),
                (6.0, 5.5),
                (4.5, 7.0),
                (4.5, 18.0),
                (6.0, 19.5),
                (17.0, 19.5),
                (18.5, 18.0),
                (18.5, 13.0),
            ]);
            t.ligne(&[(11.0, 13.0), (20.0, 4.0)]);
            t.ligne(&[(14.0, 4.0), (20.0, 4.0), (20.0, 10.0)]);
        }
        Icone::Reprendre => {
            t.pleine(&[(8.0, 4.8), (19.5, 12.0), (8.0, 19.2)]);
        }
        Icone::FermerFenetre => {
            t.rect(3.5, 5.0, 20.5, 19.0, 2.5);
            t.ligne(&[(3.5, 9.0), (20.5, 9.0)]);
            t.ligne(&[(9.5, 11.5), (14.5, 16.5)]);
            t.ligne(&[(14.5, 11.5), (9.5, 16.5)]);
        }
        Icone::Menu => {
            for x in [5.5, 12.0, 18.5] {
                t.point(x, 12.0, 1.7);
            }
        }
        Icone::Alerte => {
            t.fermee(&[(12.0, 3.5), (21.0, 19.5), (3.0, 19.5)]);
            t.ligne(&[(12.0, 9.5), (12.0, 13.5)]);
            t.point(12.0, 16.6, 1.2);
        }
        Icone::Horloge => {
            t.cercle(12.0, 12.0, 8.5);
            t.ligne(&[(12.0, 7.0), (12.0, 12.0), (15.5, 14.2)]);
        }
        Icone::Dossier => {
            t.fermee(&[
                (3.5, 6.0),
                (9.0, 6.0),
                (11.0, 8.0),
                (20.5, 8.0),
                (20.5, 18.5),
                (3.5, 18.5),
            ]);
        }
        Icone::Windows => {
            for (x, y) in [(4.0, 4.0), (13.0, 4.0), (4.0, 13.0), (13.0, 13.0)] {
                t.rect(x, y, x + 7.0, y + 7.0, 1.2);
            }
        }
        Icone::Terminal => {
            t.rect(3.0, 4.5, 21.0, 19.5, 2.5);
            t.ligne(&[(7.0, 9.5), (10.0, 12.0), (7.0, 14.5)]);
            t.ligne(&[(12.0, 15.0), (16.5, 15.0)]);
        }
        Icone::Info => {
            t.cercle(12.0, 12.0, 8.5);
            t.ligne(&[(12.0, 11.0), (12.0, 16.5)]);
            t.point(12.0, 7.9, 1.2);
        }
        Icone::Soleil => {
            t.cercle(12.0, 12.0, 4.0);
            for i in 0..8 {
                let a = i as f32 / 8.0 * TAU;
                let (c, s) = (a.cos(), a.sin());
                t.ligne(&[
                    (12.0 + 7.0 * c, 12.0 + 7.0 * s),
                    (12.0 + 9.0 * c, 12.0 + 9.0 * s),
                ]);
            }
        }
        Icone::Lune => {
            // croissant : grand arc extérieur, petit arc intérieur
            t.arc(12.0, 12.0, 8.0, 0.08, 0.82);
            t.arc(15.6, 9.2, 6.0, 0.47, 0.13);
        }
        Icone::Ecran => {
            t.rect(3.0, 4.5, 21.0, 16.0, 2.0);
            t.ligne(&[(8.5, 20.0), (15.5, 20.0)]);
            t.ligne(&[(12.0, 16.0), (12.0, 20.0)]);
        }
        Icone::Coche => {
            t.ligne(&[(5.0, 12.5), (10.0, 17.0), (19.0, 7.0)]);
        }
        Icone::Croix => {
            t.ligne(&[(6.5, 6.5), (17.5, 17.5)]);
            t.ligne(&[(17.5, 6.5), (6.5, 17.5)]);
        }
        Icone::Filtre => {
            t.fermee(&[
                (4.0, 5.0),
                (20.0, 5.0),
                (14.0, 12.5),
                (14.0, 19.0),
                (10.0, 17.0),
                (10.0, 12.5),
            ]);
        }
        Icone::Tri => {
            t.ligne(&[(7.5, 4.0), (7.5, 20.0)]);
            t.ligne(&[(4.0, 16.5), (7.5, 20.0), (11.0, 16.5)]);
            t.ligne(&[(16.5, 20.0), (16.5, 4.0)]);
            t.ligne(&[(13.0, 7.5), (16.5, 4.0), (20.0, 7.5)]);
        }
        Icone::Exporter => {
            t.ligne(&[(4.0, 14.0), (4.0, 19.5), (20.0, 19.5), (20.0, 14.0)]);
            t.ligne(&[(12.0, 15.0), (12.0, 3.5)]);
            t.ligne(&[(7.5, 8.0), (12.0, 3.5), (16.5, 8.0)]);
        }
        Icone::Conversation => {
            t.ligne(&[
                (7.5, 16.0),
                (6.0, 16.0),
                (3.5, 13.5),
                (3.5, 6.5),
                (6.0, 4.0),
                (18.0, 4.0),
                (20.5, 6.5),
                (20.5, 13.5),
                (18.0, 16.0),
                (12.5, 16.0),
                (7.5, 20.0),
                (7.5, 16.0),
            ]);
        }
        Icone::Etoile => {
            let pts: Vec<(f32, f32)> = (0..10)
                .map(|i| {
                    let a = (i as f32 / 10.0 - 0.25) * TAU;
                    let r = if i % 2 == 0 { 8.8 } else { 3.9 };
                    (12.0 + r * a.cos(), 12.8 + r * a.sin())
                })
                .collect();
            t.fermee(&pts);
        }
        Icone::Liste => {
            for y in [6.5, 12.0, 17.5] {
                t.point(4.8, y, 1.3);
                t.ligne(&[(8.5, y), (20.0, y)]);
            }
        }
        Icone::Oeil => {
            t.arc(12.0, 19.0, 11.0, 0.62, 0.88);
            t.arc(12.0, 5.0, 11.0, 0.12, 0.38);
            t.cercle(12.0, 12.0, 3.0);
        }
        Icone::VsCode => {
            // Silhouette du logo (ruban replié) : un panneau à droite et deux bandes qui se croisent à
            // gauche, en laissant l'encoche « < » contre le panneau. Tracée sur une grille 0..24 ramenée
            // dans 3..21 ; trois polygones convexes qui se recouvrent.
            let g = |pts: &[(f32, f32)]| -> Vec<(f32, f32)> {
                pts.iter()
                    .map(|&(x, y)| (3.0 + 0.75 * x, 3.0 + 0.75 * y))
                    .collect()
            };
            // panneau
            t.pleine(&g(&[
                (17.7, 0.34),
                (23.15, 2.59),
                (24.0, 3.94),
                (24.0, 20.06),
                (23.15, 21.41),
                (17.7, 23.66),
            ]));
            // bande du bas du panneau vers le haut à gauche
            t.pleine(&g(&[
                (18.0, 17.45),
                (2.93, 6.0),
                (1.65, 6.06),
                (0.33, 7.26),
                (0.33, 8.74),
                (3.9, 12.0),
                (16.5, 23.5),
                (18.0, 23.8),
            ]));
            // bande du haut du panneau vers le bas à gauche (symétrique)
            t.pleine(&g(&[
                (18.0, 6.55),
                (2.93, 18.0),
                (1.65, 17.94),
                (0.33, 16.74),
                (0.33, 15.26),
                (3.9, 12.0),
                (16.5, 0.5),
                (18.0, 0.2),
            ]));
        }
        Icone::Zed => {
            // « Z » prolongé : côté gauche, haut, diagonale, bas, côté droit ; puis le cadre intérieur.
            t.ligne(&[
                (3.5, 16.0),
                (3.5, 3.5),
                (20.5, 3.5),
                (3.5, 20.5),
                (20.5, 20.5),
                (20.5, 8.0),
            ]);
            // crochets intérieurs écartés de la diagonale (sinon le logo se lit comme une case barrée)
            t.ligne(&[(8.0, 12.0), (8.0, 8.0), (13.0, 8.0)]);
            t.ligne(&[(16.0, 12.0), (16.0, 16.0), (11.0, 16.0)]);
        }
    }
    formes
}

/// Dessine l'icône dans `rect`.
pub fn dessiner(painter: &egui::Painter, icone: Icone, rect: Rect, couleur: Color32) {
    painter.extend(formes(icone, rect, couleur));
}

/// Icône seule, de `taille` points, dans le flux de l'interface.
pub fn icone(ui: &mut egui::Ui, icone: Icone, taille: f32, couleur: Color32) -> egui::Response {
    let (rect, rep) = ui.allocate_exact_size(Vec2::splat(taille), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        dessiner(ui.painter(), icone, rect, couleur);
    }
    rep
}

/// Roue d'attente : arc qui tourne (couleur de l'accent), redessinée tant qu'elle est visible.
pub fn roue(ui: &mut egui::Ui, taille: f32, couleur: Color32) -> egui::Response {
    let (rect, rep) = ui.allocate_exact_size(Vec2::splat(taille), egui::Sense::hover());
    if ui.is_rect_visible(rect) {
        let t = ui.input(|i| i.time) as f32;
        let debut = (t * 1.1).fract();
        let longueur = 0.18 + 0.12 * (t * 2.3).sin().abs();
        let r = taille * 0.38;
        let n = 24;
        let pts: Vec<Pos2> = (0..=n)
            .map(|i| {
                let a = (debut + longueur * i as f32 / n as f32) * TAU;
                rect.center() + Vec2::new(a.cos(), a.sin()) * r
            })
            .collect();
        ui.painter().add(Shape::line(
            pts,
            PathStroke::new((taille / 9.0).max(1.5), couleur),
        ));
        ui.ctx().request_repaint();
    }
    rep
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Chaque icône dessine quelque chose et reste dans son rectangle (marge de trait comprise).
    #[test]
    fn icones_dans_leur_cadre() {
        let rect = Rect::from_min_size(Pos2::new(100.0, 50.0), Vec2::splat(24.0));
        for i in Icone::TOUTES {
            let f = formes(i, rect, Color32::WHITE);
            assert!(!f.is_empty(), "{i:?} vide");
            let b = f
                .iter()
                .fold(Rect::NOTHING, |b, s| b.union(s.visual_bounding_rect()));
            assert!(rect.expand(1.5).contains_rect(b), "{i:?} déborde : {b:?}");
        }
    }

    #[test]
    fn echelle_proportionnelle() {
        let petit = Rect::from_min_size(Pos2::ZERO, Vec2::splat(12.0));
        let grand = Rect::from_min_size(Pos2::ZERO, Vec2::splat(48.0));
        let b = |r| {
            formes(Icone::Recherche, r, Color32::WHITE)
                .iter()
                .fold(Rect::NOTHING, |b, s| b.union(s.visual_bounding_rect()))
        };
        let (bp, bg) = (b(petit), b(grand));
        assert!(bg.width() > 3.0 * bp.width(), "{bp:?} / {bg:?}");
    }
}
