#![windows_subsystem = "windows"]
//! Coquille native du Lecteur PDF : accueil, fichiers recents, barre de titre facon Quiet.
//! Ecrite directement avec l'API Windows (GDI + GDI+), elle ne consomme que quelques Mo.
//! A l'ouverture d'un PDF, elle lance le visualiseur GPUI au meme endroit et se cache ;
//! quand le document est ferme (Ctrl+W), elle reapparait.

use std::{collections::{HashMap, VecDeque}, sync::{Mutex, atomic::{AtomicU32, AtomicU64, Ordering::Relaxed}}, ffi::c_void, fs, path::{Path, PathBuf}, ptr::null_mut as nul};
use windows_sys::Win32::{
    Foundation::*,
    Graphics::{Dwm::*, Gdi::*},
    System::{Com::{CoInitializeEx, CoTaskMemFree}, LibraryLoader::GetModuleHandleW, ProcessStatus::K32EnumProcesses, Registry::*, Threading::*},
    UI::{
        Controls::Dialogs::*, HiDpi::*, Input::KeyboardAndMouse::*, Shell::*,
        WindowsAndMessaging::*,
    },
};

include!(concat!(env!("OUT_DIR"), "/icones.rs"));
mod maj;

const WM_VISU_PRET: u32 = WM_APP + 1;
const WM_VISU_FIN: u32 = WM_APP + 2;
const WM_NUAGE: u32 = WM_APP + 4; // telechargement : 0 echec, 1 un livre arrive, 2 fini, 3 service en demarrage, 4 avancement
const CODE_RETOUR: u32 = 10; // le visualiseur rend la main a la coquille

// ---------- Utilitaires ----------
fn w(s: &str) -> Vec<u16> { s.encode_utf16().chain(Some(0)).collect() }
/// Couleur pleine (0xRRGGBB) pour GDI+. Une teinte de la palette deja transparente (survol,
/// actif, bordure) deviendrait un aplat noir : l'erreur est signalee dans les essais.
fn opaque(c: u32) -> u32 { debug_assert!(c >> 24 == 0, "teinte transparente prise pour une couleur pleine"); 0xff000000 | c }
fn rgb(c: u32) -> u32 { ((c & 0xff) << 16) | (c & 0xff00) | ((c >> 16) & 0xff) } // 0xRRGGBB -> COLORREF

#[derive(Clone, Copy)]
struct Pal {
    laterale: u32, contenu: u32, texte: u32, doux: u32, pale: u32,
    bordure: u32,  // ARGB
    survol: u32,   // ARGB
    actif: u32,    // ARGB
}
fn palette(sombre: bool) -> Pal {
    if sombre {
        Pal { laterale: CADRE_SOMBRE.load(std::sync::atomic::Ordering::Relaxed), contenu: 0x1f2225, texte: 0xeaebeb, doux: 0x9c9fa0, pale: 0x737477,
              bordure: 0x14ffffff, survol: 0x10ffffff, actif: 0x1cffffff }
    } else {
        Pal { laterale: CADRE_CLAIR.load(std::sync::atomic::Ordering::Relaxed), contenu: 0xffffff, texte: 0x1f2225, doux: 0x5d6064, pale: 0x9c9fa0,
              bordure: 0x12000000, survol: 0x0b000000, actif: 0x15000000 }
    }
}

// ---------- Reglages : theme commun avec le visualiseur ----------
use yorg_commun::theme;
use theme::*;

static CADRE_CLAIR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0xf0f0f1);
static CADRE_SOMBRE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0x18191b);

fn lire_reglages() -> Reglages {
    let r = Reglages::lire(&fs::read_to_string(dossier_donnees().join("reglages.txt")).unwrap_or_default());
    CADRE_CLAIR.store(r.cadre(false).0, std::sync::atomic::Ordering::Relaxed);
    CADRE_SOMBRE.store(r.cadre(true).0, std::sync::atomic::Ordering::Relaxed);
    r
}

/// Tuile de grain du theme dans un DC memoire, en BGRA premultiplie pour AlphaBlend.
unsafe fn dc_grain(r: &Reglages, sombre: bool) -> Option<HDC> {
    let src = tuile_grain(r, sombre)?;
    let t = TUILE as i32;
    let dc = CreateCompatibleDC(nul());
    let mut bi: BITMAPINFO = std::mem::zeroed();
    bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
    bi.bmiHeader.biWidth = t;
    bi.bmiHeader.biHeight = -t;
    bi.bmiHeader.biPlanes = 1;
    bi.bmiHeader.biBitCount = 32;
    let mut bits: *mut c_void = nul();
    let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, nul(), 0);
    let px = std::slice::from_raw_parts_mut(bits as *mut u8, (t * t * 4) as usize);
    for (d, s) in px.as_chunks_mut::<4>().0.iter_mut().zip(src.as_chunks::<4>().0) {
        let a = s[3] as u32;
        let pm = |c: u8| ((c as u32 * a + 127) / 255) as u8;
        d[0] = pm(s[2]); d[1] = pm(s[1]); d[2] = pm(s[0]); d[3] = s[3];
    }
    SelectObject(dc, bmp as _);
    Some(dc)
}
fn theme_sombre() -> bool {    unsafe {
        let mut v: u32 = 1;
        let mut n = 4u32;
        let cle = w("Software\\Microsoft\\Windows\\CurrentVersion\\Themes\\Personalize");
        let nom = w("AppsUseLightTheme");
        RegGetValueW(HKEY_CURRENT_USER, cle.as_ptr(), nom.as_ptr(), RRF_RT_REG_DWORD, nul(), &mut v as *mut u32 as *mut c_void, &mut n);
        v == 0
    }
}

// ---------- GDI+ (formes lissees) : quelques fonctions declarees a la main ----------
#[link(name = "gdiplus")]
extern "system" {
    fn GdiplusStartup(token: *mut usize, input: *const StartupInput, output: *mut c_void) -> i32;
    fn GdipCreateFromHDC(hdc: HDC, g: *mut *mut c_void) -> i32;
    fn GdipDeleteGraphics(g: *mut c_void) -> i32;
    fn GdipSetSmoothingMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetPixelOffsetMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipCreateSolidFill(argb: u32, b: *mut *mut c_void) -> i32;
    fn GdipDeleteBrush(b: *mut c_void) -> i32;
    fn GdipCreatePath(mode: i32, p: *mut *mut c_void) -> i32;
    fn GdipDeletePath(p: *mut c_void) -> i32;
    fn GdipAddPathArc(p: *mut c_void, x: f32, y: f32, w: f32, h: f32, a: f32, s: f32) -> i32;
    fn GdipClosePathFigure(p: *mut c_void) -> i32;
    fn GdipFillPath(g: *mut c_void, b: *mut c_void, p: *mut c_void) -> i32;
    fn GdipFillRectangle(g: *mut c_void, b: *mut c_void, x: f32, y: f32, w: f32, h: f32) -> i32;
    fn GdipCreateLineBrush(p1: *const PointF, p2: *const PointF, c1: u32, c2: u32, wrap: i32, b: *mut *mut c_void) -> i32;
    fn GdipCreateBitmapFromFile(f: *const u16, b: *mut *mut c_void) -> i32;
    fn GdipCreateBitmapFromScan0(w: i32, h: i32, stride: i32, format: i32, scan0: *mut u8, b: *mut *mut c_void) -> i32;
    fn GdipGetImageGraphicsContext(img: *mut c_void, g: *mut *mut c_void) -> i32;
    fn GdipDisposeImage(img: *mut c_void) -> i32;
    fn GdipGetImageWidth(img: *mut c_void, w: *mut u32) -> i32;
    fn GdipGetImageHeight(img: *mut c_void, h: *mut u32) -> i32;
    fn GdipDrawImageRectI(g: *mut c_void, img: *mut c_void, x: i32, y: i32, w: i32, h: i32) -> i32;
    fn GdipSetInterpolationMode(g: *mut c_void, mode: i32) -> i32;
    fn GdipSetClipPath(g: *mut c_void, p: *mut c_void, mode: i32) -> i32;
    fn GdipSetClipRectI(g: *mut c_void, x: i32, y: i32, w: i32, h: i32, mode: i32) -> i32;
    fn GdipResetClip(g: *mut c_void) -> i32;
    fn GdipCreatePen1(argb: u32, w: f32, unit: i32, pen: *mut *mut c_void) -> i32;
    fn GdipDeletePen(pen: *mut c_void) -> i32;
    fn GdipDrawPath(g: *mut c_void, pen: *mut c_void, p: *mut c_void) -> i32;
    fn GdipCreateTexture(img: *mut c_void, wrap: i32, b: *mut *mut c_void) -> i32;
    fn GdipTranslateTextureTransform(b: *mut c_void, dx: f32, dy: f32, order: i32) -> i32;
}
#[repr(C)]
struct StartupInput { version: u32, debug: *mut c_void, no_thread: i32, no_codecs: i32 }

#[repr(C)]
struct PointF { x: f32, y: f32 }

fn gdip_demarrer() {
    let mut t = 0usize;
    let i = StartupInput { version: 1, debug: nul(), no_thread: 0, no_codecs: 1 };
    unsafe { GdiplusStartup(&mut t, &i, nul()); }
}

/// Rectangle arrondi lisse, couleur ARGB (permet la transparence des survols).
fn arrondi(g: *mut c_void, r: RECT, rayon: f32, argb: u32) {
    unsafe {
        let (x, y) = (r.left as f32, r.top as f32);
        let (lw, lh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let d = (rayon * 2.0).min(lw).min(lh);
        let mut b = nul();
        GdipCreateSolidFill(argb, &mut b);
        if d < 1.0 {
            GdipFillRectangle(g, b, x, y, lw, lh);
        } else {
            let mut p = nul();
            GdipCreatePath(0, &mut p);
            GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
            GdipAddPathArc(p, x + lw - d, y, d, d, 270.0, 90.0);
            GdipAddPathArc(p, x + lw - d, y + lh - d, d, d, 0.0, 90.0);
            GdipAddPathArc(p, x, y + lh - d, d, d, 90.0, 90.0);
            GdipClosePathFigure(p);
            GdipFillPath(g, b, p);
            GdipDeletePath(p);
        }
        GdipDeleteBrush(b);
    }
}

/// Chemin d'un rectangle arrondi (a liberer avec GdipDeletePath).
fn chemin_arrondi(r: RECT, rayon: f32) -> *mut c_void {
    unsafe {
        let (x, y) = (r.left as f32, r.top as f32);
        let (lw, lh) = ((r.right - r.left) as f32, (r.bottom - r.top) as f32);
        let d = (rayon * 2.0).min(lw).min(lh).max(1.0);
        let mut p = nul();
        GdipCreatePath(0, &mut p);
        GdipAddPathArc(p, x, y, d, d, 180.0, 90.0);
        GdipAddPathArc(p, x + lw - d, y, d, d, 270.0, 90.0);
        GdipAddPathArc(p, x + lw - d, y + lh - d, d, d, 0.0, 90.0);
        GdipAddPathArc(p, x, y + lh - d, d, d, 90.0, 90.0);
        GdipClosePathFigure(p);
        p
    }
}

/// Contour fin d'un rectangle arrondi (couleur ARGB).
fn arrondi_contour(g: *mut c_void, r: RECT, rayon: f32, argb: u32) {
    unsafe {
        let chemin = chemin_arrondi(rc(r.left, r.top, r.right - 1, r.bottom - 1), rayon);
        let mut stylo = nul();
        GdipCreatePen1(argb, 1.0, 2, &mut stylo);
        GdipDrawPath(g, stylo, chemin);
        GdipDeletePen(stylo);
        GdipDeletePath(chemin);
    }
}

fn plein(dc: HDC, r: RECT, c: u32) {
    unsafe {
        let b = CreateSolidBrush(rgb(c));
        FillRect(dc, &r, b);
        DeleteObject(b);
    }
}

/// Dessine une icone Lucide (masque alpha pre-rasterise) dans la couleur voulue.
fn icone(dc: HDC, nom: &str, x: i32, y: i32, taille: i32, couleur: u32) {
    let Some(&(_, t, masque)) = ICONES.iter().filter(|i| i.0 == nom)
        .min_by_key(|i| (i.1 as i32 - taille).abs()) else { return };
    let t = t as i32;
    let (r, v, b) = ((couleur >> 16) & 0xff, (couleur >> 8) & 0xff, couleur & 0xff);
    unsafe {
        let mut bi: BITMAPINFO = std::mem::zeroed();
        bi.bmiHeader.biSize = std::mem::size_of::<BITMAPINFOHEADER>() as u32;
        bi.bmiHeader.biWidth = t;
        bi.bmiHeader.biHeight = -t;
        bi.bmiHeader.biPlanes = 1;
        bi.bmiHeader.biBitCount = 32;
        let mut bits: *mut c_void = nul();
        let bmp = CreateDIBSection(dc, &bi, DIB_RGB_COLORS, &mut bits, nul(), 0);
        if bmp.is_null() { return; }
        let px = std::slice::from_raw_parts_mut(bits as *mut u32, (t * t) as usize);
        for (i, a) in masque.iter().enumerate() {
            let a = *a as u32;
            px[i] = (a << 24) | ((r * a / 255) << 16) | ((v * a / 255) << 8) | (b * a / 255);
        }
        let mdc = CreateCompatibleDC(dc);
        let old = SelectObject(mdc, bmp);
        let bf = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
        let d = (taille - t) / 2;
        GdiAlphaBlend(dc, x + d, y + d, t, t, mdc, 0, 0, t, t, bf);
        SelectObject(mdc, old);
        DeleteDC(mdc);
        DeleteObject(bmp);
    }
}

fn texte(dc: HDC, s: &str, r: RECT, police: HFONT, couleur: u32, format: u32) {
    unsafe {
        let old = SelectObject(dc, police);
        SetTextColor(dc, rgb(couleur));
        SetBkMode(dc, TRANSPARENT as i32);
        let mut r = r;
        let v: Vec<u16> = s.encode_utf16().collect();
        DrawTextW(dc, v.as_ptr(), v.len() as i32, &mut r, format | DT_NOPREFIX | DT_SINGLELINE);
        SelectObject(dc, old);
    }
}

fn police(taille: i32, gras: bool) -> HFONT {
    unsafe {
        CreateFontW(-taille, 0, 0, 0, if gras { 600 } else { 400 }, 0, 0, 0, DEFAULT_CHARSET as u32,
            OUT_DEFAULT_PRECIS as u32, CLIP_DEFAULT_PRECIS as u32, CLEARTYPE_QUALITY as u32,
            (DEFAULT_PITCH | FF_DONTCARE) as u32, w("Segoe UI").as_ptr())
    }
}

// ---------- Bibliotheque et raccourcis (partages avec le visualiseur) ----------
use yorg_commun::bibliotheque as biblio;
use biblio::*;
use yorg_commun::fiches::{chemin_fiche, en_ligne, nom_lisible, Fiche};
use yorg_commun::raccourcis;
use raccourcis::{touches, RACCOURCIS};

fn dossier_donnees() -> PathBuf {
    let d = PathBuf::from(std::env::var_os("APPDATA").unwrap_or_default()).join("LecteurPDF");
    let _ = fs::create_dir_all(&d);
    d
}
fn lire_recents() -> Vec<PathBuf> {
    fs::read_to_string(dossier_donnees().join("recents.txt")).unwrap_or_default()
        .lines().map(PathBuf::from).filter(|p| p.is_file()).take(12).collect()
}
/// Table « chemin<TAB>valeur » ecrite par le visualiseur (positions, dates d'ouverture).
fn lire_table(nom: &str) -> HashMap<String, String> {
    fs::read_to_string(dossier_donnees().join(nom)).unwrap_or_default().lines()
        .filter_map(|l| l.split_once('\t').map(|(a, b)| (a.to_string(), b.to_string()))).collect()
}
/// Couverture d'un document, faite par le visualiseur (premiere page en petit).
fn fichier_couverture(f: &Path) -> PathBuf {
    dossier_donnees().join("couvertures").join(format!("{}.png", cle_fichier(f)))
}
fn taille_lisible(o: u64) -> String {
    if o >= 1 << 20 { format!("{:.1} Mo", o as f64 / 1048576.).replace('.', ",") } else { format!("{} Ko", o.div_ceil(1024)) }
}
fn depuis(secs: u64) -> String {
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let j = maintenant.saturating_sub(secs) / 86400;
    match j { 0 => "Aujourd'hui".into(), 1 => "Hier".into(), 2..=13 => format!("Il y a {j} j"), 14..=59 => format!("Il y a {} sem.", j / 7), _ => format!("Il y a {} mois", j / 30) }
}
fn nom_doc(p: &Path) -> String { nom_lisible(p) }

// ---------- Etat ----------
#[derive(Clone, Copy, PartialEq, Debug)]
enum Zone {
    /// Retour aux documents ouverts dans le lecteur.
    Reprendre,
    Rien, Reglages, Maj, Bascule, AjouterFichiers, AjouterDossier,
    Ligne(usize), Retirer(usize), Tuile(usize), DetailOuvrir, DetailFermer, DetailExplorer, DetailPanneau,
    OuvrirCentre, Nuage, Min, Max, Fermer, AideFond, AidePanneau,
}

/// Livres restes dans le nuage : ou en est leur telechargement.
#[derive(Clone, Copy, PartialEq)]
enum Nuage { Repos, Demarrage, EnCours, Erreur }

struct App {
    /// Fiche de chaque document, et s'il est reste dans le nuage.
    livres: HashMap<PathBuf, (Fiche, bool)>,
    nuage: Nuage,
    /// Service qui garde les livres (Dropbox, OneDrive...), et livre a ouvrir des son arrivee.
    service: &'static str,
    a_ouvrir: Option<PathBuf>,
    hwnd: HWND,
    dpi: i32,
    sombre: bool,
    barre: bool,
    aide: bool,
    biblio: Bibliotheque,
    /// Lignes de la barre laterale et documents de la grille, tels que dessines.
    lignes: Vec<Ligne>,
    tuiles: Vec<PathBuf>,
    /// Document choisi dans la grille : son panneau de details est ouvert.
    choisi: Option<PathBuf>,
    /// Document dont le panneau se referme.
    quitte: Option<PathBuf>,
    /// Valeurs animees (panneau, couvertures, barre) et defilement restant a faire, en pixels.
    anim: yorg_commun::transitions::Transitions,
    elan_barre: i32,
    elan_grille: i32,
    positions: HashMap<String, (usize, usize)>,
    ouvertures: HashMap<String, u64>,
    /// Couvertures chargees (image GDI+ a la taille d'affichage) ; None : pas encore faite.
    vignettes: HashMap<(PathBuf, i32), Option<usize>>,
    defil_barre: i32,
    defil_grille: i32,
    zone_barre: RECT,
    essais_couv: u32,
    reste_couv: usize,
    survol: Zone,
    presse: Zone,
    zones: Vec<(RECT, Zone)>,
    visualiseur: bool,
    /// Documents restes ouverts dans le lecteur pendant qu'on est a l'accueil.
    ouverts: i32,
    reglages: Reglages,
    /// Message des mises a jour, en bas de la barre laterale.
    maj: Option<String>,
    grain: Option<((u8, usize, bool), HDC)>,
}
static mut APP: *mut App = nul();
fn app() -> &'static mut App { unsafe { &mut *APP } }

fn dans(r: &RECT, x: i32, y: i32) -> bool { x >= r.left && x < r.right && y >= r.top && y < r.bottom }
fn rc(l: i32, t: i32, r: i32, b: i32) -> RECT { RECT { left: l, top: t, right: r, bottom: b } }

/// Bouton gris qui se remplit de noir selon l'avancement ; le texte change de couleur au passage.
#[allow(clippy::too_many_arguments)]
fn bouton_progres(g: *mut c_void, dc: HDC, r: RECT, part: f32, libelle: &str, police: HFONT, p: &Pal, clip: RECT) {
    let rayon = (r.bottom - r.top) as f32 / 2.;
    let format = DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS;
    // Gris plein : les teintes de la palette sont transparentes.
    let sombre = p.contenu < 0x808080;
    arrondi(g, r, rayon, if sombre { 0xff3b3e42 } else { 0xffd9dadc });
    texte(dc, libelle, r, police, p.texte, format);
    let x = r.left + ((r.right - r.left) as f32 * part.clamp(0., 1.)).round() as i32;
    let (haut, bas) = (r.top.max(clip.top), r.bottom.min(clip.bottom));
    if x <= r.left || bas <= haut { return; }
    unsafe {
        SaveDC(dc);
        IntersectClipRect(dc, r.left, haut, x, bas);
        GdipSetClipRectI(g, r.left, haut, x - r.left, bas - haut, 0);
        arrondi(g, r, rayon, opaque(p.texte));
        texte(dc, libelle, r, police, p.contenu, format);
        RestoreDC(dc, -1);
        GdipSetClipRectI(g, clip.left, clip.top, clip.right - clip.left, clip.bottom - clip.top, 0);
    }
}

/// Largeur d'un texte dans une police, en pixels.
fn largeur_texte(dc: HDC, s: &str, police: HFONT) -> i32 {
    unsafe {
        let old = SelectObject(dc, police);
        let v: Vec<u16> = s.encode_utf16().collect();
        let mut t = SIZE { cx: 0, cy: 0 };
        GetTextExtentPoint32W(dc, v.as_ptr(), v.len() as i32, &mut t);
        SelectObject(dc, old);
        t.cx
    }
}

/// Texte sur plusieurs lignes (coupe aux mots, « … » s'il deborde).
fn texte_multi(dc: HDC, s: &str, r: RECT, police: HFONT, couleur: u32) {
    unsafe {
        let old = SelectObject(dc, police);
        SetTextColor(dc, rgb(couleur));
        SetBkMode(dc, TRANSPARENT as i32);
        let mut r = r;
        let v: Vec<u16> = s.encode_utf16().collect();
        DrawTextW(dc, v.as_ptr(), v.len() as i32, &mut r, DT_LEFT | DT_WORDBREAK | DT_END_ELLIPSIS | DT_EDITCONTROL | DT_NOPREFIX);
        SelectObject(dc, old);
    }
}

/// Touches d'un raccourci, chacune dans sa case, alignees a droite de `droite`.
#[allow(clippy::too_many_arguments)]
fn dessiner_touches(g: *mut c_void, dc: HDC, combinaison: &str, droite: i32, y: i32, haut: i32, police: HFONT, p: &Pal, dpi: i32) {
    let s = |v: i32| v * dpi / 96;
    let groupes = touches(combinaison);
    let mut x = droite;
    for (k, groupe) in groupes.iter().enumerate().rev() {
        for t in groupe.iter().rev() {
            let l = (largeur_texte(dc, t, police) + s(12)).max(s(22));
            let r = rc(x - l, y, x, y + haut);
            arrondi(g, r, s(5) as f32, p.bordure);
            arrondi(g, rc(r.left + 1, r.top + 1, r.right - 1, r.bottom - 1), s(4) as f32, 0xff000000 | p.contenu);
            arrondi(g, rc(r.left + 1, r.top + 1, r.right - 1, r.bottom - 1), s(4) as f32, p.survol);
            texte(dc, t, r, police, p.doux, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            x -= l + s(3);
        }
        if k > 0 {
            let l = largeur_texte(dc, "ou", police) + s(8);
            texte(dc, "ou", rc(x - l, y, x, y + haut), police, p.pale, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            x -= l + s(2);
        }
    }
}

impl App {
    fn s(&self, v: i32) -> i32 { v * self.dpi / 96 }

    fn zone_en(&self, x: i32, y: i32) -> Zone {
        // La derniere zone ajoutee est au-dessus (ex. le bouton retirer sur une ligne).
        self.zones.iter().rev().find(|(r, _)| dans(r, x, y)).map(|z| z.1).unwrap_or(Zone::Rien)
    }

    /// Relit la bibliotheque et ce que le visualiseur a note (positions, dates d'ouverture).
    fn recharger(&mut self) {
        self.biblio = Bibliotheque::lire(&dossier_donnees());
        self.positions = lire_table("positions.txt").into_iter().filter_map(|(k, v)| {
            let mut t = v.split_whitespace();
            let page = t.next()?.parse().ok()?;
            let _zoom = t.next();
            let total = t.next().and_then(|x| x.parse().ok()).unwrap_or(0);
            Some((k, (page, total)))
        }).collect();
        self.ouvertures = lire_table("ouvertures.txt").into_iter().filter_map(|(k, v)| Some((k, v.parse().ok()?))).collect();
        if self.choisi.as_ref().is_some_and(|c| !c.is_file()) { self.choisi = None; }
        // Les couvertures qui manquaient sont peut-etre pretes.
        self.vignettes.retain(|_, v| v.is_some());
        self.livres.clear();
    }

    fn livre(&mut self, f: &Path) -> &(Fiche, bool) {
        self.livres.entry(f.to_path_buf()).or_insert_with(|| {
            (Fiche::decoder(&fs::read_to_string(chemin_fiche(&dossier_donnees(), f)).unwrap_or_default()), en_ligne(f))
        })
    }
    fn titre(&mut self, f: &Path) -> String {
        self.livre(f).0.get("Titre").map(str::to_string).unwrap_or_else(|| nom_doc(f))
    }

    /// Tous les PDF de la bibliotheque (dossiers suivis puis fichiers), sans doublon.
    fn documents(&self) -> Vec<PathBuf> {
        let mut v: Vec<PathBuf> = Vec::new();
        for d in &self.biblio.dossiers {
            for f in &d.fichiers { if !v.contains(f) { v.push(f.clone()); } }
        }
        for f in &self.biblio.fichiers { if !v.contains(f) { v.push(f.clone()); } }
        v
    }

    /// (page lue, 0-based ; nombre de pages) d'apres le visualiseur ; (0, 0) si jamais ouvert.
    fn progres(&self, f: &Path) -> (usize, usize) {
        self.positions.get(f.to_string_lossy().as_ref()).copied().unwrap_or((0, 0))
    }
    fn ouverture(&self, f: &Path) -> u64 {
        self.ouvertures.get(f.to_string_lossy().as_ref()).copied().unwrap_or(0)
    }

    /// Couverture chargee a la largeur d'affichage (GDI+, lissage de qualite), gardee en cache.
    fn vignette(&mut self, f: &Path, largeur: i32) -> Option<*mut c_void> {
        let cle = (f.to_path_buf(), largeur);
        if let Some(v) = self.vignettes.get(&cle) { return v.map(|x| x as *mut c_void); }
        let fic = fichier_couverture(f);
        let mut res = None;
        if fic.is_file() {
            unsafe {
                let mut img = nul();
                if GdipCreateBitmapFromFile(w(&fic.to_string_lossy()).as_ptr(), &mut img) == 0 && !img.is_null() {
                    let (mut iw, mut ih) = (0u32, 0u32);
                    GdipGetImageWidth(img, &mut iw);
                    GdipGetImageHeight(img, &mut ih);
                    if iw > 0 && ih > 0 {
                        let tw = largeur.max(16);
                        let th = ((tw as i64 * ih as i64) / iw as i64).max(1) as i32;
                        let mut bmp = nul();
                        if GdipCreateBitmapFromScan0(tw, th, 0, 0xE200B, nul(), &mut bmp) == 0 && !bmp.is_null() {
                            let mut g2 = nul();
                            GdipGetImageGraphicsContext(bmp, &mut g2);
                            GdipSetInterpolationMode(g2, 7);
                            GdipSetPixelOffsetMode(g2, 4);
                            GdipDrawImageRectI(g2, img, 0, 0, tw, th);
                            GdipDeleteGraphics(g2);
                            res = Some(bmp as usize);
                        }
                    }
                    GdipDisposeImage(img);
                }
            }
        }
        self.vignettes.insert(cle, res);
        res.map(|x| x as *mut c_void)
    }

    /// Couverture dans un rectangle arrondi (la page remplit la largeur, le bas est coupe) ;
    /// sans couverture, une page grise avec l'icone. `clip` : zone de dessin a retablir.
    #[allow(clippy::too_many_arguments)]
    fn dessiner_couverture(&mut self, g: *mut c_void, dc: HDC, f: &Path, r: RECT, rayon: f32, p: &Pal, clip: RECT, f_mini: HFONT) {
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let l = r.right - r.left;
        match self.vignette(f, l) {
            Some(img) => unsafe {
                let (mut iw, mut ih) = (0u32, 0u32);
                GdipGetImageWidth(img, &mut iw);
                GdipGetImageHeight(img, &mut ih);
                let _ = (iw, ih, clip);
                // La couverture remplit un chemin arrondi avec un pinceau-texture : GDI+ lisse
                // alors les coins (une zone de decoupe, elle, donne des coins en escalier).
                let chemin = chemin_arrondi(r, rayon);
                let mut b = nul();
                GdipCreateSolidFill(0xffffffff, &mut b);
                GdipFillPath(g, b, chemin);
                GdipDeleteBrush(b);
                let mut t = nul();
                if GdipCreateTexture(img, 4, &mut t) == 0 && !t.is_null() {
                    GdipTranslateTextureTransform(t, r.left as f32, r.top as f32, 0);
                    GdipFillPath(g, t, chemin);
                    GdipDeleteBrush(t);
                }
                GdipDeletePath(chemin);
            },
            None => {
                arrondi(g, r, rayon, p.survol);
                let t = s(30);
                let ico = if self.livre(f).1 { "nuage" } else { "fichier" };
                icone(dc, ico, (r.left + r.right - t) / 2, (r.top + r.bottom - t) / 2 - s(8), t, p.pale);
                let nom = nom_doc(f);
                texte(dc, &nom, rc(r.left + s(8), (r.top + r.bottom) / 2 + s(14), r.right - s(8), (r.top + r.bottom) / 2 + s(32)), f_mini, p.pale, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
            }
        }
    }
    fn peindre(&mut self, dc: HDC, cl: RECT) {
        let p = palette(self.sombre);
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let haut = s(40);
        let maintenant = std::time::Instant::now();
        self.anim.actives = self.reglages.animations;
        self.anim.nouvelle_trame();
        let t_barre = self.anim.vers("barre", self.barre as i32 as f32, self.barre as i32 as f32, 220, maintenant);
        let larg = s(240);
        self.zones.clear();
        let mut g = nul();
        unsafe {
            GdipCreateFromHDC(dc, &mut g);
            GdipSetSmoothingMode(g, 4);
            GdipSetPixelOffsetMode(g, 4);
            GdipSetInterpolationMode(g, 7);
        }
        let argb = opaque;
        let accent = if self.sombre { 0xffd6a9c8 } else { 0xff4a2f44u32 };
        let f_norm = police(s(13), false);
        let f_gras = police(s(13), true);
        let f_petit = police(s(12), false);
        let f_petit_gras = police(s(12), true);
        let f_mini = police(s(11), false);
        let f_titre = police(s(18), true);
        let f_aide = police(s(16), true);
        let f_grand = police(s(19), true);
        let f_stat = police(s(15), true);
        let survol = self.survol;

        // Fond teinte de la fenetre ; le contenu flotte dessus dans une carte arrondie
        // (mise en page identique au visualiseur pour un passage sans saut).
        plein(dc, cl, p.laterale);
        let marge = s(MARGES[self.reglages.marge].1 as i32);
        if let (c1, Some(c2)) = self.reglages.cadre(self.sombre) {
            let (x1, y1, x2, y2) = points_degrade(self.reglages.direction, cl.right as f32, cl.bottom as f32);
            unsafe {
                let mut b = nul();
                GdipCreateLineBrush(&PointF { x: x1, y: y1 }, &PointF { x: x2, y: y2 }, 0xff000000 | c1, 0xff000000 | c2, 3, &mut b);
                GdipFillRectangle(g, b, 0.0, 0.0, cl.right as f32, cl.bottom as f32);
                GdipDeleteBrush(b);
            }
        }
        let cle = (self.reglages.force_grain(), self.reglages.type_grain, self.sombre);
        if self.grain.map(|g| g.0) != Some(cle) {
            if let Some((_, vieux)) = self.grain.take() { unsafe { DeleteDC(vieux); } }
            if let Some(dc) = unsafe { dc_grain(&self.reglages, self.sombre) } { self.grain = Some((cle, dc)); }
        }
        if let Some((_, gdc)) = self.grain {
            let t = s(128);
            let bf = BLENDFUNCTION { BlendOp: 0, BlendFlags: 0, SourceConstantAlpha: 255, AlphaFormat: 1 };
            let mut y = 0;
            while y < cl.bottom {
                let mut x = 0;
                while x < cl.right {
                    unsafe { AlphaBlend(dc, x, y, t, t, gdc, 0, 0, 128, 128, bf); }
                    x += t;
                }
                y += t;
            }
        }

        // ----- Barre laterale : la bibliotheque, comme dans Quiet -----
        if t_barre > 0. {
            let n = self.biblio.nombre_fichiers();
            let etiquette = if n == 0 { "Bibliothèque".to_string() } else { format!("Bibliothèque · {n}") };
            let bande_bas = haut + marge - s(4);
            texte(dc, &etiquette, rc(s(16), s(8), larg - s(70), bande_bas - s(5)), f_petit, p.pale, DT_LEFT | DT_BOTTOM | DT_SINGLELINE);
            for (k, (z, ico)) in [(Zone::AjouterFichiers, "fichier-plus"), (Zone::AjouterDossier, "dossier-plus")].iter().enumerate() {
                let x = larg - s(8) - s(28) * (2 - k as i32);
                let r = rc(x, bande_bas - s(26), x + s(26), bande_bas);
                if survol == *z { arrondi(g, r, s(6) as f32, p.survol); }
                icone(dc, ico, r.left + s(4), r.top + s(4), s(18), p.texte);
                self.zones.push((r, *z));
            }
            let haut_liste = haut + marge + s(2);
            let bas_liste = cl.bottom - s(if self.maj.is_some() { 88 } else { 50 });
            self.zone_barre = rc(0, haut_liste, larg, bas_liste);
            self.lignes = self.biblio.lignes();
            let mut pos = Vec::with_capacity(self.lignes.len());
            let mut y = if self.biblio.est_vide() { s(44) } else { 0 };
            for (i, l) in self.lignes.iter().enumerate() {
                match l {
                    Ligne::Dossier(_) if i > 0 => y += s(6),
                    Ligne::Fichier(_) if i > 0 && !matches!(self.lignes[i - 1], Ligne::Fichier(_)) => y += s(8),
                    _ => {}
                }
                pos.push(y);
                y += s(31);
            }
            let total = y + s(8);
            let max = (total - (bas_liste - haut_liste)).max(0);
            if self.defil_barre != self.defil_barre.clamp(0, max) { self.elan_barre = 0; }
            self.defil_barre = self.defil_barre.clamp(0, max);
            let base = haut_liste - self.defil_barre;
            unsafe {
                IntersectClipRect(dc, 0, haut_liste, larg, bas_liste);
                GdipSetClipRectI(g, 0, haut_liste, larg, bas_liste - haut_liste, 0);
            }
            let visible = |r: &RECT| r.bottom > haut_liste && r.top < bas_liste;
            let couper = |r: RECT| rc(r.left, r.top.max(haut_liste), r.right, r.bottom.min(bas_liste));
            if self.biblio.est_vide() {
                texte_multi(dc, "Ajoutez des PDF ou un dossier : ils resteront listés ici.", rc(s(16), base + s(4), larg - s(12), base + s(44)), f_petit, p.pale);
            }
            for i in 0..self.lignes.len() {
                let r = rc(s(8), base + pos[i], larg - s(8), base + pos[i] + s(30));
                if !visible(&r) { continue; }
                let l = self.lignes[i].clone();
                let actif = survol == Zone::Ligne(i) || survol == Zone::Retirer(i);
                if actif { arrondi(g, r, s(8) as f32, p.survol); }
                let retirable = !matches!(l, Ligne::DansDossier(..));
                let droite = if actif && retirable { r.right - s(30) } else { r.right - s(8) };
                match &l {
                    Ligne::Dossier(k) => {
                        let d = &self.biblio.dossiers[*k];
                        let nom = nom_affiche(&d.chemin);
                        let lt = largeur_texte(dc, &nom, f_gras).min(droite - r.left - s(34));
                        texte(dc, &nom, rc(r.left + s(8), r.top, r.left + s(8) + lt + 1, r.bottom), f_gras, p.texte, DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS);
                        icone(dc, if d.ouvert { "chevron-b" } else { "chevron-d" }, r.left + s(8) + lt, r.top + s(6), s(18), p.doux);
                    }
                    _ => {
                        let f = self.biblio.chemin_ligne(&l).unwrap_or_default();
                        icone(dc, "fichier", r.left + s(7), r.top + s(6), s(18), p.texte);
                        texte(dc, &nom_doc(&f), rc(r.left + s(32), r.top, droite, r.bottom), f_norm, p.texte, DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS);
                    }
                }
                self.zones.push((couper(r), Zone::Ligne(i)));
                if actif && retirable {
                    let x = rc(r.right - s(26), r.top + s(5), r.right - s(6), r.top + s(25));
                    if survol == Zone::Retirer(i) { arrondi(g, x, s(5) as f32, p.actif); }
                    icone(dc, "croix", x.left + s(1), x.top + s(1), s(18), p.doux);
                    self.zones.push((couper(x), Zone::Retirer(i)));
                }
            }
            unsafe {
                SelectClipRgn(dc, nul());
                GdipResetClip(g);
            }

            let r = rc(s(8), cl.bottom - s(40), larg - s(8), cl.bottom - s(8));
            let sv = survol == Zone::Reglages;
            if sv { arrondi(g, r, s(8) as f32, p.survol); }
            icone(dc, "reglages", r.left + s(7), r.top + s(7), s(18), p.texte);
            texte(dc, "Paramètres", rc(r.left + s(32), r.top, r.right - s(50), r.bottom), f_norm, if sv { p.texte } else { p.doux }, DT_LEFT | DT_VCENTER);
            texte(dc, "Ctrl+,", rc(r.right - s(56), r.top, r.right - s(8), r.bottom), f_mini, p.pale, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            self.zones.push((r, Zone::Reglages));
            if let Some(m) = &self.maj {
                let r = rc(s(8), cl.bottom - s(78), larg - s(8), cl.bottom - s(46));
                let accent = if self.sombre { 0xd6a9c8 } else { 0x4a2f44u32 };
                let a = if survol == Zone::Maj { 0x2b000000 } else { 0x1a000000 };
                arrondi(g, r, s(8) as f32, a | accent);
                icone(dc, "maj", r.left + s(7), r.top + s(7), s(18), accent);
                texte(dc, m, rc(r.left + s(32), r.top, r.right - s(8), r.bottom), f_norm, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                self.zones.push((r, Zone::Maj));
            }

        }
        // ----- Carte de contenu : ombre douce, bord fin, coins arrondis -----
        // La carte glisse par-dessus la barre laterale quand on la masque.
        let carte = rc(marge + ((larg - marge) as f32 * t_barre) as i32, marge, cl.right - marge, cl.bottom - marge);
        let rayon = if marge == 0 { 0.0 } else { s(10) as f32 };
        if marge > 0 {
            arrondi(g, rc(carte.left - 1, carte.top, carte.right + 1, carte.bottom + s(2)), rayon + 1.0, 0x08000000);
            arrondi(g, rc(carte.left, carte.top, carte.right, carte.bottom + 1), rayon, 0x0c000000);
        }
        arrondi(g, carte, rayon, p.bordure);
        arrondi(g, rc(carte.left + 1, carte.top + 1, carte.right - 1, carte.bottom - 1), rayon - 1.0, argb(p.contenu));
        let x0 = carte.left + 1;
        let y0 = carte.top + 1;

        // ----- Barre du haut de la carte -----
        let b = rc(x0 + s(8), y0 + s(6), x0 + s(36), y0 + s(34));
        if survol == Zone::Bascule { arrondi(g, b, s(7) as f32, p.survol); }
        icone(dc, "barre", b.left + s(5), b.top + s(5), s(18), p.texte);
        self.zones.push((b, Zone::Bascule));
        texte(dc, "Yorg", rc(b.right + s(8), y0, carte.right - s(140), y0 + haut), f_gras, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        arrondi(g, rc(x0, y0 + haut, carte.right - 1, y0 + haut + 1), 0.0, p.bordure);

        // Des documents attendent dans le lecteur : on y retourne d'un clic.
        if self.ouverts > 0 {
            let mot = "Retour à la lecture";
            let l = largeur_texte(dc, mot, f_gras) + s(28);
            let x = carte.right - 1 - s(6) - 3 * s(40) - 2 * s(2) - s(14);
            let r = rc(x - l, y0 + (haut - s(28)) / 2, x, y0 + (haut + s(28)) / 2);
            arrondi(g, r, s(14) as f32, if survol == Zone::Reprendre { 0xe0000000 | p.texte } else { argb(p.texte) });
            texte(dc, mot, r, f_gras, p.contenu, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            self.zones.push((r, Zone::Reprendre));
        }

        let maxi = unsafe { IsZoomed(self.hwnd) } != 0;
        let boutons = [(Zone::Min, "fen-min"), (Zone::Max, if maxi { "fen-rest" } else { "fen-max" }), (Zone::Fermer, "fen-fermer")];
        let (bw, bh) = (s(40), s(28));
        let by = y0 + (haut - bh) / 2;
        let droite = carte.right - 1 - s(6);
        for (k, (z, nom)) in boutons.iter().enumerate() {
            let gauche = droite - bw * (3 - k as i32) - s(2) * (2 - k as i32);
            let r = rc(gauche, by, gauche + bw, by + bh);
            let mut c = p.texte;
            if survol == *z {
                if *z == Zone::Fermer { arrondi(g, r, s(7) as f32, 0xffe81123); c = 0xffffff; } else { arrondi(g, r, s(7) as f32, p.survol); }
            }
            icone(dc, nom, r.left + (bw - s(18)) / 2, r.top + (bh - s(18)) / 2, s(18), c);
            self.zones.push((r, *z));
        }

        let corps = rc(x0, y0 + haut + 1, carte.right - 1, carte.bottom - 1);
        self.tuiles.clear();
        if self.biblio.est_vide() {
            // ----- Bibliotheque vide -----
            let cx = (x0 + carte.right) / 2;
            let cy = (y0 + haut + carte.bottom) / 2 - s(40);
            icone(dc, "fichier", cx - s(20), cy - s(70), s(40), p.pale);
            texte(dc, "Votre bibliothèque est vide", rc(x0, cy - s(20), carte.right, cy + s(10)), f_titre, p.texte, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            texte(dc, "Ajoutez des PDF ou un dossier, ou glissez-les dans cette fenêtre.", rc(x0, cy + s(12), carte.right, cy + s(34)), f_norm, p.doux, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
            let bw = s(190);
            let b = rc(cx - bw / 2, cy + s(50), cx + bw / 2, cy + s(84));
            arrondi(g, b, s(17) as f32, if survol == Zone::OuvrirCentre { 0xe0000000 | p.texte } else { argb(p.texte) });
            icone(dc, "fichier-plus", b.left + s(17), b.top + s(8), s(18), p.contenu);
            texte(dc, "Ajouter des fichiers", rc(b.left + s(42), b.top, b.right - s(10), b.bottom), f_gras, p.contenu, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            self.zones.push((b, Zone::OuvrirCentre));
            texte(dc, "Ctrl+O des fichiers, Ctrl+Maj+O un dossier, F1 les raccourcis", rc(x0, cy + s(98), carte.right, cy + s(118)), f_petit, p.pale, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        } else {
            // ----- Grille de couvertures (facon Heronite) : En cours, A lire, Termines -----
            let docs = self.documents();
            let choisi = self.choisi.clone().filter(|c| docs.contains(c));
            let pw = s(340).min((corps.right - corps.left) / 2);
            // Le panneau glisse depuis le bord ; les couvertures lui font place.
            let t_det = self.anim.vers("details", choisi.is_some() as i32 as f32, choisi.is_some() as i32 as f32, 240, maintenant);
            if choisi.is_some() { self.quitte = choisi.clone(); } else if t_det == 0. { self.quitte = None; }
            let glisse = ((pw + s(24)) as f32 * (1. - t_det)) as i32;
            let panneau = (t_det > 0.).then(|| rc(corps.right - s(12) - pw + glisse, corps.top + s(12), corps.right - s(12) + glisse, corps.bottom - s(12)));
            let gauche = corps.left + s(28);
            let droite_g = if choisi.is_some() { corps.right - s(24) - pw } else { corps.right - s(20) };
            let (tw, th, cap, gap) = (s(132), s(176), s(46), s(22));
            let cols = ((droite_g - gauche + gap) / (tw + gap)).max(1);
            let mut groupes: [Vec<PathBuf>; 3] = Default::default();
            for f in docs {
                let (pg, tot) = self.progres(&f);
                let k = if tot > 0 && pg + 1 >= tot { 2 } else if pg > 0 { 0 } else { 1 };
                groupes[k].push(f);
            }
            groupes[0].sort_by_key(|f| std::cmp::Reverse(self.ouverture(f)));
            let nuages: Vec<PathBuf> = groupes.iter().flatten().filter(|f| self.livre(f).1).cloned().collect();
            let bandeau = if nuages.is_empty() { 0 } else { s(58) };
            let mut hauteur = s(20) + bandeau;
            for gr in &groupes {
                if gr.is_empty() { continue; }
                let rangs = (gr.len() as i32 + cols - 1) / cols;
                hauteur += s(36) + rangs * (th + cap + gap) + s(6);
            }
            let max = (hauteur - (corps.bottom - corps.top)).max(0);
            if self.defil_grille != self.defil_grille.clamp(0, max) { self.elan_grille = 0; }
            self.defil_grille = self.defil_grille.clamp(0, max);
            let clip = rc(corps.left, corps.top, panneau.map(|p| p.left - s(4)).unwrap_or(corps.right), corps.bottom);
            unsafe {
                IntersectClipRect(dc, clip.left, clip.top, clip.right, clip.bottom);
                GdipSetClipRectI(g, clip.left, clip.top, clip.right - clip.left, clip.bottom - clip.top, 0);
            }
            let noms = ["En cours", "À lire", "Terminés"];
            let teintes = [0xffe8734au32, 0xffa0a3a8, 0xff4caf50];
            let haut_grille = corps.top - self.defil_grille;
            let mut y = corps.top + s(20) - self.defil_grille;
            if bandeau > 0 {
                let b = rc(gauche, y, droite_g - s(8), y + s(42));
                arrondi(g, b, s(10) as f32, p.survol);
                icone(dc, "nuage", b.left + s(12), b.top + s(12), s(18), p.texte);
                let octets: u64 = nuages.iter().filter_map(|f| fs::metadata(f).ok()).map(|m| m.len()).sum();
                let n = nuages.len();
                let (quoi, action) = match self.nuage {
                    Nuage::Repos => (if n > 1 { format!("{n} livres sont en ligne, pas sur ce PC ({})", taille_lisible(octets)) } else { format!("1 livre est en ligne, pas sur ce PC ({})", taille_lisible(octets)) }, "Télécharger"),
                    Nuage::Demarrage => (format!("{} démarre. Cela peut prendre quelques minutes, le téléchargement suivra tout seul.", self.service), ""),
                    Nuage::EnCours => (format!("Téléchargement : encore {n} ({})", taille_lisible(octets)), ""),
                    Nuage::Erreur => (format!("{} ne répond pas. Vérifiez votre connexion, puis réessayez.", self.service), "Réessayer"),
                };
                let fin = if !action.is_empty() {
                    let la = largeur_texte(dc, action, f_gras) + s(28);
                    let r = rc(b.right - s(8) - la, b.top + s(7), b.right - s(8), b.bottom - s(7));
                    arrondi(g, r, s(14) as f32, if survol == Zone::Nuage { 0xe0000000 | p.texte } else { argb(p.texte) });
                    texte(dc, action, r, f_gras, p.contenu, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                    self.zones.push((rc(r.left, r.top.max(clip.top), r.right, r.bottom.min(clip.bottom)), Zone::Nuage));
                    r.left - s(10)
                } else {
                    let r = rc(b.right - s(8) - s(112), b.top + s(7), b.right - s(8), b.bottom - s(7));
                    let t = avancement_total();
                    bouton_progres(g, dc, r, t, &format!("{} %", (t * 100.) as i32), f_gras, &p, clip);
                    r.left - s(10)
                };
                texte(dc, &quoi, rc(b.left + s(40), b.top, fin, b.bottom), f_norm, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                y += bandeau;
            }
            for (gi, gr) in groupes.iter().enumerate() {
                if gr.is_empty() { continue; }
                let yg = (y - haut_grille) as f32;
                let yt = haut_grille + self.anim.vers(&format!("g{gi}"), yg, yg, 260, maintenant).round() as i32;
                // En-tete : point de couleur, nom du groupe et pastille avec le nombre.
                arrondi(g, rc(gauche, yt + s(11), gauche + s(7), yt + s(18)), s(4) as f32, teintes[gi]);
                let lt = largeur_texte(dc, noms[gi], f_gras);
                texte(dc, noms[gi], rc(gauche + s(14), yt, gauche + s(16) + lt, yt + s(28)), f_gras, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                let nb = gr.len().to_string();
                let ln = largeur_texte(dc, &nb, f_mini) + s(12);
                let pb = rc(gauche + s(22) + lt, yt + s(6), gauche + s(22) + lt + ln, yt + s(22));
                arrondi(g, pb, s(5) as f32, p.actif);
                texte(dc, &nb, pb, f_mini, p.doux, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
                y += s(36);
                for (k, f) in gr.iter().enumerate() {
                    let (c, l) = (k as i32 % cols, k as i32 / cols);
                    // Quand la grille change de forme, chaque couverture rejoint sa nouvelle place.
                    let nom = f.to_string_lossy();
                    let (vx, vy) = ((c * (tw + gap)) as f32, (y - haut_grille + l * (th + cap + gap)) as f32);
                    let x = gauche + self.anim.vers(&format!("x{nom}"), vx, vx, 260, maintenant).round() as i32;
                    let ty = haut_grille + self.anim.vers(&format!("y{nom}"), vy, vy, 260, maintenant).round() as i32;
                    let idx = self.tuiles.len();
                    self.tuiles.push(f.clone());
                    if ty + th + cap < clip.top || ty > clip.bottom { continue; }
                    let ici = choisi.as_ref() == Some(f);
                    let sv = survol == Zone::Tuile(idx);
                    // Sous la souris, la couverture se souleve un peu.
                    let leve = self.anim.vers(&format!("s{nom}"), (sv && !ici) as i32 as f32, 0., 140, maintenant);
                    let bas = ty;
                    let ty = ty - (s(4) as f32 * leve).round() as i32;
                    let couv = rc(x, ty, x + tw, ty + th);
                    if ici {
                        arrondi(g, rc(x - s(4), ty - s(4), x + tw + s(4), ty + th + s(4)), s(12) as f32, accent);
                        arrondi(g, rc(x - s(2), ty - s(2), x + tw + s(2), ty + th + s(2)), s(10) as f32, argb(p.contenu));
                    } else {
                        arrondi(g, rc(x - 1, ty, x + tw + 1, bas + th + s(3)), s(9) as f32, ((0x16 as f32 + 0x20 as f32 * leve) as u32) << 24);
                    }
                    self.dessiner_couverture(g, dc, f, couv, s(8) as f32, &p, clip, f_mini);
                    arrondi_contour(g, couv, s(8) as f32, p.bordure);
                    let (pg, tot) = self.progres(f);
                    if gi == 0 && tot > 0 {
                        let piste = rc(x + s(8), ty + th - s(12), x + tw - s(8), ty + th - s(8));
                        arrondi(g, piste, s(2) as f32, 0x66000000);
                        let l = ((piste.right - piste.left) as usize * (pg + 1) / tot) as i32;
                        arrondi(g, rc(piste.left, piste.top, piste.left + l.max(s(4)), piste.bottom), s(2) as f32, accent);
                    }
                    let titre = self.titre(f);
                    let (fiche, nuage) = self.livre(f).clone();
                    texte(dc, &titre, rc(x, bas + th + s(7), x + tw, bas + th + s(25)), if sv || ici { f_gras } else { f_norm }, p.texte, DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS | DT_SINGLELINE);
                    let meta = match gi { 0 if tot > 0 => format!("{} % lu", (pg + 1) * 100 / tot), 0 => format!("Page {}", pg + 1), 2 => "Terminé".to_string(), _ if nuage => "En ligne".to_string(), _ => fiche.get("Auteur").unwrap_or("Pas encore ouvert").to_string() };
                    texte(dc, &meta, rc(x, bas + th + s(25), x + tw, bas + th + s(42)), f_petit, p.pale, DT_LEFT | DT_VCENTER | DT_END_ELLIPSIS | DT_SINGLELINE);
                    let zone = rc(x, bas.max(clip.top), x + tw, (bas + th + cap).min(clip.bottom));
                    self.zones.push((zone, Zone::Tuile(idx)));
                }
                let rangs = (gr.len() as i32 + cols - 1) / cols;
                y += rangs * (th + cap + gap) + s(6);
            }
            unsafe {
                SelectClipRgn(dc, nul());
                GdipResetClip(g);
            }
            if let (Some(pn), Some(f)) = (panneau, self.quitte.clone()) {
                self.dessiner_details(g, dc, pn, &f, &p, [f_norm, f_gras, f_petit, f_mini, f_grand, f_stat]);
            }
        }
        // ----- Aide : tous les raccourcis, ranges par theme sur deux colonnes -----
        if self.aide {
            arrondi(g, cl, 0.0, 0x26000000);
            self.zones.push((cl, Zone::AideFond));
            let hauteur_groupe = |k: usize| s(26) + RACCOURCIS[k].1.len() as i32 * s(30) + s(16);
            let colonnes: [&[usize]; 2] = [&[0, 2], &[1, 3, 4]];
            let hc = colonnes.iter().map(|c| c.iter().map(|&k| hauteur_groupe(k)).sum::<i32>()).max().unwrap_or(0);
            let pw = s(880).min(cl.right - s(40));
            let ph = (s(72) + hc).min(cl.bottom - s(40));
            let r = rc((cl.right - pw) / 2, (cl.bottom - ph) / 2, (cl.right + pw) / 2, (cl.bottom + ph) / 2);
            arrondi(g, rc(r.left - 1, r.top - 1, r.right + 1, r.bottom + s(3)), s(15) as f32, 0x22000000);
            arrondi(g, r, s(14) as f32, p.bordure);
            arrondi(g, rc(r.left + 1, r.top + 1, r.right - 1, r.bottom - 1), s(13) as f32, argb(p.contenu));
            self.zones.push((r, Zone::AidePanneau));
            texte(dc, "Raccourcis clavier", rc(r.left + s(24), r.top + s(18), r.right - s(24), r.top + s(44)), f_aide, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            texte(dc, "Échap pour fermer", rc(r.left + s(24), r.top + s(18), r.right - s(24), r.top + s(44)), f_petit, p.pale, DT_RIGHT | DT_VCENTER | DT_SINGLELINE);
            let cw = (pw - s(48) - s(40)) / 2;
            unsafe { IntersectClipRect(dc, r.left, r.top, r.right, r.bottom - s(8)); }
            for (ci, col) in colonnes.iter().enumerate() {
                let xl = r.left + s(24) + ci as i32 * (cw + s(40));
                let mut y = r.top + s(60);
                for &k in col.iter() {
                    let (nom, liste) = RACCOURCIS[k];
                    texte(dc, nom, rc(xl, y, xl + cw, y + s(22)), f_petit_gras, p.pale, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
                    y += s(26);
                    for (touche, action) in liste.iter() {
                        texte(dc, action, rc(xl, y, xl + cw - s(150), y + s(26)), f_norm, p.doux, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
                        dessiner_touches(g, dc, touche, xl + cw, y + s(2), s(22), f_mini, &p, self.dpi);
                        y += s(30);
                    }
                    y += s(16);
                }
            }
            unsafe { SelectClipRgn(dc, nul()); }
        }

        unsafe {
            GdipDeleteGraphics(g);
            for f in [f_norm, f_gras, f_petit, f_petit_gras, f_mini, f_titre, f_aide, f_grand, f_stat] { DeleteObject(f); }
        }
    }
    /// Panneau de details du document choisi (comme celui de Heronite) : bandeau teinte,
    /// couverture, titre, bouton Ouvrir, chiffres de lecture et details.
    fn dessiner_details(&mut self, g: *mut c_void, dc: HDC, pn: RECT, f: &Path, p: &Pal, polices: [HFONT; 6]) {
        let [f_norm, f_gras, f_petit, f_mini, f_grand, f_stat] = polices;
        let dpi = self.dpi;
        let s = move |v: i32| v * dpi / 96;
        let survol = self.survol;
        let argb = opaque;
        arrondi(g, rc(pn.left - 1, pn.top, pn.right + 1, pn.bottom + s(4)), s(14) as f32, 0x1a000000);
        arrondi(g, pn, s(13) as f32, p.bordure);
        let int = rc(pn.left + 1, pn.top + 1, pn.right - 1, pn.bottom - 1);
        arrondi(g, int, s(12) as f32, argb(p.contenu));
        self.zones.push((pn, Zone::DetailPanneau));
        unsafe { IntersectClipRect(dc, int.left, int.top, int.right, int.bottom); }
        // Bandeau du haut, teinte du cadre (la couverture vient le chevaucher).
        unsafe {
            let chemin = chemin_arrondi(int, s(12) as f32);
            GdipSetClipPath(g, chemin, 0);
            GdipDeletePath(chemin);
        }
        arrondi(g, rc(int.left, int.top, int.right, int.top + s(92)), 0.0, argb(p.laterale));
        unsafe { GdipResetClip(g); }
        let x = rc(pn.right - s(44), pn.top + s(10), pn.right - s(12), pn.top + s(42));
        arrondi(g, x, s(16) as f32, if survol == Zone::DetailFermer { 0x40000000 } else { 0x26000000 });
        icone(dc, "croix", x.left + s(7), x.top + s(7), s(18), 0xffffff);
        self.zones.push((x, Zone::DetailFermer));

        let pad = s(18);
        let couv = rc(pn.left + pad, pn.top + s(36), pn.left + pad + s(96), pn.top + s(36) + s(128));
        arrondi(g, rc(couv.left - 1, couv.top + s(1), couv.right + 1, couv.bottom + s(4)), s(8) as f32, 0x26000000);
        self.dessiner_couverture(g, dc, f, couv, s(7) as f32, p, pn, f_mini);
        unsafe { GdipResetClip(g); }
        arrondi_contour(g, couv, s(7) as f32, p.bordure);
        let tx = couv.right + s(14);
        let (pg, tot) = self.progres(f);
        let taille = fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        let titre = self.titre(f);
        let (fiche, nuage) = self.livre(f).clone();
        texte_multi(dc, &titre, rc(tx, pn.top + s(100), pn.right - pad, couv.bottom - s(18)), f_grand, p.texte);
        let meta = if tot > 0 { format!("{} pages · {}", tot, taille_lisible(taille)) } else { taille_lisible(taille) };
        texte(dc, &meta, rc(tx, couv.bottom - s(18), pn.right - pad, couv.bottom), f_petit, p.doux, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        let mut y = couv.bottom + s(18);
        let b = rc(pn.left + pad, y, pn.right - pad, y + s(42));
        if let Some(part) = avancement(f).filter(|_| nuage) {
            let mot = if self.nuage == Nuage::Demarrage { format!("{} démarre…", self.service) } else if part > 0. { format!("Téléchargement {} %", (part * 100.) as i32) } else if COURANT.lock().unwrap().as_deref() == Some(f) { "Téléchargement…".to_string() } else { "En attente…".to_string() };
            bouton_progres(g, dc, b, part, &mot, f_gras, p, pn);
        } else {
            arrondi(g, b, s(21) as f32, if survol == Zone::DetailOuvrir { 0xe0000000 | p.texte } else { argb(p.texte) });
            let libelle = if nuage { "Télécharger et ouvrir" } else if pg > 0 && (tot == 0 || pg + 1 < tot) { "Continuer la lecture" } else { "Ouvrir" };
            texte(dc, libelle, b, f_gras, p.contenu, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        }
        self.zones.push((b, Zone::DetailOuvrir));
        y += s(56);

        let ecart = s(8);
        let sw = (pn.right - pn.left - 2 * pad - 2 * ecart) / 3;
        let lu = format!("{} %", ((pg + 1) * 100).checked_div(tot).unwrap_or(0));
        let page = if tot > 0 { format!("{} / {}", pg + 1, tot) } else { "Début".to_string() };
        let ouvert = match self.ouverture(f) { 0 => "Jamais".to_string(), t => depuis(t) };
        for (k, (titre, val)) in [("Lu", lu), ("Page", page), ("Ouvert", ouvert)].iter().enumerate() {
            let xs = pn.left + pad + k as i32 * (sw + ecart);
            let r = rc(xs, y, xs + sw, y + s(58));
            arrondi(g, r, s(10) as f32, p.bordure);
            arrondi(g, rc(r.left + 1, r.top + 1, r.right - 1, r.bottom - 1), s(9) as f32, argb(p.contenu));
            texte(dc, titre, rc(r.left + s(10), r.top + s(8), r.right - s(6), r.top + s(24)), f_mini, p.doux, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            texte(dc, val, rc(r.left + s(10), r.top + s(26), r.right - s(6), r.bottom - s(8)), if k == 2 { f_gras } else { f_stat }, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);
        }
        y += s(74);

        texte(dc, "Détails", rc(pn.left + pad, y, pn.right - pad, y + s(24)), f_gras, p.texte, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
        y += s(30);
        let dossier = f.parent().map(nom_affiche).unwrap_or_default();
        let emplacement = f.parent().map(|d| d.display().to_string()).unwrap_or_default();
        let hl = s(30);
        // Autant d'informations que la hauteur le permet ; la fiche entiere est dans le lecteur (Ctrl+I).
        let place = ((pn.bottom - y - s(56)) / hl).max(3) as usize;
        let mut lignes: Vec<(&str, String)> = ["Auteur", "Éditeur", "Année", "ISBN", "Langue", "Pages", "Sujet", "Mots-clés"].into_iter()
            .filter_map(|n| fiche.get(n).map(|v| (n, v.trim_end_matches(" (page de copyright)").to_string()))).take(place - 3).collect();
        lignes.extend([("Dossier", dossier), ("Taille", taille_lisible(taille)), ("Emplacement", emplacement)]);
        let carte = rc(pn.left + pad, y, pn.right - pad, y + hl * lignes.len() as i32);
        arrondi(g, carte, s(10) as f32, p.bordure);
        arrondi(g, rc(carte.left + 1, carte.top + 1, carte.right - 1, carte.bottom - 1), s(9) as f32, argb(p.contenu));
        for (k, (nom, val)) in lignes.iter().enumerate() {
            let yl = y + k as i32 * hl;
            if k > 0 { arrondi(g, rc(carte.left + s(12), yl, carte.right - s(12), yl + 1), 0.0, p.bordure); }
            texte(dc, nom, rc(carte.left + s(12), yl, carte.left + s(110), yl + hl), f_petit, p.doux, DT_LEFT | DT_VCENTER | DT_SINGLELINE);
            let coupe = if k + 1 == lignes.len() { DT_PATH_ELLIPSIS } else { DT_END_ELLIPSIS };
            texte(dc, val, rc(carte.left + s(92), yl, carte.right - s(12), yl + hl), f_petit, p.texte, DT_RIGHT | DT_VCENTER | DT_SINGLELINE | coupe);
        }
        y = carte.bottom + s(12);
        let b = rc(pn.left + pad, y, pn.right - pad, y + s(32));
        arrondi(g, b, s(8) as f32, p.bordure);
        arrondi(g, rc(b.left + 1, b.top + 1, b.right - 1, b.bottom - 1), s(7) as f32, argb(p.contenu));
        if survol == Zone::DetailExplorer { arrondi(g, rc(b.left + 1, b.top + 1, b.right - 1, b.bottom - 1), s(7) as f32, p.survol); }
        texte(dc, "Afficher dans l'Explorateur", b, f_norm, p.texte, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
        self.zones.push((b, Zone::DetailExplorer));
        unsafe { SelectClipRgn(dc, nul()); }
    }
}

// ---------- Memoire ----------
#[link(name = "kernel32")]
extern "system" { fn K32EmptyWorkingSet(h: HANDLE) -> i32; }
fn liberer_memoire() { unsafe { K32EmptyWorkingSet(GetCurrentProcess()); } }

// ---------- Actions ----------
fn redessiner() { unsafe { InvalidateRect(app().hwnd, nul(), 0); } }

/// Ctrl+O : un ou plusieurs PDF. Un seul s'ouvre aussitot ; plusieurs rejoignent la
/// bibliotheque (le premier est choisi dans la grille).
fn demander_fichier() {
    let mut buf = vec![0u16; 32768];
    let filtre: Vec<u16> = "Documents PDF\0*.pdf\0Tous les fichiers\0*.*\0\0".encode_utf16().collect();
    let titre = w("Ajouter des PDF");
    let mut ofn: OPENFILENAMEW = unsafe { std::mem::zeroed() };
    ofn.lStructSize = std::mem::size_of::<OPENFILENAMEW>() as u32;
    ofn.hwndOwner = app().hwnd;
    ofn.lpstrFilter = filtre.as_ptr();
    ofn.lpstrFile = buf.as_mut_ptr();
    ofn.nMaxFile = buf.len() as u32;
    ofn.lpstrTitle = titre.as_ptr();
    ofn.Flags = OFN_FILEMUSTEXIST | OFN_PATHMUSTEXIST | OFN_EXPLORER | OFN_ALLOWMULTISELECT;
    let ok = unsafe { GetOpenFileNameW(&mut ofn) } != 0;
    liberer_memoire();
    if !ok { return; }
    // Selection multiple : dossier\0fichier1\0fichier2\0\0 ; simple : chemin complet\0\0.
    let morceaux: Vec<String> = buf.split(|&c| c == 0).take_while(|m| !m.is_empty()).map(String::from_utf16_lossy).collect();
    let chemins: Vec<PathBuf> = match morceaux.len() {
        0 => return,
        1 => vec![PathBuf::from(&morceaux[0])],
        _ => morceaux[1..].iter().map(|n| PathBuf::from(&morceaux[0]).join(n)).collect(),
    };
    if chemins.len() == 1 {
        lancer(chemins[0].clone());
        return;
    }
    ajouter_chemins(&chemins);
}

/// Ajoute des fichiers ou des dossiers a la bibliotheque, sans rien ouvrir.
fn ajouter_chemins(chemins: &[PathBuf]) {
    let a = app();
    let mut premier = None;
    for c in chemins {
        if c.is_dir() {
            a.biblio.ajouter_dossier(c);
        } else if est_pdf_chemin(c) {
            a.biblio.ajouter_fichier(c);
            if premier.is_none() { premier = Some(c.clone()); }
        }
    }
    a.biblio.ecrire(&dossier_donnees());
    if premier.is_some() { a.choisi = premier; }
    redessiner();
    demander_couvertures();
}

/// Ctrl+Maj+O : un dossier suivi ; ses PDF apparaissent dans la bibliotheque.
fn demander_dossier() {
    unsafe {
        CoInitializeEx(nul(), 2);
        let titre = w("Choisissez un dossier : ses PDF rejoindront la bibliothèque de Yorg.");
        let mut bi: BROWSEINFOW = std::mem::zeroed();
        bi.hwndOwner = app().hwnd;
        bi.lpszTitle = titre.as_ptr();
        bi.ulFlags = BIF_RETURNONLYFSDIRS | BIF_NEWDIALOGSTYLE;
        let pidl = SHBrowseForFolderW(&bi);
        liberer_memoire();
        if pidl.is_null() { return; }
        let mut buf = [0u16; 1024];
        let ok = SHGetPathFromIDListW(pidl, buf.as_mut_ptr()) != 0;
        CoTaskMemFree(pidl as *const c_void);
        if ok {
            let n = buf.iter().position(|&c| c == 0).unwrap_or(0);
            ajouter_chemins(&[PathBuf::from(String::from_utf16_lossy(&buf[..n]))]);
        }
    }
}

/// Service qui garde un fichier, d'apres son dossier, et son programme s'il est installe.
fn service_nuage(f: &Path) -> (&'static str, Option<PathBuf>) {
    let chemin = f.to_string_lossy().to_lowercase();
    let (nom, places): (&str, &[(&str, &str)]) = if chemin.contains("\\dropbox") {
        ("Dropbox", &[("ProgramFiles(x86)", r"Dropbox\Client\Dropbox.exe"), ("ProgramFiles", r"Dropbox\Client\Dropbox.exe"), ("LOCALAPPDATA", r"Dropbox\Client\Dropbox.exe"), ("APPDATA", r"Dropbox\bin\Dropbox.exe")])
    } else if chemin.contains("\\onedrive") {
        ("OneDrive", &[("LOCALAPPDATA", r"Microsoft\OneDrive\OneDrive.exe"), ("ProgramFiles", r"Microsoft OneDrive\OneDrive.exe")])
    } else {
        ("Le service en ligne", &[])
    };
    (nom, places.iter().filter_map(|(v, p)| Some(PathBuf::from(std::env::var_os(v)?).join(p))).find(|p| p.is_file()))
}

// Telechargement en cours, partage entre le fil qui telecharge et la fenetre.
static ATTENTE: Mutex<VecDeque<PathBuf>> = Mutex::new(VecDeque::new());
static COURANT: Mutex<Option<PathBuf>> = Mutex::new(None);
/// Avancement du livre en cours (pour mille), octets deja venus et octets attendus en tout.
static PART: AtomicU32 = AtomicU32::new(0);
static VENUS: AtomicU64 = AtomicU64::new(0);
static ATTENDUS: AtomicU64 = AtomicU64::new(0);
#[link(name = "kernel32")]
extern "system" { fn GetCompressedFileSizeW(nom: *const u16, haut: *mut u32) -> u32; }
/// Octets d'un fichier reellement presents sur le disque.
fn octets_presents(f: &Path) -> u64 {
    let mut haut = 0u32;
    let bas = unsafe { GetCompressedFileSizeW(w(&f.to_string_lossy()).as_ptr(), &mut haut) };
    if bas == u32::MAX { 0 } else { (haut as u64) << 32 | bas as u64 }
}
/// Processus en marche de ce programme (Dropbox en a plusieurs).
fn processus(programme: &Path) -> Vec<u32> {
    let Some(voulu) = programme.file_name().map(|n| n.to_string_lossy().to_lowercase()) else { return vec![] };
    let (mut ids, mut lus) = (vec![0u32; 4096], 0u32);
    unsafe { K32EnumProcesses(ids.as_mut_ptr(), (ids.len() * 4) as u32, &mut lus); }
    ids.truncate(lus as usize / 4);
    ids.retain(|&id| unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if h.is_null() { return false; }
        let (mut nom, mut n) = ([0u16; 1024], 1024u32);
        let ok = QueryFullProcessImageNameW(h, 0, nom.as_mut_ptr(), &mut n) != 0;
        CloseHandle(h);
        ok && String::from_utf16_lossy(&nom[..n as usize]).to_lowercase().rsplit('\\').next() == Some(voulu.as_str())
    });
    ids
}
/// Octets ecrits jusqu'ici par ces processus.
fn octets_ecrits(ids: &[u32]) -> u64 {
    ids.iter().map(|&id| unsafe {
        let h = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, id);
        if h.is_null() { return 0; }
        let mut c: IO_COUNTERS = std::mem::zeroed();
        let ok = GetProcessIoCounters(h, &mut c) != 0;
        CloseHandle(h);
        if ok { c.WriteTransferCount } else { 0 }
    }).sum()
}
/// Avancement (0 a 1) du livre, s'il est en cours ou attend son tour.
fn avancement(f: &Path) -> Option<f32> {
    if COURANT.lock().unwrap().as_deref() == Some(f) { return Some(PART.load(Relaxed) as f32 / 1000.); }
    ATTENTE.lock().unwrap().iter().any(|x| x == f).then_some(0.)
}
fn avancement_total() -> f32 { VENUS.load(Relaxed) as f32 / ATTENDUS.load(Relaxed).max(1) as f32 }

/// Fait venir du nuage les livres qui n'y sont que la, ou un seul, ouvert des son arrivee et
/// servi en premier. Les lire suffit : le service les telecharge. S'il est arrete, on le lance.
fn telecharger(seul: Option<PathBuf>) {
    /// ERROR_CLOUD_FILE_PROVIDER_NOT_RUNNING
    const SERVICE_ARRETE: i32 = 362;
    let a = app();
    let enligne: Vec<PathBuf> = match &seul { Some(f) => vec![f.clone()], None => a.documents().into_iter().filter(|f| en_ligne(f)).collect() };
    let Some(premier) = enligne.first().cloned() else { return };
    if seul.is_some() { a.a_ouvrir = seul; }
    let actif = matches!(a.nuage, Nuage::EnCours | Nuage::Demarrage);
    {
        let mut file = ATTENTE.lock().unwrap();
        if !actif { file.clear(); VENUS.store(0, Relaxed); ATTENDUS.store(0, Relaxed); }
        let taille = |f: &Path| fs::metadata(f).map(|m| m.len()).unwrap_or(0);
        for f in enligne.iter().rev() {
            if actif && COURANT.lock().unwrap().as_ref() == Some(f) { continue; }
            let deja = file.iter().position(|x| x == f);
            if let Some(k) = deja { file.remove(k); } else { ATTENDUS.fetch_add(taille(f), Relaxed); }
            file.push_front(f.clone());
        }
    }
    redessiner();
    if actif { return; }
    let (nom, programme) = service_nuage(&premier);
    // Demarrage sans ouvrir de fenetre ; sans effet si le service tourne deja.
    let silence = if nom == "OneDrive" { "/background" } else { "/systemstartup" };
    a.service = nom;
    a.nuage = Nuage::EnCours;
    let hwnd = a.hwnd as isize;
    std::thread::spawn(move || {
        let dire = |quoi: usize| unsafe { PostMessageW(hwnd as HWND, WM_NUAGE, quoi, 0); };
        let echec = || { ATTENTE.lock().unwrap().clear(); *COURANT.lock().unwrap() = None; dire(0); };
        let mut lance = false;
        loop {
            let Some(f) = ATTENTE.lock().unwrap().pop_front() else { break };
            *COURANT.lock().unwrap() = Some(f.clone());
            PART.store(0, Relaxed);
            let (taille, avant) = (fs::metadata(&f).map(|m| m.len()).unwrap_or(0).max(1), VENUS.load(Relaxed));
            let debut = std::time::Instant::now();
            // Part affichee : elle glisse vers la part mesuree, qui avance par blocs.
            let mut vue = 0f32;
            let montrer = |vue: f32| { PART.store((vue * 1000.) as u32, Relaxed); VENUS.store(avant + (taille as f64 * vue as f64) as u64, Relaxed); dire(4); };
            loop {
                // Dropbox telecharge a part et ne pose le fichier qu'a la fin : ce qu'il ecrit
                // dit ou il en est. Les autres services remplissent le fichier au fur et a mesure.
                let ids = programme.as_deref().map(processus).unwrap_or_default();
                let depart = octets_ecrits(&ids);
                let (mut but, mut tour) = (0f32, 0u32);
                // La lecture attend le service : un fil a part, pendant que celui-ci suit l'avancement.
                let (dit, ecoute) = std::sync::mpsc::channel();
                let g = f.clone();
                std::thread::spawn(move || { let _ = dit.send(fs::File::open(&g).and_then(|mut f| std::io::copy(&mut f, &mut std::io::sink()))); });
                let lu = loop {
                    match ecoute.recv_timeout(std::time::Duration::from_millis(33)) {
                        Ok(r) => break r,
                        Err(_) => {
                            if tour % 3 == 0 {
                                let p = octets_presents(&f).max(octets_ecrits(&ids).saturating_sub(depart));
                                but = but.max((p as f32 / taille as f32).min(0.97));
                            }
                            tour += 1;
                            if but - vue > 0.001 { vue += (but - vue) * 0.14; montrer(vue); }
                        }
                    }
                };
                let Err(e) = lu else { break };
                if e.raw_os_error() == Some(SERVICE_ARRETE) && !lance {
                    lance = true;
                    if programme.as_ref().is_none_or(|p| std::process::Command::new(p).arg(silence).spawn().is_err()) { echec(); return; }
                    dire(3);
                }
                // Dropbox peut mettre plus de deux minutes a etre pret : on patiente jusqu'a cinq.
                if !lance || debut.elapsed().as_secs() > 300 { echec(); return; }
                std::thread::sleep(std::time::Duration::from_secs(2));
            }
            // Le bouton finit de se remplir avant l'ouverture.
            while vue < 0.99 { vue += (1. - vue) * 0.35; montrer(vue); std::thread::sleep(std::time::Duration::from_millis(16)); }
            PART.store(1000, Relaxed);
            VENUS.store(avant + taille, Relaxed);
            *COURANT.lock().unwrap() = None;
            dire(1);
        }
        dire(2);
    });
}

/// Demande au visualiseur (en veille) les couvertures qui manquent ; la grille se
/// complete au fur et a mesure.
fn demander_couvertures() {
    let a = app();
    if a.visualiseur { return; }
    let manquantes: Vec<String> = a.documents().into_iter()
        .filter(|f| !en_ligne(f) && !(fichier_couverture(f).is_file() && chemin_fiche(&dossier_donnees(), f).is_file()))
        .map(|f| f.display().to_string()).collect();
    if manquantes.is_empty() { return; }
    if envoyer_mode(format!("couvertures\n{}", manquantes.join("\n")), (0, 0, 0, 0), false) {
        a.essais_couv = 0;
        unsafe { SetTimer(a.hwnd, 2, 1000, None); }
    }
}

/// Ouvre le PDF dans le visualiseur GPUI, a la meme place que la coquille.
// ---------- Visualiseur en veille ----------
/// Le visualiseur est lance cache des le demarrage : un clic ne fait plus qu'afficher le
/// document, sans attendre le lancement d'un programme (instantane, comme Quiet).
/// Cache et purge, il ne pese que quelques Mo dans le Gestionnaire des taches.
struct Veille { pid: u32, ouvrir: HANDLE }
static mut VEILLE: Option<Veille> = None;
const WM_VEILLE_MORTE: u32 = WM_APP + 3;

fn nom_evt(quoi: &str) -> Vec<u16> {
    w(&format!("Local\\LecteurPDF-{}-{}", quoi, unsafe { GetCurrentProcessId() }))
}

fn exe_visualiseur() -> PathBuf {
    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_default();
    let exe = dir.join("visualiseur.exe");
    if exe.is_file() { exe } else { dir.join("lecteur-pdf.exe") }
}

fn demarrer_veille() {
    unsafe {
        if (*std::ptr::addr_of!(VEILLE)).is_some() || app().visualiseur { return; }
        let ouvrir = CreateEventW(nul(), 0, 0, nom_evt("ouvrir").as_ptr());
        let pret = CreateEventW(nul(), 0, 0, nom_evt("pret").as_ptr());
        let retour = CreateEventW(nul(), 0, 0, nom_evt("retour").as_ptr());
        let mut cmd = w(&format!("\"{}\" --attente {}", exe_visualiseur().display(), GetCurrentProcessId()));
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(nul(), cmd.as_mut_ptr(), nul(), nul(), 0, 0, nul(), nul(), &si, &mut pi) == 0 {
            CloseHandle(ouvrir); CloseHandle(pret); CloseHandle(retour);
            return;
        }
        CloseHandle(pi.hThread);
        VEILLE = Some(Veille { pid: pi.dwProcessId, ouvrir });
        let hwnd = app().hwnd as isize;
        let (hp, hpr, hre) = (pi.hProcess as isize, pret as isize, retour as isize);
        std::thread::spawn(move || {
            let h = [hpr as HANDLE, hre as HANDLE, hp as HANDLE];
            loop {
                match WaitForMultipleObjects(3, h.as_ptr(), 0, INFINITE) {
                    0 => { PostMessageW(hwnd as HWND, WM_VISU_PRET, 0, 0); }
                    1 => { PostMessageW(hwnd as HWND, WM_VISU_FIN, CODE_RETOUR as usize, 0); }
                    _ => {
                        let mut code = 0u32;
                        GetExitCodeProcess(hp as HANDLE, &mut code);
                        PostMessageW(hwnd as HWND, WM_VEILLE_MORTE, code as usize, 0);
                        break;
                    }
                }
            }
            for x in h { CloseHandle(x); }
        });
    }
}

/// Envoie la demande au visualiseur en veille ; false s'il n'y en a pas.
fn envoyer_veille(chemin: &Option<PathBuf>, b: (i32, i32, i32, i32), maxi: bool) -> bool {
    let mode = match chemin { Some(c) => format!("fichier\n{}", c.display()), None => "reglages\n".to_string() };
    envoyer_mode(mode, b, maxi)
}


fn envoyer_mode(mode: String, b: (i32, i32, i32, i32), maxi: bool) -> bool {
    unsafe {
        let Some(v) = (*std::ptr::addr_of!(VEILLE)).as_ref() else { return false };
        let txt = format!("{} {} {} {} {} {}\n{}", b.0, b.1, b.2, b.3, maxi as u8, app().barre as u8, mode);
        if fs::write(dossier_donnees().join("demande.txt"), txt).is_err() { return false; }
        AllowSetForegroundWindow(v.pid);
        SetEvent(v.ouvrir) != 0
    }
}
/// Place de la fenetre (hors agrandissement, en pixels logiques), et si elle est agrandie.
fn place_fenetre() -> ((i32, i32, i32, i32), bool) {
    let a = app();
    let mut pl: WINDOWPLACEMENT = unsafe { std::mem::zeroed() };
    pl.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
    unsafe { GetWindowPlacement(a.hwnd, &mut pl); }
    let r = pl.rcNormalPosition;
    let l = |v: i32| v * 96 / a.dpi;
    ((l(r.left), l(r.top), l(r.right - r.left), l(r.bottom - r.top)), unsafe { IsZoomed(a.hwnd) } != 0)
}
/// Le lecteur reprend la main, avec ses onglets tels qu'on les a laisses.
fn reprendre_lecture() {
    let a = app();
    let (b, maxi) = place_fenetre();
    if !a.visualiseur && envoyer_mode("reprendre\n".to_string(), b, maxi) { a.visualiseur = true; }
}
fn lancer(chemin: PathBuf) {
    if en_ligne(&chemin) { telecharger(Some(chemin)); } else { lancer_avec(Some(chemin)); }
}
/// Les reglages s'ouvrent dans le visualiseur (meme interface) ; la coquille reprend
/// la main quand on les ferme.
fn lancer_reglages() { lancer_avec(None); }
/// La page « Mises a jour » des parametres, dans le lecteur.
fn lancer_maj() {
    let (b, maxi) = place_fenetre();
    if !app().visualiseur && envoyer_mode("reglages\nmaj".to_string(), b, maxi) { app().visualiseur = true; }
}
/// Relit ou en est la mise a jour ; vrai si le message change.
fn relire_maj() -> bool {
    use yorg_commun::maj::{message, nouveau, Choix, Etat};
    let (a, d) = (app(), dossier_donnees());
    let m = message(&Etat::lire(&d), a.reglages.maj, &Choix::lire(&d), nouveau(&d));
    let change = m != a.maj;
    a.maj = m;
    change
}
fn lancer_avec(chemin: Option<PathBuf>) {
    let a = app();
    if a.visualiseur { return; }
    if let Some(c) = &chemin {
        if !c.is_file() { return; }
        if a.reglages.ajout_auto && a.biblio.ajouter_fichier(c) { a.biblio.ecrire(&dossier_donnees()); }
        a.choisi = Some(c.clone());
    }

    let dir = std::env::current_exe().ok().and_then(|e| e.parent().map(|p| p.to_path_buf())).unwrap_or_default();
    let mut exe = dir.join("visualiseur.exe");
    if !exe.is_file() { exe = dir.join("lecteur-pdf.exe"); }

    let (b, maxi) = place_fenetre();
    // Visualiseur deja pret en arriere-plan : il suffit de lui envoyer le document.
    if envoyer_veille(&chemin, b, maxi) {
        a.visualiseur = true;
        return;
    }
    static COMPTEUR: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(1);
    let nom_evt = format!("Local\\LecteurPDF-pret-{}-{}", std::process::id(), COMPTEUR.fetch_add(1, std::sync::atomic::Ordering::Relaxed));
    let evt = unsafe { CreateEventW(nul(), 1, 0, w(&nom_evt).as_ptr()) };
    let mut cmd = w(&format!(
        "\"{}\" --coquille {} --bornes {} {} {} {}{} --barre {} {}",
        exe.display(), nom_evt, b.0, b.1, b.2, b.3,
        if maxi { " --max" } else { "" }, a.barre as u8,
        match &chemin { Some(c) => format!("\"{}\"", c.display()), None => "--reglages".to_string() }
    ));
    let mut si: STARTUPINFOW = unsafe { std::mem::zeroed() };
    si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
    let mut pi: PROCESS_INFORMATION = unsafe { std::mem::zeroed() };
    let ok = unsafe { CreateProcessW(nul(), cmd.as_mut_ptr(), nul(), nul(), 0, 0, nul(), nul(), &si, &mut pi) } != 0;
    if !ok {
        let m = w(&format!("Impossible de lancer le visualiseur :\n{}", exe.display()));
        unsafe { MessageBoxW(a.hwnd, m.as_ptr(), w("Yorg").as_ptr(), MB_ICONERROR); }
        return;
    }
    a.visualiseur = true;
    let (hwnd, hproc, hevt) = (a.hwnd as isize, pi.hProcess as isize, evt as isize);
    unsafe { CloseHandle(pi.hThread); }
    std::thread::spawn(move || unsafe {
        // Le visualiseur signale qu'il est affiche : la coquille se cache.
        WaitForSingleObject(hevt as HANDLE, 8000);
        PostMessageW(hwnd as HWND, WM_VISU_PRET, 0, 0);
        WaitForSingleObject(hproc as HANDLE, INFINITE);
        let mut code = 0u32;
        GetExitCodeProcess(hproc as HANDLE, &mut code);
        CloseHandle(hproc as HANDLE);
        CloseHandle(hevt as HANDLE);
        PostMessageW(hwnd as HWND, WM_VISU_FIN, code as usize, 0);
    });
}

/// Le visualiseur a ferme son document (Ctrl+W) : la coquille reprend sa place.
fn retour_accueil() {
    let a = app();
    a.survol = Zone::Rien;
    // De retour, tout est deja en place : rien ne glisse depuis l'ancienne disposition.
    a.anim = Default::default();
    (a.elan_barre, a.elan_grille) = (0, 0);
    a.recharger();
    // Les reglages ont pu changer dans le visualiseur.
    a.reglages = lire_reglages();
    relire_maj();
    appliquer_theme(a.hwnd);
    let txt = fs::read_to_string(dossier_donnees().join("fenetre.txt")).unwrap_or_default();
    let v: Vec<i32> = txt.split_whitespace().filter_map(|t| t.parse().ok()).collect();
    unsafe {
        a.ouverts = v.get(6).copied().unwrap_or(0);
        if v.len() >= 6 {
            a.barre = v[5] != 0;
            let p = |x: i32| x * a.dpi / 96;
            let mut pl: WINDOWPLACEMENT = std::mem::zeroed();
            pl.length = std::mem::size_of::<WINDOWPLACEMENT>() as u32;
            pl.rcNormalPosition = rc(p(v[0]), p(v[1]), p(v[0] + v[2]), p(v[1] + v[3]));
            pl.showCmd = if v[4] != 0 { SW_SHOWMAXIMIZED as u32 } else { SW_SHOWNORMAL as u32 };
            SetWindowPlacement(a.hwnd, &pl);
            ShowWindow(a.hwnd, if v[4] != 0 { SW_SHOWMAXIMIZED } else { SW_SHOWNORMAL });
        } else {
            ShowWindow(a.hwnd, SW_SHOW);
        }
        // Dessinee tout de suite, avant que le lecteur ne se voile : pas d'eclair.
        RedrawWindow(a.hwnd, nul(), nul(), RDW_INVALIDATE | RDW_UPDATENOW | RDW_ERASE);
        SetForegroundWindow(a.hwnd);
    }
    demarrer_veille();
    demander_couvertures();
}

fn agir(z: Zone) {
    let a = app();
    match z {
        Zone::Bascule => { a.barre = !a.barre; redessiner(); }
        Zone::Reprendre => reprendre_lecture(),
        Zone::AjouterFichiers | Zone::OuvrirCentre => demander_fichier(),
        Zone::AjouterDossier => demander_dossier(),
        Zone::Ligne(i) => match a.lignes.get(i).cloned() {
            Some(Ligne::Dossier(k)) => {
                if let Some(d) = a.biblio.dossiers.get_mut(k) { d.ouvert = !d.ouvert; }
                a.biblio.ecrire(&dossier_donnees());
                redessiner();
            }
            Some(l) => if let Some(p) = a.biblio.chemin_ligne(&l) { lancer(p) },
            None => {}
        },
        Zone::Retirer(i) => {
            match a.lignes.get(i).cloned() {
                Some(Ligne::Dossier(k)) if k < a.biblio.dossiers.len() => { a.biblio.dossiers.remove(k); }
                Some(Ligne::Fichier(k)) if k < a.biblio.fichiers.len() => { a.biblio.fichiers.remove(k); }
                _ => {}
            }
            a.biblio.ecrire(&dossier_donnees());
            a.survol = Zone::Rien;
            redessiner();
        }
        Zone::Tuile(k) => { a.choisi = a.tuiles.get(k).cloned(); redessiner(); }
        Zone::DetailOuvrir => if let Some(p) = a.choisi.clone() { lancer(p) },
        Zone::DetailFermer => { a.choisi = None; redessiner(); }
        Zone::DetailExplorer => if let Some(p) = &a.choisi {
            let _ = std::process::Command::new("explorer").arg(format!("/select,{}", p.display())).spawn();
        },
        Zone::Nuage => telecharger(None),
        Zone::Reglages => lancer_reglages(),
        Zone::Maj => lancer_maj(),
        Zone::AideFond => { a.aide = false; redessiner(); }
        Zone::Min => unsafe { ShowWindow(a.hwnd, SW_MINIMIZE); },
        Zone::Max => unsafe { ShowWindow(a.hwnd, if IsZoomed(a.hwnd) != 0 { SW_RESTORE } else { SW_MAXIMIZE }); },
        Zone::Fermer => unsafe { PostMessageW(a.hwnd, WM_CLOSE, 0, 0); },
        _ => {}
    }
}

fn suivre_sortie(hwnd: HWND, nc: bool) {
    let mut t = TRACKMOUSEEVENT {
        cbSize: std::mem::size_of::<TRACKMOUSEEVENT>() as u32,
        dwFlags: TME_LEAVE | if nc { TME_NONCLIENT } else { 0 },
        hwndTrack: hwnd,
        dwHoverTime: 0,
    };
    unsafe { TrackMouseEvent(&mut t); }
}

/// Une part du defilement restant, plus petite a chaque image : la molette glisse puis se pose.
fn avancer_defil(a: &mut App) {
    let pas = |elan: &mut i32, doux: bool| { let p = if doux { *elan * 26 / 100 } else { *elan }; let p = if p == 0 { *elan } else { p }; *elan -= p; p };
    let doux = a.reglages.animations;
    a.defil_barre = (a.defil_barre + pas(&mut a.elan_barre, doux)).max(0);
    a.defil_grille = (a.defil_grille + pas(&mut a.elan_grille, doux)).max(0);
}

fn changer_survol(z: Zone) {
    if app().survol != z { app().survol = z; redessiner(); }
}

fn appliquer_theme(hwnd: HWND) {
    let a = app();
    a.sombre = match a.reglages.apparence { 1 => false, 2 => true, _ => theme_sombre() };
    unsafe {
        let v: BOOL = a.sombre as BOOL;
        DwmSetWindowAttribute(hwnd, 20, &v as *const BOOL as *const c_void, 4);
        // Pas d'animation d'apparition : l'accueil remplace le lecteur sans fondu ni eclair.
        let non: BOOL = 1;
        DwmSetWindowAttribute(hwnd, 3, &non as *const BOOL as *const c_void, 4);
        let coin: u32 = 2; // coins arrondis (Windows 11)
        DwmSetWindowAttribute(hwnd, 33, &coin as *const u32 as *const c_void, 4);
    }
}

fn lo(l: isize) -> i32 { (l & 0xffff) as i16 as i32 }
fn hi(l: isize) -> i32 { ((l >> 16) & 0xffff) as i16 as i32 }

unsafe extern "system" fn proc_fenetre(hwnd: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if APP.is_null() { return DefWindowProcW(hwnd, msg, wp, lp); }
    let a = app();
    match msg {
        WM_NCCALCSIZE if wp != 0 => {
            // Toute la fenetre devient zone cliente : barre de titre dessinee par l'application.
            if IsZoomed(hwnd) != 0 {
                let p = &mut *(lp as *mut NCCALCSIZE_PARAMS);
                let f = GetSystemMetricsForDpi(SM_CXFRAME, a.dpi as u32) + GetSystemMetricsForDpi(SM_CXPADDEDBORDER, a.dpi as u32);
                p.rgrc[0].left += f; p.rgrc[0].top += f; p.rgrc[0].right -= f; p.rgrc[0].bottom -= f;
            }
            0
        }
        WM_NCHITTEST => {
            let mut pt = POINT { x: lo(lp), y: hi(lp) };
            ScreenToClient(hwnd, &mut pt);
            let mut cl: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut cl);
            if IsZoomed(hwnd) == 0 {
                let b = a.s(6);
                let (g, d, h, bas) = (pt.x < b, pt.x >= cl.right - b, pt.y < b, pt.y >= cl.bottom - b);
                let ht = match (g, d, h, bas) {
                    (true, _, true, _) => HTTOPLEFT, (_, true, true, _) => HTTOPRIGHT,
                    (true, _, _, true) => HTBOTTOMLEFT, (_, true, _, true) => HTBOTTOMRIGHT,
                    (true, ..) => HTLEFT, (_, true, ..) => HTRIGHT, (_, _, true, _) => HTTOP, (.., true) => HTBOTTOM,
                    _ => HTNOWHERE,
                };
                if ht != HTNOWHERE { return ht as LRESULT; }
            }
            match a.zone_en(pt.x, pt.y) {
                Zone::Min => HTMINBUTTON as LRESULT,
                Zone::Max => HTMAXBUTTON as LRESULT,
                Zone::Fermer => HTCLOSE as LRESULT,
                Zone::Rien if pt.y < a.s(MARGES[a.reglages.marge].1 as i32 + 41) => HTCAPTION as LRESULT,
                _ => HTCLIENT as LRESULT,
            }
        }
        WM_NCMOUSEMOVE => {
            let z = match wp as u32 { HTMINBUTTON => Zone::Min, HTMAXBUTTON => Zone::Max, HTCLOSE => Zone::Fermer, _ => Zone::Rien };
            changer_survol(z);
            suivre_sortie(hwnd, true);
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_NCLBUTTONDOWN if matches!(wp as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
            a.presse = match wp as u32 { HTMINBUTTON => Zone::Min, HTMAXBUTTON => Zone::Max, _ => Zone::Fermer };
            0
        }
        WM_NCLBUTTONUP if matches!(wp as u32, HTMINBUTTON | HTMAXBUTTON | HTCLOSE) => {
            let z = match wp as u32 { HTMINBUTTON => Zone::Min, HTMAXBUTTON => Zone::Max, _ => Zone::Fermer };
            if a.presse == z { agir(z); }
            a.presse = Zone::Rien;
            0
        }
        WM_MOUSEMOVE => {
            changer_survol(a.zone_en(lo(lp), hi(lp)));
            suivre_sortie(hwnd, false);
            0
        }
        0x02A3 | 0x02A2 => { changer_survol(Zone::Rien); 0 }
        WM_LBUTTONDOWN => { a.presse = a.zone_en(lo(lp), hi(lp)); 0 }
        WM_LBUTTONUP => {
            let z = a.zone_en(lo(lp), hi(lp));
            if z == a.presse { agir(z); }
            a.presse = Zone::Rien;
            0
        }
        // Double-clic sur une couverture : le document s'ouvre.
        WM_LBUTTONDBLCLK => {
            if let Zone::Tuile(k) = a.zone_en(lo(lp), hi(lp)) {
                if let Some(p) = a.tuiles.get(k).cloned() { lancer(p); }
            }
            0
        }
        // Molette : la barre laterale ou la grille defile, selon la position de la souris.
        WM_MOUSEWHEEL => {
            let mut pt = POINT { x: lo(lp), y: hi(lp) };
            ScreenToClient(hwnd, &mut pt);
            let crans = ((wp >> 16) & 0xffff) as u16 as i16 as i32;
            let d = -crans * a.s(64) / 120;
            let elan = if a.barre && dans(&a.zone_barre, pt.x, pt.y) { &mut a.elan_barre } else { &mut a.elan_grille };
            // Changer de sens arrete d'abord l'elan.
            *elan = if (*elan > 0) != (d > 0) { d } else { *elan + d };
            avancer_defil(a);
            redessiner();
            0
        }
        WM_KEYDOWN => {
            let ctrl = GetKeyState(VK_CONTROL as i32) < 0;
            let maj = GetKeyState(VK_SHIFT as i32) < 0;
            match (ctrl, wp as u16) {
                (true, 0x4F) if maj => demander_dossier(),                             // Ctrl+Maj+O
                (true, 0x4F) => demander_fichier(),                                    // Ctrl+O
                (true, 0x42) => { a.barre = !a.barre; redessiner(); }                  // Ctrl+B
                (true, 0x51) => { PostMessageW(hwnd, WM_CLOSE, 0, 0); }                // Ctrl+Q
                (true, 0xBC) => lancer_reglages(),                                     // Ctrl+,
                (_, k) if k == VK_F1 => { a.aide = !a.aide; redessiner(); }
                (_, k) if k == VK_RETURN => if let Some(p) = a.choisi.clone() { lancer(p) },
                (_, k) if k == VK_ESCAPE => {
                    if a.aide { a.aide = false; } else { a.choisi = None; }
                    redessiner();
                }
                _ => {}
            }
            0
        }
        // Fichiers ou dossiers deposes : ils rejoignent la bibliotheque ; un seul PDF s'ouvre.
        WM_DROPFILES => {
            let hd = wp as HDROP;
            let n = DragQueryFileW(hd, u32::MAX, nul(), 0);
            let mut chemins = Vec::new();
            for i in 0..n {
                let mut buf = [0u16; 1024];
                let l = DragQueryFileW(hd, i, buf.as_mut_ptr(), buf.len() as u32) as usize;
                chemins.push(PathBuf::from(String::from_utf16_lossy(&buf[..l])));
            }
            DragFinish(hd);
            if chemins.len() == 1 && est_pdf_chemin(&chemins[0]) { lancer(chemins[0].clone()); } else { ajouter_chemins(&chemins); }
            0
        }
        WM_PAINT => {
            let mut ps: PAINTSTRUCT = std::mem::zeroed();
            let dc = BeginPaint(hwnd, &mut ps);
            let mut cl: RECT = std::mem::zeroed();
            GetClientRect(hwnd, &mut cl);
            let mdc = CreateCompatibleDC(dc);
            let bmp = CreateCompatibleBitmap(dc, cl.right.max(1), cl.bottom.max(1));
            let old = SelectObject(mdc, bmp);
            a.peindre(mdc, cl);
            BitBlt(dc, 0, 0, cl.right, cl.bottom, mdc, 0, 0, SRCCOPY);
            SelectObject(mdc, old);
            DeleteObject(bmp);
            DeleteDC(mdc);
            EndPaint(hwnd, &ps);
            // Tant que quelque chose bouge, l'image suivante est demandee.
            if a.elan_barre != 0 || a.elan_grille != 0 || a.anim.en_cours(std::time::Instant::now()) { SetTimer(hwnd, 4, 10, None); }
            0
        }
        WM_ERASEBKGND => 1,
        WM_SIZE => { redessiner(); 0 }
        WM_GETMINMAXINFO => {
            let m = &mut *(lp as *mut MINMAXINFO);
            m.ptMinTrackSize = POINT { x: a.s(640), y: a.s(420) };
            0
        }
        WM_DPICHANGED => {
            a.dpi = hi(wp as isize) & 0xffff;
            let r = &*(lp as *const RECT);
            SetWindowPos(hwnd, nul(), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            0
        }
        WM_SETTINGCHANGE => { appliquer_theme(hwnd); redessiner(); DefWindowProcW(hwnd, msg, wp, lp) }
        WM_ACTIVATE => {
            if (wp & 0xffff) == 0 { liberer_memoire(); }
            DefWindowProcW(hwnd, msg, wp, lp)
        }
        WM_TIMER => {
            match wp {
                // Couvertures en cours de fabrication par le visualiseur : la grille se complete.
                2 => {
                    a.essais_couv += 1;
                    let manquaient = a.vignettes.values().any(|v| v.is_none());
                    a.vignettes.retain(|_, v| v.is_some());
                    let avant = a.livres.values().filter(|l| l.0.0.is_empty()).count();
                    if manquaient || avant > 0 { a.livres.clear(); redessiner(); }
                    let reste = a.documents().iter().filter(|f| !en_ligne(f) && !fichier_couverture(f).is_file()).count();
                    // Tant que les couvertures avancent, on continue de les attendre.
                    if reste < a.reste_couv { a.essais_couv = 0; }
                    a.reste_couv = reste;
                    let manque = reste > 0;
                    if !manque || a.essais_couv > 30 || a.visualiseur { KillTimer(hwnd, 2); SetTimer(hwnd, 1, 1500, None); }
                }
                3 => { KillTimer(hwnd, 3); demander_couvertures(); }
                4 => { KillTimer(hwnd, 4); avancer_defil(a); redessiner(); }
                // Mises a jour : peut-etre l'heure de chercher, peut-etre du nouveau a dire.
                5 => { SetTimer(hwnd, 5, 20_000, None); maj::verifier_si_besoin(); if !a.visualiseur && relire_maj() { redessiner(); } }
                _ => { KillTimer(hwnd, wp); liberer_memoire(); }
            }
            0
        }
        WM_NUAGE if wp == 4 => { if a.nuage == Nuage::Demarrage && PART.load(Relaxed) > 0 { a.nuage = Nuage::EnCours; } redessiner(); 0 }
        WM_NUAGE => {
            a.nuage = match wp { 0 => Nuage::Erreur, 1 => Nuage::EnCours, 3 => Nuage::Demarrage, _ => Nuage::Repos };
            a.livres.clear();
            if wp == 1 || wp == 2 { demander_couvertures(); }
            redessiner();
            if let Some(f) = a.a_ouvrir.take_if(|f| (wp == 1 || wp == 2) && !en_ligne(f)) { lancer(f); }
            0
        }
        WM_VISU_PRET => { ShowWindow(hwnd, SW_HIDE); liberer_memoire(); 0 }
        WM_VISU_FIN => {
            a.visualiseur = false;
            if wp as u32 == CODE_RETOUR { retour_accueil(); SetTimer(hwnd, 1, 800, None); } else { DestroyWindow(hwnd); }
            0
        }
        WM_VEILLE_MORTE => {
            VEILLE = None;
            if a.visualiseur {
                // Ferme par l'utilisateur (croix, Ctrl+Q) : toute l'application se ferme.
                a.visualiseur = false;
                if wp as u32 == CODE_RETOUR { retour_accueil(); } else { DestroyWindow(hwnd); }
            } else {
                a.ouverts = 0;
                redessiner();
                demarrer_veille();
            }
            0
        }
        // Un autre lancement de Yorg (Explorateur, « Ouvrir avec ») nous transmet son fichier.
        // Un autre lancement de Yorg (Explorateur, « Ouvrir avec », raccourci) : Yorg n'a
        // qu'une fenetre. Le document s'ouvre dans celle qui est affichee, ou elle revient
        // simplement au premier plan.
        WM_COPYDATA => {
            let cd = &*(lp as *const windows_sys::Win32::System::DataExchange::COPYDATASTRUCT);
            if cd.dwData == 0x594F5247 && !cd.lpData.is_null() {
                let s = std::slice::from_raw_parts(cd.lpData as *const u16, cd.cbData as usize / 2);
                let p = PathBuf::from(String::from_utf16_lossy(s).trim_end_matches('\0'));
                if a.visualiseur {
                    let mode = if p.is_file() { format!("ici\n{}", p.display()) } else { "devant\n".to_string() };
                    envoyer_mode(mode, (0, 0, 0, 0), false);
                } else if p.is_file() {
                    lancer(p);
                } else {
                    if IsIconic(hwnd) != 0 { ShowWindow(hwnd, SW_RESTORE); } else { ShowWindow(hwnd, SW_SHOW); }
                    SetForegroundWindow(hwnd);
                }
            }
            1
        }
        // Windows s'eteint : rien ne s'installe maintenant.
        WM_ENDSESSION => { if wp != 0 { FIN_SESSION.store(1, Relaxed); } 0 }
        WM_DESTROY => { PostQuitMessage(0); 0 }
        _ => DefWindowProcW(hwnd, msg, wp, lp),
    }
}

static FIN_SESSION: AtomicU32 = AtomicU32::new(0);

fn main() {
    let args: Vec<_> = std::env::args_os().skip(1).collect();
    // Recherche et telechargement d'une mise a jour, sans fenetre.
    if args.first().is_some_and(|a| a == "--maj") { return maj::travailler(args.get(1).is_some_and(|a| a == "installer")); }
    let apres_maj = args.iter().any(|a| a == "--apres-maj");
    unsafe {
        SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        gdip_demarrer();
        // Une seule instance : si Yorg tourne deja, on lui passe le fichier et on s'arrete.
        let arg = args.iter().map(PathBuf::from).find(|p| p.is_file());
        if !apres_maj && maj::installation_en_cours(arg.as_deref()) { return; }
        let mut deja = true;
        // Relance apres une mise a jour : l'ancien Yorg finit peut-etre de se fermer.
        for _ in 0..if apres_maj { 50 } else { 1 } {
            let m = CreateMutexW(nul(), 0, w("Local\\Yorg-instance").as_ptr());
            deja = GetLastError() == ERROR_ALREADY_EXISTS;
            if !deja { break; }
            CloseHandle(m);
            Sleep(100);
        }
        if deja {
            let autre = FindWindowW(w("LecteurPDF.Coquille").as_ptr(), nul());
            if !autre.is_null() {
                let texte: Vec<u16> = match &arg { Some(p) => w(&p.to_string_lossy()), None => vec![0] };
                let cd = windows_sys::Win32::System::DataExchange::COPYDATASTRUCT {
                    dwData: 0x594F5247,
                    cbData: (texte.len() * 2) as u32,
                    lpData: texte.as_ptr() as *mut c_void,
                };
                AllowSetForegroundWindow(ASFW_ANY);
                SendMessageW(autre, WM_COPYDATA, 0, &cd as *const _ as LPARAM);
            }
            return;
        }
        let onglets = maj::apres_demarrage();
        let fichier = arg
            // Reglage « Rouvrir le dernier document ».
            .or_else(|| if lire_reglages().reprendre { lire_recents().into_iter().next() } else { None });

        let inst = GetModuleHandleW(nul());
        let classe = w("LecteurPDF.Coquille");
        let wc = WNDCLASSW {
            lpfnWndProc: Some(proc_fenetre),
            hInstance: inst,
            lpszClassName: classe.as_ptr(),
            hCursor: LoadCursorW(nul(), IDC_ARROW),
            style: CS_DBLCLKS,
            hIcon: LoadIconW(inst, 1 as _),
            ..std::mem::zeroed()
        };
        RegisterClassW(&wc);

        let dpi = GetDpiForSystem() as i32;
        let (lw, lh) = (1180 * dpi / 96, 820 * dpi / 96);
        let mut zone: RECT = std::mem::zeroed();
        SystemParametersInfoW(SPI_GETWORKAREA, 0, &mut zone as *mut RECT as *mut c_void, 0);
        let (x, y) = (zone.left + (zone.right - zone.left - lw) / 2, zone.top + (zone.bottom - zone.top - lh) / 2);

        let mut etat = Box::new(App {
            hwnd: nul(), dpi, sombre: false, barre: true, aide: false, biblio: Bibliotheque::default(),
            lignes: Vec::new(), tuiles: Vec::new(), choisi: None, quitte: None, anim: Default::default(), elan_barre: 0, elan_grille: 0, positions: HashMap::new(), ouvertures: HashMap::new(),
            vignettes: HashMap::new(), livres: HashMap::new(), nuage: Nuage::Repos, service: "", a_ouvrir: None, defil_barre: 0, defil_grille: 0, zone_barre: rc(0, 0, 0, 0), essais_couv: 0, reste_couv: usize::MAX,
            survol: Zone::Rien, presse: Zone::Rien, zones: Vec::new(), visualiseur: false, ouverts: 0,
            reglages: lire_reglages(), maj: None, grain: None,
        });
        etat.recharger();
        APP = &mut *etat;
        let hwnd = CreateWindowExW(0, classe.as_ptr(), w("Yorg").as_ptr(), WS_OVERLAPPEDWINDOW,
            x, y, lw, lh, nul(), nul(), inst, nul());
        let a = app();
        a.hwnd = hwnd;
        a.dpi = GetDpiForWindow(hwnd) as i32;
        appliquer_theme(hwnd);
        let marges = windows_sys::Win32::UI::Controls::MARGINS { cxLeftWidth: 0, cxRightWidth: 0, cyTopHeight: 1, cyBottomHeight: 0 };
        DwmExtendFrameIntoClientArea(hwnd, &marges);
        DragAcceptFiles(hwnd, 1);
        SetWindowPos(hwnd, nul(), 0, 0, 0, 0, SWP_FRAMECHANGED | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER);

        relire_maj();
        SetTimer(hwnd, 5, 15_000, None);
        match fichier {
            // De retour d'une mise a jour : les memes onglets.
            _ if !onglets.is_empty() => {
                demarrer_veille();
                let (b, maxi) = place_fenetre();
                let liste: Vec<String> = onglets.iter().map(|p| p.display().to_string()).collect();
                if envoyer_mode(format!("onglets\n{}", liste.join("\n")), b, maxi) { a.visualiseur = true; } else { ShowWindow(hwnd, SW_SHOW); }
            }
            // "Ouvrir avec" : directement le visualiseur, la coquille reste cachee.
            Some(f) => { demarrer_veille(); lancer(f); }
            None => { ShowWindow(hwnd, SW_SHOW); SetTimer(hwnd, 1, 800, None); demarrer_veille(); SetTimer(hwnd, 3, 1500, None); }
        }

        let mut m: MSG = std::mem::zeroed();
        while GetMessageW(&mut m, nul(), 0, 0) > 0 {
            TranslateMessage(&m);
            DispatchMessageW(&m);
        }
        drop(etat);
        if FIN_SESSION.load(Relaxed) == 0 { maj::installer_en_quittant(); }
    }
}
