//! Lecture d'un document : un PDF tel quel, un EPUB ou un CBZ transforme en PDF, en memoire.

use crate::livre::{self, Pixels, Polices};
use resvg::{tiny_skia, usvg};
use std::{fs, path::{Path, PathBuf}, sync::{Arc, OnceLock}};
use yorg_commun::bibliotheque::genre_livre;

pub fn lire(c: &Path) -> Result<Vec<u8>, String> {
    let octets = fs::read(c).map_err(|e| format!("Le fichier n'a pas pu être lu ({e})."))?;
    if genre_livre(c).is_none() { return Ok(octets); }
    // Des CBR portent parfois le nom d'un CBZ.
    if octets.starts_with(b"Rar!") { return Err("Ce fichier est une archive RAR (CBR), que Yorg ne sait pas lire.".into()); }
    livre::convertir(&octets, polices())
}

fn dossier() -> PathBuf { PathBuf::from(std::env::var_os("SystemRoot").unwrap_or("C:\\Windows".into())).join("Fonts") }
fn polices() -> &'static Polices {
    static P: OnceLock<Polices> = OnceLock::new();
    P.get_or_init(|| {
        let f = |n: &str| dossier().join(n).display().to_string();
        Polices {
            serif: ["pala.ttf", "palab.ttf", "palai.ttf", "palabi.ttf"].map(f),
            sans: ["segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "segoeuiz.ttf"].map(f),
            fixe: ["consola.ttf", "consolab.ttf", "consolai.ttf", "consolaz.ttf"].map(f),
            // Symboles, puis japonais, chinois et coreen.
            secours: ["segoeui.ttf", "seguisym.ttf", "YuGothM.ttc", "msyh.ttc", "malgun.ttf", "msgothic.ttc"].map(f).to_vec(),
            svg,
        }
    })
}

/// Dessin vectoriel d'un livre, rendu en pixels. Il ne peut lire aucun fichier du disque.
fn svg(o: &[u8]) -> Option<Pixels> {
    static LETTRES: OnceLock<Arc<usvg::fontdb::Database>> = OnceLock::new();
    let fontdb = LETTRES.get_or_init(|| {
        let mut d = usvg::fontdb::Database::new();
        for n in ["pala.ttf", "palab.ttf", "palai.ttf", "segoeui.ttf", "segoeuib.ttf", "segoeuii.ttf", "consola.ttf"] { let _ = d.load_font_file(dossier().join(n)); }
        d.set_serif_family("Palatino Linotype");
        d.set_sans_serif_family("Segoe UI");
        d.set_monospace_family("Consolas");
        Arc::new(d)
    }).clone();
    let options = usvg::Options {
        font_family: "Palatino Linotype".into(), fontdb,
        image_href_resolver: usvg::ImageHrefResolver { resolve_string: Box::new(|_, _| None), ..Default::default() },
        ..Default::default()
    };
    let arbre = usvg::Tree::from_data(o, &options).ok()?;
    let t = arbre.size();
    let k = (2000. / t.width().max(t.height())).min(2.);
    let (l, h) = ((t.width() * k).ceil().max(1.) as u32, (t.height() * k).ceil().max(1.) as u32);
    let mut p = tiny_skia::Pixmap::new(l, h)?;
    resvg::render(&arbre, tiny_skia::Transform::from_scale(k, k), &mut p.as_mut());
    Some((l, h, p.pixels().iter().flat_map(|c| { let c = c.demultiply(); [c.red(), c.green(), c.blue(), c.alpha()] }).collect()))
}

#[cfg(test)]
mod essais {
    use super::*;
    /// Archive ZIP sans compression.
    fn archive(v: &[(&str, &[u8])]) -> Vec<u8> {
        let (mut s, mut c) = (vec![], vec![]);
        let n16 = |v: usize| (v as u16).to_le_bytes();
        let n32 = |v: usize| (v as u32).to_le_bytes();
        for (nom, d) in v {
            let lieu = n32(s.len());
            s.extend(b"PK\x03\x04"); s.extend([0; 22]); s.extend(n16(nom.len())); s.extend([0; 2]); s.extend(nom.as_bytes()); s.extend(*d);
            c.extend(b"PK\x01\x02"); c.extend([0; 16]); c.extend(n32(d.len())); c.extend(n32(d.len())); c.extend(n16(nom.len())); c.extend([0; 12]); c.extend(lieu); c.extend(nom.as_bytes());
        }
        let d = n32(s.len());
        s.extend(&c); s.extend(b"PK\x05\x06"); s.extend([0; 4]); s.extend(n16(v.len())); s.extend(n16(v.len())); s.extend(n32(c.len())); s.extend(d); s.extend([0; 2]);
        s
    }
    fn image(l: u32, h: u32) -> Vec<u8> {
        let mut v = std::io::Cursor::new(vec![]);
        image::RgbImage::from_pixel(l, h, image::Rgb([90, 140, 60])).write_to(&mut v, image::ImageFormat::Png).unwrap();
        v.into_inner()
    }
    fn pdf(v: &[(&str, &[u8])]) -> Result<Vec<u8>, String> { livre::convertir(&archive(v), polices()) }

    #[test]
    fn un_epub_devient_un_pdf_complet() {
        let boite = r#"<container><rootfiles><rootfile full-path="O/l.opf"/></rootfiles></container>"#;
        let opf = r#"<package><metadata><dc:title>Le puits &amp; l'été</dc:title><dc:creator>Awa</dc:creator></metadata><manifest>
            <item id="n" href="nav.xhtml" properties="nav" media-type="application/xhtml+xml"/><item id="c" href="c.png" properties="cover-image" media-type="image/png"/>
            <item id="a" href="a.xhtml" media-type="application/xhtml+xml"/><item id="b" href="b.xhtml" media-type="application/xhtml+xml"/></manifest><spine><itemref idref="a"/><itemref idref="b"/></spine></package>"#;
        let nav = r##"<nav epub:type="toc"><ol><li><a href="a.xhtml">Un</a><ol><li><a href="b.xhtml#x">Deux</a></li></ol></li></ol></nav>"##;
        let (a, b, c) = ("<html><body><h1>Un</h1><p>Le mil pousse en été. <a href='b.xhtml#x'>Suite</a></p></body></html>", format!("<html><body>{}<p id='x'>Fin.</p></body></html>", "<p>Encore du texte pour remplir la page.</p>".repeat(60)), image(30, 40));
        let mut v: Vec<(&str, &[u8])> = vec![("META-INF/container.xml", boite.as_bytes()), ("O/l.opf", opf.as_bytes()), ("O/nav.xhtml", nav.as_bytes()), ("O/a.xhtml", a.as_bytes()), ("O/b.xhtml", b.as_bytes()), ("O/c.png", &c)];
        let o = pdf(&v).unwrap();
        let doc = gpui_pdf::parse(Arc::new(o.clone())).ok().unwrap();
        let n = doc.pages().len();
        assert!(n >= 4, "{n} pages");
        assert_eq!(gpui_pdf::infos_document(&doc).titre.as_deref(), Some("Le puits & l'été"));
        assert!(gpui_pdf::extract_page_text(&doc, 1).unwrap().text().contains("pousse en été"));
        // Les notes et le rangement des pages s'en servent comme d'un PDF ordinaire.
        let marque = crate::copie::Marque { id: 1, page: 1, couleur: 0xf5c518, rects: vec![[0.1, 0.1, 0.2, 0.02]], note: "Oui".into(), libre: false };
        assert!(gpui_pdf::parse(Arc::new(crate::copie::copie_annotee(o.clone(), &[marque], &[], &[], "").unwrap())).is_ok_and(|d| d.pages().len() == n));
        assert!(crate::pages::composer(&[&o[..]], &[crate::pages::Feuille { source: 0, page: 1, tours: 1 }]).is_ok_and(|s| gpui_pdf::parse(Arc::new(s)).is_ok_and(|d| d.pages().len() == 1)));
        // Verrou numerique : refuse, avec la raison.
        v.push(("META-INF/encryption.xml", b"<EncryptedData><EncryptionMethod Algorithm='http://www.w3.org/2001/04/xmlenc#aes128-cbc'/></EncryptedData>"));
        assert!(pdf(&v).unwrap_err().contains("DRM"));
    }
    #[test]
    fn un_cbz_garde_l_ordre_des_pages() {
        let (un, deux, dix) = (image(10, 20), image(20, 20), image(40, 20));
        let o = pdf(&[("p10.png", &dix), ("p2.png", &deux), ("p1.png", &un), ("lisez-moi.txt", b"x")]).unwrap();
        let d = gpui_pdf::page_dims(&gpui_pdf::parse(Arc::new(o)).ok().unwrap());
        assert_eq!(d.iter().map(|d| (d.1 / d.0 * 10.).round() as i32).collect::<Vec<_>>(), [20, 10, 5]);
        assert!(pdf(&[("a.txt", b"x")]).is_err() && livre::convertir(b"Rar!", polices()).is_err() && livre::convertir(b"", polices()).is_err());
    }
}