//! Lecture tolerante du XHTML et du XML des livres : une suite de balises et de textes.

pub type Attributs = Vec<(String, String)>;
#[derive(Debug, Clone, PartialEq)]
pub enum Jeton { Ouvre(String, Attributs, bool), Ferme(String), Texte(String), /** Dessin SVG, tel quel. */ Svg(String) }

pub fn attribut<'a>(a: &'a Attributs, nom: &str) -> Option<&'a str> { a.iter().find(|x| x.0 == nom).map(|x| x.1.as_str()) }

/// Nom sans prefixe et en minuscules (« opf:item » devient « item »).
fn nom_court(n: &str) -> String { n.rsplit(':').next().unwrap_or(n).to_ascii_lowercase() }

pub fn entites(t: &str) -> String {
    if !t.contains('&') { return t.to_string(); }
    let (mut r, mut reste) = (String::with_capacity(t.len()), t);
    while let Some(i) = reste.find('&') {
        r.push_str(&reste[..i]);
        reste = &reste[i..];
        let c = reste[1..].find(';').filter(|&f| f > 0 && f < 12).and_then(|f| {
            let e = &reste[1..=f];
            let c = if let Some(n) = e.strip_prefix('#') {
                let n = match n.strip_prefix(['x', 'X']) { Some(h) => u32::from_str_radix(h, 16).ok(), None => n.parse().ok() };
                n.and_then(char::from_u32)
            } else { NOMMEES.iter().find(|x| x.0 == e).map(|x| x.1) };
            c.map(|c| (c, f + 2))
        });
        match c { Some((c, n)) => { r.push(c); reste = &reste[n..]; } None => { r.push('&'); reste = &reste[1..]; } }
    }
    r + reste
}
const NOMMEES: &[(&str, char)] = &[
    ("amp", '&'), ("lt", '<'), ("gt", '>'), ("quot", '"'), ("apos", '\''), ("nbsp", '\u{a0}'), ("shy", '\u{ad}'), ("ensp", '\u{2002}'), ("emsp", '\u{2003}'), ("thinsp", '\u{2009}'), ("zwnj", '\u{200c}'), ("zwj", '\u{200d}'),
    ("laquo", '«'), ("raquo", '»'), ("lsaquo", '‹'), ("rsaquo", '›'), ("lsquo", '‘'), ("rsquo", '’'), ("sbquo", '‚'), ("ldquo", '“'), ("rdquo", '”'), ("bdquo", '„'), ("ndash", '–'), ("mdash", '—'), ("hellip", '…'), ("bull", '•'), ("middot", '·'),
    ("copy", '©'), ("reg", '®'), ("trade", '™'), ("deg", '°'), ("sect", '§'), ("para", '¶'), ("dagger", '†'), ("Dagger", '‡'), ("times", '×'), ("divide", '÷'), ("plusmn", '±'), ("minus", '−'), ("frac12", '½'), ("frac14", '¼'), ("frac34", '¾'), ("euro", '€'), ("pound", '£'), ("cent", '¢'), ("yen", '¥'),
    ("iexcl", '¡'), ("iquest", '¿'), ("ordf", 'ª'), ("ordm", 'º'), ("sup1", '¹'), ("sup2", '²'), ("sup3", '³'), ("micro", 'µ'), ("prime", '′'), ("Prime", '″'), ("larr", '←'), ("uarr", '↑'), ("rarr", '→'), ("darr", '↓'), ("harr", '↔'), ("infin", '∞'), ("ne", '≠'), ("le", '≤'), ("ge", '≥'),
    ("agrave", 'à'), ("aacute", 'á'), ("acirc", 'â'), ("atilde", 'ã'), ("auml", 'ä'), ("aring", 'å'), ("aelig", 'æ'), ("ccedil", 'ç'), ("egrave", 'è'), ("eacute", 'é'), ("ecirc", 'ê'), ("euml", 'ë'), ("igrave", 'ì'), ("iacute", 'í'), ("icirc", 'î'), ("iuml", 'ï'), ("ntilde", 'ñ'),
    ("ograve", 'ò'), ("oacute", 'ó'), ("ocirc", 'ô'), ("otilde", 'õ'), ("ouml", 'ö'), ("oslash", 'ø'), ("oelig", 'œ'), ("ugrave", 'ù'), ("uacute", 'ú'), ("ucirc", 'û'), ("uuml", 'ü'), ("yacute", 'ý'), ("yuml", 'ÿ'), ("szlig", 'ß'), ("scaron", 'š'),
    ("Agrave", 'À'), ("Aacute", 'Á'), ("Acirc", 'Â'), ("Auml", 'Ä'), ("Aring", 'Å'), ("AElig", 'Æ'), ("Ccedil", 'Ç'), ("Egrave", 'È'), ("Eacute", 'É'), ("Ecirc", 'Ê'), ("Euml", 'Ë'), ("Icirc", 'Î'), ("Iuml", 'Ï'), ("Ntilde", 'Ñ'), ("Oacute", 'Ó'), ("Ocirc", 'Ô'), ("Ouml", 'Ö'), ("Oslash", 'Ø'), ("OElig", 'Œ'), ("Ugrave", 'Ù'), ("Uacute", 'Ú'), ("Ucirc", 'Û'), ("Uuml", 'Ü'), ("Scaron", 'Š'),
    ("alpha", 'α'), ("beta", 'β'), ("gamma", 'γ'), ("delta", 'δ'), ("epsilon", 'ε'), ("theta", 'θ'), ("lambda", 'λ'), ("mu", 'μ'), ("pi", 'π'), ("sigma", 'σ'), ("phi", 'φ'), ("omega", 'ω'), ("Delta", 'Δ'), ("Sigma", 'Σ'), ("Omega", 'Ω'),
];

fn attributs(t: &str) -> Attributs {
    let (mut v, o, mut i) = (Vec::new(), t.as_bytes(), 0);
    while i < o.len() {
        while i < o.len() && (o[i].is_ascii_whitespace() || o[i] == b'/') { i += 1; }
        let d = i;
        while i < o.len() && !o[i].is_ascii_whitespace() && o[i] != b'=' { i += 1; }
        if d == i { i += 1; continue; }
        let nom = &t[d..i];
        while i < o.len() && o[i].is_ascii_whitespace() { i += 1; }
        let mut valeur = "";
        if o.get(i) == Some(&b'=') {
            i += 1;
            while i < o.len() && o[i].is_ascii_whitespace() { i += 1; }
            let q = o.get(i).copied().filter(|c| matches!(c, b'"' | b'\''));
            if q.is_some() { i += 1; }
            let d = i;
            while i < o.len() && match q { Some(q) => o[i] != q, None => !o[i].is_ascii_whitespace() } { i += 1; }
            valeur = &t[d..i];
            if q.is_some() { i += 1; }
        }
        // « epub:type » garde son prefixe : « type » a un autre sens.
        v.push((if nom.starts_with("epub:") { nom.to_string() } else { nom_court(nom) }, entites(valeur)));
    }
    v
}

pub fn jetons(t: &str) -> Vec<Jeton> {
    let (mut v, mut i) = (Vec::new(), 0);
    while i < t.len() {
        let r = &t[i..];
        if !r.starts_with('<') || r[1..].starts_with(|c: char| c.is_whitespace() || c.is_ascii_digit()) {
            let f = r.char_indices().skip(1).find(|c| c.1 == '<').map_or(r.len(), |c| c.0);
            v.push(Jeton::Texte(entites(&r[..f])));
            i += f;
            continue;
        }
        let saute = |fin: &str| r.find(fin).map_or(r.len(), |f| f + fin.len());
        if r.starts_with("<!--") { i += saute("-->"); continue; }
        if r.starts_with("<![CDATA[") { let f = saute("]]>"); v.push(Jeton::Texte(r[9..f.saturating_sub(3).max(9)].to_string())); i += f; continue; }
        if r.starts_with("<?") { i += saute("?>"); continue; }
        if r.starts_with("<!") {
            // Le DOCTYPE peut contenir des declarations entre crochets.
            i += match (r.find('['), r.find('>')) { (Some(a), Some(b)) if a < b => r.find("]>").map_or(r.len(), |f| f + 2), (_, Some(b)) => b + 1, _ => r.len() };
            continue;
        }
        // Fin de la balise, hors des guillemets.
        let (mut q, mut f) = (None, r.len());
        for (k, c) in r.bytes().enumerate() {
            match q { Some(x) => if c == x { q = None; }, None => match c { b'"' | b'\'' => q = Some(c), b'>' => { f = k; break; } _ => {} } }
        }
        let corps = &r[1..f.min(r.len())];
        i += (f + 1).min(r.len());
        if let Some(n) = corps.strip_prefix('/') { v.push(Jeton::Ferme(nom_court(n.trim()))); continue; }
        let vide = corps.ends_with('/');
        let n = corps.find(|c: char| c.is_whitespace() || c == '/').unwrap_or(corps.len());
        let nom = nom_court(&corps[..n]);
        if nom.is_empty() { continue; }
        if !vide && matches!(nom.as_str(), "svg" | "style" | "script") {
            // Contenu pris tel quel, jusqu'a la balise de fin.
            let r = &t[i..];
            let qualifie = &corps[..n];
            let fin = format!("</{qualifie}");
            let k = r.find(&fin).unwrap_or(r.len());
            if nom == "svg" { let g = r[k..].find('>').map_or(r.len(), |g| k + g + 1); v.push(Jeton::Svg(format!("<{corps}>{}", &r[..g]))); i += g; continue; }
            if nom == "style" { v.push(Jeton::Ouvre(nom, attributs(&corps[n..]), false)); v.push(Jeton::Texte(r[..k].to_string())); v.push(Jeton::Ferme("style".into())); }
            i += r[k..].find('>').map_or(r.len(), |g| k + g + 1);
            continue;
        }
        v.push(Jeton::Ouvre(nom, attributs(&corps[n..]), vide));
    }
    v
}

#[cfg(test)]
mod essais {
    use super::*;
    #[test]
    fn balises_et_textes() {
        let v = jetons("<?xml version='1.0'?><!DOCTYPE html [<!ENTITY a \"b\">]><p class=\"a &amp; b\" epub:type='x'>L&#233;o &mdash; 1 < 2<br/>&inconnu;</p><!-- <b> --><svg:svg w='1'><image/></svg:svg>");
        assert_eq!(v[0], Jeton::Ouvre("p".into(), vec![("class".into(), "a & b".into()), ("epub:type".into(), "x".into())], false));
        assert_eq!(v[1], Jeton::Texte("Léo — 1 ".into()));
        assert_eq!(v[2], Jeton::Texte("< 2".into()));
        assert!(matches!(&v[3], Jeton::Ouvre(n, _, true) if n == "br"));
        assert_eq!((v[4].clone(), v[5].clone()), (Jeton::Texte("&inconnu;".into()), Jeton::Ferme("p".into())));
        assert!(matches!(&v[6], Jeton::Svg(s) if s.ends_with("</svg:svg>")));
        for t in ["<", "<a", "</", "<a b='", "&#x110000;", "<svg>", "é<"] { jetons(t); }
    }
}
