//! Apparence de l'interface : familles de couleurs (chacune en clair et en sombre), polices, espacements
//! et icône de la fenêtre. Les couleurs ne s'écrivent qu'ici : l'interface lit `Palette::de(ui)`.
//!
//! Deux réglages indépendants : la famille (« Atelier cuivre » par défaut, « Horizon cobalt »,
//! « Jardin de veille », « Graphite ») et le mode (suivre Windows, clair, sombre).

use eframe::egui::{
    self, Color32, CornerRadius, FontData, FontDefinitions, FontFamily, FontId, Margin, Shadow,
    Stroke, TextStyle, Theme, Vec2,
};
use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

/// Jetons de couleur d'une palette.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct Palette {
    pub sombre: bool,
    /// Fond de l'espace de travail.
    pub fond: Color32,
    /// Barre d'outils et barre d'état.
    pub barre: Color32,
    /// Cartes et listes.
    pub surface: Color32,
    /// Survol d'une ligne.
    pub surface_survol: Color32,
    /// Champ de saisie, fonds discrets.
    pub saisie: Color32,
    pub bord: Color32,
    /// Bordure des cartes et des boutons.
    pub bord_fort: Color32,
    pub texte: Color32,
    pub texte_doux: Color32,
    pub texte_faible: Color32,
    pub accent: Color32,
    pub accent_survol: Color32,
    /// Texte de couleur d'accent posé sur une surface.
    pub accent_texte: Color32,
    /// Texte posé sur l'accent.
    pub sur_accent: Color32,
    /// Fond d'une sélection.
    pub accent_doux: Color32,
    pub succes: Color32,
    pub succes_doux: Color32,
    pub alerte: Color32,
    pub alerte_doux: Color32,
    pub danger: Color32,
    pub danger_doux: Color32,
    pub ombre: Color32,
    /// Volet des projets (souvent plus foncé que l'espace de travail).
    pub volet: Color32,
    pub volet_texte: Color32,
    pub volet_texte_doux: Color32,
    pub volet_survol: Color32,
    pub volet_actif: Color32,
    pub volet_bord: Color32,
    pub volet_compteur: Color32,
    pub volet_accent: Color32,
}

const fn c(rgb: u32) -> Color32 {
    Color32::from_rgb((rgb >> 16) as u8, (rgb >> 8) as u8, rgb as u8)
}

const OMBRE_CLAIRE: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 16);
const OMBRE_SOMBRE: Color32 = Color32::from_rgba_premultiplied(0, 0, 0, 70);

/// Atelier cuivre, clair : crème, volet brun, accent cuivre.
pub const CUIVRE_CLAIR: Palette = Palette {
    sombre: false,
    fond: c(0xFCF4E8),
    barre: c(0xFFF8EF),
    surface: c(0xFFFCF6),
    surface_survol: c(0xFAEDDF),
    saisie: c(0xFBEEE2),
    bord: c(0xE1CDBD),
    bord_fort: c(0xC6A490),
    texte: c(0x35241F),
    texte_doux: c(0x634A42),
    texte_faible: c(0x8A6F65),
    accent: c(0x8D3E22),
    accent_survol: c(0x74311B),
    accent_texte: c(0x85381D),
    sur_accent: c(0xFFFFFF),
    accent_doux: c(0xF9DCC6),
    succes: c(0x176344),
    succes_doux: c(0xDDF3E7),
    alerte: c(0x794707),
    alerte_doux: c(0xFFF0CA),
    danger: c(0x9E303A),
    danger_doux: c(0xFBE8E9),
    ombre: OMBRE_CLAIRE,
    volet: c(0x412924),
    volet_texte: c(0xFFF0E1),
    volet_texte_doux: c(0xE0BFAA),
    volet_survol: c(0x573730),
    volet_actif: c(0x654033),
    volet_bord: c(0x6C473B),
    volet_compteur: c(0x543831),
    volet_accent: c(0xFFBE91),
};

pub const CUIVRE_SOMBRE: Palette = Palette {
    sombre: true,
    fond: c(0x28201E),
    barre: c(0x302522),
    surface: c(0x302521),
    surface_survol: c(0x453128),
    saisie: c(0x362A26),
    bord: c(0x594239),
    bord_fort: c(0x63463C),
    texte: c(0xFFF1E7),
    texte_doux: c(0xDCBEB1),
    texte_faible: c(0xA88E83),
    accent: c(0xFFB287),
    accent_survol: c(0xFFC5A1),
    accent_texte: c(0xFFC5A4),
    sur_accent: c(0x3B2117),
    accent_doux: c(0x54382D),
    succes: c(0x9BE4B7),
    succes_doux: c(0x193A2D),
    alerte: c(0xFFD587),
    alerte_doux: c(0x40331E),
    danger: c(0xFFB1B8),
    danger_doux: c(0x42272D),
    ombre: OMBRE_SOMBRE,
    volet: c(0x211614),
    volet_texte: c(0xFFEBDD),
    volet_texte_doux: c(0xDEB7A3),
    volet_survol: c(0x412923),
    volet_actif: c(0x58352A),
    volet_bord: c(0x49312A),
    volet_compteur: c(0x3C2924),
    volet_accent: c(0xFFBD94),
};

/// Horizon cobalt : Windows 11, accent bleu.
pub const COBALT_CLAIR: Palette = Palette {
    sombre: false,
    fond: c(0xF3F5F9),
    barre: c(0xFFFFFF),
    surface: c(0xFFFFFF),
    surface_survol: c(0xF1F5FB),
    saisie: c(0xF1F4F9),
    bord: c(0xE0E6EE),
    bord_fort: c(0xC9D3E0),
    texte: c(0x0F172A),
    texte_doux: c(0x475569),
    texte_faible: c(0x7A8699),
    accent: c(0x2851C7),
    accent_survol: c(0x1F42A6),
    accent_texte: c(0x2851C7),
    sur_accent: c(0xFFFFFF),
    accent_doux: c(0xE3EBFF),
    succes: c(0x0B6B47),
    succes_doux: c(0xDDF5EC),
    alerte: c(0x8A4B00),
    alerte_doux: c(0xFDF0DC),
    danger: c(0xB4232F),
    danger_doux: c(0xFDE6E6),
    ombre: OMBRE_CLAIRE,
    volet: c(0xEAEFF7),
    volet_texte: c(0x0F172A),
    volet_texte_doux: c(0x475569),
    volet_survol: c(0xDDE5F2),
    volet_actif: c(0xD3E0FB),
    volet_bord: c(0xD5DEEA),
    volet_compteur: c(0xDCE3EE),
    volet_accent: c(0x2851C7),
};

pub const COBALT_SOMBRE: Palette = Palette {
    sombre: true,
    fond: c(0x0E131B),
    barre: c(0x141B26),
    surface: c(0x171E2A),
    surface_survol: c(0x1E2735),
    saisie: c(0x1B2330),
    bord: c(0x283244),
    bord_fort: c(0x334058),
    texte: c(0xE6EAF2),
    texte_doux: c(0xA3AEC0),
    texte_faible: c(0x6F7D92),
    accent: c(0x9BB5FF),
    accent_survol: c(0xB5C8FF),
    accent_texte: c(0xA9C0FF),
    sur_accent: c(0x0E1A3A),
    accent_doux: c(0x1C2F52),
    succes: c(0x6EE7B7),
    succes_doux: c(0x123828),
    alerte: c(0xFCD27A),
    alerte_doux: c(0x3A2A10),
    danger: c(0xFCA5AE),
    danger_doux: c(0x3B1717),
    ombre: OMBRE_SOMBRE,
    volet: c(0x0B1017),
    volet_texte: c(0xE6EAF2),
    volet_texte_doux: c(0x9AA6B8),
    volet_survol: c(0x161E2A),
    volet_actif: c(0x1C2F52),
    volet_bord: c(0x1F2836),
    volet_compteur: c(0x1C2430),
    volet_accent: c(0x9BB5FF),
};

/// Jardin de veille : jade, ambiance douce.
pub const JARDIN_CLAIR: Palette = Palette {
    sombre: false,
    fond: c(0xE9F4EE),
    barre: c(0xF3FAF5),
    surface: c(0xF9FDFB),
    surface_survol: c(0xEAF6EE),
    saisie: c(0xEBF4EF),
    bord: c(0xCADFD4),
    bord_fort: c(0xACCDBD),
    texte: c(0x183830),
    texte_doux: c(0x49665D),
    texte_faible: c(0x6F8A81),
    accent: c(0x176B53),
    accent_survol: c(0x115943),
    accent_texte: c(0x17634E),
    sur_accent: c(0xFFFFFF),
    accent_doux: c(0xD3EEDF),
    succes: c(0x176344),
    succes_doux: c(0xDDF3E7),
    alerte: c(0x794707),
    alerte_doux: c(0xFFF0CA),
    danger: c(0x9E303A),
    danger_doux: c(0xFBE8E9),
    ombre: OMBRE_CLAIRE,
    volet: c(0xF5FCF8),
    volet_texte: c(0x23453B),
    volet_texte_doux: c(0x46685D),
    volet_survol: c(0xE6F3EB),
    volet_actif: c(0xD9EEE2),
    volet_bord: c(0xC4DED0),
    volet_compteur: c(0xE0EFE6),
    volet_accent: c(0x176B53),
};

pub const JARDIN_SOMBRE: Palette = Palette {
    sombre: true,
    fond: c(0x142722),
    barre: c(0x1C312B),
    surface: c(0x20382F),
    surface_survol: c(0x29463C),
    saisie: c(0x233B33),
    bord: c(0x3B5E52),
    bord_fort: c(0x3A6153),
    texte: c(0xECFAF1),
    texte_doux: c(0xBDD6CB),
    texte_faible: c(0x8AA79B),
    accent: c(0x8BE1BE),
    accent_survol: c(0xA7EBCF),
    accent_texte: c(0xAAF0D0),
    sur_accent: c(0x123429),
    accent_doux: c(0x2C5144),
    succes: c(0x9BE4B7),
    succes_doux: c(0x193A2D),
    alerte: c(0xFFD587),
    alerte_doux: c(0x40331E),
    danger: c(0xFFB1B8),
    danger_doux: c(0x42272D),
    ombre: OMBRE_SOMBRE,
    volet: c(0x1D352D),
    volet_texte: c(0xE5F8ED),
    volet_texte_doux: c(0xBFDAD0),
    volet_survol: c(0x29463C),
    volet_actif: c(0x2C5142),
    volet_bord: c(0x365C4E),
    volet_compteur: c(0x29453A),
    volet_accent: c(0x9CE9C6),
};

/// Graphite : neutre, volet anthracite, accent sarcelle.
pub const GRAPHITE_CLAIR: Palette = Palette {
    sombre: false,
    fond: c(0xF3F4F6),
    barre: c(0xFFFFFF),
    surface: c(0xFFFFFF),
    surface_survol: c(0xF1F3F5),
    saisie: c(0xF3F4F6),
    bord: c(0xE3E6EA),
    bord_fort: c(0xCBD2D9),
    texte: c(0x111827),
    texte_doux: c(0x4B5563),
    texte_faible: c(0x7C8592),
    accent: c(0x0F766E),
    accent_survol: c(0x0B5E58),
    accent_texte: c(0x0F766E),
    sur_accent: c(0xFFFFFF),
    accent_doux: c(0xD5F2EE),
    succes: c(0x15803D),
    succes_doux: c(0xDCFCE7),
    alerte: c(0x92400E),
    alerte_doux: c(0xFEF3C7),
    danger: c(0xB91C1C),
    danger_doux: c(0xFEE2E2),
    ombre: OMBRE_CLAIRE,
    volet: c(0x1F2329),
    volet_texte: c(0xF3F4F6),
    volet_texte_doux: c(0xB8BEC7),
    volet_survol: c(0x2B3038),
    volet_actif: c(0x353C46),
    volet_bord: c(0x343A42),
    volet_compteur: c(0x2E333B),
    volet_accent: c(0x5EEAD4),
};

pub const GRAPHITE_SOMBRE: Palette = Palette {
    sombre: true,
    fond: c(0x0D1117),
    barre: c(0x151A21),
    surface: c(0x161B22),
    surface_survol: c(0x1F2630),
    saisie: c(0x1B2129),
    bord: c(0x2A313B),
    bord_fort: c(0x3A424D),
    texte: c(0xE6EDF3),
    texte_doux: c(0xA9B4C0),
    texte_faible: c(0x76808B),
    accent: c(0x2DD4BF),
    accent_survol: c(0x5EEAD4),
    accent_texte: c(0x5EEAD4),
    sur_accent: c(0x06302B),
    accent_doux: c(0x103A36),
    succes: c(0x86EFAC),
    succes_doux: c(0x12301F),
    alerte: c(0xFCD34D),
    alerte_doux: c(0x3A2E0F),
    danger: c(0xFCA5A5),
    danger_doux: c(0x3B1515),
    ombre: OMBRE_SOMBRE,
    volet: c(0x0A0E13),
    volet_texte: c(0xE6EDF3),
    volet_texte_doux: c(0x9AA4AF),
    volet_survol: c(0x161C24),
    volet_actif: c(0x1D2B2C),
    volet_bord: c(0x1E252E),
    volet_compteur: c(0x1A2027),
    volet_accent: c(0x5EEAD4),
};

/// Famille de couleurs choisie dans les réglages.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Famille {
    Cuivre,
    Cobalt,
    Jardin,
    Graphite,
}

impl Famille {
    pub const TOUTES: [Famille; 4] = [
        Famille::Cuivre,
        Famille::Cobalt,
        Famille::Jardin,
        Famille::Graphite,
    ];

    /// Valeur enregistrée dans les réglages ; inconnue : Atelier cuivre.
    pub fn depuis(code: &str) -> Famille {
        match code {
            "cobalt" => Famille::Cobalt,
            "jardin" => Famille::Jardin,
            "graphite" => Famille::Graphite,
            _ => Famille::Cuivre,
        }
    }
    pub fn code(self) -> &'static str {
        match self {
            Famille::Cuivre => "cuivre",
            Famille::Cobalt => "cobalt",
            Famille::Jardin => "jardin",
            Famille::Graphite => "graphite",
        }
    }
    pub fn libelle(self) -> &'static str {
        match self {
            Famille::Cuivre => "Atelier cuivre",
            Famille::Cobalt => "Horizon cobalt",
            Famille::Jardin => "Jardin de veille",
            Famille::Graphite => "Graphite",
        }
    }
    pub fn palette(self, sombre: bool) -> Palette {
        match (self, sombre) {
            (Famille::Cuivre, false) => CUIVRE_CLAIR,
            (Famille::Cuivre, true) => CUIVRE_SOMBRE,
            (Famille::Cobalt, false) => COBALT_CLAIR,
            (Famille::Cobalt, true) => COBALT_SOMBRE,
            (Famille::Jardin, false) => JARDIN_CLAIR,
            (Famille::Jardin, true) => JARDIN_SOMBRE,
            (Famille::Graphite, false) => GRAPHITE_CLAIR,
            (Famille::Graphite, true) => GRAPHITE_SOMBRE,
        }
    }
}

/// Famille affichée (une seule fenêtre par processus).
static FAMILLE: AtomicU8 = AtomicU8::new(0);

pub fn famille() -> Famille {
    Famille::TOUTES[FAMILLE.load(Ordering::Relaxed) as usize % Famille::TOUTES.len()]
}

impl Palette {
    /// Palette du thème affiché par `ui`.
    pub fn de(ui: &egui::Ui) -> Palette {
        famille().palette(ui.visuals().dark_mode)
    }
    pub fn du_contexte(ctx: &egui::Context) -> Palette {
        famille().palette(ctx.global_style().visuals.dark_mode)
    }
}

/// Famille « semi-gras » (titres, boutons principaux) : Segoe UI Semibold si présente, sinon la police
/// proportionnelle par défaut.
pub fn semi_gras() -> FontFamily {
    FontFamily::Name("semi-gras".into())
}

pub fn police(taille: f32) -> FontId {
    FontId::new(taille, FontFamily::Proportional)
}

pub fn police_forte(taille: f32) -> FontId {
    FontId::new(taille, semi_gras())
}

/// Segoe UI (Windows) en tête des familles, les polices embarquées d'egui en secours (glyphes
/// manquants, émojis). Sans Segoe UI (autre système, CI) : polices embarquées seules.
pub fn polices() -> FontDefinitions {
    let mut f = FontDefinitions::default();
    let dossier = std::env::var_os("WINDIR")
        .map(std::path::PathBuf::from)
        .unwrap_or_else(|| "C:\\Windows".into())
        .join("Fonts");
    let lire = |nom: &str| std::fs::read(dossier.join(nom)).ok();
    let secours = f
        .families
        .get(&FontFamily::Proportional)
        .cloned()
        .unwrap_or_default();
    let mut proportionnelle = secours.clone();
    if let Some(o) = lire("segoeui.ttf") {
        f.font_data
            .insert("segoe".into(), Arc::new(FontData::from_owned(o)));
        proportionnelle.insert(0, "segoe".into());
    }
    let mut forte = secours;
    match lire("seguisb.ttf") {
        Some(o) => {
            f.font_data
                .insert("segoe-sb".into(), Arc::new(FontData::from_owned(o)));
            forte.insert(0, "segoe-sb".into());
        }
        None => forte = proportionnelle.clone(),
    }
    f.families.insert(FontFamily::Proportional, proportionnelle);
    f.families.insert(semi_gras(), forte);
    f
}

fn visuels(p: &Palette) -> egui::Visuals {
    let mut v = if p.sombre {
        egui::Visuals::dark()
    } else {
        egui::Visuals::light()
    };
    let r = CornerRadius::same(6);
    v.override_text_color = None;
    v.panel_fill = p.fond;
    v.window_fill = p.surface;
    v.window_stroke = Stroke::new(1.0, p.bord);
    v.window_corner_radius = CornerRadius::same(10);
    v.menu_corner_radius = CornerRadius::same(8);
    v.window_shadow = Shadow {
        offset: [0, 8],
        blur: 24,
        spread: 0,
        color: p.ombre,
    };
    v.popup_shadow = Shadow {
        offset: [0, 6],
        blur: 18,
        spread: 0,
        color: p.ombre,
    };
    v.faint_bg_color = p.surface_survol;
    v.extreme_bg_color = p.saisie;
    v.text_edit_bg_color = Some(p.saisie);
    v.code_bg_color = p.surface_survol;
    v.hyperlink_color = p.accent_texte;
    v.warn_fg_color = p.alerte;
    v.error_fg_color = p.danger;
    v.weak_text_color = Some(p.texte_faible);
    v.selection.bg_fill = p.accent_doux;
    v.selection.stroke = Stroke::new(1.0, p.accent_texte);
    let w = &mut v.widgets;
    w.noninteractive.bg_fill = p.surface;
    w.noninteractive.weak_bg_fill = p.surface;
    w.noninteractive.bg_stroke = Stroke::new(1.0, p.bord);
    w.noninteractive.fg_stroke = Stroke::new(1.0, p.texte);
    w.noninteractive.corner_radius = r;
    for (etat, fond, bord) in [
        (&mut w.inactive, p.surface, p.bord_fort),
        (&mut w.hovered, p.surface_survol, p.bord_fort),
        (&mut w.active, p.accent_doux, p.accent),
        (&mut w.open, p.surface_survol, p.bord_fort),
    ] {
        etat.bg_fill = fond;
        etat.weak_bg_fill = fond;
        etat.bg_stroke = Stroke::new(1.0, bord);
        etat.fg_stroke = Stroke::new(1.0, p.texte);
        etat.corner_radius = r;
        etat.expansion = 0.0;
    }
    v
}

/// Applique la famille `code` (palettes claire et sombre), les polices et les espacements.
pub fn appliquer(ctx: &egui::Context, code: &str) {
    let fam = Famille::depuis(code);
    let i = Famille::TOUTES.iter().position(|f| *f == fam).unwrap_or(0);
    FAMILLE.store(i as u8, Ordering::Relaxed);
    ctx.set_fonts(polices());
    for theme in [Theme::Light, Theme::Dark] {
        let p = fam.palette(theme == Theme::Dark);
        ctx.style_mut_of(theme, |s| {
            s.visuals = visuels(&p);
            s.text_styles = [
                (TextStyle::Small, police(11.5)),
                (TextStyle::Body, police(13.5)),
                (TextStyle::Button, police(13.5)),
                (TextStyle::Monospace, FontId::monospace(12.5)),
                (TextStyle::Heading, police_forte(19.0)),
            ]
            .into();
            s.spacing.item_spacing = Vec2::new(8.0, 6.0);
            s.spacing.button_padding = Vec2::new(10.0, 5.0);
            s.spacing.interact_size.y = 28.0;
            s.spacing.menu_margin = Margin::same(6);
            s.spacing.window_margin = Margin::same(12);
            // transitions douces des survols et des dépliages (s)
            s.animation_time = 0.15;
        });
    }
}

/// Change de famille sans recharger les polices.
pub fn changer_famille(ctx: &egui::Context, code: &str) {
    let fam = Famille::depuis(code);
    let i = Famille::TOUTES.iter().position(|f| *f == fam).unwrap_or(0);
    FAMILLE.store(i as u8, Ordering::Relaxed);
    for theme in [Theme::Light, Theme::Dark] {
        let p = fam.palette(theme == Theme::Dark);
        ctx.style_mut_of(theme, |s| s.visuals = visuels(&p));
    }
}

/// Icône de la fenêtre (barre de titre, barre des tâches, Alt+Tab), décodée du PNG embarqué.
pub fn icone_fenetre() -> Option<egui::IconData> {
    let octets: &[u8] = include_bytes!("../assets/icone-256.png");
    let mut d = png::Decoder::new(std::io::Cursor::new(octets));
    d.set_transformations(png::Transformations::EXPAND | png::Transformations::STRIP_16);
    let mut lecteur = d.read_info().ok()?;
    let mut tampon = vec![0; lecteur.output_buffer_size()?];
    let info = lecteur.next_frame(&mut tampon).ok()?;
    if info.color_type != png::ColorType::Rgba {
        return None;
    }
    tampon.truncate(info.buffer_size());
    Some(egui::IconData {
        rgba: tampon,
        width: info.width,
        height: info.height,
    })
}

/// Mélange linéaire de deux couleurs (`t` de 0 à 1) : transitions animées.
pub fn melange(a: Color32, b: Color32, t: f32) -> Color32 {
    let t = t.clamp(0.0, 1.0);
    let m = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t).round() as u8;
    Color32::from_rgba_premultiplied(
        m(a.r(), b.r()),
        m(a.g(), b.g()),
        m(a.b(), b.b()),
        m(a.a(), b.a()),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn icone_de_fenetre_decodee() {
        let i = icone_fenetre().expect("PNG de l'icône");
        assert_eq!((i.width, i.height, i.rgba.len()), (256, 256, 256 * 256 * 4));
        // coins transparents, centre opaque
        assert_eq!(i.rgba[3], 0);
        let centre = (128 * 256 + 128) * 4;
        assert_eq!(i.rgba[centre + 3], 255);
    }

    fn ratio(a: Color32, b: Color32) -> f64 {
        fn lum(c: Color32) -> f64 {
            let f = |x: u8| {
                let x = x as f64 / 255.0;
                if x <= 0.03928 {
                    x / 12.92
                } else {
                    ((x + 0.055) / 1.055).powf(2.4)
                }
            };
            0.2126 * f(c.r()) + 0.7152 * f(c.g()) + 0.0722 * f(c.b())
        }
        let (x, y) = (lum(a), lum(b));
        (x.max(y) + 0.05) / (x.min(y) + 0.05)
    }

    /// Contraste WCAG du texte sur ses fonds, pour les huit palettes (quatre familles × deux modes).
    #[test]
    fn contrastes_suffisants() {
        for f in Famille::TOUTES {
            for sombre in [false, true] {
                let p = f.palette(sombre);
                let nom = format!(
                    "{} {}",
                    f.libelle(),
                    if sombre { "sombre" } else { "clair" }
                );
                assert_eq!(p.sombre, sombre, "{nom}");
                for fond in [
                    p.fond,
                    p.barre,
                    p.surface,
                    p.surface_survol,
                    p.saisie,
                    p.accent_doux,
                ] {
                    assert!(ratio(p.texte, fond) >= 7.0, "{nom} : texte sur {fond:?}");
                    assert!(
                        ratio(p.texte_doux, fond) >= 4.5,
                        "{nom} : texte doux sur {fond:?}"
                    );
                    assert!(
                        ratio(p.accent_texte, fond) >= 3.0,
                        "{nom} : accent sur {fond:?}"
                    );
                }
                assert!(
                    ratio(p.texte_faible, p.surface) >= 3.0,
                    "{nom} : texte faible"
                );
                assert!(
                    ratio(p.sur_accent, p.accent) >= 4.5,
                    "{nom} : bouton principal"
                );
                for (c, f) in [
                    (p.succes, p.succes_doux),
                    (p.alerte, p.alerte_doux),
                    (p.danger, p.danger_doux),
                ] {
                    assert!(ratio(c, f) >= 4.5, "{nom} : badge {c:?} sur {f:?}");
                }
                for fond in [p.volet, p.volet_survol, p.volet_actif] {
                    assert!(
                        ratio(p.volet_texte, fond) >= 7.0,
                        "{nom} : volet sur {fond:?}"
                    );
                    assert!(
                        ratio(p.volet_texte_doux, fond) >= 4.5,
                        "{nom} : volet doux sur {fond:?}"
                    );
                }
                assert!(
                    ratio(p.volet_accent, p.volet_actif) >= 3.0,
                    "{nom} : liseré du volet"
                );
            }
        }
    }

    #[test]
    fn familles_codes_aller_retour() {
        for f in Famille::TOUTES {
            assert_eq!(Famille::depuis(f.code()), f);
        }
        assert_eq!(Famille::depuis("inconnue"), Famille::Cuivre);
    }

    #[test]
    fn melange_aux_bornes() {
        let (a, b) = (Color32::from_rgb(0, 0, 0), Color32::from_rgb(200, 100, 50));
        assert_eq!(melange(a, b, 0.0), a);
        assert_eq!(melange(a, b, 1.0), b);
        assert_eq!(melange(a, b, 0.5), Color32::from_rgb(100, 50, 25));
    }
}
