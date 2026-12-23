// Theme partage entre le visualiseur (GPUI) et la coquille (Win32).
// Inclus tel quel dans les deux avec include!(), pour un rendu identique au pixel pres.
// Aucune dependance : couleurs en 0xRRGGBB, tuiles de grain en RGBA (alpha non premultiplie).

/// Couleurs proposees : (cle, nom, teinte en degres, saturation 0..1).
pub const PRESETS: &[(&str, &str, f32, f32)] = &[
    ("gris", "Gris", 0.0, 0.0),
    ("prune", "Prune", 322.0, 0.30),
    ("rose", "Rose", 345.0, 0.48),
    ("lavande", "Lavande", 250.0, 0.42),
    ("bleu", "Bleu", 212.0, 0.48),
    ("menthe", "Menthe", 152.0, 0.36),
    ("sable", "Sable", 38.0, 0.48),
    ("ardoise", "Ardoise", 210.0, 0.16),
];
pub const TYPES_GRAIN: &[&str] = &["Grain", "Sable", "Denim", "Tweed"];
pub const MARGES: &[(&str, f32)] = &[("Sans", 0.0), ("Fine", 4.0), ("Normale", 8.0), ("Large", 12.0)];
pub const APPARENCES: &[&str] = &["Automatique", "Clair", "Sombre"];
pub const ZOOMS_OUVERTURE: &[&str] = &["100 %", "Largeur", "Page entière"];
pub const PLAFONDS: &[(&str, usize)] = &[("Sans plafond", 0), ("44 Mo", 44), ("64 Mo", 64)];
pub const TUILE: u32 = 128;
pub const COULEURS_PAGES: &[&str] = &["Normale", "Sépia", "Sombre", "Chaude"];
pub const MISES_EN_PAGE: &[&str] = &["Page, continu", "Page par page", "Deux pages, continu", "Deux pages", "Livre, continu", "Livre"];

#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Reglages {
    pub teinte: f32,
    pub saturation: f32,
    pub intensite: f32,
    pub degrade: bool,
    pub teinte2: f32,
    pub direction: f32,
    pub grain: f32,
    pub type_grain: usize,
    pub apparence: usize,
    pub marge: usize,
    pub zoom_ouverture: usize,
    pub plafond: usize,
    pub reprendre: bool,
    pub couleur_pages: usize,
    pub mise_en_page: usize,
    /// Un PDF ouvert rejoint la bibliotheque.
    pub ajout_auto: bool,
    /// Transitions de l'interface et du zoom.
    pub animations: bool,
    /// Commentaires affiches a droite ; sinon chacun apparait pres de son passage.
    pub notes: bool,
    /// Quand une nouvelle version sort (voir `maj::AUTOMATIQUE` et la suite), et canal (1 : beta).
    pub maj: usize,
    pub canal: usize,
}

impl Default for Reglages {
    fn default() -> Self {
        Self {
            teinte: 0.0, saturation: 0.0, intensite: 1.0, degrade: false, teinte2: 212.0, direction: 135.0,
            grain: 0.0, type_grain: 0, apparence: 0, marge: 2, zoom_ouverture: 0, plafond: 1, reprendre: false,
            couleur_pages: 0, mise_en_page: 0, ajout_auto: true, animations: true, notes: false,
            // Installees d'office, versions stables : rien a demander.
            maj: crate::maj::AUTOMATIQUE, canal: 0,
        }
    }
}

impl Reglages {
    pub fn lire(txt: &str) -> Self {
        let mut r = Self::default();
        let f = |v: &str, min: f32, max: f32, d: f32| v.parse::<f32>().map(|x| x.clamp(min, max)).unwrap_or(d);
        let u = |v: &str, n: usize, d: usize| v.parse::<usize>().map(|x| x.min(n - 1)).unwrap_or(d);
        for ligne in txt.lines() {
            let Some((k, v)) = ligne.split_once('=') else { continue };
            let v = v.trim();
            match k.trim() {
                // Ancien format : une couleur nommee.
                "couleur" => if let Some(p) = PRESETS.iter().find(|p| p.0 == v) { r.teinte = p.2; r.saturation = p.3; },
                "teinte" => r.teinte = f(v, 0.0, 360.0, r.teinte),
                "saturation" => r.saturation = f(v, 0.0, 1.0, r.saturation),
                "intensite" => r.intensite = f(v, 0.0, 1.0, r.intensite),
                "degrade" => r.degrade = v == "1",
                "teinte2" => r.teinte2 = f(v, 0.0, 360.0, r.teinte2),
                "direction" => r.direction = f(v, 0.0, 360.0, r.direction),
                // Ancien format : niveau 0..3 ; nouveau : 0..1.
                "grain" => r.grain = if v.contains('.') { f(v, 0.0, 1.0, 0.0) } else { [0.0, 0.35, 0.6, 0.9][u(v, 4, 0)] },
                "type_grain" => r.type_grain = u(v, TYPES_GRAIN.len(), 0),
                "apparence" => r.apparence = match v { "clair" => 1, "sombre" => 2, _ => 0 },
                "marge" => r.marge = u(v, MARGES.len(), 2),
                "zoom_ouverture" => r.zoom_ouverture = u(v, ZOOMS_OUVERTURE.len(), 0),
                "plafond" => r.plafond = u(v, PLAFONDS.len(), 1),
                "reprendre" => r.reprendre = v == "1",
                "couleur_pages" => r.couleur_pages = u(v, COULEURS_PAGES.len(), 0),
                "mise_en_page" => r.mise_en_page = u(v, MISES_EN_PAGE.len(), 0),
                "ajout_auto" => r.ajout_auto = v != "0",
                "animations" => r.animations = v != "0",
                "commentaires" => r.notes = v == "1",
                "maj" => r.maj = u(v, 4, r.maj),
                "canal" => r.canal = u(v, 2, 0),
                _ => {}
            }
        }
        // Reglages d'avant : la question n'avait pas eu de reponse.
        if r.maj == 0 { (r.maj, r.canal) = (Self::default().maj, 0); }
        r
    }

    pub fn ecrire(&self) -> String {
        format!(
            "teinte={:.1}\nsaturation={:.3}\nintensite={:.3}\ndegrade={}\nteinte2={:.1}\ndirection={:.0}\ngrain={:.3}\ntype_grain={}\napparence={}\nmarge={}\nzoom_ouverture={}\nplafond={}\nreprendre={}\ncouleur_pages={}\nmise_en_page={}\najout_auto={}\nanimations={}\ncommentaires={}\nmaj={}\ncanal={}\n",
            self.teinte, self.saturation, self.intensite, self.degrade as u8, self.teinte2, self.direction,
            self.grain, self.type_grain, ["auto", "clair", "sombre"][self.apparence], self.marge,
            self.zoom_ouverture, self.plafond, self.reprendre as u8, self.couleur_pages, self.mise_en_page,
            self.ajout_auto as u8, self.animations as u8, self.notes as u8, self.maj, self.canal
        )
    }

    /// Nombre de reglages qui different de la valeur par defaut.
    pub fn differences(&self) -> usize {
        let d = Self::default();
        let f = |a: f32, b: f32| (a - b).abs() > 0.001;
        [
            f(self.teinte, d.teinte), f(self.saturation, d.saturation), f(self.intensite, d.intensite),
            self.degrade != d.degrade, f(self.teinte2, d.teinte2), f(self.direction, d.direction), f(self.grain, d.grain),
            self.type_grain != d.type_grain, self.apparence != d.apparence, self.marge != d.marge,
            self.zoom_ouverture != d.zoom_ouverture, self.plafond != d.plafond, self.reprendre != d.reprendre,
            self.couleur_pages != d.couleur_pages, self.mise_en_page != d.mise_en_page, self.ajout_auto != d.ajout_auto, self.animations != d.animations,
        ].iter().filter(|x| **x).count()
    }

    /// Preset correspondant a la couleur actuelle, s'il y en a un.
    pub fn preset(&self) -> Option<usize> {
        PRESETS.iter().position(|p| (p.2 - self.teinte).abs() < 0.5 && (p.3 - self.saturation).abs() < 0.01)
    }

    /// Couleur(s) du cadre : (couleur, couleur de fin du degrade).
    pub fn cadre(&self, sombre: bool) -> (u32, Option<u32>) {
        let c = |t: f32| teinte_cadre(t, self.saturation * self.intensite, sombre);
        (c(self.teinte), if self.degrade { Some(c(self.teinte2)) } else { None })
    }

    /// Opacite maximale des points de grain (0..255).
    pub fn force_grain(&self) -> u8 {
        (self.grain.clamp(0.0, 1.0) * 46.0).round() as u8
    }
}

/// Teinte du cadre : clair et peu sature en mode clair, sombre et discret en mode sombre.
pub fn teinte_cadre(teinte: f32, sat: f32, sombre: bool) -> u32 {
    let sat = sat.clamp(0.0, 1.0);
    if sombre { hsl(teinte, sat * 0.55, 0.098 + 0.02 * sat) } else { hsl(teinte, sat, 0.942 - 0.045 * sat) }
}

pub fn hsl(h: f32, s: f32, l: f32) -> u32 {
    let c = (1.0 - (2.0 * l - 1.0).abs()) * s;
    let hp = (h.rem_euclid(360.0)) / 60.0;
    let x = c * (1.0 - (hp % 2.0 - 1.0).abs());
    let (r, g, b) = match hp as u32 { 0 => (c, x, 0.0), 1 => (x, c, 0.0), 2 => (0.0, c, x), 3 => (0.0, x, c), 4 => (x, 0.0, c), _ => (c, 0.0, x) };
    let m = l - c / 2.0;
    let v = |t: f32| (((t + m).clamp(0.0, 1.0)) * 255.0).round() as u32;
    (v(r) << 16) | (v(g) << 8) | v(b)
}

/// Couleur vive d'une teinte (pour la barre des teintes et les pastilles).
pub fn teinte_vive(h: f32) -> u32 { hsl(h, 0.75, 0.6) }

fn bruit(x: u32, y: u32, graine: u32) -> u32 {
    let mut s = x.wrapping_mul(0x9e37_79b1) ^ y.wrapping_mul(0x85eb_ca77) ^ graine.wrapping_mul(0xc2b2_ae3d);
    s ^= s >> 15;
    s = s.wrapping_mul(0x2c1b_3c6d);
    s ^= s >> 12;
    s = s.wrapping_mul(0x297a_2d39);
    s ^= s >> 15;
    s
}

/// Tuile de grain TUILE x TUILE en RGBA (alpha non premultiplie). Les motifs ont une
/// periode qui divise 128, la tuile se repete donc sans raccord visible.
pub fn tuile_grain(r: &Reglages, sombre: bool) -> Option<Vec<u8>> {
    let force = r.force_grain() as f32;
    if force < 1.0 { return None; }
    let c = if sombre { 255u8 } else { 0u8 };
    let mut px = vec![0u8; (TUILE * TUILE * 4) as usize];
    for y in 0..TUILE {
        for x in 0..TUILE {
            let n = (bruit(x, y, 1) >> 24) as f32 / 255.0;
            let v = match r.type_grain {
                // Sable : grains plus gros (2x2) et quelques points marques.
                1 => {
                    let b = (bruit(x / 2, y / 2, 2) >> 24) as f32 / 255.0;
                    let point = if bruit(x, y, 3).is_multiple_of(23) { 0.6 } else { 0.0 };
                    (0.75 * b + point).min(1.0)
                }
                // Denim : diagonales de serge, cassees par le bruit.
                2 => {
                    let ligne = if (x + y) % 8 < 3 { 1.0 } else { 0.25 };
                    0.45 * n + 0.55 * ligne * ((bruit(x / 3, y, 4) >> 24) as f32 / 255.0)
                }
                // Tweed : petit damier de traits horizontaux et verticaux.
                3 => {
                    let case = (x / 4 + y / 4) % 2 == 0;
                    let trait_ = if case { y % 4 == 1 } else { x % 4 == 1 };
                    0.45 * n + if trait_ { 0.55 * ((bruit(x / 2, y / 2, 5) >> 24) as f32 / 255.0) } else { 0.0 }
                }
                _ => n,
            };
            let i = ((y * TUILE + x) * 4) as usize;
            px[i] = c;
            px[i + 1] = c;
            px[i + 2] = c;
            px[i + 3] = (v.clamp(0.0, 1.0) * force) as u8;
        }
    }
    Some(px)
}

/// Extremites du degrade pour un angle CSS (0 = vers le haut, 90 = vers la droite)
/// sur un rectangle l x h : (x1, y1, x2, y2).
pub fn points_degrade(angle: f32, l: f32, h: f32) -> (f32, f32, f32, f32) {
    let a = angle.to_radians();
    let (dx, dy) = (a.sin(), -a.cos());
    let long = (l * dx).abs() + (h * dy).abs();
    let (cx, cy) = (l / 2.0, h / 2.0);
    (cx - dx * long / 2.0, cy - dy * long / 2.0, cx + dx * long / 2.0, cy + dy * long / 2.0)
}
