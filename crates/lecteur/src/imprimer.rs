//! Impression : la fenetre de Windows choisit l'imprimante et les pages, puis chaque page est
//! dessinee a la resolution de l'imprimante et envoyee. Tout se passe dans un fil a part : la
//! lecture continue pendant ce temps.

use std::{path::Path, ptr::null_mut as nul, sync::{atomic::{AtomicBool, Ordering}, mpsc::{channel, Receiver}, Arc}};
use windows_sys::Win32::{Foundation::GlobalFree, Graphics::Gdi::*, Storage::Xps::*, UI::Controls::Dialogs::*};

pub enum Suivi {
    /// Page en cours (rang, total).
    Page(usize, usize),
    Fini(usize),
    Annule,
    Echec(String),
}

/// Au-dela, une feuille ne gagne plus rien a l'oeil et la memoire grimpe.
const PPP_MAX: f32 = 300.;

fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }

/// Place d'une page (en points) sur la feuille : faut-il la coucher, puis x, y, largeur, hauteur
/// en pixels de l'imprimante. Une page trop grande est reduite, jamais agrandie ; elle est centree.
fn placer((pl, ph): (f32, f32), (fl, fh): (i32, i32), (dx, dy): (i32, i32)) -> (bool, i32, i32, i32, i32) {
    let (fl, fh, dx, dy) = (fl as f32, fh as f32, dx.max(1) as f32, dy.max(1) as f32);
    let coucher = pl != ph && (pl > ph) != (fl / dx > fh / dy);
    let (pl, ph) = if coucher { (ph, pl) } else { (pl, ph) };
    let (l, h) = ((pl * dx / 72.).max(1.), (ph * dy / 72.).max(1.));
    let k = (fl / l).min(fh / h).min(1.);
    let (l, h) = ((l * k).round(), (h * k).round());
    (coucher, ((fl - l) / 2.) as i32, ((fh - h) / 2.) as i32, l as i32, h as i32)
}

/// Ouvre la fenetre d'impression, puis imprime. `courante` : page proposee dans « Pages ».
pub fn lancer(doc: Arc<gpui_pdf::Document>, nom: String, rotation: u8, courante: usize, proprietaire: isize, arret: Arc<AtomicBool>) -> Receiver<Suivi> {
    let (dire, suivi) = channel();
    std::thread::spawn(move || {
        let n = doc.pages().len();
        let fin = unsafe {
            let mut d: PRINTDLGW = std::mem::zeroed();
            d.lStructSize = std::mem::size_of::<PRINTDLGW>() as u32;
            d.hwndOwner = proprietaire as _;
            d.Flags = PD_RETURNDC | PD_NOSELECTION | PD_USEDEVMODECOPIESANDCOLLATE;
            d.nMinPage = 1;
            d.nMaxPage = n.min(u16::MAX as usize) as u16;
            d.nFromPage = (courante + 1).min(d.nMaxPage as usize) as u16;
            d.nToPage = d.nFromPage;
            d.nCopies = 1;
            let oui = PrintDlgW(&mut d) != 0;
            if !d.hDevMode.is_null() { GlobalFree(d.hDevMode); }
            if !d.hDevNames.is_null() { GlobalFree(d.hDevNames); }
            if !oui || d.hDC.is_null() {
                if CommDlgExtendedError() == 0 { Suivi::Annule } else { Suivi::Echec("Aucune imprimante n'a pu être ouverte.".into()) }
            } else {
                let pages: Vec<usize> = if d.Flags & PD_PAGENUMS != 0 {
                    let (a, b) = (d.nFromPage.min(d.nToPage).max(1) as usize, d.nFromPage.max(d.nToPage) as usize);
                    (a - 1..b.min(n)).collect()
                } else { (0..n).collect() };
                // D'ordinaire l'imprimante gere les copies elle-meme, et `nCopies` vaut 1.
                let pages = pages.repeat(d.nCopies.max(1) as usize);
                let r = imprimer(d.hDC, &doc, &pages, rotation, &nom, None, &arret, |i| { let _ = dire.send(Suivi::Page(i, pages.len())); });
                DeleteDC(d.hDC);
                match r { Ok(true) => Suivi::Fini(pages.len()), Ok(false) => Suivi::Annule, Err(e) => Suivi::Echec(e) }
            }
        };
        let _ = dire.send(fin);
    });
    suivi
}

/// Imprime les pages dans l'ordre ; faux si on l'a arrete en route. `sortie` : fichier produit
/// par une imprimante virtuelle, pour les essais.
#[allow(clippy::too_many_arguments)]
unsafe fn imprimer(dc: HDC, doc: &gpui_pdf::Document, pages: &[usize], rotation: u8, nom: &str, sortie: Option<&Path>, arret: &AtomicBool, dire: impl Fn(usize)) -> Result<bool, String> {
    let (titre, fichier) = (w(nom), sortie.map(|f| w(&f.to_string_lossy())));
    let mut info: DOCINFOW = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<DOCINFOW>() as i32;
    info.lpszDocName = titre.as_ptr();
    if let Some(f) = &fichier { info.lpszOutput = f.as_ptr(); }
    if StartDocW(dc, &info) <= 0 { return Err("L'imprimante n'a pas accepté le document.".into()); }
    let mesure = |i: u32| GetDeviceCaps(dc, i as i32);
    let feuille = (mesure(HORZRES), mesure(VERTRES));
    let ppp = (mesure(LOGPIXELSX), mesure(LOGPIXELSY));
    let echec = |m: String| { AbortDoc(dc); Err(m) };
    for (k, &i) in pages.iter().enumerate() {
        if arret.load(Ordering::Relaxed) { AbortDoc(dc); return Ok(false); }
        dire(k + 1);
        let Some(page) = doc.pages().get(i) else { continue };
        let (l, h) = page.render_dimensions();
        let vue = if rotation % 2 == 1 { (h, l) } else { (l, h) };
        let (coucher, x, y, lp, hp) = placer(vue, feuille, ppp);
        // Pixels utiles : ceux de l'imprimante, dans la limite de `PPP_MAX`.
        let base = if coucher { vue.1 } else { vue.0 };
        let echelle = (lp as f32 / base.max(1.)) * (PPP_MAX / ppp.0.max(1) as f32).min(1.);
        let im = match gpui_pdf::render_page_region(doc, i, echelle, None, 0., [255; 3], (rotation + coucher as u8) % 4, 0) {
            Ok(im) => im,
            Err(e) => return echec(format!("La page {} n'a pas pu être dessinée ({e}).", i + 1)),
        };
        let t = im.size(0);
        let (li, hi) = (t.width.0 as usize, t.height.0 as usize);
        let Some(px) = im.as_bytes(0) else { return echec(format!("La page {} est vide.", i + 1)) };
        // 24 bits, de bas en haut : la forme que tous les pilotes acceptent.
        let pas = (li * 3 + 3) & !3;
        let mut bits = vec![255u8; pas * hi];
        for (src, dst) in px.chunks_exact(li * 4).zip(bits.chunks_exact_mut(pas).rev()) {
            for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<3>().0) { d.copy_from_slice(&s[..3]); }
        }
        drop(im);
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = li as i32;
        bi.bmiHeader.biHeight = hi as i32;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 24;
        if StartPage(dc) <= 0 { return echec("L'imprimante s'est arrêtée.".into()); }
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, nul());
        let posees = StretchDIBits(dc, x, y, lp, hp, 0, 0, li as i32, hi as i32, bits.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY);
        if EndPage(dc) <= 0 || posees == 0 { return echec("L'imprimante s'est arrêtée.".into()); }
    }
    if EndDoc(dc) <= 0 { return Err("L'impression n'a pas pu se terminer.".into()); }
    Ok(true)
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn la_page_tient_sur_la_feuille() {
        // A4 sur une imprimante A4 a 600 ppp dont les bords ne s'impriment pas.
        let (feuille, ppp) = ((4760, 6816), (600, 600));
        let (coucher, x, y, l, h) = placer((595., 842.), feuille, ppp);
        assert!(!coucher && l <= feuille.0 && h <= feuille.1 && x >= 0 && y >= 0);
        assert!((l as f32 / h as f32 - 595. / 842.).abs() < 0.001);
        // Une page couchee est tournee pour remplir la feuille.
        let (coucher, _, _, l2, h2) = placer((842., 595.), feuille, ppp);
        assert_eq!((coucher, l2, h2), (true, l, h));
        // Un petit ticket garde sa taille et reste au milieu.
        let (_, x, y, l, h) = placer((144., 144.), feuille, ppp);
        assert_eq!((l, h, x, y), (1200, 1200, 1780, 2808));
    }

    /// YORG_PDF=<fichier> YORG_SORTIE=<fichier> [YORG_IMPRIMANTE=<nom>] cargo test --release imprime_vers -- --ignored
    #[test]
    #[ignore = "demande une imprimante virtuelle"]
    fn imprime_vers_un_fichier() {
        let doc = gpui_pdf::parse(Arc::new(std::fs::read(std::env::var("YORG_PDF").unwrap()).unwrap())).ok().unwrap();
        let sortie = std::path::PathBuf::from(std::env::var("YORG_SORTIE").unwrap());
        unsafe {
            let imprimante = std::env::var("YORG_IMPRIMANTE").unwrap_or("Microsoft Print to PDF".into());
            let dc = CreateDCW(w("WINSPOOL").as_ptr(), w(&imprimante).as_ptr(), std::ptr::null(), std::ptr::null());
            assert!(!dc.is_null());
            let t = std::time::Instant::now();
            let r = imprimer(dc, &doc, &[0, 1, 2], 0, "Essai d'impression", Some(&sortie), &AtomicBool::new(false), |i| println!("page {i}"));
            DeleteDC(dc);
            println!("{r:?} en {} ms", t.elapsed().as_millis());
            assert_eq!(r, Ok(true));
        }
    }
}
