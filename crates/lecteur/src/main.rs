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

mod apercu;
mod champ;
mod comparer;
mod copie;
mod dessin;
mod documents;
mod formulaire;
mod imprimer;
mod livre;
mod maison;
mod mises_a_jour;
mod pages;
mod rangement;
mod reponses;
mod section;
mod vues;
use section::Section;

actions!(lecteur, [Ouvrir, BasculerBarre, Fermer, Quitter, PleinEcran, Aide, OuvrirReglages, BasculerSignet, ModeZen, AjouterDossier, BasculerInfos, OngletSuivant, OngletPrecedent, CopieAnnotee, BasculerNotes, Accueil, Imprimer, RangerPages, Dessiner, Comparer]);

const POLICE: &str = "Segoe UI";
const MAX_RECENTS: usize = 12;
const HAUT: f32 = 40.0; // hauteur de la barre des onglets
const HAUT_OUTILS: f32 = 38.0; // hauteur de la barre d'outils, sous les onglets
const LATERALE: f32 = 240.0; // largeur de la barre laterale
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
icones!("comparer", "lier", "pointeur", "stylo", "fleche", "cadre", "texte", "signature", "accueil", "annuler", "modifier", "imprimer", "cadenas", "aff-deux", "aff-ensemble", "aff-livre", "aff-page", "ajouter", "apparence", "barre", "bas", "chevron-b", "chevron-d", "citation", "clavier", "coche", "commentaire", "copier", "croix", "dossier-plus", "dossier", "droite", "entiere", "fen-fermer", "fen-max", "fen-min", "fen-rest", "fichier-plus", "fichier", "gauche", "general", "haut", "info", "largeur", "lecture", "marge", "memoire", "maj", "menu", "moins", "palette", "plus", "recherche", "reglages", "retour", "rotation-d", "rotation-g", "ruban", "sommaire", "supprimer", "traduire", "web", "zen");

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
fn fichier_couverture(c: &std::path::Path) -> PathBuf {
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

/// Fiche du livre : metadonnees du PDF, puis XMP, puis page de copyright.
fn faire_fiche(doc: &gpui_pdf::Document, c: &std::path::Path) -> Fiche {
    let i = gpui_pdf::infos_document(doc);
    let (xmp, langue) = gpui_pdf::xmp_et_langue(doc);
    let mut f = Fiche::default();
    let livre = genre_livre(c);
    f.mettre("Titre", i.titre.filter(|t| titre_utile(t)));
    f.mettre("Auteur", i.auteur);
    if let Some(x) = &xmp { f.completer_xmp(x); }
    f.mettre("Langue", langue.filter(|l| l.len() >= 2 && l.chars().all(|c| c.is_ascii_alphabetic() || c == '-')).map(|l| nom_langue(&l)));
    f.mettre("Sujet", i.sujet);
    f.mettre("Mots-clés", i.mots_cles);
    let n = doc.pages().len();
    let texte: String = (0..n.min(12)).filter_map(|p| gpui_pdf::extract_page_text(doc, p)).map(|t| t.text() + "\n").collect();
    f.completer_texte(&texte);
    f.mettre("Pages", Some(n.to_string()));
    // Les pages d'un livre sont faites par Yorg : leur format ne dit rien du fichier.
    f.mettre("Format", livre.map(str::to_string).or(i.format.map(format_papier)));
    f.mettre("Créé le", i.cree);
    f.mettre("Modifié le", i.modifie);
    f.mettre("Créé avec", i.createur);
    f.mettre("Producteur", i.producteur);
    f.mettre("Version", livre.is_none().then(|| format!("PDF {}", i.version)));
    f
}
/// Couverture et fiche d'un document, si elles manquent.
fn garnir(doc: &gpui_pdf::Document, c: &std::path::Path) {
    let (couv, fic) = (fichier_couverture(c), chemin_fiche(&dossier_donnees(), c));
    if !fic.is_file() {
        let _ = fs::create_dir_all(dossier_donnees().join("fiches"));
        let _ = fs::write(&fic, faire_fiche(doc, c).coder());
    }
    if !couv.is_file() { enregistrer_couverture(doc, &couv); }
}

/// Couvertures et fiches manquantes demandees par l'accueil, faites en arriere-plan. Un fichier
/// reste dans le nuage n'est pas lu : cela le telechargerait sans que personne l'ait demande.
fn produire_couvertures(liste: Vec<PathBuf>, cx: &mut App) {
    cx.background_executor().spawn(async move {
        for c in liste {
            if en_ligne(&c) || (fichier_couverture(&c).is_file() && chemin_fiche(&dossier_donnees(), &c).is_file()) { continue; }
            let Ok(o) = documents::lire(&c) else { continue };
            let Ok(doc) = gpui_pdf::parse_with_password(Arc::new(o), "") else { continue };
            garnir(&doc, &c);
        }
        liberer_memoire();
    })
    .detach();
}

// ---------- Surlignages, gardes par document ----------
#[derive(Clone)]
struct Surlignage {
    id: u64,
    page: usize,
    occurrence: usize,
    couleur: String,
    /// Passage surligne ; vide pour un commentaire pose librement dans la page.
    citation: String,
    note: String,
    /// Place dans la page (fractions) ; `y` negatif : pas encore connue.
    x: f32,
    y: f32,
}
fn fichier_surlignages(c: &std::path::Path) -> PathBuf {
    let d = dossier_donnees().join("surlignages");
    let _ = fs::create_dir_all(&d);
    d.join(format!("{}.txt", cle_fichier(c)))
}
fn lire_surlignages(c: &std::path::Path) -> Vec<Surlignage> {
    decoder_surlignages(&fs::read_to_string(fichier_surlignages(c)).unwrap_or_default())
}
/// Une ligne par surlignage : page, occurrence, couleur, citation, puis (depuis la version
/// avec commentaires) note, x et y. Les anciennes lignes se lisent telles quelles.
fn decoder_surlignages(t: &str) -> Vec<Surlignage> {
    t.lines().enumerate().filter_map(|(i, l)| {
        let c: Vec<&str> = l.split('\t').collect();
        let nombre = |k: usize, d: f32| c.get(k).and_then(|v| v.parse().ok()).unwrap_or(d);
        Some(Surlignage {
            id: i as u64,
            page: c.first()?.parse().ok()?,
            occurrence: c.get(1)?.parse().ok()?,
            couleur: c.get(2)?.to_string(),
            citation: c.get(3)?.to_string(),
            note: c.get(4).map(|n| lire_note(n)).unwrap_or_default(),
            x: nombre(5, 0.),
            y: nombre(6, -1.),
        })
    }).collect()
}
fn coder_surlignages(v: &[Surlignage]) -> String {
    v.iter().map(|s| format!("{}\t{}\t{}\t{}\t{}\t{:.4}\t{:.4}", s.page, s.occurrence, s.couleur, s.citation,
        s.note.replace('\\', "\\\\").replace('\n', "\\n").replace(['\t', '\r'], " "), s.x, s.y)).collect::<Vec<_>>().join("\n")
}
fn lire_note(t: &str) -> String {
    let mut s = String::new();
    let mut c = t.chars();
    while let Some(x) = c.next() {
        match (x, if x == '\\' { c.next() } else { None }) {
            ('\\', Some('n')) => s.push('\n'),
            ('\\', Some(y)) => s.push(y),
            (x, _) => s.push(x),
        }
    }
    s
}
fn ecrire_surlignages(c: &std::path::Path, v: &[Surlignage]) {
    let f = fichier_surlignages(c);
    if v.is_empty() { let _ = fs::remove_file(f); return; }
    let _ = fs::write(f, coder_surlignages(v));
}
fn couleur_surlignage(nom: &str) -> Hsla {
    PdfView::COULEURS_SURLIGNAGE.iter().find(|c| c.0 == nom).map(|c| h(c.1)).unwrap_or(h(0xf5c518))
}

/// Ouvre un dossier, un fichier ou une adresse web avec Windows.
fn ouvrir_externe(cible: &str) {
    let _ = std::process::Command::new("explorer").arg(cible).spawn();
}
/// Montre le fichier selectionne dans l'Explorateur.
fn montrer_dans_explorateur(f: &std::path::Path) {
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
    if o >= 1 << 20 { format!("{:.1} Mo", o as f64 / 1048576.).replace('.', ",") } else { format!("{} Ko", o.div_ceil(1024)) }
}
/// « aujourd'hui », « hier », « il y a 3 jours »... depuis une date en secondes.
fn depuis(secs: u64) -> String {
    let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
    let j = maintenant.saturating_sub(secs) / 86400;
    match j { 0 => "aujourd'hui".into(), 1 => "hier".into(), 2..=13 => format!("il y a {j} jours"), 14..=59 => format!("il y a {} semaines", j / 7), _ => format!("il y a {} mois", j / 30) }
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
use yorg_commun::onglets::Onglets;
use yorg_commun::fiches::{chemin_fiche, en_ligne, nom_langue, titre_utile, Fiche};

// ---------- Animations de l'interface ----------
use yorg_commun::transitions::{douceur, Transitions};
thread_local! {
    static ANIMATIONS: std::cell::RefCell<Transitions> = std::cell::RefCell::default();
    static SURVOLS: std::cell::RefCell<std::collections::HashSet<String>> = std::cell::RefCell::default();
    static VUE_RACINE: Cell<Option<gpui::EntityId>> = const { Cell::new(None) };
}
fn oui(b: bool) -> f32 { if b { 1. } else { 0. } }
/// Valeur animee vers `cible` (la premiere fois, elle y est deja).
fn anime(cle: &str, cible: f32, ms: u64) -> f32 {
    ANIMATIONS.with_borrow_mut(|a| a.vers(cle, cible, cible, ms, std::time::Instant::now()))
}
/// De 0 a 1 quand l'element arrive a l'ecran.
fn apparait(cle: &str, ms: u64) -> f32 {
    ANIMATIONS.with_borrow_mut(|a| a.vers(cle, 1., 0., ms, std::time::Instant::now()))
}
/// Debut d'une image : oublie les elements partis, et leur survol.
fn nouvelle_trame(vue: gpui::EntityId) {
    VUE_RACINE.set(Some(vue));
    ANIMATIONS.with_borrow_mut(|a| {
        a.nouvelle_trame();
        SURVOLS.with_borrow_mut(|s| s.retain(|k| a.contient(&format!("survol-{k}"))));
    });
}
/// Survol progressif : de 0 (loin) a 1 (sous la souris).
fn survol(cle: &str) -> f32 {
    let dessus = SURVOLS.with_borrow(|s| s.contains(cle));
    anime(&format!("survol-{cle}"), oui(dessus), if dessus { 110 } else { 180 })
}
trait Survolable: Sized {
    /// Note l'entree et la sortie de la souris, pour `survol`.
    fn suivre_survol(self, cle: impl Into<String>) -> Self;
    /// Fond qui apparait et s'efface en douceur sous la souris.
    fn doux(self, cle: impl Into<String>, couleur: Hsla) -> Self;
}
impl Survolable for gpui::Stateful<gpui::Div> {
    fn suivre_survol(self, cle: impl Into<String>) -> Self {
        let cle = cle.into();
        self.on_hover(move |dessus, _, cx| {
            SURVOLS.with_borrow_mut(|s| if *dessus { s.insert(cle.clone()) } else { s.remove(&cle) });
            if let Some(v) = VUE_RACINE.get() { cx.notify(v); }
        })
    }
    fn doux(self, cle: impl Into<String>, couleur: Hsla) -> Self {
        let cle = cle.into();
        let t = survol(&cle);
        self.when(t > 0., |d| d.bg(couleur.opacity(t))).suivre_survol(cle)
    }
}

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
            accent: h(0xd6a9c8),
        }
    } else {
        Pal {
            laterale: h(CADRE_CLAIR.load(Ordering::Relaxed)), contenu: h(0xffffff), fond_pages: h(0xf4f4f5),
            texte: h(0x1f2225), texte_doux: h(0x5d6064), texte_pale: h(0x9c9fa0),
            bordure: ha(0x00000012), survol: ha(0x0000000b), actif: ha(0x00000014),
            accent: h(0x4a2f44),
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
fn ecrire_entree(nom: &str, chemin: &std::path::Path, valeur: Option<String>) {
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
fn lire_entree(nom: &str, chemin: &std::path::Path) -> Option<String> {
    let cle = chemin.to_string_lossy();
    lire_table(nom).into_iter().find(|(c, _)| *c == cle).map(|(_, v)| v)
}
/// Position : « page zoom » ; zoom = L (largeur), P (page entiere) ou un facteur.
fn lire_position(chemin: &std::path::Path) -> Option<(usize, String)> {
    let v = lire_entree("positions.txt", chemin)?;
    let mut t = v.split_whitespace();
    let p = t.next()?.parse().ok()?;
    Some((p, t.next()?.to_string()))
}
fn lire_signets(chemin: &std::path::Path) -> Vec<usize> {
    lire_entree("signets.txt", chemin).unwrap_or_default().split(',').filter_map(|s| s.parse().ok()).collect()
}

fn nom_court(p: &std::path::Path) -> SharedString {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into()
}
/// Nom d'une copie : toujours un PDF.
fn est_pdf(p: &std::path::Path) -> bool {
    p.extension().map(|e| e.eq_ignore_ascii_case("pdf")).unwrap_or(false)
}
/// Surlignages prets a etre dessines par la vue.
fn surbrillances(liste: Vec<Surlignage>, v: &PdfView) -> Vec<gpui_pdf::Highlight> {
    liste.into_iter().map(|s| {
        let (w, h) = v.taille_page(s.page);
        let (l, k) = (0.024, w / h.max(1.));
        gpui_pdf::Highlight {
            id: s.id, page: s.page, occurrence: s.occurrence, color: couleur_surlignage(&s.couleur),
            region: s.citation.is_empty().then(|| gpui_pdf::NormRect { x: s.x - l / 2., y: s.y - l * k / 2., w: l, h: l * k }),
            quote: s.citation,
        }
    }).collect()
}
fn est_sombre(window: &Window) -> bool {
    matches!(window.appearance(), WindowAppearance::Dark | WindowAppearance::VibrantDark)
}

fn icone(nom: &'static str, couleur: Hsla, taille: f32) -> gpui::Svg {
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
    rotation: u8,
    /// Premiere et derniere pages affichees (une rangee).
    pages: (usize, usize),
    plan: usize,
}

struct Lecteur {
    focus: FocusHandle,
    sombre: Rc<Cell<bool>>,
    vue: Option<Entity<PdfView>>,
    /// Document affiche : c'est l'onglet actif.
    courant: Option<PathBuf>,
    onglets: Onglets<Entity<PdfView>>,
    defil_onglets: gpui::ScrollHandle,
    recents: Vec<PathBuf>,
    /// Bibliotheque : dossiers suivis et fichiers ajoutes (barre laterale).
    biblio: Bibliotheque,
    /// Panneau d'infos du document, a droite (Ctrl+I).
    infos: bool,
    fiche: Option<Fiche>,
    infos_doc: Option<gpui_pdf::InfosPdf>,
    surlignages: Vec<Surlignage>,
    vs: vues::Vues,
    /// Bibliotheque affichee par-dessus la lecture.
    maison: maison::Maison,
    rangement: rangement::Rangement,
    reponses: reponses::Reponses,
    dessins: dessin::Dessins,
    comparer: comparer::Comparer,
    /// Rotation retenue pour ce document, a remettre une fois charge.
    rotation: u8,
    /// Mode lecture : barre laterale montree par-dessus (bord gauche ou Ctrl+B).
    gauche_zen: bool,
    /// Compteur des fermetures : une demande arrivee entre-temps annule le voile differe.
    fermeture: u32,
    /// Fenetre rendue a l'accueil, onglets pas encore liberes (voir `fermer`).
    a_vider: bool,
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
    /// Document quitte, affiche jusqu'a ce que le nouveau soit pret ; son chemin si sa vue
    /// peut etre gardee pour y revenir.
    precedente: Option<(Entity<PdfView>, Option<PathBuf>)>,
    signets: Vec<usize>,
    reprise: Option<(usize, String)>,
    zen: bool,
    barre_zen: bool,
    /// Menu des outils (bouton a trois traits).
    menu: bool,
    /// Onglets qui se referment : place, titre, debut de l'animation.
    sortants: Vec<(usize, SharedString, std::time::Instant)>,
    /// Fondu d'un document a l'autre.
    fondu: Option<std::time::Instant>,
    bascule_t: Option<std::time::Instant>,
    /// Message en bas de la fenetre, et le fichier qu'il permet de montrer.
    avis: Option<(SharedString, Option<PathBuf>)>,
    avis_numero: u32,
    /// Impression en cours : ce drapeau l'arrete.
    impression: Option<Arc<std::sync::atomic::AtomicBool>>,
    fenetre_impression: Option<apercu::FenetreImpression>,
    maj: mises_a_jour::Suivi,
    /// Parties gardees d'une image a l'autre : le defilement ne les recalcule pas.
    cote: Entity<Section>,
    bord: Entity<Section>,
    /// L'etat a change depuis la derniere image (faux quand seul le document a bouge).
    change: bool,
    _abonnements: Vec<Subscription>,
}

impl Lecteur {
    fn new(initial: Option<PathBuf>, coquille: bool, barre: bool, reglages_ouverts: bool, window: &mut Window, cx: &mut Context<Self>) -> Self {
        // Mode veille : voiler la fenetre avant son premier affichage (aucun eclair a l'ecran).
        if VEILLE_PID.load(Ordering::Relaxed) != 0 {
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
        // La croix de la fenetre ferme Yorg, accueil compris.
        if VEILLE_PID.load(Ordering::Relaxed) != 0 {
            let moi = cx.entity().downgrade();
            window.on_window_should_close(cx, move |window, cx| {
                if moi.update(cx, |this, cx| { this.ecrire_fenetre(window, 0); this.rangement_retient(cx) }).unwrap_or(false) { return false; }
                cx.quit();
                false
            });
        }        let focus = cx.focus_handle();
        window.focus(&focus, cx);
        let mut this = Self {
            focus, sombre, vue: None, courant: None, onglets: Onglets::default(), defil_onglets: gpui::ScrollHandle::new(), recents: lire_recents(),
            biblio: Bibliotheque::lire(&dossier_donnees()), infos: false, infos_doc: None, fiche: None, surlignages: Vec::new(),
            vs: vues::Vues::default(), maison: maison::Maison::default(), rangement: Default::default(), reponses: Default::default(), dessins: Default::default(), comparer: Default::default(), rotation: 0, gauche_zen: false, fermeture: 0, a_vider: false, couverture_faite: false,
            barre, aide: false, plein_ecran: false, coquille, liberation: None, reduction: None,
            reglages, systeme_sombre, panneau_reglages: reglages_ouverts, mode_reglages: reglages_ouverts, grain: None,
            glisse: None, bornes_curseurs: Rc::default(), rubrique: 0, zoom_en_attente: false, dernier_etat: None, precedente: None, bascule_t: None,
            signets: Vec::new(), reprise: None, zen: false, barre_zen: false, menu: false, sortants: Vec::new(), fondu: None,
            avis: None, avis_numero: 0, impression: None, fenetre_impression: None, maj: Default::default(),
            cote: Section::nouvelle(|l, p, cx| l.barre_laterale(p, cx), cx),
            bord: Section::nouvelle(|l, p, cx| l.tranche(p, cx), cx), change: true,
            _abonnements: vec![apparence, activation, cx.observe_self(|this, _| this.change = true)],
        };
        // Fenetre reduite : les images des pages sont liberees ; elles se redessinent
        // quand la fenetre revient. Verification legere toutes les 2 secondes.
        let hwnd = hwnd_de(window);
        this.reduction = Some(cx.spawn_in(window, async move |this, cx| {
            let mut avant = false;
            loop {
                cx.background_executor().timer(Duration::from_secs(2)).await;
                let reduite = unsafe { IsIconic(hwnd) } != 0;
                if reduite == avant { continue; }
                avant = reduite;
                let vivant = this.update_in(cx, |this, window, cx| {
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
            }
        }));
        this.appliquer_reglages(cx);
        Self::suivre_maj(cx);
        if let Some(p) = initial {
            this.ouvrir_chemin(p, window, cx);
        }
        this
    }

    /// Applique les reglages (couleur, apparence...) et previent la vue PDF.
    fn appliquer_reglages(&mut self, cx: &mut Context<Self>) {
        publier_cadre(&self.reglages);
        let actives = self.reglages.animations && !cx.reduce_motion();
        ANIMATIONS.with_borrow_mut(|a| a.actives = actives);
        gpui_pdf::ANIMATIONS.store(actives, Ordering::Relaxed);
        appliquer_plafond(PLAFONDS[self.reglages.plafond].1);
        if let Some(c) = self.courant.clone() { self.lire_affichage(&c); }
        let (f, m) = (self.vs.papier, self.vs.mise);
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
        let avant = (self.reglages.maj, self.reglages.canal);
        f(&mut self.reglages);
        ecrire_reglages(&self.reglages);
        if avant != (self.reglages.maj, self.reglages.canal) { self.maj_reglee(cx); }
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
        // Ouverts depuis l'accueil : on y retourne, que des documents attendent ou non.
        if self.mode_reglages && self.coquille {
            self.aller_accueil(window, cx);
            return;
        }
        self.panneau_reglages = false;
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
        let Some(v) = self.vue.clone() else { return };
        let page = v.read(cx).page_courante();
        self.basculer_ruban(page, cx);
    }

    /// Pose ou retire le ruban d'une page.
    fn basculer_ruban(&mut self, page: usize, cx: &mut Context<Self>) {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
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
        self.chercher_titres(cx);
        cx.notify();
    }

    /// Mode lecture : sans barre laterale ni barre du haut (elle revient en haut de l'ecran).
    fn basculer_zen(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.zen = !self.zen;
        self.barre_zen = false;
        self.gauche_zen = false;
        self.menu = false;
        self.refocaliser(window, cx);
        cx.notify();
    }

    /// Menu a trois traits : tout ce qui n'a pas besoin d'etre sous la main en permanence.
    /// `t` : ouverture, de 0 a 1 ; `haut` et `droite` : coin d'ou il descend.
    fn menu_outils(&self, t: f32, haut: f32, droite: f32, hauteur_max: f32, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let ligne = |id: &'static str, ico: &'static str, nom: &'static str, touche: &'static str, actif: bool| {
            div().id(id).flex().flex_none().items_center().gap(px(10.)).mx(px(6.)).px(px(8.)).h(px(30.)).rounded(px(7.))
                .cursor_pointer().text_color(p.texte).doux(format!("menu-{id}"), p.survol)
                .child(icone(ico, if actif { p.accent } else { p.texte }, 18.))
                .child(nom)
                .when(actif, |d| d.child(icone("i/coche.svg", p.texte, 18.)))
                .when(id == "m-reglages" && self.maj_a_signaler(), |d| d.child(point()))
                .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child(touche))
        };
        let trait_ = || div().flex_none().mx(px(14.)).my(px(5.)).h(px(1.)).bg(p.bordure);
        let menu = div().id("menu-outils").w(px(268.)).max_h(px(hauteur_max)).overflow_y_scroll().py(px(6.)).rounded(px(12.))
            .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
            .flex().flex_col().opacity(t)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(ligne("m-infos", "i/info.svg", "Infos du document", "Ctrl+I", self.infos)
                .on_click(cx.listener(|this, _, window, cx| { this.menu = false; this.basculer_infos(window, cx); })))
            .child(ligne("m-zen", "i/zen.svg", "Mode lecture", "Ctrl+Maj+L", self.zen)
                .on_click(cx.listener(|this, _, window, cx| this.basculer_zen(window, cx))))
            .child(ligne("m-plein", "i/fen-max.svg", "Plein écran", "F11", self.plein_ecran)
                .on_click(cx.listener(|this, _, window, cx| { this.menu = false; window.toggle_fullscreen(); this.refocaliser(window, cx); cx.notify(); })))
            .child(ligne("m-imprimer", "i/imprimer.svg", "Imprimer", "Ctrl+P", false)
                .on_click(cx.listener(|this, _, window, cx| { this.menu = false; cx.notify(); this.imprimer(window, cx); })))
            .child(ligne("m-comparer", "i/comparer.svg", "Comparer côte à côte", "Ctrl+Maj+K", false)
                .on_click(cx.listener(|this, _, window, cx| this.basculer_comparer(window, cx))))
            .child(ligne("m-ranger", "i/aff-ensemble.svg", "Ranger les pages", "Ctrl+Maj+P", false)
                .on_click(cx.listener(|this, _, window, cx| this.ouvrir_rangement(window, cx))))
            .child(ligne("m-copie", "i/fichier-plus.svg", "Enregistrer une copie", "Ctrl+S", false)
                .on_click(cx.listener(|this, _, window, cx| { this.menu = false; this.enregistrer_copie(window, cx); })))
            .child(trait_())
            .child(ligne("m-aide", "i/clavier.svg", "Raccourcis clavier", "F1", false)
                .on_click(cx.listener(|this, _, _, cx| { this.menu = false; this.aide = true; cx.notify(); })))
            .child(ligne("m-reglages", "i/reglages.svg", "Paramètres", "Ctrl+,", false)
                .on_click(cx.listener(|this, _, window, cx| { this.menu = false; this.ouvrir_reglages(window, cx); })));
        gpui::deferred(
            div().absolute().inset_0()
                // Ouvert : un clic ailleurs le referme. En se refermant, il ne gene plus rien.
                .when(self.menu, |d| d.occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| { this.menu = false; cx.notify(); })))
                .child(div().absolute().top(px(haut - (1. - t) * 8.)).right(px(droite)).child(menu)),
        ).with_priority(3)
    }

    fn ouvrir_reglages(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rangement_retient(cx) { return; }
        self.maison.ouverte = false;
        self.panneau_reglages = true;
        self.aide = false;
        window.focus(&self.focus, cx);
        cx.notify();
    }
    /// Affiche un document : son onglet s'il est deja ouvert, sinon un nouvel onglet.
    fn ouvrir_chemin(&mut self, chemin: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.fermer_impression(window, cx);
        if !chemin.is_file() || self.rangement_retient(cx) { return; }
        self.maison.ouverte = false;
        let nouvel_onglet = self.onglets.position(&chemin).is_none();
        let i = self.onglets.ouvrir(&chemin);
        let chemin = self.onglets.liste()[i].chemin.clone();
        self.defil_onglets.scroll_to_item(i);
        if self.courant.as_ref() == Some(&chemin) {
            cx.notify();
            return;
        }
        self.menu = false;
        // Le document precedent reste affiche par-dessus tant que le nouveau n'a pas dessine
        // sa premiere page : on passe de l'un a l'autre d'un coup, sans ecran vide.
        if let Some(vieille) = self.precedente.take() {
            self.garer(vieille, window, cx);
        }
        self.fondu = None;
        // Une vue quittee avant d'avoir repris sa page n'est pas gardee : elle se rouvrira.
        let gardable = self.reprise.is_none() && !self.zoom_en_attente;
        let quitte = self.courant.clone().filter(|_| gardable);
        self.precedente = self.vue.take().map(|v| (v, quitte));
        if self.precedente.is_some() {
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(700)).await;
                let _ = this.update(cx, |_, cx| cx.notify());
            })
            .detach();
            self.bascule_t = Some(std::time::Instant::now());
        }
        self.signets = lire_signets(&chemin);
        self.oublier_vues(window, cx);
        self.rotation = self.lire_affichage(&chemin);
        let (vue, neuve) = match self.onglets.prendre(&chemin) {
            Some(v) => {
                let (filtre, mise) = (self.vs.papier, self.vs.mise);
                self.rotation = 0;
                let signets = self.signets.clone();
                v.update(cx, |v, cx| {
                    v.reprendre(cx);
                    v.set_filtre(filtre, cx);
                    v.set_mise_en_page(mise, cx);
                    v.set_signets(signets, cx);
                });
                self.reprise = None;
                (v, false)
            }
            None => {
                self.reprise = lire_position(&chemin);
                (self.creer_vue(&chemin, cx), true)
            }
        };
        self.suivre_vue(vue, chemin, neuve, nouvel_onglet, window, cx);
    }

    /// Vue PDF d'un document, aux reglages actuels.
    fn creer_vue(&self, chemin: &std::path::Path, cx: &mut Context<Self>) -> Entity<PdfView> {
        let sombre = self.sombre.clone();
        let style = Rc::new(move || {
            let p = palette(sombre.get());
            PdfStyle {
                bg: gpui::transparent_black(), surface: p.contenu, border: p.bordure, placeholder_bg: p.survol,
                fond: p.fond_pages, placeholder_fg: p.texte_pale, header_fg: p.texte, header_muted: p.texte_doux,
            }
        });
        let c = chemin.to_path_buf();
        let c2 = c.clone();
        let (filtre, mise) = (self.vs.papier, self.vs.mise);
        let signets = self.signets.clone();
        let moi = cx.entity().downgrade();
        cx.new(|cx| {
            let mut v = PdfView::new(c, style, Rc::new(|| 1.0), cx);
            v.set_header_visible(false, cx);
            v.set_hote(true);
            v.set_nom_document(nom_court(&c2).to_string());
            v.set_filtre(filtre, cx);
            v.set_mise_en_page(mise, cx);
            v.set_signets(signets.clone(), cx);
            // Surlignages : la barre de selection en cree, un clic dessus ouvre leur menu.
            let m1 = moi.clone();
            v.set_on_create_highlight(Rc::new(move |pg: usize, q: String, occ: usize, coul: SharedString, window: &mut Window, cx: &mut App| {
                let _ = m1.update(cx, |this, cx| this.ajouter_surlignage(pg, q, occ, coul.to_string(), window, cx));
            }));
            let m2 = moi.clone();
            v.set_on_highlight(Rc::new(move |id: u64, window: &mut Window, cx: &mut App| {
                let _ = m2.update(cx, |this, cx| this.ecrire_commentaire(id, window, cx));
            }));
            let m3 = moi.clone();
            v.set_on_survol(Rc::new(move |id: u64, dessus: bool, _: &mut Window, cx: &mut App| {
                let _ = m3.update(cx, |this, cx| this.survoler_note(dessus.then_some(id), cx));
            }));
            v
        })
    }

    /// Met la vue en place dans la fenetre et suit son etat.
    fn suivre_vue(&mut self, vue: Entity<PdfView>, chemin: PathBuf, neuve: bool, nouvel_onglet: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.surlignages = lire_surlignages(&chemin);
        self.dessins.liste = dessin::lire_dessins(&chemin);
        self.infos_doc = None;
        self.fiche = None;
        self.couverture_faite = false;
        // La barre de titre suit l'etat du document (page courante, zoom...).
        self._abonnements.truncate(3);
        // La barre ne se redessine que si l'etat du document change (pas a chaque image du defilement).
        self._abonnements.push(cx.observe(&vue, |this: &mut Lecteur, _, cx| {
            this.lier_volets(cx);
            let e = this.etat(cx);
            // La position de lecture est gardee a chaque changement de page ou de zoom.
            if let (Some(n), Some(c)) = (&e, this.courant.clone()) {
                let a = this.dernier_etat.as_ref();
                let change = a.is_none_or(|a| a.page != n.page || a.zoom != n.zoom || a.largeur != n.largeur || a.entiere != n.entiere);
                if n.charge && this.reprise.is_none() && this.precedente.is_none() && change {
                    let z = if n.largeur { "L".to_string() } else if n.entiere { "P".to_string() } else { format!("{:.3}", n.zoom) };
                    ecrire_entree("positions.txt", &c, Some(format!("{} {} {}", n.page.saturating_sub(1), z, n.total)));
                }
                if n.charge && this.rotation == 0 && this.precedente.is_none() && a.is_some_and(|a| a.charge && a.rotation != n.rotation) {
                    this.ecrire_affichage(cx);
                }
            }
            if e.as_ref().is_some_and(|e| e.charge) && !this.couverture_faite {
                this.couverture_faite = true;
                this.produire_couverture(cx);
                this.chercher_formulaire(cx);
                this.pousser_dessins(cx);
                this.chercher_titres(cx);
                // Document ouvert avec le plan deja affiche : ses titres sont cherches aussi.
                if this.barre && this.vs.cote == vues::PLAN { this.montrer_panneau(vues::PLAN, cx); }
            }
            if e != this.dernier_etat || this.precedente.is_some() {
                this.dernier_etat = e;
                cx.notify();
            }
        }));
        self._abonnements.push(cx.subscribe_in(&vue, window, |this, _, e: &gpui_pdf::PdfEvent, window, cx| match e {
            gpui_pdf::PdfEvent::PlanDemande => {
                let deja = this.barre && this.vs.cote == vues::PLAN;
                this.barre = true;
                this.montrer_panneau(if deja { vues::BIBLIO } else { vues::PLAN }, cx);
            }
            gpui_pdf::PdfEvent::Ruban(p) => this.basculer_ruban(*p, cx),
            gpui_pdf::PdfEvent::Commenter(p, x, y) if *p != usize::MAX => this.commenter_ici(*p, *x, *y, window, cx),
            gpui_pdf::PdfEvent::Commenter(..) => { this.vs.pose = false; cx.notify(); }
            gpui_pdf::PdfEvent::Ensemble if !this.vs.ensemble => this.basculer_ensemble(window, cx),
            gpui_pdf::PdfEvent::Pointeur(page, x, y, phase) => this.pointer_dessin(*page, *x, *y, *phase, window, cx),
            gpui_pdf::PdfEvent::ZoneCliquee(i) => this.cliquer_zone(*i, window, cx),
            gpui_pdf::PdfEvent::LockChanged => this.verrou_change(window, cx),
            _ => {}
        }));
        window.focus(&vue.focus_handle(cx), cx);
        self.vue = Some(vue);
        self.pousser_surlignages(cx);
        window.set_window_title(&format!("{} - Yorg", nom_court(&chemin)));
        self.recents.retain(|p| p != &chemin);
        self.recents.insert(0, chemin.clone());
        self.recents.truncate(MAX_RECENTS);
        ecrire_recents(&self.recents);
        if nouvel_onglet && self.reglages.ajout_auto && self.biblio.ajouter_fichier(&chemin) {
            self.biblio.ecrire(&dossier_donnees());
        }
        let maintenant = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
        ecrire_entree("ouvertures.txt", &chemin, Some(maintenant.to_string()));
        self.courant = Some(chemin);
        self.zoom_en_attente = neuve && self.reprise.is_none() && self.reglages.zoom_ouverture != 0;
        cx.notify();
    }

    /// Document quitte : sa vue est gardee sans ses images si son onglet est encore ouvert
    /// (retour immediat, au meme endroit), sinon elle est liberee.
    fn garer(&mut self, (vue, chemin): (Entity<PdfView>, Option<PathBuf>), window: &mut Window, cx: &mut Context<Self>) {
        let garde = chemin.filter(|c| self.onglets.position(c).is_some() && vue.read(cx).is_loaded());
        let a_liberer = match garde {
            Some(c) => {
                vue.update(cx, |v, cx| v.liberer_images(window, cx));
                let poids = fs::metadata(&c).map(|m| m.len()).unwrap_or(0);
                self.onglets.garer(&c, vue, poids)
            }
            None => vec![vue],
        };
        for v in a_liberer {
            v.update(cx, |v, cx| v.release(window, cx));
        }
    }

    /// Clic sur un onglet (ou sur un document) : il s'affiche, les parametres se ferment.
    fn afficher(&mut self, chemin: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.maison.ouverte = false;
        self.panneau_reglages = false;
        self.mode_reglages = false;
        if chemin.is_file() {
            self.ouvrir_chemin(chemin, window, cx);
        } else {
            // Fichier deplace ou supprime entre-temps.
            self.fermer_onglet(&chemin, window, cx);
        }
        self.refocaliser(window, cx);
        cx.notify();
    }

    /// Ferme un onglet ; le dernier laisse la place a la bibliotheque.
    fn fermer_onglet(&mut self, chemin: &PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        if self.rangement_retient(cx) { return; }
        if let Some(k) = self.onglets.position(chemin).filter(|_| self.reglages.animations && self.onglets.liste().len() > 1) {
            self.sortants.push((k, self.onglets.titres()[k].clone().into(), std::time::Instant::now()));
        }
        if self.courant.as_ref() != Some(chemin) {
            if let Some((Some(v), _)) = self.onglets.fermer(chemin) {
                v.update(cx, |v, cx| v.release(window, cx));
            }
            cx.notify();
            return;
        }
        let mut ferme = chemin.clone();
        while self.onglets.liste().len() > 1 {
            let Some((vue, Some(suivant))) = self.onglets.fermer(&ferme) else { break };
            if let Some(v) = vue { v.update(cx, |v, cx| v.release(window, cx)); }
            if suivant.is_file() {
                self.ouvrir_chemin(suivant, window, cx);
                return;
            }
            ferme = suivant;
        }
        self.fermer(window, cx);
    }

    fn changer_onglet(&mut self, sens: isize, window: &mut Window, cx: &mut Context<Self>) {
        if let Some(c) = self.courant.as_ref().and_then(|c| self.onglets.voisin(c, sens)) {
            self.afficher(c, window, cx);
        }
    }

    /// Ferme tous les onglets et libere leurs vues.
    fn vider(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.fermer_volet(window, cx);
        self.fermer_impression(window, cx);
        self.comparer.choix = false;
        let mut vues = self.onglets.vider();
        vues.extend(self.vue.take());
        vues.extend(self.precedente.take().map(|p| p.0));
        for v in vues {
            v.update(cx, |v, cx| v.release(window, cx));
        }
        self._abonnements.truncate(3);
        self.courant = None;
        self.dernier_etat = None;
        self.reprise = None;
        self.zoom_en_attente = false;
        self.infos_doc = None;
        self.fiche = None;
        self.signets.clear();
        self.surlignages.clear();
        self.oublier_vues(window, cx);
        self.menu = false;
        self.fondu = None;
        self.sortants.clear();
        self.a_vider = false;
        window.set_window_title("Yorg");
    }

    /// Mode veille : la coquille demande d'afficher un document (ou les reglages).
    fn recevoir_demande(&mut self, window: &mut Window, cx: &mut Context<Self>) {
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
        // Une fermeture en cours (voir `fermer`) est annulee : la fenetre resservira. Pas pour
        // les couvertures : l'accueil les demande juste apres son retour, et le lecteur restait
        // alors affiche derriere lui, avec une deuxieme icone dans la barre des taches.
        self.fermeture += 1;
        if self.a_vider { self.vider(window, cx); }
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
            self.relire_maj(cx);
            self.ouvrir_reglages(window, cx);
        } else if mode == "onglets" {
            let liste = txt.lines().skip(2).map(|l| PathBuf::from(l.trim())).filter(|p| p.is_file()).collect();
            self.panneau_reglages = false;
            self.mode_reglages = false;
            self.rouvrir_onglets(liste, window, cx);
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

    /// Place de la fenetre pour l'accueil, et nombre d'onglets qui attendent derriere lui.
    fn ecrire_fenetre(&self, window: &Window, en_attente: usize) {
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
            let _ = fs::write(d, format!("{} {} {} {} {} {} {en_attente}", z[0], z[1], z[2], z[3], max, self.barre as u8));
        }
    }

    /// Ferme tous les onglets : la bibliotheque s'affiche a leur place, sans changer de fenetre.
    fn fermer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vider(window, cx);
        self.maison.ouverte = false;
        self.relire_maison(cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }
    /// Montre l'accueil complet ; les documents restent ouverts et prets derriere lui.
    fn aller_accueil(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        self.rendre_la_main(!self.onglets.liste().is_empty(), window, cx);
    }
    fn rendre_la_main(&mut self, garder: bool, window: &mut Window, cx: &mut Context<Self>) {
        let veille = VEILLE_PID.load(Ordering::Relaxed);
        // Mode veille : l'accueil reapparait d'abord, a la meme place, et le lecteur ne se
        // voile qu'ensuite. Dans l'autre ordre on voyait le bureau un instant (clignotement).
        if veille != 0 {
            self.ecrire_fenetre(window, if garder { self.onglets.liste().len() } else { 0 });
            unsafe { AllowSetForegroundWindow(u32::MAX); }
            PRINCIPALE_VISIBLE.store(false, Ordering::Relaxed);
            signaler_coquille(&format!("Local\\LecteurPDF-retour-{veille}"));
            self.fermeture += 1;
            self.a_vider = !garder;
            let n = self.fermeture;
            cx.spawn_in(window, async move |this, cx| {
                cx.background_executor().timer(Duration::from_millis(200)).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.fermeture != n || PRINCIPALE_VISIBLE.load(Ordering::Relaxed) { return; }
                    voiler(fenetre_principale(), true);
                    this.maison.ouverte = false;
                    if garder {
                        // Les images se redessinent au retour ; en attendant, la memoire est rendue.
                        this.panneau_reglages = false;
                        this.mode_reglages = false;
                        if let Some(v) = this.vue.clone() { v.update(cx, |v, cx| v.liberer_images(window, cx)); }
                        return;
                    }
                    this.vider(window, cx);
                    this.panneau_reglages = false;
                    this.mode_reglages = false;
                    this.aide = false;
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
            self.ecrire_fenetre(window, 0);
            unsafe { AllowSetForegroundWindow(u32::MAX); }
            std::process::exit(10);
        }
        self.vider(window, cx);
        window.focus(&self.focus, cx);
        cx.notify();
    }

    /// Ctrl+O : un ou plusieurs PDF ; ils rejoignent la bibliotheque et s'ouvrent en onglets.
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
    /// `ouvrir`, chaque PDF a son onglet (20 au plus) et le premier s'affiche.
    fn recevoir_chemins(&mut self, chemins: Vec<PathBuf>, ouvrir: bool, window: &mut Window, cx: &mut Context<Self>) {
        let mut pdfs = Vec::new();
        for c in &chemins {
            if c.is_dir() {
                self.biblio.ajouter_dossier(c);
            } else if est_document(c) {
                self.biblio.ajouter_fichier(c);
                pdfs.push(c.clone());
            }
        }
        self.biblio.ecrire(&dossier_donnees());
        self.relire_maison(cx);
        if let (true, Some(p)) = (ouvrir, pdfs.first().cloned()) {
            for c in pdfs.iter().take(20) { self.onglets.ouvrir(c); }
            self.afficher(p, window, cx);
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
        let liste = self.surlignages.clone();
        cx.defer(move |cx| v.update(cx, |v, cx| {
            let hl = surbrillances(liste, v);
            v.set_highlights(hl, cx);
        }));
    }

    /// Passage surligne. Une couleur precedee de « + » ouvre aussi son commentaire.
    fn ajouter_surlignage(&mut self, page: usize, citation: String, occurrence: usize, couleur: String, window: &mut Window, cx: &mut Context<Self>) {
        let citation = citation.replace(['\t', '\n', '\r'], " ");
        if citation.trim().is_empty() { return; }
        let commenter = couleur.starts_with('+');
        let couleur = couleur.trim_start_matches('+').to_string();
        let id = self.id_libre();
        self.surlignages.push(Surlignage { id, page, occurrence, couleur, citation, note: String::new(), x: 0., y: -1. });
        self.surlignages.sort_by_key(|s| s.page);
        self.garder_surlignages();
        self.pousser_surlignages(cx);
        if commenter { self.ecrire_commentaire(id, window, cx); }
        cx.notify();
    }

    /// Rubans, surlignages et commentaires en Markdown, dans le presse-papiers.
    fn exporter_surlignages(&self, cx: &mut Context<Self>) {
        let nom = self.courant.as_ref().map(|c| nom_court(c)).unwrap_or_default();
        let mut t = format!("# {nom}\n\n");
        for s in &self.surlignages {
            if !s.citation.is_empty() { t += &format!("> {}\n\n", s.citation.trim()); }
            if !s.note.is_empty() { t += &format!("{}\n\n", s.note.trim()); }
            t += &format!("(page {})\n\n", s.page + 1);
        }
        if !self.signets.is_empty() {
            t += &format!("Pages marquées : {}\n", self.signets.iter().map(|p| (p + 1).to_string()).collect::<Vec<_>>().join(", "));
        }
        cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
    }

    /// Message court en bas de la fenetre ; il s'efface seul apres quelques secondes.
    fn avertir(&mut self, texte: impl Into<SharedString>, fichier: Option<PathBuf>, cx: &mut Context<Self>) {
        self.avis = Some((texte.into(), fichier));
        self.avis_numero += 1;
        let n = self.avis_numero;
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(Duration::from_secs(9)).await;
            let _ = this.update(cx, |this, cx| if this.avis_numero == n { this.avis = None; cx.notify(); });
        }).detach();
        cx.notify();
    }
    fn bandeau_avis(&self, p: Pal, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let (texte, fichier) = self.avis.clone()?;
        let t = apparait(&format!("avis-{}", self.avis_numero), 180);
        Some(gpui::deferred(div().absolute().left_0().right_0().bottom(px(22. - 8. * (1. - t))).flex().justify_center().child(
            div().id("avis").block_mouse_except_scroll().opacity(t).max_w(px(560.)).flex().items_center().gap(px(12.)).pl(px(14.)).pr(px(8.)).py(px(7.)).rounded(px(11.))
                .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
                .child(div().min_w_0().child(texte))
                .children(fichier.map(|f| bouton_texte("avis-montrer", "Montrer dans le dossier", p)
                    .on_click(cx.listener(move |this, _, _, cx| { montrer_dans_explorateur(&f); this.avis = None; cx.notify(); }))))
                .children(self.impression.clone().map(|a| bouton_texte("avis-arreter", "Arrêter", p)
                    .on_click(move |_, _, _| a.store(true, Ordering::Relaxed))))
                .child(div().id("avis-fermer").size(px(22.)).flex_none().rounded(px(6.)).flex().items_center().justify_center().cursor_pointer()
                    .hover(move |s| s.bg(p.survol)).child(icone("i/croix.svg", p.texte, 14.))
                    .on_click(cx.listener(|this, _, _, cx| { this.avis = None; cx.notify(); }))),
        )).with_priority(4).into_any_element())
    }

    /// Couverture du document ouvert (une fois), pour l'accueil et le panneau d'infos.
    fn produire_couverture(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
        // Un document protege ne laisse ni couverture ni fiche sur le disque.
        if v.read(cx).est_protege() { return; }
        if fichier_couverture(&c).is_file() && chemin_fiche(&dossier_donnees(), &c).is_file() { return; }
        let Some(doc) = v.read(cx).document() else { return };
        cx.spawn(async move |this, cx| {
            cx.background_executor().spawn(async move { garnir(&doc, &c) }).await;
            let _ = this.update(cx, |this, _| this.fiche = None);
            let _ = this.update(cx, |_, cx| cx.notify());
        })
        .detach();
    }

    fn basculer_infos(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.infos = !self.infos;
        self.infos_doc = None;
        self.fiche = None;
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
        let v = self.precedente.as_ref().filter(|_| self.fondu.is_none()).map(|p| &p.0).or(self.vue.as_ref())?.read(cx);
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
            rotation: v.rotation(),
            pages: v.pages_affichees(),
            plan: v.plan().len(),
        })
    }
}

type Clic = Box<dyn Fn(&ClickEvent, &mut Window, &mut App) + 'static>;

/// Un bouton de la barre : execute une action sur la vue PDF puis lui rend le clavier.
fn sur_vue<F: Fn(&mut PdfView, &mut Context<PdfView>) + 'static>(
    f: F,
    cx: &mut Context<Lecteur>,
) -> Clic {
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
            .bg(p.texte).text_color(p.contenu)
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
    bouton_icone_taille(id, nom, 18., actif, bulle, p)
}

fn bouton_icone_taille(
    id: &'static str,
    nom: &'static str,
    taille: f32,
    actif: bool,
    bulle: &'static str,
    p: Pal,
) -> gpui::Stateful<gpui::Div> {
    div()
        .id(id)
        .flex().items_center().justify_center().size(px(28.)).rounded(px(7.)).flex_none()
        .cursor_pointer()
        .map(|d| if actif { d.bg(p.actif) } else { d.doux(id, p.survol) })
        .active(move |s| s.bg(p.actif))
        .child(icone(nom, p.texte, taille))
        .tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into())
}

impl Lecteur {
    /// Barre laterale : la bibliotheque (comme Quiet : dossiers depliables, puis fichiers),
    /// ou la navigation des parametres quand ils sont ouverts.
    fn barre_laterale(&self, p: Pal, cx: &mut Context<Self>) -> gpui::AnyElement {
        if self.panneau_reglages {
            return self.nav_reglages(p, cx).into_any_element();
        }
        let mut liste = div().flex().flex_col().gap(px(1.));
        if self.biblio.est_vide() {
            liste = liste.child(div().px(px(8.)).py(px(6.)).text_size(px(12.)).text_color(p.texte_pale)
                .child("Ajoutez des documents ou un dossier : ils resteront listés ici."));
        }
        // Un dossier se deplie et se replie en douceur : ses lignes glissent sous son nom.
        let mut i = 0;
        for (k, d) in self.biblio.dossiers.iter().enumerate() {
            let t = anime(&format!("dossier-{}", d.chemin.display()), oui(d.ouvert), 220);
            liste = liste.child(self.ligne_dossier(i, k, t, p, cx));
            i += 1;
            if t > 0. && !d.fichiers.is_empty() {
                let mut bloc = div().flex().flex_col().flex_none().gap(px(1.))
                    .when(t < 1., |b| b.h(px((d.fichiers.len() as f32 * 31. - 1.) * t)).overflow_hidden().opacity(t));
                for f in &d.fichiers {
                    bloc = bloc.child(self.ligne_fichier(i, f, false, p, cx));
                    i += 1;
                }
                liste = liste.child(bloc);
            }
        }
        for (k, f) in self.biblio.fichiers.iter().enumerate() {
            let apres_dossier = k == 0 && !self.biblio.dossiers.is_empty();
            liste = liste.child(div().when(apres_dossier, |d| d.mt(px(8.))).child(self.ligne_fichier(i, f, true, p, cx)));
            i += 1;
        }
        let lien = div().id("ajouter-dossier").flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).mt(px(8.)).rounded(px(8.)).flex_none()
            .cursor_pointer().text_color(p.texte_doux).doux("ajouter-dossier", p.survol).hover(move |s| s.text_color(p.texte))
            .child(icone("i/dossier-plus.svg", p.texte, 18.)).child("Suivre un dossier")
            .on_click(cx.listener(|this, _, window, cx| this.demander_dossier(window, cx)));
        liste = liste.child(lien);
        let document = self.vue.is_some();
        let tete = div().h(px(HAUT + self.marge())).flex_none().flex().items_end().px(px(10.)).pb(px(5.));
        div()
            .flex().flex_col().w(px(LATERALE)).h_full().flex_none()
            .child(if document {
                tete.child(self.choix_panneau(p, cx))
            } else {
                // Sans document, il n'y a que la bibliotheque : la bande deplace la fenetre.
                tete.child(div().flex_1().h_full().flex().items_end().pl(px(6.)).pb(px(5.)).window_control_area(WindowControlArea::Drag)
                    .text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_pale).child("Bibliothèque"))
            })
            .child(if document && self.vs.cote != vues::BIBLIO {
                div().flex_1().min_h_0().pt(px(4.)).opacity(apparait(&format!("panneau-vue-{}", self.vs.cote), 170)).child(self.vue_panneau(p, cx)).into_any_element()
            } else {
                div().id("defil").flex_1().min_h_0().px(px(8.)).pt(px(4.)).pb(px(8.)).overflow_y_scroll().child(liste).into_any_element()
            })
            .child(self.pied_reglages(p, cx))
            .into_any_element()
    }

    /// Au pied de la barre laterale, quel que soit le panneau : les parametres, comme a l'accueil.
    fn pied_reglages(&self, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        div().flex_none().px(px(8.)).pt(px(4.)).pb(px(8.)).child(
            div().id("pied-reglages").group("pied-reglages").flex().items_center().gap(px(8.)).px(px(8.)).h(px(32.)).rounded(px(8.))
                .cursor_pointer().text_color(p.texte_doux).doux("pied-reglages", p.survol).hover(move |s| s.text_color(p.texte))
                .child(icone("i/reglages.svg", p.texte, 18.))
                .child("Paramètres")
                .when(self.maj_a_signaler(), |d| d.child(point()))
                .child(div().ml_auto().text_size(px(11.)).text_color(p.texte_pale).child("Ctrl+,"))
                .on_click(cx.listener(|this, _, window, cx| this.ouvrir_reglages(window, cx))),
        )
    }

    /// Un PDF de la bibliotheque ; `retirable` : ajoute seul (ceux d'un dossier suivent le dossier).
    fn ligne_fichier(&self, i: usize, chemin: &PathBuf, retirable: bool, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let actif = self.courant.as_ref() == Some(chemin);
        let choisi = anime(&format!("choisi-{}", chemin.display()), oui(actif), 180);
        let c_ouvrir = chemin.clone();
        let c_retirer = chemin.clone();
        let complet: SharedString = chemin.to_string_lossy().into_owned().into();
        let nom: SharedString = yorg_commun::fiches::nom_lisible(chemin).into();
        div()
            .id(("biblio", i))
            .group("ligne")
            .flex().items_center().gap(px(8.)).px(px(8.)).h(px(30.)).rounded(px(8.)).flex_none()
            .cursor_pointer()
            // Document ouvert : pastille claire en relief.
            .map(|d| if choisi > 0. { d.bg(p.contenu.opacity(choisi)).when(choisi > 0.6, |d| d.shadow_sm()) } else { d.doux(format!("biblio-{i}"), p.survol) })
            .child(icone("i/fichier.svg", p.texte, 18.))
            .child(div().flex_1().min_w_0().truncate().text_color(p.texte)
                .when(actif, |d| d.font_weight(FontWeight::MEDIUM)).child(nom))
            .when(retirable, |d| d.child(
                div()
                    .id(("retirer", i))
                    .invisible()
                    .group_hover("ligne", |s| s.visible())
                    .flex().items_center().justify_center().size(px(20.)).rounded(px(5.)).flex_none()
                    .hover(move |s| s.bg(p.actif))
                    .child(icone("i/croix.svg", p.texte_doux, 14.))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Retirer de la bibliothèque (le fichier reste sur le disque)".into(), p)).into())
                    .on_click(cx.listener(move |this, _, _, cx| {
                        cx.stop_propagation();
                        this.retirer_fichier(&c_retirer, cx)
                    })),
            ))
            .tooltip(move |_, cx| cx.new(|_| Bulle(complet.clone(), p)).into())
            .on_click(cx.listener(move |this, _, window, cx| {
                this.afficher(c_ouvrir.clone(), window, cx);
            }))
    }
    /// Un dossier suivi : son nom en gras et un chevron ; un clic le deplie ou le replie.
    fn ligne_dossier(&self, i: usize, k: usize, t: f32, p: Pal, cx: &mut Context<Self>) -> impl IntoElement {
        let d = &self.biblio.dossiers[k];
        let nom: SharedString = nom_affiche(&d.chemin).into();
        let complet: SharedString = format!("{} · {} document{}", d.chemin.display(), d.fichiers.len(), if d.fichiers.len() > 1 { "s" } else { "" }).into();
        div()
            .id(("biblio", i))
            .group("ligne")
            .flex().items_center().gap(px(4.)).px(px(8.)).h(px(30.)).rounded(px(8.)).flex_none()
            .when(i > 0, |d| d.mt(px(6.)))
            .cursor_pointer()
            .doux(format!("biblio-{i}"), p.survol)
            .child(div().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).text_size(px(12.5)).text_color(p.texte).child(nom))
            .child(icone("i/chevron-d.svg", p.texte_doux, 18.)
                .with_transformation(gpui::Transformation::rotate(gpui::radians(t * std::f32::consts::FRAC_PI_2))))
            .child(div().flex_1())
            .child(
                div()
                    .id(("retirer-dossier", i))
                    .invisible()
                    .group_hover("ligne", |s| s.visible())
                    .flex().items_center().justify_center().size(px(20.)).rounded(px(5.)).flex_none()
                    .hover(move |s| s.bg(p.actif))
                    .child(icone("i/croix.svg", p.texte_doux, 14.))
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
                    .when(!actif, |d| d.doux(format!("rubrique-{i}"), p.survol).hover(move |s| s.text_color(p.texte)))
                    .child(icone(ico, p.texte, 18.))
                    .child(*nom)
                    .when(i == mises_a_jour::RUBRIQUE && self.maj_a_signaler(), |d| d.child(div().flex_1()).child(point()))
                    .on_click(cx.listener(move |this, _, _, cx| { this.rubrique = i; if i == mises_a_jour::RUBRIQUE { this.nouveautes_vues(); } cx.notify(); })),
            );
        }
        div()
            .flex().flex_col().w(px(LATERALE)).h_full().flex_none()
            .child(
                div().h(px(HAUT + self.marge())).flex_none().flex().items_end().px(px(8.)).pb(px(4.)).gap(px(6.))
                    .child(
                        div().id("reglages-retour").flex().items_center().justify_center().size(px(26.)).rounded(px(6.)).flex_none()
                            .cursor_pointer().hover(move |s| s.bg(p.survol))
                            .child(icone("i/retour.svg", p.texte, 18.))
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

/// Reduire, agrandir et fermer, dans le style de Quiet : traits nets, quatre coins pour agrandir.
fn boutons_fenetre(p: Pal, maximisee: bool, plein: bool) -> impl IntoElement {
    let bouton = |id: &'static str, nom: &'static str, zone: Option<WindowControlArea>, fermer: bool| {
        div()
            .id(id)
            .flex().items_center().justify_center().w(px(40.)).h(px(28.)).flex_none().rounded(px(7.))
            .when_some(zone, |d, z| d.window_control_area(z))
            .doux(id, if fermer { h(0xe81123) } else { p.actif })
            .child(icone(nom, if fermer && survol(id) > 0.4 { h(0xffffff) } else { p.texte }, 18.))
    };
    // En plein ecran (F11), le bouton du milieu en fait sortir.
    let milieu = if plein {
        bouton("fen-max", "i/fen-rest.svg", None, false).cursor_pointer().on_click(|_, window, _| window.toggle_fullscreen())
    } else {
        bouton("fen-max", if maximisee { "i/fen-rest.svg" } else { "i/fen-max.svg" }, Some(WindowControlArea::Max), false)
    };
    div().flex().flex_none().items_center().gap(px(2.)).h_full().pr(px(6.))
        .child(separateur(p))
        .child(bouton("fen-min", "i/fen-min.svg", Some(WindowControlArea::Min), false))
        .child(milieu)
        .child(bouton("fen-fermer", "i/fen-fermer.svg", Some(WindowControlArea::Close), true))
}

/// Duree de la fermeture d'un onglet, en secondes.
const DEPART_ONGLET: f32 = 0.18;

/// Onglet en cours de deplacement (sa place dans la barre).
struct OngletGlisse(usize);

impl Lecteur {
    /// En-tete de la carte, comme Quiet : les onglets et les boutons de la fenetre, puis la
    /// barre d'outils du document. `largeur` : place disponible, pour alleger les outils.
    fn barre_haut(&self, p: Pal, maximisee: bool, rayon: f32, largeur: f32, cx: &mut Context<Self>) -> impl IntoElement {
        div().flex().flex_col().flex_none().w_full()
            .child(self.barre_onglets(p, maximisee, rayon, cx))
            .map(|d| {
                let t = self.outils_visibles();
                d.when(t > 0., |d| d.child(div().flex_none().w_full().h(px(HAUT_OUTILS * t)).overflow_hidden().opacity(t).child(self.barre_outils(p, largeur, cx))))
            })
    }

    /// Place de la barre d'outils, de 0 a 1 : elle se replie sans document ou dans les parametres.
    fn outils_visibles(&self) -> f32 {
        anime("outils", oui(!self.panneau_reglages && self.vue.is_some()), 200)
    }

    fn barre_onglets(&self, p: Pal, maximisee: bool, rayon: f32, cx: &mut Context<Self>) -> impl IntoElement {
        // L'onglet actif est une pastille claire, comme dans le panneau de gauche ; les autres restent discrets.
        // `t` : 0 a l'arrivee (ou au depart), 1 en place ; `choisi` : 1 pour l'onglet actif.
        let onglet = |id: gpui::ElementId, groupe: SharedString, ico: &'static str, nom: SharedString, choisi: f32, t: f32| {
            let dessus = survol(&groupe) * (1. - choisi);
            div().id(id).group(groupe.clone()).relative().flex().items_center().gap(px(7.)).pl(px(10.)).pr(px(6.))
                .h(px(HAUT - 10.)).w(px(190. * t)).min_w(px(110. * t)).flex_shrink(1.).cursor_pointer()
                .when(t < 1., |d| d.opacity(t).overflow_hidden())
                .suivre_survol(groupe.to_string())
                .when(dessus > 0., |d| d.child(div().absolute().inset_0().rounded(px(7.)).bg(p.actif.opacity(dessus))))
                .when(choisi > 0., |d| d.child(div().absolute().inset_0().rounded(px(7.)).bg(p.contenu.opacity(choisi)).when(choisi > 0.6, |d| d.shadow_sm())))
                .child(icone(ico, if choisi > 0.5 { p.texte } else { p.texte_doux }, 18.))
                .child(div().flex_1().min_w_0().truncate().text_color(if choisi > 0.5 { p.texte } else { p.texte_doux }).child(nom))
        };
        let depart = |liste: gpui::Stateful<gpui::Div>, place: usize| {
            self.sortants.iter().enumerate().filter(|(_, s)| s.0 == place).fold(liste, |l, (n, (_, titre, t0))| {
                let t = 1. - douceur(t0.elapsed().as_secs_f32() / DEPART_ONGLET);
                l.child(onglet(("onglet-parti", n).into(), format!("parti-{n}").into(), "i/fichier.svg", titre.clone(), 0., t))
            })
        };
        let croix = |id: gpui::ElementId, groupe: SharedString, actif: bool, bulle: &'static str| {
            div().id(id).flex().items_center().justify_center().size(px(20.)).rounded(px(5.)).flex_none()
                .when(!actif, |d| d.invisible().group_hover(groupe, |s| s.visible()))
                .hover(move |s| s.bg(p.actif))
                .child(icone("i/croix.svg", p.texte, 14.))
                .tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into())
        };
        let mut liste = div().id("onglets").flex().items_center().gap(px(3.)).px(px(2.)).h_full().min_w_0().flex_shrink(1.)
            .overflow_x_scroll().track_scroll(&self.defil_onglets);
        for (i, (o, titre)) in self.onglets.liste().iter().zip(self.onglets.titres()).enumerate() {
            let actif = !self.panneau_reglages && self.courant.as_ref() == Some(&o.chemin);
            let titre: SharedString = titre.into();
            let cle = o.chemin.to_string_lossy();
            let groupe: SharedString = format!("onglet-{cle}").into();
            let choisi = anime(&format!("actif-{cle}"), oui(actif), 170);
            let t = apparait(&format!("arrive-{cle}"), 200);
            liste = depart(liste, i);
            let complet: SharedString = o.chemin.to_string_lossy().into_owned().into();
            let (c_ouvrir, c_milieu, c_fermer) = (o.chemin.clone(), o.chemin.clone(), o.chemin.clone());
            let titre_glisse = titre.clone();
            liste = liste.child(
                onglet(("onglet", i).into(), groupe.clone(), "i/fichier.svg", titre, choisi, t)
                    .child(croix(("onglet-fermer", i).into(), groupe, actif, "Fermer l'onglet (Ctrl+W)")
                        .on_click(cx.listener(move |this, _, window, cx| {
                            cx.stop_propagation();
                            this.fermer_onglet(&c_fermer, window, cx);
                        })))
                    .tooltip(move |_, cx| cx.new(|_| Bulle(complet.clone(), p)).into())
                    .on_click(cx.listener(move |this, _, window, cx| this.afficher(c_ouvrir.clone(), window, cx)))
                    .on_mouse_down(gpui::MouseButton::Middle, cx.listener(move |this, _, window, cx| this.fermer_onglet(&c_milieu, window, cx)))
                    .on_drag(OngletGlisse(i), move |_, _, _, cx| cx.new(|_| Bulle(titre_glisse.clone(), p)))
                    .drag_over::<OngletGlisse>(move |s, _, _, _| s.bg(p.actif))
                    .on_drop(cx.listener(move |this, g: &OngletGlisse, _, cx| {
                        this.onglets.deplacer(g.0, i);
                        cx.notify();
                    })),
            );
        }
        liste = depart(liste, self.onglets.liste().len());
        let tr = anime("place-reglages", oui(self.panneau_reglages), 200);
        if tr > 0. {
            liste = liste.child(
                onglet("onglet-reglages".into(), "onglet-reglages".into(), "i/reglages.svg", "Paramètres".into(), 1., tr)
                    .child(croix("reglages-fermer".into(), "onglet-reglages".into(), true, "Fermer les paramètres (Échap)")
                        .on_click(cx.listener(|this, _, window, cx| this.fermer_reglages(window, cx)))),
            );
        }
        div()
            .h(px(HAUT)).flex_none().w_full().flex().items_center().gap(px(4.)).pl(px(8.))
            .bg(p.laterale).rounded_t(px((rayon - 1.).max(0.)))
            // Le bouton de la barre laterale reste toujours au meme endroit, en tete de la carte.
            .child(bouton_icone("bascule", "i/barre.svg", false, if self.barre { "Masquer la barre (Ctrl+B)" } else { "Afficher la barre (Ctrl+B)" }, p)
                .on_click(cx.listener(|this, _, window, cx| {
                    this.barre = !this.barre;
                    this.refocaliser(window, cx);
                    cx.notify();
                })))
            .child(bouton_icone("accueil", "i/accueil.svg", self.maison.ouverte, if self.maison.ouverte { "Revenir à la lecture (Échap)" } else { "Bibliothèque (Alt+Origine)" }, p)
                .on_click(cx.listener(|this, _, window, cx| this.basculer_maison(window, cx))))
            .child(liste)
            .child(bouton_icone("onglet-plus", "i/ajouter.svg", false, "Ouvrir dans un nouvel onglet (Ctrl+O)", p)
                .on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))))
            // Le reste de la barre sert a deplacer la fenetre.
            .child(div().flex_1().min_w(px(24.)).h_full().window_control_area(WindowControlArea::Drag))
            .child(boutons_fenetre(p, maximisee, self.plein_ecran))
    }

    /// Choix segmente : options cote a cote, la choisie en relief.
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
                    .map(|d| {
                        let t = anime(&format!("segment-{id}-{i}"), oui(actif), 170);
                        d.when(t > 0., |d| d.bg(p.contenu.opacity(t))).when(t > 0.6, |d| d.shadow_sm())
                    })
                    .when(!actif, |d| d.hover(move |s| s.text_color(p.texte)))
                    .child(nom)
                    .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(|r| changer(r, i), cx))),
            );
        }
        rangee
    }

    // ---------- Page des parametres ----------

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
            .bg(p.actif)
            .child(div().absolute().inset_0().rounded_full().bg(p.accent.opacity(anime(id, oui(actif), 180))))
            .child(div().absolute().top(px(2.)).left(px(2. + 16. * anime(id, oui(actif), 180))).size(px(16.)).rounded_full().bg(h(0xffffff)).shadow_sm())
            .on_click(cx.listener(move |this, _, _, cx| this.changer_reglage(changer, cx)))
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
                    .when(actif, |d| d.font_weight(FontWeight::MEDIUM).child(icone("i/coche.svg", p.texte, 18.)))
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
                    .child(Self::ligne("Rouvrir le dernier document", "Au lancement, reprendre le dernier document à la page où vous l'aviez laissé", self.interrupteur("reprendre", r.reprendre, |r| r.reprendre = !r.reprendre, p, cx), p));
                let n = self.biblio.nombre_fichiers();
                let nd = self.biblio.dossiers.len();
                let contenu = format!("{} document{}, {} dossier{} suivi{}", n, if n > 1 { "s" } else { "" }, nd, if nd > 1 { "s" } else { "" }, if nd > 1 { "s" } else { "" });
                let biblio = Self::carte(p)
                    .child(Self::ligne("Ajouter les documents ouverts", "Un document ouvert depuis l'Explorateur ou glissé dans la fenêtre rejoint la bibliothèque", self.interrupteur("ajout-auto", r.ajout_auto, |r| r.ajout_auto = !r.ajout_auto, p, cx), p))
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
                    .child(Self::titre_section("Marge autour du document", p)).child(marges)
                    .child(Self::titre_section("Mouvement", p))
                    .child(Self::carte(p).child(Self::ligne("Animations", "Transitions douces des panneaux, des onglets, du zoom et des survols", self.interrupteur("animations", r.animations, |r| r.animations = !r.animations, p, cx), p)));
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
                    .child(Self::ligne("Quantité", "Texture sur le cadre", rangee().child(self.curseur(Curseur::Grain, false, p, cx)).child(valeur(if r.grain < 0.01 { "Aucun".into() } else { pct(r.grain) })), p))
                    .child(Self::ligne("Motif", "", self.segments("motif", TYPES_GRAIN.to_vec(), r.type_grain, |r, i| r.type_grain = i, p, cx), p));
                corps = corps
                    .child(Self::titre_section("Aperçu", p)).child(apercu)
                    .child(Self::titre_section("Couleur", p)).child(couleur)
                    .child(Self::titre_section("Grain", p)).child(grain);
            }            3 => {
                let ouverture = Self::carte(p)
                    .child(Self::ligne("Zoom à l'ouverture", "Taille d'affichage d'un document qu'on ouvre pour la première fois", self.segments("zoom", ZOOMS_OUVERTURE.to_vec(), r.zoom_ouverture, |r, i| r.zoom_ouverture = i, p, cx), p))
                    .child(Self::ligne("Mise en page", "Pour les documents que vous n'avez pas réglés avec le bouton Affichage", self.segments("mise-en-page", vec!["Une page", "Deux pages", "Livre"], r.mise_en_page / 2, |r, i| r.mise_en_page = i * 2 + r.mise_en_page % 2, p, cx), p))
                    .child(Self::ligne("Défilement continu", "Sinon, une page (ou deux) à la fois", self.interrupteur("continu", r.mise_en_page.is_multiple_of(2), |r| r.mise_en_page ^= 1, p, cx), p));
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
            mises_a_jour::RUBRIQUE => corps = corps.child(self.page_maj(p, cx)),
            _ => {
                let version = env!("CARGO_PKG_VERSION");
                let entete = div().flex().items_center().gap(px(16.)).pt(px(16.))
                    .child(img("logo.png").size(px(72.)).flex_none())
                    .child(div().flex().flex_col().gap(px(3.))
                        .child(div().text_size(px(20.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child("Yorg"))
                        .child(div().text_color(p.texte_doux).child("Un lecteur léger de PDF, EPUB et CBZ pour Windows"))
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
    ("Mises à jour", "i/maj.svg"),
    ("À propos", "i/info.svg"),
];

/// Petit point : il y a quelque chose a voir la.
fn point() -> gpui::Div { div().flex_none().size(px(7.)).rounded_full().bg(h(0xd9622b)) }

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
fn panneau_aide(t: f32, p: Pal, cx: &mut Context<Lecteur>) -> impl IntoElement {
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
        .absolute().inset_0().occlude()
        .flex().items_center().justify_center()
        .bg(ha(0x00000026)).opacity(t).pt(px((1. - t) * 24.))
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
        if self.fiche.is_none() {
            self.fiche = fs::read_to_string(chemin_fiche(&dossier_donnees(), &c)).ok().map(|t| Fiche::decoder(&t));
        }
        let fiche = self.fiche.clone().unwrap_or_default();
        let (page, total) = {
            let vr = v.read(cx);
            (vr.current_page_number(), vr.page_count())
        };
        let pct = (page * 100).checked_div(total).unwrap_or(0);
        let taille = fs::metadata(&c).map(|m| m.len()).unwrap_or(0);
        let titre: SharedString = fiche.get("Titre").map(str::to_string).unwrap_or_else(|| yorg_commun::fiches::nom_lisible(&c)).into();
        let sous_titre: SharedString = [fiche.get("Auteur").map(str::to_string), Some(format!("{} pages", inf.pages)), Some(taille_lisible(taille))]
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
        let mut lignes: Vec<(SharedString, Option<String>)> = fiche.0.iter().filter(|(n, _)| n != "Pages").map(|(n, v)| (n.clone().into(), Some(v.clone()))).collect();
        lignes.extend([
            ("Taille".into(), Some(taille_lisible(taille))), ("Ouvert".into(), ouvert),
            ("Fichier".into(), Some(nom_court(&c).to_string())), ("Dossier".into(), c.parent().map(|d| d.display().to_string())),
        ]);
        for (nom, val) in lignes {
            if let Some(val) = val {
                details = details.child(div().flex().gap(px(10.)).px(px(12.)).py(px(7.)).border_b_1().border_color(p.bordure)
                    .child(div().w(px(84.)).flex_none().text_size(px(12.)).text_color(p.texte_doux).child(nom))
                    .child(div().flex_1().min_w_0().text_size(px(12.)).text_color(p.texte).child(val)));
            }
        }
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
                        .child(stat("Rubans", self.signets.len().to_string())))
                    .child(div().flex().gap(px(6.))
                        .child(bouton_texte("infos-explorer", "Afficher dans l'Explorateur", p)
                            .on_click(move |_, _, _| montrer_dans_explorateur(&c_explorer))))
                    .child(section("Détails"))
                    .child(details),
            )
            .into_any_element()
    }

}

/// Duree du fondu entre deux documents, en secondes.
const FONDU_DOCUMENT: f32 = 0.16;

impl Render for Lecteur {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.planifier_liberation(cx);
        // Retour apres reduction : les pages se redessinent tout de suite.
        if let Some(v) = self.vue.clone() {
            if v.read(cx).est_suspendu() && unsafe { IsIconic(hwnd_de(window)) } == 0 {
                v.update(cx, |v, cx| v.reprendre(cx));
            }
        }
        // Les parties gardees ne redemandent pas leurs valeurs animees ni leurs miniatures : on
        // n'oublie celles qui ne servent plus que lorsque tout est recalcule.
        if std::mem::take(&mut self.change) {
            nouvelle_trame(cx.entity_id());
            self.trame_miniatures(window, cx);
        }
        self.sortants.retain(|s| s.2.elapsed().as_secs_f32() < DEPART_ONGLET);
        let p = palette(self.sombre.get());
        let maximisee = window.is_maximized();
        self.plein_ecran = window.is_fullscreen();
        let grain = self.couche_grain(window, cx);
        let t_reglages = anime("reglages", oui(self.panneau_reglages), 200);
        let page = if t_reglages > 0. { Some(self.page_reglages(p, window, cx)) } else { None };
        let t_infos = anime("infos", oui(self.infos && self.vue.is_some() && !self.panneau_reglages), 240);
        let infos = (t_infos > 0. && self.vue.is_some()).then(|| self.panneau_infos(p, cx));
        // Zoom choisi dans les reglages, applique une fois le document charge.
        // Reprise de la lecture : zoom et page du dernier passage, une fois le document charge.
        if let (Some((page, zoom)), Some(v)) = (self.reprise.clone(), self.vue.clone()) {
            if v.read(cx).is_loaded() {
                self.reprise = None;
                // En « une page » ou « deux pages », le zoom suit la mise en page (pages entieres).
                let zoom = if self.vs.mise != 0 { String::new() } else { zoom };
                let tours = std::mem::take(&mut self.rotation);
                v.update(cx, |v, cx| {
                    for _ in 0..tours { v.tourner(cx); }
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
            if self.fondu.is_none() && (v.read(cx).pret_a_afficher() || delai) {
                self.fondu = Some(std::time::Instant::now());
                self.dernier_etat = self.etat(cx);
            }
            let fini = self.fondu.is_some_and(|t| t.elapsed().as_secs_f32() >= FONDU_DOCUMENT);
            if fini || (self.fondu.is_some() && !self.reglages.animations) {
                self.fondu = None;
                self.precedente = None;
                self.garer(vieille, window, cx);
                self.bascule_t = None;
                self.dernier_etat = self.etat(cx);
            }
        }
        // Largeur de la carte du document, pour decider ce qui a la place de s'afficher.
        let l_carte = f32::from(window.viewport_size().width) - if (self.barre || self.panneau_reglages) && !self.zen { LATERALE } else { 0. } - if self.infos { vues::L_INFOS } else { 0. };
        let l_volet = l_carte * self.ouverture_volet();
        let l_carte = l_carte - l_volet;
        let volet_droit = (l_volet > 0.).then(|| self.volet_comparer(l_volet, p, cx)).flatten();
        // Hauteur sous les onglets.
        let h_carte = f32::from(window.viewport_size().height) - 2. * if self.zen { 0. } else { self.marge() } - if self.zen { 0. } else { HAUT };
        let t_maison = anime("maison", oui(self.maison.ouverte && self.vue.is_some()), 240);
        let cachee = VEILLE_PID.load(Ordering::Relaxed) != 0 && !PRINCIPALE_VISIBLE.load(Ordering::Relaxed);
        if t_maison == 0. && !self.maison.ouverte && (self.vue.is_some() || cachee) { self.oublier_maison(window, cx); }
        let t_ranger = anime("rangement", oui(self.rangement.ouvert && self.vue.is_some()), 220);
        if t_ranger == 0. && !self.rangement.ouvert { self.oublier_rangement(window, cx); }
        let t_marge = self.marge_visible(l_carte);
        // La page s'ajuste des le depart, sans attendre la fin de l'animation.
        self.faire_place(self.marge_voulue(l_carte), l_carte, cx);
        let notes = self.marge_notes(t_marge, p, window, cx);
        let tranche = self.vue.is_some().then(|| Section::poser(&self.bord, vues::L_TRANCHE));
        let t_ensemble = anime("ensemble", oui(self.vs.ensemble && self.vue.is_some()), 220);
        let ensemble = (t_ensemble > 0. && self.vue.is_some()).then(|| self.vue_ensemble(t_ensemble, f32::from(window.viewport_size().width), p, cx));
        let contenu: gpui::AnyElement = match (&self.vue, &self.precedente) {
            (Some(v), Some((vieille, _))) => div().relative().size_full()
                .child(v.clone())
                .child(div().absolute().inset_0().bg(p.fond_pages).child(vieille.clone())
                    .opacity(self.fondu.map(|t| 1. - douceur(t.elapsed().as_secs_f32() / FONDU_DOCUMENT)).unwrap_or(1.)))
                .into_any_element(),
            (Some(v), None) if v.read(cx).is_locked() => self.panneau_mdp(p, window, cx),
            (Some(v), None) => v.clone().into_any_element(),
            (None, _) => self.page_maison(l_carte - self.marge(), h_carte - HAUT_OUTILS * self.outils_visibles(), p, window, cx),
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
            .on_action(cx.listener(|this, _: &Fermer, window, cx| {
                match this.courant.clone() {
                    _ if this.panneau_reglages => this.fermer_reglages(window, cx),
                    Some(c) => this.fermer_onglet(&c, window, cx),
                    None => this.fermer(window, cx),
                }
            }))
            .on_action(cx.listener(|this, _: &OngletSuivant, window, cx| this.changer_onglet(1, window, cx)))
            .on_action(cx.listener(|this, _: &OngletPrecedent, window, cx| this.changer_onglet(-1, window, cx)))
            .on_action(cx.listener(|this, _: &Quitter, _, cx| if !this.rangement_retient(cx) { cx.quit() }))
            .on_action(|_: &PleinEcran, window, _| window.toggle_fullscreen())
            .on_action(cx.listener(|this, _: &Aide, window, cx| {
                this.aide = !this.aide;
                if !this.aide {
                    this.refocaliser(window, cx);
                }
                cx.notify();
            }))
            .on_action(cx.listener(|this, _: &BasculerSignet, _, cx| this.basculer_signet(cx)))
            .on_action(cx.listener(|this, _: &Imprimer, window, cx| this.imprimer(window, cx)))
            .on_action(cx.listener(|this, _: &Accueil, window, cx| this.basculer_maison(window, cx)))
            .on_action(cx.listener(|this, _: &BasculerNotes, _, cx| this.basculer_notes(cx)))
            .on_action(cx.listener(|this, _: &CopieAnnotee, window, cx| {
                if this.rangement.ouvert { this.sauver_pages(false, window, cx) } else { this.enregistrer_copie(window, cx) }
            }))
            .on_action(cx.listener(|this, _: &Dessiner, window, cx| if !this.rangement.ouvert && !this.maison.ouverte { this.basculer_dessin(window, cx) }))
            .on_action(cx.listener(|this, _: &Comparer, window, cx| this.basculer_comparer(window, cx)))
            .on_action(cx.listener(|this, _: &RangerPages, window, cx| this.ouvrir_rangement(window, cx)))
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
                else if y > HAUT + HAUT_OUTILS + 40. && this.barre_zen && !this.menu { this.barre_zen = false; cx.notify(); }
            }))
            .on_action(cx.listener(|this, _: &OuvrirReglages, window, cx| {
                if this.panneau_reglages { this.fermer_reglages(window, cx) } else { this.ouvrir_reglages(window, cx) }
            }))
            .on_key_down(cx.listener(|this, e: &gpui::KeyDownEvent, window, cx| {
                if this.touche_impression(&e.keystroke.key, window, cx) { cx.stop_propagation(); return; }
                if e.keystroke.key == "escape" && this.comparer.choix { this.comparer.choix = false; cx.notify(); return; }
                if this.touche_dessin(e, window, cx) || this.touche_rangement(e, window, cx) { cx.stop_propagation(); return; }
                if this.reponses.edite.is_some() && matches!(e.keystroke.key.as_str(), "escape" | "tab") {
                    if e.keystroke.key == "tab" { this.champ_suivant(e.keystroke.modifiers.shift, window, cx) } else { this.fermer_saisie(true, window, cx) }
                    return;
                }
                if e.keystroke.key == "escape" && this.maison.ouverte && !this.aide {
                    this.fermer_maison(window, cx);
                    return;
                }
                if e.keystroke.key == "escape" && (this.menu || this.vs.volet || this.vs.ensemble || this.vs.pose) {
                    this.menu = false;
                    this.vs.volet = false;
                    this.vs.ensemble = false;
                    if this.vs.pose { this.armer_pose(false, cx); }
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
            .on_mouse_move(cx.listener(|this, e: &gpui::MouseMoveEvent, window, cx| {
                if this.glisse.is_some() && e.pressed_button == Some(gpui::MouseButton::Left) { this.glisser_vers(e.position, cx); }
                if this.comparer.glisse {
                    if e.pressed_button != Some(gpui::MouseButton::Left) { this.comparer.glisse = false; return; }
                    let (l, m) = (f32::from(window.viewport_size().width), if this.zen { 0. } else { this.marge() });
                    let infos = if this.infos { vues::L_INFOS } else { 0. };
                    this.glisser_volet(f32::from(e.position.x), l - m - infos, l - infos - if this.barre && !this.zen { LATERALE } else { 0. }, cx);
                }
            }))
            .on_mouse_up(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| {
                if this.glisse.take().is_some() { ecrire_reglages(&this.reglages); Self::diffuser_reglages(cx); }
            }))
            .on_drop(cx.listener(|this, chemins: &ExternalPaths, window, cx| {
                // Pendant le rangement, un PDF depose rejoint les pages.
                if this.rangement.ouvert { return this.ajouter_fichiers(chemins.paths().to_vec(), window, cx); }
                this.recevoir_chemins(chemins.paths().to_vec(), true, window, cx);
            }))
            .size_full().flex().flex_row().relative()
            // Fond teinte de la fenetre ; le document flotte dessus dans une carte arrondie.
            .bg(fond_cadre(&self.reglages, self.sombre.get())).font_family(POLICE).text_size(px(13.)).text_color(p.texte)
            .children(grain)
            .map(|d| {
                let t = anime("laterale", oui((self.barre || self.panneau_reglages) && !self.zen), 240);
                // Bibliotheque ou sommaire des parametres : l'un apparait a la place de l'autre.
                let arrivee = apparait(if self.panneau_reglages { "cote-reglages" } else { "cote-biblio" }, 200);
                d.when(t > 0., |d| d.child(
                    div().flex_none().h_full().w(px(LATERALE * t)).overflow_hidden().opacity(t * arrivee)
                        .child(div().w(px(LATERALE)).h_full().ml(px((t - 1.) * LATERALE * 0.5)).child(Section::poser(&self.cote, LATERALE)))))
            })
            .child({
                let zen = self.zen;
                // Mode lecture : marges, bordure et barre du haut se replient ensemble.
                let tz = anime("zen", oui(zen), 260);
                let tl = anime("laterale", oui((self.barre || self.panneau_reglages) && !zen), 240);
                let m = self.marge() * (1. - tz);
                let r = if self.marge() == 0. { 0. } else { RAYON * (1. - tz) };
                let largeur = f32::from(window.viewport_size().width) - LATERALE * tl - m * (2. - tl);
                let hauteur = HAUT + HAUT_OUTILS * self.outils_visibles();
                let t_barre = anime("barre-zen", oui(zen && self.barre_zen), 180);
                let voile = (t_maison > 0. && self.vue.is_some()).then(|| self.voile_maison(t_maison, largeur, h_carte, p, window, cx));
                let ranger = (t_ranger > 0. && self.vue.is_some()).then(|| self.vue_rangement(t_ranger, largeur, p, window, cx));
                let barre_haut = (tz < 1.).then(|| self.barre_haut(p, maximisee, r, largeur, cx).into_any_element());
                div()
                    .relative().flex_1().min_w_0().h_full().flex().flex_col()
                    .pt(px(m)).pr(px(m)).pb(px(m)).pl(px(m * (1. - tl)))
                    // La marge du haut sert aussi a deplacer la fenetre.
                    .child(div().absolute().top_0().left_0().right_0().h(px(m)).window_control_area(WindowControlArea::Drag))
                    .child(
                        div()
                            .relative().flex_1().min_h_0().min_w_0().flex().flex_col()
                            .bg(p.contenu).rounded(px(r)).when(tz < 1., |d| d.border_1().border_color(p.bordure))
                            .when(m > 0.5, |d| d.shadow_sm())
                            .children(barre_haut.map(|b| div().flex_none().w_full()
                                .when(tz > 0., |d| d.h(px(hauteur * (1. - tz))).overflow_hidden().opacity(1. - tz))
                                .child(b)))
                            .child(
                                div().flex_1().min_h_0().min_w_0().w_full().overflow_hidden()
                                    .when(tz < 1. && !self.panneau_reglages, |d| d.border_t_1().border_color(p.bordure))
                                    .bg(p.contenu).rounded_b(px(r))
                                    // Les parametres se posent par-dessus le document, qui reste dessine
                                    // dessous : en les fermant, il est la tout de suite (pas d'eclair).
                                    .child(div().size_full().flex().flex_row()
                                        .child(div().relative().flex_1().min_w_0().h_full().overflow_hidden()
                                            .child(div().size_full().relative().flex().when(self.vue.is_some(), |d| d.bg(p.fond_pages))
                                                .child(div().flex_1().min_w_0().h_full().child(contenu))
                                                .children(notes).children(tranche))
                                            .children(ensemble)
                                            .children(self.bandeau_formulaire(p, cx))
                                            .children(self.barre_dessin(p, cx))
                                            // Ils retiennent la souris : sans cela, un clic ouvrait aussi le livre cache dessous.
                                            .children(page.map(|pg| div().absolute().inset_0().when(self.panneau_reglages, |d| d.occlude()).bg(p.contenu).opacity(t_reglages)
                                                .child(div().size_full().pt(px((1. - t_reglages) * 10.)).opacity(apparait(&format!("rubrique-page-{}", self.rubrique), 180)).child(pg)))))
                                        .children(volet_droit)
                                        .children(infos.map(|i| div().flex_none().h_full().w(px(vues::L_INFOS * t_infos)).overflow_hidden().opacity(t_infos).flex().child(i)))),
                            )
                            // Mode lecture : la barre du haut redescend par-dessus quand la souris
                            // touche le haut de la fenetre.
                            .when(zen && t_barre > 0., |d| d.child(
                                div().absolute().occlude().top(px((t_barre - 1.) * (HAUT + HAUT_OUTILS))).left_0().right_0().bg(p.laterale)
                                    .border_b_1().border_color(p.bordure).shadow_md()
                                    .child(self.barre_haut(p, maximisee, 0., largeur, cx)),
                            ))
                            // La bibliotheque couvre le document, jamais les onglets.
                            .children(ranger.map(|v| div().absolute().top(px(HAUT * (1. - tz))).left_0().right_0().bottom_0()
                                .rounded_b(px(r)).overflow_hidden().child(v)))
                            .children(voile.map(|v| div().absolute().top(px(HAUT * (1. - tz))).left_0().right_0().bottom_0()
                                .rounded_b(px(r)).overflow_hidden().child(v))),
                    )
            })
            .map(|d| {
                let t = anime("cote-zen", oui(self.zen && self.gauche_zen), 200);
                d.when(t > 0. && self.zen, |d| d.child(
                    div().absolute().occlude().top_0().left(px((t - 1.) * LATERALE)).bottom_0().bg(fond_cadre(&self.reglages, self.sombre.get()))
                        .border_r_1().border_color(p.bordure).shadow_lg()
                        .child(self.barre_laterale(p, cx)),
                ))
            })
            .map(|d| {
                let t = anime("volet", oui(self.vs.volet && self.vue.is_some() && !self.panneau_reglages), 150);
                let m = if self.zen { 0. } else { self.marge() };
                d.when(t > 0., |d| d.child(self.volet_affichage(t, m + HAUT + HAUT_OUTILS + 2., m + 8., p, cx)))
            })
            .map(|d| {
                let t = anime("menu", oui(self.menu && self.vue.is_some() && !self.panneau_reglages), 150);
                let m = if self.zen { 0. } else { self.marge() };
                let haut = m + HAUT + HAUT_OUTILS + 2.;
                let place = f32::from(window.viewport_size().height) - haut - 12.;
                d.when(t > 0., |d| d.child(self.menu_outils(t, haut, m + 8., place, p, cx)))
            })
            .map(|d| {
                let t = anime("aide", oui(self.aide), 180);
                d.when(t > 0., |d| d.child(panneau_aide(t, p, cx)))
            })
            .children(self.panneau_signature(p, cx))
            .children(self.choix_comparer(p, cx))
            .children(self.vue_impression(p, window, cx))
            .children(self.bandeau_avis(p, cx))
            .map(|d| {
                // Tant qu'une valeur bouge, l'image suivante est demandee.
                let bouge = ANIMATIONS.with_borrow(|a| a.en_cours(std::time::Instant::now()));
                if bouge || !self.sortants.is_empty() || self.fondu.is_some() { window.request_animation_frame(); }
                d
            })

    }
}

fn main() {
    // Un PDF passe en argument ("Ouvrir avec") est ouvert directement.
    let args = lire_args();
    plafonner_memoire();
    let _ = gpui_pdf::LECTURE.set(documents::lire);
    if let Some(pid) = args.attente { VEILLE_PID.store(pid, Ordering::Relaxed); }

    gpui_platform::application().with_assets(Icones).run(move |cx: &mut App| {
        let args = &args;
        cx.bind_keys([
            KeyBinding::new("ctrl-o", Ouvrir, None),
            KeyBinding::new("ctrl-b", BasculerBarre, None),
            KeyBinding::new("ctrl-w", Fermer, None),
            KeyBinding::new("ctrl-tab", OngletSuivant, None),
            KeyBinding::new("ctrl-shift-tab", OngletPrecedent, None),
            KeyBinding::new("ctrl-q", Quitter, None),
            KeyBinding::new("f11", PleinEcran, None),
            KeyBinding::new("f1", Aide, None),
            KeyBinding::new("ctrl-,", OuvrirReglages, None),
            KeyBinding::new("ctrl-d", BasculerSignet, None),
            KeyBinding::new("ctrl-shift-o", AjouterDossier, None),
            KeyBinding::new("ctrl-i", BasculerInfos, None),
            KeyBinding::new("ctrl-shift-s", CopieAnnotee, None),
            KeyBinding::new("ctrl-shift-m", BasculerNotes, None),
            KeyBinding::new("alt-home", Accueil, None),
            KeyBinding::new("ctrl-p", Imprimer, None),
            KeyBinding::new("ctrl-shift-p", RangerPages, None),
            KeyBinding::new("ctrl-shift-d", Dessiner, None),
            KeyBinding::new("ctrl-shift-k", Comparer, None),
            KeyBinding::new("ctrl-s", CopieAnnotee, None),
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
                // Lire a cote d'un autre programme : le defilement garde sa cadence sans le premier plan.
                inactive_frame_interval: None,
                ..Default::default()
            },
            move |window, cx| cx.new(|cx| Lecteur::new(initial.clone(), coquille.is_some() || attente.is_some(), barre, reglages_ouverts, window, cx)),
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

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn un_commentaire_revient_identique() {
        let s = Surlignage { id: 0, page: 3, occurrence: 1, couleur: "vert".into(), citation: "n° 12 : « œuvre » à 10 €".into(),
            note: "Première ligne\nà vérifier, C:\\été\\nouveau".into(), x: 0.25, y: 0.5 };
        let r = decoder_surlignages(&coder_surlignages(std::slice::from_ref(&s)));
        assert_eq!((r[0].page, r[0].occurrence, r[0].couleur.as_str()), (3, 1, "vert"));
        assert_eq!((r[0].citation.as_str(), r[0].note.as_str()), (s.citation.as_str(), s.note.as_str()));
        assert_eq!((r[0].x, r[0].y), (0.25, 0.5));
    }

    /// Sur de vrais PDF : YORG_LIVRES=<dossier> cargo test --release livres -- --ignored --nocapture
    #[test]
    #[ignore = "demande un dossier de PDF dans YORG_LIVRES"]
    fn livres() {
        let dossier = std::env::var("YORG_LIVRES").expect("YORG_LIVRES");
        for f in fs::read_dir(dossier).unwrap().flatten().map(|f| f.path()).filter(|f| est_pdf(f)) {
            use std::os::windows::fs::MetadataExt;
            // Fichier resté dans le nuage : le lire le téléchargerait.
            if fs::metadata(&f).is_ok_and(|m| m.file_attributes() & 0x40_1000 != 0) { continue; }
            let t = std::time::Instant::now();
            let Ok(doc) = gpui_pdf::parse(std::sync::Arc::new(fs::read(&f).unwrap())) else {
                println!("ILLISIBLE {}", f.display());
                continue;
            };
            let lecture = t.elapsed();
            let plan = gpui_pdf::outline(&doc);
            println!("{}", faire_fiche(&doc, &f).coder().lines().map(|l| format!("    {}\n", l.chars().take(150).collect::<String>())).collect::<String>());
            let liens: Vec<_> = gpui_pdf::page_links(&doc).into_iter().flatten().collect();
            println!("{} : {} pages, lecture {} ms, plan {} dont {} actifs, liens {} dont {} internes, total {} ms",
                nom_court(&f), doc.pages().len(), lecture.as_millis(), plan.len(), plan.iter().filter(|o| o.page.is_some()).count(), liens.len(),
                liens.iter().filter(|l| matches!(l.target, gpui_pdf::LinkTarget::Page(_))).count(), t.elapsed().as_millis());
        }
    }

    #[test]
    fn les_anciens_surlignages_se_lisent_encore() {
        let r = decoder_surlignages("4\t0\tjaune\tUn passage déjà surligné");
        assert_eq!((r.len(), r[0].page, r[0].note.as_str()), (1, 4, ""));
        assert!(r[0].y < 0.);
    }
}
