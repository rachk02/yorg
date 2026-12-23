//! Livres EPUB : lit le livre (sommaire, textes, styles, images) et le met en pages A5.
//! Les polices sont celles de Windows ; celles du livre et ses scripts ne sont pas utilises.

use super::{css::{Aligne, Boite, Element, Feuille, Mesure, Style, CORPS}, html::{attribut, jetons, Jeton}, sortie::{conclure, depuis_rgba, preparer, Fiche, Image, Pdf, Police, Titre}, zip::Archive, Polices};
use std::{cell::RefCell, collections::{BTreeSet, HashMap}, fmt::Write};

const L: f32 = 420.;
const H: f32 = 595.;
const COTE: f32 = 42.;
const TETE: f32 = 46.;
const PIED: f32 = 48.;

// ---------- Le livre ----------

/// Chemin dans l'archive d'un lien ecrit dans `base` ; et son ancre.
fn joindre(base: &str, lien: &str) -> (String, String) {
    let (chemin, ancre) = lien.split_once('#').unwrap_or((lien, ""));
    let decode = |t: &str| {
        let (o, mut v, mut i) = (t.as_bytes(), vec![], 0);
        while i < o.len() {
            match (o[i], t.get(i + 1..i + 3).and_then(|h| u8::from_str_radix(h, 16).ok())) { (b'%', Some(c)) => { v.push(c); i += 3; } (c, _) => { v.push(c); i += 1; } }
        }
        String::from_utf8_lossy(&v).into_owned()
    };
    if chemin.is_empty() { return (base.into(), decode(ancre)); }
    let mut v: Vec<&str> = base.rsplit_once('/').map_or(vec![], |(d, _)| d.split('/').collect());
    let c = decode(chemin);
    if c.starts_with('/') { v.clear(); }
    for m in c.split('/') { match m { "" | "." => {} ".." => { v.pop(); } _ => v.push(m) } }
    (v.join("/"), decode(ancre))
}

struct Objet { chemin: String, genre: String }
struct Livre { objets: HashMap<String, Objet>, ordre: Vec<String>, sommaire: Option<String>, couverture: Option<String>, fiche: Fiche }

fn lire_livre(z: &Archive) -> Option<Livre> {
    let boite = jetons(&z.texte("META-INF/container.xml")?);
    let opf = boite.iter().find_map(|j| match j { Jeton::Ouvre(n, a, _) if n == "rootfile" => attribut(a, "full-path").map(str::to_string), _ => None })?;
    let v = jetons(&z.texte(&opf)?);
    let mut l = Livre { objets: HashMap::new(), ordre: vec![], sommaire: None, couverture: None, fiche: Fiche::default() };
    let (mut toc, mut meta_couverture) = (None, None);
    for (i, j) in v.iter().enumerate() {
        let Jeton::Ouvre(n, a, _) = j else { continue };
        let suite = || v[i + 1..].iter().take_while(|j| !matches!(j, Jeton::Ferme(f) if f == n)).filter_map(|j| match j { Jeton::Texte(t) => Some(t.as_str()), _ => None }).collect::<String>().split_whitespace().collect::<Vec<_>>().join(" ");
        let f = &mut l.fiche;
        match n.as_str() {
            "title" if f.titre.is_empty() => f.titre = suite(),
            "creator" => { let t = suite(); if !t.is_empty() && !f.auteurs.contains(&t) { f.auteurs.push(t); } }
            "publisher" if f.editeur.is_empty() => f.editeur = suite(),
            "language" if f.langue.is_empty() => f.langue = suite(),
            "subject" if f.sujet.is_empty() => f.sujet = suite(),
            "date" if f.date.is_empty() => f.date = suite(),
            "identifier" if f.isbn.is_empty() => {
                let t: String = suite().to_lowercase().replace("urn:isbn:", "").chars().filter(|c| c.is_ascii_alphanumeric()).collect();
                if (t.len() == 13 && t.starts_with("97") || t.len() == 10) && t[..t.len() - 1].bytes().all(|c| c.is_ascii_digit()) { f.isbn = t; }
            }
            "meta" if attribut(a, "name") == Some("cover") => meta_couverture = attribut(a, "content").map(str::to_string),
            "item" => if let (Some(id), Some(h)) = (attribut(a, "id"), attribut(a, "href")) {
                let p = attribut(a, "properties").unwrap_or("");
                let c = joindre(&opf, h).0;
                if p.split(' ').any(|x| x == "nav") { l.sommaire = Some(c.clone()); }
                if p.split(' ').any(|x| x == "cover-image") { l.couverture = Some(c.clone()); }
                l.objets.insert(id.into(), Objet { chemin: c, genre: attribut(a, "media-type").unwrap_or("").into() });
            },
            "spine" => toc = attribut(a, "toc").map(str::to_string),
            "itemref" => if let Some(i) = attribut(a, "idref") { l.ordre.push(i.into()); },
            _ => {}
        }
    }
    if l.sommaire.is_none() { l.sommaire = toc.and_then(|t| l.objets.get(&t)).or_else(|| l.objets.values().find(|o| o.genre.contains("dtbncx"))).map(|o| o.chemin.clone()); }
    if l.couverture.is_none() { l.couverture = meta_couverture.and_then(|c| l.objets.get(&c)).filter(|o| o.genre.starts_with("image/")).map(|o| o.chemin.clone()); }
    Some(l)
}
/// Sommaire : niveau, titre, lien. EPUB 3 (nav) ou EPUB 2 (ncx).
fn lire_sommaire(z: &Archive, chemin: &str) -> Vec<(usize, String, (String, String))> {
    let Some(t) = z.texte(chemin) else { return vec![] };
    let v = jetons(&t);
    let (mut r, mut niveau, mut dedans, mut titre, mut lien) = (vec![], 0usize, false, String::new(), None::<String>);
    let ncx = v.iter().any(|j| matches!(j, Jeton::Ouvre(n, _, _) if n == "navmap"));
    for j in &v {
        match j {
            Jeton::Ouvre(n, a, _) if ncx => match n.as_str() { "navpoint" => { niveau += 1; titre.clear(); } "text" => dedans = niveau > 0, "content" => if let Some(s) = attribut(a, "src") { r.push((niveau, titre.trim().to_string(), joindre(chemin, s))); }, _ => {} },
            Jeton::Ferme(n) if ncx => match n.as_str() { "navpoint" => niveau = niveau.saturating_sub(1), "text" => dedans = false, _ => {} },
            Jeton::Ouvre(n, a, _) => match n.as_str() {
                // Les autres listes (pages, reperes) ne sont pas le sommaire.
                "nav" => dedans = attribut(a, "epub:type").is_none_or(|t| t.split(' ').any(|x| x == "toc")) && r.is_empty(),
                "ol" if dedans => niveau += 1,
                "a" if dedans => { lien = attribut(a, "href").map(str::to_string); titre.clear(); }
                _ => {}
            },
            Jeton::Ferme(n) => match n.as_str() { "nav" => { dedans = false; niveau = 0; } "ol" if dedans => niveau = niveau.saturating_sub(1), "a" if dedans => if let Some(l) = lien.take() { r.push((niveau.max(1), titre.trim().to_string(), joindre(chemin, &l))); }, _ => {} },
            Jeton::Texte(t) => if dedans { titre.push_str(t); if t.ends_with(char::is_whitespace) { titre.push(' '); } },
            Jeton::Svg(_) => {}
        }
    }
    for x in &mut r { x.1 = x.1.split_whitespace().collect::<Vec<_>>().join(" "); }
    r.retain(|x| !x.1.is_empty());
    r
}

// ---------- Texte mis en lignes ----------

#[derive(Clone)]
enum Atome {
    /// Morceau de mot d'un seul style : police, style, signes et largeur.
    Mot { police: usize, style: usize, signes: Vec<(u16, f32, char)>, l: f32 },
    Espace { police: usize, style: usize, signe: u16, l: f32, fixe: bool },
    /// Endroit ou l'on peut couper ; vrai : avec un trait d'union.
    Coupe(bool),
    Image { im: Image, l: f32, h: f32, style: usize },
    Saut,
}
struct Ligne { debut: usize, fin: usize, l: f32, derniere: bool }

fn largeur(a: &Atome) -> f32 { match a { Atome::Mot { l, .. } | Atome::Espace { l, .. } | Atome::Image { l, .. } => *l, _ => 0. } }

/// Decoupe un paragraphe en lignes de `large` points ; `retrait` : decalage de la premiere.
fn lignes(a: &[Atome], large: f32, retrait: f32) -> Vec<Ligne> {
    let (mut v, mut debut, mut i, mut l) = (vec![], 0, 0, 0.);
    // Derniere coupe possible : fin de la ligne, debut de la suivante, largeur jusque-la.
    let mut coupe: Option<(usize, usize, f32)> = None;
    while i < a.len() {
        let place = large - if v.is_empty() { retrait } else { 0. };
        match &a[i] {
            Atome::Saut => { v.push(Ligne { debut, fin: i, l, derniere: true }); (debut, l, coupe) = (i + 1, 0., None); i += 1; continue; }
            Atome::Espace { fixe: false, .. } => { if i == debut { debut += 1; i += 1; continue; } coupe = Some((i, i + 1, l)); }
            Atome::Coupe(_) => coupe = Some((i + 1, i + 1, l)),
            _ => {}
        }
        let w = largeur(&a[i]);
        if l + w > place + 0.05 && !matches!(a[i], Atome::Espace { .. }) && i > debut {
            let (fin, suite, lc) = coupe.unwrap_or((i, i, l));
            v.push(Ligne { debut, fin, l: lc, derniere: false });
            (debut, i, l, coupe) = (suite, suite, 0., None);
            continue;
        }
        l += w;
        i += 1;
    }
    if debut < a.len() { v.push(Ligne { debut, fin: a.len(), l, derniere: true }); }
    v
}

// ---------- Mise en pages ----------

#[derive(Default)]
struct PageFaite { contenu: String, polices: BTreeSet<usize>, images: BTreeSet<usize>, liens: Vec<([f32; 4], usize)>, vide: bool }

#[derive(Default)]
struct Cellule { atomes: Vec<Atome>, entete: bool, colonnes: usize }

struct Auteur<'a> {
    z: &'a Archive<'a>, pdf: Pdf, polices: Vec<Option<Police>>, choix: &'a Polices, rangs: HashMap<String, usize>,
    pages: Vec<PageFaite>, y: f32, marge: f32, debut: bool,
    styles: Vec<Style>, atomes: Vec<Atome>, a_texte: bool, espace: bool,
    images: HashMap<String, Option<Image>>,
    /// Ancres en attente du prochain bloc ; puis leur page et leur hauteur.
    ancres: Vec<String>, places: HashMap<String, (usize, f32)>,
    liens: Vec<(String, String)>, titres: Vec<Titre>,
    table: Option<Vec<Vec<Cellule>>>, dans_cellule: bool,
}

fn est_large(c: char) -> bool { matches!(c as u32, 0x2e80..=0x9fff | 0xac00..=0xd7af | 0xf900..=0xfaff | 0xfe30..=0xfe4f | 0xff00..=0xffef | 0x20000..=0x3ffff) }
/// Ecritures qui demandent un moteur de composition que nous n'avons pas.
fn est_complexe(c: char) -> bool { matches!(c as u32, 0x590..=0x8ff | 0x900..=0x109f | 0x1780..=0x17ff | 0xfb1d..=0xfdff | 0xfe70..=0xfeff) }

impl Auteur<'_> {
    fn police(&mut self, chemin: &str) -> Option<usize> {
        if let Some(&r) = self.rangs.get(chemin) { return self.polices[r].is_some().then_some(r); }
        self.rangs.insert(chemin.into(), self.polices.len());
        self.polices.push(Police::lire(chemin));
        self.polices.last()?.is_some().then(|| self.polices.len() - 1)
    }
    /// La police du style, puis celles de secours, pour un mot entier.
    fn composer(&mut self, t: &str, s: &Style) -> (usize, Vec<(u16, f32, char)>) {
        let variante = s.gras as usize + 2 * s.ital as usize;
        let choix = self.choix;
        let f = [&choix.serif, &choix.sans, &choix.fixe][s.famille as usize % 3];
        for c in std::iter::once(&f[variante]).chain(&choix.secours).chain(std::iter::once(&choix.sans[variante])) {
            let Some(p) = self.police(c) else { continue };
            if let Some(v) = self.polices[p].as_mut().and_then(|p| p.mesurer(t)) { return (p, t.chars().zip(v).map(|(c, (g, l))| (g, l * s.corps_reel(), c)).collect()); }
        }
        let p = self.police(&f[0]).unwrap_or(0);
        // Signe absent de toutes les polices : la case vide de la premiere.
        let l = self.polices[p].as_ref().map_or(0.5, Police::case) * s.corps_reel();
        (p, t.chars().map(|c| (0, l, c)).collect())
    }
    fn style(&mut self, s: &Style) -> usize { if self.styles.last() != Some(s) { self.styles.push(*s); } self.styles.len() - 1 }

    fn ecrire(&mut self, t: &str, s: &Style) {
        let st = self.style(s);
        let mut mot = String::new();
        for c in t.chars() {
            let blanc = matches!(c, ' ' | '\n' | '\t' | '\r' | '\u{c}');
            if s.pre && blanc {
                self.mot(&mut mot, st);
                match c { '\n' => { self.a_texte = true; self.atomes.push(Atome::Saut); } '\r' => {} _ => for _ in 0..if c == '\t' { 4 } else { 1 } { self.blanc(' ', st, true); } }
            } else if blanc {
                self.mot(&mut mot, st);
                if self.a_texte && !self.espace { self.blanc(' ', st, false); self.espace = true; }
            } else if matches!(c, '\u{a0}' | '\u{202f}' | '\u{2009}') {
                self.mot(&mut mot, st);
                self.blanc(c, st, true);
            } else if c == '\u{ad}' { self.mot(&mut mot, st); self.atomes.push(Atome::Coupe(true)); }
            else if c == '\u{200b}' { self.mot(&mut mot, st); self.atomes.push(Atome::Coupe(false)); }
            else if c.is_control() || matches!(c, '\u{200c}'..='\u{200f}' | '\u{feff}' | '\u{2060}' | '\u{fe00}'..='\u{fe0f}') {}
            else if est_large(c) {
                self.mot(&mut mot, st);
                // Pas de ligne qui commence par une ponctuation fermante.
                if !matches!(c, '、' | '。' | '，' | '．' | '」' | '』' | '）' | '！' | '？' | '：' | '；' | 'ー' | '々' | '】' | '》' | '〉') && matches!(self.atomes.last(), Some(Atome::Mot { .. })) && !matches!(self.atomes.last(), Some(Atome::Mot { signes, .. }) if matches!(signes[signes.len() - 1].2, '「' | '『' | '（' | '【' | '《' | '〈')) { self.atomes.push(Atome::Coupe(false)); }
                mot.push(c);
                self.mot(&mut mot, st);
            } else {
                mot.extend(c.to_uppercase().filter(|_| s.majuscules));
                if !s.majuscules { mot.push(c); }
                if matches!(c, '-' | '–' | '—' | '/') && mot.chars().count() > 1 { self.mot(&mut mot, st); self.atomes.push(Atome::Coupe(false)); }
            }
        }
        self.mot(&mut mot, st);
    }
    fn blanc(&mut self, c: char, style: usize, fixe: bool) {
        let s = self.styles[style];
        let (police, v) = self.composer(if matches!(c, '\u{202f}' | '\u{2009}') { "\u{a0}" } else { " " }, &s);
        let l = v[0].1 * if matches!(c, '\u{202f}' | '\u{2009}') { 0.6 } else { 1. };
        self.atomes.push(Atome::Espace { police, style, signe: v[0].0, l, fixe });
    }
    fn mot(&mut self, t: &mut String, style: usize) {
        if t.is_empty() { return; }
        let s = self.styles[style];
        let (police, signes) = self.composer(t, &s);
        (self.a_texte, self.espace) = (true, false);
        // Aucune police n'a tout le mot : signe par signe, sans autoriser de coupure.
        if signes.len() > 1 && signes.iter().all(|x| x.0 == 0) {
            for c in std::mem::take(t).chars() {
                let (police, mut v) = self.composer(c.encode_utf8(&mut [0; 4]), &s);
                let l = v[0].1;
                match self.atomes.last_mut() {
                    Some(Atome::Mot { police: p, style: k, signes, l: total }) if *p == police && *k == style => { signes.append(&mut v); *total += l; }
                    _ => self.atomes.push(Atome::Mot { police, style, signes: v, l }),
                }
            }
            return;
        }
        t.clear();
        // Un mot plus large que la page (adresse web) peut se couper n'importe ou.
        let large = L - 2. * COTE - 60.;
        if signes.iter().map(|x| x.1).sum::<f32>() > large {
            for m in signes.chunks(6) { self.atomes.push(Atome::Mot { police, style, l: m.iter().map(|x| x.1).sum(), signes: m.to_vec() }); self.atomes.push(Atome::Coupe(false)); }
            return;
        }
        self.atomes.push(Atome::Mot { police, style, l: signes.iter().map(|x| x.1).sum(), signes });
    }

    fn page(&mut self) -> usize { self.pages.len() - 1 }
    fn nouvelle_page(&mut self) {
        if self.pages.last().is_none_or(|p| !p.vide) { self.pages.push(PageFaite { vide: true, ..Default::default() }); }
        (self.y, self.marge, self.debut) = (TETE, 0., true);
    }
    fn reste(&self) -> f32 { H - PIED - self.y }
    fn poser_ancres(&mut self) {
        let (p, y) = (self.page(), H - self.y + 8.);
        for a in std::mem::take(&mut self.ancres) { self.places.entry(a).or_insert((p, y)); }
    }

    /// Dessine une ligne dont la case commence en (x, y du haut).
    #[allow(clippy::too_many_arguments)]
    fn tracer(&mut self, a: &[Atome], l: &Ligne, x: f32, y: f32, large: f32, hl: f32, corps: f32, align: Aligne) {
        let vides = a[l.debut..l.fin].iter().filter(|a| matches!(a, Atome::Espace { fixe: false, .. })).count();
        let libre = (large - l.l).max(0.);
        let (mut x, extra) = match align {
            Aligne::Centre => (x + libre / 2., 0.),
            Aligne::Droite => (x + libre, 0.),
            // Une ligne trop vide n'est pas etiree : les trous generaient la lecture.
            Aligne::Justifie if !l.derniere && vides > 0 && libre / vides as f32 <= corps * 0.75 => (x, libre / vides as f32),
            _ => (x, 0.),
        };
        let base = H - y - hl + (hl - corps) / 2. + corps * 0.2;
        let mut c = String::new();
        let mut ouvert: Option<(usize, usize)> = None;
        let p = self.pages.len() - 1;
        let mut suite: Vec<Atome> = a[l.debut..l.fin].to_vec();
        // Coupe au trait d'union conditionnel : le trait apparait.
        if let (Some(Atome::Coupe(true)), Some(&Atome::Mot { style, .. })) = (suite.last(), suite.iter().rev().find(|a| matches!(a, Atome::Mot { .. }))) {
            let s = self.styles[style];
            let (police, signes) = self.composer("-", &s);
            suite.push(Atome::Mot { police, style, l: signes[0].1, signes });
        }
        for at in &suite {
            let w = largeur(at) + if matches!(at, Atome::Espace { fixe: false, .. }) { extra } else { 0. };
            let style = match at { Atome::Mot { style, .. } | Atome::Espace { style, .. } | Atome::Image { style, .. } => *style, _ => continue };
            let s = self.styles[style];
            match at {
                Atome::Image { im, l: li, h, .. } => {
                    if ouvert.take().is_some() { c.push_str("]TJ ET\n"); }
                    let _ = writeln!(c, "q {li:.2} 0 0 {h:.2} {x:.2} {:.2} cm/I{} Do Q", base - h * 0.12, im.objet);
                    self.pages[p].images.insert(im.objet);
                }
                Atome::Mot { police, .. } | Atome::Espace { police, .. } => {
                    if ouvert != Some((*police, style)) {
                        if ouvert.is_some() { c.push_str("]TJ ET\n"); }
                        let k = s.couleur;
                        let [r, v, b] = [k >> 16, k >> 8 & 255, k & 255].map(|v| v as f32 / 255.);
                        let _ = write!(c, "BT {r:.3} {v:.3} {b:.3} rg/F{police} {:.2} Tf {x:.2} {:.2} Td[", s.corps_reel(), base + s.corps * match s.hauteur { 1 => 0.34, -1 => -0.14, _ => 0. });
                        self.pages[p].polices.insert(*police);
                        ouvert = Some((*police, style));
                    }
                    if let Some(f) = self.polices[*police].as_mut() {
                        match at {
                            Atome::Mot { signes, .. } => { c.push('<'); for (g, _, ch) in signes { f.servir(*g, *ch); let _ = write!(c, "{g:04X}"); } c.push('>'); }
                            Atome::Espace { signe, l: le, .. } => { f.servir(*signe, ' '); let propre = f.mesurer(" ").map_or(*le, |v| v[0].1 * s.corps_reel()); let _ = write!(c, "<{signe:04X}>{:.0}", -(w - propre) * 1000. / s.corps_reel()); }
                            _ => {}
                        }
                    }
                }
                _ => {}
            }
            let trait_ = |dy: f32| format!("q {:.3} g {x:.2} {:.2} {w:.2} {:.2} re f Q\n", 0.25, base + dy, (s.corps * 0.05).max(0.4));
            if (s.souligne || s.barre) && !matches!(at, Atome::Image { .. }) {
                if ouvert.take().is_some() { c.push_str("]TJ ET\n"); }
                if s.souligne { c += &trait_(-s.corps * 0.14); }
                if s.barre { c += &trait_(s.corps * 0.26); }
            }
            if let Some(li) = s.lien {
                let r = [x, base - s.corps * 0.25, x + w, base + s.corps * 0.85];
                match self.pages[p].liens.last_mut() { Some((d, k)) if *k == li && (d[1] - r[1]).abs() < 1. && (d[2] - r[0]).abs() < 1. => d[2] = r[2], _ => self.pages[p].liens.push((r, li)) }
            }
            x += w;
        }
        if ouvert.is_some() { c.push_str("]TJ ET\n"); }
        let page = &mut self.pages[p];
        page.contenu += &c;
        page.vide = false;
    }

    /// Hauteur d'une ligne : la plus grande lettre ou image qu'elle porte.
    fn hauteur(&self, a: &[Atome], l: &Ligne, interligne: f32, corps: f32) -> f32 {
        a[l.debut..l.fin].iter().fold(corps * interligne, |h, a| match a { Atome::Mot { style, .. } => h.max(self.styles[*style].corps * 1.18), Atome::Image { h: hi, .. } => h.max(hi * 1.08), _ => h })
    }

    /// Fin d'un paragraphe : le met en pages.
    #[allow(clippy::too_many_arguments)]
    fn paragraphe(&mut self, s: &Style, gauche: f32, droite: f32, haut: f32, bas: f32, puce: Option<String>, titre: bool) {
        while matches!(self.atomes.last(), Some(Atome::Espace { fixe: false, .. } | Atome::Coupe(_))) { self.atomes.pop(); }
        let a = std::mem::take(&mut self.atomes);
        (self.a_texte, self.espace) = (false, false);
        self.marge = self.marge.max(haut);
        if !a.iter().any(|a| !matches!(a, Atome::Espace { .. } | Atome::Coupe(_))) { self.marge = self.marge.max(bas); return; }
        let large = (L - 2. * COTE - gauche - droite).max(120.);
        let gauche = gauche.min(L - 2. * COTE - large).max(0.);
        let retrait = if matches!(s.align, Aligne::Centre | Aligne::Droite) || puce.is_some() { 0. } else { s.retrait.max(-gauche) };
        let v = lignes(&a, large, retrait);
        let hs: Vec<f32> = v.iter().map(|l| self.hauteur(&a, l, if titre { s.interligne.min(1.25) } else { s.interligne }, s.corps)).collect();
        let saut = if self.debut { self.marge.min(if self.page() > 0 { 60. } else { 90. }) } else { self.marge };
        // Un titre reste avec le debut de son texte.
        let mini = if titre { hs.iter().sum::<f32>() + CORPS * 3.2 } else { hs.iter().take(2).sum() };
        if saut + mini > self.reste() && !self.pages[self.pages.len() - 1].vide { self.nouvelle_page(); } else { self.y += saut; }
        self.poser_ancres();
        for (i, l) in v.iter().enumerate() {
            // Ni premiere ni derniere ligne isolee.
            let seule = i + 2 == v.len() && v.len() > 2 && hs[i] + hs[i + 1] > self.reste() + 0.1 && hs[i] <= self.reste();
            if (hs[i] > self.reste() + 0.1 || seule) && !self.pages[self.pages.len() - 1].vide { self.nouvelle_page(); }
            let r = if i == 0 { retrait } else { 0. };
            if i == 0 { if let Some(p) = &puce {
                let st = Style { lien: None, gras: false, ital: false, ..*s };
                let (police, signes) = self.composer(p, &st);
                let style = self.style(&st);
                let w: f32 = signes.iter().map(|x| x.1).sum();
                let m = [Atome::Mot { police, style, signes, l: w }];
                self.tracer(&m, &Ligne { debut: 0, fin: 1, l: w, derniere: true }, COTE + gauche - w - 5., self.y, w, hs[0], s.corps, Aligne::Gauche);
            } }
            self.tracer(&a, l, COTE + gauche + r, self.y, large - r, hs[i], s.corps, s.align);
            self.y += hs[i];
        }
        (self.marge, self.debut) = (bas, false);
    }

    fn image(&mut self, chemin: &str) -> Option<Image> {
        if let Some(i) = self.images.get(chemin) { return *i; }
        // Un dessin qui se contient lui-meme ne tourne pas en rond.
        self.images.insert(chemin.into(), None);
        let i = self.z.lire(chemin).and_then(|o| if chemin.to_lowercase().ends_with(".svg") { self.dessin(&String::from_utf8_lossy(&o), chemin) } else { preparer(&o).map(|p| self.pdf.image(p)) });
        self.images.insert(chemin.into(), i);
        i
    }
    /// Dessin SVG : souvent une simple image emballee, sinon rendu en pixels.
    fn dessin(&mut self, t: &str, base: &str) -> Option<Image> {
        let v = jetons(t.find('>').map_or("", |i| &t[i + 1..]));
        let v = if v.iter().any(|j| matches!(j, Jeton::Svg(_))) { v.into_iter().flat_map(|j| match j { Jeton::Svg(s) => jetons(s.find('>').map_or("", |i| &s[i + 1..])), j => vec![j] }).collect() } else { v };
        let trace = v.iter().any(|j| matches!(j, Jeton::Ouvre(n, _, _) if matches!(n.as_str(), "path" | "text" | "rect" | "circle" | "line" | "polygon" | "polyline" | "ellipse" | "use")));
        if !trace { return v.iter().find_map(|j| match j { Jeton::Ouvre(n, a, _) if n == "image" => attribut(a, "href").map(str::to_string), _ => None }).and_then(|h| self.image(&joindre(base, &h).0)); }
        let (l, h, px) = (self.choix.svg)(t.as_bytes())?;
        let mut im = self.pdf.image(depuis_rgba(l, h, &px));
        // Rendu au double de sa taille, pour rester net.
        (im.l, im.h) = (im.l / 2., im.h / 2.);
        Some(im)
    }
    /// Taille d'une image dans la page, d'apres le style.
    fn taille(&self, im: &Image, b: &Boite, large: f32) -> (f32, f32) {
        let k = im.h / im.l.max(1.);
        let mut l = match (b.large, b.haute) { (Some(Mesure::Points(p)), _) => p, (Some(Mesure::Part(p)), _) => p * large, (_, Some(Mesure::Points(p))) => p / k, _ => im.l * 0.75 }.min(large);
        let hmax = H - TETE - PIED - 4.;
        if l * k > hmax { l = hmax / k; }
        (l.max(1.), (l * k).max(1.))
    }
    fn poser_image(&mut self, im: Image, l: f32, h: f32, gauche: f32, droite: f32, align: Aligne) {
        let saut = if self.debut { 0. } else { self.marge.max(8.) };
        if saut + h > self.reste() + 0.1 && !self.pages[self.pages.len() - 1].vide { self.nouvelle_page(); } else { self.y += saut; }
        self.poser_ancres();
        let large = L - 2. * COTE - gauche - droite;
        let x = COTE + gauche + match align { Aligne::Droite => large - l, Aligne::Gauche if l < large * 0.4 => 0., _ => (large - l) / 2. }.max(-gauche);
        let p = self.page();
        let _ = writeln!(self.pages[p].contenu, "q {l:.2} 0 0 {h:.2} {x:.2} {:.2} cm/I{} Do Q", H - self.y - h, im.objet);
        self.pages[p].images.insert(im.objet);
        self.pages[p].vide = false;
        self.y += h;
        (self.marge, self.debut) = (8., false);
    }
    /// Couverture ou planche : l'image prend toute la page.
    fn planche(&mut self, im: Image) {
        self.nouvelle_page();
        self.poser_ancres();
        let k = (L / im.l).min(H / im.h);
        let (l, h) = (im.l * k, im.h * k);
        let p = self.page();
        let _ = writeln!(self.pages[p].contenu, "q {l:.2} 0 0 {h:.2} {:.2} {:.2} cm/I{} Do Q", (L - l) / 2., (H - h) / 2., im.objet);
        self.pages[p].images.insert(im.objet);
        self.pages[p].vide = false;
        self.y = H;
    }

    fn tableau(&mut self, t: Vec<Vec<Cellule>>, s: &Style, gauche: f32, droite: f32) {
        let n = t.iter().map(|r| r.iter().map(|c| c.colonnes).sum::<usize>()).max().unwrap_or(0);
        if n == 0 { return; }
        let large = L - 2. * COTE - gauche - droite;
        const DANS: f32 = 5.;
        // Largeur de chaque colonne : selon son contenu, sans en ecraser aucune.
        let (mut voulu, mut mini) = (vec![12f32; n], vec![12f32; n]);
        for r in &t {
            let mut c = 0;
            for x in r {
                if x.colonnes == 1 {
                    let mot = x.atomes.iter().map(largeur).fold(0., f32::max);
                    let tout = x.atomes.split(|a| matches!(a, Atome::Saut)).map(|l| l.iter().map(largeur).sum::<f32>()).fold(0., f32::max);
                    (voulu[c], mini[c]) = (voulu[c].max(tout + 2. * DANS), mini[c].max(mot + 2. * DANS));
                }
                c += x.colonnes;
            }
        }
        let (sv, sm) = (voulu.iter().sum::<f32>(), mini.iter().sum::<f32>());
        let l: Vec<f32> = if sv <= large { voulu } else if sm < large { let k = (large - sm) / (sv - sm).max(0.1); mini.iter().zip(&voulu).map(|(m, v)| m + (v - m) * k).collect() } else { mini.iter().map(|m| m * large / sm).collect() };
        self.marge = self.marge.max(8.);
        if !self.debut { self.y += self.marge; }
        self.marge = 0.;
        for r in t {
            let mut faites = vec![];
            let (mut x, mut c, mut hr) = (COTE + gauche, 0, 0f32);
            for cel in r {
                let w: f32 = l[c..(c + cel.colonnes).min(n)].iter().sum();
                c = (c + cel.colonnes).min(n - 1).max(c);
                let v = lignes(&cel.atomes, (w - 2. * DANS).max(8.), 0.);
                let hs: Vec<f32> = v.iter().map(|l| self.hauteur(&cel.atomes, l, 1.3, s.corps)).collect();
                hr = hr.max(hs.iter().sum::<f32>() + 6.);
                faites.push((x, w, cel, v, hs));
                x += w;
            }
            if hr > self.reste() && !self.pages[self.pages.len() - 1].vide { self.nouvelle_page(); }
            self.poser_ancres();
            let haut = self.y;
            for (x, w, cel, v, hs) in faites {
                let mut y = haut + 3.;
                for (l, h) in v.iter().zip(hs) {
                    if y + h > H - 16. { break; }
                    self.tracer(&cel.atomes, l, x + DANS, y, w - 2. * DANS, h, s.corps, if cel.entete { Aligne::Centre } else if s.align == Aligne::Justifie { Aligne::Gauche } else { s.align });
                    y += h;
                }
            }
            self.y = (haut + hr).min(H - PIED);
            let p = self.page();
            let _ = writeln!(self.pages[p].contenu, "q 0.8 g {:.2} {:.2} {:.2} 0.5 re f Q", COTE + gauche, H - self.y, l.iter().sum::<f32>());
        }
        (self.marge, self.debut) = (10., false);
    }
}
impl Style { /** Corps reel : un exposant est plus petit. */ fn corps_reel(&self) -> f32 { if self.hauteur != 0 { self.corps * 0.68 } else { self.corps } } }

struct Niveau { style: Style, boite: Boite, gauche: f32, droite: f32, cache: bool, compteur: Option<usize>, puce: RefCell<Option<String>>, nom: String }

impl Auteur<'_> {
    fn document(&mut self, chemin: &str, feuilles: &mut HashMap<String, String>) {
        let nom = chemin.to_lowercase();
        if [".jpg", ".jpeg", ".png", ".gif", ".webp"].iter().any(|x| nom.ends_with(x)) {
            self.nouvelle_page();
            self.ancres.push(format!("{chemin}#"));
            if let Some(i) = self.image(chemin) { self.planche(i); }
            return;
        }
        let Some(t) = self.z.texte(chemin) else { return };
        let v = jetons(&t);
        self.nouvelle_page();
        self.ancres.push(format!("{chemin}#"));
        if chemin.to_lowercase().ends_with(".svg") { if let Some(i) = self.dessin(&t, chemin) { self.planche(i); } return; }
        let mut f = Feuille::de_base();
        for (i, j) in v.iter().enumerate() {
            if let Jeton::Ouvre(n, a, _) = j {
                if n == "link" && attribut(a, "rel").is_some_and(|r| r.contains("stylesheet") && !r.contains("alternate")) {
                    if let Some(h) = attribut(a, "href") {
                        let c = joindre(chemin, h).0;
                        let t = feuilles.entry(c.clone()).or_insert_with(|| self.z.texte(&c).unwrap_or_default());
                        f.ajouter(t, 1);
                    }
                }
                if n == "style" { if let Some(Jeton::Texte(t)) = v.get(i + 1) { f.ajouter(t, 1); } }
            }
        }
        let corps = v.iter().position(|j| matches!(j, Jeton::Ouvre(n, _, _) if n == "body")).unwrap_or(0);
        // Une page faite d'une seule image (couverture, planche) la montre en grand.
        let ecrit = v[corps..].iter().any(|j| matches!(j, Jeton::Texte(t) if !t.trim().is_empty()));
        let images: Vec<_> = v[corps..].iter().filter(|j| matches!(j, Jeton::Svg(_)) || matches!(j, Jeton::Ouvre(n, _, _) if n == "img" || n == "image")).collect();
        if !ecrit && !images.is_empty() {
            for j in images {
                let i = match j { Jeton::Svg(s) => self.dessin(s, chemin), Jeton::Ouvre(_, a, _) => attribut(a, "src").or(attribut(a, "href")).and_then(|h| self.image(&joindre(chemin, h).0)), _ => None };
                if let Some(i) = i { self.planche(i); }
            }
            return;
        }
        let base = Style { corps: CORPS, gras: false, ital: false, famille: 0, align: Aligne::Gauche, retrait: 0., interligne: 1.42, pre: false, majuscules: false, hauteur: 0, souligne: false, barre: false, couleur: 0, puces: true, lien: None };
        let mut parents: Vec<Element> = vec![];
        let mut pile = vec![Niveau { style: base, boite: Boite::default(), gauche: 0., droite: 0., cache: false, compteur: None, puce: RefCell::new(None), nom: String::new() }];
        for j in &v {
            match j {
                Jeton::Texte(t) => { let n = &pile[pile.len() - 1]; if !n.cache { let s = n.style; if self.table.is_none() || self.dans_cellule { self.ecrire(t, &s); } } }
                Jeton::Svg(s) => { let n = &pile[pile.len() - 1]; if !n.cache { let (st, g, d) = (n.style, n.gauche, n.droite); if let Some(i) = self.dessin(s, chemin) { self.illustrer(i, &Boite::default(), &st, g, d); } } }
                Jeton::Ouvre(nom, a, vide) => {
                    let vide = *vide || matches!(nom.as_str(), "br" | "img" | "hr" | "meta" | "link" | "input" | "col" | "source" | "wbr" | "image");
                    parents.push(Element::nouveau(nom, a));
                    let h = &pile[pile.len() - 1];
                    let (mut s, mut b) = f.appliquer(&parents, &h.style, attribut(a, "style"), L - 2. * COTE);
                    let (g0, d0, cache) = (h.gauche, h.droite, h.cache || b.cache || attribut(a, "hidden").is_some());
                    if let Some(x) = attribut(a, "align") { s.align = match x { "center" | "middle" => Aligne::Centre, "right" => Aligne::Droite, "justify" => Aligne::Justifie, _ => s.align }; }
                    if cache { parents.pop(); if !vide { parents.push(Element::nouveau(nom, a)); pile.push(Niveau { style: s, boite: b, gauche: g0, droite: d0, cache: true, compteur: None, puce: RefCell::new(None), nom: nom.clone() }); } continue; }
                    if b.bloc || matches!(nom.as_str(), "td" | "th") { self.fermer_bloc(&pile); }
                    if let Some(i) = attribut(a, "id").or(attribut(a, "name").filter(|_| nom == "a")) { self.ancres.push(format!("{chemin}#{i}")); }
                    if b.avant && self.table.is_none() { self.nouvelle_page(); }
                    match nom.as_str() {
                        "br" => { self.a_texte = true; self.espace = false; while matches!(self.atomes.last(), Some(Atome::Espace { fixe: false, .. })) { self.atomes.pop(); } self.atomes.push(Atome::Saut); }
                        "hr" => if self.table.is_none() {
                            self.y += self.marge.max(12.);
                            if self.reste() < 14. { self.nouvelle_page(); }
                            let p = self.page();
                            let _ = writeln!(self.pages[p].contenu, "q 0.7 g {:.2} {:.2} {:.2} 0.6 re f Q", L / 2. - 50., H - self.y, 100.);
                            self.pages[p].vide = false;
                            self.marge = 12.;
                        },
                        "img" | "image" => {
                            if let (None, Some(l)) = (b.large, attribut(a, "width")) { b.large = l.strip_suffix('%').and_then(|v| v.parse().ok()).map(|v: f32| Mesure::Part(v / 100.)).or(l.trim_end_matches("px").parse().ok().map(|v: f32| Mesure::Points(v * 0.75))); }
                            if let Some(i) = attribut(a, "src").or(attribut(a, "href")).and_then(|h| self.image(&joindre(chemin, h).0)) { self.illustrer(i, &b, &s, g0, d0); }
                            else if let Some(t) = attribut(a, "alt") { self.ecrire(t, &s); }
                        }
                        "a" => if let Some(h) = attribut(a, "href") {
                            let web = h.contains("://") || h.starts_with("mailto:");
                            let l = if web { (h.to_string(), String::new()) } else { joindre(chemin, h) };
                            self.liens.push(l);
                            s.lien = Some(self.liens.len() - 1);
                            if s.couleur == 0 { s.couleur = 0x2b4a8b; }
                        },
                        "table" if self.table.is_none() => self.table = Some(vec![]),
                        "tr" => if let Some(t) = &mut self.table { t.push(vec![]); },
                        "td" | "th" => if let Some(t) = &mut self.table {
                            if t.is_empty() { t.push(vec![]); }
                            let c = attribut(a, "colspan").and_then(|c| c.parse().ok()).unwrap_or(1usize).clamp(1, 40);
                            if let Some(r) = t.last_mut() { r.push(Cellule { atomes: vec![], entete: nom == "th", colonnes: c }); }
                            self.dans_cellule = true;
                        },
                        _ => {}
                    }
                    if vide { parents.pop(); continue; }
                    let mut n = Niveau { style: s, boite: b, gauche: g0, droite: d0, cache: false, compteur: None, puce: RefCell::new(None), nom: nom.clone() };
                    if b.bloc {
                        // Un conteneur ne resserre guere le texte : ses marges sont pensees pour un grand ecran.
                        let max = if matches!(nom.as_str(), "div" | "section" | "article" | "main") { 18. } else { 110. };
                        (n.gauche, n.droite) = ((g0 + b.gauche.min(max)).min(150.), (d0 + b.droite.min(max)).min(110.));
                        // La page a deja ses marges : celles du livre entier ne s'y ajoutent pas.
                        if matches!(nom.as_str(), "html" | "body") { (n.gauche, n.droite) = (0., 0.); }
                        else if self.table.is_none() { self.marge = self.marge.max(b.haut); }
                    }
                    if matches!(nom.as_str(), "ul" | "ol") { n.gauche = g0 + 19.; n.compteur = Some(if nom == "ol" { attribut(a, "start").and_then(|v| v.parse().ok()).unwrap_or(1) } else { 0 }); }
                    if nom == "li" {
                        let puces = s.puces;
                        if let Some(p) = pile.iter_mut().rev().find(|p| p.compteur.is_some()) {
                            let c = p.compteur.unwrap_or(0);
                            if puces { n.puce = RefCell::new(Some(if c == 0 { "•".into() } else { p.compteur = Some(c + 1); format!("{c}.") })); }
                        }
                    }
                    pile.push(n);
                }
                Jeton::Ferme(nom) => {
                    let Some(k) = pile.iter().rposition(|n| n.nom == *nom).filter(|&k| k > 0) else { continue };
                    while pile.len() > k {
                        let n = &pile[pile.len() - 1];
                        let (b, cache, s, g, d, nom) = (n.boite, n.cache, n.style, n.gauche, n.droite, n.nom.clone());
                        if !cache && (b.bloc || matches!(nom.as_str(), "td" | "th")) {
                            self.fermer_bloc(&pile);
                            if self.table.is_none() { self.marge = self.marge.max(b.bas); }
                        }
                        match nom.as_str() {
                            "td" | "th" if !cache => { let a = std::mem::take(&mut self.atomes); (self.a_texte, self.espace, self.dans_cellule) = (false, false, false); if let Some(c) = self.table.as_mut().and_then(|t| t.last_mut()).and_then(|r| r.last_mut()) { c.atomes = a; while matches!(c.atomes.last(), Some(Atome::Saut | Atome::Espace { .. } | Atome::Coupe(_))) { c.atomes.pop(); } } }
                            "table" if !cache => if let Some(t) = self.table.take() { let mut s = s; s.interligne = 1.3; self.tableau(t, &s, g, d); self.dans_cellule = false; },
                            _ => {}
                        }
                        if b.apres && self.table.is_none() && !cache { self.nouvelle_page(); }
                        pile.pop();
                        parents.pop();
                    }
                }
            }
        }
        self.fermer_bloc(&pile);
        self.table = None;
        self.poser_ancres();
    }
    fn illustrer(&mut self, i: Image, b: &Boite, s: &Style, g: f32, d: f32) {
        let large = L - 2. * COTE - g - d;
        let (l, h) = self.taille(&i, b, large);
        let style = self.style(s);
        // Petite image dans une phrase : elle reste dans la ligne.
        if self.dans_cellule || (h < s.corps * 2.6 && l < large * 0.6) {
            let k = if self.dans_cellule { (110. / l).min(1.) } else { 1. };
            self.atomes.push(Atome::Image { im: i, l: l * k, h: h * k, style });
            (self.a_texte, self.espace) = (true, false);
            return;
        }
        self.paragraphe(s, g, d, 0., 0., None, false);
        self.poser_image(i, l, h, g, d, s.align);
    }
    /// Le texte accumule appartient au bloc du haut de la pile.
    fn fermer_bloc(&mut self, pile: &[Niveau]) {
        if self.table.is_some() {
            if self.dans_cellule && self.a_texte && !matches!(self.atomes.last(), Some(Atome::Saut)) { self.atomes.push(Atome::Saut); self.espace = true; }
            return;
        }
        if !self.a_texte { self.atomes.clear(); self.espace = false; return; }
        let n = &pile[pile.len() - 1];
        let bloc = pile.iter().rev().find(|n| n.boite.bloc).unwrap_or(n);
        let (s, g, d) = (bloc.style, bloc.gauche, bloc.droite);
        let titre = pile.iter().rev().find_map(|n| matches!(n.nom.as_str(), "h1" | "h2" | "h3" | "h4" | "h5" | "h6").then(|| (n.nom.as_bytes()[1] - b'0') as usize));
        // La puce ne sert qu'au premier paragraphe de l'element.
        let puce = pile.iter().rev().find_map(|n| n.puce.borrow_mut().take());
        let texte: String = if titre.is_some() { self.atomes.iter().map(|a| match a { Atome::Mot { signes, .. } => signes.iter().map(|s| s.2).collect(), Atome::Espace { .. } | Atome::Saut => " ".to_string(), _ => String::new() }).collect() } else { String::new() };
        self.paragraphe(&s, g, d, 0., 0., puce, titre.is_some());
        if let Some(niveau) = titre.filter(|n| *n <= 3) { let t = texte.split_whitespace().collect::<Vec<_>>().join(" "); if !t.is_empty() { let (page, y) = (self.page(), H - self.y + 40.); self.titres.push(Titre { niveau, texte: t, page, y: y.min(H) }); } }
    }
}

// ---------- Conversion ----------

pub fn convertir(z: &Archive, choix: &Polices) -> Result<Vec<u8>, String> {
    // Livres chiffres : seul le brouillage des polices est sans consequence.
    if let Some(t) = z.texte("META-INF/encryption.xml") {
        let ouvert = |a: &str| a.contains("idpf.org/2008/embedding") || a.contains("ns.adobe.com/pdf/enc");
        if jetons(&t).iter().any(|j| matches!(j, Jeton::Ouvre(n, a, _) if n == "encryptionmethod" && !attribut(a, "algorithm").is_some_and(ouvert))) {
            return Err("Ce livre est protégé par un verrou numérique (DRM) : Yorg ne peut pas l'ouvrir.".into());
        }
    }
    let livre = lire_livre(z).ok_or("Ce fichier n'est pas un livre EPUB valable.")?;
    let mut pdf = Pdf::default();
    let arbre = pdf.reserver();
    let mut a = Auteur {
        z, pdf, polices: vec![], choix, rangs: HashMap::new(), pages: vec![], y: TETE, marge: 0., debut: true, styles: vec![], atomes: vec![], a_texte: false, espace: false,
        images: HashMap::new(), ancres: vec![], places: HashMap::new(), liens: vec![], titres: vec![], table: None, dans_cellule: false,
    };
    let suite: Vec<String> = livre.ordre.iter().filter_map(|i| livre.objets.get(i)).filter(|o| o.genre.contains("html") || o.genre.starts_with("image/") || o.genre.is_empty() || o.genre.contains("xml")).map(|o| o.chemin.clone()).collect();
    if suite.is_empty() { return Err("Ce livre EPUB ne contient aucun texte.".into()); }
    // Ecritures non prises en charge : mieux vaut le dire que de montrer des lettres fausses.
    let (mut lettres, mut autres) = (0, 0);
    for c in suite.iter().take(12) { for j in jetons(&z.texte(c).unwrap_or_default()) { if let Jeton::Texte(t) = j { for c in t.chars().filter(|c| c.is_alphabetic()) { lettres += 1; autres += est_complexe(c) as usize; } } } }
    if autres * 5 > lettres { return Err("Ce livre utilise une écriture (arabe, hébreu, hindi...) que Yorg ne sait pas encore mettre en page.".into()); }
    let mut feuilles = HashMap::new();
    for (i, c) in suite.iter().enumerate() {
        a.document(c, &mut feuilles);
        // La couverture declaree ouvre le livre, si la premiere page n'est pas deja une image.
        if i == 0 {
            if let Some(im) = livre.couverture.as_ref().and_then(|c| a.image(c)) {
                if !a.pages.iter().any(|p| p.images.contains(&im.objet)) {
                    let (faites, ancres) = (std::mem::take(&mut a.pages), std::mem::take(&mut a.ancres));
                    a.planche(im);
                    a.pages.extend(faites);
                    a.ancres = ancres;
                    for p in a.places.values_mut() { p.0 += 1; }
                    for t in &mut a.titres { t.page += 1; }
                }
            }
        }
    }
    while a.pages.last().is_some_and(|p| p.vide) && a.pages.len() > 1 { a.pages.pop(); }
    let Auteur { mut pdf, polices, pages, places, liens, titres, .. } = a;
    let objets: Vec<Option<usize>> = polices.iter().enumerate().map(|(i, p)| p.as_ref().filter(|p| p.sert()).and_then(|p| p.ecrire(&mut pdf, &format!("Livre{i}")))).collect();
    let numeros: Vec<usize> = pages.iter().map(|_| pdf.reserver()).collect();
    let trouver = |c: &(String, String)| places.get(&format!("{}#{}", c.0, c.1)).or_else(|| places.get(&format!("{}#", c.0))).copied().map(|(p, y)| (p.min(pages.len() - 1), y));
    for (i, p) in pages.iter().enumerate() {
        let c = pdf.flux("/Filter/FlateDecode", &super::sortie::serrer(p.contenu.as_bytes()));
        let mut r = String::from("<</Font<<");
        for k in &p.polices { if let Some(o) = objets[*k] { let _ = write!(r, "/F{k} {o} 0 R"); } }
        r += ">>/XObject<<";
        for k in &p.images { let _ = write!(r, "/I{k} {k} 0 R"); }
        r += ">>>>";
        let mut notes = String::new();
        for (b, l) in &p.liens {
            let l = &liens[*l];
            let but = if l.0.contains("://") || l.0.starts_with("mailto:") {
                format!("/A<</S/URI/URI({})>>", l.0.chars().filter(|c| c.is_ascii_graphic()).flat_map(|c| if matches!(c, '(' | ')' | '\\') { vec!['\\', c] } else { vec![c] }).collect::<String>())
            } else if let Some((p, y)) = trouver(l) { format!("/Dest[{} 0 R/XYZ 0 {y:.1} 0]", numeros[p]) } else { continue };
            let _ = write!(notes, "<</Type/Annot/Subtype/Link/Border[0 0 0]/Rect[{:.1} {:.1} {:.1} {:.1}]{but}>>", b[0], b[1], b[2], b[3]);
        }
        let notes = if notes.is_empty() { notes } else { format!("/Annots[{notes}]") };
        pdf.poser(numeros[i], format!("<</Type/Page/Parent {arbre} 0 R/MediaBox[0 0 {L} {H}]/Resources{r}/Contents {c} 0 R{notes}>>"));
    }
    let sommaire: Vec<Titre> = livre.sommaire.map(|c| lire_sommaire(z, &c)).unwrap_or_default().into_iter().filter_map(|(niveau, texte, but)| trouver(&but).map(|(page, y)| Titre { niveau, texte, page, y })).collect();
    Ok(conclure(pdf, arbre, &numeros, if sommaire.is_empty() { &titres } else { &sommaire }, &livre.fiche))
}

#[cfg(test)]
mod essais {
    use super::*;
    fn m(l: f32) -> Atome { Atome::Mot { police: 0, style: 0, signes: vec![(1, l, 'a')], l } }
    fn e() -> Atome { Atome::Espace { police: 0, style: 0, signe: 0, l: 3., fixe: false } }
    #[test]
    fn les_lignes_se_coupent_aux_espaces() {
        let a = [m(40.), e(), m(40.), e(), m(40.), m(10.), e(), m(200.), Atome::Saut, m(5.)];
        let v = lignes(&a, 100., 0.);
        assert_eq!(v.iter().map(|l| (l.debut, l.fin, l.derniere)).collect::<Vec<_>>(), [(0, 3, false), (4, 6, false), (7, 8, true), (9, 10, true)]);
        assert_eq!(v[0].l, 83.);
        // Un retrait raccourcit la premiere ligne.
        assert_eq!(lignes(&a[..3], 100., 20.).len(), 2);
        assert!(lignes(&[], 100., 0.).is_empty() && lignes(&[e(), e()], 100., 0.).is_empty());
    }
    #[test]
    fn les_liens_se_suivent() {
        let j = |b, l| { let (a, c) = joindre(b, l); format!("{a}|{c}") };
        assert_eq!(j("OEBPS/texte/un.xhtml", "../images/a%20b.png"), "OEBPS/images/a b.png|");
        assert_eq!((j("a/b.xhtml", "#n1"), j("b.xhtml", "c.xhtml#x"), j("a/b", "../../../c")), ("a/b.xhtml|n1".into(), "c.xhtml|x".into(), "c|".into()));
    }
}
