//! Dessiner sur les pages : stylo, fleche, cadre, texte et signature. Comme les commentaires, les
//! dessins sont gardes a cote du PDF ; la copie et l'impression les portent.

use super::*;
use crate::{champ::{Champ, EvtChamp}, copie::Trace, formulaire::{couper, mesure}};
use std::{collections::HashMap, path::Path};

const COULEURS: [u32; 5] = [0x1d1f21, 0xd9362b, 0x2563eb, 0x2e8b57, 0xe8734a];
const EPAISSEURS: [f32; 3] = [1.2, 2.5, 5.];
const CORPS: [f32; 3] = [11., 15., 24.];
const PAD: (f32, f32) = (480., 190.);

/// Un dessin ; points en fractions de la page, taille en points. Texte : ce qui est ecrit, ou le
/// nom de l'image pour une signature.
#[derive(Clone, PartialEq, Debug)]
pub struct Trait { pub id: u64, pub page: usize, pub genre: Trace, pub couleur: u32, pub taille: f32, pub points: Vec<[f32; 2]>, pub texte: String }

#[derive(Clone, Copy, PartialEq)]
enum Outil { Main, Trace(Trace) }
enum Geste { Tracer(u64), Bouger { id: u64, depart: [f32; 2], origine: Vec<[f32; 2]>, bouge: bool }, Etirer { id: u64, coin: usize, bouge: bool } }

pub struct Dessins {
    pub liste: Vec<Trait>,
    pub actif: bool,
    outil: Outil,
    couleur: usize,
    taille: usize,
    passe: Vec<Vec<Trait>>,
    geste: Option<Geste>,
    choisi: Option<u64>,
    saisie: Option<(u64, Entity<Champ>, [Subscription; 2])>,
    images: HashMap<String, Option<(Arc<RenderImage>, f32)>>,
    /// Signature en train d'etre tracee : ses traits, en pixels du cadre.
    pad: Option<Vec<Vec<[f32; 2]>>>,
    pad_place: Rc<Cell<Bounds<gpui::Pixels>>>,
}
impl Default for Dessins {
    fn default() -> Self {
        Self {
            liste: vec![], actif: false, outil: Outil::Trace(Trace::Stylo), couleur: 1, taille: 1, passe: vec![], geste: None, choisi: None, saisie: None,
            images: HashMap::new(), pad: None, pad_place: Rc::default(),
        }
    }
}

// ---------- Fichiers ----------
fn fichier_dessins(c: &Path) -> PathBuf { dossier_donnees().join("dessins").join(format!("{}.txt", cle_fichier(c))) }
fn dossier_signatures() -> PathBuf { dossier_donnees().join("signatures") }
const GENRES: [(Trace, &str); 5] = [(Trace::Stylo, "stylo"), (Trace::Fleche, "fleche"), (Trace::Cadre, "cadre"), (Trace::Texte, "texte"), (Trace::Image, "image")];

fn coder(v: &[Trait]) -> String {
    v.iter().map(|t| {
        let g = GENRES.iter().find(|g| g.0 == t.genre).map_or("", |g| g.1);
        let p: Vec<String> = t.points.iter().map(|p| format!("{:.4},{:.4}", p[0], p[1])).collect();
        format!("{}\t{g}\t{:06x}\t{:.1}\t{}\t{}", t.page, t.couleur, t.taille, p.join(" "), t.texte.replace('\\', "\\\\").replace('\n', "\\n").replace(['\t', '\r'], " "))
    }).collect::<Vec<_>>().join("\n")
}
fn decoder(t: &str) -> Vec<Trait> {
    t.lines().enumerate().filter_map(|(i, l)| {
        let c: Vec<&str> = l.split('\t').collect();
        let points: Vec<[f32; 2]> = c.get(4)?.split(' ').filter_map(|p| { let (x, y) = p.split_once(',')?; Some([x.parse().ok()?, y.parse().ok()?]) }).collect();
        if points.is_empty() { return None; }
        Some(Trait {
            id: i as u64, page: c[0].parse().ok()?, genre: GENRES.iter().find(|g| g.1 == c[1])?.0, couleur: u32::from_str_radix(c[2], 16).ok()?, taille: c[3].parse().ok()?,
            points, texte: c.get(5).map(|t| lire_note(t)).unwrap_or_default(),
        })
    }).collect()
}
pub fn lire_dessins(c: &Path) -> Vec<Trait> { decoder(&fs::read_to_string(fichier_dessins(c)).unwrap_or_default()) }
pub fn ecrire_dessins(c: &Path, v: &[Trait]) -> std::io::Result<()> {
    let f = fichier_dessins(c);
    if v.is_empty() { return if f.is_file() { fs::remove_file(f) } else { Ok(()) }; }
    if let Some(d) = f.parent() { fs::create_dir_all(d)?; }
    fs::write(f, coder(v))
}

// ---------- Geometrie ----------
fn lignes(t: &Trait, l: f32) -> Vec<String> { couper(&t.texte, t.taille, ((0.98 - t.points[0][0]) * l).max(40.)) }
/// Place d'un dessin dans la page (gauche, haut, droite, bas), en fractions.
fn boite(t: &Trait, (l, h): (f32, f32)) -> [f32; 4] {
    if t.genre == Trace::Texte {
        let v = lignes(t, l);
        let w = v.iter().map(|s| mesure(s, t.taille)).fold(8., f32::max);
        let [x, y] = t.points[0];
        return [x, y, x + w / l, y + t.taille * 1.2 * v.len() as f32 / h];
    }
    let b = |k: usize, f: fn(f32, f32) -> f32, d: f32| t.points.iter().map(|p| p[k]).fold(d, f);
    [b(0, f32::min, 1.), b(1, f32::min, 1.), b(0, f32::max, 0.), b(1, f32::max, 0.)]
}
/// Distance, en points, d'un point a un segment.
fn distance(p: [f32; 2], a: [f32; 2], b: [f32; 2], (l, h): (f32, f32)) -> f32 {
    let v = |q: [f32; 2]| (q[0] * l, q[1] * h);
    let ((px, py), (ax, ay), (bx, by)) = (v(p), v(a), v(b));
    let (dx, dy) = (bx - ax, by - ay);
    let t = (((px - ax) * dx + (py - ay) * dy) / (dx * dx + dy * dy).max(1e-6)).clamp(0., 1.);
    (px - ax - t * dx).hypot(py - ay - t * dy)
}
fn touche(t: &Trait, p: [f32; 2], d: (f32, f32)) -> bool {
    let [x0, y0, x1, y1] = boite(t, d);
    let m = (5. / d.0, 5. / d.1);
    let dedans = p[0] >= x0 - m.0 && p[0] <= x1 + m.0 && p[1] >= y0 - m.1 && p[1] <= y1 + m.1;
    let pres = |a, b| distance(p, a, b, d) < 6. + t.taille / 2.;
    dedans && match t.genre {
        Trace::Texte | Trace::Image => true,
        Trace::Cadre => pres([x0, y0], [x1, y0]) || pres([x1, y0], [x1, y1]) || pres([x1, y1], [x0, y1]) || pres([x0, y1], [x0, y0]),
        _ => t.points.len() == 1 || t.points.windows(2).any(|w| pres(w[0], w[1])),
    }
}
/// Le meme dessin sur sa page rangee ailleurs et tournee ; `d` : taille de la page avant.
pub fn suivre_page(t: &Trait, page: usize, tours: u8, d: (f32, f32)) -> Trait {
    let mut n = Trait { page, ..t.clone() };
    if tours.is_multiple_of(4) { return n; }
    let q = |x: f32, y: f32| { let (x, y) = rangement::tourner_point(x, y, tours); [x, y] };
    if matches!(t.genre, Trace::Texte | Trace::Image) {
        // Ecriture et signature restent droites, centrees au meme endroit.
        let b = boite(t, d);
        let (l, h) = ((b[2] - b[0]) * d.0, (b[3] - b[1]) * d.1);
        let e = if tours % 2 == 1 { (d.1, d.0) } else { d };
        let c = q((b[0] + b[2]) / 2., (b[1] + b[3]) / 2.);
        let (dx, dy) = (l / e.0 / 2., h / e.1 / 2.);
        n.points = if t.genre == Trace::Image { vec![[c[0] - dx, c[1] - dy], [c[0] + dx, c[1] + dy]] } else { vec![[(c[0] - dx).max(0.), (c[1] - dy).max(0.)]] };
    } else { n.points = t.points.iter().map(|p| q(p[0], p[1])).collect(); }
    n
}

/// Dessins prets a entrer dans une copie ; `dims` : taille des pages.
pub fn pour_copie(v: Vec<Trait>, dims: &[(f32, f32)]) -> Vec<copie::Dessin> {
    v.into_iter().filter_map(|t| {
        let l = dims.get(t.page)?.0;
        let lignes = if t.genre == Trace::Texte { lignes(&t, l) } else { vec![] };
        let image = if t.genre == Trace::Image { let im = image::open(dossier_signatures().join(&t.texte)).ok()?.to_rgba8(); Some((im.width(), im.height(), im.into_raw())) } else { None };
        Some(copie::Dessin { page: t.page, genre: t.genre, couleur: t.couleur, taille: t.taille, points: t.points, lignes, image })
    }).collect()
}

// ---------- Signature ----------
/// Photo ou scan d'une signature : le papier devient transparent, l'encre reste, les bords partent.
fn detourer(im: image::DynamicImage) -> Option<image::RgbaImage> {
    let im = if im.width() > 1200 { im.resize(1200, 1200, image::imageops::FilterType::Triangle) } else { im };
    let deja = im.color().has_alpha() && im.to_rgba8().pixels().any(|p| p.0[3] < 128);
    let mut im = im.to_rgba8();
    if !deja {
        // Le papier d'une photo n'est jamais tout a fait blanc : on part de sa teinte la plus courante.
        let lum = |p: &image::Rgba<u8>| (p.0[0] as u32 * 3 + p.0[1] as u32 * 6 + p.0[2] as u32) / 10;
        let mut h = [0u32; 256];
        for p in im.pixels() { h[lum(p) as usize] += 1; }
        let papier = (96..256).max_by_key(|&i| h[i]).unwrap_or(255) as f32;
        for p in im.pixels_mut() { let a = ((papier - 22. - lum(p) as f32) / (papier * 0.35)).clamp(0., 1.); p.0[3] = (a * 255.) as u8; }
    }
    rogner(im)
}
fn rogner(im: image::RgbaImage) -> Option<image::RgbaImage> {
    let (mut x0, mut y0, mut x1, mut y1) = (u32::MAX, u32::MAX, 0, 0);
    for (x, y, p) in im.enumerate_pixels() { if p.0[3] > 40 { (x0, y0, x1, y1) = (x0.min(x), y0.min(y), x1.max(x), y1.max(y)); } }
    if x0 > x1 { return None; }
    let (x0, y0) = (x0.saturating_sub(3), y0.saturating_sub(3));
    let (w, h) = ((x1 + 4).min(im.width()) - x0, (y1 + 4).min(im.height()) - y0);
    Some(image::imageops::crop_imm(&im, x0, y0, w, h).to_image())
}
/// Signature tracee a la souris : une image nette, trois fois plus fine que l'ecran.
fn encrer(traits: &[Vec<[f32; 2]>]) -> Option<image::RgbaImage> {
    const K: f32 = 3.;
    let (w, h) = ((PAD.0 * K) as u32, (PAD.1 * K) as u32);
    let mut im = image::RgbaImage::from_pixel(w, h, image::Rgba([0x1d, 0x1f, 0x21, 0]));
    let r = 1.25 * K;
    let mut point = |x: f32, y: f32| for j in (y - r - 1.).max(0.) as u32..((y + r + 2.) as u32).min(h) { for i in (x - r - 1.).max(0.) as u32..((x + r + 2.) as u32).min(w) {
        let a = ((r + 0.5 - (i as f32 - x).hypot(j as f32 - y)).clamp(0., 1.) * 255.) as u8;
        let p = im.get_pixel_mut(i, j);
        p.0[3] = p.0[3].max(a);
    } };
    for t in traits {
        let mut d = t[0];
        for w in t.windows(2) {
            let f = [(w[0][0] + w[1][0]) / 2., (w[0][1] + w[1][1]) / 2.];
            let n = (((f[0] - d[0]).hypot(f[1] - d[1]) * K * 1.5) as usize).max(2);
            for i in 0..=n { let u = i as f32 / n as f32; let c = |k: usize| ((1. - u) * (1. - u) * d[k] + 2. * u * (1. - u) * w[0][k] + u * u * f[k]) * K; point(c(0), c(1)); }
            d = f;
        }
        if let Some(z) = t.last() { point(z[0] * K, z[1] * K); }
    }
    rogner(im)
}
fn garder_signature(im: &image::RgbaImage) -> Result<(), String> {
    use std::hash::{Hash, Hasher};
    let mut h = std::collections::hash_map::DefaultHasher::new();
    im.as_raw().hash(&mut h);
    let nom = format!("{:016x}.png", h.finish());
    let d = dossier_signatures();
    let e = |e: String| format!("La signature n'a pas pu être gardée ({e}).");
    fs::create_dir_all(&d).map_err(|x| e(x.to_string()))?;
    im.save_with_format(d.join(&nom), image::ImageFormat::Png).map_err(|x| e(x.to_string()))?;
    fs::write(d.join("actuelle.txt"), nom).map_err(|x| e(x.to_string()))
}
fn signature_actuelle() -> Option<String> {
    let n = fs::read_to_string(dossier_signatures().join("actuelle.txt")).ok()?.trim().to_string();
    dossier_signatures().join(&n).is_file().then_some(n)
}

impl Lecteur {
    pub fn basculer_dessin(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        let oui = !self.dessins.actif && self.vue.as_ref().is_some_and(|v| v.read(cx).is_loaded());
        self.finir_texte(cx);
        self.dessins.actif = oui;
        self.dessins.choisi = None;
        self.dessins.pad = None;
        if oui {
            self.fermer_saisie(false, window, cx);
            self.vs.pose = false;
            self.vs.ensemble = false;
            self.vs.volet = false;
        }
        self.curseur_dessin(cx);
        self.pousser_dessins(cx);
        self.refocaliser(window, cx);
        cx.notify();
    }
    pub fn oublier_mode_dessin(&mut self, cx: &mut Context<Self>) {
        if !self.dessins.actif { return; }
        self.finir_texte(cx);
        self.dessins.actif = false;
        self.curseur_dessin(cx);
        self.pousser_dessins(cx);
    }
    fn curseur_dessin(&self, cx: &mut Context<Self>) {
        let c = self.dessins.actif.then_some(self.dessins.outil != Outil::Main);
        if let Some(v) = self.vue.clone() { v.update(cx, |v, cx| v.set_dessin(c, cx)); }
    }
    /// Document quitte : ses dessins sont deja sur le disque.
    pub fn oublier_dessins(&mut self, cx: &mut Context<Self>) {
        self.finir_texte(cx);
        for v in self.vue.iter().chain(self.precedente.as_ref().map(|p| &p.0)).cloned().collect::<Vec<_>>() {
            v.update(cx, |v, cx| { v.set_dessin(None, cx); v.set_editeur_trace(None, cx); });
        }
        let (outil, couleur, taille) = (self.dessins.outil, self.dessins.couleur, self.dessins.taille);
        self.dessins = Dessins { outil, couleur, taille, ..Default::default() };
    }

    fn image_dessin(&mut self, nom: &str) -> Option<(Arc<RenderImage>, f32)> {
        self.dessins.images.entry(nom.to_string()).or_insert_with(|| {
            let mut im = image::open(dossier_signatures().join(nom)).ok()?.to_rgba8();
            let k = im.height() as f32 / im.width().max(1) as f32;
            for p in im.pixels_mut() { p.0.swap(0, 2); }
            Some((Arc::new(RenderImage::new(vec![image::Frame::new(im)])), k))
        }).clone()
    }
    /// Donne les dessins a la vue.
    pub fn pousser_dessins(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.vue.clone() else { return };
        let (choisi, actif) = (self.dessins.choisi, self.dessins.actif);
        let traces = self.dessins.liste.clone().into_iter().map(|t| {
            let d = v.read(cx).taille_origine(t.page);
            let choisi = actif && choisi == Some(t.id);
            let poignees = if !choisi { vec![] } else { match t.genre { Trace::Fleche => t.points.clone(), Trace::Cadre | Trace::Image => vec![{ let b = boite(&t, d); [b[2], b[3]] }], _ => vec![] } };
            gpui_pdf::Trace {
                id: t.id, page: t.page, genre: GENRES.iter().position(|g| g.0 == t.genre).unwrap_or(0) as u8, couleur: h(t.couleur), taille: t.taille, cadre: boite(&t, d),
                lignes: if t.genre == Trace::Texte { lignes(&t, d.0).into_iter().map(SharedString::from).collect() } else { vec![] },
                image: if t.genre == Trace::Image { self.image_dessin(&t.texte).map(|i| i.0) } else { None }, points: t.points, choisi, poignees,
            }
        }).collect();
        v.update(cx, |v, cx| v.set_traces(traces, cx));
    }
    fn garder_dessins(&mut self, cx: &mut Context<Self>) {
        if let Some(c) = &self.courant { if let Err(e) = ecrire_dessins(c, &self.dessins.liste) { self.avertir(format!("Vos dessins n'ont pas pu être gardés ({e})."), None, cx); } }
        self.pousser_dessins(cx);
        cx.notify();
    }
    fn retenir_dessins(&mut self) {
        self.dessins.passe.push(self.dessins.liste.clone());
        if self.dessins.passe.len() > 60 { self.dessins.passe.remove(0); }
    }
    fn annuler_dessin(&mut self, cx: &mut Context<Self>) {
        self.finir_texte(cx);
        if let Some(v) = self.dessins.passe.pop() { self.dessins.liste = v; self.dessins.choisi = None; self.garder_dessins(cx); }
    }
    fn effacer_dessin(&mut self, cx: &mut Context<Self>) {
        let Some(id) = self.dessins.choisi.take() else { return };
        self.retenir_dessins();
        self.dessins.liste.retain(|t| t.id != id);
        self.garder_dessins(cx);
    }
    fn prendre_outil(&mut self, o: Outil, cx: &mut Context<Self>) {
        self.finir_texte(cx);
        self.dessins.outil = o;
        self.dessins.choisi = None;
        if o == Outil::Trace(Trace::Image) && signature_actuelle().is_none() { self.dessins.pad = Some(vec![]); }
        self.curseur_dessin(cx);
        self.pousser_dessins(cx);
        cx.notify();
    }

    /// La souris sur une page : 0 appui, 1 deplacement, 2 relache.
    pub fn pointer_dessin(&mut self, page: usize, x: f32, y: f32, phase: u8, window: &mut Window, cx: &mut Context<Self>) {
        let Some(d) = self.vue.as_ref().map(|v| v.read(cx).taille_origine(page)) else { return };
        match phase { 0 => self.appuyer(page, [x, y], d, window, cx), 1 => self.tirer(page, [x, y], d, cx), _ => self.lacher(d, cx) }
    }
    fn appuyer(&mut self, page: usize, p: [f32; 2], d: (f32, f32), window: &mut Window, cx: &mut Context<Self>) {
        let ecrivait = self.dessins.saisie.is_some();
        self.finir_texte(cx);
        self.refocaliser(window, cx);
        let sous = self.dessins.liste.iter().rev().find(|t| t.page == page && touche(t, p, d)).cloned();
        let id = self.dessins.liste.iter().map(|t| t.id + 1).max().unwrap_or(0);
        let couleur = COULEURS[self.dessins.couleur];
        let neuf = |genre, taille, points, texte: String| Trait { id, page, genre, couleur, taille, points, texte };
        match self.dessins.outil {
            Outil::Main => {
                // D'abord les poignees du dessin choisi.
                let coin = self.dessins.choisi.and_then(|c| self.dessins.liste.iter().find(|t| t.id == c && t.page == page)).and_then(|t| {
                    let b = boite(t, d);
                    let v: Vec<(usize, [f32; 2])> = match t.genre { Trace::Fleche => vec![(0, t.points[0]), (1, t.points[1])], Trace::Cadre | Trace::Image => vec![(1, [b[2], b[3]])], _ => vec![] };
                    v.into_iter().find(|(_, q)| distance(p, *q, *q, d) < 9.).map(|(k, _)| (t.id, k))
                });
                self.dessins.geste = if let Some((id, coin)) = coin { Some(Geste::Etirer { id, coin, bouge: false }) }
                    else { sous.as_ref().map(|t| Geste::Bouger { id: t.id, depart: p, origine: t.points.clone(), bouge: false }) };
                if coin.is_none() { self.dessins.choisi = sous.map(|t| t.id); }
                self.pousser_dessins(cx);
            }
            Outil::Trace(Trace::Texte) => match sous.filter(|t| t.genre == Trace::Texte) {
                Some(t) => { self.retenir_dessins(); self.ecrire_texte(t.id, window, cx); }
                None if ecrivait => {}
                None => {
                    self.retenir_dessins();
                    let t = CORPS[self.dessins.taille];
                    self.dessins.liste.push(neuf(Trace::Texte, t, vec![[p[0], (p[1] - t * 0.6 / d.1).max(0.)]], String::new()));
                    self.ecrire_texte(id, window, cx);
                }
            },
            Outil::Trace(Trace::Image) => {
                let Some(nom) = signature_actuelle() else { self.dessins.pad = Some(vec![]); cx.notify(); return };
                let Some((_, k)) = self.image_dessin(&nom) else { return };
                self.retenir_dessins();
                let (l, h) = (0.26, 0.26 * d.0 * k / d.1);
                let (x, y) = ((p[0] - l / 2.).clamp(0., 1. - l), (p[1] - h / 2.).clamp(0., (1. - h).max(0.)));
                self.dessins.liste.push(neuf(Trace::Image, 1., vec![[x, y], [x + l, y + h]], nom));
                // Posee : on peut tout de suite l'ajuster.
                self.prendre_outil(Outil::Main, cx);
                self.dessins.choisi = Some(id);
                self.garder_dessins(cx);
            }
            Outil::Trace(g) => {
                self.retenir_dessins();
                self.dessins.liste.push(neuf(g, EPAISSEURS[self.dessins.taille], if g == Trace::Stylo { vec![p] } else { vec![p, p] }, String::new()));
                self.dessins.geste = Some(Geste::Tracer(id));
                self.pousser_dessins(cx);
            }
        }
        cx.notify();
    }
    fn tirer(&mut self, page: usize, p: [f32; 2], d: (f32, f32), cx: &mut Context<Self>) {
        let commence = match &mut self.dessins.geste {
            None => return,
            Some(Geste::Tracer(_)) => false,
            Some(Geste::Bouger { depart, bouge, .. }) => { if !*bouge && distance(p, *depart, *depart, d) < 3. { return; } !std::mem::replace(bouge, true) }
            Some(Geste::Etirer { bouge, .. }) => !std::mem::replace(bouge, true),
        };
        if commence { self.retenir_dessins(); }
        let s = &mut self.dessins;
        match &s.geste {
            Some(Geste::Tracer(id)) => if let Some(t) = s.liste.iter_mut().find(|t| t.id == *id && t.page == page) {
                if t.genre == Trace::Stylo { if t.points.last().is_none_or(|q| distance(p, *q, *q, d) > 1.2) { t.points.push(p); } } else { t.points[1] = p; }
            },
            Some(Geste::Bouger { id, depart, origine, .. }) => if let Some(t) = s.liste.iter_mut().find(|t| t.id == *id && t.page == page) {
                let q = Trait { points: origine.clone(), ..t.clone() };
                let b = boite(&q, d);
                // Un dessin ne quitte pas sa page.
                let borne = |v: f32, a: f32, z: f32| v.clamp((-a).min(0.), (1. - z).max(0.));
                let (dx, dy) = (borne(p[0] - depart[0], b[0], b[2]), borne(p[1] - depart[1], b[1], b[3]));
                t.points = origine.iter().map(|o| [o[0] + dx, o[1] + dy]).collect();
            },
            Some(Geste::Etirer { id, coin, .. }) => if let Some(t) = s.liste.iter_mut().find(|t| t.id == *id && t.page == page) {
                if t.genre == Trace::Image {
                    let ([x, y], k) = (t.points[0], (t.points[1][1] - t.points[0][1]) / (t.points[1][0] - t.points[0][0]).max(1e-4));
                    let l = (p[0] - x).clamp(0.04, (1. - x).min((1. - y) / k.max(1e-4)));
                    t.points[1] = [x + l, y + l * k];
                } else {
                    if t.genre == Trace::Cadre { let b = boite(t, d); t.points = vec![[b[0], b[1]], [b[2], b[3]]]; }
                    t.points[*coin] = p;
                }
            },
            None => {}
        }
        self.pousser_dessins(cx);
    }
    fn lacher(&mut self, d: (f32, f32), cx: &mut Context<Self>) {
        match self.dessins.geste.take() {
            None => return,
            // Un simple clic avec la fleche ou le cadre ne laisse rien.
            Some(Geste::Tracer(id)) if self.dessins.liste.iter().any(|t| t.id == id && t.genre != Trace::Stylo && distance(t.points[0], t.points[1], t.points[1], d) < 5.) => {
                self.dessins.liste.retain(|t| t.id != id);
                self.dessins.passe.pop();
            }
            _ => {}
        }
        self.garder_dessins(cx);
    }

    fn ecrire_texte(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(v), Some(t)) = (self.vue.clone(), self.dessins.liste.iter().find(|t| t.id == id).cloned()) else { return };
        self.dessins.choisi = None;
        let p = palette(false);
        let champ = cx.new(|cx| Champ::new(t.texte, "Votre texte", p.texte_pale, p.accent, cx));
        let f = champ.focus_handle(cx);
        let abos = [
            cx.subscribe_in(&champ, window, move |this, k, e: &EvtChamp, window, cx| match e {
                EvtChamp::Change => { let s = k.read(cx).texte().to_string(); if let Some(t) = this.dessins.liste.iter_mut().find(|t| t.id == id) { t.texte = s; } this.garder_dessins(cx); }
                _ => { this.finir_texte(cx); this.refocaliser(window, cx); }
            }),
            cx.on_blur(&f, window, move |this, _, cx| if this.dessins.saisie.as_ref().is_some_and(|s| s.0 == id) { this.finir_texte(cx) }),
        ];
        v.update(cx, |v, cx| v.set_editeur_trace(Some((id, champ.clone().into())), cx));
        self.dessins.saisie = Some((id, champ, abos));
        self.pousser_dessins(cx);
        window.defer(cx, move |window, cx| window.focus(&f, cx));
    }
    fn finir_texte(&mut self, cx: &mut Context<Self>) {
        let Some((id, ..)) = self.dessins.saisie.take() else { return };
        self.dessins.liste.retain(|t| t.id != id || !t.texte.trim().is_empty());
        if let Some(v) = self.vue.clone() { v.update(cx, |v, cx| v.set_editeur_trace(None, cx)); }
        self.garder_dessins(cx);
    }

    /// Touches pendant le dessin ; vrai si la touche a servi.
    pub fn touche_dessin(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.dessins.actif || self.dessins.saisie.is_some() || self.aide { return false; }
        match (e.keystroke.modifiers.control, e.keystroke.key.as_str()) {
            (false, "escape") if self.dessins.pad.is_some() => { self.dessins.pad = None; cx.notify(); }
            (false, "escape") if self.dessins.choisi.is_some() => { self.dessins.choisi = None; self.pousser_dessins(cx); cx.notify(); }
            (false, "escape") => self.basculer_dessin(window, cx),
            (false, "delete" | "backspace") if self.dessins.choisi.is_some() => self.effacer_dessin(cx),
            (true, "z") => self.annuler_dessin(cx),
            _ => return false,
        }
        true
    }

    fn importer_signature(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Choisir".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(c))) = rx.await else { return };
            let r = cx.background_executor().spawn(async move {
                let im = image::open(&c[0]).map_err(|_| "Cette image n'a pas pu être lue : choisissez un fichier PNG ou JPEG.".to_string())?;
                garder_signature(&detourer(im).ok_or("Aucune signature n'a été trouvée dans cette image.")?)
            }).await;
            let _ = this.update(cx, |this, cx| this.signature_prete(r, cx));
        }).detach();
    }
    fn signature_prete(&mut self, r: Result<(), String>, cx: &mut Context<Self>) {
        match r {
            Ok(()) => { self.dessins.pad = None; self.avertir("Signature prête : cliquez dans la page pour la poser.", None, cx); }
            Err(e) => self.avertir(e, None, cx),
        }
    }

    // ---------- Ecran ----------
    pub fn barre_dessin(&self, p: Pal, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let s = &self.dessins;
        let t = anime("dessin", oui(s.actif && self.vue.is_some()), 180);
        if t == 0. { return None; }
        let outils: [(&'static str, &'static str, &'static str, Outil); 6] = [
            ("ds-main", "i/pointeur.svg", "Choisir, déplacer, agrandir", Outil::Main), ("ds-stylo", "i/stylo.svg", "Stylo", Outil::Trace(Trace::Stylo)),
            ("ds-fleche", "i/fleche.svg", "Flèche", Outil::Trace(Trace::Fleche)), ("ds-cadre", "i/cadre.svg", "Cadre", Outil::Trace(Trace::Cadre)),
            ("ds-texte", "i/texte.svg", "Texte", Outil::Trace(Trace::Texte)), ("ds-signature", "i/signature.svg", "Signature", Outil::Trace(Trace::Image)),
        ];
        let sep = || div().w(px(1.)).h(px(18.)).mx(px(4.)).bg(p.bordure);
        let mut b = div().id("barre-dessin").block_mouse_except_scroll().opacity(t).flex().items_center().gap(px(2.)).px(px(6.)).py(px(5.)).rounded(px(12.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg();
        for (id, ico, bulle, o) in outils { b = b.child(bouton_icone(id, ico, s.outil == o, bulle, p).on_click(cx.listener(move |this, _, _, cx| this.prendre_outil(o, cx)))); }
        if s.outil == Outil::Trace(Trace::Image) {
            b = b.child(sep()).child(bouton_texte("ds-changer", "Changer de signature", p).on_click(cx.listener(|this, _, _, cx| { this.dessins.pad = Some(vec![]); cx.notify(); })));
        } else {
            b = b.child(sep());
            for (i, c) in COULEURS.into_iter().enumerate() {
                b = b.child(div().id(("ds-couleur", i)).size(px(24.)).flex().items_center().justify_center().cursor_pointer().rounded_full().border_2().border_color(if s.couleur == i { p.texte } else { gpui::transparent_black() })
                    .child(div().size(px(14.)).rounded_full().bg(h(c)).border_1().border_color(p.bordure))
                    .on_click(cx.listener(move |this, _, _, cx| { this.dessins.couleur = i; this.changer_choisi(|t| t.couleur = c, cx); })));
            }
            b = b.child(sep());
            for i in 0..3 {
                b = b.child(div().id(("ds-taille", i)).size(px(24.)).flex().items_center().justify_center().cursor_pointer().rounded(px(7.)).when(s.taille == i, |d| d.bg(p.actif)).hover(move |s| s.bg(p.survol))
                    .child(div().size(px(4. + 4. * i as f32)).rounded_full().bg(p.texte))
                    .on_click(cx.listener(move |this, _, _, cx| { this.dessins.taille = i; this.changer_choisi(|t| t.taille = match t.genre { Trace::Texte => CORPS[i], Trace::Image => t.taille, _ => EPAISSEURS[i] }, cx); })));
            }
        }
        b = b.child(sep())
            .child(bouton_icone("ds-effacer", "i/supprimer.svg", false, "Effacer ce dessin (Suppr)", p).when(s.choisi.is_none(), |d| d.opacity(0.35)).on_click(cx.listener(|this, _, _, cx| this.effacer_dessin(cx))))
            .child(bouton_icone("ds-annuler", "i/annuler.svg", false, "Annuler (Ctrl+Z)", p).when(s.passe.is_empty(), |d| d.opacity(0.35)).on_click(cx.listener(|this, _, _, cx| this.annuler_dessin(cx))))
            .child(bouton_texte("ds-fin", "Terminé", p).ml(px(4.)).on_click(cx.listener(|this, _, window, cx| if this.dessins.actif { this.basculer_dessin(window, cx) })));
        Some(div().absolute().left_0().right_0().top(px(12. * t - 4.)).flex().justify_center().child(b).into_any_element())
    }
    fn changer_choisi(&mut self, f: impl Fn(&mut Trait), cx: &mut Context<Self>) {
        if let Some(id) = self.dessins.choisi {
            self.retenir_dessins();
            if let Some(t) = self.dessins.liste.iter_mut().find(|t| t.id == id) { f(t); }
            self.garder_dessins(cx);
        }
        cx.notify();
    }

    /// Cadre ou l'on trace sa signature.
    pub fn panneau_signature(&self, p: Pal, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let traits = self.dessins.pad.clone()?;
        let t = apparait("signature", 180);
        let vide = traits.is_empty();
        let place = self.dessins.pad_place.clone();
        let en = |b: Bounds<gpui::Pixels>, q: gpui::Point<gpui::Pixels>| [f32::from(q.x - b.origin.x).clamp(0., PAD.0), f32::from(q.y - b.origin.y).clamp(0., PAD.1)];
        let (b1, b2) = (place.clone(), place.clone());
        let pad = div().id("pad").relative().w(px(PAD.0)).h(px(PAD.1)).rounded(px(10.)).bg(gpui::white()).border_1().border_color(p.bordure).cursor(gpui::CursorStyle::Crosshair)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| { let q = en(b1.get(), e.position); if let Some(v) = &mut this.dessins.pad { v.push(vec![q]); } cx.notify(); }))
            .on_mouse_move(cx.listener(move |this, e: &gpui::MouseMoveEvent, _, cx| {
                if e.pressed_button != Some(gpui::MouseButton::Left) { return; }
                let q = en(b2.get(), e.position);
                if let Some(l) = this.dessins.pad.as_mut().and_then(|v| v.last_mut()) { if l.last().is_none_or(|z| (z[0] - q[0]).hypot(z[1] - q[1]) > 1.) { l.push(q); cx.notify(); } }
            }))
            .child(div().absolute().left(px(30.)).right(px(30.)).bottom(px(44.)).h(px(1.)).bg(gpui::hsla(0., 0., 0., 0.12)))
            .when(vide, |d| d.child(div().absolute().inset_0().flex().items_center().justify_center().text_color(gpui::hsla(0., 0., 0., 0.35)).child("Signez ici, à la souris ou au stylet")))
            .child(gpui::canvas(move |b, _, _| place.set(b), move |b, _, window, _| for l in &traits { gpui_pdf::tracer(window, &l.iter().map(|q| gpui::point(b.origin.x + px(q[0]), b.origin.y + px(q[1]))).collect::<Vec<_>>(), 2.5, h(0x1d1f21)); }).absolute().top_0().left_0().size_full());
        Some(div().id("signature-fond").occlude().absolute().inset_0().flex().items_center().justify_center().bg(ha(0x00000059)).opacity(t).child(
            div().id("signature").p(px(20.)).rounded(px(14.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().flex().flex_col().gap(px(12.))
                .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Votre signature"))
                .child(pad)
                .child(div().text_size(px(12.)).text_color(p.texte_doux).child("Elle reste sur ce PC. Une photo sur papier blanc convient aussi : le fond est retiré."))
                .child(div().flex().items_center().gap(px(8.))
                    .child(bouton_texte("sg-image", "Choisir une image", p).on_click(cx.listener(|this, _, window, cx| this.importer_signature(window, cx))))
                    .child(bouton_texte("sg-vider", "Recommencer", p).when(vide, |d| d.opacity(0.35)).on_click(cx.listener(|this, _, _, cx| { this.dessins.pad = Some(vec![]); cx.notify(); })))
                    .child(div().flex_1())
                    .child(bouton_texte("sg-fermer", "Fermer", p).on_click(cx.listener(|this, _, _, cx| { this.dessins.pad = None; cx.notify(); })))
                    .child(div().id("sg-garder").h(px(28.)).px(px(12.)).flex().items_center().rounded(px(7.)).bg(p.texte).text_color(p.contenu).text_size(px(12.)).font_weight(FontWeight::MEDIUM)
                        .when(vide, |d| d.opacity(0.35)).when(!vide, |d| d.cursor_pointer()).child("Garder cette signature")
                        .on_click(cx.listener(|this, _, _, cx| {
                            let Some(v) = this.dessins.pad.clone().filter(|v| !v.is_empty()) else { return };
                            let r = encrer(&v).ok_or("La signature est vide.".to_string()).and_then(|im| garder_signature(&im));
                            this.signature_prete(r, cx);
                        })))),
        ).into_any_element())
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    fn un(genre: Trace, points: Vec<[f32; 2]>, texte: &str) -> Trait { Trait { id: 0, page: 3, genre, couleur: 0xd9362b, taille: 2.5, points, texte: texte.into() } }

    #[test]
    fn les_dessins_se_relisent() {
        let v = vec![un(Trace::Stylo, vec![[0.1, 0.2], [0.25, 0.5]], ""), Trait { id: 1, ..un(Trace::Texte, vec![[0.1, 0.2]], "Bon\npour \\ accord") }];
        assert_eq!(decoder(&coder(&v)), v);
    }
    #[test]
    fn on_attrape_le_trait_pas_le_vide_du_cadre() {
        let c = un(Trace::Cadre, vec![[0.2, 0.2], [0.8, 0.8]], "");
        assert!(touche(&c, [0.2, 0.5], (600., 800.)) && !touche(&c, [0.5, 0.5], (600., 800.)));
    }
    #[test]
    fn une_signature_reste_droite_sur_une_page_tournee() {
        let s = un(Trace::Image, vec![[0.1, 0.1], [0.4, 0.2]], "x.png");
        let n = suivre_page(&s, 0, 1, (600., 800.));
        let t = |p: &[[f32; 2]], d: (f32, f32)| ((p[1][0] - p[0][0]) * d.0, (p[1][1] - p[0][1]) * d.1);
        let ((a, b), (c, d)) = (t(&s.points, (600., 800.)), t(&n.points, (800., 600.)));
        assert!((a - c).abs() < 0.1 && (b - d).abs() < 0.1);
    }
    #[test]
    fn le_papier_d_une_photo_devient_transparent() {
        let mut im = image::RgbImage::from_pixel(200, 100, image::Rgb([214, 210, 200]));
        for x in 60..140 { for y in 48..52 { im.put_pixel(x, y, image::Rgb([20, 25, 90])); } }
        let r = detourer(image::DynamicImage::ImageRgb8(im)).unwrap();
        assert!(r.width() < 95 && r.height() < 15 && r.get_pixel(0, 0).0[3] == 0 && r.get_pixel(40, 5).0[3] > 230);
    }
}
