//! Formulaires PDF (AcroForm) : liste des champs, et ecriture des reponses avec leur apparence,
//! pour qu'elles se voient dans tous les lecteurs.

use crate::copie::{suivre, texte, Repere};
use lopdf::{dictionary, Dictionary, Document, Object, ObjectId, Stream};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Genre { Texte, Case, Radio, Liste }

/// Un champ tel qu'il est pose dans une page.
#[derive(Clone, PartialEq, Debug)]
pub struct ChampPdf {
    pub nom: String,
    pub genre: Genre,
    pub page: usize,
    /// x, y, largeur, hauteur en fractions de la page vue, depuis le haut a gauche.
    pub cadre: [f32; 4],
    pub valeur: String,
    /// Liste : (valeur enregistree, texte montre). Case et choix : l'etat « coche » de ce carre.
    pub options: Vec<(String, String)>,
    pub lignes: bool,
    pub max: Option<usize>,
    /// Taille du texte ecrit, en points.
    pub corps: f32,
}

pub const PROTEGE: &str = "Ce PDF est protégé : ses réponses ne peuvent pas être enregistrées.";

fn lire_texte(b: &[u8]) -> String {
    match b {
        [0xfe, 0xff, r @ ..] => String::from_utf16_lossy(&r.as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
        [0xef, 0xbb, 0xbf, r @ ..] => String::from_utf8_lossy(r).into_owned(),
        _ => b.iter().map(|&b| SPECIAUX.iter().find(|s| s.1 == b).map_or(b as char, |s| s.0)).collect(),
    }
}
/// Valeur d'un champ, ou heritee des champs qui le contiennent.
fn attr<'a>(doc: &'a Document, mut d: &'a Dictionary, cle: &[u8]) -> Option<&'a Object> {
    for _ in 0..32 {
        if let Ok(v) = d.get(cle) { return suivre(doc, v); }
        d = suivre(doc, d.get(b"Parent").ok()?)?.as_dict().ok()?;
    }
    None
}
fn chaine(doc: &Document, o: &Object) -> Option<String> {
    match suivre(doc, o)? {
        Object::String(s, _) => Some(lire_texte(s)),
        Object::Name(n) => Some(String::from_utf8_lossy(n).into_owned()),
        Object::Array(v) => chaine(doc, v.first()?),
        Object::Stream(s) => Some(lire_texte(&s.get_plain_content().ok()?)),
        _ => None,
    }
}
fn nom_complet(doc: &Document, d: &Dictionary) -> Option<String> {
    let (mut parts, mut d) = (Vec::new(), d);
    for _ in 0..32 {
        if let Some(t) = d.get(b"T").ok().and_then(|o| chaine(doc, o)) { parts.push(t); }
        match d.get(b"Parent").ok().and_then(|p| suivre(doc, p)?.as_dict().ok()) { Some(p) => d = p, None => break }
    }
    parts.reverse();
    (!parts.is_empty()).then(|| parts.join("."))
}
fn drapeaux(doc: &Document, d: &Dictionary) -> i64 { attr(doc, d, b"Ff").and_then(|o| o.as_i64().ok()).unwrap_or(0) }
fn genre(doc: &Document, d: &Dictionary) -> Option<Genre> {
    let f = drapeaux(doc, d);
    match attr(doc, d, b"FT")?.as_name().ok()? {
        b"Tx" => Some(Genre::Texte),
        b"Ch" => Some(Genre::Liste),
        b"Btn" if f & (1 << 16) != 0 => None,
        b"Btn" if f & (1 << 15) != 0 => Some(Genre::Radio),
        b"Btn" => Some(Genre::Case),
        _ => None,
    }
}
fn nombres(doc: &Document, o: &Object) -> Vec<f32> {
    suivre(doc, o).and_then(|o| o.as_array().ok()).map(|v| v.iter().filter_map(|o| suivre(doc, o)?.as_float().ok()).collect()).unwrap_or_default()
}
fn cadre(doc: &Document, d: &Dictionary) -> Option<[f32; 4]> {
    let [a, b, c, e] = nombres(doc, d.get(b"Rect").ok()?)[..] else { return None };
    Some([a.min(c), b.min(e), a.max(c), b.max(e)])
}
/// Etat « coche » d'une case : le nom de son dessin, autre que `Off`.
fn etat_coche(doc: &Document, d: &Dictionary) -> Option<String> {
    let n = suivre(doc, suivre(doc, d.get(b"AP").ok()?)?.as_dict().ok()?.get(b"N").ok()?)?;
    let Object::Dictionary(n) = n else { return None };
    let coche = n.iter().map(|(k, _)| k).find(|k| k.as_slice() != b"Off").map(|k| String::from_utf8_lossy(k).into_owned());
    coche
}
fn options(doc: &Document, d: &Dictionary) -> Vec<(String, String)> {
    let Some(v) = attr(doc, d, b"Opt").and_then(|o| o.as_array().ok()) else { return vec![] };
    v.iter().filter_map(|o| match suivre(doc, o)? {
        Object::Array(p) => Some((chaine(doc, p.first()?)?, chaine(doc, p.get(1).or(p.first())?)?)),
        o => chaine(doc, o).map(|t| (t.clone(), t)),
    }).collect()
}
/// Taille du texte voulue par le formulaire ; 0 veut dire « a ajuster ».
fn corps(doc: &Document, d: &Dictionary, h: f32, lignes: bool) -> f32 {
    let da = attr(doc, d, b"DA").or_else(|| suivre(doc, doc.catalog().ok()?.get(b"AcroForm").ok()?)?.as_dict().ok()?.get(b"DA").ok()).and_then(|o| chaine(doc, o)).unwrap_or_default();
    let mots: Vec<&str> = da.split_whitespace().collect();
    let t = mots.iter().position(|m| *m == "Tf").and_then(|i| mots.get(i.checked_sub(1)?)?.parse::<f32>().ok()).unwrap_or(0.);
    if t > 0. { t.min((h - 1.).max(4.)) } else if lignes { 11. } else { (h * 0.68).clamp(5., 12.) }
}

/// Les carres du formulaire, page par page : (page, numero, dictionnaire).
fn carres(doc: &Document) -> Vec<(usize, ObjectId, ObjectId)> {
    let mut v = Vec::new();
    for (i, p) in doc.page_iter().enumerate() {
        let Some(a) = doc.get_dictionary(p).ok().and_then(|d| suivre(doc, d.get(b"Annots").ok()?)?.as_array().ok()) else { continue };
        for id in a.iter().filter_map(|o| o.as_reference().ok()) {
            if doc.get_dictionary(id).is_ok_and(|d| d.get(b"Subtype").and_then(Object::as_name).is_ok_and(|n| n == b"Widget")) { v.push((i, p, id)); }
        }
    }
    v
}

fn ouvrir(octets: &[u8]) -> Result<Document, String> {
    let doc = Document::load_mem(octets).map_err(|e| format!("Ce formulaire n'a pas pu être lu ({e})."))?;
    if doc.is_encrypted() || doc.was_encrypted() || doc.trailer.has(b"Encrypt") { return Err(PROTEGE.into()); }
    Ok(doc)
}

/// Champs qu'on peut remplir, dans l'ordre des pages. Vide si le document n'en a pas.
pub fn champs(octets: &[u8]) -> Vec<ChampPdf> {
    let Ok(doc) = ouvrir(octets) else { return vec![] };
    let mut reperes: HashMap<ObjectId, Repere> = HashMap::new();
    carres(&doc).into_iter().filter_map(|(page, pid, id)| {
        let d = doc.get_dictionary(id).ok()?;
        // Cache, ou en lecture seule : rien a remplir.
        if d.get(b"F").and_then(Object::as_i64).unwrap_or(0) & 2 != 0 || drapeaux(&doc, d) & 1 != 0 { return None; }
        let genre = genre(&doc, d)?;
        let c = cadre(&doc, d)?;
        let r = reperes.entry(pid).or_insert_with(|| Repere::de(&doc, pid));
        let ((x0, y0), (x1, y1)) = (r.vu(c[0], c[1]), r.vu(c[2], c[3]));
        let coche = matches!(genre, Genre::Case | Genre::Radio);
        let options = if coche { etat_coche(&doc, d).map(|e| vec![(e.clone(), e)])? } else if genre == Genre::Liste { options(&doc, d) } else { vec![] };
        let valeur = if coche { attr(&doc, d, b"V").or(d.get(b"AS").ok()) } else { attr(&doc, d, b"V") }.and_then(|o| chaine(&doc, o)).unwrap_or_default();
        let lignes = genre == Genre::Texte && drapeaux(&doc, d) & (1 << 12) != 0;
        Some(ChampPdf {
            nom: nom_complet(&doc, d)?, genre, page, valeur, options, lignes, corps: corps(&doc, d, c[3] - c[1], lignes),
            cadre: [x0.min(x1), y0.min(y1), (x1 - x0).abs(), (y1 - y0).abs()],
            max: attr(&doc, d, b"MaxLen").and_then(|o| o.as_i64().ok()).filter(|n| *n > 0).map(|n| n as usize),
        })
    }).collect()
}

const SPECIAUX: [(char, u8); 17] = [('€', 0x80), ('…', 0x85), ('Œ', 0x8c), ('‘', 0x91), ('’', 0x92), ('“', 0x93), ('”', 0x94), ('•', 0x95), ('–', 0x96), ('—', 0x97), ('™', 0x99), ('œ', 0x9c), ('Ÿ', 0x9f), ('Š', 0x8a), ('š', 0x9a), ('Ž', 0x8e), ('ž', 0x9e)];
fn octet(c: char) -> u8 {
    SPECIAUX.iter().find(|s| s.0 == c).map(|s| s.1).unwrap_or(match c as u32 { 0x202f | 0x2009 => b' ', 0x20..=0x7e | 0xa0..=0xff => c as u32 as u8, _ => b'?' })
}
/// Largeurs des lettres d'Helvetica, en milliemes du corps, de l'espace au tilde.
const LARGEURS: [u16; 95] = [
    278, 278, 355, 556, 556, 889, 667, 191, 333, 333, 389, 584, 278, 333, 278, 278, 556, 556, 556, 556, 556, 556, 556, 556, 556, 556, 278, 278, 584, 584, 584, 556,
    1015, 667, 667, 722, 722, 667, 611, 778, 722, 278, 500, 667, 556, 833, 722, 778, 667, 778, 722, 667, 611, 722, 667, 944, 667, 667, 611, 278, 278, 278, 469, 556,
    333, 556, 556, 500, 556, 556, 278, 556, 556, 222, 222, 500, 222, 833, 556, 556, 556, 556, 333, 500, 278, 556, 500, 722, 500, 500, 500, 334, 260, 334, 584,
];
fn largeur(c: char, t: f32) -> f32 {
    let l = match c {
        ' '..='~' => LARGEURS[c as usize - 32],
        'À'..='Å' | 'È'..='Ë' => 667, 'Ç' | 'Ù'..='Ü' | 'Ñ' => 722, 'Ò'..='Ö' => 778, 'Ì'..='Ï' | 'ì'..='ï' | '\u{a0}' => 278,
        'Œ' | '…' | '™' | '—' => 1000, 'œ' => 944, 'ç' => 500, '’' | '‘' => 222, '“' | '”' => 333, '•' => 350, _ => 556,
    };
    l as f32 * t / 1000.
}
pub fn mesure(s: &str, t: f32) -> f32 { s.chars().map(|c| largeur(c, t)).sum() }
pub fn litteral(s: &str) -> Vec<u8> {
    let mut v = vec![b'('];
    for c in s.chars() { let b = octet(c); if matches!(b, b'(' | b')' | b'\\') { v.push(b'\\'); } v.push(b); }
    v.push(b')');
    v
}
/// Coupe un texte aux mots pour qu'il tienne dans la largeur ; un mot trop long est coupe.
pub fn couper(s: &str, t: f32, max: f32) -> Vec<String> {
    let mut lignes = Vec::new();
    for par in s.split('\n') {
        let mut l = String::new();
        for mot in par.split(' ') {
            let essai = if l.is_empty() { mot.to_string() } else { format!("{l} {mot}") };
            if mesure(&essai, t) <= max { l = essai; continue; }
            if !l.is_empty() { lignes.push(std::mem::take(&mut l)); }
            for c in mot.chars() { if !l.is_empty() && mesure(&l, t) + largeur(c, t) > max { lignes.push(std::mem::take(&mut l)); } l.push(c); }
        }
        lignes.push(l);
    }
    lignes
}

/// Dessin du champ : fond et bord d'origine, puis la reponse.
fn dessiner(doc: &mut Document, id: ObjectId, reponse: &str, police: &mut Option<ObjectId>) -> Option<()> {
    let d = doc.get_dictionary(id).ok()?;
    let c = cadre(doc, d)?;
    let (l, h) = (c[2] - c[0], c[3] - c[1]);
    let f = drapeaux(doc, d);
    let texte_libre = genre(doc, d)? == Genre::Texte;
    let lignes = texte_libre && f & (1 << 12) != 0;
    let mut t = corps(doc, d, h, lignes);
    let cote = attr(doc, d, b"Q").and_then(|o| o.as_i64().ok()).unwrap_or(0);
    let max = attr(doc, d, b"MaxLen").and_then(|o| o.as_i64().ok()).filter(|n| *n > 0);
    let mk = d.get(b"MK").ok().and_then(|o| suivre(doc, o)?.as_dict().ok());
    let couleur = |cle: &[u8], ops: [&str; 3]| -> Option<String> {
        let v = nombres(doc, mk?.get(cle).ok()?);
        let op = match v.len() { 1 => ops[0], 3 => ops[1], 4 => ops[2], _ => return None };
        Some(v.iter().map(|n| format!("{n:.3} ")).collect::<String>() + op)
    };
    let mut o: Vec<u8> = Vec::new();
    if let Some(k) = couleur(b"BG", ["g", "rg", "k"]) { o.extend(format!("q {k} 0 0 {l:.2} {h:.2} re f Q\n").bytes()); }
    if let Some(k) = couleur(b"BC", ["G", "RG", "K"]) { o.extend(format!("q {k} 1 w 0.5 0.5 {:.2} {:.2} re S Q\n", l - 1., h - 1.).bytes()); }
    o.extend(format!("/Tx BMC q 1 1 {:.2} {:.2} re W n BT\n", (l - 2.).max(0.), (h - 2.).max(0.)).bytes());
    let mut poser = |s: &str, x: f32, y: f32, t: f32| { o.extend(format!("/Helv {t:.2} Tf 0 g 1 0 0 1 {x:.2} {y:.2} Tm ").bytes()); o.extend(litteral(s)); o.extend(b" Tj\n"); };
    let place = |s: &str, t: f32| match cote { 1 => ((l - mesure(s, t)) / 2.).max(2.), 2 => (l - mesure(s, t) - 2.).max(2.), _ => 2. };
    if lignes {
        let v = couper(reponse, t, l - 5.);
        for (k, s) in v.iter().enumerate() { poser(s, place(s, t), h - 2. - t * (0.9 + 1.16 * k as f32), t); }
    } else {
        let s = reponse.replace(['\r', '\n'], " ");
        let y = |t: f32| (h - t) / 2. + t * 0.21;
        match max.filter(|_| texte_libre && f & (1 << 24) != 0) {
            // Une lettre par case.
            Some(n) => { let p = l / n as f32; for (k, c) in s.chars().take(n as usize).enumerate() { poser(&c.to_string(), p * (k as f32 + 0.5) - largeur(c, t) / 2., y(t), t); } }
            None => { while t > 5. && mesure(&s, t) > l - 4. { t -= 0.5; } poser(&s, place(&s, t), y(t), t); }
        }
    }
    o.extend(b"ET Q EMC");
    let helv = *police.get_or_insert_with(|| doc.add_object(dictionary! { "Type" => "Font", "Subtype" => "Type1", "BaseFont" => "Helvetica", "Encoding" => "WinAnsiEncoding" }));
    let ap = doc.add_object(Stream::new(dictionary! {
        "Type" => "XObject", "Subtype" => "Form", "BBox" => vec![0.into(), 0.into(), l.into(), h.into()],
        "Resources" => dictionary! { "Font" => dictionary! { "Helv" => helv } },
    }, o));
    doc.get_dictionary_mut(id).ok()?.set("AP", dictionary! { "N" => ap });
    Some(())
}

/// Champ qui porte la valeur : le premier ayant un nom, en remontant depuis le carre.
fn porteur(doc: &Document, id: ObjectId) -> ObjectId {
    let mut k = id;
    for _ in 0..32 {
        let Ok(d) = doc.get_dictionary(k) else { break };
        if d.has(b"T") { return k; }
        match d.get(b"Parent").and_then(Object::as_reference) { Ok(p) => k = p, Err(_) => break }
    }
    id
}

/// Ecrit les reponses (nom du champ, valeur). `ecran` : version pour l'affichage de Yorg, ou
/// chaque case porte directement le dessin de son etat.
pub fn remplir(octets: &[u8], reponses: &[(String, String)], ecran: bool) -> Result<Vec<u8>, String> {
    let mut doc = ouvrir(octets)?;
    let mut police = None;
    for (_, _, id) in carres(&doc) {
        let Ok(d) = doc.get_dictionary(id) else { continue };
        let Some(g) = genre(&doc, d) else { continue };
        let neuve = nom_complet(&doc, d).and_then(|n| reponses.iter().rev().find(|r| r.0 == n)).map(|r| r.1.clone()).filter(|_| drapeaux(&doc, d) & 1 == 0);
        match g {
            Genre::Texte | Genre::Liste => {
                let (sans, opts) = (!d.has(b"AP"), if g == Genre::Liste { options(&doc, d) } else { vec![] });
                let Some(v) = neuve.clone().or_else(|| attr(&doc, d, b"V").filter(|_| sans).and_then(|o| chaine(&doc, o)).filter(|v| !v.is_empty())) else { continue };
                if neuve.is_some() {
                    let p = porteur(&doc, id);
                    if let Ok(d) = doc.get_dictionary_mut(p) { d.set("V", texte(&v)); d.remove(b"RV"); d.remove(b"I"); }
                }
                let montre = opts.iter().find(|o| o.0 == v).map_or(v.clone(), |o| o.1.clone());
                let _ = dessiner(&mut doc, id, &montre, &mut police);
            }
            Genre::Case | Genre::Radio => {
                let coche = etat_coche(&doc, d);
                if let Some(v) = &neuve {
                    let etat = if coche.as_ref() == Some(v) { v.clone() } else { "Off".into() };
                    let p = porteur(&doc, id);
                    if let Ok(d) = doc.get_dictionary_mut(p) { d.set("V", Object::Name(v.clone().into_bytes())); }
                    if let Ok(d) = doc.get_dictionary_mut(id) { d.set("AS", Object::Name(etat.into_bytes())); }
                }
                if ecran && coche.is_some() {
                    let dessin = doc.get_dictionary(id).ok().and_then(|d| {
                        let e = d.get(b"AS").ok()?.as_name().ok()?;
                        suivre(&doc, suivre(&doc, d.get(b"AP").ok()?)?.as_dict().ok()?.get(b"N").ok()?)?.as_dict().ok()?.get(e).ok().cloned()
                    });
                    if let Ok(d) = doc.get_dictionary_mut(id) { match dessin { Some(o) => d.set("AP", dictionary! { "N" => o }), None => { d.remove(b"AP"); } } }
                }
            }
        }
    }
    if !ecran && !reponses.is_empty() {
        // Les reponses XFA, un double prive de certains formulaires, ne seraient plus a jour.
        let af = doc.catalog().ok().and_then(|d| d.get(b"AcroForm").ok()?.as_reference().ok());
        let d = match af { Some(id) => doc.get_dictionary_mut(id).ok(), None => doc.catalog_mut().ok().and_then(|d| d.get_mut(b"AcroForm").ok()?.as_dict_mut().ok()) };
        if let Some(d) = d { d.remove(b"XFA"); d.remove(b"NeedAppearances"); }
    }
    let mut sortie = Vec::new();
    doc.save_to(&mut sortie).map_err(|e| format!("Le formulaire n'a pas pu être écrit ({e})."))?;
    Ok(sortie)
}
