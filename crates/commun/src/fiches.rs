//! Fiche d'un livre : titre, auteur, editeur, annee, ISBN... Le lecteur la tire du PDF et la
//! garde dans `fiches\<cle>.txt` ; l'accueil la relit. Rien n'est cherche en ligne ni invente :
//! ce qui est deduit du texte des premieres pages le dit.

use crate::bibliotheque::cle_fichier;
use std::path::{Path, PathBuf};

#[derive(Clone, Default, Debug, PartialEq)]
pub struct Fiche(pub Vec<(String, String)>);

pub fn chemin_fiche(donnees: &Path, f: &Path) -> PathBuf {
    donnees.join("fiches").join(format!("{}.txt", cle_fichier(f)))
}

impl Fiche {
    pub fn get(&self, nom: &str) -> Option<&str> {
        self.0.iter().find(|(n, _)| n == nom).map(|(_, v)| v.as_str())
    }

    /// Ajoute une information ; la premiere source connue l'emporte.
    pub fn mettre(&mut self, nom: &str, valeur: Option<String>) {
        let Some(v) = valeur else { return };
        let v = v.split_whitespace().collect::<Vec<_>>().join(" ");
        if !v.is_empty() && self.get(nom).is_none() { self.0.push((nom.into(), v)); }
    }

    pub fn decoder(t: &str) -> Self {
        Self(t.lines().filter_map(|l| l.split_once('\t')).map(|(a, b)| (a.into(), b.into())).collect())
    }
    pub fn coder(&self) -> String {
        self.0.iter().map(|(a, b)| format!("{a}\t{b}\n")).collect()
    }

    /// Complete avec les metadonnees XMP (celles que les editeurs remplissent le mieux).
    pub fn completer_xmp(&mut self, x: &str) {
        let un = |nom: &str| { let v = xmp_champ(x, nom); (!v.is_empty()).then(|| v.join(", ")) };
        self.mettre("Titre", un("dc:title").filter(|t| titre_utile(t)));
        self.mettre("Auteur", un("dc:creator"));
        self.mettre("Éditeur", un("dc:publisher").or_else(|| un("prism:publisher")));
        self.mettre("Langue", un("dc:language").map(|l| langue(&l)));
        self.mettre("ISBN", un("prism:isbn").or_else(|| un("pdfx:ISBN")).or_else(|| xmp_champ(x, "dc:identifier").iter().find_map(|i| isbn(&format!("ISBN {i}")).pop())));
        self.mettre("DOI", un("prism:doi").or_else(|| un("pdfx:doi")));
        self.mettre("Description", un("dc:description"));
        self.mettre("Mots-clés", un("pdf:Keywords").or_else(|| un("dc:subject")));
        self.mettre("Droits", un("dc:rights"));
    }

    /// Complete avec le texte des premieres pages (page de copyright).
    pub fn completer_texte(&mut self, t: &str) {
        let v = isbn(t);
        self.mettre("ISBN", (!v.is_empty()).then(|| v.into_iter().take(3).collect::<Vec<_>>().join(", ")));
        self.mettre("Année", annee_copyright(t).map(|a| format!("{a} (page de copyright)")));
        self.mettre("Éditeur", editeur(t).map(|e| format!("{e} (d'après le texte)")));
    }
}

/// Un titre rempli par un outil (« Microsoft Word - doc1 », « untitled ») n'en est pas un.
pub fn titre_utile(t: &str) -> bool {
    let b = t.trim().to_lowercase();
    b.chars().filter(|c| c.is_alphabetic()).count() >= 3
        && !["microsoft word", "untitled", "sans titre", "document", "slide "].iter().any(|p| b.starts_with(p))
        && ![".pdf", ".doc", ".docx", ".indd", ".qxd", ".fm", ".tex", ".dvi", ".book", ".ps", ".epub", ".cbz"].iter().any(|s| b.ends_with(s))
}

/// Nom de fichier rendu lisible : « Mon_livre_de_test » devient « Mon livre de test ». Un tiret
/// n'est retire qu'entre des mots, jamais dans une reference comme F-2026-000001.
pub fn nom_lisible(p: &Path) -> String {
    let n = p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    let mots = |s: &str| s.split_whitespace().collect::<Vec<_>>().join(" ");
    if n.contains('_') { return mots(&n.replace('_', " ")); }
    let parts: Vec<&str> = n.split('-').collect();
    if parts.len() > 2 && !n.contains(' ') && parts.iter().all(|p| !p.is_empty() && p.chars().all(char::is_alphabetic)) { return parts.join(" "); }
    n
}

/// Le fichier est dans le nuage (Dropbox, OneDrive...) mais pas sur le disque.
#[cfg(windows)]
pub fn en_ligne(f: &Path) -> bool {
    use std::os::windows::fs::MetadataExt;
    // FILE_ATTRIBUTE_RECALL_ON_DATA_ACCESS ou FILE_ATTRIBUTE_OFFLINE
    std::fs::metadata(f).is_ok_and(|m| m.file_attributes() & 0x40_1000 != 0)
}
#[cfg(not(windows))]
pub fn en_ligne(_: &Path) -> bool { false }

fn langue(l: &str) -> String {
    let c = l.to_lowercase();
    [("fr", "Français"), ("en", "Anglais"), ("es", "Espagnol"), ("de", "Allemand"), ("pt", "Portugais"), ("it", "Italien"), ("ar", "Arabe")]
        .iter().find(|(k, _)| c == *k || c.starts_with(&format!("{k}-"))).map(|(_, n)| n.to_string()).unwrap_or_else(|| l.to_string())
}
/// Langue declaree dans le catalogue du PDF (« en-US »).
pub fn nom_langue(l: &str) -> String { langue(l.trim()) }

/// Valeurs d'un champ XMP : balise simple, liste `rdf:li` ou attribut.
fn xmp_champ(x: &str, nom: &str) -> Vec<String> {
    let propre = |s: &str| {
        let s = s.replace("&lt;", "<").replace("&gt;", ">").replace("&quot;", "\"").replace("&apos;", "'").replace("&#39;", "'").replace("&amp;", "&");
        s.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    let ouvre = format!("<{nom}");
    if let Some(i) = x.find(&ouvre) {
        let r = &x[i + ouvre.len()..];
        if let (Some(a), Some(f)) = (r.find('>'), r.find(&format!("</{nom}>"))) {
            if a < f {
                let corps = &r[a + 1..f];
                if !corps.contains("<rdf:li") { return Some(propre(corps)).filter(|v| !v.is_empty() && !v.contains('<')).into_iter().collect(); }
                return corps.split("<rdf:li").skip(1).filter_map(|p| Some(propre(&p[p.find('>')? + 1..p.find("</rdf:li>")?]))).filter(|v| !v.is_empty()).collect();
            }
        }
    }
    let attribut = format!("{nom}=\"");
    x.find(&attribut).and_then(|i| { let r = &x[i + attribut.len()..]; r.find('"').map(|f| propre(&r[..f])) }).filter(|v| !v.is_empty()).into_iter().collect()
}

fn isbn_valide(d: &str) -> bool {
    let v: Vec<u32> = d.chars().filter_map(|c| if c == 'X' { Some(10) } else { c.to_digit(10) }).collect();
    match v.len() {
        13 => (d.starts_with("978") || d.starts_with("979")) && v.iter().enumerate().map(|(i, n)| if i % 2 == 0 { *n } else { n * 3 }).sum::<u32>().is_multiple_of(10),
        10 => v[..9].iter().all(|n| *n < 10) && v.iter().enumerate().map(|(i, n)| (10 - i as u32) * n).sum::<u32>().is_multiple_of(11),
        _ => false,
    }
}

/// ISBN ecrits apres le mot « ISBN », dont le chiffre de controle est juste. Seul le premier
/// nombre assez long compte : plus loin, un numero de telephone pourrait passer pour un ISBN.
pub fn isbn(t: &str) -> Vec<String> {
    let separe = |c: char| c.is_whitespace() || "-\u{2010}\u{2011}\u{2012}\u{2013}\u{ad}".contains(c);
    let mut v: Vec<String> = Vec::new();
    for (i, _) in t.match_indices("ISBN") {
        let suite: Vec<char> = t[i + 4..].chars().take(70).collect();
        for bloc in suite.split(|c| !(c.is_ascii_digit() || *c == 'X' || separe(*c))) {
            // Rang de chaque chiffre dans le bloc, pour rendre les tirets d'origine.
            let rangs: Vec<usize> = (0..bloc.len()).filter(|k| !separe(bloc[*k])).collect();
            if rangs.len() < 10 { continue; }
            let chiffres = |a: usize, n: usize| rangs[a..a + n].iter().map(|k| bloc[*k]).collect::<String>();
            let n = rangs.len();
            // « ISBN 13 978... » et « ISBN 10 0-306... » : le 13 ou le 10 ne fait pas partie du numero.
            let trouve = (0..=n.saturating_sub(13).min(2)).filter(|a| a + 13 <= n).find(|a| isbn_valide(&chiffres(*a, 13))).map(|a| (a, 13))
                .or_else(|| [0, 2].into_iter().find(|a| a + 10 == n && isbn_valide(&chiffres(*a, 10))).map(|a| (a, 10)));
            if let Some((a, long)) = trouve {
                let d = chiffres(a, long);
                let brut: String = bloc[rangs[a]..=rangs[a + long - 1]].iter().map(|c| if separe(*c) { '-' } else { *c }).collect();
                if !v.iter().any(|x| x.replace('-', "") == d) { v.push(brut); }
            }
            break;
        }
    }
    v
}

/// Annee qui suit « Copyright » ou le signe (c) : la plus recente de la premiere mention.
fn annee_copyright(t: &str) -> Option<u32> {
    let bas = t.to_lowercase();
    for (i, m) in bas.match_indices("copyright").chain(bas.match_indices('©')) {
        let suite: String = bas[i + m.len()..].chars().take(60).collect();
        let a = suite.split(|c: char| !c.is_ascii_digit()).filter(|n| n.len() == 4).filter_map(|n| n.parse::<u32>().ok()).filter(|n| (1900..2100).contains(n)).max();
        if a.is_some() { return a; }
    }
    None
}

fn editeur(t: &str) -> Option<String> {
    let i = t.find("Published by ")? + "Published by ".len();
    let e: String = t[i..].chars().take(70).take_while(|c| !",;\n(".contains(*c)).collect();
    let e = e.trim().trim_end_matches('.').to_string();
    (e.chars().count() >= 3 && e.chars().next().is_some_and(char::is_uppercase)).then_some(e)
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn isbn_justes_seulement() {
        assert_eq!(isbn("ISBN: 978-1-491-95766-0 [LSI]"), ["978-1-491-95766-0"]);
        assert_eq!(isbn("ISBN-13 (pbk): 978-1-4842-4245-2 ISBN-13 (electronic): 978-1-4842-4246-9"), ["978-1-4842-4245-2", "978-1-4842-4246-9"]);
        assert_eq!(isbn("ISBN 0-306-40615-2"), ["0-306-40615-2"]);
        assert_eq!(isbn("ISBN 13 978 1 491 95766 0"), ["978-1-491-95766-0"]);
        assert!(isbn("ISBN 978-1-491-95766-1, tel. 0123456789").is_empty());
    }

    #[test]
    fn xmp_listes_simples_et_attributs() {
        let x = r#"<dc:title><rdf:Alt><rdf:li xml:lang="x-default">Python &amp; donn&#39;ees</rdf:li></rdf:Alt></dc:title>
            <dc:creator><rdf:Seq><rdf:li>Anne Exemple</rdf:li><rdf:li>Luc Essai</rdf:li></rdf:Seq></dc:creator>
            <rdf:Description prism:doi="10.1000/182"/><dc:language>en-US</dc:language>"#;
        let mut f = Fiche::default();
        f.completer_xmp(x);
        assert_eq!(f.get("Titre"), Some("Python & donn'ees"));
        assert_eq!(f.get("Auteur"), Some("Anne Exemple, Luc Essai"));
        assert_eq!((f.get("DOI"), f.get("Langue")), (Some("10.1000/182"), Some("Anglais")));
        assert_eq!(Fiche::decoder(&f.coder()), f);
    }

    #[test]
    fn page_de_copyright() {
        let mut f = Fiche::default();
        f.completer_texte("Copyright © 2017, 2019 Anne Exemple. All rights reserved.\nPublished by Editions Modele, 12 rue de la Paix");
        assert_eq!(f.get("Année"), Some("2019 (page de copyright)"));
        assert_eq!(f.get("Éditeur"), Some("Editions Modele (d'après le texte)"));
        assert_eq!(annee_copyright("Tous droits reserves, 2019"), None);
    }

    #[test]
    fn noms_et_titres() {
        assert_eq!(nom_lisible(Path::new("Thinking_in_Pandas_How_to.pdf")), "Thinking in Pandas How to");
        assert_eq!(nom_lisible(Path::new("Python-for-Data-Analysis.pdf")), "Python for Data Analysis");
        assert_eq!(nom_lisible(Path::new("F-2026-000001.pdf")), "F-2026-000001");
        assert!(!titre_utile("Microsoft Word - rapport") && !titre_utile("livre_v2.indd") && titre_utile("Learning pandas"));
    }
}
