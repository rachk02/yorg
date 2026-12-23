//! Copie annotee d'un PDF : les surlignages, commentaires et rubans de Yorg y deviennent de
//! vraies annotations et de vrais signets, lisibles dans les autres lecteurs.
//!
//! La copie est le fichier d'origine, octet pour octet, suivi d'une mise a jour : rien de ce
//! qui existait n'est recompose.

use lopdf::{dictionary, Dictionary, Document, IncrementalDocument, Object, ObjectId, Stream, StringFormat};

/// Un surlignage, ou un commentaire pose dans la page (`libre`).
pub struct Marque {
    pub id: u64,
    pub page: usize,
    /// 0xRRGGBB
    pub couleur: u32,
    /// (x, y, largeur, hauteur) en fractions de la page telle qu'on la voit, depuis le haut a gauche.
    pub rects: Vec<[f32; 4]>,
    pub note: String,
    pub libre: bool,
}

pub const PROTEGE: &str = "Ce PDF est protégé : il n'autorise pas l'ajout d'annotations.";

/// Texte PDF : UTF-16, pour garder les accents et les symboles.
pub fn texte(s: &str) -> Object {
    let mut v = vec![0xfe, 0xff];
    v.extend(s.encode_utf16().flat_map(u16::to_be_bytes));
    Object::String(v, StringFormat::Hexadecimal)
}
pub fn suivre<'a>(doc: &'a Document, o: &'a Object) -> Option<&'a Object> {
    doc.dereference(o).ok().map(|(_, o)| o)
}
/// Valeur d'une page, ou heritee des noeuds au-dessus d'elle.
pub fn herite<'a>(doc: &'a Document, page: ObjectId, cle: &[u8]) -> Option<&'a Object> {
    let mut d = doc.get_dictionary(page).ok()?;
    for _ in 0..64 {
        if let Some(v) = d.get(cle).ok().and_then(|o| suivre(doc, o)) { return Some(v); }
        d = suivre(doc, d.get(b"Parent").ok()?)?.as_dict().ok()?;
    }
    None
}
fn boite(doc: &Document, page: ObjectId, cle: &[u8]) -> Option<[f32; 4]> {
    let v: Vec<f32> = herite(doc, page, cle)?.as_array().ok()?.iter().filter_map(|o| suivre(doc, o)?.as_float().ok()).collect();
    let [a, b, c, d] = v[..] else { return None };
    Some([a.min(c), b.min(d), a.max(c), b.max(d)])
}

/// Cadre visible d'une page et sa rotation, pour passer de l'ecran aux coordonnees du PDF.
pub struct Repere { b: [f32; 4], tours: i64 }
impl Repere {
    pub fn de(doc: &Document, page: ObjectId) -> Self {
        let m = boite(doc, page, b"MediaBox").unwrap_or([0., 0., 612., 792.]);
        let c = boite(doc, page, b"CropBox").unwrap_or(m);
        let i = [m[0].max(c[0]), m[1].max(c[1]), m[2].min(c[2]), m[3].min(c[3])];
        let b = if i[2] > i[0] && i[3] > i[1] { i } else { m };
        let r = herite(doc, page, b"Rotate").and_then(|o| o.as_float().ok()).unwrap_or(0.) as i64;
        Self { b, tours: (r / 90).rem_euclid(4) }
    }
    fn point(&self, u: f32, v: f32) -> (f32, f32) {
        let (l, h) = (self.b[2] - self.b[0], self.b[3] - self.b[1]);
        let (x, y) = match self.tours {
            1 => (v * l, u * h),
            2 => ((1. - u) * l, v * h),
            3 => ((1. - v) * l, (1. - u) * h),
            _ => (u * l, (1. - v) * h),
        };
        (self.b[0] + x, self.b[1] + y)
    }
    /// L'inverse : un point du PDF en fractions de la page vue.
    pub fn vu(&self, x: f32, y: f32) -> (f32, f32) {
        let (x, y) = ((x - self.b[0]) / (self.b[2] - self.b[0]).max(1.), (y - self.b[1]) / (self.b[3] - self.b[1]).max(1.));
        match self.tours { 1 => (y, x), 2 => (1. - x, y), 3 => (1. - y, 1. - x), _ => (x, 1. - y) }
    }
    /// Coins haut gauche, haut droit, bas gauche, bas droit : l'ordre attendu par les lecteurs.
    fn coins(&self, [x, y, l, h]: [f32; 4]) -> [(f32, f32); 4] {
        [self.point(x, y), self.point(x + l, y), self.point(x, y + h), self.point(x + l, y + h)]
    }
}

/// Apparence d'une annotation, pour que tous les lecteurs montrent la meme chose.
fn apparence(doc: &mut Document, cadre: &[f32; 4], dessin: String, opacite: f32, fondu: &str) -> ObjectId {
    let d = dictionary! {
        "Type" => "XObject", "Subtype" => "Form",
        "BBox" => cadre.iter().map(|v| (*v).into()).collect::<Vec<Object>>(),
        "Group" => dictionary! { "S" => "Transparency" },
        "Resources" => dictionary! { "ExtGState" => dictionary! { "G" => dictionary! { "Type" => "ExtGState", "BM" => Object::Name(fondu.into()), "ca" => opacite, "CA" => opacite } } },
    };
    doc.add_object(Stream::new(d, dessin.into_bytes()))
}

fn annotation(doc: &mut Document, r: &Repere, m: &Marque, page: ObjectId, date: &str) -> Option<ObjectId> {
    let quads: Vec<_> = m.rects.iter().map(|q| r.coins(*q)).collect();
    let pts = || quads.iter().flatten();
    let min = |f: fn(&(f32, f32)) -> f32| pts().map(f).fold(f32::INFINITY, f32::min);
    let max = |f: fn(&(f32, f32)) -> f32| pts().map(f).fold(f32::NEG_INFINITY, f32::max);
    if quads.is_empty() { return None; }
    let mut cadre = [min(|p| p.0), min(|p| p.1), max(|p| p.0), max(|p| p.1)];
    let [ro, ve, bl] = [16, 8, 0].map(|d| ((m.couleur >> d) & 255) as f32 / 255.);
    let mut a = dictionary! {
        "Type" => "Annot", "P" => page, "F" => 4, "T" => texte("Yorg"),
        "NM" => Object::string_literal(format!("yorg-{}", m.id)),
        "M" => Object::string_literal(format!("D:{date}")), "CreationDate" => Object::string_literal(format!("D:{date}")),
        "C" => vec![ro.into(), ve.into(), bl.into()],
    };
    if !m.note.is_empty() { a.set("Contents", texte(&m.note)); }
    let ap = if m.libre {
        // Un petit carnet a la place du commentaire ; 18 points, taille habituelle des notes.
        let (cx, cy) = ((cadre[0] + cadre[2]) / 2., (cadre[1] + cadre[3]) / 2.);
        cadre = [cx - 9., cy - 9., cx + 9., cy + 9.];
        a.set("Subtype", "Text");
        a.set("Name", "Comment");
        a.set("F", 28); // imprimee, taille et sens constants
        let (x, y) = (cx - 7., cy - 7.);
        let lignes: String = [10., 7., 4.].iter().map(|d| format!("{:.2} {:.2} m {:.2} {:.2} l S\n", x + 3., y + d, x + 11., y + d)).collect();
        apparence(doc, &cadre, format!("/G gs\n{ro:.3} {ve:.3} {bl:.3} rg\n{x:.2} {y:.2} 14 14 re f\n1 1 1 RG 1.2 w\n{lignes}"), 1., "Normal")
    } else {
        a.set("Subtype", "Highlight");
        a.set("CA", 0.45);
        a.set("QuadPoints", quads.iter().flatten().flat_map(|p| [p.0.into(), p.1.into()]).collect::<Vec<Object>>());
        let traces: String = quads.iter().map(|q| format!("{:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l {:.2} {:.2} l h f\n", q[0].0, q[0].1, q[1].0, q[1].1, q[3].0, q[3].1, q[2].0, q[2].1)).collect();
        apparence(doc, &cadre, format!("/G gs\n{ro:.3} {ve:.3} {bl:.3} rg\n{traces}"), 0.45, "Multiply")
    };
    a.set("AP", dictionary! { "N" => ap });
    a.set("Rect", cadre.iter().map(|v| (*v).into()).collect::<Vec<Object>>());
    Some(doc.add_object(a))
}

/// Un dessin pose sur une page : points en fractions de la page vue, taille en points.
pub struct Dessin {
    pub page: usize,
    pub genre: Trace,
    pub couleur: u32,
    /// Epaisseur du trait, ou corps du texte.
    pub taille: f32,
    pub points: Vec<[f32; 2]>,
    /// Lignes deja coupees.
    pub lignes: Vec<String>,
    /// Largeur, hauteur, puis pixels RVBA.
    pub image: Option<(u32, u32, Vec<u8>)>,
}
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Trace { Stylo, Fleche, Cadre, Texte, Image }

fn dessin(doc: &mut Document, r: &Repere, m: &Dessin, page: ObjectId, date: &str, police: &mut Option<ObjectId>) -> Option<ObjectId> {
    let pts: Vec<(f32, f32)> = m.points.iter().map(|p| r.point(p[0], p[1])).collect();
    let (p0, p1) = (*pts.first()?, *pts.last()?);
    let [ro, ve, bl] = [16, 8, 0].map(|d| ((m.couleur >> d) & 255) as f32 / 255.);
    let mut marge = m.taille + 1.;
    let mut coins = pts.clone();
    let mut o: Vec<u8> = format!("q {ro:.3} {ve:.3} {bl:.3} RG {ro:.3} {ve:.3} {bl:.3} rg {:.2} w 1 J 1 j\n", m.taille).into_bytes();
    let mut ressources = Dictionary::new();
    let mut a = dictionary! {
        "Type" => "Annot", "P" => page, "F" => 4, "T" => texte("Yorg"), "M" => Object::string_literal(format!("D:{date}")),
        "C" => vec![ro.into(), ve.into(), bl.into()], "BS" => dictionary! { "W" => m.taille },
    };
    match m.genre {
        Trace::Stylo => {
            let mut s = format!("{:.2} {:.2} m\n", p0.0, p0.1);
            if pts.len() < 3 { s += &format!("{:.2} {:.2} l\n", p1.0 + 0.01, p1.1); }
            // La meme courbe qu'a l'ecran : elle passe au milieu de deux points voisins.
            let mut d = p0;
            for w in pts.windows(2).skip(1) {
                let (c, f) = (w[0], ((w[0].0 + w[1].0) / 2., (w[0].1 + w[1].1) / 2.));
                let v = |a: f32, c: f32| a + (c - a) * 2. / 3.;
                s += &format!("{:.2} {:.2} {:.2} {:.2} {:.2} {:.2} c\n", v(d.0, c.0), v(d.1, c.1), v(f.0, c.0), v(f.1, c.1), f.0, f.1);
                d = f;
            }
            if pts.len() > 2 { s += &format!("{:.2} {:.2} l\n", p1.0, p1.1); }
            o.extend((s + "S").bytes());
            a.set("Subtype", "Ink");
            a.set("InkList", vec![Object::Array(pts.iter().flat_map(|p| [p.0.into(), p.1.into()]).collect())]);
        }
        Trace::Fleche => {
            let [x, y] = gpui_pdf::barbes(p0, p1, m.taille);
            o.extend(format!("{:.2} {:.2} m {:.2} {:.2} l S {:.2} {:.2} m {:.2} {:.2} l {:.2} {:.2} l S", p0.0, p0.1, p1.0, p1.1, x.0, x.1, p1.0, p1.1, y.0, y.1).bytes());
            coins.extend([x, y]);
            a.set("Subtype", "Line");
            a.set("L", vec![p0.0.into(), p0.1.into(), p1.0.into(), p1.1.into()]);
            a.set("LE", vec!["None".into(), "OpenArrow".into()]);
        }
        Trace::Cadre => {
            o.extend(format!("{:.2} {:.2} {:.2} {:.2} re S", p0.0.min(p1.0), p0.1.min(p1.1), (p1.0 - p0.0).abs(), (p1.1 - p0.1).abs()).bytes());
            a.set("Subtype", "Square");
        }
        Trace::Texte => {
            // Le texte se lit droit meme sur une page tournee.
            let [u, v] = m.points[0];
            let (x, y) = (r.point(u + 0.1, v), r.point(u, v - 0.1));
            let unite = |q: (f32, f32)| { let (dx, dy) = (q.0 - p0.0, q.1 - p0.1); let n = dx.hypot(dy).max(0.001); (dx / n, dy / n) };
            let (dr, ha) = (unite(x), unite(y));
            let l = m.lignes.iter().map(|s| crate::formulaire::mesure(s, m.taille)).fold(0., f32::max);
            for (k, s) in m.lignes.iter().enumerate() {
                let bas = -m.taille * (0.93 + 1.2 * k as f32);
                o.extend(format!("BT /Helv {:.2} Tf {:.4} {:.4} {:.4} {:.4} {:.2} {:.2} Tm ", m.taille, dr.0, dr.1, ha.0, ha.1, p0.0 + ha.0 * bas, p0.1 + ha.1 * bas).bytes());
                o.extend(crate::formulaire::litteral(s));
                o.extend(b" Tj ET\n");
            }
            let h = m.taille * 1.2 * m.lignes.len() as f32;
            coins.extend([(p0.0 + dr.0 * l, p0.1 + dr.1 * l), (p0.0 - ha.0 * h, p0.1 - ha.1 * h), (p0.0 + dr.0 * l - ha.0 * h, p0.1 + dr.1 * l - ha.1 * h)]);
            marge = 1.;
            let f = *police.get_or_insert_with(|| doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" }));
            ressources.set("Font", dictionary! { "Helv" => f });
            a.set("Subtype", "FreeText");
            a.set("Contents", texte(&m.lignes.join("\n")));
            a.set("DA", Object::string_literal(format!("{ro:.3} {ve:.3} {bl:.3} rg /Helv {:.1} Tf", m.taille)));
            // Pas de cadre autour du texte.
            a.set("BS", dictionary! { "W" => 0 });
            a.remove(b"C");
        }
        Trace::Image => {
            let (l, h, px) = m.image.as_ref()?;
            let [u0, v0] = m.points[0];
            let [u1, v1] = *m.points.last()?;
            let (bg, bd, hg) = (r.point(u0, v1), r.point(u1, v1), r.point(u0, v0));
            let gris = |filtre: fn(&[u8; 4]) -> Vec<u8>| px.as_chunks::<4>().0.iter().flat_map(filtre).collect::<Vec<u8>>();
            let base = |espace: &str| dictionary! { "Type" => "XObject", "Subtype" => "Image", "Width" => *l as i64, "Height" => *h as i64, "ColorSpace" => Object::Name(espace.into()), "BitsPerComponent" => 8 };
            let mut masque = Stream::new(base("DeviceGray"), gris(|p| vec![p[3]]));
            let _ = masque.compress();
            let masque = doc.add_object(masque);
            let mut image = Stream::new(base("DeviceRGB"), gris(|p| p[..3].to_vec()));
            image.dict.set("SMask", masque);
            let _ = image.compress();
            let image = doc.add_object(image);
            ressources.set("XObject", dictionary! { "Im" => image });
            o.extend(format!("{:.3} {:.3} {:.3} {:.3} {:.2} {:.2} cm /Im Do", bd.0 - bg.0, bd.1 - bg.1, hg.0 - bg.0, hg.1 - bg.1, bg.0, bg.1).bytes());
            coins = vec![bg, bd, hg, (bd.0 + hg.0 - bg.0, bd.1 + hg.1 - bg.1)];
            marge = 0.;
            a.set("Subtype", "Stamp");
        }
    }
    o.extend(b"\nQ");
    let (x, y): (Vec<f32>, Vec<f32>) = coins.into_iter().unzip();
    let bord = |v: &[f32], f: fn(f32, f32) -> f32, d: f32| v.iter().copied().fold(d, f);
    let cadre: Vec<Object> = [bord(&x, f32::min, f32::INFINITY) - marge, bord(&y, f32::min, f32::INFINITY) - marge, bord(&x, f32::max, f32::NEG_INFINITY) + marge, bord(&y, f32::max, f32::NEG_INFINITY) + marge].map(Object::from).to_vec();
    let ap = doc.add_object(Stream::new(dictionary! { "Type" => "XObject", "Subtype" => "Form", "BBox" => cadre.clone(), "Resources" => ressources }, o));
    a.set("AP", dictionary! { "N" => ap });
    a.set("Rect", cadre);
    Some(doc.add_object(a))
}

/// Les pages marquees d'un ruban deviennent un groupe de signets, a la fin du plan.
fn signets(inc: &mut IncrementalDocument, pages: &[ObjectId], rubans: &[(usize, String)]) -> lopdf::Result<()> {
    let liste: Vec<_> = rubans.iter().filter_map(|(p, t)| Some((*pages.get(*p)?, t))).collect();
    if liste.is_empty() { return Ok(()); }
    let ancien = inc.get_prev_documents();
    let racine_id = ancien.trailer.get(b"Root")?.as_reference()?;
    let plan = ancien.get_dictionary(racine_id)?.get(b"Outlines").and_then(Object::as_reference).ok()
        .and_then(|id| Some((id, ancien.get_dictionary(id).ok()?.clone())));
    let dernier = plan.as_ref().and_then(|(_, d)| d.get(b"Last").ok()?.as_reference().ok()).filter(|id| ancien.get_dictionary(*id).is_ok());
    let plan_id = match &plan { Some((id, _)) => *id, None => inc.new_document.new_object_id() };
    let groupe = inc.new_document.new_object_id();
    let ids: Vec<ObjectId> = liste.iter().map(|_| inc.new_document.new_object_id()).collect();
    for (k, (page, titre)) in liste.iter().enumerate() {
        let mut d = dictionary! { "Title" => texte(titre), "Parent" => groupe, "Dest" => vec![(*page).into(), "Fit".into()] };
        if k > 0 { d.set("Prev", ids[k - 1]); }
        if let Some(n) = ids.get(k + 1) { d.set("Next", *n); }
        inc.new_document.set_object(ids[k], d);
    }
    let mut g = dictionary! { "Title" => texte("Pages marquées"), "Parent" => plan_id, "First" => ids[0], "Last" => ids[ids.len() - 1], "Count" => ids.len() as i64 };
    if let Some(id) = dernier {
        g.set("Prev", id);
        inc.opt_clone_object_to_new_document(id)?;
        inc.new_document.get_object_mut(id)?.as_dict_mut()?.set("Next", groupe);
    }
    inc.new_document.set_object(groupe, g);
    let mut d = plan.map(|p| p.1).unwrap_or_else(|| dictionary! { "Type" => "Outlines" });
    if dernier.is_none() { d.set("First", groupe); }
    d.set("Last", groupe);
    // Lignes visibles a l'ouverture ; un nombre negatif voudrait dire « replie ».
    let avant = d.get(b"Count").and_then(Object::as_i64).unwrap_or(0).max(0);
    d.set("Count", avant + 1 + ids.len() as i64);
    inc.new_document.set_object(plan_id, d);
    if dernier.is_none() {
        inc.opt_clone_object_to_new_document(racine_id)?;
        inc.new_document.get_object_mut(racine_id)?.as_dict_mut()?.set("Outlines", plan_id);
    }
    Ok(())
}

/// `date` : AAAAMMJJhhmmss suivi du fuseau, au format des PDF.
pub fn copie_annotee(source: Vec<u8>, marques: &[Marque], rubans: &[(usize, String)], dessins: &[Dessin], date: &str) -> Result<Vec<u8>, String> {
    let illisible = |e: lopdf::Error| format!("Ce PDF n'a pas pu être relu pour en faire une copie ({e}).");
    let doc = Document::load_mem(&source).map_err(|e| if source.windows(8).any(|w| w == b"/Encrypt") { PROTEGE.to_string() } else { illisible(e) })?;
    if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.has(b"Encrypt") { return Err(PROTEGE.into()); }
    let pages: Vec<ObjectId> = doc.page_iter().collect();
    let mut inc = IncrementalDocument::create_from(source, doc);
    let mut par_page: std::collections::BTreeMap<usize, (Vec<&Marque>, Vec<&Dessin>)> = Default::default();
    for m in marques { par_page.entry(m.page).or_default().0.push(m); }
    for d in dessins { par_page.entry(d.page).or_default().1.push(d); }
    let mut police = None;
    for (n, (liste, traces)) in par_page {
        let Some(&id) = pages.get(n) else { continue };
        let (r, mut annots) = {
            let ancien = inc.get_prev_documents();
            let a = ancien.get_dictionary(id).ok().and_then(|d| suivre(ancien, d.get(b"Annots").ok()?)?.as_array().ok().cloned());
            (Repere::de(ancien, id), a.unwrap_or_default())
        };
        for m in liste { annots.extend(annotation(&mut inc.new_document, &r, m, id, date).map(Object::from)); }
        for d in traces { annots.extend(dessin(&mut inc.new_document, &r, d, id, date, &mut police).map(Object::from)); }
        inc.opt_clone_object_to_new_document(id).map_err(illisible)?;
        let page: &mut Dictionary = inc.new_document.get_object_mut(id).and_then(Object::as_dict_mut).map_err(illisible)?;
        page.set("Annots", annots);
    }
    signets(&mut inc, &pages, rubans).map_err(illisible)?;
    let mut sortie = Vec::new();
    inc.save_to(&mut sortie).map_err(|e| format!("La copie n'a pas pu être écrite ({e})."))?;
    Ok(sortie)
}

/// Date UTC du jour au format des PDF.
pub fn maintenant() -> String {
    let s = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    date_pdf(s)
}
fn date_pdf(s: u64) -> String {
    // Jours depuis 1970 vers le calendrier (annees comptees a partir de mars).
    let j = (s / 86400) as i64 + 719_468;
    let (ere, je) = (j / 146_097, j % 146_097);
    let ae = (je - je / 1460 + je / 36_524 - je / 146_096) / 365;
    let ja = je - (365 * ae + ae / 4 - ae / 100);
    let mp = (5 * ja + 2) / 153;
    let (jour, mois) = (ja - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let an = ae + ere * 400 + (mois <= 2) as i64;
    format!("{an:04}{mois:02}{jour:02}{:02}{:02}{:02}Z", s / 3600 % 24, s / 60 % 60, s % 60)
}

#[cfg(test)]
mod essais {
    use super::*;

    /// Une page de 600 x 800, tournee, dont seule une partie est visible.
    fn pdf(tours: i64) -> Vec<u8> {
        let mut d = Document::with_version("1.5");
        let pages = d.new_object_id();
        let page = d.add_object(dictionary! { "Type" => "Page", "Parent" => pages });
        d.set_object(pages, dictionary! {
            "Type" => "Pages", "Kids" => vec![page.into()], "Count" => 1, "Rotate" => tours * 90,
            "MediaBox" => vec![0.into(), 0.into(), 600.into(), 800.into()],
            "CropBox" => vec![100.into(), 200.into(), 500.into(), 700.into()],
        });
        let racine = d.add_object(dictionary! { "Type" => "Catalog", "Pages" => pages });
        d.trailer.set("Root", racine);
        let mut v = Vec::new();
        d.save_to(&mut v).unwrap();
        v
    }

    #[test]
    fn la_copie_garde_l_original_et_place_les_marques() {
        // Le coin haut gauche de ce qu'on voit, selon la rotation de la page.
        for (tours, coin) in [(0, (100., 700.)), (1, (100., 200.)), (2, (500., 200.)), (3, (500., 700.))] {
            let source = pdf(tours);
            let m = Marque { id: 7, page: 0, couleur: 0xf5c518, rects: vec![[0., 0., 0.5, 0.1]], note: "Été, œuvre à 10 €".into(), libre: false };
            let trait_ = Dessin { page: 0, genre: Trace::Stylo, couleur: 0xd9362b, taille: 2., points: vec![[0.1, 0.1], [0.2, 0.15], [0.3, 0.1]], lignes: vec![], image: None };
            let copie = copie_annotee(source.clone(), &[m], &[(0, "Reçu".into())], &[trait_], "20261222153000Z").unwrap();
            assert!(copie.starts_with(&source));
            let d = Document::load_mem(&copie).unwrap();
            let page = d.get_dictionary(d.page_iter().next().unwrap()).unwrap();
            let a = suivre(&d, &page.get(b"Annots").unwrap().as_array().unwrap()[0]).unwrap().as_dict().unwrap();
            let q: Vec<f32> = a.get(b"QuadPoints").unwrap().as_array().unwrap().iter().map(|o| o.as_float().unwrap()).collect();
            assert_eq!((q[0], q[1]), coin, "rotation {tours}");
            assert_eq!(a.get(b"Contents").unwrap(), &texte("Été, œuvre à 10 €"));
        }
    }

    #[test]
    fn un_fichier_qui_n_est_pas_un_pdf_est_refuse() {
        assert!(copie_annotee(b"pas un pdf".to_vec(), &[], &[], &[], "").is_err());
    }

    #[test]
    fn la_date_suit_le_calendrier() {
        assert_eq!(date_pdf(0), "19700101000000Z");
        assert_eq!(date_pdf(951_782_400), "20000229000000Z");
        assert_eq!(date_pdf(1_798_156_799), "20261224235959Z");
    }
}
