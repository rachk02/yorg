//! Impression : les imprimantes de Windows et leurs capacites, la place des pages sur la feuille,
//! puis l'envoi. Chaque page est dessinee a la resolution de l'imprimante, dans un fil a part :
//! la lecture continue pendant ce temps. La fenetre est dans `apercu.rs`.

use std::{path::Path, ptr::{null, null_mut as nul}, sync::{atomic::{AtomicBool, Ordering}, mpsc::{channel, Receiver}, Arc}};
use windows_sys::Win32::{Foundation::{GetLastError, ERROR_CANCELLED}, Graphics::{Gdi::*, Printing::*}, Storage::Xps::*};

pub enum Suivi {
    /// Face en cours (rang, total).
    Page(usize, usize),
    Fini(usize),
    Annule,
    Echec(String),
}

/// Au-dela, une feuille ne gagne plus rien a l'oeil et la memoire grimpe.
const PPP_MAX: f32 = 300.;
/// Espace entre deux pages d'une meme feuille, en points.
const ECART: f32 = 14.;

fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
fn texte(v: &[u16]) -> String { String::from_utf16_lossy(&v[..v.iter().position(|c| *c == 0).unwrap_or(v.len())]) }
unsafe fn texte_de(p: *const u16) -> String {
    if p.is_null() { return String::new(); }
    let n = (0..1024).take_while(|&i| *p.add(i) != 0).count();
    String::from_utf16_lossy(std::slice::from_raw_parts(p, n))
}

// ---------- Imprimantes ----------

#[derive(Clone, Debug)]
pub struct Imprimante { pub nom: String, pub defaut: bool, pub hors_ligne: bool }

/// Imprimantes installees : celle par defaut d'abord, celles hors ligne a la fin.
pub fn imprimantes() -> Vec<Imprimante> {
    const LOCALES_ET_RESEAU: u32 = 2 | 4;
    unsafe {
        let (mut besoin, mut n) = (0u32, 0u32);
        EnumPrintersW(LOCALES_ET_RESEAU, null(), 2, nul(), 0, &mut besoin, &mut n);
        if besoin == 0 { return vec![]; }
        let mut t = vec![0u64; besoin as usize / 8 + 1];
        if EnumPrintersW(LOCALES_ET_RESEAU, null(), 2, t.as_mut_ptr() as _, besoin, &mut besoin, &mut n) == 0 { return vec![]; }
        let mut k = 0u32;
        GetDefaultPrinterW(nul(), &mut k);
        let mut b = vec![0u16; k.max(1) as usize];
        let defaut = if GetDefaultPrinterW(b.as_mut_ptr(), &mut k) != 0 { texte(&b) } else { String::new() };
        let infos = std::slice::from_raw_parts(t.as_ptr() as *const PRINTER_INFO_2W, n as usize);
        let mut v: Vec<Imprimante> = infos.iter().map(|i| {
            let nom = texte_de(i.pPrinterName);
            // 0x400 : utilisee hors connexion ; 0x80 : signalee hors ligne.
            Imprimante { defaut: nom == defaut, hors_ligne: i.Attributes & 0x400 != 0 || i.Status & 0x80 != 0, nom }
        }).filter(|i| !i.nom.is_empty()).collect();
        v.sort_by_key(|i| (!i.defaut, i.hors_ligne, i.nom.to_lowercase()));
        v
    }
}

/// Reglages d'une imprimante (DEVMODE), gardes tels que son pilote les donne.
pub type Mode = Vec<u32>;

/// Feuille en points : taille du papier, coin et taille de la partie imprimable.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Feuille { pub papier: (f32, f32), pub marge: (f32, f32), pub utile: (f32, f32) }

#[derive(Clone)]
pub struct Capacites {
    pub mode: Mode,
    pub feuille: Feuille,
    pub papiers: Vec<(i16, String)>,
    pub papier: i16,
    pub couleur: bool,
    pub recto_verso: bool,
    pub copies_max: u32,
}

/// Reglages d'une imprimante, verifies par son pilote. `fenetre` : montre ses preferences.
unsafe fn mode_de(nom: &str, depart: Option<&Mode>, fenetre: Option<isize>) -> Option<Mode> {
    let (en_sortie, demander, en_entree) = (2u32, 4u32, 8u32);
    let n = w(nom);
    let mut hp = std::mem::zeroed();
    if OpenPrinterW(n.as_ptr(), &mut hp, null()) == 0 { return None; }
    let proprietaire = fenetre.unwrap_or(0);
    let taille = DocumentPropertiesW(proprietaire as _, hp, n.as_ptr(), nul(), null(), 0);
    let r = (taille > 0).then(|| {
        let mut m = vec![0u32; taille as usize / 4 + 1];
        let quoi = en_sortie | if depart.is_some() { en_entree } else { 0 } | if fenetre.is_some() { demander } else { 0 };
        let ok = DocumentPropertiesW(proprietaire as _, hp, n.as_ptr(), m.as_mut_ptr() as _, depart.map_or(null(), |d| d.as_ptr() as _), quoi);
        (ok == 1).then_some(m)
    }).flatten();
    ClosePrinter(hp);
    r
}
/// Fenetre de preferences du pilote ; rien si on l'annule.
pub fn preferences(nom: &str, mode: &Mode, fenetre: isize) -> Option<Mode> { unsafe { mode_de(nom, Some(mode), Some(fenetre)) } }

/// Ce que disent les reglages : couleur, recto verso, copies.
pub fn lire_mode(m: &Mode) -> (bool, bool, u32) {
    unsafe { let d = &*(m.as_ptr() as *const DEVMODEW); (d.dmColor as i32 != 1, d.dmDuplex as i32 > 1, (d.Anonymous1.Anonymous1.dmCopies.max(1)) as u32) }
}

/// Interroge le pilote. Peut attendre une imprimante du reseau : jamais dans le fil de l'interface.
pub fn examiner(nom: &str, mode: Option<Mode>, papier: Option<i16>) -> Result<Capacites, String> {
    const MUETTE: &str = "Cette imprimante ne répond pas. Vérifiez qu'elle est allumée et connectée.";
    unsafe {
        let mut mode = match mode { Some(m) => m, None => mode_de(nom, None, None).ok_or(MUETTE)? };
        {
            let d = &mut *(mode.as_mut_ptr() as *mut DEVMODEW);
            d.Anonymous1.Anonymous1.dmOrientation = 1;
            d.dmFields |= 1;
            if let Some(p) = papier {
                d.Anonymous1.Anonymous1.dmPaperSize = p;
                // Le format nomme l'emporte sur une taille libre.
                d.dmFields = (d.dmFields | 2) & !(4 | 8);
            }
        }
        let mode = mode_de(nom, Some(&mode), None).unwrap_or(mode);
        let n = w(nom);
        let d = mode.as_ptr() as *const DEVMODEW;
        let peut = |c: u16| DeviceCapabilitiesW(n.as_ptr(), null(), c as _, nul(), d);
        // 2 : formats ; 16 : leurs noms ; 32 : couleur ; 7 : recto verso ; 18 : copies.
        let k = peut(2).max(0) as usize;
        let mut papiers = vec![];
        if k > 0 && peut(16) as usize == k {
            let (mut num, mut noms) = (vec![0u16; k], vec![0u16; k * 64]);
            DeviceCapabilitiesW(n.as_ptr(), null(), 2, num.as_mut_ptr(), d);
            DeviceCapabilitiesW(n.as_ptr(), null(), 16, noms.as_mut_ptr(), d);
            papiers = num.iter().zip(noms.as_chunks::<64>().0).map(|(i, t)| (*i as i16, texte(t).trim().to_string())).filter(|p| !p.1.is_empty()).collect();
        }
        let ic = CreateICW(w("WINSPOOL").as_ptr(), n.as_ptr(), null(), d);
        if ic.is_null() { return Err(MUETTE.into()); }
        let feuille = mesurer(ic);
        DeleteDC(ic);
        Ok(Capacites {
            feuille, papiers, papier: (*d).Anonymous1.Anonymous1.dmPaperSize, couleur: peut(32) == 1, recto_verso: peut(7) == 1,
            copies_max: peut(18).max(1) as u32, mode,
        })
    }
}
unsafe fn mesurer(dc: HDC) -> Feuille {
    let m = |i: u32| GetDeviceCaps(dc, i as i32) as f32;
    let (kx, ky) = (72. / m(LOGPIXELSX).max(1.), 72. / m(LOGPIXELSY).max(1.));
    let utile = (m(HORZRES) * kx, m(VERTRES) * ky);
    let papier = (m(PHYSICALWIDTH) * kx, m(PHYSICALHEIGHT) * ky);
    Feuille { utile, papier: (papier.0.max(utile.0), papier.1.max(utile.1)), marge: (m(PHYSICALOFFSETX) * kx, m(PHYSICALOFFSETY) * ky) }
}

// ---------- Mise en place ----------

/// Comment poser les pages sur la feuille.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Pose {
    pub par_feuille: usize,
    /// Rien : le sens qui convient le mieux ; sinon couche (vrai) ou debout.
    pub couche: Option<bool>,
    /// Agrandit les petites pages ; une page trop grande est toujours reduite.
    pub remplir: bool,
}
/// Place d'une page : x, y, largeur, hauteur, en points, dans la partie imprimable.
pub type Place = (f32, f32, f32, f32);

/// Faut-il tourner la feuille, et ou va chaque page (dans la feuille tournee).
pub fn disposer(pages: &[(f32, f32)], utile: (f32, f32), pose: Pose) -> (bool, Vec<Place>) {
    let grilles: &[(usize, usize)] = match pose.par_feuille { 2 => &[(1, 2), (2, 1)], 4 => &[(2, 2)], _ => &[(1, 1)] };
    let (l0, h0) = pages.first().copied().unwrap_or((595., 842.));
    let sens = |tourne: bool| if tourne { (utile.1, utile.0) } else { utile };
    let case = |(l, h): (f32, f32), (c, r): (usize, usize)| ((l - (c - 1) as f32 * ECART) / c as f32, (h - (r - 1) as f32 * ECART) / r as f32);
    let (mut mieux, mut choix) = (0., (false, grilles[0]));
    for tourne in [false, true] {
        let (l, h) = sens(tourne);
        if pose.couche.is_some_and(|c| l != h && c != (l > h)) { continue; }
        for &g in grilles {
            let (cl, ch) = case((l, h), g);
            let k = (cl / l0.max(1.)).min(ch / h0.max(1.));
            if k > mieux * 1.001 { (mieux, choix) = (k, (tourne, g)); }
        }
    }
    let (tourne, g) = choix;
    let (cl, ch) = case(sens(tourne), g);
    (tourne, pages.iter().take(g.0 * g.1).enumerate().map(|(i, &(l, h))| {
        let k = (cl / l.max(1.)).min(ch / h.max(1.));
        let k = if pose.remplir { k } else { k.min(1.) };
        let (x, y) = ((i % g.0) as f32 * (cl + ECART), (i / g.0) as f32 * (ch + ECART));
        (x + (cl - l * k) / 2., y + (ch - h * k) / 2., l * k, h * k)
    }).collect())
}

/// « 1-5, 8, 12- » : pages voulues (a partir de zero), dans l'ordre ecrit.
pub fn lire_pages(t: &str, n: usize) -> Option<Vec<usize>> {
    let mut v = vec![];
    for m in t.split([',', ';', ' ']).map(str::trim).filter(|m| !m.is_empty()) {
        let (a, b) = match m.split_once('-') {
            Some((a, b)) => (if a.is_empty() { 1 } else { a.parse().ok()? }, if b.is_empty() { n } else { b.parse().ok()? }),
            None => { let i: usize = m.parse().ok()?; (i, i) }
        };
        if a < 1 || b < 1 || a > n || b > n { return None; }
        if a <= b { v.extend(a - 1..b) } else { v.extend((b - 1..a).rev()) }
    }
    (!v.is_empty()).then_some(v)
}

/// Taille d'une page telle qu'on la voit (en points).
pub fn taille(doc: &gpui_pdf::Document, i: usize, rotation: u8) -> (f32, f32) {
    let (l, h) = doc.pages().get(i).map_or((595., 842.), |p| p.render_dimensions());
    if rotation % 2 == 1 { (h, l) } else { (l, h) }
}

// ---------- Envoi ----------

pub struct Travail {
    pub doc: Arc<gpui_pdf::Document>,
    pub nom: String,
    pub rotation: u8,
    pub imprimante: String,
    pub capacites: Capacites,
    /// Pages de chaque face, dans l'ordre.
    pub faces: Vec<Vec<usize>>,
    pub pose: Pose,
    pub copies: u32,
    pub recto_verso: bool,
    pub gris: bool,
}

pub fn lancer(t: Travail, arret: Arc<AtomicBool>) -> Receiver<Suivi> {
    let (dire, suivi) = channel();
    std::thread::spawn(move || {
        let fin = unsafe {
            let (mode, faces) = preparer(&t);
            let dc = CreateDCW(w("WINSPOOL").as_ptr(), w(&t.imprimante).as_ptr(), null(), mode.as_ptr() as _);
            if dc.is_null() { Suivi::Echec("Cette imprimante n'a pas pu être ouverte.".into()) } else {
                let n = faces.len();
                let r = imprimer(dc, &t, &faces, None, &arret, |i| { let _ = dire.send(Suivi::Page(i, n)); });
                DeleteDC(dc);
                match r { Ok(true) => Suivi::Fini(t.faces.iter().map(Vec::len).sum::<usize>() * t.copies as usize), Ok(false) => Suivi::Annule, Err(e) => Suivi::Echec(e) }
            }
        };
        let _ = dire.send(fin);
    });
    suivi
}

/// Reglages envoyes au pilote, et faces a produire (repetees si l'imprimante ne fait pas les copies).
unsafe fn preparer(t: &Travail) -> (Mode, Vec<Vec<usize>>) {
    let c = &t.capacites;
    let mut mode = c.mode.clone();
    let seule = t.copies > c.copies_max;
    let rv = t.recto_verso && c.recto_verso;
    {
        let d = &mut *(mode.as_mut_ptr() as *mut DEVMODEW);
        d.Anonymous1.Anonymous1.dmCopies = if seule { 1 } else { t.copies as i16 };
        d.dmFields |= DM_COPIES;
        if t.copies > 1 && !seule { d.dmCollate = 1; d.dmFields |= DM_COLLATE; }
        if c.couleur { d.dmColor = if t.gris { 1 } else { 2 }; d.dmFields |= DM_COLOR; }
        if c.recto_verso {
            // Feuille couchee : on la retourne par le petit cote.
            let dims: Vec<_> = t.faces.first().into_iter().flatten().map(|&i| taille(&t.doc, i, t.rotation)).collect();
            let couche = disposer(&dims, c.feuille.utile, t.pose).0;
            d.dmDuplex = if !rv { 1 } else if couche { 3 } else { 2 };
            d.dmFields |= DM_DUPLEX;
        }
    }
    let mode = mode_de(&t.imprimante, Some(&mode), None).unwrap_or(mode);
    let mut faces = t.faces.clone();
    if seule {
        // Chaque exemplaire commence sur une feuille neuve.
        if rv && faces.len() % 2 == 1 { faces.push(vec![]); }
        faces = vec![faces; t.copies as usize].concat();
    }
    (mode, faces)
}

/// Imprime les faces dans l'ordre ; faux si on l'a arrete en route. `sortie` : fichier produit
/// par une imprimante virtuelle, pour les essais.
unsafe fn imprimer(dc: HDC, t: &Travail, faces: &[Vec<usize>], sortie: Option<&Path>, arret: &AtomicBool, dire: impl Fn(usize)) -> Result<bool, String> {
    let (titre, fichier) = (w(&t.nom), sortie.map(|f| w(&f.to_string_lossy())));
    let mut info: DOCINFOW = std::mem::zeroed();
    info.cbSize = std::mem::size_of::<DOCINFOW>() as i32;
    info.lpszDocName = titre.as_ptr();
    if let Some(f) = &fichier { info.lpszOutput = f.as_ptr(); }
    if StartDocW(dc, &info) <= 0 {
        // « Imprimer en PDF » demande un nom de fichier : l'annuler n'est pas une erreur.
        return if GetLastError() == ERROR_CANCELLED { Ok(false) } else { Err("L'imprimante n'a pas accepté le document.".into()) };
    }
    let utile = mesurer(dc).utile;
    let ppp = (GetDeviceCaps(dc, LOGPIXELSX as i32).max(1) as f32, GetDeviceCaps(dc, LOGPIXELSY as i32).max(1) as f32);
    let echec = |m: String| { AbortDoc(dc); Err(m) };
    for (k, face) in faces.iter().enumerate() {
        if arret.load(Ordering::Relaxed) { AbortDoc(dc); return Ok(false); }
        dire(k + 1);
        if StartPage(dc) <= 0 { return echec("L'imprimante s'est arrêtée.".into()); }
        SetStretchBltMode(dc, HALFTONE);
        SetBrushOrgEx(dc, 0, 0, nul());
        let dims: Vec<_> = face.iter().map(|&i| taille(&t.doc, i, t.rotation)).collect();
        let (tourne, places) = disposer(&dims, utile, t.pose);
        for ((&i, &(l, _)), &(x, y, lp, hp)) in face.iter().zip(&dims).zip(&places) {
            // Pixels utiles : ceux de l'imprimante, dans la limite de `PPP_MAX`.
            let echelle = lp / l.max(1.) * ppp.0.min(PPP_MAX) / 72.;
            let im = match gpui_pdf::render_page_region(&t.doc, i, echelle, None, 0., [255; 3], (t.rotation + tourne as u8) % 4, 0) {
                Ok(im) => im,
                Err(e) => return echec(format!("La page {} n'a pas pu être dessinée ({e}).", i + 1)),
            };
            let s = im.size(0);
            let (li, hi) = (s.width.0 as usize, s.height.0 as usize);
            let Some(px) = im.as_bytes(0) else { return echec(format!("La page {} est vide.", i + 1)) };
            // 24 bits, de bas en haut : la forme que tous les pilotes acceptent.
            let pas = (li * 3 + 3) & !3;
            let mut bits = vec![255u8; pas * hi];
            for (src, dst) in px.chunks_exact(li * 4).zip(bits.chunks_exact_mut(pas).rev()) {
                for (s, d) in src.as_chunks::<4>().0.iter().zip(dst.as_chunks_mut::<3>().0) {
                    if t.gris { *d = [((s[0] as u32 * 29 + s[1] as u32 * 150 + s[2] as u32 * 77) >> 8) as u8; 3]; } else { d.copy_from_slice(&s[..3]); }
                }
            }
            drop(im);
            let mut bi: BITMAPINFO = std::mem::zeroed();
            bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
            bi.bmiHeader.biWidth = li as i32;
            bi.bmiHeader.biHeight = hi as i32;
            bi.bmiHeader.biPlanes = 1;
            bi.bmiHeader.biBitCount = 24;
            // La feuille tournee d'un quart de tour a droite revient dans le sens de l'imprimante.
            let (x, y, lp, hp) = if tourne { (utile.0 - y - hp, x, hp, lp) } else { (x, y, lp, hp) };
            let (en_x, en_y) = (|v: f32| (v * ppp.0 / 72.).round() as i32, |v: f32| (v * ppp.1 / 72.).round() as i32);
            if StretchDIBits(dc, en_x(x), en_y(y), en_x(lp).max(1), en_y(hp).max(1), 0, 0, li as i32, hi as i32, bits.as_ptr() as _, &bi, DIB_RGB_COLORS, SRCCOPY) == 0 {
                return echec("L'imprimante s'est arrêtée.".into());
            }
        }
        if EndPage(dc) <= 0 { return echec("L'imprimante s'est arrêtée.".into()); }
    }
    if EndDoc(dc) <= 0 { return Err("L'impression n'a pas pu se terminer.".into()); }
    Ok(true)
}

#[cfg(test)]
mod essais {
    use super::*;
    const A4: (f32, f32) = (571., 818.);
    fn pose(par_feuille: usize, couche: Option<bool>, remplir: bool) -> Pose { Pose { par_feuille, couche, remplir } }
    fn tient(v: &[Place], l: f32, h: f32) -> bool { v.iter().all(|p| p.0 >= -0.01 && p.1 >= -0.01 && p.0 + p.2 <= l + 0.01 && p.1 + p.3 <= h + 0.01) }

    #[test]
    fn la_page_tient_sur_la_feuille() {
        // A4 sur une feuille A4 dont les bords ne s'impriment pas : reduite, meme forme.
        let (tourne, v) = disposer(&[(595., 842.)], A4, pose(1, None, false));
        assert!(!tourne && tient(&v, A4.0, A4.1) && (v[0].2 / v[0].3 - 595. / 842.).abs() < 0.001);
        // Une page couchee tourne la feuille, sauf si on veut la feuille debout.
        let (tourne, c) = disposer(&[(842., 595.)], A4, pose(1, None, false));
        assert!(tourne && tient(&c, A4.1, A4.0) && (c[0].2 - v[0].3).abs() < 0.01);
        let (tourne, c) = disposer(&[(842., 595.)], A4, pose(1, Some(false), false));
        assert!(!tourne && tient(&c, A4.0, A4.1));
        // Un petit ticket garde sa taille et reste au milieu, ou remplit la feuille.
        assert_eq!(disposer(&[(144., 144.)], A4, pose(1, None, false)).1, vec![(213.5, 337., 144., 144.)]);
        assert!((disposer(&[(144., 144.)], A4, pose(1, None, true)).1[0].2 - A4.0).abs() < 0.01);
    }
    #[test]
    fn plusieurs_pages_par_feuille() {
        // Deux pages debout : cote a cote sur la feuille couchee.
        let (tourne, v) = disposer(&[(595., 842.); 2], A4, pose(2, None, false));
        assert!(tourne && tient(&v, A4.1, A4.0) && v[1].0 >= v[0].0 + v[0].2 && v[0].1 == v[1].1);
        let (tourne, v) = disposer(&[(595., 842.); 3], A4, pose(4, None, false));
        assert!(!tourne && v.len() == 3 && tient(&v, A4.0, A4.1) && v[2].1 > v[0].1);
    }
    #[test]
    fn les_pages_ecrites_a_la_main() {
        assert_eq!(lire_pages("1-3, 8", 10), Some(vec![0, 1, 2, 7]));
        assert_eq!(lire_pages("9- ; 2", 10), Some(vec![8, 9, 1]));
        assert_eq!(lire_pages("3-1", 10), Some(vec![2, 1, 0]));
        assert_eq!((lire_pages("", 10), lire_pages("0", 10), lire_pages("4-11", 10), lire_pages("a", 10)), (None, None, None, None));
    }

    /// YORG_PDF=<fichier> YORG_SORTIE=<fichier> [YORG_IMPRIMANTE=<nom>] [YORG_PAR=2] cargo test --release imprime_vers -- --ignored --nocapture
    #[test]
    #[ignore = "demande une imprimante virtuelle"]
    fn imprime_vers_un_fichier() {
        for i in imprimantes() { println!("{i:?}"); }
        let doc = Arc::new(std::fs::read(std::env::var("YORG_PDF").unwrap()).unwrap());
        let doc = gpui_pdf::parse(doc).ok().unwrap();
        let sortie = std::path::PathBuf::from(std::env::var("YORG_SORTIE").unwrap());
        let imprimante = std::env::var("YORG_IMPRIMANTE").unwrap_or("Microsoft Print to PDF".into());
        let par: usize = std::env::var("YORG_PAR").ok().and_then(|v| v.parse().ok()).unwrap_or(1);
        let c = examiner(&imprimante, None, None).unwrap();
        println!("{:?} papier {} sur {} ; couleur {} ; recto verso {} ; copies {}", c.feuille, c.papier, c.papiers.len(), c.couleur, c.recto_verso, c.copies_max);
        let pages: Vec<usize> = (0..doc.pages().len().min(4)).collect();
        let t = Travail { doc, nom: "Essai d'impression".into(), rotation: 0, imprimante, capacites: c, faces: pages.chunks(par).map(<[usize]>::to_vec).collect(), pose: pose(par, None, false), copies: 1, recto_verso: false, gris: par > 1 };
        unsafe {
            let (mode, faces) = preparer(&t);
            let dc = CreateDCW(w("WINSPOOL").as_ptr(), w(&t.imprimante).as_ptr(), null(), mode.as_ptr() as _);
            assert!(!dc.is_null());
            let r = imprimer(dc, &t, &faces, Some(&sortie), &AtomicBool::new(false), |i| println!("face {i}"));
            DeleteDC(dc);
            assert_eq!(r, Ok(true));
        }
    }
}
