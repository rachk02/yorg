//! Styles des livres : la petite partie du CSS qui compte pour lire (texte, marges, alignement).

use super::html::{attribut, Attributs};
use std::collections::HashMap;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Aligne { Gauche, Centre, Droite, Justifie }

/// Style herite par le texte.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Style {
    pub corps: f32, pub gras: bool, pub ital: bool, /** 0 : a empattements ; 1 : sans ; 2 : chasse fixe. */ pub famille: u8,
    pub align: Aligne, pub retrait: f32, pub interligne: f32, pub pre: bool, pub majuscules: bool,
    /// 1 : exposant ; -1 : indice.
    pub hauteur: i8,
    pub souligne: bool, pub barre: bool, pub couleur: u32, pub puces: bool, pub lien: Option<usize>,
}
/// Ce qui ne s'herite pas.
#[derive(Clone, Copy, Default, Debug)]
pub struct Boite { pub haut: f32, pub bas: f32, pub gauche: f32, pub droite: f32, pub bloc: bool, pub cache: bool, pub avant: bool, pub apres: bool, pub large: Option<Mesure>, pub haute: Option<Mesure> }
#[derive(Clone, Copy, Debug)]
pub enum Mesure { Points(f32), Part(f32) }

struct Compose { nom: Option<String>, classes: Vec<String>, id: Option<String> }
struct Regle { chaine: Vec<Compose>, poids: u32, decl: Vec<(String, String)> }
pub struct Element { pub nom: String, pub classes: Vec<String>, pub id: Option<String> }
impl Element {
    pub fn nouveau(nom: &str, a: &Attributs) -> Self {
        Self { nom: nom.into(), classes: attribut(a, "class").unwrap_or("").split_whitespace().map(str::to_string).collect(), id: attribut(a, "id").map(str::to_string) }
    }
}
impl Compose {
    fn lire(t: &str) -> Option<Self> {
        if t.is_empty() || t.contains([':', '[', '(']) { return None; }
        let mut c = Self { nom: None, classes: vec![], id: None };
        let mut i = 0;
        while i < t.len() {
            let f = t[i..].char_indices().skip(1).find(|c| matches!(c.1, '.' | '#')).map_or(t.len(), |c| i + c.0);
            match t.as_bytes()[i] { b'.' => c.classes.push(t[i + 1..f].into()), b'#' => c.id = Some(t[i + 1..f].into()), b'*' => {} _ => c.nom = Some(t[i..f].to_ascii_lowercase()) }
            i = f;
        }
        Some(c)
    }
    fn va(&self, e: &Element) -> bool { self.nom.as_ref().is_none_or(|n| *n == e.nom) && self.id.as_ref().is_none_or(|i| e.id.as_ref() == Some(i)) && self.classes.iter().all(|c| e.classes.contains(c)) }
}

#[derive(Default)]
pub struct Feuille { regles: Vec<Regle>, par_cle: HashMap<String, Vec<usize>> }

pub fn declarations(t: &str) -> Vec<(String, String)> {
    t.split(';').filter_map(|d| d.split_once(':')).map(|(a, b)| (a.trim().to_ascii_lowercase(), b.replace("!important", "").trim().to_ascii_lowercase())).filter(|d| !d.1.is_empty()).collect()
}

/// Style de depart, comme celui des liseuses.
const DE_BASE: &str = "
p,div,section,article,aside,header,footer,main,nav,figure,figcaption,address,body,html,blockquote,ul,ol,li,dl,dt,dd,h1,h2,h3,h4,h5,h6,hgroup,pre,table,tr,hr,details,summary,center,caption,form,fieldset{display:block}
head,script,style,template,audio,video,object,iframe,rp,rt{display:none}
p,dl,ul,ol{margin:.7em 0} blockquote,figure{margin:1em 1.6em} li,dt{margin:.2em 0} dd{margin:.2em 0 .2em 1.6em}
h1{font-size:1.7em;margin:1em 0 .8em;font-weight:bold} h2{font-size:1.4em;margin:1.1em 0 .7em;font-weight:bold} h3{font-size:1.2em;margin:1.1em 0 .6em;font-weight:bold} h4,h5,h6{font-size:1em;margin:1.1em 0 .5em;font-weight:bold}
b,strong,th,dt{font-weight:bold} i,em,cite,dfn,var,address{font-style:italic} code,kbd,samp,tt,pre{font-family:monospace;font-size:.86em} pre{white-space:pre;margin:.8em 0}
sup{vertical-align:super} sub{vertical-align:sub} small{font-size:.83em} big{font-size:1.2em} u,ins{text-decoration:underline} s,del,strike{text-decoration:line-through} center,caption,figcaption{text-align:center} figcaption,caption{font-size:.88em}
";

impl Feuille {
    pub fn de_base() -> Self { let mut f = Self::default(); f.ajouter(DE_BASE, 0); f }
    /// `rang` : les styles du livre passent apres ceux de depart.
    pub fn ajouter(&mut self, t: &str, rang: u32) {
        let mut s = String::new();
        let mut r = t;
        while let Some(i) = r.find("/*") { s.push_str(&r[..i]); r = r[i..].find("*/").map_or("", |f| &r[i + f + 2..]); }
        s.push_str(r);
        let mut r = s.as_str();
        while let Some(i) = r.find('{') {
            let tete = r[..i].rsplit(';').next().unwrap_or("").trim();
            // Bloc, avec ses blocs interieurs (@media).
            let (mut n, mut f) = (0, r.len());
            for (k, c) in r[i..].char_indices() { match c { '{' => n += 1, '}' => { n -= 1; if n == 0 { f = i + k; break; } } _ => {} } }
            let corps = &r[i + 1..f.max(i + 1)];
            r = r.get(f + 1..).unwrap_or("");
            if tete.starts_with('@') { continue; }
            let decl = declarations(corps);
            if decl.is_empty() { continue; }
            for sel in tete.split(',') {
                if sel.contains(['+', '~']) { continue; }
                let Some(chaine) = sel.replace('>', " ").split_whitespace().map(Compose::lire).collect::<Option<Vec<_>>>() else { continue };
                let Some(d) = chaine.last() else { continue };
                let cle = if let Some(i) = &d.id { format!("#{i}") } else if let Some(c) = d.classes.first() { format!(".{c}") } else { d.nom.clone().unwrap_or("*".into()) };
                let poids = rang * 1_000_000 + chaine.iter().map(|c| c.id.is_some() as u32 * 10_000 + c.classes.len() as u32 * 100 + c.nom.is_some() as u32).sum::<u32>();
                self.par_cle.entry(cle).or_default().push(self.regles.len());
                self.regles.push(Regle { chaine, poids, decl: decl.clone() });
            }
        }
    }
    /// Style et boite d'un element. `parents` : ses ancetres, puis lui.
    pub fn appliquer(&self, parents: &[Element], herite: &Style, propre: Option<&str>, zone: f32) -> (Style, Boite) {
        let (mut s, mut b) = (*herite, Boite::default());
        let Some(e) = parents.last() else { return (s, b) };
        let cles = e.id.iter().map(|i| format!("#{i}")).chain(e.classes.iter().map(|c| format!(".{c}"))).chain([e.nom.clone(), "*".into()]);
        let mut v: Vec<usize> = cles.filter_map(|c| self.par_cle.get(&c)).flatten().copied().filter(|&i| {
            let c = &self.regles[i].chaine;
            if !c[c.len() - 1].va(e) { return false; }
            let mut a = parents[..parents.len() - 1].iter().rev();
            c[..c.len() - 1].iter().rev().all(|c| a.any(|p| c.va(p)))
        }).collect();
        v.sort_by_key(|&i| (self.regles[i].poids, i));
        let locales = declarations(propre.unwrap_or(""));
        let toutes: Vec<&(String, String)> = v.iter().flat_map(|&i| &self.regles[i].decl).chain(&locales).collect();
        // Le corps d'abord : les autres mesures en dependent. Celui de la page entiere est le notre.
        if !matches!(e.nom.as_str(), "html" | "body") {
            for (n, x) in toutes.iter().map(|d| (&d.0, &d.1)) { if n == "font-size" { if let Some(c) = corps(x, herite.corps) { s.corps = c.clamp(6., 44.); } } }
        }
        for (n, x) in toutes.iter().map(|d| (d.0.as_str(), d.1.as_str())) { une(n, x, &mut s, &mut b, herite, zone); }
        (s, b)
    }
}

/// Corps de reference d'une page : 12 points (16 px) dans un livre valent notre corps normal.
pub const CORPS: f32 = 11.;
fn longueur(t: &str, em: f32, zone: f32) -> Option<f32> {
    let i = t.find(|c: char| !(c.is_ascii_digit() || matches!(c, '.' | '-' | '+'))).unwrap_or(t.len());
    let v: f32 = t[..i].parse().ok()?;
    let k = CORPS / 12.;
    Some(match &t[i..] { "em" | "ex" | "ch" => v * em, "rem" => v * CORPS, "%" => v * zone / 100., "px" => v * 0.75 * k, "pt" => v * k, "pc" => v * 12. * k, "in" => v * 72., "cm" => v * 28.35, "mm" => v * 2.835, "vh" | "vw" => v * zone / 100., "" if v == 0. => 0., _ => return None })
}
fn corps(t: &str, parent: f32) -> Option<f32> {
    Some(match t { "xx-small" => CORPS * 0.6, "x-small" => CORPS * 0.72, "small" => CORPS * 0.85, "medium" => CORPS, "large" => CORPS * 1.2, "x-large" => CORPS * 1.5, "xx-large" => CORPS * 2., "smaller" => parent * 0.83, "larger" => parent * 1.2, _ => longueur(t, parent, parent)? })
}
fn couleur(t: &str) -> Option<u32> {
    let h = |t: &str| u32::from_str_radix(t, 16).ok();
    let c = if let Some(x) = t.strip_prefix('#') {
        match x.len() { 3 => x.chars().try_fold(0, |a, c| Some((a << 8) | (c.to_digit(16)? * 17)))?, 6 => h(x)?, _ => return None }
    } else if let Some(x) = t.strip_prefix("rgb(").and_then(|x| x.strip_suffix(')')) {
        x.split(',').try_fold(0, |a, c| Some(a << 8 | c.trim().parse::<u32>().ok()?.min(255)))?
    } else { match t { "black" => 0, "red" => 0xcc0000, "blue" => 0x1a3fb0, "green" => 0x007000, "gray" | "grey" => 0x707070, "maroon" => 0x800000, "navy" => 0x000080, "purple" => 0x800080, "darkred" => 0x8b0000, "brown" => 0x8b4513, _ => return None } };
    // Un texte clair etait pose sur un fond que l'on ne dessine pas.
    let clair = ((c >> 16) * 30 + (c >> 8 & 255) * 59 + (c & 255) * 11) / 100;
    Some(if clair > 165 { 0 } else { c })
}
fn une(n: &str, x: &str, s: &mut Style, b: &mut Boite, herite: &Style, zone: f32) {
    let em = s.corps;
    let marge = |t: &str| if t == "auto" { Some(0.) } else { longueur(t, em, zone).map(|v| v.clamp(-0., 90.)) };
    let mesure = |t: &str| t.strip_suffix('%').and_then(|v| v.parse::<f32>().ok()).map(|v| Mesure::Part((v / 100.).clamp(0.02, 1.))).or(longueur(t, em, zone).filter(|v| *v > 0.).map(Mesure::Points));
    match n {
        "font-weight" => s.gras = match x { "bold" | "bolder" => true, "normal" | "lighter" => false, _ => x.parse::<u32>().map_or(s.gras, |v| v >= 600) },
        "font-style" => s.ital = match x { "italic" | "oblique" => true, "normal" => false, _ => s.ital },
        "font-family" => s.famille = if x.contains("mono") || x.contains("courier") || x.contains("consol") { 2 } else if x.contains("sans-serif") || x.contains("arial") || x.contains("helvetica") || x.contains("verdana") { 1 } else if x == "inherit" { herite.famille } else { 0 },
        "font" => (s.gras, s.ital) = (s.gras || x.contains("bold"), s.ital || x.contains("italic")),
        "text-align" => s.align = match x { "center" | "-webkit-center" => Aligne::Centre, "right" | "end" => Aligne::Droite, "justify" => Aligne::Justifie, "left" | "start" => Aligne::Gauche, _ => s.align },
        "text-indent" => if let Some(v) = longueur(x, em, zone) { s.retrait = v.clamp(-40., 60.); },
        "line-height" => s.interligne = match x { "normal" => 1.42, _ => x.parse::<f32>().ok().or(longueur(x, em, em).map(|v| v / em.max(1.))).map_or(s.interligne, |v| v.clamp(1.15, 2.)) },
        "white-space" => s.pre = matches!(x, "pre" | "pre-wrap" | "pre-line"),
        "text-transform" => s.majuscules = x == "uppercase",
        "vertical-align" => s.hauteur = match x { "super" | "text-top" => 1, "sub" => -1, _ => 0 },
        "text-decoration" | "text-decoration-line" => { let garde = !x.contains("none"); (s.souligne, s.barre) = (garde && s.souligne || x.contains("underline"), garde && s.barre || x.contains("line-through")); }
        "color" => if let Some(c) = couleur(x) { s.couleur = c; },
        "list-style" | "list-style-type" => s.puces = !x.contains("none"),
        "display" => match x { "none" => b.cache = true, "block" | "list-item" | "flex" | "grid" | "table" => { b.bloc = true; b.cache = false; } "inline" | "inline-block" => { b.bloc = false; b.cache = false; } _ => {} },
        "margin" | "padding" => {
            let v: Vec<f32> = x.split_whitespace().filter_map(marge).collect();
            let (h, d, a, g) = match v[..] { [a] => (a, a, a, a), [a, c] => (a, c, a, c), [a, c, e] => (a, c, e, c), [a, c, e, f] => (a, c, e, f), _ => return };
            // Un remplissage s'ajoute aux marges ; une marge les remplace.
            if n == "margin" { (b.haut, b.droite, b.bas, b.gauche) = (h, d, a, g); } else { (b.haut, b.droite, b.bas, b.gauche) = (b.haut + h, b.droite + d, b.bas + a, b.gauche + g); }
        }
        "margin-top" => if let Some(v) = marge(x) { b.haut = v; }, "margin-bottom" => if let Some(v) = marge(x) { b.bas = v; },
        "margin-left" => if let Some(v) = marge(x) { b.gauche = v; }, "margin-right" => if let Some(v) = marge(x) { b.droite = v; },
        "padding-left" => if let Some(v) = marge(x) { b.gauche += v; }, "padding-right" => if let Some(v) = marge(x) { b.droite += v; },
        "page-break-before" | "break-before" => b.avant = matches!(x, "always" | "page" | "left" | "right" | "recto"),
        "page-break-after" | "break-after" => b.apres = matches!(x, "always" | "page" | "left" | "right"),
        "width" => b.large = mesure(x), "height" => b.haute = mesure(x).filter(|m| matches!(m, Mesure::Points(_))),
        "max-width" if b.large.is_none() && x.ends_with('%') && x != "100%" => b.large = mesure(x),
        _ => {}
    }
}

#[cfg(test)]
mod essais {
    use super::*;
    #[test]
    fn les_regles_se_completent() {
        let mut f = Feuille::de_base();
        f.ajouter("/* x */ @media print{p{color:red}} p.a, div .b { text-align: justify; margin: 1em 2em } #t{font-size:200%} .a:first-child{color:red} .c{font-weight:bold", 1);
        let s = Style { corps: 10., gras: false, ital: false, famille: 0, align: Aligne::Gauche, retrait: 0., interligne: 1.4, pre: false, majuscules: false, hauteur: 0, souligne: false, barre: false, couleur: 0, puces: true, lien: None };
        let e = |n: &str, c: &str, i: &str| Element::nouveau(n, &vec![("class".into(), c.into()), ("id".into(), i.into())]);
        let (x, b) = f.appliquer(&[e("div", "", ""), e("p", "z a", "t")], &s, Some("text-indent:1em"), 300.);
        assert_eq!((x.align, x.corps, x.retrait, x.couleur, b.haut, b.gauche, b.bloc), (Aligne::Justifie, 20., 20., 0, 20., 40., true));
        assert_eq!(f.appliquer(&[e("p", "", ""), e("span", "b", "")], &s, None, 300.).0.align, Aligne::Gauche);
        assert_eq!(f.appliquer(&[e("div", "", ""), e("p", "", ""), e("span", "b", "")], &s, None, 300.).0.align, Aligne::Justifie);
        assert!(f.appliquer(&[e("script", "", "")], &s, None, 300.).1.cache);
        for t in ["{", "}", "a{", "a{b", "@x{", "/*", "a{b:c}}"] { Feuille::default().ajouter(t, 1); }
    }
}
