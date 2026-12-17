#![windows_subsystem = "windows"]
//! Lecteur PDF leger : interface GPUI, pages rendues par gpui-pdf (moteur hayro, 100 % Rust).
//! Style repris de Quiet.md : barre laterale grise, contenu blanc, barre de titre
//! integree avec icones au trait et boutons de fenetre dessines par l'application.

use std::{borrow::Cow, cell::Cell, fs, path::PathBuf, rc::Rc, sync::Arc, sync::atomic::{AtomicU32, Ordering}, time::Duration};

use gpui::{
    actions, div, prelude::*, px, rgb, rgba, size, svg, App, AssetSource, Bounds, ClickEvent,
    Context, Entity, ExternalPaths, RenderImage, img, FocusHandle, Focusable, FontWeight, Hsla, KeyBinding,
    PathPromptOptions, SharedString, Subscription, Task, TitlebarOptions, Window,
    WindowAppearance, WindowBounds, WindowControlArea, WindowOptions,
};
use gpui_pdf::{PdfStyle, PdfView};

actions!(lecteur, [Ouvrir, BasculerBarre, Fermer, Quitter, PleinEcran, Aide, OuvrirReglages, BasculerSignet, ModeZen, AjouterDossier, BasculerInfos]);

const POLICE: &str = "Segoe UI";
const MAX_RECENTS: usize = 12;
const HAUT: f32 = 40.0; // hauteur de la barre de titre
const MARGE: f32 = 8.0; // espace autour de la carte de contenu (style Ardia)
const RAYON: f32 = 10.0; // arrondi de la carte de contenu

// ---------- Icones (SVG au trait, embarquees dans l'executable) ----------
struct Icones;
macro_rules! icones {
    ($($n:literal),*) => {
        fn icone_octets(chemin: &str) -> Option<&'static [u8]> {
            match chemin {
                $(concat!("i/", $n, ".svg") => Some(include_bytes!(concat!("../../../assets/icones/", $n, ".svg"))),)*
                "logo.png" => Some(include_bytes!("../../../assets/logo/yorg-256.png")),
                _ => None,
            }
        }
    };
}
icones!("barre", "dossier", "gauche", "droite", "moins", "plus", "largeur", "page", "sommaire",
        "selection", "recherche", "fen-min", "fen-max", "fen-rest", "fen-fermer", "fichier", "croix", "clavier", "haut", "bas", "plein", "reduire", "ajouter", "reglages", "coche", "palette", "apparence", "lecture", "retour", "copier", "citation", "web", "traduire", "surligner", "signet", "signet-ok", "zen", "rotation", "deux-pages", "une-page", "continu", "carnet", "precedent", "suivant", "teinte", "supprimer", "exporter",
        "dossier-plus", "fichier-plus", "chevron-d", "chevron-b", "info", "lien", "retablir", "general", "memoire", "dossier-ouvert");

impl AssetSource for Icones {
    fn load(&self, chemin: &str) -> gpui::Result<Option<Cow<'static, [u8]>>> {
        Ok(icone_octets(chemin).map(Cow::Borrowed))
    }
    fn list(&self, _: &str) -> gpui::Result<Vec<SharedString>> {
        Ok(vec![])
    }
}

// ---------- Liberation de la memoire inutilisee (Windows) ----------
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcess() -> isize;
    fn K32EmptyWorkingSet(h: isize) -> i32;
    fn SetProcessWorkingSetSizeEx(h: isize, min: usize, max: usize, flags: u32) -> i32;
    fn OpenEventW(acces: u32, heriter: i32, nom: *const u16) -> isize;
    fn SetEvent(h: isize) -> i32;
    fn CloseHandle(h: isize) -> i32;
}

#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Rect { l: i32, t: i32, r: i32, b: i32 }
#[repr(C)]
#[derive(Default, Clone, Copy)]
struct Pt { x: i32, y: i32 }

#[link(name = "user32")]
extern "system" {
    fn AllowSetForegroundWindow(pid: u32) -> i32;
    fn EnumWindows(f: unsafe extern "system" fn(isize, isize) -> i32, l: isize) -> i32;
    fn GetWindowThreadProcessId(h: isize, pid: *mut u32) -> u32;
    fn IsWindowVisible(h: isize) -> i32;
    fn GetWindowRect(h: isize, r: *mut Rect) -> i32;
    fn GetClientRect(h: isize, r: *mut Rect) -> i32;
    fn ClientToScreen(h: isize, p: *mut Pt) -> i32;
    fn SetWindowPos(h: isize, apres: isize, x: i32, y: i32, cx: i32, cy: i32, f: u32) -> i32;
    fn GetDpiForWindow(h: isize) -> u32;
    fn IsZoomed(h: isize) -> i32;
    fn IsIconic(h: isize) -> i32;
    fn GetForegroundWindow() -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn GetCurrentProcessId() -> u32;
}

// ---------- Mode veille (lance cache par la coquille) ----------
static FENETRE: std::sync::atomic::AtomicIsize = std::sync::atomic::AtomicIsize::new(0);
static VEILLE_PID: AtomicU32 = AtomicU32::new(0);

#[link(name = "dwmapi")]
extern "system" {
    fn DwmSetWindowAttribute(h: isize, attr: u32, val: *const std::ffi::c_void, taille: u32) -> i32;
}

/// Masque ou montre la fenetre sans la cacher pour Windows : GPUI continue de tourner
/// (une fenetre cachee fige ses taches), mais rien n'apparait, ni dans la barre des taches.
fn voiler(h: isize, oui: bool) {
    if h == 0 { return; }
    let v: i32 = oui as i32;
    unsafe {
        if oui { DwmSetWindowAttribute(h, 13, &v as *const i32 as *const std::ffi::c_void, 4); }
        // Voilee, la fenetre quitte aussi la barre des taches et Alt+Tab : sinon on y voyait
        // deux Yorg (l'accueil et le lecteur en veille). WS_EX_TOOLWINDOW / WS_EX_APPWINDOW.
        let ex = GetWindowLongPtrW(h, -20);
        let nouveau = if oui { (ex | 0x80) & !0x40000 } else { (ex & !0x80) | 0x40000 };
        if nouveau != ex {
            SetWindowLongPtrW(h, -20, nouveau);
            // La barre des taches ne relit le style qu'a l'affichage : cacher puis remontrer,
            // sans effet visible puisque la fenetre est encore voilee.
            ShowWindow(h, 0);
            ShowWindow(h, 8);
        }
        if !oui { DwmSetWindowAttribute(h, 13, &v as *const i32 as *const std::ffi::c_void, 4); }
    }
}

#[link(name = "user32")]
extern "system" {
    fn ShowWindow(h: isize, cmd: i32) -> i32;
    fn SetForegroundWindow(h: isize) -> i32;
    fn GetWindowLongPtrW(h: isize, i: i32) -> isize;
    fn SetWindowLongPtrW(h: isize, i: i32, v: isize) -> isize;
}
#[link(name = "kernel32")]
extern "system" {
    fn OpenProcess(acces: u32, heriter: i32, pid: u32) -> isize;
    fn WaitForMultipleObjects(n: u32, h: *const isize, tous: i32, ms: u32) -> u32;
}

/// La fenetre de ce processus, visible ou non (la plus grande).
fn chercher_fenetre() -> isize {
    unsafe extern "system" fn rappel(h: isize, sortie: isize) -> i32 {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        if pid == GetCurrentProcessId() {
            let mut r = Rect::default();
            GetWindowRect(h, &mut r);
            let s = &mut *(sortie as *mut (isize, i64));
            let aire = (r.r - r.l) as i64 * (r.b - r.t) as i64;
            if aire > s.1 { *s = (h, aire); }
        }
        1
    }
    let mut s: (isize, i64) = (0, 0);
    unsafe { EnumWindows(rappel, &mut s as *mut (isize, i64) as isize); }
    s.0
}

/// Attend une demande de la coquille ; quitte si la coquille a disparu.
fn attendre_demande(pid: u32) -> bool {
    let nom: Vec<u16> = format!("Local\\LecteurPDF-ouvrir-{pid}").encode_utf16().chain(Some(0)).collect();
    unsafe {
        let evt = OpenEventW(0x0010_0000, 0, nom.as_ptr());
        let proc_ = OpenProcess(0x0010_0000, 0, pid);
        if evt == 0 || proc_ == 0 {
            std::process::exit(0);
        }
        let h = [evt, proc_];
        let r = WaitForMultipleObjects(2, h.as_ptr(), 0, u32::MAX);
        CloseHandle(evt);
        CloseHandle(proc_);
        if r != 0 {
            std::process::exit(0);
        }
    }
    true
}

/// Place la fenetre : zone cliente aux bornes donnees (pixels logiques), puis l'affiche.
fn placer_et_montrer(h: isize, b: [f32; 4], max: bool) {
    unsafe {
        if max {
            ShowWindow(h, 3);
        } else {
            if IsZoomed(h) != 0 { ShowWindow(h, 9); }
            let dpi = GetDpiForWindow(h).max(96) as f32;
            let s = |v: f32| (v * dpi / 96.0).round() as i32;
            let mut w = Rect::default();
            GetWindowRect(h, &mut w);
            let mut o = Pt::default();
            ClientToScreen(h, &mut o);
            let mut c = Rect::default();
            GetClientRect(h, &mut c);
            let (ol, ot) = (o.x - w.l, o.y - w.t);
            let (ew, eh) = ((w.r - w.l) - (c.r - c.l), (w.b - w.t) - (c.b - c.t));
            SetWindowPos(h, 0, s(b[0]) - ol, s(b[1]) - ot, s(b[2]) + ew, s(b[3]) + eh, 0x0004 | 0x0010);
        }
        voiler(h, false);
        PRINCIPALE_VISIBLE.store(true, Ordering::Relaxed);
        SetForegroundWindow(h);
    }
}
/// La fenetre principale (veille) est-elle affichee ?
static PRINCIPALE_VISIBLE: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);

/// Poignee Windows (HWND) d'une fenetre GPUI.
fn hwnd_de(window: &Window) -> isize {
    use raw_window_handle::{HasWindowHandle, RawWindowHandle};
    match HasWindowHandle::window_handle(window).map(|h| h.as_raw()) {
        Ok(RawWindowHandle::Win32(h)) => h.hwnd.get(),
        _ => 0,
    }
}

/// Ramene la fenetre au premier plan (restauree si elle etait reduite).
fn mettre_devant(h: isize) {
    if h == 0 { return; }
    unsafe {
        if IsIconic(h) != 0 { ShowWindow(h, 9); }
        SetForegroundWindow(h);
    }
}

/// Dossier des donnees (%APPDATA%\LecteurPDF).
fn dossier_donnees() -> PathBuf {
    fichier_recents().and_then(|r| r.parent().map(|p| p.to_path_buf())).unwrap_or_default()
}

/// Couverture d'un document (premiere page en petit), gardee pour l'accueil et les infos.
fn fichier_couverture(c: &PathBuf) -> PathBuf {
    let d = dossier_donnees().join("couvertures");
    let _ = fs::create_dir_all(&d);
    d.join(format!("{}.png", cle_fichier(c)))
}

fn enregistrer_couverture(doc: &gpui_pdf::Document, f: &PathBuf) {
    if let Some((w, hh, px)) = gpui_pdf::couverture_rgba(doc, 300.) {
        if let Some(im) = image::RgbaImage::from_raw(w, hh, px) {
            let _ = im.save_with_format(f, image::ImageFormat::Png);
        }
    }
}

/// Couvertures manquantes demandees par l'accueil, faites en arriere-plan.
fn produire_couvertures(liste: Vec<PathBuf>, cx: &mut App) {
    cx.background_executor().spawn(async move {
        for c in liste {
            let f = fichier_couverture(&c);
            if f.is_file() { continue; }
            let Ok(o) = fs::read(&c) else { continue };
            let Ok(doc) = gpui_pdf::parse_with_password(Arc::new(o), "") else { continue };
            enregistrer_couverture(&doc, &f);
        }
        liberer_memoire();
    })
    .detach();
}

// ---------- Surlignages, gardes par document ----------
#[derive(Clone)]
struct Surlignage {
    page: usize,
    occurrence: usize,
    couleur: String,
    citation: String,
}
fn fichier_surlignages(c: &PathBuf) -> PathBuf {
    let d = dossier_donnees().join("surlignages");
    let _ = fs::create_dir_all(&d);
    d.join(format!("{}.txt", cle_fichier(c)))
}
fn lire_surlignages(c: &PathBuf) -> Vec<Surlignage> {
    fs::read_to_string(fichier_surlignages(c)).unwrap_or_default().lines().filter_map(|l| {
        let mut t = l.splitn(4, '\t');
        Some(Surlignage {
            page: t.next()?.parse().ok()?,
            occurrence: t.next()?.parse().ok()?,
            couleur: t.next()?.to_string(),
            citation: t.next()?.to_string(),
        })
    }).collect()
}
fn ecrire_surlignages(c: &PathBuf, v: &[Surlignage]) {
    let f = fichier_surlignages(c);
    if v.is_empty() { let _ = fs::remove_file(f); return; }
    let t: Vec<String> = v.iter().map(|s| format!("{}\t{}\t{}\t{}", s.page, s.occurrence, s.couleur, s.citation)).collect();
    let _ = fs::write(f, t.join("\n"));
}
fn couleur_surlignage(nom: &str) -> Hsla {
    PdfView::COULEURS_SURLIGNAGE.iter().find(|c| c.0 == nom).map(|c| h(c.1)).unwrap_or(h(0xf5c518))
}

/// Ouvre un dossier, un fichier ou une adresse web avec Windows.
fn ouvrir_externe(cible: &str) {
    let _ = std::process::Command::new("explorer").arg(cible).spawn();
}
/// Montre le fichier selectionne dans l'Explorateur.
fn montrer_dans_explorateur(f: &PathBuf) {
    let _ = std::process::Command::new("explorer").arg(format!("/select,{}", f.display())).spawn();
}

/// Format de page lisible (A4, Letter...) depuis une taille en points.
fn format_papier((w, hh): (f32, f32)) -> String {
    let (a, b) = (w * 25.4 / 72., hh * 25.4 / 72.);
    let (c, l) = (a.min(b), a.max(b));
    let nom = [("A3", 297., 420.), ("A4", 210., 297.), ("A5", 148., 210.), ("Letter", 215.9, 279.4), ("Legal", 215.9, 355.6)]
        .iter().find(|(_, x, y)| (c - x).abs() < 3. && (l - y).abs() < 3.).map(|f| f.0);
    let mm = format!("{} × {} mm", a.round() as i32, b.round() as i32);
    match nom { Some(n) => format!("{n} · {mm}"), None => mm }
}
fn taille_lisible(o: u64) -> String {
    if o >= 1 << 20 { format!("{:.1} Mo", o as f64 / 1048576.).replace('.', ",") } else { format!("{} Ko", (o + 1023) / 1024) }
}
/// « aujourd'hui », « hier », « il y a 3 jours »... depuis une date en secondes.
fn depuis(secs: u64) -> String {
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let j = maintenant.saturating_sub(secs) / 86400;
    match j { 0 => "aujourd'hui".into(), 1 => "hier".into(), 2..=13 => format!("il y a {j} jours"), 14..=59 => format!("il y a {} semaines", j / 7), _ => format!("il y a {} mois", j / 30) }
}

/// Fenetres de document encore affichees (la principale si elle est montree, et les autres).
fn fenetres_visibles(cx: &App) -> usize {
    let principale = VEILLE_PID.load(Ordering::Relaxed) != 0;
    let autres = cx.windows().len().saturating_sub(principale as usize);
    autres + PRINCIPALE_VISIBLE.load(Ordering::Relaxed) as usize
}

/// Fenetre principale (visible) de ce processus.
fn fenetre_principale() -> isize {
    let f = FENETRE.load(Ordering::Relaxed);
    if f != 0 { return f; }
    unsafe extern "system" fn rappel(h: isize, sortie: isize) -> i32 {
        let mut pid = 0u32;
        GetWindowThreadProcessId(h, &mut pid);
        let mut r = Rect::default();
        GetWindowRect(h, &mut r);
        if pid == GetCurrentProcessId() && IsWindowVisible(h) != 0 && (r.r - r.l > 200 || IsIconic(h) != 0) {
            *(sortie as *mut isize) = h;
            return 0;
        }
        1
    }
    let mut h: isize = 0;
    unsafe { EnumWindows(rappel, &mut h as *mut isize as isize); }
    h
}

/// Zone cliente de la fenetre a l'ecran, en pixels logiques : x y largeur hauteur.
fn zone_cliente(h: isize) -> Option<[i32; 4]> {
    if h == 0 { return None; }
    unsafe {
        let dpi = GetDpiForWindow(h).max(96) as i32;
        let mut o = Pt::default();
        ClientToScreen(h, &mut o);
        let mut c = Rect::default();
        GetClientRect(h, &mut c);
        let l = |v: i32| (v * 96 + dpi / 2).div_euclid(dpi);
        Some([l(o.x), l(o.y), l(c.r - c.l), l(c.b - c.t)])
    }
}

/// Place la zone cliente exactement la ou la coquille etait (GPUI decale de quelques pixels).
fn caler_sur(bornes: [f32; 4]) {
    let h = fenetre_principale();
    if h == 0 || unsafe { IsZoomed(h) } != 0 { return; }
    unsafe {
        let dpi = GetDpiForWindow(h).max(96) as f32;
        let mut o = Pt::default();
        ClientToScreen(h, &mut o);
        let (vx, vy) = ((bornes[0] * dpi / 96.0).round() as i32, (bornes[1] * dpi / 96.0).round() as i32);
        let (dx, dy) = (vx - o.x, vy - o.y);
        if dx != 0 || dy != 0 {
            let mut r = Rect::default();
            GetWindowRect(h, &mut r);
            SetWindowPos(h, 0, r.l + dx, r.t + dy, 0, 0, 0x0001 | 0x0004 | 0x0010); // NOSIZE NOZORDER NOACTIVATE
        }
    }
}

/// Previent la coquille native que le visualiseur est affiche (elle peut se cacher).
fn signaler_coquille(nom: &str) {
    let n: Vec<u16> = nom.encode_utf16().chain(Some(0)).collect();
    unsafe {
        let h = OpenEventW(0x0002, 0, n.as_ptr());
        if h != 0 {
            SetEvent(h);
            CloseHandle(h);
        }
    }
}

/// Arguments passes par la coquille : --coquille NOM --bornes x y l h [--max] --barre 0|1 fichier
struct Args {
    coquille: Option<String>,
    bornes: Option<[f32; 4]>,
    max: bool,
    barre: bool,
    fichier: Option<PathBuf>,
    reglages: bool,
    attente: Option<u32>,
}

fn lire_args() -> Args {
    let v: Vec<String> = std::env::args().skip(1).collect();
    let mut a = Args { coquille: None, bornes: None, max: false, barre: true, fichier: None, reglages: false, attente: None };
    let mut i = 0;
    while i < v.len() {
        match v[i].as_str() {
            "--coquille" if i + 1 < v.len() => { a.coquille = Some(v[i + 1].clone()); i += 2; }
            "--bornes" if i + 4 < v.len() => {
                let n: Vec<f32> = v[i + 1..i + 5].iter().filter_map(|t| t.parse().ok()).collect();
                if n.len() == 4 { a.bornes = Some([n[0], n[1], n[2], n[3]]); }
                i += 5;
            }
            "--max" => { a.max = true; i += 1; }
            "--reglages" => { a.reglages = true; i += 1; }
            "--attente" if i + 1 < v.len() => { a.attente = v[i + 1].parse().ok(); i += 2; }
            "--barre" if i + 1 < v.len() => { a.barre = v[i + 1] != "0"; i += 2; }
            autre => { let p = PathBuf::from(autre); if p.is_file() { a.fichier = Some(p); } i += 1; }
        }
    }
    a
}
/// Plafond de memoire physique du visualiseur (ce que montre le Gestionnaire des taches).
/// Au-dela, Windows met les pages les moins utilisees en attente (elles restent en RAM
/// et reviennent instantanement) au lieu de laisser la consommation grimper.
/// LECTEUR_PLAFOND_MO permet de le changer (0 = sans plafond).
fn plafonner_memoire() {
    let mo: usize = std::env::var("LECTEUR_PLAFOND_MO").ok().and_then(|v| v.parse().ok()).unwrap_or(PLAFONDS[lire_reglages().plafond].1);
    if mo > 0 { appliquer_plafond(mo); }
}/// Rend a Windows les pages memoire que le lecteur n'utilise plus activement.
fn liberer_memoire() {
    unsafe {
        K32EmptyWorkingSet(GetCurrentProcess());
    }
}

// ---------- Palette (Quiet.md, echelle "craft") ----------
#[derive(Clone, Copy)]
struct Pal {
    laterale: Hsla,
    contenu: Hsla,
    fond_pages: Hsla,
    texte: Hsla,
    texte_doux: Hsla,
    texte_pale: Hsla,
    bordure: Hsla,
    survol: Hsla,
    actif: Hsla,
    accent: Hsla,
}

// ---------- Reglages : theme commun avec la coquille ----------
use yorg_commun::theme;
use theme::*;

// ---------- Bibliotheque et raccourcis : communs avec la coquille ----------
use yorg_commun::bibliotheque as biblio;
use biblio::*;
use yorg_commun::raccourcis;
use raccourcis::{touches, RACCOURCIS};

static CADRE_CLAIR: AtomicU32 = AtomicU32::new(0xf0f0f1);
static CADRE_SOMBRE: AtomicU32 = AtomicU32::new(0x18191b);

fn fichier_reglages() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("LecteurPDF");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("reglages.txt"))
}
fn lire_reglages() -> Reglages {
    Reglages::lire(&fichier_reglages().and_then(|f| fs::read_to_string(f).ok()).unwrap_or_default())
}
fn ecrire_reglages(r: &Reglages) {
    if let Some(f) = fichier_reglages() {
        let _ = fs::write(f, r.ecrire());
    }
}
/// Rend la couleur du cadre disponible a `palette`.
fn publier_cadre(r: &Reglages) {
    CADRE_CLAIR.store(r.cadre(false).0, Ordering::Relaxed);
    CADRE_SOMBRE.store(r.cadre(true).0, Ordering::Relaxed);
}
/// Fond du cadre : couleur unie ou degrade.
fn fond_cadre(r: &Reglages, sombre: bool) -> gpui::Background {
    match r.cadre(sombre) {
        (c, Some(c2)) => gpui::linear_gradient(
            r.direction,
            gpui::linear_color_stop(h(c), 0.),
            gpui::linear_color_stop(h(c2), 1.),
        ),
        (c, None) => h(c).into(),
    }
}
/// Tuile de grain du theme, en image pour GPUI.
fn image_grain(r: &Reglages, sombre: bool) -> Option<Arc<RenderImage>> {
    let px = tuile_grain(r, sombre)?;
    let im = image::RgbaImage::from_raw(TUILE, TUILE, px)?;
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(im)])))
}
fn h(c: u32) -> Hsla { rgb(c).into() }fn ha(c: u32) -> Hsla { rgba(c).into() }

fn palette(sombre: bool) -> Pal {
    if sombre {
        Pal {
            laterale: h(CADRE_SOMBRE.load(Ordering::Relaxed)), contenu: h(0x1f2225), fond_pages: h(0x1a1c1e),
            texte: h(0xeaebeb), texte_doux: h(0x9c9fa0), texte_pale: h(0x737477),
            bordure: ha(0xffffff14), survol: ha(0xffffff0f), actif: ha(0xffffff1c),
            accent: h(0x3a85f7),
        }
    } else {
        Pal {
            laterale: h(CADRE_CLAIR.load(Ordering::Relaxed)), contenu: h(0xffffff), fond_pages: h(0xf4f4f5),
            texte: h(0x1f2225), texte_doux: h(0x5d6064), texte_pale: h(0x9c9fa0),
            bordure: ha(0x00000012), survol: ha(0x0000000b), actif: ha(0x00000014),
            accent: h(0x3a85f7),
        }
    }
}

// ---------- Fichiers recents ----------
fn fichier_recents() -> Option<PathBuf> {
    let dir = PathBuf::from(std::env::var_os("APPDATA")?).join("LecteurPDF");
    let _ = fs::create_dir_all(&dir);
    Some(dir.join("recents.txt"))
}
fn lire_recents() -> Vec<PathBuf> {
    let Some(f) = fichier_recents() else { return vec![] };
    fs::read_to_string(f).unwrap_or_default().lines().map(PathBuf::from)
        .filter(|p| p.is_file()).take(MAX_RECENTS).collect()
}
fn ecrire_recents(liste: &[PathBuf]) {
    if let Some(f) = fichier_recents() {
        let txt: Vec<String> = liste.iter().map(|p| p.to_string_lossy().into_owned()).collect();
        let _ = fs::write(f, txt.join("\n"));
    }
}
// ---------- Position de lecture et signets, par document ----------
/// Fichier « chemin<TAB>valeur » : une ligne par document, la plus recente en tete.
fn lire_table(nom: &str) -> Vec<(String, String)> {
    let Some(f) = fichier_recents().and_then(|r| r.parent().map(|p| p.join(nom))) else { return vec![] };
    fs::read_to_string(f).unwrap_or_default().lines()
        .filter_map(|l| l.split_once('\t').map(|(a, b)| (a.to_string(), b.to_string()))).collect()
}
fn ecrire_entree(nom: &str, chemin: &PathBuf, valeur: Option<String>) {
    let cle = chemin.to_string_lossy().into_owned();
    let mut t = lire_table(nom);
    t.retain(|(c, _)| c != &cle);
    if let Some(v) = valeur { t.insert(0, (cle, v)); }
    t.truncate(300);
    if let Some(f) = fichier_recents().and_then(|r| r.parent().map(|p| p.join(nom))) {
        let txt: Vec<String> = t.iter().map(|(a, b)| format!("{a}\t{b}")).collect();
        let _ = fs::write(f, txt.join("\n"));
    }
}
fn lire_entree(nom: &str, chemin: &PathBuf) -> Option<String> {
    let cle = chemin.to_string_lossy();
    lire_table(nom).into_iter().find(|(c, _)| *c == cle).map(|(_, v)| v)
}
/// Position : « page zoom » ; zoom = L (largeur), P (page entiere) ou un facteur.
fn lire_position(chemin: &PathBuf) -> Option<(usize, String)> {
    let v = lire_entree("positions.txt", chemin)?;
    let mut t = v.split_whitespace();
    let p = t.next()?.parse().ok()?;
    Some((p, t.next()?.to_string()))
}
fn lire_signets(chemin: &PathBuf) -> Vec<usize> {
    lire_entree("signets.txt", chemin).unwrap_or_default().split(',').filter_map(|s| s.parse().ok()).collect()
}

fn nom_court(p: &PathBuf) -> SharedString {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
}
fn est_pdf(p: &PathBuf) -> bool {
    p.extension().map(|e| e.eq_ignore_ascii_case("pdf")).unwrap_or(false)
}
fn est_sombre(window: &Window) -> bool {
    matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

fn icone(nom: &'static str, couleur: Hsla, taille: f32) -> impl IntoElement {
    svg().path(SharedString::new_static(nom)).size(px(taille)).flex_none().text_color(couleur)
}

/// Etat du document affiche, lu dans la vue PDF a chaque rendu.
#[derive(Clone, PartialEq)]
struct Etat {
    charge: bool,
    page: usize,
    total: usize,
    zoom: f32,
    largeur: bool,
    entiere: bool,
    sommaire_dispo: bool,
    sommaire: bool,
    recherche: bool,
    selection: bool,
    saisie_page: Option<String>,
    requete: String,
    statut: String,
    signet: bool,
    rotation: u8,
}

struct Lecteur {
    focus: FocusHandle,
    sombre: Rc<Cell<bool>>,
    vue: Option<Entity<PdfView>>,
    courant: Option<PathBuf>,
    recents: Vec<PathBuf>,
    /// Bibliotheque : dossiers suivis et fichiers ajoutes (barre laterale).
    biblio: Bibliotheque,
    /// Panneau d'infos du document, a droite (Ctrl+I).
    infos: bool,
    infos_doc: Option<gpui_pdf::InfosPdf>,
    surlignages: Vec<Surlignage>,
    menu_surl: Option<(u64, gpui::Point<gpui::Pixels>)>,
    /// Mode lecture : barre laterale montree par-dessus (bord gauche ou Ctrl+B).
    gauche_zen: bool,
    /// Compteur des fermetures : une demande arrivee entre-temps annule le voile differe.
    fermeture: u32,
    couverture_faite: bool,
    barre: bool,
    aide: bool,
    plein_ecran: bool,
    coquille: bool,
    liberation: Option<Task<()>>,
    reduction: Option<Task<()>>,
    reglages: Reglages,
    systeme_sombre: bool,
    panneau_reglages: bool,
    /// Ouvert par la coquille seulement pour les reglages : on y retourne a la fermeture.
    mode_reglages: bool,
    grain: Option<((u8, usize, bool), Arc<RenderImage>)>,
    glisse: Option<Curseur>,
    bornes_curseurs: Rc<std::cell::RefCell<std::collections::HashMap<u8, Bounds<gpui::Pixels>>>>,
    rubrique: usize,
    zoom_en_attente: bool,
    dernier_etat: Option<Etat>,
    precedente: Option<Entity<PdfView>>,
    signets: Vec<usize>,
    reprise: Option<(usize, String)>,
    zen: bool,
    barre_zen: bool,
    menu_aff: Option<gpui::Point<gpui::Pixels>>,
    /// Fenetre ouverte en plus de la principale (Ctrl+N, Ctrl+clic, Explorateur).
    secondaire: bool,
    bascule_t: Option<std::time::Instant>,
    _abonnements: Vec<Subscription>,
}

impl Lecteur {
    fn new(initial: Option<PathBuf>, coquille: bool, barre: bool, reglages_ouverts: bool, secondaire: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Mode veille : voiler la fenetre avant son premier affichage (aucun eclair a l'ecran).
        if VEILLE_PID.load(Ordering::Relaxed) != 0 && !secondaire {
            let h = chercher_fenetre();
            FENETRE.store(h, Ordering::Relaxed);
            voiler(h, true);
        }
        let reglages = lire_reglages();
        publier_cadre(&reglages);
        let systeme_sombre = est_sombre(window);
        let sombre = Rc::new(Cell::new(match reglages.apparence { 1 => false, 2 => true, _ => systeme_sombre }));
        let apparence = cx.observe_window_appearance(window, |this: &mut Lecteur, window, cx| {
            this.systeme_sombre = est_sombre(window);
            this.appliquer_reglages(cx);
        });
        // Fenetre en arriere-plan : on rend la memoire inutilisee a Windows.
        // Au retour dans la fenetre, la bibliotheque est relue (dossiers suivis a jour).
        let activation = cx.observe_window_activation(window, |this: &mut Lecteur, window, cx| {
            if !window.is_window_active() {
                liberer_memoire();
            } else {
                this.biblio = Bibliotheque::lire(&dossier_donnees());
                cx.notify();
            }
        });
        // La croix de la fenetre : comme Ctrl+W (la fenetre principale se cache et rend la
        // main a l'accueil ; une autre fenetre se ferme).
        if VEILLE_PID.load(Ordering::Relaxed) != 0 {
            let moi = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                let _ = moi.update(cx, |this, cx| this.fermer(window, cx));
                false
            });
        }        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            focus, sombre, vue: None, courant: None, recents: lire_recents(),
            biblio: Bibliotheque::lire(&dossier_donnees()), infos: false, infos_doc: None, surlignages: Vec::new(),
            menu_surl: None, gauche_zen: false, fermeture: 0, couverture_faite: false,
            barre, aide: false, plein_ecran: false, coquille, liberation: None, reduction: None,
            reglages, systeme_sombre, panneau_reglages: reglages_ouverts, mode_reglages: reglages_ouverts, grain: None,
            glisse: None, bornes_curseurs: Rc::default(), rubrique: 0, zoom_en_attente: false, dernier_etat: None, precedente: None, bascule_t: None,
            signets: Vec::new(), reprise: None, zen: false, barre_zen: false, menu_aff: None,
            secondaire,
            _abonnements: vec![apparence, activation],
        };
        // Fenetre reduite : les images des pages sont liberees ; elles se redessinent
        // quand la fenetre revient. Verification legere toutes les 2 secondes.
        this.reduction = Some(cx.spawn_in(window, async move |this, cx| loop {
            cx.background_executor().timer(Duration::from_secs(2)).await;
            let vivant = this.update_in(cx, |this, window, cx| {
                let reduite = unsafe { IsIconic(hwnd_de(window)) } != 0;
                if let Some(v) = this.vue.clone() {
                    let suspendu = v.read(cx).est_suspendu();
                    if reduite && !suspendu {
                        v.update(cx, |v, cx| v.liberer_images(window, cx));
                        liberer_memoire();
                    } else if !reduite && suspendu {
                        v.update(cx, |v, cx| v.reprendre(cx));
                    }
                }
            });
            if vivant.is_err() {
                break;
            }
        }));
        if let Some(p) = initial {
            this.ouvrir_chemin(p, window, cx);
        }
        this
    }

    /// Applique les reglages (couleur, apparence...) et previent la vue PDF.
    fn appliquer_reglages(&mut self, cx: &mut Context<Self>) {
        publier_cadre(&self.reglages);
        appliquer_plafond(PLAFONDS[self.reglages.plafond].1);
        let (f, m) = (self.reglages.couleur_pages as u8, self.reglages.mise_en_page as u8);
        if let Some(v) = self.vue.clone() {
            v.update(cx, |v, cx| { v.set_filtre(f, cx); v.set_mise_en_page(m, cx); });
        }
        self.sombre.set(match self.reglages.apparence { 1 => false, 2 => true, _ => self.systeme_sombre });
        if let Some(v) = self.vue.clone() {
            v.update(cx, |_, cx| cx.notify());
        }
        cx.notify();
    }

    fn changer_reglage(&mut self, f: impl FnOnce(&mut Reglages), cx: &mut Context<Self>) {
        f(&mut self.reglages);
        ecrire_reglages(&self.reglages);
        self.appliquer_reglages(cx);
        Self::diffuser_reglages(cx);
    }

    /// Les reglages sont communs : toutes les fenetres les relisent.
    fn diffuser_reglages(cx: &mut Context<Self>) {
        cx.defer(|cx| {
            for w in cx.windows() {
                if let Some(h) = w.downcast::<Lecteur>() {
                    let _ = h.update(cx, |t, _, cx| {
                        t.reglages = lire_reglages();
                        t.appliquer_reglages(cx);
                    });
                }
            }
        });
    }

    fn marge(&self) -> f32 {
        if self.plein_ecran { 0. } else { MARGES[self.reglages.marge].1 }
    }

    fn fermer_reglages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panneau_reglages = false;
        // Ouvert depuis la coquille sans document : on lui rend la main.
        if self.mode_reglages && self.coquille && self.vue.is_none() {
            self.fermer(window, cx);
            return;
        }
        self.mode_reglages = false;
        self.refocaliser(window, cx);
        cx.notify();
    }

    /// Tuile de grain a jour pour les reglages et l'apparence actuels.
    fn tuile(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let cle = (self.reglages.force_grain(), self.reglages.type_grain, self.sombre.get());
        if cle.0 == 0 {
            if let Some((_, t)) = self.grain.take() { cx.drop_image(t, Some(window)); }
            return None;
        }
        if self.grain.as_ref().map(|g| g.0) != Some(cle) {
            if let Some((_, t)) = self.grain.take() { cx.drop_image(t, Some(window)); }
            self.grain = Some((cle, image_grain(&self.reglages, cle.2)?));
        }
        self.grain.as_ref().map(|g| g.1.clone())
    }

    /// Couche de grain sur le cadre : une tuile de 128 px repetee.
    fn couche_grain(&mut self, window: &mut Window, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let tuile = self.tuile(window, cx)?;
        let taille = window.viewport_size();
        Some(mosaique(tuile, f32::from(taille.width), f32::from(taille.height)).into_any_element())
    }

    /// Ctrl+D : ajoute ou retire un signet sur la page affichee.
    fn basculer_signet(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
        let page = v.read(cx).page_courante();
        if let Some(k) = self.signets.iter().position(|p| *p == page) {
            self.signets.remove(k);
        } else {
            self.signets.push(page);
            self.signets.sort_unstable();
        }
        let txt: Vec<String> = self.signets.iter().map(|p| p.to_string()).collect();
        ecrire_entree("signets.txt", &c, (!txt.is_empty()).then(|| txt.join(",")));
        let s = self.signets.clone();
        v.update(cx, |v, cx| v.set_signets(s, cx));
        self.dernier_etat = None;
        cx.notify();
    }

    /// Mode lecture : sans barre laterale ni barre du haut (elle revient en haut de l'ecran).
    fn basculer_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zen = !self.zen;
        self.barre_zen = false;
        self.gauche_zen = false;
        self.menu_aff = None;
        self.refocaliser(window, cx);
        cx.notify();
    }

    fn changer_affichage(&mut self, couleur: Option<usize>, mise: Option<usize>, cx: &mut Context<Self>) {
        if let Some(c) = couleur { self.reglages.couleur_pages = c; }
        if let Some(m) = mise { self.reglages.mise_en_page = m; }
        ecrire_reglages(&self.reglages);
        let (f, m) = (self.reglages.couleur_pages as u8, self.reglages.mise_en_page as u8);
        if let Some(v) = self.vue.clone() {
            v.update(cx, |v, cx| { v.set_filtre(f, cx); v.set_mise_en_page(m, cx); });
        }
        cx.notify();
    }

    /// Menu « Affichage » : couleur des pages, mise en page, rotation.
    fn menu_affichage(&self, pos: gpui::Point<gpui::Pixels>, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let r = self.reglages;
        let titre = |t: &'static str| div().px(px(10.)).pt(px(8.)).pb(px(4.)).text_size(px(11.)).text_color(p.texte_pale).child(t);
        let option = |id: &'static str, k: usize, nom: &'static str, actif: bool| {
            div().id((id, k)).flex().items_center().gap(px(8.)).mx(px(4.)).px(px(8.)).h(px(28.)).rounded(px(6.))
                .cursor_pointer().hover(move |s| s.bg(p.survol)).text_color(p.texte)
                .child(div().w(px(14.)).child(if actif { icone("i/coche.svg", p.accent, 14.).into_any_element() } else { div().into_any_element() }))
                .child(nom)
        };
        let mut menu = div().w(px(210.)).py(px(4.)).rounded(px(10.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
            .flex().flex_col()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(titre("Couleur des pages"));
        for (k, nom) in COULEURS_PAGES.iter().enumerate() {
            menu = menu.child(option("aff-couleur", k, nom, r.couleur_pages == k)
                .on_click(cx.listener(move |this, _, _, cx| this.changer_affichage(Some(k), None, cx))));
        }
        menu = menu.child(titre("Mise en page"));
        for (k, nom) in MISES_EN_PAGE.iter().enumerate() {
            menu = menu.child(option("aff-mise", k, nom, r.mise_en_page == k)
                .on_click(cx.listener(move |this, _, _, cx| this.changer_affichage(None, Some(k), cx))));
        }
        menu = menu.child(div().mx(px(8.)).my(px(4.)).h(px(1.)).bg(p.bordure))
            .child(option("aff-tourner", 0, "Tourner d'un quart de tour", false)
                .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child("R"))
                .on_click(sur_vue(|v, cx| v.tourner(cx), cx)));
        gpui::deferred(
            div().absolute().inset_0()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| { this.menu_aff = None; cx.notify(); }))
                .child(gpui::anchored().position(pos).child(menu)),
        ).with_priority(3)
    }

    fn ouvrir_reglages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.panneau_reglages = true;
        self.aide = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }
    fn ouvrir_chemin(&mut self, chemin: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if !chemin.is_file() || self.courant.as_ref() == Some(&chemin) {
            return;
        }
        // Le document precedent reste affiche par-dessus tant que le nouveau n'a pas dessine
        // sa premiere page : on passe de l'un a l'autre d'un coup, sans ecran vide.
        if let Some(vieille) = self.precedente.take() {
            vieille.update(cx, |v, cx| v.release(window, cx));
        }
        self.precedente = self.vue.take();
        if self.precedente.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(700)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            self.bascule_t = Some(std::time::Instant::now());
        }
        let sombre = self.sombre.clone();
        let style = Rc::new(move || {
            let p = palette(sombre.get());
            PdfStyle {
                bg: gpui::transparent_black(), surface: p.contenu, border: p.bordure, placeholder_bg: p.survol,
                placeholder_fg: p.texte_pale, header_fg: p.texte, header_muted: p.texte_doux,
            }
        });
        let c = chemin.clone();
        let c2 = chemin.clone();
        let (filtre, mise) = (self.reglages.couleur_pages as u8, self.reglages.mise_en_page as u8);
        self.signets = lire_signets(&chemin);
        let signets = self.signets.clone();
        self.reprise = lire_position(&chemin);
        let moi = cx.entity().downgrade();
        let vue = cx.new(|cx| {
            let mut v = PdfView::new(c, style, Rc::new(|| 1.0), cx);
            v.set_header_visible(false, cx);
            v.set_nom_document(nom_court(&c2).to_string());
            v.set_filtre(filtre, cx);
            v.set_mise_en_page(mise, cx);
            v.set_signets(signets.clone(), cx);
            // Surlignages : la barre de selection en cree, un clic dessus ouvre leur menu.
            let m1 = moi.clone();
            v.set_on_create_highlight(Rc::new(move |pg: usize, q: String, occ: usize, coul: SharedString, _: &mut Window, cx: &mut App| {
                let _ = m1.update(cx, |this, cx| this.ajouter_surlignage(pg, q, occ, coul.to_string(), cx));
            }));
            let m2 = moi.clone();
            v.set_on_highlight(Rc::new(move |id: u64, window: &mut Window, cx: &mut App| {
                let pos = window.mouse_position();
                let _ = m2.update(cx, |this, cx| { this.menu_surl = Some((id, pos)); cx.notify(); });
            }));
            v
        });
        self.surlignages = lire_surlignages(&chemin);
        self.infos_doc = None;
        self.menu_surl = None;
        self.couverture_faite = false;
        // La barre de titre suit l'etat du document (page courante, zoom...).
        self._abonnements.truncate(2);
        // La barre ne se redessine que si l'etat du document change (pas a chaque image du defilement).
        self._abonnements.push(cx.observe(&vue, |this: &mut Lecteur, _, cx| {
            let e = this.etat(cx);
            // La position de lecture est gardee a chaque changement de page ou de zoom.
            if let (Some(n), Some(c)) = (&e, this.courant.clone()) {
                let a = this.dernier_etat.as_ref();
                let change = a.is_none_or(|a| a.page != n.page || a.zoom != n.zoom || a.largeur != n.largeur || a.entiere != n.entiere);
                if n.charge && this.reprise.is_none() && this.precedente.is_none() && change {
                    let z = if n.largeur { "L".to_string() } else if n.entiere { "P".to_string() } else { format!("{:.3}", n.zoom) };
                    ecrire_entree("positions.txt", &c, Some(format!("{} {} {}", n.page.saturating_sub(1), z, n.total)));
                }
            }
            if e.as_ref().is_some_and(|e| e.charge) && !this.couverture_faite {
                this.couverture_faite = true;
                this.produire_couverture(cx);
            }
            if e != this.dernier_etat || this.precedente.is_some() {
                this.dernier_etat = e;
                cx.notify();
            }
        }));
        window.focus(&vue.focus_handle(cx), cx);
        self.vue = Some(vue);
        self.pousser_surlignages(cx);
        window.set_window_title(&format!("{} - Yorg", nom_court(&chemin)));
        self.recents.retain(|p| p != &chemin);
        self.recents.insert(0, chemin.clone());
        self.recents.truncate(MAX_RECENTS);
        ecrire_recents(&self.recents);
        if self.reglages.ajout_auto && self.biblio.ajouter_fichier(&chemin) {
            self.biblio.ecrire(&dossier_donnees());
        }
        let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        ecrire_entree("ouvertures.txt", &chemin, Some(maintenant.to_string()));
        self.courant = Some(chemin);
        self.zoom_en_attente = self.reprise.is_none() && self.reglages.zoom_ouverture != 0;
        cx.notify();
    }

    /// Mode veille : la coquille demande d'afficher un document (ou les reglages).
    /// Mode veille : la coquille demande d'afficher un document (ou les reglages).
    fn recevoir_demande(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Une fermeture en cours (voir `fermer`) est annulee : la fenetre resservira.
        self.fermeture += 1;
        let txt = fs::read_to_string(dossier_donnees().join("demande.txt")).unwrap_or_default();
        let mut lignes = txt.lines();
        let n: Vec<f32> = lignes.next().unwrap_or("").split_whitespace().filter_map(|t| t.parse().ok()).collect();
        let mode = lignes.next().unwrap_or("").trim().to_string();
        let chemin = lignes.next().map(|s| PathBuf::from(s.trim()));
        if n.len() < 6 { return; }
        // Couvertures manquantes de la bibliotheque, demandees par l'accueil.
        if mode == "couvertures" {
            let liste: Vec<PathBuf> = txt.lines().skip(2).map(|l| PathBuf::from(l.trim())).filter(|p| p.is_file()).collect();
            produire_couvertures(liste, cx);
            return;
        }
        self.aide = false;
        // Yorg n'a qu'une fenetre : un document de plus (Explorateur, « Ouvrir avec ») s'ouvre
        // dans la fenetre deja affichee, et un nouveau lancement la ramene au premier plan.
        if mode == "ici" || mode == "nouvelle" || mode == "devant" {
            if let Some(c) = chemin.filter(|c| c.is_file()) {
                self.panneau_reglages = false;
                self.mode_reglages = false;
                self.ouvrir_chemin(c, window, cx);
            }
            mettre_devant(fenetre_principale());
            cx.notify();
            return;
        }
        self.barre = n[5] != 0.;
        self.reglages = lire_reglages();
        self.appliquer_reglages(cx);
        self.biblio = Bibliotheque::lire(&dossier_donnees());
        if mode == "reglages" {
            self.mode_reglages = true;
            self.ouvrir_reglages(window, cx);
        } else if let Some(c) = chemin {
            self.panneau_reglages = false;
            self.mode_reglages = false;
            self.ouvrir_chemin(c, window, cx);
        }
        cx.notify();
        // La fenetre n'apparait qu'une fois la premiere page dessinee (400 ms au plus),
        // puis la coquille se cache : aucun ecran vide entre les deux.
        let pid = VEILLE_PID.load(Ordering::Relaxed);
        let bornes = [n[0], n[1], n[2], n[3]];
        let max = n[4] != 0.;
        cx.spawn(async move |this, cx| {
            let debut = std::time::Instant::now();
            loop {
                cx.background_executor().timer(Duration::from_millis(15)).await;
                let pret = this.update(cx, |this, cx| {
                    cx.notify();
                    this.vue.as_ref().map(|v| v.read(cx).pret_a_afficher()).unwrap_or(true)
                }).unwrap_or(true);
                if pret || debut.elapsed() > Duration::from_millis(400) { break; }
            }
            placer_et_montrer(fenetre_principale(), bornes, max);
            cx.background_executor().timer(Duration::from_millis(40)).await;
            signaler_coquille(&format!("Local\\LecteurPDF-pret-{pid}"));
        })
        .detach();
    }

    fn ecrire_fenetre(&self, window: &Window) {
        let (b, max) = match window.window_bounds() {
            WindowBounds::Maximized(b) => (b, 1),
            WindowBounds::Fullscreen(b) => (b, 0),
            WindowBounds::Windowed(b) => (b, 0),
        };
        let f = |v: gpui::Pixels| f32::from(v).round() as i32;
        // Fenetre normale : on mesure la zone cliente reelle (pas de derive a chaque aller-retour).
        let z = if max == 0 { zone_cliente(hwnd_de(window)) } else { None }
            .unwrap_or([f(b.origin.x), f(b.origin.y), f(b.size.width), f(b.size.height)]);
        if let Some(d) = fichier_recents().and_then(|r| r.parent().map(|p| p.join("fenetre.txt"))) {
            let _ = fs::write(d, format!("{} {} {} {} {} {}", z[0], z[1], z[2], z[3], max, self.barre as u8));
        }
    }

    fn fermer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let veille = VEILLE_PID.load(Ordering::Relaxed);
        // Mode veille : l'accueil reapparait d'abord, a la meme place, et le lecteur ne se
        // voile qu'ensuite. Dans l'autre ordre on voyait le bureau un instant (clignotement).
        if veille != 0 {
            self.ecrire_fenetre(window);
            unsafe { AllowSetForegroundWindow(u32::MAX); }
            PRINCIPALE_VISIBLE.store(false, Ordering::Relaxed);
            signaler_coquille(&format!("Local\\LecteurPDF-retour-{veille}"));
            self.fermeture += 1;
            let n = self.fermeture;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.fermeture != n || PRINCIPALE_VISIBLE.load(Ordering::Relaxed) { return; }
                    voiler(fenetre_principale(), true);
                    for v in [this.vue.take(), this.precedente.take()].into_iter().flatten() {
                        v.update(cx, |v, cx| v.release(window, cx));
                    }
                    this._abonnements.truncate(2);
                    this.courant = None;
                    this.dernier_etat = None;
                    this.panneau_reglages = false;
                    this.mode_reglages = false;
                    this.aide = false;
                    this.infos_doc = None;
                    this.surlignages.clear();
                    this.menu_surl = None;
                    this.menu_aff = None;
                    window.set_window_title("Yorg");
                    cx.notify();
                });
                cx.background_executor().timer(Duration::from_millis(800)).await;
                liberer_memoire();
            })
            .detach();
            return;
        }
        // Lance par la coquille : on lui rend la main a la meme place, puis on quitte.
        if self.coquille {
            self.ecrire_fenetre(window);
            unsafe { AllowSetForegroundWindow(u32::MAX); }
            std::process::exit(10);
        }
        for v in [self.vue.take(), self.precedente.take()].into_iter().flatten() {
            v.update(cx, |v, cx| v.release(window, cx));
        }
        self._abonnements.truncate(2);
        self.courant = None;
        window.set_window_title("Yorg");
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Ctrl+O : un ou plusieurs PDF ; ils rejoignent la bibliotheque et le premier s'ouvre.
    fn demander_fichier(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: true, directories: false, multiple: true, prompt: Some("Ouvrir".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(chemins))) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.recevoir_chemins(chemins, true, window, cx));
        })
        .detach();
    }

    /// Ctrl+Maj+O : un dossier suivi ; ses PDF apparaissent dans la bibliotheque.
    fn demander_dossier(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions {
            files: false, directories: true, multiple: true, prompt: Some("Ajouter".into()),
        });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(chemins))) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.recevoir_chemins(chemins, false, window, cx));
        })
        .detach();
    }

    /// Fichiers ou dossiers choisis ou deposes : tout rejoint la bibliotheque ; avec
    /// `ouvrir`, le premier PDF s'ouvre.
    fn recevoir_chemins(&mut self, chemins: Vec<PathBuf>, ouvrir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut premier = None;
        for c in &chemins {
            if c.is_dir() {
                self.biblio.ajouter_dossier(c);
            } else if est_pdf(c) {
                self.biblio.ajouter_fichier(c);
                if premier.is_none() { premier = Some(c.clone()); }
            }
        }
        self.biblio.ecrire(&dossier_donnees());
        if let (true, Some(p)) = (ouvrir, premier) {
            self.panneau_reglages = false;
            self.mode_reglages = false;
            self.ouvrir_chemin(p, window, cx);
        }
        cx.notify();
    }

    fn retirer_fichier(&mut self, chemin: &PathBuf, cx: &mut Context<Self>) {
        self.biblio.fichiers.retain(|p| p != chemin);
        self.biblio.ecrire(&dossier_donnees());
        cx.notify();
    }

    fn retirer_dossier(&mut self, k: usize, cx: &mut Context<Self>) {
        if k < self.biblio.dossiers.len() { self.biblio.dossiers.remove(k); }
        self.biblio.ecrire(&dossier_donnees());
        cx.notify();
    }

    fn basculer_dossier(&mut self, k: usize, cx: &mut Context<Self>) {
        if let Some(d) = self.biblio.dossiers.get_mut(k) { d.ouvert = !d.ouvert; }
        self.biblio.ecrire(&dossier_donnees());
        cx.notify();
    }

    // ----- Surlignages -----
    /// Donne les surlignages a la vue. Differe : la vue peut etre en pleine mise a jour
    /// (clic dans sa barre de selection), on ne peut pas la modifier a ce moment-la.
    fn pousser_surlignages(&self, cx: &mut Context<Self>) {
        let Some(v) = self.vue.clone() else { return };
        let hl: Vec<gpui_pdf::Highlight> = self.surlignages.iter().enumerate().map(|(i, s)| gpui_pdf::Highlight {
            id: i as u64, page: s.page, quote: s.citation.clone(), occurrence: s.occurrence,
            color: couleur_surlignage(&s.couleur), region: None,
        }).collect();
        cx.defer(move |cx| v.update(cx, |v, cx| v.set_highlights(hl, cx)));
    }

    fn ajouter_surlignage(&mut self, page: usize, citation: String, occurrence: usize, couleur: String, cx: &mut Context<Self>) {
        let citation = citation.replace(['\t', '\n', '\r'], " ");
        if citation.trim().is_empty() { return; }
        self.surlignages.push(Surlignage { page, occurrence, couleur, citation });
        self.surlignages.sort_by_key(|s| s.page);
        if let Some(c) = &self.courant { ecrire_surlignages(c, &self.surlignages); }
        self.pousser_surlignages(cx);
        cx.notify();
    }

    /// Nouvelle couleur (Some) ou suppression (None) d'un surlignage.
    fn changer_surlignage(&mut self, i: usize, couleur: Option<String>, cx: &mut Context<Self>) {
        match couleur {
            Some(c) => if let Some(s) = self.surlignages.get_mut(i) { s.couleur = c; },
            None => if i < self.surlignages.len() { self.surlignages.remove(i); },
        }
        self.menu_surl = None;
        if let Some(c) = &self.courant { ecrire_surlignages(c, &self.surlignages); }
        self.pousser_surlignages(cx);
        cx.notify();
    }

    /// Les surlignages en Markdown, dans le presse-papiers.
    fn exporter_surlignages(&self, cx: &mut Context<Self>) {
        let nom = self.courant.as_ref().map(nom_court).unwrap_or_default();
        let mut t = format!("# {nom}\n\n");
        for s in &self.surlignages {
            t += &format!("> {}\n\n(page {})\n\n", s.citation.trim(), s.page + 1);
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
    }

    /// Couverture du document ouvert (une fois), pour l'accueil et le panneau d'infos.
    fn produire_couverture(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
        let f = fichier_couverture(&c);
        if f.is_file() { return; }
        let Some(doc) = v.read(cx).document() else { return };
        cx.spawn(async move |this, cx| {
            let f2 = f.clone();
            cx.background_executor().spawn(async move { enregistrer_couverture(&doc, &f2) }).await;
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn basculer_infos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.infos = !self.infos;
        self.infos_doc = None;
        self.refocaliser(window, cx);
        cx.notify();
    }

    fn refocaliser(&self, window: &mut Window, cx: &mut App) {
        match &self.vue {
            Some(v) => window.focus(&v.focus_handle(cx), cx),
            None => window.focus(&self.focus, cx),
        }
    }

    /// Apres 1,5 s sans activite, la memoire inutilisee est rendue a Windows.
    fn planifier_liberation(&mut self, cx: &mut Context<Self>) {
        // Seulement si la fenetre n'est plus au premier plan : purger pendant la lecture
        // obligerait Windows a recharger la memoire au geste suivant (petit a-coup).
        self.liberation = Some(cx.spawn(async move |_, cx| {
            cx.background_executor().timer(Duration::from_millis(1500)).await;
            // Une de nos fenetres au premier plan : on ne purge pas.
            let mut pid = 0u32;
            unsafe { GetWindowThreadProcessId(GetForegroundWindow(), &mut pid); }
            if pid != unsafe { GetCurrentProcessId() } {
                liberer_memoire();
            }
        }));
    }

    fn etat(&self, cx: &App) -> Option<Etat> {
        let v = self.precedente.as_ref().or(self.vue.as_ref())?.read(cx);
        Some(Etat {
            charge: v.is_loaded(),
            page: v.current_page_number(),
            total: v.page_count(),
            zoom: v.zoom_factor(),
            largeur: v.fits_width(),
            entiere: v.fits_page(),
            sommaire_dispo: v.has_outline(),
            sommaire: v.is_toc_open(),
            recherche: v.is_search_open(),
            selection: v.is_selecting(),
            saisie_page: v.page_input_text(),
            requete: v.search_query_text(),
            statut: v.search_status(),
            signet: self.signets.contains(&v.page_courante()),
            rotation: v.rotation(),
        })
    }
}

/// Un bouton de la barre : execute une action sur la vue PDF puis lui rend le clavier.
fn sur_vue<F: Fn(&mut PdfView, &mut Context<PdfView>) + 'static>(
    f: F,
    cx: &mut Context<Lecteur>,
) -> Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static> {
    Box::new(cx.listener(move |this: &mut Lecteur, _: &ClickEvent, window, cx| {
        if let Some(v) = this.vue.clone() {
            v.update(cx, |v, cx| f(v, cx));
            window.focus(&v.focus_handle(cx), cx);
        }
    }))
}

/// Bulle d'aide affichee au survol d'un bouton.
struct Bulle(SharedString, Pal);
impl Render for Bulle {
    fn render(&mut self, _: &mut Window, _: &mut Context<Self>) -> impl IntoElement {
        let p = self.1;
        div().font_family(POLICE).text_size(px(12.)).px(px(8.)).py(px(4.)).rounded(px(6.))
            .bg(p.contenu).border_1().border_color(p.bordure).text_color(p.texte)
            .child(self.0.clone())
    }
}

fn bouton_icone(
    id: &'static str,
    nom: &'static str,
    actif: bool,
    bulle: &'static str,
    p: Pal,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex().items_center().justify_center().size(px(28.)).rounded(px(7.)).flex_none()
        .cursor_pointer()
        .when(actif, |d| d.bg(p.actif))
        .hover(move |s| s.bg(p.survol))
        .child(icone(nom, if actif { p.texte } else { p.texte_doux }, 17.))
        .tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into())
}

impl Lecteur {
    /// Barre laterale : la bibliotheque (comme Quiet : dossiers depliables, puis fichiers),
    /// ou la navigation des parametres quand ils sont ouverts.
    fn barre_laterale(&self, p: Pal, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.panneau_reglages {
            return self.nav_reglages(p, cx).into_any_element();
        }
        let lignes = self.biblio.lignes();
        let mut liste = div().flex().flex_col().gap(px(1.));
        if self.biblio.est_vide() {
            liste = liste.child(div().px(px(8.)).py(px(6.)).text_size(px(12.)).text_color(p.texte_pale)
                .child("Ajoutez des PDF ou un dossier : ils resteront listés ici."));
        }
        for (i, l) in lignes.iter().enumerate() {
            liste = match l {
                Ligne::Dossier(k) => liste.child(self.ligne_dossier(i, *k, p, cx)),
                Ligne::DansDossier(_, f) => liste.child(self.ligne_fichier(i, f, false, p, cx)),
                Ligne::Fichier(k) => {
                    let f = self.biblio.fichiers[*k].clone();
                    let apres_dossier = i > 0 && !matches!(lignes[i - 1], Ligne::Fichier(_));
                    liste.child(div().when(apres_dossier, |d| d.mt(px(8.))).child(self.ligne_fichier(i, &f, true, p, cx)))
                }
            };
        }
        // Actions en fin de liste, comme « Nouvel onglet » dans Ardia.
        let action = |id: &'static str, ico: &'static str, texte: &'static str, touche: &'static str| {
            div().id(id).flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.)).flex_none()
                .cursor_pointer().text_color(p.texte_doux)
                .hover(move |s| s.bg(p.survol).text_color(p.texte))
                .child(icone(ico, p.texte_doux, 15.))
                .child(texte)
                .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child(touche))
        };
        liste = liste.child(div().h(px(8.)))
            .child(action("ajouter-fichiers", "i/fichier-plus.svg", "Ajouter des fichiers", "Ctrl+O")
                .on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))))
            .child(action("ajouter-dossier", "i/dossier-plus.svg", "Ajouter un dossier", "Ctrl+Maj+O")
                .on_click(cx.listener(|this, _, window, cx| this.demander_dossier(window, cx))));

        let mini = |id: &'static str, ico: &'static str, bulle: &'static str| {
            div().id(id).flex().items_center().justify_center().size(px(26.)).rounded(px(6.)).flex_none().cursor_pointer()
                .hover(move |s| s.bg(p.survol))
                .child(icone(ico, p.texte_doux, 15.))
                .tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into())
        };
        let n = self.biblio.nombre_fichiers();
        let etiquette: SharedString = if n == 0 { "Bibliothèque".into() } else { format!("Bibliothèque · {n}").into() };
        div()
            .flex().flex_col().w(px(240.)).h_full().flex_none()
            .child(
                // Bandeau du haut aligne sur la barre de la carte : sert aussi a deplacer la fenetre.
                div().h(px(HAUT + self.marge())).flex_none().flex().items_end().pl(px(8.)).pr(px(8.)).pb(px(4.)).gap(px(2.))
                    .child(div().flex_1().h_full().flex().items_end().pl(px(8.)).pb(px(5.))
                        .window_control_area(WindowControlArea::Drag)
                        .text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_pale)
                        .child(etiquette))
                    .child(mini("tete-fichiers", "i/fichier-plus.svg", "Ajouter des fichiers (Ctrl+O)")
                        .on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))))
                    .child(mini("tete-dossier", "i/dossier-plus.svg", "Ajouter un dossier (Ctrl+Maj+O)")
                        .on_click(cx.listener(|this, _, window, cx| this.demander_dossier(window, cx)))),
            )
            .child(div().id("defil").flex_1().min_h_0().px(px(8.)).pt(px(2.)).overflow_y_scroll().child(liste))
            .child(
                div().p(px(8.)).flex().flex_col().gap(px(2.)).child(
                    div()
                        .id("parametres")
                        .flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.))
                        .cursor_pointer().text_color(p.texte_doux)
                        .hover(move |s| s.bg(p.survol).text_color(p.texte))
                        .child(icone("i/reglages.svg", p.texte_doux, 15.))
                        .child("Paramètres")
                        .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child("Ctrl+,"))
                        .on_click(cx.listener(|this, _, window, cx| this.ouvrir_reglages(window, cx))),
                ).child(
                    div()
                        .id("raccourcis")
                        .flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.))
                        .cursor_pointer().text_color(p.texte_doux)
                        .hover(move |s| s.bg(p.survol).text_color(p.texte))
                        .child(icone("i/clavier.svg", p.texte_doux, 15.))
                        .child("Raccourcis clavier")
                        .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child("F1"))
                        .on_click(cx.listener(|this, _, _, cx| {
                            this.aide = !this.aide;
                            cx.notify();
                        })),
                ),
            )
            .into_any_element()
    }

    /// Un PDF de la bibliotheque ; `retirable` : ajoute seul (ceux d'un dossier suivent le dossier).
    fn ligne_fichier(&self, i: usize, chemin: &PathBuf, retirable: bool, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let actif = self.courant.as_ref() == Some(chemin);
        let c_ouvrir = chemin.clone();
        let c_retirer = chemin.clone();
        let complet: SharedString = chemin.to_string_lossy().into_owned().into();
        let nom: SharedString = chemin.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
        div()
            .id(("biblio", i))
            .group("ligne")
            .flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.)).flex_none()
            .cursor_pointer()
            // Document ouvert : pastille claire en relief, comme l'onglet actif d'Ardia.
            .when(actif, |d| d.bg(p.contenu).shadow_sm())
            .when(!actif, |d| d.hover(move |s| s.bg(p.survol)))
            .child(icone("i/fichier.svg", if actif { p.texte } else { p.texte_doux }, 15.))
            .child(div().flex_1().min_w_0().truncate().text_color(p.texte)
                .when(actif, |d| d.font_weight(FontWeight::MEDIUM)).child(nom))
            .when(retirable, |d| d.child(
                div()
                    .id(("retirer", i))
                    .invisible()
                    .group_hover("ligne", |s| s.visible())
                    .flex().items_center().justify_center().size(px(20.)).rounded(px(5.)).flex_none()
                    .hover(move |s| s.bg(p.actif))
                    .child(icone("i/croix.svg", p.texte_pale, 13.))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Retirer de la bibliothèque (le fichier reste sur le disque)".into(), p)).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.retirer_fichier(&c_retirer, cx)
                    })),
            ))
            .tooltip(move |_, cx| cx.new(|_| Bulle(complet.clone(), p)).into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.panneau_reglages = false;
                this.mode_reglages = false;
                this.ouvrir_chemin(c_ouvrir.clone(), window, cx);
                cx.notify();
            }))
    }
    /// Un dossier suivi : son nom en gras et un chevron ; un clic le deplie ou le replie.
    fn ligne_dossier(&self, i: usize, k: usize, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.biblio.dossiers[k];
        let nom: SharedString = nom_affiche(&d.chemin).into();
        let complet: SharedString = format!("{} · {} PDF", d.chemin.display(), d.fichiers.len()).into();
        let ouvert = d.ouvert;
        div()
            .id(("biblio", i))
            .group("ligne")
            .flex().items_center().gap(px(4.)).px(px(8.)).h(px(30.)).rounded(px(8.)).flex_none()
            .when(i > 0, |d| d.mt(px(6.)))
            .cursor_pointer()
            .hover(move |s| s.bg(p.survol))
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).text_color(p.texte).child(nom))
            .child(icone(if ouvert { "i/chevron-b.svg" } else { "i/chevron-d.svg" }, p.texte_pale, 13.))
            .child(div().flex_1())
            .child(
                div()
                    .id(("retirer-dossier", i))
                    .invisible()
                    .group_hover("ligne", |s| s.visible())
                    .flex().items_center().justify_center().size(px(20.)).rounded(px(5.)).flex_none()
                    .hover(move |s| s.bg(p.actif))
                    .child(icone("i/croix.svg", p.texte_pale, 13.))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Ne plus suivre ce dossier".into(), p)).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.retirer_dossier(k, cx)
                    })),
            )
            .tooltip(move |_, cx| cx.new(|_| Bulle(complet.clone(), p)).into())
            .on_click(cx.listener(move |this, _, _, cx| this.basculer_dossier(k, cx)))
    }

    /// Parametres ouverts : la barre laterale devient leur sommaire (comme Quiet).
    fn nav_reglages(&self, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let mut nav = div().flex().flex_col().gap(px(1.)).px(px(8.));
        for (i, (nom, ico)) in RUBRIQUES.iter().enumerate() {
            let actif = self.rubrique == i;
            nav = nav.child(
                div().id(("rubrique", i)).flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.))
                    .cursor_pointer().text_color(if actif { p.texte } else { p.texte_doux })
                    .when(actif, |d| d.bg(p.contenu).shadow_sm().font_weight(FontWeight::MEDIUM))
                    .when(!actif, |d| d.hover(move |s| s.bg(p.survol).text_color(p.texte)))
                    .child(icone(ico, if actif { p.texte } else { p.texte_doux }, 15.))
                    .child(*nom)
                    .on_click(cx.listener(move |this, _, _, cx| { this.rubrique = i; cx.notify(); })),
            );
        }
        div()
            .flex().flex_col().w(px(240.)).h_full().flex_none()
            .child(
                div().h(px(HAUT + self.marge())).flex_none().flex().items_end().px(px(8.)).pb(px(4.)).gap(px(6.))
                    .child(
                        div().id("reglages-retour").flex().items_center().justify_center().size(px(26.)).rounded(px(6.)).flex_none()
                            .cursor_pointer().hover(move |s| s.bg(p.survol))
                            .child(icone("i/retour.svg", p.texte_doux, 15.))
                            .tooltip(move |_, cx| cx.new(|_| Bulle("Retour (Échap)".into(), p)).into())
                            .on_click(cx.listener(|this, _, window, cx| this.fermer_reglages(window, cx))),
                    )
                    .child(div().flex_1().h_full().flex().items_end().pb(px(5.))
                        .window_control_area(WindowControlArea::Drag)
                        .text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_pale)
                        .child("Paramètres")),
            )
            .child(div().pt(px(2.)).child(nav))
    }
}
fn separateur(p: Pal) -> impl IntoElement {
    div().w(px(1.)).h(px(16.)).mx(px(4.)).flex_none().bg(p.bordure)
}

fn boutons_fenetre(p: Pal, maximisee: bool) -> impl IntoElement {
    // Boutons compacts et arrondis, dans la carte (comme Ardia), et non des bandes pleine hauteur.
    let bouton = |id: &'static str, nom: &'static str, zone: WindowControlArea, fermer: bool| {
        div()
            .id(id)
            .flex().items_center().justify_center().w(px(34.)).h(px(28.)).flex_none().rounded(px(7.))
            .window_control_area(zone)
            .when(!fermer, move |d| d.hover(move |s| s.bg(p.survol)))
            .when(fermer, |d| d.hover(|s| s.bg(h(0xe81123))))
            .group(id)
            .child(
                svg().path(SharedString::new_static(nom)).size(px(15.)).text_color(p.texte_doux)
                    .when(fermer, |s| s.group_hover(id, |s| s.text_color(h(0xffffff)))),
            )
    };
    div().flex().flex_none().items_center().gap(px(2.)).h_full().pr(px(6.)).flex_shrink_0()
        .child(bouton("fen-min", "i/fen-min.svg", WindowControlArea::Min, false))
        .child(bouton("fen-max", if maximisee { "i/fen-rest.svg" } else { "i/fen-max.svg" }, WindowControlArea::Max, false))
        .child(bouton("fen-fermer", "i/fen-fermer.svg", WindowControlArea::Close, true))
}
impl Lecteur {
    fn barre_haut(&self, p: Pal, maximisee: bool, cx: &mut Context<Self>) -> impl IntoElement {
        let titre: SharedString = if self.panneau_reglages { "Paramètres".into() } else { self.courant.as_ref().map(nom_court).unwrap_or_else(|| "Yorg".into()) };
        let etat = if self.panneau_reglages { None } else { self.etat(cx) };
        let mut barre = div()
            .h(px(HAUT)).flex_none().flex().items_center().gap(px(2.)).pl(px(8.))
            // Le bouton de la barre laterale reste toujours au meme endroit, en tete de la carte.
            .child(bouton_icone("bascule", "i/barre.svg", false, if self.barre { "Masquer la barre (Ctrl+B)" } else { "Afficher la barre (Ctrl+B)" }, p)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.barre = !this.barre;
                    this.refocaliser(window, cx);
                    cx.notify();
                })))
            // Titre : garde toujours une place lisible (coupe avec « … »), sans etre chevauche.
            .child(div().h_full().flex().items_center().pl(px(6.)).pr(px(12.)).min_w(px(90.)).overflow_hidden()
                .window_control_area(WindowControlArea::Drag)
                .child(div().min_w_0().truncate().text_color(p.texte).font_weight(FontWeight::MEDIUM).child(titre)))
            .child(div().flex_1().min_w(px(8.)).h_full().window_control_area(WindowControlArea::Drag));

        // Zone de recherche integree a la barre (Ctrl+F), comme dans Quiet.
        if let Some(e) = etat.as_ref().filter(|e| e.recherche) {
            let vide = e.requete.is_empty();
            barre = barre.child(
                div()
                    .id("zone-recherche")
                    // Largeur souple : 300 px si la place le permet, 170 px au moins.
                    .flex().items_center().gap(px(6.)).h(px(28.)).w(px(260.)).min_w(px(150.)).px(px(8.)).mr(px(6.))
                    .rounded(px(7.)).border_1().border_color(p.accent).bg(p.contenu)
                    .child(icone("i/recherche.svg", p.texte_doux, 15.))
                    .child(
                        div().flex_1().min_w_0().truncate().text_size(px(12.))
                            .text_color(if vide { p.texte_pale } else { p.texte })
                            .child(if vide { SharedString::from("Rechercher dans le document") } else { format!("{}|", e.requete).into() }),
                    )
                    .child(div().text_size(px(11.)).text_color(p.texte_pale).child(e.statut.clone()))
                    .on_click(sur_vue(|_, _| {}, cx)),
            )
            .child(bouton_icone("res-prec", "i/haut.svg", false, "Résultat précédent (Maj+Entrée)", p)
                .on_click(sur_vue(|v, cx| v.prev_match(cx), cx)))
            .child(bouton_icone("res-suiv", "i/bas.svg", false, "Résultat suivant (Entrée)", p)
                .on_click(sur_vue(|v, cx| v.next_match(cx), cx)))
            .child(bouton_icone("res-fermer", "i/croix.svg", false, "Fermer la recherche (Échap)", p)
                .on_click(sur_vue(|v, cx| v.close_search(cx), cx)))
            .child(separateur(p));
        }

        if let Some(e) = etat.filter(|e| e.charge) {
            let champ: SharedString = match &e.saisie_page {
                Some(s) => format!("{s}|").into(),
                None => format!("{} / {}", e.page, e.total).into(),
            };
            let saisie = e.saisie_page.is_some();
            barre = barre
                .child(bouton_icone("prec", "i/gauche.svg", false, "Page précédente (Gauche)", p)
                    .on_click(sur_vue(|v, cx| v.prev_page(cx), cx)))
                .child(
                    div()
                        .id("champ-page")
                        .min_w(px(64.)).h(px(24.)).px(px(8.)).flex().items_center().justify_center()
                        .rounded(px(6.)).text_size(px(12.)).cursor_pointer()
                        .text_color(p.texte_doux)
                        .when(saisie, |d| d.border_1().border_color(p.accent).text_color(p.texte))
                        .when(!saisie, |d| d.hover(move |s| s.bg(p.survol)))
                        .child(champ)
                        .tooltip(move |_, cx| cx.new(|_| Bulle("Aller à la page (G)".into(), p)).into())
                        .on_click(sur_vue(|v, cx| v.start_page_input(cx), cx)),
                )
                .child(bouton_icone("suiv", "i/droite.svg", false, "Page suivante (Droite)", p)
                    .on_click(sur_vue(|v, cx| v.next_page(cx), cx)))
                .child(div().w(px(38.)).text_size(px(11.)).text_color(p.texte_pale)
                    .child(format!("{} %", if e.total > 0 { e.page * 100 / e.total } else { 0 })))
                .child(separateur(p))
                .child(bouton_icone("zmoins", "i/moins.svg", false, "Zoom arrière (-)", p)
                    .on_click(sur_vue(|v, cx| v.zoom_out(cx), cx)))
                .child(
                    div()
                        .id("zoom")
                        .min_w(px(48.)).h(px(24.)).flex().items_center().justify_center().rounded(px(6.))
                        .text_size(px(12.)).text_color(p.texte_doux).cursor_pointer()
                        .hover(move |s| s.bg(p.survol))
                        .child(format!("{} %", (e.zoom * 100.0).round() as i32))
                        .tooltip(move |_, cx| cx.new(|_| Bulle("Zoom 100 % (Ctrl+0)".into(), p)).into())
                        .on_click(sur_vue(|v, cx| v.reset_zoom(cx), cx)),
                )
                .child(bouton_icone("zplus", "i/plus.svg", false, "Zoom avant (+)", p)
                    .on_click(sur_vue(|v, cx| v.zoom_in(cx), cx)))
                // Pendant la recherche, ces deux boutons laissent leur place au champ (W et P restent).
                .when(!e.recherche, |d| d
                    .child(bouton_icone("largeur", "i/largeur.svg", e.largeur, "Ajuster à la largeur (W)", p)
                        .on_click(sur_vue(|v, cx| v.fit_width(cx), cx)))
                    .child(bouton_icone("entiere", "i/page.svg", e.entiere, "Page entière (P)", p)
                        .on_click(sur_vue(|v, cx| v.fit_page(cx), cx))))
                .child(separateur(p))
                .child(bouton_icone("sommaire", "i/sommaire.svg", e.sommaire, "Table des matières (T)", p)
                    .on_click(sur_vue(|v, cx| v.toggle_toc(cx), cx)))
                .child(bouton_icone("recherche", "i/recherche.svg", e.recherche, "Rechercher (Ctrl+F)", p)
                    .on_click(sur_vue(|v, cx| v.toggle_search(cx), cx)))
                .child(bouton_icone("signet", if e.signet { "i/signet-ok.svg" } else { "i/signet.svg" }, e.signet, if e.signet { "Retirer le signet (Ctrl+D)" } else { "Ajouter un signet (Ctrl+D)" }, p)
                    .on_click(cx.listener(|this, _, window, cx| { this.basculer_signet(cx); this.refocaliser(window, cx); })))
                .child(bouton_icone("affichage", "i/teinte.svg", self.menu_aff.is_some() || e.rotation != 0, "Affichage : couleur des pages, mise en page, rotation", p)
                    .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, ev: &gpui::MouseDownEvent, _, cx| {
                        cx.stop_propagation();
                        this.menu_aff = if this.menu_aff.is_some() { None } else { Some(gpui::point(ev.position.x - px(180.), ev.position.y + px(20.))) };
                        cx.notify();
                    })))
                .child(bouton_icone("infos", "i/info.svg", self.infos, "Infos du document (Ctrl+I)", p)
                    .on_click(cx.listener(|this, _, window, cx| this.basculer_infos(window, cx))))
                .child(bouton_icone("zen", "i/zen.svg", self.zen, if self.zen { "Quitter le mode lecture (Échap)" } else { "Mode lecture (Ctrl+Maj+L)" }, p)
                    .on_click(cx.listener(|this, _, window, cx| this.basculer_zen(window, cx))))
                .child(div().w(px(8.)));
        }
        let plein = self.plein_ecran;
        barre
            .child(bouton_icone("plein", if plein { "i/reduire.svg" } else { "i/plein.svg" }, false, if plein { "Quitter le plein écran (F11)" } else { "Plein écran (F11)" }, p)
                .on_click(|_, window, _| window.toggle_fullscreen()))
            .child(div().w(px(6.)))
            .child(boutons_fenetre(p, maximisee))
    }

    /// Choix segmente (style Ardia) : options cote a cote, la choisie en relief.
    fn segments(&self, id: &'static str, noms: Vec<&'static str>, choisi: usize, changer: fn(&mut Reglages, usize), p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let mut rangee = div().flex().p(px(3.)).gap(px(2.)).rounded(px(9.)).bg(p.survol);
        for (i, nom) in noms.into_iter().enumerate() {
            let actif = i == choisi;
            rangee = rangee.child(
                div()
                    .id((id, i))
                    .flex_1().h(px(28.)).px(px(10.)).flex().items_center().justify_center().rounded(px(7.))
                    .cursor_pointer().text_size(px(12.))
                    .text_color(if actif { p.texte } else { p.texte_doux })
                    .when(actif, |d| d.bg(p.contenu).shadow_sm().font_weight(FontWeight::MEDIUM))
                    .when(!actif, |d| d.hover(move |s| s.text_color(p.texte)))
                    .child(nom)
                    .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(|r| changer(r, i), cx))),
            );
        }
        rangee
    }

    // ---------- Page des parametres (facon Ardia / OpenCode) ----------

    fn valeur_curseur(&self, c: Curseur) -> f32 {
        let r = &self.reglages;
        match c {
            Curseur::Teinte => r.teinte / 360.,
            Curseur::Teinte2 => r.teinte2 / 360.,
            Curseur::Intensite => r.intensite,
            Curseur::Direction => r.direction / 360.,
            Curseur::Grain => r.grain,
        }
    }

    fn regler_curseur(&mut self, c: Curseur, t: f32, cx: &mut Context<Self>) {
        let t = t.clamp(0., 1.);
        let r = &mut self.reglages;
        match c {
            Curseur::Teinte => { r.teinte = (t * 360.).round(); if r.saturation < 0.05 { r.saturation = 0.4; } }
            Curseur::Teinte2 => r.teinte2 = (t * 360.).round(),
            Curseur::Intensite => r.intensite = t,
            Curseur::Direction => r.direction = (t * 72.).round() * 5.,
            Curseur::Grain => r.grain = t,
        }
        self.appliquer_reglages(cx);
    }

    fn glisser_vers(&mut self, pos: gpui::Point<gpui::Pixels>, cx: &mut Context<Self>) {
        let Some(c) = self.glisse else { return };
        let Some(b) = self.bornes_curseurs.borrow().get(&(c as u8)).copied() else { return };
        let l = f32::from(b.size.width).max(1.);
        let t = (f32::from(pos.x) - f32::from(b.origin.x)) / l;
        self.regler_curseur(c, t, cx);
    }

    /// Curseur horizontal ; `arc_en_ciel` affiche les teintes sur la piste.
    fn curseur(&self, c: Curseur, arc_en_ciel: bool, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        const L: f32 = 220.;
        let t = self.valeur_curseur(c);
        let bornes = self.bornes_curseurs.clone();
        let mut piste = div().absolute().left_0().right_0().top(px(7.)).h(px(6.)).rounded_full().overflow_hidden().flex();
        if arc_en_ciel {
            for k in 0..24 {
                piste = piste.child(div().flex_1().h_full().bg(h(teinte_vive(k as f32 * 15. + 7.5))));
            }
        } else {
            piste = piste.bg(p.actif).child(div().w(px(t * L)).h_full().bg(p.accent));
        }
        div()
            .id(("curseur", c as usize))
            .relative().w(px(L)).h(px(20.)).flex_none().cursor_pointer()
            .child(piste)
            .child(
                div().absolute().top(px(2.)).left(px(t * L - 8.)).size(px(16.)).rounded_full()
                    .bg(h(0xffffff)).border_1().border_color(ha(0x00000033)).shadow_sm()
                    .when(arc_en_ciel, |d| d.bg(h(teinte_vive(t * 360.)))),
            )
            .child(
                gpui::canvas(move |b, _, _| { bornes.borrow_mut().insert(c as u8, b); }, |_, _, _, _| {})
                    .absolute().size_full(),
            )
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, e: &gpui::MouseDownEvent, _, cx| {
                this.glisse = Some(c);
                this.glisser_vers(e.position, cx);
            }))
    }

    fn interrupteur(&self, id: &'static str, actif: bool, changer: fn(&mut Reglages), p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id(id)
            .relative().w(px(36.)).h(px(20.)).flex_none().rounded_full().cursor_pointer()
            .bg(if actif { p.accent } else { p.actif })
            .child(div().absolute().top(px(2.)).left(px(if actif { 18. } else { 2. })).size(px(16.)).rounded_full().bg(h(0xffffff)).shadow_sm())
            .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(|r| changer(r), cx)))
    }

    /// Ligne de reglage : titre et description a gauche, controle a droite.
    fn ligne(titre: &'static str, description: impl Into<SharedString>, controle: impl IntoElement, p: Pal) -> impl IntoElement {
        let description: SharedString = description.into();
        let vide = description.is_empty();
        div()
            .flex().items_center().gap(px(16.)).px(px(16.)).py(px(11.)).min_h(px(50.)).border_b_1().border_color(p.bordure)
            .child(
                div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                    .child(div().text_color(p.texte).child(titre))
                    .when(!vide, |d| d.child(div().text_size(px(12.)).text_color(p.texte_doux).child(description))),
            )
            .child(controle)
    }

    fn carte(p: Pal) -> gpui::Div {
        div().flex().flex_col().rounded(px(10.)).border_1().border_color(p.bordure).bg(p.contenu).overflow_hidden()
    }

    /// Petit titre au-dessus d'un groupe de reglages (comme Quiet et Arke).
    fn titre_section(titre: &'static str, p: Pal) -> impl IntoElement {
        div().pt(px(22.)).pb(px(8.)).px(px(2.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_doux).child(titre)
    }

    /// Choix illustre : une maquette, un contour bleu et une coche quand il est choisi.
    #[allow(clippy::too_many_arguments)]
    fn vignette(&self, id: &'static str, i: usize, actif: bool, maquette: gpui::AnyElement, titre: &'static str, changer: fn(&mut Reglages, usize), p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        div()
            .id((id, i))
            .flex().flex_col().items_center().gap(px(6.)).cursor_pointer()
            .child(
                div().w(px(124.)).h(px(78.)).rounded(px(10.)).overflow_hidden().p(px(2.))
                    .border_2().border_color(if actif { p.accent } else { p.bordure })
                    .child(div().size_full().rounded(px(7.)).overflow_hidden().child(maquette)),
            )
            .child(
                div().flex().items_center().gap(px(4.)).text_size(px(12.))
                    .text_color(if actif { p.texte } else { p.texte_doux })
                    .when(actif, |d| d.font_weight(FontWeight::MEDIUM).child(icone("i/coche.svg", p.accent, 13.)))
                    .child(titre),
            )
            .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(|r| changer(r, i), cx)))
    }
    fn page_reglages(&mut self, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> gpui::AnyElement {
        let r = self.reglages;
        let sombre = self.sombre.get();
        let (titre, _) = RUBRIQUES[self.rubrique];
        let mut corps = div().w_full().max_w(px(640.)).flex().flex_col()
            .child(div().pb(px(2.)).text_size(px(22.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(titre));

        let (clair, fonce) = (r.cadre(false).0, r.cadre(true).0);
        let (fc, ct, li) = if sombre { (fonce, 0x1f2225, 0xffffff26) } else { (clair, 0xffffff, 0x0000001f) };
        match self.rubrique {
            0 => {
                let demarrage = Self::carte(p)
                    .child(Self::ligne("Rouvrir le dernier document", "Au lancement, reprendre le dernier PDF à la page où vous l'aviez laissé", self.interrupteur("reprendre", r.reprendre, |r| r.reprendre = !r.reprendre, p, cx), p));
                let n = self.biblio.nombre_fichiers();
                let nd = self.biblio.dossiers.len();
                let contenu = format!("{} document{}, {} dossier{} suivi{}", n, if n > 1 { "s" } else { "" }, nd, if nd > 1 { "s" } else { "" }, if nd > 1 { "s" } else { "" });
                let biblio = Self::carte(p)
                    .child(Self::ligne("Ajouter les documents ouverts", "Un PDF ouvert depuis l'Explorateur ou glissé dans la fenêtre rejoint la bibliothèque", self.interrupteur("ajout-auto", r.ajout_auto, |r| r.ajout_auto = !r.ajout_auto, p, cx), p))
                    .child(Self::ligne("Contenu", contenu, div().flex().gap(px(6.))
                        .child(bouton_texte("rg-fichiers", "Ajouter des fichiers", p).on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))))
                        .child(bouton_texte("rg-dossier", "Ajouter un dossier", p).on_click(cx.listener(|this, _, window, cx| this.demander_dossier(window, cx)))), p));
                let dossier = dossier_donnees();
                let ecarts = r.differences();
                let donnees = Self::carte(p)
                    .child(Self::ligne("Dossier des données", dossier.display().to_string(), bouton_texte("rg-donnees", "Ouvrir", p)
                        .on_click(move |_, _, _| ouvrir_externe(&dossier.display().to_string())), p))
                    .child(Self::ligne("Tout rétablir par défaut",
                        if ecarts == 0 { "Tous les paramètres ont leur valeur par défaut".to_string() } else { format!("{} paramètre{} diffère{} de la valeur par défaut", ecarts, if ecarts > 1 { "s" } else { "" }, if ecarts > 1 { "nt" } else { "" }) },
                        bouton_texte("rg-defaut", "Réinitialiser", p)
                            .on_click(cx.listener(|this, _, _, cx| this.changer_reglage(|r| *r = Reglages::default(), cx))), p));
                corps = corps
                    .child(Self::titre_section("Démarrage", p)).child(demarrage)
                    .child(Self::titre_section("Bibliothèque", p)).child(biblio)
                    .child(Self::titre_section("Données", p)).child(donnees);
            }
            1 => {
                let mut themes = div().flex().gap(px(16.));
                for (i, nom) in APPARENCES.iter().enumerate() {
                    let maq = match i {
                        0 => div().size_full().flex()
                            .child(div().w_1_2().h_full().overflow_hidden().child(maquette(clair, 0xffffff, 0x0000001f, 6., 120.)))
                            .child(div().w_1_2().h_full().overflow_hidden().child(div().ml(px(-60.)).h_full().child(maquette(fonce, 0x1f2225, 0xffffff26, 6., 120.))))
                            .into_any_element(),
                        1 => maquette(clair, 0xffffff, 0x0000001f, 6., 120.).into_any_element(),
                        _ => maquette(fonce, 0x1f2225, 0xffffff26, 6., 120.).into_any_element(),
                    };
                    themes = themes.child(self.vignette("theme", i, r.apparence == i, maq, nom, |r, i| r.apparence = i, p, cx));
                }
                let mut marges = div().flex().gap(px(16.));
                for (i, (nom, m)) in MARGES.iter().enumerate() {
                    marges = marges.child(self.vignette("marge", i, r.marge == i, maquette(fc, ct, li, m * 1.2, 120.).into_any_element(), nom, |r, i| r.marge = i, p, cx));
                }
                corps = corps
                    .child(Self::titre_section("Thème", p)).child(themes)
                    .child(Self::titre_section("Marge autour du document", p)).child(marges);
            }
            2 => {
                // Apercu en direct du cadre (couleur, degrade, grain).
                let tuile = self.tuile(window, cx);
                let apercu = div().relative().w_full().h(px(150.)).rounded(px(10.)).overflow_hidden().border_1().border_color(p.bordure)
                    .bg(fond_cadre(&r, sombre))
                    .children(tuile.map(|t| mosaique(t, 640., 150.)))
                    .child(div().absolute().inset_0().child(maquette_transparente(ct, li, MARGES[r.marge].1)));
                let mut pastilles = div().flex().gap(px(8.));
                let choisi = r.preset();
                for (i, (_, nom, te, sa)) in PRESETS.iter().enumerate() {
                    let actif = choisi == Some(i);
                    let nom: SharedString = (*nom).into();
                    let couleur = if *sa < 0.01 { 0xc4c5c9 } else { hsl(*te, (*sa * 1.4).min(0.85), 0.68) };
                    pastilles = pastilles.child(
                        div().id(("preset", i)).size(px(22.)).rounded_full().cursor_pointer().bg(h(couleur))
                            .border_2().border_color(if actif { p.accent } else { ha(0x00000000) })
                            .hover(move |s| s.border_color(p.accent))
                            .tooltip(move |_, cx| cx.new(|_| Bulle(nom.clone(), p)).into())
                            .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(|r| {
                                r.teinte = PRESETS[i].2;
                                r.saturation = PRESETS[i].3;
                            }, cx))),
                    );
                }
                let pct = |v: f32| -> SharedString { format!("{} %", (v * 100.).round() as i32).into() };
                let valeur = |t: SharedString| div().w(px(44.)).text_right().text_size(px(12.)).text_color(p.texte_doux).child(t);
                let rangee = || div().flex().items_center().gap(px(8.));
                let mut couleur = Self::carte(p)
                    .child(Self::ligne("Couleur", "Teintes proposées", pastilles, p))
                    .child(Self::ligne("Teinte", "N'importe quelle couleur", rangee().child(self.curseur(Curseur::Teinte, true, p, cx)).child(valeur(format!("{}°", r.teinte as i32).into())), p))
                    .child(Self::ligne("Intensité", "Force de la teinte", rangee().child(self.curseur(Curseur::Intensite, false, p, cx)).child(valeur(pct(r.intensite))), p))
                    .child(Self::ligne("Dégradé", "Fondu vers une seconde teinte", self.interrupteur("degrade", r.degrade, |r| r.degrade = !r.degrade, p, cx), p));
                if r.degrade {
                    couleur = couleur
                        .child(Self::ligne("Seconde teinte", "", rangee().child(self.curseur(Curseur::Teinte2, true, p, cx)).child(valeur(format!("{}°", r.teinte2 as i32).into())), p))
                        .child(Self::ligne("Direction", "Angle du dégradé", rangee().child(self.curseur(Curseur::Direction, false, p, cx)).child(valeur(format!("{}°", r.direction as i32).into())), p));
                }
                let grain = Self::carte(p)
                    .child(Self::ligne("Quantité", "Texture sur le cadre, comme le bruit d'Ardia", rangee().child(self.curseur(Curseur::Grain, false, p, cx)).child(valeur(if r.grain < 0.01 { "Aucun".into() } else { pct(r.grain) })), p))
                    .child(Self::ligne("Motif", "", self.segments("motif", TYPES_GRAIN.to_vec(), r.type_grain, |r, i| r.type_grain = i, p, cx), p));
                corps = corps
                    .child(Self::titre_section("Aperçu", p)).child(apercu)
                    .child(Self::titre_section("Couleur", p)).child(couleur)
                    .child(Self::titre_section("Grain", p)).child(grain);
            }            3 => {
                let ouverture = Self::carte(p)
                    .child(Self::ligne("Zoom à l'ouverture", "Taille d'affichage d'un document qu'on ouvre pour la première fois", self.segments("zoom", ZOOMS_OUVERTURE.to_vec(), r.zoom_ouverture, |r, i| r.zoom_ouverture = i, p, cx), p))
                    .child(Self::ligne("Mise en page", "Défilement continu, une page à la fois ou deux pages côte à côte", self.segments("mise-en-page", MISES_EN_PAGE.to_vec(), r.mise_en_page, |r, i| r.mise_en_page = i, p, cx), p));
                let confort = Self::carte(p)
                    .child(Self::ligne("Couleur des pages", "Sépia, sombre ou lumière chaude pour lire le soir", self.segments("couleur-pages", COULEURS_PAGES.to_vec(), r.couleur_pages, |r, i| r.couleur_pages = i, p, cx), p));
                corps = corps
                    .child(Self::titre_section("Affichage du document", p)).child(ouverture)
                    .child(Self::titre_section("Confort de lecture", p)).child(confort);
            }
            4 => {
                let mo = memoire_actuelle();
                let memoire = Self::carte(p)
                    .child(Self::ligne("Plafond de mémoire", "Mémoire physique maximale du lecteur. Au-delà, Windows met en attente les pages les moins utilisées.", self.segments("plafond", PLAFONDS.iter().map(|x| x.0).collect(), r.plafond, |r, i| r.plafond = i, p, cx), p))
                    .child(Self::ligne("Utilisée en ce moment", format!("{mo} Mo pour le lecteur (l'accueil en utilise environ 3)"),
                        bouton_texte("rg-liberer", "Libérer", p).on_click(cx.listener(|_, _, _, cx| { liberer_memoire(); cx.notify(); })), p));
                corps = corps.child(Self::titre_section("Mémoire", p)).child(memoire);
            }
            5 => {
                for (groupe, liste) in RACCOURCIS {
                    let mut c = Self::carte(p);
                    for (touche, action) in liste.iter() {
                        c = c.child(Self::ligne(action, "", touches_el(touche, p), p));
                    }
                    corps = corps.child(Self::titre_section(groupe, p)).child(c);
                }
            }
            _ => {
                let version = env!("CARGO_PKG_VERSION");
                let entete = div().flex().items_center().gap(px(16.)).pt(px(16.))
                    .child(img("logo.png").size(px(72.)).flex_none())
                    .child(div().flex().flex_col().gap(px(3.))
                        .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child("Yorg"))
                        .child(div().text_color(p.texte_doux).child("Un lecteur PDF léger pour Windows"))
                        .child(div().text_size(px(12.)).text_color(p.texte_pale).child(format!("Version {version} · Édité par Mcarre"))));
                let texte_droite = |t: String| div().text_size(px(12.)).text_color(p.texte_doux).child(t);
                let projet = Self::carte(p)
                    .child(Self::ligne("Éditeur", "", texte_droite("Mcarre".into()), p))
                    .child(Self::ligne("Site web", "mcarre.dev", bouton_texte("ap-site", "Ouvrir", p).on_click(|_, _, _| ouvrir_externe("https://mcarre.dev")), p))
                    .child(Self::ligne("Version", "", texte_droite(version.to_string()), p));
                let reglages = dossier_donnees().join("reglages.txt");
                let licence = std::env::current_exe().ok().and_then(|e| e.parent().map(|d| d.join("LICENCE-lucide.txt"))).filter(|f| f.is_file());
                let fichiers = Self::carte(p)
                    .child(Self::ligne("Fichier de paramètres", reglages.display().to_string(), bouton_texte("ap-reglages", "Afficher", p)
                        .on_click(move |_, _, _| montrer_dans_explorateur(&reglages)), p))
                    .child(Self::ligne("Composants", "Moteur PDF hayro, interface GPUI, icônes Lucide (licence ISC)",
                        match licence {
                            Some(f) => bouton_texte("ap-licence", "Licence", p).on_click(move |_, _, _| ouvrir_externe(&f.display().to_string())).into_any_element(),
                            None => div().into_any_element(),
                        }, p));
                corps = corps
                    .child(entete)
                    .child(Self::titre_section("Projet", p)).child(projet)
                    .child(Self::titre_section("Fichiers", p)).child(fichiers)
                    .child(div().pt(px(18.)).text_size(px(11.)).text_color(p.texte_pale)
                        .child("© 2026 Mcarre. Vos documents restent des fichiers sur votre ordinateur : aucun compte, rien n'est envoyé."));
            }
        }
        if self.rubrique < 5 {
            corps = corps.child(div().pt(px(16.)).text_size(px(11.)).text_color(p.texte_pale)
                .child("Les réglages s'appliquent tout de suite et sont gardés pour la prochaine fois."));
        }
        div()
            .id(("reglages-defil", self.rubrique))
            .size_full().overflow_y_scroll().bg(p.contenu)
            .child(div().w_full().flex().justify_center().px(px(32.)).pt(px(28.)).pb(px(40.)).child(corps))
            .into_any_element()
    }
    fn accueil(&self, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {        div()
            .size_full().flex().flex_col().items_center().justify_center().gap(px(10.))
            .child(icone("i/fichier.svg", p.texte_pale, 40.))
            .child(div().pt(px(6.)).text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte)
                .child("Aucun document ouvert"))
            .child(div().text_color(p.texte_doux).child("Ouvrez un PDF ou glissez-le dans cette fenêtre."))
            .child(
                div()
                    .id("ouvrir-centre")
                    .mt(px(8.)).px(px(14.)).h(px(32.)).flex().items_center().gap(px(8.)).rounded(px(8.))
                    .bg(p.texte).text_color(p.contenu).font_weight(FontWeight::MEDIUM)
                    .cursor_pointer().hover(|s| s.opacity(0.88))
                    .child(icone("i/dossier.svg", p.contenu, 16.))
                    .child("Ouvrir un fichier")
                    .on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))),
            )
            .child(div().pt(px(4.)).text_size(px(12.)).text_color(p.texte_pale).child("Ctrl+O pour ouvrir, F1 pour les raccourcis"))
    }
}

#[derive(Clone, Copy, PartialEq)]
enum Curseur { Teinte, Teinte2, Intensite, Direction, Grain }

/// Tuile de grain repetee sur une zone l x h.
fn mosaique(tuile: Arc<RenderImage>, l: f32, hh: f32) -> gpui::Div {
    let t = TUILE as f32;
    let nx = (l / t).ceil().max(1.) as usize;
    let ny = (hh / t).ceil().max(1.) as usize;
    let mut couche = div().absolute().top_0().left_0().w(px(nx as f32 * t)).h(px(ny as f32 * t)).flex().flex_wrap();
    for _ in 0..nx * ny {
        couche = couche.child(img(tuile.clone()).size(px(t)).flex_none());
    }
    couche
}

/// Petite maquette de la fenetre (cadre, barre laterale, carte) pour les vignettes.
fn maquette(cadre: u32, carte: u32, lignes: u32, marge: f32, largeur: f32) -> gpui::Div {
    div().w(px(largeur)).h_full().bg(h(cadre)).child(maquette_transparente(carte, lignes, marge))
}

/// La meme maquette sans fond : posee sur un apercu du cadre.
fn maquette_transparente(carte: u32, lignes: u32, marge: f32) -> gpui::Div {
    let trait_ = |l: f32| div().w(px(l)).h(px(4.)).rounded_full().bg(ha(lignes)).flex_none();
    div().size_full().flex()
        .child(div().w(px(34.)).flex_none().flex().flex_col().gap(px(4.)).pt(px(12.)).pl(px(6.))
            .child(trait_(20.)).child(trait_(16.)).child(trait_(20.)))
        .child(
            div().flex_1().mt(px(marge)).mr(px(marge)).mb(px(marge))
                .bg(h(carte)).rounded(px(if marge > 0. { 4. } else { 0. }))
                .flex().flex_col().gap(px(4.)).p(px(8.))
                .child(trait_(40.)).child(trait_(28.)),
        )
}

/// Plafond de memoire physique (ce que montre le Gestionnaire des taches) ; 0 = aucun.
fn appliquer_plafond(mo: usize) {
    unsafe {
        if mo == 0 {
            // QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_DISABLE
            SetProcessWorkingSetSizeEx(GetCurrentProcess(), 1 << 20, 512 << 20, 0x2 | 0x8);
        } else {
            // QUOTA_LIMITS_HARDWS_MIN_DISABLE | QUOTA_LIMITS_HARDWS_MAX_ENABLE
            SetProcessWorkingSetSizeEx(GetCurrentProcess(), 1 << 20, mo << 20, 0x2 | 0x4);
        }
    }
}
/// Pages des parametres : (titre, icone).
const RUBRIQUES: &[(&str, &str)] = &[
    ("Général", "i/general.svg"),
    ("Apparence", "i/apparence.svg"),
    ("Couleur et grain", "i/palette.svg"),
    ("Lecture", "i/lecture.svg"),
    ("Mémoire", "i/memoire.svg"),
    ("Raccourcis clavier", "i/clavier.svg"),
    ("À propos", "i/info.svg"),
];

/// Bouton texte discret (« Ouvrir », « Réinitialiser »...), comme dans Quiet et Arke.
fn bouton_texte(id: &'static str, texte: &'static str, p: Pal) -> gpui::Stateful<gpui::Div> {
    div().id(id).flex_none().px(px(10.)).h(px(28.)).flex().items_center().rounded(px(7.))
        .border_1().border_color(p.bordure).bg(p.contenu).shadow_sm()
        .text_size(px(12.)).text_color(p.texte).cursor_pointer()
        .hover(move |s| s.bg(p.survol))
        .child(texte)
}

/// Touches d'un raccourci, chacune dans sa petite case (« Ctrl » « Maj » « O »).
fn touches_el(combinaison: &'static str, p: Pal) -> impl IntoElement {
    let mut r = div().flex().items_center().gap(px(5.)).flex_none();
    for (k, groupe) in touches(combinaison).into_iter().enumerate() {
        if k > 0 {
            r = r.child(div().text_size(px(11.)).text_color(p.texte_pale).child("ou"));
        }
        let mut g = div().flex().items_center().gap(px(3.));
        for t in groupe {
            g = g.child(
                div().min_w(px(22.)).h(px(22.)).px(px(6.)).flex().items_center().justify_center()
                    .rounded(px(5.)).border_1().border_color(p.bordure).bg(p.survol)
                    .text_size(px(11.)).text_color(p.texte_doux).child(t),
            );
        }
        r = r.child(g);
    }
    r
}

#[repr(C)]
#[derive(Default)]
struct CompteursMemoire { cb: u32, defauts: u32, pic: usize, actuel: usize, a: usize, b: usize, c: usize, d: usize, fichier: usize, pic_fichier: usize }
#[link(name = "kernel32")]
extern "system" {
    fn K32GetProcessMemoryInfo(h: isize, c: *mut CompteursMemoire, cb: u32) -> i32;
}
/// Memoire physique du lecteur en Mo (celle du Gestionnaire des taches).
fn memoire_actuelle() -> usize {
    let mut c = CompteursMemoire { cb: std::mem::size_of::<CompteursMemoire>() as u32, ..Default::default() };
    unsafe { K32GetProcessMemoryInfo(GetCurrentProcess(), &mut c, c.cb); }
    (c.actuel + (1 << 19)) >> 20
}

/// F1 : tous les raccourcis, ranges par theme sur deux colonnes.
fn panneau_aide(p: Pal, cx: &mut Context<Lecteur>) -> impl IntoElement {
    let colonne = |groupes: &[usize]| {
        let mut c = div().flex_1().min_w_0().flex().flex_col().gap(px(18.));
        for &g in groupes {
            let (nom, liste) = RACCOURCIS[g];
            let mut b = div().flex().flex_col().gap(px(7.))
                .child(div().text_size(px(12.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte_pale).child(nom));
            for (touche, action) in liste.iter() {
                b = b.child(div().flex().items_center().gap(px(10.))
                    .child(div().flex_1().min_w_0().truncate().text_color(p.texte_doux).child(*action))
                    .child(touches_el(touche, p)));
            }
            c = c.child(b);
        }
        c
    };
    div()
        .id("aide-fond")
        .absolute().inset_0()
        .flex().items_center().justify_center()
        .bg(ha(0x00000026))
        .on_click(cx.listener(|this, _, window, cx| {
            this.aide = false;
            this.refocaliser(window, cx);
            cx.notify();
        }))
        .child(
            div()
                .id("aide")
                .w(px(860.)).max_w(gpui::relative(0.94)).max_h(gpui::relative(0.88)).overflow_y_scroll()
                .p(px(24.)).rounded(px(14.))
                .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
                .flex().flex_col().gap(px(18.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(div().flex().items_center()
                    .child(div().flex_1().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child("Raccourcis clavier"))
                    .child(div().text_size(px(12.)).text_color(p.texte_pale).child("Échap pour fermer")))
                .child(div().flex().gap(px(36.)).child(colonne(&[0, 2])).child(colonne(&[1, 3, 4]))),
        )
}
impl Lecteur {
    /// Panneau d'infos du document, a droite (dans l'esprit du panneau de details de Heronite) :
    /// couverture, titre, chiffres de lecture, details, signets et surlignages.
    fn panneau_infos(&mut self, p: Pal, cx: &mut Context<Self>) -> gpui::AnyElement {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return div().into_any_element() };
        if self.infos_doc.is_none() {
            self.infos_doc = v.read(cx).infos();
        }
        let inf = self.infos_doc.clone().unwrap_or_default();
        let (page, total) = {
            let vr = v.read(cx);
            (vr.current_page_number(), vr.page_count())
        };
        let pct = if total > 0 { page * 100 / total } else { 0 };
        let taille = fs::metadata(&c).map(|m| m.len()).unwrap_or(0);
        let titre: SharedString = inf.titre.clone().unwrap_or_else(|| nom_court(&c).to_string()).into();
        let sous_titre: SharedString = [inf.auteur.clone(), Some(format!("{} pages", inf.pages)), Some(taille_lisible(taille))]
            .into_iter().flatten().collect::<Vec<_>>().join(" · ").into();
        let couv = fichier_couverture(&c);
        let couverture = if couv.is_file() {
            img(couv).w(px(84.)).h(px(112.)).rounded(px(6.)).object_fit(gpui::ObjectFit::Cover).into_any_element()
        } else {
            div().w(px(84.)).h(px(112.)).rounded(px(6.)).bg(p.survol).flex().items_center().justify_center()
                .child(icone("i/fichier.svg", p.texte_pale, 26.)).into_any_element()
        };
        let stat = |titre: &'static str, valeur: String| {
            div().flex_1().min_w_0().px(px(10.)).py(px(8.)).rounded(px(9.)).border_1().border_color(p.bordure).flex().flex_col().gap(px(1.))
                .child(div().text_size(px(11.)).text_color(p.texte_doux).child(titre))
                .child(div().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(valeur))
        };
        let section = |t: &'static str| div().pt(px(6.)).text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(t);
        let ouvert = lire_entree("ouvertures.txt", &c).and_then(|s| s.parse::<u64>().ok()).map(depuis);
        let mut details = div().flex().flex_col().rounded(px(9.)).border_1().border_color(p.bordure).overflow_hidden();
        for (nom, val) in [
            ("Titre", inf.titre.clone()), ("Auteur", inf.auteur.clone()), ("Sujet", inf.sujet.clone()),
            ("Mots-clés", inf.mots_cles.clone()), ("Créé avec", inf.createur.clone()), ("Producteur", inf.producteur.clone()),
            ("Créé le", inf.cree.clone()), ("Modifié le", inf.modifie.clone()), ("Format", inf.format.map(format_papier)),
            ("Taille", Some(taille_lisible(taille))), ("Version", Some(format!("PDF {}", inf.version))),
            ("Ouvert", ouvert), ("Dossier", c.parent().map(|d| d.display().to_string())),
        ] {
            if let Some(val) = val {
                details = details.child(div().flex().gap(px(10.)).px(px(12.)).py(px(7.)).border_b_1().border_color(p.bordure)
                    .child(div().w(px(84.)).flex_none().text_size(px(12.)).text_color(p.texte_doux).child(nom))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(p.texte).child(val)));
            }
        }
        let mut signets = div().flex().flex_wrap().gap(px(6.));
        for &pg in &self.signets {
            signets = signets.child(
                div().id(("info-signet", pg)).px(px(8.)).h(px(26.)).flex().items_center().gap(px(5.)).rounded(px(7.))
                    .border_1().border_color(p.bordure).cursor_pointer().hover(move |s| s.bg(p.survol))
                    .text_size(px(12.)).text_color(p.texte)
                    .child(icone("i/signet-ok.svg", p.accent, 13.))
                    .child(format!("Page {}", pg + 1))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(v) = this.vue.clone() {
                            v.update(cx, |v, cx| v.go_to_page(pg, cx));
                            window.focus(&v.focus_handle(cx), cx);
                        }
                    })),
            );
        }
        let mut surl = div().flex().flex_col().gap(px(4.));
        for (i, s) in self.surlignages.iter().enumerate() {
            let pg = s.page;
            surl = surl.child(
                div().id(("info-surl", i)).flex().gap(px(9.)).p(px(8.)).rounded(px(8.)).cursor_pointer()
                    .hover(move |st| st.bg(p.survol))
                    .child(div().w(px(3.)).flex_none().rounded_full().bg(couleur_surlignage(&s.couleur)))
                    .child(div().flex_1().min_w_0().flex().flex_col().gap(px(2.))
                        .child(div().max_h(px(52.)).overflow_hidden().text_size(px(12.)).text_color(p.texte).child(s.citation.clone()))
                        .child(div().text_size(px(11.)).text_color(p.texte_pale).child(format!("Page {}", pg + 1))))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some(v) = this.vue.clone() {
                            v.update(cx, |v, cx| v.reveal_highlight(pg, cx));
                            window.focus(&v.focus_handle(cx), cx);
                        }
                    })),
            );
        }
        let n_surl = self.surlignages.len();
        let c_explorer = c.clone();
        div()
            .id("panneau-infos")
            .w(px(330.)).flex_none().h_full().border_l_1().border_color(p.bordure).bg(p.contenu).overflow_y_scroll()
            .child(
                div().p(px(16.)).flex().flex_col().gap(px(12.))
                    .child(div().flex().items_center()
                        .child(div().flex_1().text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_pale).child("Infos du document"))
                        .child(bouton_icone("infos-fermer", "i/croix.svg", false, "Fermer (Ctrl+I)", p)
                            .on_click(cx.listener(|this, _, window, cx| this.basculer_infos(window, cx)))))
                    .child(div().flex().items_end().gap(px(14.))
                        .child(div().flex_none().rounded(px(7.)).border_1().border_color(p.bordure).shadow_md().child(couverture))
                        .child(div().flex_1().min_w_0().flex().flex_col().gap(px(4.)).pb(px(2.))
                            .child(div().text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(titre))
                            .child(div().text_size(px(12.)).text_color(p.texte_doux).child(sous_titre))))
                    .child(div().flex().gap(px(8.))
                        .child(stat("Lu", format!("{pct} %")))
                        .child(stat("Page", format!("{page} / {total}")))
                        .child(stat("Signets", self.signets.len().to_string())))
                    .child(div().flex().gap(px(6.))
                        .child(bouton_texte("infos-explorer", "Afficher dans l'Explorateur", p)
                            .on_click(move |_, _, _| montrer_dans_explorateur(&c_explorer))))
                    .child(section("Détails"))
                    .child(details)
                    .when(!self.signets.is_empty(), |d| d.child(section("Signets")).child(signets))
                    .child(div().flex().items_center().pt(px(6.))
                        .child(div().flex_1().text_size(px(14.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte)
                            .child(if n_surl == 0 { "Surlignages".to_string() } else { format!("Surlignages · {n_surl}") }))
                        .when(n_surl > 0, |d| d.child(bouton_texte("infos-export", "Copier en Markdown", p)
                            .on_click(cx.listener(|this, _, _, cx| this.exporter_surlignages(cx))))))
                    .child(if n_surl == 0 {
                        div().text_size(px(12.)).text_color(p.texte_pale)
                            .child("Sélectionnez du texte, puis choisissez une couleur dans la petite barre qui apparaît.").into_any_element()
                    } else {
                        surl.into_any_element()
                    }),
            )
            .into_any_element()
    }

    /// Menu d'un surlignage (clic dessus) : changer de couleur, copier ou retirer.
    fn menu_surlignage(&self, id: u64, pos: gpui::Point<gpui::Pixels>, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let i = id as usize;
        let mut couleurs = div().flex().gap(px(8.)).px(px(12.)).py(px(8.));
        for (k, (nom, c)) in PdfView::COULEURS_SURLIGNAGE.iter().enumerate() {
            let actif = self.surlignages.get(i).is_some_and(|s| s.couleur == *nom);
            let nom = nom.to_string();
            couleurs = couleurs.child(
                div().id(("surl-couleur", k)).size(px(20.)).rounded_full().bg(h(*c)).cursor_pointer()
                    .border_2().border_color(if actif { p.texte } else { ha(0x00000000) })
                    .on_click(cx.listener(move |this, _, _, cx| this.changer_surlignage(i, Some(nom.clone()), cx))),
            );
        }
        let option = |id: &'static str, ico: &'static str, nom: &'static str| {
            div().id(id).flex().items_center().gap(px(8.)).mx(px(4.)).px(px(8.)).h(px(28.)).rounded(px(6.))
                .cursor_pointer().hover(move |s| s.bg(p.survol)).text_color(p.texte)
                .child(icone(ico, p.texte_doux, 14.)).child(nom)
        };
        let citation = self.surlignages.get(i).map(|s| s.citation.clone()).unwrap_or_default();
        let menu = div().w(px(210.)).py(px(4.)).rounded(px(10.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
            .flex().flex_col()
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(couleurs)
            .child(div().mx(px(8.)).my(px(2.)).h(px(1.)).bg(p.bordure))
            .child(option("surl-copier", "i/copier.svg", "Copier le texte")
                .on_click(cx.listener(move |this, _, _, cx| {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(citation.clone()));
                    this.menu_surl = None;
                    cx.notify();
                })))
            .child(option("surl-retirer", "i/supprimer.svg", "Retirer le surlignage")
                .on_click(cx.listener(move |this, _, _, cx| this.changer_surlignage(i, None, cx))));
        gpui::deferred(
            div().absolute().inset_0()
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| { this.menu_surl = None; cx.notify(); }))
                .child(gpui::anchored().position(pos).child(menu)),
        ).with_priority(3)
    }
}

impl Render for Lecteur {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.planifier_liberation(cx);
        // Retour apres reduction : les pages se redessinent tout de suite.
        if let Some(v) = self.vue.clone() {
            if v.read(cx).est_suspendu() && unsafe { IsIconic(hwnd_de(window)) } == 0 {
                v.update(cx, |v, cx| v.reprendre(cx));
            }
        }
        let p = palette(self.sombre.get());
        let maximisee = window.is_maximized();
        self.plein_ecran = window.is_fullscreen();
        let grain = self.couche_grain(window, cx);
        let page = if self.panneau_reglages { Some(self.page_reglages(p, window, cx)) } else { None };
        let infos = (self.infos && self.vue.is_some() && !self.panneau_reglages).then(|| self.panneau_infos(p, cx));
        // Zoom choisi dans les reglages, applique une fois le document charge.
        // Reprise de la lecture : zoom et page du dernier passage, une fois le document charge.
        if let (Some((page, zoom)), Some(v)) = (self.reprise.clone(), self.vue.clone()) {
            if v.read(cx).is_loaded() {
                self.reprise = None;
                // En « une page » ou « deux pages », le zoom suit la mise en page (pages entieres).
                let zoom = if self.reglages.mise_en_page != 0 { String::new() } else { zoom };
                v.update(cx, |v, cx| {
                    match zoom.as_str() {
                        "" => {}
                        "L" => v.fit_width(cx),
                        "P" => v.fit_page(cx),
                        z => if let Ok(f) = z.parse::<f32>() { v.set_zoom(f, cx) },
                    }
                    v.go_to_page_direct(page, cx);
                });
            }
        }
        if self.zoom_en_attente {
            if let Some(v) = self.vue.clone() {
                if v.read(cx).is_loaded() {
                    self.zoom_en_attente = false;
                    match self.reglages.zoom_ouverture {
                        1 => v.update(cx, |v, cx| v.fit_width(cx)),
                        2 => v.update(cx, |v, cx| v.fit_page(cx)),
                        _ => {}
                    }
                }
            }
        }
        // Bascule vers le nouveau document des que sa premiere page est dessinee (700 ms au plus).
        if let (Some(vieille), Some(v)) = (self.precedente.clone(), self.vue.clone()) {
            let delai = self.bascule_t.is_some_and(|t| t.elapsed() > Duration::from_millis(700));
            if v.read(cx).pret_a_afficher() || delai {
                vieille.update(cx, |x, cx| x.release(window, cx));
                self.precedente = None;
                self.bascule_t = None;
                self.dernier_etat = self.etat(cx);
            }
        }
        let contenu: gpui::AnyElement = match (&self.vue, &self.precedente) {
            (Some(v), Some(vieille)) => div().relative().size_full()
                .child(v.clone())
                .child(div().absolute().inset_0().bg(p.contenu).child(vieille.clone()))
                .into_any_element(),
            (Some(v), None) => v.clone().into_any_element(),
            (None, _) => self.accueil(p, cx).into_any_element(),
        };
        div()
            .key_context("Lecteur")
            .track_focus(&self.focus)
            .on_action(cx.listener(|this, _: &Ouvrir, window, cx| this.demander_fichier(window, cx)))
            .on_action(cx.listener(|this, _: &BasculerBarre, window, cx| {
                // Mode lecture : la barre laterale vient par-dessus le document.
                if this.zen { this.gauche_zen = !this.gauche_zen; } else { this.barre = !this.barre; }
                this.refocaliser(window, cx);
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &Fermer, window, cx| this.fermer(window, cx)))
            .on_action(|_: &Quitter, _, cx| cx.quit())
            .on_action(|_: &PleinEcran, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &Aide, window, cx| {
                this.aide = !this.aide;
                if !this.aide {
                    this.refocaliser(window, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &BasculerSignet, _, cx| this.basculer_signet(cx)))
            .on_action(cx.listener(|this, _: &AjouterDossier, window, cx| this.demander_dossier(window, cx)))
            .on_action(cx.listener(|this, _: &BasculerInfos, window, cx| this.basculer_infos(window, cx)))
            .on_action(cx.listener(|this, _: &ModeZen, window, cx| this.basculer_zen(window, cx)))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if !this.zen { return; }
                let y = f32::from(e.position.y);
                let x = f32::from(e.position.x);
                if x < 6. && !this.gauche_zen { this.gauche_zen = true; cx.notify(); }
                else if x > 280. && this.gauche_zen { this.gauche_zen = false; cx.notify(); }
                if y < 14. && !this.barre_zen { this.barre_zen = true; cx.notify(); }
                else if y > HAUT + 60. && this.barre_zen && this.menu_aff.is_none() { this.barre_zen = false; cx.notify(); }
            }))
            .on_action(cx.listener(|this, _: &OuvrirReglages, window, cx| {
                if this.panneau_reglages { this.fermer_reglages(window, cx) } else { this.ouvrir_reglages(window, cx) }
            }))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if e.keystroke.key == "escape" && (this.menu_aff.is_some() || this.menu_surl.is_some()) {
                    this.menu_aff = None;
                    this.menu_surl = None;
                    cx.notify();
                    return;
                }
                if e.keystroke.key == "escape" && this.zen && !this.panneau_reglages && !this.aide {
                    this.basculer_zen(window, cx);
                    return;
                }
                if e.keystroke.key == "escape" && (this.panneau_reglages || this.aide) {
                    cx.stop_propagation();
                    this.aide = false;
                    if this.panneau_reglages { this.fermer_reglages(window, cx) } else { this.refocaliser(window, cx); cx.notify() }
                }
            }))
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, _, cx| {
                if this.glisse.is_some() && e.pressed_button == Some(gpui::MouseButton::Left) { this.glisser_vers(e.position, cx); }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.glisse.take().is_some() { ecrire_reglages(&this.reglages); Self::diffuser_reglages(cx); }
            }))
            .on_drop(cx.listener(|this, chemins: &ExternalPaths, window, cx| {
                this.recevoir_chemins(chemins.paths().to_vec(), true, window, cx);
            }))
            .size_full().flex().flex_row().relative()
            // Fond teinte de la fenetre ; le document flotte dessus dans une carte arrondie.
            .bg(fond_cadre(&self.reglages, self.sombre.get())).font_family(POLICE).text_size(px(13.)).text_color(p.texte)
            .children(grain)
            .when((self.barre || self.panneau_reglages) && !self.zen, |d| d.child(self.barre_laterale(p, cx)))
            .child({
                let plein = self.plein_ecran;
                let m = if self.zen { 0. } else { self.marge() };
                let r = if m == 0. { 0. } else { RAYON };
                let zen = self.zen;
                let barre_haut = self.barre_haut(p, maximisee, cx).into_any_element();
                // Progression de lecture : fine barre sous la barre du haut.
                let progres = self.dernier_etat.as_ref().filter(|e| e.charge && e.total > 0)
                    .map(|e| e.page as f32 / e.total as f32);
                div()
                    .relative().flex_1().min_w_0().h_full().flex().flex_col()
                    .pt(px(m)).pr(px(m)).pb(px(m)).when(!self.barre || zen, |d| d.pl(px(m)))
                    // La marge du haut sert aussi a deplacer la fenetre.
                    .child(div().absolute().top_0().left_0().right_0().h(px(m)).window_control_area(WindowControlArea::Drag))
                    .child(
                        div()
                            .relative().flex_1().min_h_0().min_w_0().flex().flex_col()
                            .bg(p.contenu).rounded(px(r)).when(!zen, |d| d.border_1().border_color(p.bordure))
                            .when(m > 0., |d| d.shadow_sm())
                            .when(!zen, |d| d.child(barre_haut))
                            .children(progres.filter(|_| !zen).map(|f| div().h(px(2.)).w_full().flex_none()
                                .child(div().h_full().w(gpui::relative(f)).bg(p.accent))))
                            .child(
                                div().flex_1().min_h_0().min_w_0().w_full().overflow_hidden()
                                    .when(!zen, |d| d.border_t_1().border_color(p.bordure))
                                    .bg(p.contenu).rounded_b(px(r))
                                    // Les parametres se posent par-dessus le document, qui reste dessine
                                    // dessous : en les fermant, il est la tout de suite (pas d'eclair).
                                    .child(div().size_full().flex().flex_row()
                                        .child(div().relative().flex_1().min_w_0().h_full().overflow_hidden()
                                            .child(contenu)
                                            .children(page.map(|pg| div().absolute().inset_0().bg(p.contenu).child(pg))))
                                        .children(infos)),
                            )
                            // Mode lecture : la barre du haut revient par-dessus quand la souris
                            // touche le haut de la fenetre.
                            .when(zen && self.barre_zen, |d| d.child(
                                div().absolute().top_0().left_0().right_0().bg(p.contenu)
                                    .border_b_1().border_color(p.bordure).shadow_md()
                                    .child(self.barre_haut(p, maximisee, cx)),
                            )),
                    )
            })
            .when(self.zen && self.gauche_zen, |d| d.child(
                div().absolute().top_0().left_0().bottom_0().bg(fond_cadre(&self.reglages, self.sombre.get()))
                    .border_r_1().border_color(p.bordure).shadow_lg()
                    .child(self.barre_laterale(p, cx)),
            ))
            .children(self.menu_surl.map(|(id, pos)| self.menu_surlignage(id, pos, p, cx)))
            .children(self.menu_aff.map(|pos| self.menu_affichage(pos, p, cx)))            .when(self.aide, |d| d.child(panneau_aide(p, cx)))

    }
}

fn main() {
    // Un PDF passe en argument ("Ouvrir avec") est ouvert directement.
    let args = lire_args();
    plafonner_memoire();
    if let Some(pid) = args.attente { VEILLE_PID.store(pid, Ordering::Relaxed); }

    gpui_platform::application().with_assets(Icones).run(move |cx: &mut App| {
        let args = &args;
        cx.bind_keys([
            KeyBinding::new("ctrl-o", Ouvrir, None),
            KeyBinding::new("ctrl-b", BasculerBarre, None),
            KeyBinding::new("ctrl-w", Fermer, None),
            KeyBinding::new("ctrl-q", Quitter, None),
            KeyBinding::new("f11", PleinEcran, None),
            KeyBinding::new("f1", Aide, None),
            KeyBinding::new("ctrl-,", OuvrirReglages, None),
            KeyBinding::new("ctrl-d", BasculerSignet, None),
            KeyBinding::new("ctrl-shift-o", AjouterDossier, None),
            KeyBinding::new("ctrl-i", BasculerInfos, None),
            KeyBinding::new("ctrl-shift-l", ModeZen, None),
        ]);
        let bornes = match args.bornes {
            Some([x, y, l, h]) => Bounds::new(gpui::point(px(x), px(y)), size(px(l), px(h))),
            None => Bounds::centered(None, size(px(1180.), px(820.)), cx),
        };
        // Rouvrir le dernier document au lancement, si c'est reglé (et hors coquille, qui s'en charge).
        let initial = args.fichier.clone().or_else(|| {
            (!args.reglages && args.coquille.is_none() && lire_reglages().reprendre).then(|| lire_recents().into_iter().next()).flatten()
        });
        let (barre, coquille) = (args.barre, args.coquille.clone());
        let reglages_ouverts = args.reglages;
        let attente = args.attente;
        let ouverte = cx.open_window(
            WindowOptions {
                window_bounds: Some(if args.max { WindowBounds::Maximized(bornes) } else { WindowBounds::Windowed(bornes) }),
                titlebar: Some(TitlebarOptions {
                    title: Some("Yorg".into()),
                    appears_transparent: true,
                    ..Default::default()
                }),
                app_id: Some("yorg".into()),
                // En veille, la fenetre est voilee des sa creation : elle n'apparait qu'a la demande.
                focus: attente.is_none(),
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Lecteur::new(initial.clone(), coquille.is_some() || attente.is_some(), barre, reglages_ouverts, false, window, cx)),
        );
        let signal = args.coquille.clone();
        let (bornes_coquille, max_coquille) = (if args.coquille.is_some() { args.bornes } else { None }, args.max);
        cx.spawn(async move |cx| {
            let r = ouverte.await;
            let Ok(fenetre) = r else { return };
            if FENETRE.load(Ordering::Relaxed) == 0 { FENETRE.store(chercher_fenetre(), Ordering::Relaxed); }
            if let Some(pid) = attente {
                // Veille : on purge la memoire, puis on attend les demandes de la coquille.
                let ex = cx.background_executor().clone();
                cx.background_executor().spawn(async move {
                    ex.timer(Duration::from_millis(1500)).await;
                    liberer_memoire();
                }).detach();
                loop {
                    cx.background_executor().spawn(async move { attendre_demande(pid) }).await;
                    let _ = fenetre.update(cx, |this: &mut Lecteur, window, cx| this.recevoir_demande(window, cx));
                }
            }
            {
                if let (Some(b), false) = (bornes_coquille, max_coquille) { caler_sur(b); }
                cx.update(|cx| cx.activate(true));
                // Laisse le temps au premier affichage, puis previent la coquille.
                cx.background_executor().timer(Duration::from_millis(180)).await;
                if let Some(nom) = &signal { signaler_coquille(nom); }
            }
        })
        .detach();
        cx.on_window_closed(|cx, _| {
            if cx.windows().is_empty() {
                cx.quit();
            }
        })
        .detach();
    });
}
