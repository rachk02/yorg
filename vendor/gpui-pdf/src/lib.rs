//! **PDF viewing for [GPUI](https://www.gpui.rs/)** — a page-virtualized viewer
//! built on the pure-Rust [`hayro`](https://crates.io/crates/hayro) rasterizer (no
//! native libraries, no system-font dependency).
//!
//! Two layers, use whichever fits:
//!
//! - **Low-level primitives** (host-agnostic, pure): [`parse`] a PDF once, read page
//!   sizes with [`page_dims`], rasterize a page to a [`gpui::RenderImage`] with
//!   [`render_page`], and compute the on-screen page range with [`keep_window`].
//!   Build your own viewer on these.
//! - **A ready component**: [`PdfView`] — a self-contained gpui entity that owns its
//!   document, scroll position, off-thread rendering, and viewport eviction, so an
//!   800-page file stays as light as a one-pager. It also has built-in **zoom**,
//!   **page navigation** (including a jump-to-page input), and **DPI-aware**
//!   rendering with a host-settable **quality** multiplier. Construct it inside
//!   `cx.new` and render the `Entity<PdfView>` like any child view.
//!
//! ```no_run
//! # use std::rc::Rc;
//! # use std::path::PathBuf;
//! # use gpui::AppContext;
//! # use gpui_pdf::{PdfView, PdfStyle};
//! # fn demo(cx: &mut gpui::App, path: PathBuf) {
//! let view = cx.new(|cx| {
//!     PdfView::new(path, Rc::new(PdfStyle::default), Rc::new(|| 1.0), cx)
//! });
//! // then `view.clone()` into your element tree; call `view.update(cx, |v, cx|
//! // v.release(window, cx))` before dropping it (e.g. when its tab closes).
//! # let _ = view;
//! # }
//! ```

use std::path::PathBuf;
use std::rc::Rc;
use std::sync::Arc;

use gpui::prelude::FluentBuilder as _;
use gpui::{
    AnyView, App, AppContext, Context, EventEmitter, FocusHandle, Hsla, InteractiveElement,
    IntoElement, KeyDownEvent, MouseButton, MouseDownEvent, ParentElement, Render, RenderImage,
    ScrollHandle, SharedString, StatefulInteractiveElement, Styled, Window, div, hsla, img, point,
    px,
};
// Only the forms layer maps field rects to window space.
#[cfg(feature = "forms")]
use gpui::{Bounds, Pixels};
use hayro::hayro_interpret::InterpreterSettings;
use hayro::hayro_syntax::{DecryptionError, LoadPdfError, Pdf};
use image::{Frame, RgbaImage};

#[cfg(feature = "markup")]
use gpui::{MouseMoveEvent, deferred};

#[cfg(feature = "markup")]
mod text;
#[cfg(feature = "markup")]
pub use text::{NormPoint, NormRect, PageText, Selection, extract_page_text};

/// PDF outline / table-of-contents + link extraction (always available — no deps).
mod outline;
pub use outline::{LinkTarget, OutlineItem, PdfLink, outline, page_links};

#[cfg(feature = "forms")]
mod forms;
#[cfg(feature = "forms")]
pub use forms::{FieldKind, FormField, form_fields, normalize_form_appearances, set_form_value};

// ─────────────────────────────── Low-level primitives ───────────────────────────────

/// A parsed PDF. Parse once (not per page) — re-parsing a large file for every page
/// is slow and churns the allocator. [`hayro`]'s `Pdf` is `Send + Sync` (std
/// feature) and caches pages internally, so it's shared via `Arc` across the
/// background render tasks.
pub type Document = Pdf;

/// Why loading a PDF failed.
#[derive(Debug)]
pub enum LoadError {
    /// The PDF is encrypted and the supplied password was missing or wrong — the
    /// caller can prompt for a password and retry via [`parse_with_password`].
    Locked,
    /// Any other failure (malformed file, unsupported encryption, …).
    Other(String),
}

/// Parse a PDF's bytes into a reusable [`Document`]. The `Document` owns the bytes,
/// so the caller can drop its own copy. Returns [`LoadError::Locked`] for a
/// password-protected file (retry with [`parse_with_password`]).
pub fn parse(bytes: Arc<Vec<u8>>) -> Result<Arc<Document>, LoadError> {
    parse_with_password(bytes, "")
}

/// Like [`parse`], but supplies a decryption `password` for an encrypted PDF.
/// Returns [`LoadError::Locked`] if the file is password-protected and `password`
/// is missing or incorrect.
pub fn parse_with_password(
    bytes: Arc<Vec<u8>>,
    password: &str,
) -> Result<Arc<Document>, LoadError> {
    // Form display correctness: give every form widget a directly-renderable
    // appearance stream before hayro sees the bytes (see `forms`). A no-op
    // (or an encrypted/unparseable file) keeps the original bytes.
    #[cfg(feature = "forms")]
    let bytes = normalize_form_appearances(&bytes)
        .map(Arc::new)
        .unwrap_or(bytes);
    match Pdf::new_with_password(bytes, password) {
        Ok(pdf) => Ok(Arc::new(pdf)),
        Err(LoadPdfError::Decryption(DecryptionError::PasswordProtected)) => Err(LoadError::Locked),
        Err(e) => Err(LoadError::Other(format!("parse PDF: {e:?}"))),
    }
}

/// Everything [`PdfView`] needs to display a document: the parsed doc, per-page
/// sizes, the outline, per-page links — and, under `forms`, the form fields.
struct Prepared {
    doc: Arc<Document>,
    dims: Vec<(f32, f32)>,
    toc: Vec<OutlineItem>,
    links: Vec<Vec<PdfLink>>,
    /// Enumerated from the ORIGINAL bytes (not the display-normalized ones), so
    /// values/rects match what [`set_form_value`] will rewrite on disk.
    #[cfg(feature = "forms")]
    fields: Vec<FormField>,
}

/// Parse `bytes` with `password` and measure it — the off-thread half of a load,
/// shared by the initial open, a password [`PdfView::unlock`], and
/// [`PdfView::replace_bytes`].
fn prepare(bytes: Arc<Vec<u8>>, password: &str) -> Result<Prepared, LoadError> {
    #[cfg(feature = "forms")]
    let fields = form_fields(&bytes);
    let doc = parse_with_password(bytes, password)?;
    let dims = page_dims(&doc);
    let toc = crate::outline::outline(&doc);
    let links = crate::outline::page_links(&doc);
    Ok(Prepared {
        doc,
        dims,
        toc,
        links,
        #[cfg(feature = "forms")]
        fields,
    })
}

/// Each page's `(width, height)` in points — cheap to read (no rasterization), so a
/// viewer can lay out correctly-sized page slots before any page renders.
pub fn page_dims(doc: &Document) -> Vec<(f32, f32)> {
    doc.pages().iter().map(|p| p.render_dimensions()).collect()
}

/// Rasterize a single page (0-based) of an already-parsed [`Document`] at `scale`
/// (PDF point-size × this) to a BGRA `RenderImage` composited onto white. Higher
/// scale = sharper but more memory; [`PdfView`] picks `scale` from the display's
/// pixel ratio, zoom, and quality so pages are crisp without wasting memory.
pub fn render_page(doc: &Document, idx: usize, scale: f32) -> Result<Arc<RenderImage>, String> {
    render_page_region(doc, idx, scale, None, 0.0, [255, 255, 255], 0, 0)
}

/// Ajout lecteur-pdf : rend la page `idx` a l'echelle `scale`, en entier ou seulement
/// la zone `region` (fractions de la page [x, y, largeur, hauteur]). Les pixels sont
/// convertis sur place (pas de seconde copie de l'image en memoire).
pub fn render_page_region(
    doc: &Document,
    idx: usize,
    scale: f32,
    region: Option<[f32; 4]>,
    rayon: f32,
    coin: [u8; 3],
    rotation: u8,
    filtre: u8,
) -> Result<Arc<RenderImage>, String> {
    use hayro::hayro_interpret::util::TransformExt as _;
    use hayro::kurbo::Affine;
    use hayro::vello_cpu;
    let pages = doc.pages();
    let page = pages.get(idx).ok_or_else(|| format!("no page {idx}"))?;
    let (pw, ph) = page.render_dimensions();
    // Ajout lecteur-pdf : page tournee d'un quart de tour : largeur et hauteur echangees.
    let (lw0, lh0) = ((pw * scale).max(1.0), (ph * scale).max(1.0));
    let (fw, fh) = if rotation % 2 == 1 { (lh0, lw0) } else { (lw0, lh0) };
    let [rx, ry, rw, rh] = region.unwrap_or([0.0, 0.0, 1.0, 1.0]);
    let x0 = (rx * fw).floor();
    let y0 = (ry * fh).floor();
    let w = ((rw * fw).ceil()).clamp(1.0, 16_000.0) as u16;
    let h = ((rh * fh).ceil()).clamp(1.0, 16_000.0) as u16;
    let cache = hayro::RenderCache::new();
    let mut ctx = vello_cpu::RenderContext::new(w, h);
    let (gw, gh) = (lw0 as f64, lh0 as f64);
    let tour = match rotation % 4 {
        1 => Affine::new([0.0, 1.0, -1.0, 0.0, gh, 0.0]),
        2 => Affine::new([-1.0, 0.0, 0.0, -1.0, gw, gh]),
        3 => Affine::new([0.0, -1.0, 1.0, 0.0, 0.0, gw]),
        _ => Affine::IDENTITY,
    };
    let transform = Affine::translate((-(x0 as f64), -(y0 as f64)))
        * tour
        * Affine::scale(scale as f64)
        * page.initial_transform(true).to_kurbo();
    hayro::render_into(
        page,
        &cache,
        &InterpreterSettings::default(),
        &hayro::RenderSettings::default(),
        &mut ctx,
        transform,
    );
    ctx.flush();
    let mut pixmap = vello_cpu::Pixmap::new(w, h);
    ctx.render_with(
        &mut pixmap,
        &mut vello_cpu::Resources::default(),
        vello_cpu::RasterizerSettings {
            target_init: vello_cpu::TargetInit::Clear(vello_cpu::color::palette::css::WHITE),
            ..Default::default()
        },
    );
    drop(ctx);
    drop(cache);
    // Fond blanc opaque : RGBA -> BGRA en echangeant R et B, sans copie.
    let mut px = pixmap.take_rgba8(vello_cpu::peniko::ImageAlphaType::AlphaPremultiplied);
    let (lw, x0i, y0i) = (w as usize, x0 as f32, y0 as f32);
    for (k, p) in px.as_chunks_mut::<4>().0.iter_mut().enumerate() {
        let add = 255 - p[3];
        let r = p[0].saturating_add(add);
        p[0] = p[2].saturating_add(add);
        p[1] = p[1].saturating_add(add);
        p[2] = r;
        p[3] = 255;
        // Ajout lecteur-pdf : couleur des pages (pixels en BGR).
        match filtre {
            1 => {
                // Sepia
                let (b, g, r) = (p[0] as f32, p[1] as f32, p[2] as f32);
                let nr = (0.393 * r + 0.769 * g + 0.189 * b).min(255.0);
                let ng = (0.349 * r + 0.686 * g + 0.168 * b).min(255.0);
                let nb = (0.272 * r + 0.534 * g + 0.131 * b).min(255.0);
                let m = |a: f32, n: f32| (a * 0.25 + n * 0.75) as u8;
                p[2] = m(r, nr);
                p[1] = m(g, ng);
                p[0] = m(b, nb);
            }
            2 => {
                // Sombre : luminosite inversee, teintes gardees, fond gris tres sombre.
                let mx = p[0].max(p[1]).max(p[2]) as i32;
                let mn = p[0].min(p[1]).min(p[2]) as i32;
                for c in p.iter_mut().take(3) {
                    let v = (*c as i32 + 255 - mx - mn).clamp(0, 255);
                    *c = (31 + v * 203 / 255) as u8;
                }
            }
            3 => {
                // Lumiere chaude : moins de bleu.
                p[1] = (p[1] as f32 * 0.94) as u8;
                p[0] = (p[0] as f32 * 0.78) as u8;
            }
            _ => {}
        }
        // Ajout lecteur-pdf : coins arrondis de la page (pixels transparents hors de l'arc).
        if rayon > 0.0 {
            let gx = x0i + (k % lw) as f32 + 0.5;
            let gy = y0i + (k / lw) as f32 + 0.5;
            let cx = if gx < rayon { rayon } else if gx > fw - rayon { fw - rayon } else { continue };
            let cy = if gy < rayon { rayon } else if gy > fh - rayon { fh - rayon } else { continue };
            let d = ((gx - cx).powi(2) + (gy - cy).powi(2)).sqrt();
            let a = (rayon - d + 0.5).clamp(0.0, 1.0);
            // Image toujours opaque (une image transparente passerait devant la selection) :
            // les angles prennent la couleur du fond, melangee sur le bord de l'arc.
            if a < 1.0 {
                let m = |c: u8, f: u8| (c as f32 * a + f as f32 * (1.0 - a)) as u8;
                p[0] = m(p[0], coin[2]);
                p[1] = m(p[1], coin[1]);
                p[2] = m(p[2], coin[0]);
            }
        }
    }
    let buf = RgbaImage::from_raw(w as u32, h as u32, px).ok_or_else(|| "bad pixel buffer".to_string())?;
    Ok(Arc::new(RenderImage::new(vec![Frame::new(buf)])))
}
/// Ajout lecteur-pdf : miniature de la page `idx`, large de `largeur` pixels.
pub fn vignette(doc: &Document, idx: usize, largeur: f32, rotation: u8, filtre: u8) -> Option<Arc<RenderImage>> {
    let (w, h) = doc.pages().get(idx)?.render_dimensions();
    let base = if rotation % 2 == 1 { h } else { w };
    render_page_region(doc, idx, largeur / base.max(1.0), None, 0.0, [255; 3], rotation, filtre).ok()
}

/// Ajout lecteur-pdf : premiere grande ligne de texte d'une page, pour nommer un ruban.
pub fn titre_page(doc: &Document, idx: usize) -> Option<String> {
    let lignes = extract_page_text(doc, idx)?.lignes();
    let grande = lignes.iter().map(|l| l.taille).fold(0.0_f32, f32::max);
    let l = lignes.iter().find(|l| l.taille >= grande * 0.95 && l.texte.chars().any(char::is_alphabetic))?;
    let t: String = l.texte.split_whitespace().collect::<Vec<_>>().join(" ");
    Some(t.chars().take(60).collect())
}

/// True if a link/image `src` points at a PDF (by extension, case-insensitive).
pub fn is_pdf(src: &str) -> bool {
    let src = src.trim_end();
    // A URL query (`report.pdf?v=2`) doesn't change what the file is; `#`
    // stays — it's the page-jump anchor (`file.pdf#p3`), stripped by callers.
    let path = src.split('?').next().unwrap_or(src);
    path.to_lowercase().ends_with(".pdf")
}

// ─────────────────────────────── Viewport virtualization ───────────────────────────────

/// Base on-screen page width (points) at zoom 1.0; pages keep their aspect ratio.
pub const PAGE_WIDTH: f32 = 820.0;
/// Vertical gap between page slots (matches the column `gap`).
const PAGE_GAP: f32 = 10.0;
/// Top/bottom padding of the page column (matches the column `py`).
const PAGE_PAD_Y: f32 = 16.0;
/// Width of the custom vertical scrollbar gutter (px). The thumb floats over the
/// right edge of the viewport (overlay-style), so it doesn't shift the page column.
const SCROLLBAR_W: f32 = 12.0;
/// Minimum thumb height (px) so the scrollbar stays grabbable in very long PDFs.
const MIN_THUMB_H: f32 = 32.0;
/// Extra pages to keep rasterized above and below the visible range, so scrolling
/// finds them already rendered (and small wiggles don't thrash render/evict).
const MARGIN: usize = 0;

// Ajout lecteur-pdf : disposition des pages de la vue en cours de calcul (voir `activer`).
// 0 : une page par rangee, 1 : deux, 2 : livre (couverture seule, puis pages en vis-a-vis).
static DISPOSITION: std::sync::atomic::AtomicU8 = std::sync::atomic::AtomicU8::new(0);
/// Hauteur de la vue en mode page par page (chaque rangee occupe toute la vue), 0 en continu.
static HAUT_VUE: std::sync::atomic::AtomicU32 = std::sync::atomic::AtomicU32::new(0);
fn disposition() -> u8 { DISPOSITION.load(std::sync::atomic::Ordering::Relaxed) }
fn haut_vue() -> f32 { f32::from_bits(HAUT_VUE.load(std::sync::atomic::Ordering::Relaxed)) }
fn deux_pages() -> bool { disposition() != 0 }
/// Les pages sont-elles rangees dans des blocs (sinon, chaque page est un bloc a elle seule) ?
fn en_rangees() -> bool { disposition() != 0 || haut_vue() > 0.0 }
/// Rangee de la page `i`.
fn rangee_de(i: usize) -> usize {
    match disposition() { 0 => i, 1 => i / 2, _ => i.div_ceil(2) }
}
fn nb_rangees(n: usize) -> usize {
    if n == 0 { 0 } else { rangee_de(n - 1) + 1 }
}
/// Pages de la rangee `r` : a gauche, a droite. La couverture d'un livre est a droite.
fn pages_de(r: usize, n: usize) -> (Option<usize>, Option<usize>) {
    let p = |i: usize| (i < n).then_some(i);
    match disposition() {
        0 => (p(r), None),
        1 => (p(2 * r), p(2 * r + 1)),
        _ if r == 0 => (None, p(0)),
        _ => (p(2 * r - 1), p(2 * r)),
    }
}
/// Espace entre deux pages en vis-a-vis : elles se touchent dans un livre.
fn ecart_pages() -> f32 { if disposition() == 2 { 1.0 } else { PAGE_GAP } }
/// Marge au-dessus de la premiere rangee, et espace entre deux rangees.
fn marge_haut() -> f32 { if haut_vue() > 0.0 { 0.0 } else { PAGE_PAD_Y } }
fn ecart_rangees() -> f32 { if haut_vue() > 0.0 { 0.0 } else { PAGE_GAP } }
/// Hauteur des pages de la rangee `r` : la plus haute des deux.
fn hauteur_pages(dims: &[(f32, f32)], page_width: f32, r: usize) -> f32 {
    let (a, b) = pages_de(r, dims.len());
    let h = |i: Option<usize>| i.map(|i| display_height(dims[i], page_width)).unwrap_or(0.0);
    h(a).max(h(b))
}
/// Place occupee par la rangee `r` : toute la vue en page par page.
fn hauteur_rangee(dims: &[(f32, f32)], page_width: f32, r: usize) -> f32 {
    hauteur_pages(dims, page_width, r).max(haut_vue())
}
/// Haut de la rangee `r` dans la colonne.
fn haut_rangee(dims: &[(f32, f32)], page_width: f32, r: usize) -> f32 {
    marge_haut() + (0..r).map(|k| hauteur_rangee(dims, page_width, k) + ecart_rangees()).sum::<f32>()
}
/// Rangees a poser pour cette position : celles de la vue et une demi-vue de part et d'autre.
/// (premiere, derniere, hauteur au-dessus, hauteur au-dessous), sans les marges de la colonne.
fn rangees_proches(dims: &[(f32, f32)], page_width: f32, scroll_y: f32, vue: f32) -> (usize, usize, f32, f32) {
    let n = nb_rangees(dims.len());
    // Avant la premiere mise en page, la hauteur de la vue n'est pas connue.
    let vue = if vue > 1.0 { vue } else { 1400.0 };
    let (haut, bas) = (scroll_y - vue * 0.5, scroll_y + vue * 1.5);
    let (mut y, mut avant, mut apres) = (marge_haut(), 0.0, 0.0);
    let mut bornes: Option<(usize, usize)> = None;
    for r in 0..n {
        let pas = hauteur_rangee(dims, page_width, r) + ecart_rangees();
        if y + pas < haut && r + 1 < n { avant += pas; }
        else if y > bas && bornes.is_some() { apres += pas; }
        else { bornes = Some((bornes.map_or(r, |b| b.0), r)); }
        y += pas;
    }
    let (a, b) = bornes.unwrap_or((0, 0));
    (a, b, avant, apres)
}
/// Largeur occupee par une rangee de pages.
fn largeur_rangee(page_width: f32) -> f32 {
    if deux_pages() { 2.0 * page_width + ecart_pages() } else { page_width }
}

/// Ajout lecteur-pdf : rotation (quarts de tour) des coordonnees de page vers l'ecran.
fn tourner_rect(r: NormRect, rot: u8) -> NormRect {
    match rot % 4 {
        1 => NormRect { x: 1.0 - r.y - r.h, y: r.x, w: r.h, h: r.w },
        2 => NormRect { x: 1.0 - r.x - r.w, y: 1.0 - r.y - r.h, w: r.w, h: r.h },
        3 => NormRect { x: r.y, y: 1.0 - r.x - r.w, w: r.h, h: r.w },
        _ => r,
    }
}
/// Ajout lecteur-pdf : point a l'ecran vers les coordonnees de la page non tournee.
fn detourner_point(p: NormPoint, rot: u8) -> NormPoint {
    match rot % 4 {
        1 => NormPoint { x: p.y, y: 1.0 - p.x },
        2 => NormPoint { x: 1.0 - p.x, y: 1.0 - p.y },
        3 => NormPoint { x: 1.0 - p.y, y: p.x },
        _ => p,
    }
}
/// Ajout lecteur-pdf : rendus de pages menes en parallele, au plus.
const RENDUS_MAX: usize = 2;
/// Ajout lecteur-pdf : largeur de la table des matieres flottante.
const TOC_L: f32 = 280.0;
/// Ajout lecteur-pdf : arrondi des coins des pages.
const RAYON_PAGE: f32 = 3.0;
/// Ajout lecteur-pdf : au-dela de ce nombre de pixels, on ne rend que la zone visible
/// d'une page (2,4 millions de pixels = environ 9,6 Mo).
const PIXELS_PAGE_MAX: f32 = 2_400_000.0;

/// Ajout lecteur-pdf : (zone visible, zone a rendre) de la page `i`, en fractions de la
/// page. `(None, None)` quand la page entiere tient dans le budget de pixels.
#[allow(clippy::too_many_arguments)]
fn zone_a_rendre(
    dims: &[(f32, f32)],
    i: usize,
    page_width: f32,
    scale_factor: f32,
    quality: f32,
    scroll_y: f32,
    viewport_h: f32,
    vw: f32,
    off_x: f32,
    page_large: bool,
) -> (Option<[f32; 4]>, Option<[f32; 4]>) {
    let (pw, ph) = dims[i];
    if deux_pages() {
        return (None, None);
    }
    let s = render_scale(page_width, scale_factor, quality, pw);
    if pw * s * ph * s <= PIXELS_PAGE_MAX || viewport_h < 1.0 || vw < 1.0 {
        return (None, None);
    }
    let disp_h = display_height(dims[i], page_width);
    let top = page_top_y(dims, page_width, i);
    let c = |v: f32| v.clamp(0.0, 1.0);
    let (vy0, vy1) = (c((scroll_y - top) / disp_h), c((scroll_y + viewport_h - top) / disp_h));
    let (vx0, vx1) = if page_large {
        (c((off_x - PAGE_GAP) / page_width), c((off_x + vw - PAGE_GAP) / page_width))
    } else {
        (0.0, 1.0)
    };
    let my = 0.5 * viewport_h / disp_h;
    let mx = 0.25 * vw / page_width;
    let (wy0, wy1) = (c(vy0 - my), c(vy1 + my));
    let (wx0, wx1) = (c(vx0 - mx), c(vx1 + mx));
    (
        Some([vx0, vy0, vx1 - vx0, vy1 - vy0]),
        Some([wx0, wy0, wx1 - wx0, wy1 - wy0]),
    )
}

/// Ajout lecteur-pdf : la zone `a` contient-elle la zone `b` (fractions de page) ?
fn contient(a: [f32; 4], b: [f32; 4]) -> bool {
    let e = 0.001;
    b[0] >= a[0] - e && b[1] >= a[1] - e && b[0] + b[2] <= a[0] + a[2] + e && b[1] + b[3] <= a[1] + a[3] + e
}

/// Geometry for painting + dragging the custom scrollbar, derived each frame from
/// the content height, the viewport height, and the current scroll offset. `None`
/// when there's nothing to scroll (everything fits, or the viewport isn't laid out
/// yet). All values are px in the scroll area's coordinate frame.
struct ScrollbarMetrics {
    /// Top of the scroll area (track) in window coordinates.
    track_top: f32,
    /// Track height (= viewport height).
    track_h: f32,
    /// Thumb height.
    thumb_h: f32,
    /// Thumb top, relative to the track top.
    thumb_top: f32,
    /// Maximum scrollable distance (content_h − viewport_h).
    max_scroll: f32,
    /// Maximum thumb travel within the track (track_h − thumb_h).
    thumb_max_travel: f32,
}

/// Drag payload for the scrollbar thumb. gpui's `on_drag`/`on_drag_move` is the only
/// move tracking that keeps firing once the cursor leaves the element — or the window —
/// mid-drag (a plain `on_mouse_move` is bounds-gated, which froze the scroll the moment
/// the pointer left the viewer). A scrollbar has no drag "ghost", so the payload renders
/// nothing; the grab offset lives on `PdfView::scrollbar_drag`.
#[derive(Clone)]
struct ScrollbarDrag;

impl Render for ScrollbarDrag {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        gpui::Empty
    }
}

/// A page's on-screen height for a given column width, preserving aspect ratio.
fn display_height((w, h): (f32, f32), page_width: f32) -> f32 {
    if w > 0.0 {
        page_width * (h / w)
    } else {
        page_width
    }
}

/// The inclusive page-index range `(start, end)` to keep rasterized for the given
/// scroll position: the pages intersecting the viewport, padded by [`MARGIN`]. Pure
/// (mirrors [`PdfView`]'s slot layout) so it's unit-testable. `page_width` is the
/// on-screen column width (base × zoom); `scroll_y` is how far the content is
/// scrolled down (px ≥ 0); `viewport_h` is the visible height (px).
pub fn keep_window(
    dims: &[(f32, f32)],
    page_width: f32,
    scroll_y: f32,
    viewport_h: f32,
) -> (usize, usize) {
    if dims.is_empty() {
        return (0, 0);
    }
    // Before the first paint the viewport height is unknown (0); assume a page or so
    // high so the first pages still render.
    let vh = if viewport_h > 1.0 { viewport_h } else { 900.0 };
    let top = scroll_y.max(0.0);
    let bottom = top + vh;
    if en_rangees() {
        let mut y = marge_haut();
        let (mut prem, mut der) = (None, 0usize);
        for r in 0..nb_rangees(dims.len()) {
            let bas = y + hauteur_rangee(dims, page_width, r);
            if bas > top + 0.5 && y < bottom - 0.5 {
                prem.get_or_insert(r);
                der = r;
            }
            y = bas + ecart_rangees();
        }
        let prem = prem.unwrap_or(0);
        let (a, b) = pages_de(prem, dims.len());
        let (c, d) = pages_de(der.max(prem), dims.len());
        return (a.or(b).unwrap_or(0), d.or(c).unwrap_or(dims.len() - 1));
    }

    let mut y = PAGE_PAD_Y;
    let mut first: Option<usize> = None;
    let mut last = 0usize;
    for (i, dim) in dims.iter().enumerate() {
        let page_top = y;
        let page_bottom = y + display_height(*dim, page_width);
        if page_bottom > top && page_top < bottom {
            first.get_or_insert(i);
            last = i;
        }
        y = page_bottom + PAGE_GAP;
    }
    let first = first.unwrap_or(0);
    let start = first.saturating_sub(MARGIN);
    let end = (last + MARGIN).min(dims.len() - 1);
    (start, end)
}

/// The index of the page under the line `y` (px down the column; callers pass
/// the viewport's middle) — the "current" page for a page counter, so the last
/// page counts once it fills the view even though it can't scroll to the top.
/// Pure; mirrors the slot layout.
fn current_page(dims: &[(f32, f32)], page_width: f32, scroll_y: f32) -> usize {
    let top = scroll_y.max(0.0);
    if en_rangees() {
        let n = nb_rangees(dims.len());
        let mut y = marge_haut();
        for r in 0..n {
            let bas = y + hauteur_rangee(dims, page_width, r);
            if bas > top || r + 1 == n {
                let (a, b) = pages_de(r, dims.len());
                return a.or(b).unwrap_or(0);
            }
            y = bas + ecart_rangees();
        }
        return 0;
    }
    let mut y = PAGE_PAD_Y;
    for (i, dim) in dims.iter().enumerate() {
        let page_bottom = y + display_height(*dim, page_width);
        if page_bottom > top {
            return i;
        }
        y = page_bottom + PAGE_GAP;
    }
    dims.len().saturating_sub(1)
}

/// The y offset (px) of page `index`'s top in the laid-out column. Pure.
fn page_top_y(dims: &[(f32, f32)], page_width: f32, index: usize) -> f32 {
    if en_rangees() {
        // Page par page : les pages sont centrees dans la hauteur de la vue.
        let r = rangee_de(index);
        let centre = (hauteur_rangee(dims, page_width, r) - hauteur_pages(dims, page_width, r)) / 2.0;
        return haut_rangee(dims, page_width, r) + centre;
    }
    let mut y = PAGE_PAD_Y;
    for dim in dims.iter().take(index) {
        y += display_height(*dim, page_width) + PAGE_GAP;
    }
    y
}

/// The rasterization scale for one page: enough pixels to fill its on-screen size at
/// the display's pixel ratio × the host's quality multiplier, clamped so high
/// zoom/DPI can't mint runaway bitmaps. Pure. `page_width` is the on-screen column
/// width (base × zoom); `page_pt_width` is the page's width in PDF points.
fn render_scale(page_width: f32, scale_factor: f32, quality: f32, page_pt_width: f32) -> f32 {
    if page_pt_width > 0.0 {
        (page_width * scale_factor * quality / page_pt_width).clamp(0.5, MAX_RENDER_SCALE)
    } else {
        1.5
    }
}

// ─────────────────────────────── Component: PdfView ───────────────────────────────

/// Automatic zoom-to-fit modes — see [`PdfView::fit_width`] / [`PdfView::fit_page`].
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum FitMode {
    /// The page column fills the viewport width.
    Width,
    /// The whole current page fits inside the viewport.
    Page,
}

/// Smallest / largest zoom the viewer allows.
const MIN_ZOOM: f32 = 0.5;
const MAX_ZOOM: f32 = 3.0;
/// Multiplicative step for one zoom-in / zoom-out.
const ZOOM_STEP: f32 = 1.25;
/// Smallest / largest render-quality multiplier the viewer honors.
const MIN_QUALITY: f32 = 0.25;
const MAX_QUALITY: f32 = 3.0;
/// Cap on the rasterization scale, so high zoom on a Retina display can't mint
/// enormous page bitmaps. Above this, pages soften slightly instead of ballooning.
const MAX_RENDER_SCALE: f32 = 4.0;

/// A page's render state. The bitmap is kept while a re-render (zoom / quality
/// change) is in flight, so the page never blanks — gpui rescales the old bitmap
/// until the crisp one lands.
#[derive(Default, Clone)]
struct Slot {
    /// Last rasterized bitmap (may be a stale scale during a re-render); shown scaled
    /// meanwhile. `None` when never rendered or evicted.
    image: Option<Arc<RenderImage>>,
    /// Generation `image` was rendered at; if it differs from the view's generation,
    /// the bitmap is stale and the page is re-rendered (while still shown).
    image_gen: u64,
    /// A background rasterization is in flight (don't spawn another).
    loading: bool,
    /// Ajout lecteur-pdf : partie de la page contenue dans `image`, en fractions de la
    /// page [x, y, largeur, hauteur]. `None` = page entiere. A fort zoom on ne rend que
    /// la zone visible (plus une marge), pas la page entiere.
    crop: Option<[f32; 4]>,
    /// Ajout lecteur-pdf : arrivee de la premiere image, pour la faire apparaitre en fondu.
    apparu: Option<std::time::Instant>,
}

/// Ajout lecteur-pdf : reglage « Animations » de l'application.
pub static ANIMATIONS: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(true);
fn animations() -> bool { ANIMATIONS.load(std::sync::atomic::Ordering::Relaxed) }

/// Ajout lecteur-pdf : point du document garde sous un point de la vue pendant un zoom.
#[derive(Clone, Copy)]
struct Ancre {
    /// Point de la vue (px) qui ne bouge pas.
    vue: (f32, f32),
    page: usize,
    /// Hauteur dans la page (0..1), reste en px (marge entre deux pages), abscisse (0..1).
    fy: f32,
    reste: f32,
    fx: f32,
}
#[derive(Clone, Copy)]
struct ZoomAnime {
    de: f32,
    vers: f32,
    t0: std::time::Instant,
    ancre: Ancre,
}

/// Colors for the [`PdfView`] chrome. Map your theme onto this; [`PdfStyle::default`]
/// is a neutral dark palette.
#[derive(Clone, Copy)]
pub struct PdfStyle {
    /// Ajout lecteur-pdf : couleur derriere les pages (angles arrondis).
    pub fond: Hsla,
    /// Viewer background.
    pub bg: Hsla,
    /// Page-slot border and the header divider.
    pub border: Hsla,
    /// Background of an unrendered page slot (placeholder) and control hover.
    pub placeholder_bg: Hsla,
    /// "Page N" / "Loading…" placeholder text.
    pub placeholder_fg: Hsla,
    /// Header filename and control text.
    pub header_fg: Hsla,
    /// Header "· N pages" / page counter text.
    pub header_muted: Hsla,
    /// Ajout lecteur-pdf : fond opaque des boutons flottants et des popovers.
    pub surface: Hsla,
}

impl Default for PdfStyle {
    fn default() -> Self {
        Self {
            fond: gpui::hsla(0.0, 0.0, 0.13, 1.0),
            bg: hsla(0.0, 0.0, 0.12, 1.0),
            border: hsla(0.0, 0.0, 1.0, 0.10),
            placeholder_bg: hsla(0.0, 0.0, 1.0, 0.04),
            placeholder_fg: hsla(0.0, 0.0, 1.0, 0.40),
            header_fg: hsla(0.0, 0.0, 1.0, 0.70),
            header_muted: hsla(0.0, 0.0, 1.0, 0.40),
            surface: hsla(0.0, 0.0, 0.12, 1.0),
        }
    }
}

/// Supplies the current [`PdfStyle`] at paint time. Because [`PdfView`] is a
/// persistent entity (not rebuilt by its parent each frame), it reads its colors
/// through this closure — returning fresh colors each call lets the viewer follow
/// live theme changes (and differ per window) without the host pushing updates.
pub type PdfStyleFn = Rc<dyn Fn() -> PdfStyle>;

/// Supplies the current render-quality multiplier at paint time (1.0 = native DPI;
/// < 1 is faster and softer, > 1 supersamples). Read like [`PdfStyleFn`], so a host
/// setting change (e.g. a Settings slider) re-renders all open viewers — in every
/// window — automatically. Clamped to a sane range internally.
pub type PdfQualityFn = Rc<dyn Fn() -> f32>;

/// Ajout lecteur-pdf : metadonnees d'un document, pour le panneau d'infos.
#[derive(Clone, Default, Debug)]
pub struct InfosPdf {
    pub titre: Option<String>,
    pub auteur: Option<String>,
    pub sujet: Option<String>,
    pub mots_cles: Option<String>,
    pub createur: Option<String>,
    pub producteur: Option<String>,
    pub cree: Option<String>,
    pub modifie: Option<String>,
    pub version: String,
    pub pages: usize,
    /// Taille de la premiere page, en points.
    pub format: Option<(f32, f32)>,
}

/// Ajout lecteur-pdf : metadonnees d'un document, ouvert ou non dans une vue.
pub fn infos_document(doc: &Document) -> InfosPdf {
    let m = doc.metadata();
    let t = |b: &Option<Box<[u8]>>| b.as_deref().and_then(texte_pdf);
    let date = |d: &hayro::hayro_syntax::object::DateTime| format!("{:02}/{:02}/{} à {:02}:{:02}", d.day, d.month, d.year, d.hour, d.minute);
    let v = format!("{:?}", doc.version());
    let v = v.trim_start_matches("Pdf");
    let version = if v.len() == 2 { format!("{}.{}", &v[..1], &v[1..]) } else { v.to_string() };
    InfosPdf {
        titre: t(&m.title), auteur: t(&m.author), sujet: t(&m.subject), mots_cles: t(&m.keywords),
        createur: t(&m.creator), producteur: t(&m.producer), cree: m.creation_date.as_ref().map(date), modifie: m.modification_date.as_ref().map(date), version,
        pages: doc.pages().len(), format: doc.pages().first().map(|p| p.render_dimensions()),
    }
}

/// Ajout lecteur-pdf : metadonnees XMP (XML) et langue declarees dans le catalogue.
pub fn xmp_et_langue(doc: &Document) -> (Option<String>, Option<String>) {
    use hayro::hayro_syntax::object::{Dict, Stream, String as Texte};
    let xref = doc.xref();
    let Some(c) = xref.get::<Dict>(xref.root_id()) else { return (None, None) };
    let xmp = c.get::<Stream>("Metadata").and_then(|s| s.decoded().ok().map(|b| String::from_utf8_lossy(&b).into_owned()));
    (xmp, c.get::<Texte>("Lang").and_then(|l| texte_pdf(l.as_bytes())))
}

/// Ajout lecteur-pdf : le document a-t-il des champs de formulaire ?
pub fn a_un_formulaire(doc: &Document) -> bool {
    use hayro::hayro_syntax::object::Dict;
    let xref = doc.xref();
    xref.get::<Dict>(xref.root_id()).and_then(|c| c.get::<Dict>("AcroForm")).is_some()
}

/// Ajout lecteur-pdf : endroit de la page ou l'application pose un champ a remplir.
#[derive(Clone)]
pub struct Zone {
    pub page: usize,
    /// x, y, largeur, hauteur en fractions de la page, depuis le haut a gauche.
    pub cadre: [f32; 4],
    /// Taille du texte, en points.
    pub corps: f32,
    /// Champ ou l'on ecrit (sinon, une case).
    pub texte: bool,
}

/// Ajout lecteur-pdf : un dessin pose par l'application sur une page (fractions de la page).
#[derive(Clone)]
pub struct Trace {
    pub id: u64,
    pub page: usize,
    /// 0 stylo, 1 fleche, 2 cadre, 3 texte, 4 image.
    pub genre: u8,
    pub couleur: Hsla,
    /// Epaisseur du trait ou corps du texte, en points.
    pub taille: f32,
    pub points: Vec<[f32; 2]>,
    /// Gauche, haut, droite, bas.
    pub cadre: [f32; 4],
    pub lignes: Vec<SharedString>,
    pub image: Option<Arc<RenderImage>>,
    pub choisi: bool,
    pub poignees: Vec<[f32; 2]>,
}
/// Les deux barbes d'une fleche qui va de `a` a `b`, pour un trait d'epaisseur `t`.
pub fn barbes(a: (f32, f32), b: (f32, f32), t: f32) -> [(f32, f32); 2] {
    let (dx, dy) = (b.0 - a.0, b.1 - a.1);
    let n = dx.hypot(dy).max(0.01);
    let l = (6.0 + 3.0 * t).min(n * 0.6);
    let (ux, uy) = (dx / n, dy / n);
    [0.5_f32, -0.5].map(|k| { let (s, c) = k.sin_cos(); (b.0 - l * (ux * c - uy * s), b.1 - l * (uy * c + ux * s)) })
}
/// Trace a main levee : une courbe qui passe au milieu de deux points voisins, aux bouts ronds.
pub fn tracer(window: &mut Window, pts: &[gpui::Point<gpui::Pixels>], largeur: f32, couleur: Hsla) {
    let (Some(a), Some(z)) = (pts.first(), pts.last()) else { return };
    let r = px(largeur / 2.0);
    for p in [a, z] {
        window.paint_quad(gpui::fill(gpui::Bounds::new(point(p.x - r, p.y - r), gpui::size(r * 2.0, r * 2.0)), couleur).corner_radii(r));
    }
    if pts.len() < 2 { return; }
    let mut c = gpui::PathBuilder::stroke(px(largeur));
    c.move_to(*a);
    for w in pts.windows(2).skip(1) { c.curve_to(point((w[0].x + w[1].x) / 2.0, (w[0].y + w[1].y) / 2.0), w[0]); }
    c.line_to(*z);
    if let Ok(c) = c.build() { window.paint_path(c, couleur); }
}

/// Chaine de texte PDF : UTF-16 (avec BOM) ou PDFDocEncoding (proche du Latin-1).
fn texte_pdf(b: &[u8]) -> Option<String> {
    let s = if b.len() >= 2 && b[0] == 0xfe && b[1] == 0xff {
        let u: Vec<u16> = b[2..].chunks_exact(2).map(|c| u16::from_be_bytes([c[0], c[1]])).collect();
        String::from_utf16_lossy(&u)
    } else if b.len() >= 3 && b[..3] == [0xef, 0xbb, 0xbf] {
        String::from_utf8_lossy(&b[3..]).into_owned()
    } else {
        b.iter().map(|&c| c as char).collect()
    };
    let s = s.trim_matches(|c: char| c.is_whitespace() || c == '\0').to_string();
    (!s.is_empty()).then_some(s)
}

/// Ajout lecteur-pdf : premiere page rendue a la largeur voulue, en RGBA (couverture).
pub fn couverture_rgba(doc: &Document, largeur: f32) -> Option<(u32, u32, Vec<u8>)> {
    let (pw, _) = doc.pages().first()?.render_dimensions();
    let img = render_page_region(doc, 0, largeur / pw.max(1.0), None, 0.0, [255, 255, 255], 0, 0).ok()?;
    let s = img.size(0);
    let mut b = img.as_bytes(0)?.to_vec();
    for p in b.chunks_exact_mut(4) {
        p.swap(0, 2);
    }
    Some((s.width.0 as u32, s.height.0 as u32, b))
}

/// A highlight to draw on the PDF, located by its quote. The host derives these from
/// its own store (e.g. the markdown blocks that link this PDF) and hands them to the
/// viewer via [`PdfView::set_highlights`]; the viewer finds the quote with the text
/// layer and draws a translucent box over each line it spans. (`markup` feature.)
#[cfg(feature = "markup")]
#[derive(Clone)]
pub struct Highlight {
    /// Host identifier, echoed back on click (e.g. to jump to the source note).
    pub id: u64,
    /// 0-based page the quote is on.
    pub page: usize,
    /// The quoted text to locate (matched case- and whitespace-insensitively).
    pub quote: String,
    /// Which occurrence on the page (0-based), for a quote that repeats.
    pub occurrence: usize,
    /// Fill color; drawn translucent.
    pub color: Hsla,
    /// An **area (image-region) highlight**: a normalized page rect drawn
    /// directly — no text layer involved, so it works on scans and figures.
    /// When set, `quote`/`occurrence` are not used for locating.
    pub region: Option<NormRect>,
}

/// Invoked with a [`Highlight`]'s `id` when the user clicks it. (`markup` feature.)
#[cfg(feature = "markup")]
pub type HighlightClickFn = Rc<dyn Fn(u64, &mut Window, &mut gpui::App)>;
/// Ajout lecteur-pdf : la souris entre sur un surlignage (vrai) ou le quitte.
pub type HighlightHoverFn = Rc<dyn Fn(u64, bool, &mut Window, &mut gpui::App)>;

/// Invoked when the user finishes a drag-selection in "highlight mode": the page
/// (0-based), the selected one-line quote, which occurrence of it on the page, and the
/// label of the picked color (the opaque tag from [`set_highlight_palette`], for the
/// host to store). The host turns this into a stored note. (`markup` feature.)
#[cfg(feature = "markup")]
pub type CreateHighlightFn =
    Rc<dyn Fn(usize, String, usize, SharedString, &mut Window, &mut gpui::App)>;

/// Invoked when the user finishes a box-drag in "area mode": the page (0-based), the
/// dragged rect in normalized page coordinates, and the label of the picked color.
/// The host stores it and hands it back as a [`Highlight`] with `region` set.
/// (`markup` feature.)
#[cfg(feature = "markup")]
pub type CreateAreaFn = Rc<dyn Fn(usize, NormRect, SharedString, &mut Window, &mut gpui::App)>;

/// The normalized rect spanned by two drag endpoints, in either direction.
/// (`markup` feature.)
#[cfg(feature = "markup")]
fn norm_rect_between(a: NormPoint, b: NormPoint) -> NormRect {
    NormRect {
        x: a.x.min(b.x),
        y: a.y.min(b.y),
        w: (a.x - b.x).abs(),
        h: (a.y - b.y).abs(),
    }
}

/// Invoked from the load-failure pane's "Open in system viewer" button, so the
/// host can hand the file to the OS default app — the viewer itself stays
/// host-agnostic (no process spawning). Set via [`PdfView::set_on_open_external`];
/// without it the pane shows no button.
pub type OpenExternalFn = Rc<dyn Fn(&mut Window, &mut gpui::App)>;

/// Cache state for a page's extracted text layer. (`markup` feature.)
#[cfg(feature = "markup")]
enum TextSlot {
    Loading,
    Ready(PageText),
    Failed,
}

/// One find-in-PDF match: the page it's on and one normalized rect per line it spans.
/// (`search` feature.)
#[cfg(feature = "search")]
struct SearchMatch {
    page: usize,
    rects: Vec<NormRect>,
}

/// A page-virtualized PDF viewer: a scrollable column of page slots, each sized from
/// the PDF's page dimensions up front (so the scrollbar is correct for the whole
/// document) but only rasterized while near the viewport. Pages scrolled away are
/// freed — CPU pixel buffer *and* GPU atlas texture — so memory is bounded by what's
/// on screen rather than the page count.
///
/// Built-in controls: a header with page navigation (‹ / ›, a click-to-edit page
/// counter you can type a number into) and zoom (−, a percentage that resets to
/// 100%, +); the keyboard shortcuts PageUp / PageDown / Home / End and ⌘=/⌘-/⌘0
/// (when the viewer is focused — click it first); DPI-aware rasterization scaled by
/// the host's [quality](PdfQualityFn) multiplier; and no blanking on zoom/quality
/// changes (the old bitmap is shown, rescaled, until the crisp one lands).
///
/// Emitted when the view's lock state changes — encrypted-and-locked, unlocked, or a
/// failed unlock — so a host rendering a password prompt around the viewer knows to
/// re-render. (Fired only on these transitions, not on every redraw.)
pub enum PdfEvent {
    /// Ajout lecteur-pdf : l'utilisateur demande le plan (touche T).
    PlanDemande,
    /// Ajout lecteur-pdf : commentaire a poser ici (page, x, y) ; page `usize::MAX` : clic hors d'une page.
    Commenter(usize, f32, f32),
    /// Ajout lecteur-pdf : zoom arriere au-dela du minimum : montrer toutes les pages.
    Ensemble,
    /// Ajout lecteur-pdf : clic sur le ruban d'une page.
    Ruban(usize),
    /// Ajout lecteur-pdf : clic sur une zone de `set_zones`.
    ZoneCliquee(usize),
    /// Ajout lecteur-pdf : souris sur une page pendant le dessin (page, x, y ; 0 appui, 1 deplacement, 2 relache).
    Pointeur(usize, f32, f32, u8),
    LockChanged,
    /// The file couldn't be read or parsed (see [`PdfView::load_error`]) —
    /// terminal for this view; the viewer shows the message in place of the
    /// loading placeholder. Also fired when a retry-unlock fails with a
    /// non-password error (e.g. an unsupported encryption handler discovered
    /// at unlock time), so a password prompt knows to stand down.
    LoadFailed,
    /// A form-field widget was clicked (`forms` feature): the field's
    /// description and its current window-space bounds — everything a host
    /// needs to toggle a checkbox or seat a text input right over the widget,
    /// write through [`set_form_value`], persist, and call
    /// [`PdfView::replace_bytes`].
    #[cfg(feature = "forms")]
    FieldClicked {
        field: FormField,
        bounds: Bounds<Pixels>,
    },
}

/// Ajout lecteur-pdf : lit un document a la place de `fs::read` (livres transformes en PDF).
/// Rend les octets d'un PDF, ou une phrase a montrer.
pub static LECTURE: std::sync::OnceLock<fn(&std::path::Path) -> Result<Vec<u8>, String>> = std::sync::OnceLock::new();

/// Construct with [`PdfView::new`] inside `cx.new`; it loads and measures the file
/// off-thread. Render the resulting `Entity<PdfView>` like any child view. Call
/// [`release`](PdfView::release) before dropping it (e.g. when its tab closes) to
/// free the atlas textures gpui won't free on plain drop.
pub struct PdfView {
    path: PathBuf,
    style: PdfStyleFn,
    quality: PdfQualityFn,
    /// The parsed PDF (shared with the background render tasks); `None` until the
    /// off-thread load finishes.
    pdf: Option<Arc<Document>>,
    /// The raw file bytes, kept so an encrypted PDF can be retried with a password
    /// without re-reading the file. `None` until the load reads them.
    bytes: Option<Arc<Vec<u8>>>,
    /// The PDF is encrypted and not yet unlocked — the host shows a password prompt
    /// and calls [`PdfView::unlock`] instead of rendering the viewer.
    locked: bool,
    /// Ajout lecteur-pdf : ouvert avec un mot de passe : rien de son contenu ne doit etre garde.
    protege: bool,
    /// The most recent [`PdfView::unlock`] used a wrong password — drives the
    /// prompt's "incorrect password" message; cleared on the next attempt.
    unlock_failed: bool,
    /// A terminal read/parse failure — the viewer renders this message
    /// instead of sitting on "Loading PDF…" forever.
    load_error: Option<SharedString>,
    /// Handler behind the failure pane's "Open in system viewer" button.
    on_open_external: Option<OpenExternalFn>,
    /// `(width, height)` in points per page — drives page-slot sizing.
    dims: Vec<(f32, f32)>,
    /// Per-page render state; only pages near the viewport hold a bitmap.
    pages: Vec<Slot>,
    scroll: ScrollHandle,
    /// Ajout lecteur-pdf : premiere et derniere rangees posees (voir `rangees_proches`).
    posees: std::cell::Cell<(usize, usize)>,
    /// While the scrollbar thumb is being dragged: the pointer's vertical offset (px)
    /// from the thumb's top at grab time, so the thumb tracks the cursor. `None` when
    /// not dragging the scrollbar.
    scrollbar_drag: Option<f32>,
    /// Active zoom-to-fit mode: re-fits on every viewport resize until a
    /// manual zoom clears it.
    fit: Option<FitMode>,
    /// Viewport size the fit was last computed for (so a resize re-fits once).
    fit_viewport: (f32, f32),
    /// On-screen zoom factor (1.0 = base width). Affects layout and render scale.
    zoom: f32,
    /// The quality multiplier the pages were last rendered at; compared against the
    /// `quality` source each frame to detect a host setting change.
    last_quality: f32,
    /// Bumped whenever the render scale changes (zoom or quality). Visible pages with
    /// an older `image_gen` re-render; in-flight renders from an older generation are
    /// discarded so a stale-scale bitmap never lands.
    generation: u64,
    /// Painted bitmaps awaiting a `drop_image` (which needs a `Window`); drained at
    /// the top of `ensure_window`. Used when a fresh bitmap replaces an old one.
    pending_drops: Vec<Arc<RenderImage>>,
    /// Ajout lecteur-pdf : rendus en cours (limites a RENDUS_MAX a la fois).
    inflight: usize,
    /// Ajout lecteur-pdf : pages a garder (debut << 32 | fin), lu par les fils de rendu
    /// pour abandonner une page deja depassee avant meme de la dessiner.
    fenetre_rendu: Arc<std::sync::atomic::AtomicU64>,
    /// Ajout lecteur-pdf : fenetre reduite, aucune image de page n'est gardee.
    suspendu: bool,
    couleur_coin: [u8; 3],
    nom_doc: String,
    /// Ajout lecteur-pdf : quarts de tour, couleur des pages, mise en page (0 continu,
    /// 1 une page a la fois, 2 deux pages), historique des sauts, signets.
    rotation: u8,
    filtre: u8,
    mise_en_page: u8,
    dernier_cran: Option<std::time::Instant>,
    hist: Vec<f32>,
    futur: Vec<f32>,
    nav_simple: bool,
    signets: Vec<usize>,
    toc_relayout: u8,
    toc_anim: Option<(std::time::Instant, bool)>,
    /// Ajout lecteur-pdf : zoom en cours ; les pages sont redessinees nettes a la fin.
    zoom_anime: Option<ZoomAnime>,
    /// Ajout lecteur-pdf : l'application montre elle-meme le plan, la progression et l'ascenseur.
    hote: bool,
    /// Ajout lecteur-pdf : le prochain clic dans une page y pose un commentaire.
    pose: bool,
    /// Numero du dernier redessin differe (redimensionnement en cours).
    regen: u32,
    /// Ajout lecteur-pdf : defilement doux (position visee, dernier pas, position posee).
    cible_y: Option<f32>,
    anim_t: Option<std::time::Instant>,
    anim_pos: Option<f32>,
    /// Ajout lecteur-pdf : saut anime (depart, arrivee, debut) et derniere position posee.
    saut: Option<(f32, f32, std::time::Instant)>,
    saut_pos: Option<f32>,
    /// Le prochain saut est immediat (reprise de lecture a l'ouverture).
    direct: bool,
    /// Ajout lecteur-pdf : suivi du defilement rapide (on ne rend pas les pages qui
    /// ne font que passer ; elles se dessinent des que le defilement ralentit).
    dernier_y: f32,
    dernier_t: Option<std::time::Instant>,
    rapide_t: Option<std::time::Instant>,
    relance: bool,
    /// `Some` while the page-number field is being edited (the typed digits).
    page_input: Option<String>,
    focus: FocusHandle,
    /// The document outline (bookmarks), extracted once on load; empty if the PDF
    /// has none. Drives the optional table-of-contents panel.
    outline: Vec<OutlineItem>,
    /// Whether the table-of-contents panel is open.
    toc_open: bool,
    /// Ajout lecteur-pdf : l'application peut masquer l'en-tete interne.
    show_header: bool,
    /// Ajout lecteur-pdf : table des matieres automatique (PDF sans signets).
    auto_toc: bool,
    auto_toc_fait: bool,
    /// Ajout lecteur-pdf : derniere touche recue en KeyDown (anti double traitement).
    derniere_touche: Option<(String, std::time::Instant)>,
    /// Per-page clickable link annotations (internal page jumps + external URIs),
    /// extracted once on load. Overlaid as transparent click targets on each page.
    links: Vec<Vec<PdfLink>>,
    /// Ajout lecteur-pdf : champs a remplir, et celui qu'on remplit avec sa vue.
    zones: Vec<Zone>,
    editeur: Option<(usize, gpui::AnyView)>,
    /// Dessins, texte en cours d'ecriture, et mode dessin (vrai : curseur en croix).
    traces: Vec<Trace>,
    editeur_trace: Option<(u64, gpui::AnyView)>,
    dessin: Option<bool>,
    dernier_pointeur: (usize, f32, f32),
    /// Form-field widgets (`forms` feature), enumerated on load from the
    /// original bytes. Overlaid like `links`; a click emits
    /// [`PdfEvent::FieldClicked`].
    #[cfg(feature = "forms")]
    form_fields: Vec<FormField>,
    /// Highlights to draw (markup), provided by the host.
    #[cfg(feature = "markup")]
    highlights: Vec<Highlight>,
    /// Per-page extracted text layer, built lazily for pages with highlights.
    #[cfg(feature = "markup")]
    page_text: std::collections::HashMap<usize, TextSlot>,
    /// Click handler for a highlight (markup).
    #[cfg(feature = "markup")]
    on_highlight: Option<HighlightClickFn>,
    on_survol: Option<HighlightHoverFn>,
    /// "Area mode" (only meaningful while `selecting`): a drag marks a page
    /// region instead of selecting text (markup).
    #[cfg(feature = "markup")]
    area_mode: bool,
    /// Called when an area drag finishes, so the host stores it (markup).
    #[cfg(feature = "markup")]
    on_create_area: Option<CreateAreaFn>,
    /// "Highlight mode": dragging over text selects + creates a highlight (markup).
    #[cfg(feature = "markup")]
    selecting: bool,
    /// In-progress drag selection: (page, start, current) in normalized coords.
    #[cfg(feature = "markup")]
    sel_drag: Option<(usize, NormPoint, NormPoint)>,
    /// A finished drag outside highlight mode: text selected for ⌘C. Cleared by
    /// the next mouse-down.
    #[cfg(feature = "markup")]
    text_sel: Option<(usize, NormPoint, NormPoint)>,
    /// Called when a drag-selection finishes, so the host stores the note (markup).
    #[cfg(feature = "markup")]
    on_create: Option<CreateHighlightFn>,
    /// Host-supplied highlight colors `(label, fill)`; the picker shows these and the
    /// label is echoed back on create. Empty → a single default yellow.
    #[cfg(feature = "markup")]
    palette: Vec<(SharedString, Hsla)>,
    /// Index into `palette` for new highlights.
    #[cfg(feature = "markup")]
    active_color: usize,
    /// Whether the color picker dropdown is showing.
    #[cfg(feature = "markup")]
    palette_open: bool,
    /// Page whose highlights are briefly flashing (after a jump from a note), if any.
    #[cfg(feature = "markup")]
    flash: Option<usize>,
    /// Bumped on each reveal; the deferred clear no-ops if a newer flash superseded it.
    #[cfg(feature = "markup")]
    flash_gen: u64,
    /// A reveal requested before the document finished loading; applied once it does.
    #[cfg(feature = "markup")]
    pending_reveal: Option<usize>,
    /// Whether the find-in-PDF bar is open. (`search` feature.)
    #[cfg(feature = "search")]
    search_open: bool,
    /// The current search query (edited in the find bar).
    #[cfg(feature = "search")]
    search_query: String,
    /// Matches across the document, in reading order (page, then top-to-bottom).
    #[cfg(feature = "search")]
    matches: Vec<SearchMatch>,
    /// Index into `matches` of the focused match (the one ↑/↓/Enter cycle through).
    #[cfg(feature = "search")]
    current_match: Option<usize>,
}

impl PdfView {
    /// Create a viewer for `path`, kicking off the off-thread read + parse + measure.
    /// `style` supplies chrome colors and `quality` the DPI multiplier, both read at
    /// paint time (see [`PdfStyleFn`] / [`PdfQualityFn`]). Call inside
    /// `cx.new(|cx| PdfView::new(path, style, quality, cx))`.
    pub fn new(
        path: PathBuf,
        style: PdfStyleFn,
        quality: PdfQualityFn,
        cx: &mut Context<Self>,
    ) -> Self {
        let load_path = path.clone();
        cx.spawn(async move |this, cx| {
            // Read the file off-thread, keep the bytes (so an encrypted PDF can be
            // retried with a password without re-reading), then parse + measure.
            let loaded = cx
                .background_executor()
                .spawn(async move {
                    let bytes = Arc::new(match LECTURE.get() {
                        Some(lire) => lire(&load_path)?,
                        None => std::fs::read(&load_path).map_err(|e| format!("Le fichier n'a pas pu être lu ({e})."))?,
                    });
                    Ok::<_, String>((bytes.clone(), prepare(bytes, "")))
                })
                .await;
            let (bytes, prepared) = match loaded {
                Ok(x) => x,
                Err(e) => {
                    log::error!("read pdf: {e}");
                    let _ = this.update(cx, |this, cx| {
                        this.fail_load(e, cx);
                    });
                    return;
                }
            };
            let _ = this.update(cx, |this, cx| {
                this.bytes = Some(bytes);
                match prepared {
                    Ok(p) => this.install_document(p, cx),
                    // Encrypted: hold for the host to prompt + call `unlock`.
                    Err(LoadError::Locked) => {
                        this.locked = true;
                        this.protege = true;
                        cx.emit(PdfEvent::LockChanged);
                        cx.notify();
                    }
                    Err(LoadError::Other(e)) => {
                        log::error!("parse pdf: {e}");
                        this.fail_load(format!("Ce fichier est abîmé ou n'est pas un PDF ({e})."), cx);
                    }
                }
            });
        })
        .detach();

        let last_quality = quality().clamp(MIN_QUALITY, MAX_QUALITY);
        Self {
            path,
            style,
            quality,
            pdf: None,
            bytes: None,
            locked: false,
            protege: false,
            unlock_failed: false,
            load_error: None,
            on_open_external: None,
            dims: Vec::new(),
            pages: Vec::new(),
            scroll: ScrollHandle::new(),
            posees: Default::default(),
            scrollbar_drag: None,
            fit: None,
            fit_viewport: (0.0, 0.0),
            zoom: 1.0,
            last_quality,
            generation: 0,
            pending_drops: Vec::new(),
            inflight: 0,
            fenetre_rendu: Arc::new(std::sync::atomic::AtomicU64::new(0)),
            suspendu: false,
            couleur_coin: [255, 255, 255],
            nom_doc: String::new(),
            rotation: 0,
            filtre: 0,
            mise_en_page: 0,
            dernier_cran: None,
            hist: Vec::new(),
            futur: Vec::new(),
            nav_simple: false,
            signets: Vec::new(),
            toc_relayout: 0,
            toc_anim: None,
            zoom_anime: None,
            hote: false,
            pose: false,
            regen: 0,
            cible_y: None,
            anim_t: None,
            anim_pos: None,
            saut: None,
            saut_pos: None,
            direct: false,
            dernier_y: 0.0,
            dernier_t: None,
            rapide_t: None,
            relance: false,
            page_input: None,
            focus: cx.focus_handle(),
            outline: Vec::new(),
            toc_open: false,
            show_header: true,
            auto_toc: false,
            auto_toc_fait: false,
            derniere_touche: None,
            links: Vec::new(),
            zones: Vec::new(),
            editeur: None,
            traces: Vec::new(),
            editeur_trace: None,
            dessin: None,
            dernier_pointeur: (0, 0.0, 0.0),
            #[cfg(feature = "forms")]
            form_fields: Vec::new(),
            #[cfg(feature = "markup")]
            highlights: Vec::new(),
            #[cfg(feature = "markup")]
            page_text: std::collections::HashMap::new(),
            #[cfg(feature = "markup")]
            on_highlight: None,
            on_survol: None,
            #[cfg(feature = "markup")]
            selecting: false,
            #[cfg(feature = "markup")]
            text_sel: None,
            #[cfg(feature = "markup")]
            area_mode: false,
            #[cfg(feature = "markup")]
            on_create_area: None,
            #[cfg(feature = "markup")]
            sel_drag: None,
            #[cfg(feature = "markup")]
            on_create: None,
            #[cfg(feature = "markup")]
            palette: Vec::new(),
            #[cfg(feature = "markup")]
            active_color: 0,
            #[cfg(feature = "markup")]
            palette_open: false,
            #[cfg(feature = "markup")]
            flash: None,
            #[cfg(feature = "markup")]
            flash_gen: 0,
            #[cfg(feature = "markup")]
            pending_reveal: None,
            #[cfg(feature = "search")]
            search_open: false,
            #[cfg(feature = "search")]
            search_query: String::new(),
            #[cfg(feature = "search")]
            matches: Vec::new(),
            #[cfg(feature = "search")]
            current_match: None,
        }
    }

    /// Store a freshly parsed document + its measurements and clear the lock — the
    /// shared tail of the initial load, a successful [`PdfView::unlock`], and
    /// [`PdfView::replace_bytes`].
    fn install_document(&mut self, prepared: Prepared, cx: &mut Context<Self>) {
        let n = prepared.dims.len();
        self.pdf = Some(prepared.doc);
        self.dims = prepared.dims;
        self.outline = prepared.toc;
        self.links = prepared.links;
        #[cfg(feature = "forms")]
        {
            self.form_fields = prepared.fields;
        }
        // Page slots: on the initial load, empty ones (the next render's
        // `ensure_window` rasterizes the visible window). On a replace_bytes
        // reload, KEEP the old bitmaps and bump the generation instead — the
        // stale page paints until its crisp replacement lands, the same
        // no-blanking swap zoom and quality changes use (blanking every slot
        // flashed the whole viewer black on each form-field write).
        if self.pages.len() == n {
            self.generation += 1;
            for slot in &mut self.pages {
                slot.loading = false;
            }
        } else {
            for slot in std::mem::replace(&mut self.pages, vec![Slot::default(); n]) {
                if let Some(arc) = slot.image {
                    self.pending_drops.push(arc);
                }
            }
        }
        // Stale text layers would locate highlights against the old bytes.
        #[cfg(feature = "markup")]
        self.page_text.clear();
        self.locked = false;
        self.unlock_failed = false;
        cx.emit(PdfEvent::LockChanged);
        cx.notify();
        // A note→PDF jump that arrived before the document loaded: apply it now.
        #[cfg(feature = "markup")]
        if let Some(p) = self.pending_reveal.take() {
            self.reveal_highlight(p, cx);
        }
    }

    /// A field's window-space bounds right now, from its page-normalized rect
    /// — the inverse of `point_to_page`'s mapping (`bounds_for_item` is in the
    /// scroll element's unscrolled frame; y shifts by the scroll offset).
    /// `None` before the page has laid out. (`forms` feature.)
    #[cfg(feature = "forms")]
    fn field_screen_bounds(
        &self,
        page: usize,
        nrect: (f32, f32, f32, f32),
    ) -> Option<Bounds<Pixels>> {
        let cb = self.cadre_rangee(page)?;
        let (nx, ny, nw, nh) = nrect;
        let w = f32::from(cb.size.width);
        let h = f32::from(cb.size.height);
        if w <= 0.0 || h <= 0.0 {
            return None;
        }
        Some(Bounds::new(
            point(
                cb.origin.x + px(nx * w),
                cb.origin.y + self.scroll.offset().y + px(ny * h),
            ),
            gpui::size(px(nw * w), px(nh * h)),
        ))
    }

    /// The document's form fields, as enumerated at load — for a host driving
    /// field-to-field navigation (Tab order is the enumeration order: page,
    /// then document order). (`forms` feature.)
    #[cfg(feature = "forms")]
    pub fn form_fields(&self) -> &[FormField] {
        &self.form_fields
    }

    /// Scroll so `field`'s widget is comfortably on-screen, then return its
    /// fresh window-space bounds — what a host needs to seat an input on a
    /// field reached by Tab rather than by click. `None` before layout.
    /// (`forms` feature.)
    #[cfg(feature = "forms")]
    pub fn reveal_field(
        &mut self,
        field: &FormField,
        cx: &mut Context<Self>,
    ) -> Option<Bounds<Pixels>> {
        let (pw, ph) = *self.dims.get(field.page)?;
        if pw <= 0.0 || ph <= 0.0 {
            return None;
        }
        let (x0, y0, x1, y1) = field.rect;
        let nrect = (x0 / pw, 1.0 - y1 / ph, (x1 - x0) / pw, (y1 - y0) / ph);
        let cb = self.cadre_rangee(field.page)?;
        let vp = self.scroll.bounds();
        // Window-space y of the field at the current offset (bounds_for_item is
        // the unscrolled frame; window y = frame y + offset — see point_to_page).
        let field_top = f32::from(cb.origin.y) + nrect.1 * f32::from(cb.size.height);
        let field_h = nrect.3 * f32::from(cb.size.height);
        let off = f32::from(self.scroll.offset().y);
        let (vp_top, vp_bot) = (
            f32::from(vp.origin.y),
            f32::from(vp.origin.y) + f32::from(vp.size.height),
        );
        const MARGIN: f32 = 56.0;
        let win_y = field_top + off;
        let mut new_off = off;
        if win_y < vp_top + MARGIN {
            new_off = vp_top + MARGIN - field_top;
        } else if win_y + field_h > vp_bot - MARGIN {
            new_off = vp_bot - MARGIN - field_h - field_top;
        }
        let max = f32::from(self.scroll.max_offset().y);
        let new_off = new_off.clamp(-max.max(0.0), 0.0);
        if (new_off - off).abs() > 0.5 {
            self.scroll
                .set_offset(point(self.scroll.offset().x, px(new_off)));
            cx.notify();
        }
        self.field_screen_bounds(field.page, nrect)
    }

    /// Swap in a new version of the document — e.g. after a form-field write
    /// rewrote the file — keeping the scroll position, zoom, and view state.
    /// Re-parses off-thread; pages re-render as they come back on screen.
    pub fn replace_bytes(&mut self, bytes: Vec<u8>, cx: &mut Context<Self>) {
        let bytes = Arc::new(bytes);
        self.bytes = Some(bytes.clone());
        cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move { prepare(bytes, "") })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(p) => this.install_document(p, cx),
                Err(e) => log::error!("replace pdf bytes: {e:?}"),
            });
        })
        .detach();
    }

    /// Whether the PDF is encrypted and awaiting a password — the host should show a
    /// prompt and call [`PdfView::unlock`] rather than rendering the viewer.
    pub fn is_locked(&self) -> bool {
        self.locked
    }

    pub fn est_protege(&self) -> bool { self.protege }
    pub fn set_traces(&mut self, t: Vec<Trace>, cx: &mut Context<Self>) { self.traces = t; cx.notify(); }
    pub fn set_editeur_trace(&mut self, e: Option<(u64, gpui::AnyView)>, cx: &mut Context<Self>) { self.editeur_trace = e; cx.notify(); }
    pub fn set_dessin(&mut self, d: Option<bool>, cx: &mut Context<Self>) { self.dessin = d; self.sel_drag = None; self.text_sel = None; cx.notify(); }
    /// Taille d'une page (points) sans la rotation choisie dans Yorg.
    pub fn taille_origine(&self, i: usize) -> (f32, f32) {
        let (l, h) = self.taille_page(i);
        if self.rotation % 2 == 1 { (h, l) } else { (l, h) }
    }
    fn pointer(&mut self, pos: gpui::Point<gpui::Pixels>, phase: u8, cx: &mut Context<Self>) {
        if let Some((p, n)) = self.point_to_page(pos) { self.dernier_pointeur = (p, n.x, n.y); }
        else if phase == 0 { return; }
        let (p, x, y) = self.dernier_pointeur;
        cx.emit(PdfEvent::Pointeur(p, x, y, phase));
    }
    /// Ajout lecteur-pdf : ou en est la lecture, en pages (3.5 : milieu de la quatrieme page).
    pub fn position(&self) -> f32 {
        if self.dims.is_empty() { return 0.0; }
        self.activer();
        let (pw, y) = (self.page_width(), f32::from(-self.scroll.offset().y));
        let i = current_page(&self.dims, pw, y);
        i as f32 + ((y - page_top_y(&self.dims, pw, i)) / display_height(self.dims[i], pw).max(1.0)).clamp(-0.05, 1.0)
    }
    pub fn aller_position(&mut self, p: f32, cx: &mut Context<Self>) {
        if self.dims.is_empty() { return; }
        self.activer();
        let (pw, i) = (self.page_width(), (p.max(0.0) as usize).min(self.dims.len() - 1));
        let y = page_top_y(&self.dims, pw, i) + (p - i as f32) * display_height(self.dims[i], pw);
        let max = f32::from(self.scroll.max_offset().y).max(0.0);
        self.arreter_defilement();
        self.scroll.set_offset(point(self.scroll.offset().x, px(-y.clamp(0.0, max))));
        cx.notify();
    }
    /// Ajout lecteur-pdf : pas de surlignage ni de commentaire depuis cette vue.
    pub fn set_lecture_seule(&mut self) { self.on_create = None; self.on_highlight = None; self.on_survol = None; }
    pub fn set_zones(&mut self, zones: Vec<Zone>, cx: &mut Context<Self>) { self.zones = zones; cx.notify(); }
    /// Pose une vue dans une zone ; elle suit la page, le zoom et la rotation.
    pub fn set_editeur(&mut self, e: Option<(usize, gpui::AnyView)>, cx: &mut Context<Self>) { self.editeur = e; cx.notify(); }

    /// Whether the most recent [`PdfView::unlock`] used a wrong password.
    pub fn unlock_failed(&self) -> bool {
        self.unlock_failed
    }

    /// Retry an encrypted PDF (see [`PdfView::is_locked`]) with `password`, reusing
    /// the bytes already read. Success renders the viewer; a wrong password sets
    /// [`PdfView::unlock_failed`] and leaves it locked. Emits [`PdfEvent::LockChanged`]
    /// either way so a host's password prompt can react.
    pub fn unlock(&mut self, password: String, cx: &mut Context<Self>) {
        let Some(bytes) = self.bytes.clone() else {
            return;
        };
        self.unlock_failed = false;
        cx.spawn(async move |this, cx| {
            let prepared = cx
                .background_executor()
                .spawn(async move { prepare(bytes, &password) })
                .await;
            let _ = this.update(cx, |this, cx| match prepared {
                Ok(p) => this.install_document(p, cx),
                Err(LoadError::Locked) => {
                    this.unlock_failed = true;
                    cx.emit(PdfEvent::LockChanged);
                    cx.notify();
                }
                Err(LoadError::Other(e)) => {
                    // Not a wrong password — e.g. an unsupported encryption
                    // handler discovered at unlock time. Terminal: swap the
                    // prompt for the error pane.
                    log::error!("unlock pdf: {e}");
                    this.locked = false;
                    this.fail_load(format!("Ce fichier est abîmé ou n'est pas un PDF ({e})."), cx);
                    cx.emit(PdfEvent::LockChanged);
                }
            });
        })
        .detach();
    }

    /// Record a terminal load failure (the message renders in the viewer) and
    /// tell the host.
    fn fail_load(&mut self, msg: String, cx: &mut Context<Self>) {
        self.load_error = Some(msg.into());
        cx.emit(PdfEvent::LoadFailed);
        cx.notify();
    }

    /// Ajout lecteur-pdf : nom du document, pour « copier avec la reference ».
    pub fn set_nom_document(&mut self, nom: String) {
        self.nom_doc = nom;
    }

    /// Ajout lecteur-pdf : couleurs de surlignage proposees dans la barre de selection.
    pub const COULEURS_SURLIGNAGE: [(&'static str, u32); 4] =
        [("jaune", 0xf5c518), ("vert", 0x4caf50), ("bleu", 0x3a85f7), ("rose", 0xec4899)];

    /// Ajout lecteur-pdf : texte de la selection en cours (page, texte).
    fn texte_selection(&self) -> Option<(usize, String)> {
        let (pg, a, b) = self.text_sel?;
        match self.page_text.get(&pg) {
            Some(TextSlot::Ready(pt)) => pt.selected_text(a, b).map(|t| (pg, t)),
            _ => None,
        }
    }

    fn fin_selection(&mut self, cx: &mut Context<Self>) {
        self.text_sel = None;
        cx.notify();
    }

    /// Ajout lecteur-pdf : barre d'actions qui apparait d'elle-meme apres une selection.
    fn barre_selection(&self, style: PdfStyle, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let bouton = |id: &'static str, icone: &'static str, bulle: &'static str| {
            div()
                .id(id)
                .flex().items_center().justify_center().size(px(30.0)).rounded(px(7.0)).cursor_pointer()
                .hover(|s| s.bg(style.placeholder_bg))
                .child(gpui::svg().path(icone).size(px(18.0)).text_color(style.header_fg))
                .tooltip(self.tip(bulle))
        };
        let mut barre = div()
            .id("barre-selection")
            .flex().items_center().gap(px(2.0)).p(px(4.0))
            .rounded(px(10.0)).bg(solid(style.surface)).border_1().border_color(style.border).shadow_lg()
            // Les clics sur la barre ne relancent pas une selection.
            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(bouton("sel-copier", "i/copier.svg", "Copier (Ctrl+C)").on_click(cx.listener(|this, _, _, cx| {
                if let Some((_, t)) = this.texte_selection() {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(t));
                }
                this.fin_selection(cx);
            })))
            .child(bouton("sel-citer", "i/citation.svg", "Copier avec la référence").on_click(cx.listener(|this, _, _, cx| {
                if let Some((pg, t)) = this.texte_selection() {
                    let nom = if this.nom_doc.is_empty() { String::from("document") } else { this.nom_doc.clone() };
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(format!("« {} » ({}, p. {})", t.trim(), nom, pg + 1)));
                }
                this.fin_selection(cx);
            })))
            .child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(style.border));
        for (k, (nom, c)) in Self::COULEURS_SURLIGNAGE.iter().enumerate().filter(|_| self.on_create.is_some()) {
            let couleur: Hsla = gpui::rgb(*c).into();
            let label: SharedString = (*nom).into();
            barre = barre.child(
                div()
                    .id(("sel-couleur", k))
                    .size(px(30.0)).flex().items_center().justify_center().rounded(px(7.0)).cursor_pointer()
                    .hover(|s| s.bg(style.placeholder_bg))
                    .child(div().size(px(14.0)).rounded_full().bg(couleur))
                    .tooltip(self.tip("Surligner"))
                    .on_click(cx.listener(move |this, _, window, cx| {
                        if let Some((pg, a, b)) = this.text_sel
                            && let Some(TextSlot::Ready(pt)) = this.page_text.get(&pg)
                            && let Some(sel) = pt.select(a, b)
                            && let Some(cb) = this.on_create.clone()
                        {
                            cb(pg, sel.quote, sel.occurrence, label.clone(), window, cx);
                        }
                        this.fin_selection(cx);
                    })),
            );
        }
        barre
            .child(bouton("sel-commenter", "i/commentaire.svg", "Commenter").on_click(cx.listener(|this, _, window, cx| {
                if let Some((pg, a, b)) = this.text_sel
                    && let Some(TextSlot::Ready(pt)) = this.page_text.get(&pg)
                    && let Some(sel) = pt.select(a, b)
                    && let Some(cb) = this.on_create.clone()
                {
                    cb(pg, sel.quote, sel.occurrence, "+jaune".into(), window, cx);
                }
                this.fin_selection(cx);
            })))
            .child(div().w(px(1.0)).h(px(18.0)).mx(px(3.0)).bg(style.border))
            .child(bouton("sel-chercher", "i/recherche.svg", "Rechercher dans le document").on_click(cx.listener(|this, _, _, cx| {
                if let Some((_, t)) = this.texte_selection() {
                    let q: String = t.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(80).collect();
                    this.text_sel = None;
                    this.search_query = q;
                    this.search_open = true;
                    this.on_search_query_changed(cx);
                    cx.notify();
                }
            })))
            .child(bouton("sel-web", "i/web.svg", "Chercher sur le web").on_click(cx.listener(|this, _, _, cx| {
                if let Some((_, t)) = this.texte_selection() {
                    cx.open_url(&format!("https://www.google.com/search?q={}", encoder_url(&t)));
                }
                this.fin_selection(cx);
            })))
            .child(bouton("sel-traduire", "i/traduire.svg", "Traduire en français").on_click(cx.listener(|this, _, _, cx| {
                if let Some((_, t)) = this.texte_selection() {
                    cx.open_url(&format!("https://translate.google.com/?sl=auto&tl=fr&op=translate&text={}", encoder_url(&t)));
                }
                this.fin_selection(cx);
            })))
    }
    /// Ajout lecteur-pdf : le document peut etre montre sans clignotement (premiere page
    /// visible dessinee), ou il ne le sera jamais (erreur, mot de passe).
    pub fn pret_a_afficher(&self) -> bool {
        self.load_error.is_some()
            || self.locked
            || (self.is_loaded() && self.pages.iter().any(|s| s.image.is_some()))
    }

    /// The terminal read/parse failure shown in place of the viewer, if any.
    pub fn load_error(&self) -> Option<&SharedString> {
        self.load_error.as_ref()
    }

    /// Set the handler behind the failure pane's "Open in system viewer"
    /// button — a graceful hand-off for files hayro can't parse (unsupported
    /// encryption handlers, exotic features). Without one, the pane shows
    /// only the error text.
    pub fn set_on_open_external(&mut self, f: OpenExternalFn) {
        self.on_open_external = Some(f);
    }

    /// Set the highlights to draw — the host derives these from its own store (e.g.
    /// the markdown blocks that link this PDF). Pages with highlights extract their
    /// text layer lazily as they scroll into view, then each quote is located and
    /// boxed. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_highlights(&mut self, highlights: Vec<Highlight>, cx: &mut Context<Self>) {
        self.highlights = highlights;
        cx.notify();
    }

    /// Set the handler invoked with a highlight's `id` when it's clicked (e.g. to jump
    /// to the source note). (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_survol(&mut self, f: HighlightHoverFn) { self.on_survol = Some(f); }
    pub fn set_on_highlight(&mut self, handler: HighlightClickFn) {
        self.on_highlight = Some(handler);
    }

    /// Set the handler invoked when a drag-selection finishes. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_create_highlight(&mut self, handler: CreateHighlightFn) {
        self.on_create = Some(handler);
    }

    /// Toggle "highlight mode": when on, dragging over text selects it and fires the
    /// create handler instead of doing nothing. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn toggle_select_mode(&mut self, cx: &mut Context<Self>) {
        self.selecting = !self.selecting;
        self.area_mode = false;
        self.sel_drag = None;
        // Turning highlight mode on pops the color picker down; off hides it.
        self.palette_open = self.selecting && !self.palette.is_empty();
        cx.notify();
    }

    /// Toggle "area mode": like highlight mode, but a drag marks a page *region*
    /// (an image/figure box) instead of selecting text, firing [`CreateAreaFn`]
    /// on release. Turning it on turns text-highlight mode's selection off (they
    /// share the pen state); turning either mode off clears the other.
    /// (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn toggle_area_mode(&mut self, cx: &mut Context<Self>) {
        if self.selecting && self.area_mode {
            self.selecting = false;
            self.area_mode = false;
        } else {
            self.selecting = true;
            self.area_mode = true;
        }
        self.sel_drag = None;
        self.palette_open = self.selecting && !self.palette.is_empty();
        cx.notify();
    }

    /// Set the handler invoked when an area (box) drag finishes. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn set_on_create_area(&mut self, f: CreateAreaFn, _cx: &mut Context<Self>) {
        self.on_create_area = Some(f);
    }

    /// Set the highlight colors the picker offers, as `(label, fill)` pairs. The label
    /// is opaque to the viewer — it's echoed back via [`CreateHighlightFn`] so the host
    /// can store it (and map it back to a fill for [`set_highlights`]). (`markup`.)
    #[cfg(feature = "markup")]
    pub fn set_highlight_palette(
        &mut self,
        palette: Vec<(SharedString, Hsla)>,
        cx: &mut Context<Self>,
    ) {
        self.palette = palette;
        if self.active_color >= self.palette.len() {
            self.active_color = 0;
        }
        cx.notify();
    }

    /// The fill of the currently-selected palette color (default yellow if unset).
    #[cfg(feature = "markup")]
    fn active_color_hsla(&self) -> Hsla {
        self.palette
            .get(self.active_color)
            .map(|(_, c)| *c)
            .unwrap_or_else(|| hsla(0.14, 0.95, 0.55, 1.0))
    }

    /// The label of the currently-selected palette color (empty if unset).
    #[cfg(feature = "markup")]
    fn active_color_name(&self) -> SharedString {
        self.palette
            .get(self.active_color)
            .map(|(n, _)| n.clone())
            .unwrap_or_default()
    }

    /// Jump to a highlight from its note: scroll `page` into view (bringing its first
    /// highlight near the top when that page's text is already extracted) and briefly
    /// flash the page's highlights so the eye finds them. (`markup` feature.)
    #[cfg(feature = "markup")]
    pub fn reveal_highlight(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            // The document is still loading; apply the jump once it's measured.
            self.pending_reveal = Some(page);
            return;
        }
        let page = page.min(self.dims.len() - 1);
        let pw = self.page_width();
        // Default to the page top (like `go_to_page`); if the text is ready, scroll so
        // the first highlight on the page sits just below the viewport top.
        let mut y = if page == 0 {
            0.0
        } else {
            page_top_y(&self.dims, pw, page)
        };
        if let Some(TextSlot::Ready(pt)) = self.page_text.get(&page)
            && let Some(h) = self.highlights.iter().find(|h| h.page == page)
            && let Some(r) = pt.locate(&h.quote, h.occurrence).first()
        {
            let disp_h = display_height(self.dims[page], pw);
            y = (page_top_y(&self.dims, pw, page) + r.y * disp_h - 48.0).max(0.0);
        }
        self.glisser_vers(y, cx);
        // Flash, then clear after a beat (unless a newer reveal supersedes this one).
        self.flash = Some(page);
        self.flash_gen = self.flash_gen.wrapping_add(1);
        let token = self.flash_gen;
        cx.spawn(async move |this, cx| {
            cx.background_executor()
                .timer(std::time::Duration::from_millis(1200))
                .await;
            let _ = this.update(cx, |this, cx| {
                if this.flash_gen == token {
                    this.flash = None;
                    cx.notify();
                }
            });
        })
        .detach();
        cx.notify();
    }

    // ───────────────────────────── Find-in-PDF (search) ─────────────────────────────

    /// Toggle the find bar. On open, extract every page's text (off-thread, cached)
    /// and compute matches; on close, drop them. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn toggle_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = !self.search_open;
        if self.search_open {
            self.ensure_all_text(cx);
            self.recompute_matches(true, cx);
            if let Some(i) = self.current_match {
                self.goto_match(i, cx);
            }
        } else {
            self.matches.clear();
            self.current_match = None;
        }
        cx.notify();
    }

    /// Close the find bar and clear matches. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn close_search(&mut self, cx: &mut Context<Self>) {
        self.search_open = false;
        self.matches.clear();
        self.current_match = None;
        // Ajout lecteur-pdf : on oublie le texte extrait pour rendre la memoire.
        self.page_text.retain(|_, s| matches!(s, TextSlot::Loading));
        cx.notify();
    }

    /// Re-run the search after the query changed: recompute matches and jump to the
    /// first one. (`search` feature.)
    #[cfg(feature = "search")]
    fn on_search_query_changed(&mut self, cx: &mut Context<Self>) {
        self.ensure_all_text(cx);
        self.recompute_matches(true, cx);
        if let Some(i) = self.current_match {
            self.goto_match(i, cx);
        }
    }

    /// Kick off text extraction for every page (idempotent, cached), so a search sees
    /// pages that were never scrolled into view. (`search` feature.)
    #[cfg(feature = "search")]
    fn ensure_all_text(&mut self, cx: &mut Context<Self>) {
        for p in 0..self.dims.len() {
            self.ensure_page_text(p, cx);
        }
    }

    /// Rebuild the match list from every page whose text is ready. With
    /// `reset_current`, focus the first match; otherwise keep the focused match (by
    /// page + position) across the rebuild, so a mid-sweep refresh doesn't jump. (`search`.)
    #[cfg(feature = "search")]
    fn recompute_matches(&mut self, reset_current: bool, cx: &mut Context<Self>) {
        let prev = if reset_current {
            None
        } else {
            self.current_match
                .and_then(|i| self.matches.get(i))
                .map(|m| (m.page, m.rects.first().map(|r| r.y).unwrap_or(0.0)))
        };
        self.matches.clear();
        let q = self.search_query.trim().to_string();
        if !q.is_empty() {
            for page in 0..self.dims.len() {
                if let Some(TextSlot::Ready(pt)) = self.page_text.get(&page) {
                    for rects in pt.find_matches(&q) {
                        if !rects.is_empty() {
                            self.matches.push(SearchMatch { page, rects });
                        }
                    }
                }
            }
        }
        self.current_match = if self.matches.is_empty() {
            None
        } else if let Some((pg, y)) = prev {
            self.matches
                .iter()
                .enumerate()
                .filter(|(_, m)| m.page == pg)
                .min_by(|(_, a), (_, b)| {
                    let da = (a.rects.first().map(|r| r.y).unwrap_or(0.0) - y).abs();
                    let db = (b.rects.first().map(|r| r.y).unwrap_or(0.0) - y).abs();
                    da.partial_cmp(&db).unwrap_or(std::cmp::Ordering::Equal)
                })
                .map(|(i, _)| i)
                .or(Some(0))
        } else {
            // Fresh query: start from the page the user is on, not the document top.
            self.match_from_viewport()
        };
        cx.notify();
    }

    /// The index of the first match at or below the current viewport top, so opening
    /// the find bar (or editing the query) starts from the page being read rather than
    /// the start of the document. Wraps to the first match if none are below. Matches
    /// are in reading order, so the first one past the fold is just `position`. (`search`.)
    #[cfg(feature = "search")]
    fn match_from_viewport(&self) -> Option<usize> {
        if self.matches.is_empty() {
            return None;
        }
        let pw = self.page_width();
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let idx = self.matches.iter().position(|m| {
            let ry = m.rects.first().map(|r| r.y).unwrap_or(0.0);
            page_top_y(&self.dims, pw, m.page) + ry * display_height(self.dims[m.page], pw)
                >= scroll_y
        });
        Some(idx.unwrap_or(0))
    }

    /// Focus the next match (wrapping) and scroll to it. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn next_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Focus the previous match (wrapping) and scroll to it. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn prev_match(&mut self, cx: &mut Context<Self>) {
        if self.matches.is_empty() {
            return;
        }
        let n = self.matches.len();
        let i = self.current_match.map_or(0, |c| (c + n - 1) % n);
        self.current_match = Some(i);
        self.goto_match(i, cx);
    }

    /// Bring match `idx` into view — but only scroll if it isn't already comfortably
    /// visible, so starting a search on the page you're reading doesn't yank it around.
    /// When it does scroll, the match lands a little below the viewport top. (`search`.)
    #[cfg(feature = "search")]
    fn goto_match(&mut self, idx: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        let Some(m) = self.matches.get(idx) else {
            return;
        };
        let page = m.page.min(self.dims.len() - 1);
        let ry = m.rects.first().map(|r| r.y).unwrap_or(0.0);
        let rh = m.rects.first().map(|r| r.h).unwrap_or(0.0);
        let pw = self.page_width();
        let disp_h = display_height(self.dims[page], pw);
        let top = page_top_y(&self.dims, pw, page) + ry * disp_h;
        let bottom = top + rh * disp_h;
        let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
        let viewport_h = f32::from(self.scroll.bounds().size.height).max(1.0);
        if top < scroll_y + 8.0 || bottom > scroll_y + viewport_h - 8.0 {
            let y = (top - 80.0).max(0.0);
            self.glisser_vers(y, cx);
        }
        cx.notify();
    }

    /// Map a window-space point to the page it's over and normalized page coords.
    ///
    /// Uses gpui's *actual* per-page laid-out bounds (`bounds_for_item`) rather than
    /// re-summing `display_height`. That sum drifts from gpui's pixel-snapped layout
    /// (~0.18px per Letter page), which by ~page 150 of a long PDF lands the highlight a
    /// couple of text rows off the cursor. `bounds_for_item` is in the scroll element's
    /// unscrolled frame, so the cursor is shifted by the scroll offset to match.
    /// (`markup` feature.)
    #[cfg(feature = "markup")]
    fn point_to_page(&self, pos: gpui::Point<gpui::Pixels>) -> Option<(usize, NormPoint)> {
        self.point_vers_page(pos).map(|(i, p)| (i, detourner_point(p, self.rotation)))
    }

    #[cfg(feature = "markup")]
    fn point_vers_page(&self, pos: gpui::Point<gpui::Pixels>) -> Option<(usize, NormPoint)> {
        self.activer();
        let probe = f32::from(pos.y) - f32::from(self.scroll.offset().y);
        if en_rangees() {
            let pw = self.page_width();
            let x = f32::from(pos.x);
            let (premiere, derniere) = self.posees.get();
            for r in premiere..=derniere.min(nb_rangees(self.dims.len()).saturating_sub(1)) {
                let Some(cb) = self.cadre_rangee(r) else { continue };
                let centre = (hauteur_rangee(&self.dims, pw, r) - hauteur_pages(&self.dims, pw, r)) / 2.0;
                let top = f32::from(cb.origin.y) + centre;
                let (a, b) = pages_de(r, self.dims.len());
                for (k, i) in [a, b].into_iter().enumerate() {
                    let Some(i) = i else { continue };
                    let h = display_height(self.dims[i], pw);
                    let left = f32::from(cb.origin.x) + k as f32 * (pw + ecart_pages());
                    if probe >= top && probe < top + h && x >= left && x < left + pw {
                        return Some((i, NormPoint {
                            x: ((x - left) / pw).clamp(0.0, 1.0),
                            y: ((probe - top) / h).clamp(0.0, 1.0),
                        }));
                    }
                }
            }
            return None;
        }
        let (premiere, derniere) = self.posees.get();
        for i in premiere..=derniere.min(self.dims.len().saturating_sub(1)) {
            let Some(cb) = self.cadre_rangee(i) else {
                continue;
            };
            let top = f32::from(cb.origin.y);
            let h = f32::from(cb.size.height);
            if h > 0.0 && probe >= top && probe < top + h {
                let left = f32::from(cb.origin.x);
                let w = f32::from(cb.size.width).max(1.0);
                return Some((
                    i,
                    NormPoint {
                        x: ((f32::from(pos.x) - left) / w).clamp(0.0, 1.0),
                        y: ((probe - top) / h).clamp(0.0, 1.0),
                    },
                ));
            }
        }
        None
    }

    /// Extract `page`'s text layer off-thread (cached), so its highlights can be
    /// located on the next frame. (`markup` feature.)
    #[cfg(feature = "markup")]
    fn ensure_page_text(&mut self, page: usize, cx: &mut Context<Self>) {
        if self.page_text.contains_key(&page) {
            return;
        }
        let Some(pdf) = self.pdf.clone() else {
            return;
        };
        self.page_text.insert(page, TextSlot::Loading);
        cx.spawn(async move |this, cx| {
            let extracted = cx
                .background_executor()
                .spawn(async move { extract_page_text(&pdf, page) })
                .await;
            let _ = this.update(cx, |this, cx| {
                this.page_text.insert(
                    page,
                    match extracted {
                        Some(pt) => TextSlot::Ready(pt),
                        None => TextSlot::Failed,
                    },
                );
                cx.notify();
                // If a search is running and this was the last page to extract, fold in
                // its matches (keeping the focused one). Doing it once at the end keeps
                // the whole-document sweep from re-searching on every page.
                #[cfg(feature = "search")]
                if this.search_open
                    && !this.search_query.trim().is_empty()
                    && !this
                        .page_text
                        .values()
                        .any(|s| matches!(s, TextSlot::Loading))
                {
                    this.recompute_matches(false, cx);
                }
            });
        })
        .detach();
    }

    /// Free every rasterized page — CPU pixel buffer (by dropping the `Arc`s) *and*
    /// the GPU atlas texture. gpui caches one atlas texture per `RenderImage` on
    /// paint and only frees it via `drop_image`; a raw `ImageSource::Render` is never
    /// auto-evicted, so call this before dropping the view or the textures leak.
    pub fn release(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in std::mem::take(&mut self.pages) {
            if let Some(arc) = slot.image {
                cx.drop_image(arc, Some(window));
            }
        }
    }

    /// Free the viewer's GPU textures but **keep** its rendered page bitmaps —
    /// for a host moving this view to a different window (e.g. a tab drag). The
    /// old window's textures are released now; the kept bitmaps re-upload
    /// wherever the view next paints, so its pages appear there immediately,
    /// with scroll, zoom, and (for an encrypted file) the unlocked state intact.
    pub fn detach_textures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in &self.pages {
            if let Some(arc) = &slot.image {
                cx.drop_image(arc.clone(), Some(window));
            }
        }
    }

    /// Set the zoom factor (clamped), keeping the current page in view. Visible pages
    /// re-render crisp at the new scale; their current bitmaps stay on screen
    /// (rescaled) until the fresh ones land, so nothing blanks.
    pub fn set_zoom(&mut self, zoom: f32, cx: &mut Context<Self>) {
        // A manual zoom takes over from any active fit mode.
        self.fit = None;
        self.zoomer(zoom, None, cx);
    }

    /// Ajout lecteur-pdf : ce qui se trouve sous le point `vue` (milieu de la vue par defaut ;
    /// le haut quand on est tout en haut du document, pour ne pas en cacher le debut).
    fn ancrer(&self, vue: Option<(f32, f32)>) -> Ancre {
        self.activer();
        let (off, vp) = (self.scroll.offset(), self.scroll.bounds().size);
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        let (ox, oy) = (-f32::from(off.x), -f32::from(off.y));
        let (mut vx, vy) = vue.unwrap_or((vw / 2.0, if oy < 2.0 { 0.0 } else { vh / 2.0 }));
        let pw = self.page_width();
        let y = oy + vy;
        let page = current_page(&self.dims, pw, y);
        let h = self.dims.get(page).map(|d| display_height(*d, pw)).unwrap_or(1.0).max(1.0);
        let dy = y - page_top_y(&self.dims, pw, page);
        let fy = (dy / h).clamp(0.0, 1.0);
        let large = largeur_rangee(pw) + PAGE_GAP * 2.0;
        let fx = if large <= vw { vx = vw / 2.0; 0.5 } else { (ox + vx) / large };
        Ancre { vue: (vx, vy), page, fy, reste: dy - fy * h, fx }
    }

    fn poser_ancre(&mut self, a: &Ancre) {
        self.activer();
        let pw = self.page_width();
        let vw = f32::from(self.scroll.bounds().size.width);
        let h = self.dims.get(a.page).map(|d| display_height(*d, pw)).unwrap_or(1.0);
        let y = page_top_y(&self.dims, pw, a.page) + a.fy * h + a.reste - a.vue.1;
        let large = largeur_rangee(pw) + PAGE_GAP * 2.0;
        let x = if large <= vw { 0.0 } else { (a.fx * large - a.vue.0).clamp(0.0, large - vw) };
        self.scroll.set_offset(point(px(-x), px(-y.max(0.0))));
    }

    fn arreter_defilement(&mut self) {
        self.cible_y = None;
        self.anim_t = None;
        self.anim_pos = None;
        self.saut = None;
        self.saut_pos = None;
    }

    /// Ajout lecteur-pdf : zoom anime vers `zoom`, autour du point `vue` de la fenetre.
    fn zoomer(&mut self, zoom: f32, vue: Option<(f32, f32)>, cx: &mut Context<Self>) {
        let vers = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        if (vers - self.zoom_factor()).abs() < 0.001 { return; }
        if self.dims.is_empty() || f32::from(self.scroll.bounds().size.height) < 1.0 {
            self.zoom = vers;
            self.generation = self.generation.wrapping_add(1);
            cx.notify();
            return;
        }
        self.arreter_defilement();
        let ancre = self.ancrer(vue);
        self.zoom_anime = Some(ZoomAnime { de: self.zoom, vers, t0: std::time::Instant::now(), ancre });
        if !animations() {
            self.finir_zoom();
            self.poser_ancre(&ancre);
        }
        cx.notify();
    }

    fn finir_zoom(&mut self) {
        if let Some(a) = self.zoom_anime.take() {
            self.zoom = a.vers;
            self.generation = self.generation.wrapping_add(1);
        }
    }

    /// Ajout lecteur-pdf : zoom qui suit la taille de la fenetre (ajustement), image par image.
    /// Les pages affichees s'etirent, puis sont redessinees nettes quand la taille ne bouge plus.
    fn zoom_direct(&mut self, zoom: f32, cx: &mut Context<Self>) {
        let z = zoom.clamp(MIN_ZOOM, MAX_ZOOM);
        self.finir_zoom();
        if (z - self.zoom).abs() < 0.001 { return; }
        let page = self.current_page_index();
        let ancre = self.ancrer(None);
        self.zoom = z;
        if self.page_par_page() {
            self.go_to_page_direct(page, cx);
        } else if !self.dims.is_empty() {
            self.arreter_defilement();
            self.poser_ancre(&ancre);
        }
        if self.pages.iter().all(|s| s.image.is_none()) {
            self.generation = self.generation.wrapping_add(1);
        } else {
            self.regen = self.regen.wrapping_add(1);
            let n = self.regen;
            cx.spawn(async move |this, cx| {
                cx.background_executor().timer(std::time::Duration::from_millis(110)).await;
                let _ = this.update(cx, |this, cx| {
                    if this.regen == n {
                        this.generation = this.generation.wrapping_add(1);
                        cx.notify();
                    }
                });
            })
            .detach();
        }
        cx.notify();
    }

    /// Fit the page column to the viewport width. Sticky: re-fits as the
    /// viewer resizes, until a manual zoom (buttons, ⌘±/⌘0, [`set_zoom`])
    /// takes over. Toggles off if already active.
    ///
    /// [`set_zoom`]: Self::set_zoom
    pub fn fit_width(&mut self, cx: &mut Context<Self>) {
        self.toggle_fit(FitMode::Width, cx);
    }

    /// Fit the whole current page inside the viewport (both axes). Sticky
    /// like [`fit_width`](Self::fit_width); toggles off if already active.
    pub fn fit_page(&mut self, cx: &mut Context<Self>) {
        self.toggle_fit(FitMode::Page, cx);
    }

    fn toggle_fit(&mut self, mode: FitMode, cx: &mut Context<Self>) {
        self.fit = if self.fit == Some(mode) {
            None
        } else {
            Some(mode)
        };
        if let Some(z) = self.zoom_ajuste() { self.zoomer(z, None, cx); }
        cx.notify();
    }

    /// Compute + apply the zoom for the active fit mode against the current
    /// viewport. No-op before first layout (render re-applies once bounds are
    /// known) or with no fit active.
    fn apply_fit(&mut self, cx: &mut Context<Self>) {
        if let Some(z) = self.zoom_ajuste() { self.zoom_direct(z, cx); }
    }

    /// Zoom voulu par l'ajustement actif (largeur ou page entiere) pour la vue actuelle.
    fn zoom_ajuste(&mut self) -> Option<f32> {
        self.activer();
        let mode = self.fit?;
        let vp = self.scroll.bounds().size;
        let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
        if vw <= 1.0 || vh <= 1.0 {
            return None;
        }
        self.fit_viewport = (vw, vh);
        // Chrome around the page column: the overlay scrollbar plus the page
        // slots' 1px borders and a hair of breathing room.
        let avail_w = (vw - SCROLLBAR_W - 6.0).max(50.0);
        let zoom = match mode {
            FitMode::Width => {
                if deux_pages() { (avail_w - ecart_pages()) / (2.0 * PAGE_WIDTH) } else { avail_w / PAGE_WIDTH }
            }
            FitMode::Page => {
                let (pw, ph) = self
                    .dims
                    .get(self.current_page_index())
                    .copied()
                    .filter(|(w, h)| *w > 0.0 && *h > 0.0)
                    .unwrap_or((612.0, 792.0));
                let avail_h = (vh - 2.0 * PAGE_PAD_Y).max(50.0);
                let cols = if deux_pages() { 2.0 } else { 1.0 };
                (avail_h / (PAGE_WIDTH * (ph / pw))).min((avail_w - (cols - 1.0) * ecart_pages()) / (cols * PAGE_WIDTH))
            }
        };
        Some(zoom)
    }

    /// Zoom in one step.
    pub fn zoom_in(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom_factor() * ZOOM_STEP, cx);
    }

    /// Zoom out one step.
    pub fn zoom_out(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(self.zoom_factor() / ZOOM_STEP, cx);
    }

    /// Reset zoom to 100%.
    pub fn reset_zoom(&mut self, cx: &mut Context<Self>) {
        self.set_zoom(1.0, cx);
    }

    /// Scroll so page `index` (0-based, clamped) is at the top of the viewport.
    pub fn go_to_page(&mut self, index: usize, cx: &mut Context<Self>) {
        if self.dims.is_empty() {
            return;
        }
        self.finir_zoom();
        self.activer();
        let i = index.min(self.dims.len() - 1);
        // Align page `i`'s top with the viewport top so the page counter (which reads
        // the topmost visible page from the scroll offset) agrees with where we land.
        // Page 0 goes to the true document top (keeping its column padding).
        let y = if i == 0 {
            0.0
        } else if haut_vue() > 0.0 {
            haut_rangee(&self.dims, self.page_width(), rangee_de(i))
        } else {
            page_top_y(&self.dims, self.page_width(), i)
        };
        // Ajout lecteur-pdf : un saut (table des matieres, lien, aller a la page) est garde
        // dans l'historique ; Alt+Gauche y revient.
        let actuel = f32::from(-self.scroll.offset().y).max(0.0);
        if !self.nav_simple && (y - actuel).abs() > 1.0 {
            self.hist.push(actuel);
            if self.hist.len() > 60 { self.hist.remove(0); }
            self.futur.clear();
        }
        self.nav_simple = false;
        self.glisser_vers(y, cx);
    }

    /// Ajout lecteur-pdf : comme `go_to_page`, mais sans animation (reprise de lecture).
    pub fn go_to_page_direct(&mut self, index: usize, cx: &mut Context<Self>) {
        self.direct = true;
        self.nav_simple = true;
        self.go_to_page(index, cx);
    }

    /// Ajout lecteur-pdf : defilement doux de `d` px (touches, molette) ; les appuis s'ajoutent.
    fn glisser_de(&mut self, d: f32, cx: &mut Context<Self>) {
        self.finir_zoom();
        let max = f32::from(self.scroll.max_offset().y).max(0.0);
        let depart = self.cible_y.unwrap_or(f32::from(self.scroll.offset().y));
        self.saut = None;
        self.saut_pos = None;
        self.cible_y = Some((depart + d).clamp(-max, 0.0));
        cx.notify();
    }

    /// Ajout lecteur-pdf : deplacement anime vers `y` (haut de la vue, en px du document).
    /// Un long saut part d'un peu avant la cible : on ne fait pas defiler tout le document.
    fn glisser_vers(&mut self, y: f32, cx: &mut Context<Self>) {
        let max = f32::from(self.scroll.max_offset().y).max(0.0);
        let y = if max > 0.0 { y.clamp(0.0, max) } else { y.max(0.0) };
        let actuel = f32::from(-self.scroll.offset().y).max(0.0);
        self.cible_y = None;
        self.anim_t = None;
        self.anim_pos = None;
        if std::mem::take(&mut self.direct) || (y - actuel).abs() < 1.0 || max <= 0.0 {
            self.saut = None;
            self.saut_pos = None;
            self.scroll.set_offset(point(px(0.0), px(-y)));
        } else {
            let vh = f32::from(self.scroll.bounds().size.height).max(200.0);
            let d = y - actuel;
            let depart = if d.abs() > vh * 1.2 { y - d.signum() * vh * 1.2 } else { actuel };
            self.scroll.set_offset(point(px(0.0), px(-depart)));
            self.saut = Some((depart, y, std::time::Instant::now()));
            self.saut_pos = Some(depart);
        }
        cx.notify();
    }

    /// Ajout lecteur-pdf : document charge (pour les infos et la couverture).
    pub fn document(&self) -> Option<Arc<Document>> {
        self.pdf.clone()
    }

    /// Ajout lecteur-pdf : metadonnees du document.
    pub fn infos(&self) -> Option<InfosPdf> { self.pdf.as_ref().map(|d| infos_document(d)) }

    /// Ajout lecteur-pdf : revenir a l'endroit d'avant le dernier saut.
    pub fn retour(&mut self, cx: &mut Context<Self>) {
        if let Some(y) = self.hist.pop() {
            self.futur.push(f32::from(-self.scroll.offset().y).max(0.0));
            self.glisser_vers(y, cx);
        }
    }

    /// Ajout lecteur-pdf : refaire le saut annule par `retour`.
    pub fn avancer(&mut self, cx: &mut Context<Self>) {
        if let Some(y) = self.futur.pop() {
            self.hist.push(f32::from(-self.scroll.offset().y).max(0.0));
            self.glisser_vers(y, cx);
        }
    }

    pub fn peut_reculer(&self) -> bool { !self.hist.is_empty() }
    pub fn peut_avancer(&self) -> bool { !self.futur.is_empty() }

    /// Ajout lecteur-pdf : tourner les pages d'un quart de tour (sens horaire).
    pub fn tourner(&mut self, cx: &mut Context<Self>) { self.tourner_de(1, cx); }
    /// Ajout lecteur-pdf : un quart de tour dans l'autre sens.
    pub fn tourner_gauche(&mut self, cx: &mut Context<Self>) { self.tourner_de(3, cx); }
    /// `quarts` : 1 a droite, 3 a gauche (toujours impair : largeur et hauteur s'echangent).
    fn tourner_de(&mut self, quarts: u8, cx: &mut Context<Self>) {
        let page = self.current_page_index();
        self.rotation = (self.rotation + quarts) % 4;
        for slot in self.pages.iter_mut() {
            slot.image_gen = 0;
            slot.crop = None;
            self.pending_drops.extend(slot.image.take());
        }
        for d in self.dims.iter_mut() {
            *d = (d.1, d.0);
        }
        self.text_sel = None;
        self.generation = self.generation.wrapping_add(1);
        if self.fit.is_some() { self.fit_viewport = (0.0, 0.0); self.apply_fit(cx); }
        self.nav_simple = true;
        self.go_to_page(page, cx);
    }
    pub fn rotation(&self) -> u8 { self.rotation }

    /// Ajout lecteur-pdf : couleur des pages (0 normale, 1 sepia, 2 sombre, 3 chaude).
    pub fn set_filtre(&mut self, filtre: u8, cx: &mut Context<Self>) {
        if filtre != self.filtre {
            self.filtre = filtre;
            self.generation = self.generation.wrapping_add(1);
            cx.notify();
        }
    }

    /// Ajout lecteur-pdf : mise en page. Pair : defilement continu, impair : page par page.
    /// 0 et 1 : une page, 2 et 3 : deux pages, 4 et 5 : livre.
    pub fn set_mise_en_page(&mut self, mode: u8, cx: &mut Context<Self>) {
        if mode == self.mise_en_page { return; }
        let page = self.current_page_index();
        self.mise_en_page = mode;
        // Page par page : on voit la page entiere ; en continu : toute la largeur.
        self.fit = Some(if self.page_par_page() { FitMode::Page } else { FitMode::Width });
        self.fit_viewport = (0.0, 0.0);
        self.apply_fit(cx);
        self.direct = true;
        self.nav_simple = true;
        self.go_to_page(page, cx);
        // Les pages changent de place : elles reapparaissent en fondu.
        let t = std::time::Instant::now();
        for s in self.pages.iter_mut().filter(|s| s.image.is_some()) { s.apparu = Some(t); }
        cx.notify();
    }
    pub fn mise_en_page(&self) -> u8 { self.mise_en_page }
    fn page_par_page(&self) -> bool { self.mise_en_page % 2 == 1 }
    /// Les calculs de disposition qui suivent concernent cette vue (chaque document a la sienne).
    fn activer(&self) {
        use std::sync::atomic::Ordering::Relaxed;
        DISPOSITION.store(self.mise_en_page / 2, Relaxed);
        let h = if self.page_par_page() { f32::from(self.scroll.bounds().size.height) } else { 0.0 };
        HAUT_VUE.store(h.to_bits(), Relaxed);
    }

    /// Ajout lecteur-pdf : l'application affiche le plan, l'ascenseur et les rubans.
    pub fn set_hote(&mut self, oui: bool) { self.hote = oui; }
    pub fn set_pose(&mut self, oui: bool, cx: &mut Context<Self>) { self.pose = oui; cx.notify(); }
    /// Place d'un passage dans sa page (fractions), si le texte de la page est deja lu.
    #[cfg(feature = "markup")]
    pub fn rect_citation(&self, page: usize, citation: &str, occurrence: usize) -> Option<NormRect> {
        match self.page_text.get(&page)? {
            TextSlot::Ready(pt) => pt.locate(citation, occurrence).first().copied(),
            _ => None,
        }
    }
    /// Ajout lecteur-pdf : (gauche, haut, bas) d'un passage dans la vue, ou de `zone` (fractions
    /// de la page) s'il n'a pas de texte. Rien si sa page n'est pas affichee.
    #[cfg(feature = "markup")]
    pub fn cadre_dans_vue(&self, page: usize, citation: &str, occurrence: usize, zone: NormRect) -> Option<(f32, f32, f32)> {
        self.activer();
        let rects = if citation.is_empty() { vec![zone] } else {
            match self.page_text.get(&page)? { TextSlot::Ready(pt) => pt.locate(citation, occurrence), _ => return None }
        };
        let rects: Vec<NormRect> = rects.into_iter().map(|r| tourner_rect(r, self.rotation)).collect();
        if rects.is_empty() { return None; }
        let (pw, dim) = (self.page_width(), *self.dims.get(page)?);
        let rangee = self.cadre_rangee(rangee_de(page))?;
        let droite = deux_pages() && pages_de(rangee_de(page), self.dims.len()).1 == Some(page);
        let x0 = f32::from(rangee.origin.x - self.scroll.bounds().origin.x + self.scroll.offset().x) + if droite { pw + ecart_pages() } else { 0.0 };
        let y0 = f32::from(self.scroll.offset().y) + page_top_y(&self.dims, pw, page);
        let h = display_height(dim, pw);
        let min = |f: fn(&NormRect) -> f32| rects.iter().map(f).fold(f32::INFINITY, f32::min);
        let bas = rects.iter().map(|r| r.y + r.h).fold(0.0, f32::max);
        Some((x0 + min(|r| r.x) * pw, y0 + min(|r| r.y) * h, y0 + bas * h))
    }
    /// Ajout lecteur-pdf : largeur et hauteur de la vue.
    pub fn taille_vue(&self) -> (f32, f32) {
        let s = self.scroll.bounds().size;
        (f32::from(s.width), f32::from(s.height))
    }
    /// Hauteur a l'ecran, depuis le haut de la vue, du point (`x`, `y`) de la page.
    #[cfg(feature = "markup")]
    pub fn y_dans_vue(&self, page: usize, x: f32, y: f32) -> f32 {
        let Some(d) = self.dims.get(page) else { return -1.0e6 };
        self.activer();
        let pw = self.page_width();
        let r = tourner_rect(NormRect { x, y, w: 0.0, h: 0.0 }, self.rotation);
        f32::from(self.scroll.offset().y) + page_top_y(&self.dims, pw, page) + r.y * display_height(*d, pw)
    }
    /// Plan du document (signets du PDF, ou titres detectes).
    pub fn plan(&self) -> &[OutlineItem] { &self.outline }
    /// Demande la detection des titres si le PDF n'a pas de plan ; vrai tant qu'elle tourne.
    pub fn demander_plan(&mut self, cx: &mut Context<Self>) -> bool {
        if self.outline.is_empty() && !self.auto_toc && self.is_loaded() { self.lancer_toc_auto(cx); }
        self.auto_toc && !self.auto_toc_fait
    }
    pub fn plan_en_cours(&self) -> bool { self.auto_toc && !self.auto_toc_fait }
    /// Taille d'une page (points), rotation comprise.
    pub fn taille_page(&self, i: usize) -> (f32, f32) { self.dims.get(i).copied().unwrap_or((595.0, 842.0)) }
    /// Page affichee et derniere page de la meme rangee.
    pub fn pages_affichees(&self) -> (usize, usize) {
        let i = self.current_page_index();
        let (a, b) = pages_de(rangee_de(i), self.dims.len());
        (a.or(b).unwrap_or(i), b.or(a).unwrap_or(i))
    }

    /// Ajout lecteur-pdf : pages marquees d'un signet (affichees dans la table des matieres).
    pub fn set_signets(&mut self, signets: Vec<usize>, cx: &mut Context<Self>) {
        self.signets = signets;
        cx.notify();
    }
    /// Ajout lecteur-pdf : largeur a l'ecran d'une rangee de pages, au zoom vise.
    pub fn largeur_rangee(&self) -> f32 {
        self.activer();
        largeur_rangee(PAGE_WIDTH * self.zoom_factor())
    }
    pub fn page_courante(&self) -> usize { self.current_page_index() }

    /// Toggle the table-of-contents (outline) panel.
    pub fn toggle_toc(&mut self, cx: &mut Context<Self>) {
        if self.hote {
            cx.emit(PdfEvent::PlanDemande);
            return;
        }
        self.toc_open = !self.toc_open;
        // Ajout lecteur-pdf : la largeur visible change : on repart du bord gauche et un
        // second affichage recentre la page des que la nouvelle largeur est connue.
        let off = self.scroll.offset();
        self.scroll.set_offset(point(px(0.0), off.y));
        self.toc_relayout = 2;
        self.toc_anim = Some((std::time::Instant::now(), self.toc_open));
        if self.toc_open && self.outline.is_empty() && !self.auto_toc {
            self.lancer_toc_auto(cx);
        }
        cx.notify();
    }

    /// Ajout lecteur-pdf : ouverture de la table des matieres, de 0 (fermee) a 1 (ouverte),
    /// animee sur 200 ms avec un ralenti en fin de course.
    fn toc_progres(&mut self) -> f32 {
        let Some((t0, ouvre)) = self.toc_anim else { return if self.toc_open { 1.0 } else { 0.0 } };
        let x = if animations() { (t0.elapsed().as_secs_f32() / 0.22).min(1.0) } else { 1.0 };
        if x >= 1.0 { self.toc_anim = None; }
        let e = 1.0 - (1.0 - x).powi(3);
        if ouvre { e } else { 1.0 - e }
    }

    /// Whether the document has an outline (bookmarks) to show.
    pub fn has_outline(&self) -> bool {
        !self.outline.is_empty()
    }

    /// Go to the next page.
    pub fn next_page(&mut self, cx: &mut Context<Self>) {
        self.nav_simple = true;
        self.page_voisine(1, cx);
    }

    /// Go to the previous page.
    pub fn prev_page(&mut self, cx: &mut Context<Self>) {
        self.nav_simple = true;
        self.page_voisine(-1, cx);
    }

    fn page_voisine(&mut self, sens: isize, cx: &mut Context<Self>) {
        if self.dims.is_empty() { return; }
        let n = self.dims.len();
        let r = rangee_de(self.current_page_index()) as isize + sens;
        let (a, b) = pages_de(r.clamp(0, nb_rangees(n) as isize - 1) as usize, n);
        self.go_to_page(a.or(b).unwrap_or(0), cx);
    }

    /// On-screen column width at the current zoom.
    fn page_width(&self) -> f32 {
        PAGE_WIDTH * self.zoom
    }

    /// Scrollbar geometry for the current frame, or `None` when the whole document
    /// fits the viewport (no scrollbar needed) or the viewport hasn't been laid out
    /// yet. Shared by `render` (to paint the thumb) and the drag handlers (to map the
    /// pointer back to a scroll offset), so they can't disagree.
    fn scrollbar_metrics(&self) -> Option<ScrollbarMetrics> {
        if self.dims.is_empty() {
            return None;
        }
        let bounds = self.scroll.bounds();
        let viewport_h = f32::from(bounds.size.height);
        if viewport_h < 1.0 {
            return None; // not laid out yet (first frame)
        }
        let page_width = self.page_width();
        // Mirror the page column's layout: `py(PAGE_PAD_Y)` top + bottom, each page's
        // display height, and `PAGE_GAP` between pages.
        self.activer();
        let content_h = if en_rangees() {
            let n = nb_rangees(self.dims.len());
            haut_rangee(&self.dims, page_width, n) - ecart_rangees() + marge_haut()
        } else {
            2.0 * PAGE_PAD_Y
                + self
                    .dims
                    .iter()
                    .map(|d| display_height(*d, page_width))
                    .sum::<f32>()
                + (self.dims.len().saturating_sub(1)) as f32 * PAGE_GAP
        };
        if content_h <= viewport_h + 1.0 {
            return None; // everything fits — no scrollbar
        }
        let max_scroll = content_h - viewport_h;
        let scroll_y = f32::from(-self.scroll.offset().y).clamp(0.0, max_scroll);
        let track_h = viewport_h;
        // `.max().min()` rather than `.clamp()`: in a viewport shorter than the minimum
        // thumb, `MIN_THUMB_H > track_h` would make `clamp` panic.
        let thumb_h = (viewport_h / content_h * track_h)
            .max(MIN_THUMB_H)
            .min(track_h);
        let thumb_max_travel = (track_h - thumb_h).max(0.0);
        let thumb_top = if max_scroll > 0.0 {
            scroll_y / max_scroll * thumb_max_travel
        } else {
            0.0
        };
        Some(ScrollbarMetrics {
            track_top: f32::from(bounds.origin.y),
            track_h,
            thumb_h,
            thumb_top,
            max_scroll,
            thumb_max_travel,
        })
    }

    /// Ajout lecteur-pdf : cadre de la rangee `r`, si elle est posee. Les autres ne sont que deux
    /// blocs vides, avant et apres.
    fn cadre_rangee(&self, r: usize) -> Option<gpui::Bounds<gpui::Pixels>> {
        let (a, b) = self.posees.get();
        if r < a || r > b { return None; }
        self.scroll.bounds_for_item(r - a + (a > 0) as usize)
    }

    /// The page across the middle of the viewport.
    fn current_page_index(&self) -> usize {
        self.activer();
        let mid = f32::from(-self.scroll.offset().y + self.scroll.bounds().size.height / 2.0);
        current_page(&self.dims, self.page_width(), mid)
    }

    /// Keep only the pages near the viewport rasterized: render missing / stale
    /// visible pages (at a DPI-, zoom-, and quality-aware scale) and evict the rest.
    /// Called every frame from `render` — cheap (a window calc + slot scan); it only
    /// spawns/evicts when something actually changed. This is what bounds an open
    /// PDF's memory to the on-screen pages instead of the whole document.
    fn ensure_window(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Free atlas textures retired by an earlier re-render (we have a Window here).
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        self.activer();
        if self.dims.is_empty() || self.pdf.is_none() {
            return; // not loaded yet (still reading/parsing)
        }
        if self.suspendu {
            return; // fenetre reduite : on ne garde aucune image
        }

        // A host quality change invalidates every bitmap (new scale), like a zoom.
        let quality = (self.quality)().clamp(MIN_QUALITY, MAX_QUALITY);
        if (quality - self.last_quality).abs() > 0.01 {
            self.last_quality = quality;
            self.generation = self.generation.wrapping_add(1);
        }

        // Ajout lecteur-pdf : les angles des pages prennent la couleur du fond ; si le theme
        // change, les pages sont redessinees.
        let rgb = { let c = (self.style)().fond.to_rgb(); [(c.r * 255.0) as u8, (c.g * 255.0) as u8, (c.b * 255.0) as u8] };
        if rgb != self.couleur_coin {
            self.couleur_coin = rgb;
            self.generation = self.generation.wrapping_add(1);
        }
        let page_width = self.page_width();
        let scale_factor = window.scale_factor();
        let scroll_y = f32::from(-self.scroll.offset().y);
        let viewport_h = f32::from(self.scroll.bounds().size.height);
        let (start, end) = keep_window(&self.dims, page_width, scroll_y, viewport_h);
        let generation = self.generation;

        // Extract the text layer (off-thread, cached) for visible pages that need it:
        // pages with highlights, so they can be located + drawn — and, while in
        // highlight mode, *every* visible page, so a drag can select text even on a
        // page that has no highlights yet. Before the early-out below, so an
        // already-rendered page still gets its text extracted.
        #[cfg(feature = "markup")]
        {
            let mut pages: Vec<usize> = self
                .highlights
                .iter()
                .filter(|h| h.region.is_none())
                .map(|h| h.page)
                .filter(|p| (start..=end).contains(p))
                .collect();
            if self.selecting && !self.area_mode {
                pages.extend(start..=end);
            }
            pages.sort_unstable();
            pages.dedup();
            for p in pages {
                self.ensure_page_text(p, cx);
            }
        }

        // Ajout lecteur-pdf : publie les pages a garder pour les fils de rendu.
        self.fenetre_rendu.store(
            ((start as u64) << 32) | (end as u64),
            std::sync::atomic::Ordering::Relaxed,
        );
        let vw = f32::from(self.scroll.bounds().size.width);
        let off_x = f32::from(-self.scroll.offset().x).max(0.0);
        let page_large = vw > 0.0 && largeur_rangee(page_width) + PAGE_GAP * 2.0 > vw;

        // Decide what to (re-)render and what to evict. A visible page renders if it
        // has no bitmap, a stale-generation one, or (fort zoom) a bitmap that does not
        // cover the visible part; it keeps showing the old bitmap meanwhile.
        let mut candidats: Vec<(usize, Option<[f32; 4]>)> = Vec::new();
        let mut to_evict: Vec<Arc<RenderImage>> = Vec::new();
        for i in 0..self.pages.len() {
            let in_window = i >= start && i <= end;
            if in_window {
                let (visible, voulu) = zone_a_rendre(
                    &self.dims, i, page_width, scale_factor, quality,
                    scroll_y, viewport_h, vw, off_x, page_large,
                );
                let slot = &self.pages[i];
                let couvert = match (slot.crop, visible) {
                    (None, _) => true,
                    (Some(_), None) => false,
                    (Some(c), Some(v)) => contient(c, v),
                };
                let fige = self.zoom_anime.is_some() && slot.image.is_some();
                if !fige && !slot.loading && (slot.image.is_none() || slot.image_gen != generation || !couvert) {
                    candidats.push((i, voulu));
                }
            } else if let Some(arc) = self.pages[i].image.take() {
                self.pages[i].image_gen = 0;
                self.pages[i].crop = None;
                to_evict.push(arc);
            }
        }
        for arc in to_evict {
            cx.drop_image(arc, Some(window));
        }
        // Ajout lecteur-pdf : defilement rapide = plus d'un demi-ecran parcouru en moins
        // de 100 ms. Les pages qui ne font que passer ne sont pas rendues ; un nouvel
        // essai est programme pour quand le defilement s'arrete.
        let maintenant = std::time::Instant::now();
        let ms = |a: std::time::Instant| maintenant.duration_since(a).as_millis();
        if let Some(t) = self.dernier_t
            && ms(t) < 100
            && (scroll_y - self.dernier_y).abs() > viewport_h.max(1.0) * 0.5
        {
            self.rapide_t = Some(maintenant);
        }
        self.dernier_y = scroll_y;
        self.dernier_t = Some(maintenant);
        let rapide = self.rapide_t.is_some_and(|t| ms(t) < 110);
        if rapide && !candidats.is_empty() {
            if !self.relance {
                self.relance = true;
                cx.spawn(async move |this, cx| {
                    cx.background_executor().timer(std::time::Duration::from_millis(120)).await;
                    let _ = this.update(cx, |this, cx| {
                        this.relance = false;
                        cx.notify();
                    });
                })
                .detach();
            }
            return;
        }
        if candidats.is_empty() || self.inflight >= RENDUS_MAX {
            return;
        }

        // Render the pages closest to the middle of the window first, so the page
        // you're looking at fills in before its neighbors. Au plus RENDUS_MAX a la fois :
        // les autres partent quand un rendu se termine (qui redemande un affichage).
        let center = (start + end) / 2;
        candidats.sort_by_key(|&(i, _)| (i as i64 - center as i64).unsigned_abs());
        candidats.truncate(RENDUS_MAX - self.inflight);

        let pdf = self.pdf.clone().unwrap();
        for (i, region) in candidats {
            self.pages[i].loading = true;
            self.inflight += 1;
            let pdf = pdf.clone();
            let jeton = self.fenetre_rendu.clone();
            let scale = render_scale(page_width, scale_factor, quality, self.dims[i].0);
            let dim_w = self.dims[i].0;
            let coin = self.couleur_coin;
            let (rotation, filtre) = (self.rotation, self.filtre);
            cx.spawn(async move |this, cx| {
                let page = cx
                    .background_executor()
                    .spawn(async move {
                        // Page deja depassee pendant l'attente : on ne la dessine pas.
                        let f = jeton.load(std::sync::atomic::Ordering::Relaxed);
                        let (s, e) = ((f >> 32) as usize, (f & 0xffff_ffff) as usize);
                        if i < s || i > e {
                            return None;
                        }
                        let rayon = RAYON_PAGE * scale * dim_w / page_width;
                        render_page_region(&pdf, i, scale, region, rayon, coin, rotation, filtre).ok()
                    })
                    .await;
                let _ = this.update(cx, |this, cx| {
                    this.inflight = this.inflight.saturating_sub(1);
                    // Store only if still wanted: same generation (scale unchanged)
                    // and still inside the viewport window. Otherwise discard — the
                    // bitmap was never painted, so it holds no atlas texture.
                    let in_window = {
                        this.activer();
                        let pw = this.page_width();
                        let sy = f32::from(-this.scroll.offset().y);
                        let vh = f32::from(this.scroll.bounds().size.height);
                        let (s, e) = keep_window(&this.dims, pw, sy, vh);
                        i >= s && i <= e
                    };
                    let gen_now = this.generation;
                    let mut retired = None;
                    if let Some(slot) = this.pages.get_mut(i) {
                        slot.loading = false;
                        if gen_now == generation
                            && in_window
                            && !this.suspendu
                            && let Some(img) = page
                        {
                            if slot.image.is_none() { slot.apparu = Some(std::time::Instant::now()); }
                            retired = slot.image.replace(img);
                            slot.image_gen = generation;
                            slot.crop = region;
                        }
                    }
                    // The replaced bitmap was painted, so its atlas texture must be
                    // freed — defer to the next `ensure_window` (which has a Window).
                    if let Some(old) = retired {
                        this.pending_drops.push(old);
                    }
                    cx.notify();
                });
            })
            .detach();
        }
    }

    /// Ajout lecteur-pdf : libere toutes les images de pages (fenetre reduite). Rien
    /// n'est redessine tant que [`PdfView::reprendre`] n'est pas appele.
    pub fn liberer_images(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.suspendu = true;
        for arc in std::mem::take(&mut self.pending_drops) {
            cx.drop_image(arc, Some(window));
        }
        for slot in self.pages.iter_mut() {
            slot.image_gen = 0;
            slot.crop = None;
            if let Some(arc) = slot.image.take() {
                cx.drop_image(arc, Some(window));
            }
        }
        self.page_text.retain(|_, s| matches!(s, TextSlot::Loading));
    }

    /// Ajout lecteur-pdf : la fenetre revient, les pages visibles se redessinent.
    pub fn reprendre(&mut self, cx: &mut Context<Self>) {
        if self.suspendu {
            self.suspendu = false;
            cx.notify();
        }
    }

    /// Ajout lecteur-pdf : images de pages actuellement gardees en memoire.
    pub fn est_suspendu(&self) -> bool {
        self.suspendu
    }
    /// One header control button (clickable, hover-highlighted).
    fn control(
        &self,
        id: &'static str,
        label: impl Into<gpui::SharedString>,
    ) -> gpui::Stateful<gpui::Div> {
        let style = (self.style)();
        div()
            .id(id)
            .flex()
            .items_center()
            .justify_center()
            .min_w(px(20.0))
            .px(px(6.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .cursor_pointer()
            .text_color(style.header_fg)
            .hover(|s| s.bg(style.placeholder_bg))
            .child(label.into())
    }

    /// Build a `.tooltip(..)` closure for a header control. gpui core has the tooltip
    /// *hook* but no tooltip *view* (those live in higher-level UI crates we don't
    /// depend on), so we render a small themed one ([`Tip`]), reading colors through
    /// the same style closure at show time.
    ///
    /// Header tooltips stay hidden while a popover (color row, find bar) is open:
    /// they drop down right where the popovers sit.
    fn tip(
        &self,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        self.tip_if(!self.popover_open(), text)
    }

    /// Is a header popover (color row, find bar) open?
    fn popover_open(&self) -> bool {
        #[cfg(feature = "markup")]
        if self.palette_open {
            return true;
        }
        self.find_open()
    }

    /// Is the find bar open? (Always false without the `search` feature.)
    fn find_open(&self) -> bool {
        #[cfg(feature = "search")]
        return self.search_open;
        #[cfg(not(feature = "search"))]
        false
    }

    /// [`Self::tip`] that shows nothing unless `show` holds. gpui's tooltip
    /// hook always wants a view, so a hidden one is an empty [`Tip`].
    fn tip_if(
        &self,
        show: bool,
        text: impl Into<SharedString>,
    ) -> impl Fn(&mut Window, &mut App) -> AnyView + 'static {
        let style_fn = self.style.clone();
        let text: SharedString = if show {
            platform_keys(&text.into()).into()
        } else {
            SharedString::default()
        };
        move |_window, cx| {
            let s = style_fn();
            let text = text.clone();
            cx.new(move |_| Tip {
                text,
                fg: solid(s.surface),
                bg: solid(s.header_fg),
            })
            .into()
        }
    }
}

impl EventEmitter<PdfEvent> for PdfView {}

impl Render for PdfView {
    fn render(&mut self, window: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        self.activer();
        // Ajout lecteur-pdf : apres ouverture/fermeture de la table des matieres, la largeur
        // de la zone n'est connue qu'au rendu suivant : on en redemande un (recentrage immediat).
        if self.toc_anim.is_some() {
            self.toc_relayout = self.toc_relayout.max(2);
        }
        if self.toc_relayout > 0 {
            self.toc_relayout -= 1;
            window.request_animation_frame();
        }
        // Ajout lecteur-pdf : un pas du zoom anime (200 ms), autour de son point d'ancrage.
        if let Some(a) = self.zoom_anime {
            let p = (a.t0.elapsed().as_secs_f32() / 0.2).min(1.0);
            if p >= 1.0 {
                self.finir_zoom();
            } else {
                let e = 1.0 - (1.0 - p).powi(3);
                self.zoom = a.de * (a.vers / a.de).powf(e);
                window.request_animation_frame();
            }
            self.poser_ancre(&a.ancre);
        }
        // Ajout lecteur-pdf : saut anime (haut du document, signet, page, recherche) :
        // 340 ms, depart rapide et arrivee en douceur.
        if let Some((a, b, t0)) = self.saut {
            let off = self.scroll.offset();
            let actuel = -f32::from(off.y);
            if self.cible_y.is_some() || self.saut_pos.is_some_and(|p| (p - actuel).abs() > 1.5) {
                self.saut = None;
                self.saut_pos = None;
            } else {
                let p = (t0.elapsed().as_secs_f32() / 0.34).min(1.0);
                let e = 1.0 - (1.0 - p).powi(3);
                let y = a + (b - a) * e;
                self.scroll.set_offset(point(off.x, px(-y)));
                if p < 1.0 {
                    self.saut_pos = Some(y);
                    window.request_animation_frame();
                } else {
                    self.saut = None;
                    self.saut_pos = None;
                }
            }
        }
        // Ajout lecteur-pdf : un pas d'animation du defilement doux vers `cible_y`.
        if let Some(cible) = self.cible_y {
            let maintenant = std::time::Instant::now();
            let off = self.scroll.offset();
            let actuel = f32::from(off.y);
            // Une autre action a deplace la vue (touche, barre, saut de page) : on s'arrete.
            if self.anim_pos.is_some_and(|p| (p - actuel).abs() > 1.0) {
                self.cible_y = None;
                self.anim_t = None;
                self.anim_pos = None;
            } else {
                let dt = self.anim_t.map(|t| maintenant.duration_since(t).as_secs_f32()).unwrap_or(1.0 / 60.0).clamp(0.001, 0.05);
                let k = 1.0 - (-dt / 0.045).exp();
                let mut y = actuel + (cible - actuel) * k;
                if (cible - y).abs() < 1.0 {
                    y = cible;
                    self.cible_y = None;
                    self.anim_t = None;
                    self.anim_pos = None;
                } else {
                    self.anim_t = Some(maintenant);
                    self.anim_pos = Some(y);
                    window.request_animation_frame();
                }
                self.scroll.set_offset(point(off.x, px(y)));
            }
        }        // A sticky fit mode re-fits when the viewport size changes (window or
        // sidebar resize) — and computes the first real fit once layout exists.
        if self.fit.is_some() {
            let vp = self.scroll.bounds().size;
            let (vw, vh) = (f32::from(vp.width), f32::from(vp.height));
            if (vw - self.fit_viewport.0).abs() > 1.0 || (vh - self.fit_viewport.1).abs() > 1.0 {
                self.apply_fit(cx);
            }
        }
        if self.page_par_page() && self.zoom_anime.is_none() && self.saut.is_none() && self.cible_y.is_none() {
            let pw = self.page_width();
            let r = rangee_de(self.current_page_index());
            if hauteur_pages(&self.dims, pw, r) <= haut_vue() + 1.0 {
                let y = haut_rangee(&self.dims, pw, r);
                let off = self.scroll.offset();
                if (f32::from(off.y) + y).abs() > 1.0 { self.scroll.set_offset(point(off.x, px(-y))); }
            }
        }
        // Keep only the on-screen pages rasterized for the current scroll position.
        self.ensure_window(window, cx);
        let style = (self.style)();

        if let Some(err) = &self.load_error {
            return load_failed(style, err.clone(), self.on_open_external.clone())
                .into_any_element();
        }
        if self.dims.is_empty() {
            return loading(style).into_any_element();
        }

        let name = self
            .path
            .file_name()
            .map(|n| n.to_string_lossy().into_owned())
            .unwrap_or_default();
        let total = self.dims.len();
        let page_width = self.page_width();
        let current = self.current_page_index();

        // Page slots are *direct* children of the scroll container (assembled below), so
        // `ScrollHandle::bounds_for_item(i)` yields page `i`'s real laid-out bounds —
        // which `point_to_page` maps the cursor against, instead of re-summing
        // `display_height`. That sum drifts from gpui's pixel-snapped layout (~0.18px per
        // Letter page → ~2 text rows off by page 150 of a long PDF).
        let mut fondus = false;
        // Ajout lecteur-pdf : seules les rangees proches de la vue sont posees ; le reste du livre
        // est remplace par deux blocs vides. Une image ne coute plus en proportion des pages.
        let (premiere, derniere, avant, apres) = rangees_proches(
            &self.dims, page_width, f32::from(-self.scroll.offset().y), f32::from(self.scroll.bounds().size.height),
        );
        self.posees.set((premiere, derniere));
        let mut slots: Vec<gpui::AnyElement> = Vec::with_capacity(8);
        let mut numeros: Vec<usize> = Vec::with_capacity(8);
        for (i, dim) in self.dims.iter().enumerate() {
            if !(premiere..=derniere).contains(&rangee_de(i)) { continue; }
            let disp_h = display_height(*dim, page_width);
            let slot = div()
                .relative()
                // The scroll container is now a flex column, so pages must NOT shrink to
                // fit the viewport — keep their full height and let the column overflow.
                .flex_shrink_0()
                .w(px(page_width))
                .h(px(disp_h))
                .shadow_sm()
                .rounded(px(RAYON_PAGE));
            // Ajout lecteur-pdf : une page qui vient d'etre dessinee apparait en fondu (160 ms).
            let fondu = match self.pages.get(i).and_then(|s| s.apparu) {
                Some(t) if animations() => (t.elapsed().as_secs_f32() / 0.16).min(1.0),
                _ => 1.0,
            };
            if fondu < 1.0 { fondus = true; }
            let slot = if fondu < 1.0 { slot.bg(style.surface) } else { slot };
            let slot = match self.pages.get(i).and_then(|s| s.image.as_ref()) {
                Some(image) => match self.pages[i].crop {
                    // Ajout lecteur-pdf : seule une partie de la page est rendue (fort zoom).
                    Some([x, y, w, h]) => slot.bg(style.surface).child(
                        img(image.clone())
                            .opacity(fondu)
                            .absolute()
                            .left(px(x * page_width))
                            .top(px(y * disp_h))
                            .w(px(w * page_width))
                            .h(px(h * disp_h)),
                    ),
                    None => slot.child(img(image.clone()).opacity(fondu).w(px(page_width)).h(px(disp_h))),
                },
                // No bitmap yet: a sized placeholder so layout is stable; it fills in
                // once rasterized.
                // Ajout lecteur-pdf : page blanche unie (pas de case grise ni de texte), pour
                // qu'une page pas encore dessinee ne fasse pas clignoter l'ecran.
                None => slot.bg(style.surface),
            };
            // Ajout lecteur-pdf : bordure fine posee par-dessus l'image, avec le meme arrondi :
            // les quatre coins restent nets (l'image ne deborde plus du cadre de la page).
            // Ajout lecteur-pdf : coins arrondis sans arrondir l'image (une image arrondie est
            // dessinee par-dessus la selection) : un cadre de la couleur du fond, dont le bord
            // interieur a le rayon voulu, masque les angles de la page.
            // Markup: overlay a translucent, clickable box on each line of every
            // located quote on this page.
            #[cfg(feature = "markup")]
            let slot = {
                let mut slot = slot;
                // Brighten + outline the page's highlights briefly after a jump from
                // a note, so the clicked one is easy to spot.
                let flashing = self.flash == Some(i);
                for h in self.highlights.iter().filter(|h| h.page == i) {
                    let fill = Hsla {
                        a: if h.region.is_some() { 0.92 } else if flashing { 0.6 } else { 0.35 },
                        ..h.color
                    };
                    // An area highlight is its stored rect; a quote highlight is
                    // one rect per located line (needs the page's text layer).
                    let rects: Vec<NormRect> = match h.region {
                        Some(r) => vec![r],
                        None => match self.page_text.get(&i) {
                            Some(TextSlot::Ready(pt)) => pt.locate(&h.quote, h.occurrence),
                            _ => Vec::new(),
                        },
                    };
                    let rects: Vec<NormRect> = rects.into_iter().map(|r| tourner_rect(r, self.rotation)).collect();
                    for (ri, r) in rects.into_iter().enumerate() {
                        let id = h.id;
                        let mut hl = div()
                            .id(gpui::SharedString::from(format!(
                                "pdf-hl-{i}-{}-{ri}",
                                h.id
                            )))
                            .absolute()
                            .left(px(r.x * page_width))
                            .top(px(r.y * disp_h))
                            .w(px(r.w * page_width))
                            .h(px(r.h * disp_h))
                            .map(|d| if h.region.is_some() { d.rounded_full() } else { d.rounded(px(1.0)) })
                            .bg(fill)
                            .cursor_pointer()
                            .on_hover(cx.listener(move |this, dessus: &bool, window, cx| {
                                if let Some(f) = this.on_survol.clone() { f(id, *dessus, window, cx); }
                            }))
                            .on_click(cx.listener(move |this, _, window, cx| {
                                if let Some(cb) = this.on_highlight.clone() {
                                    cb(id, window, cx);
                                }
                            }));
                        if flashing {
                            hl = hl.border_1().border_color(Hsla { a: 0.95, ..h.color });
                        }
                        slot = slot.child(hl);
                    }
                }
                // Live drag feedback: the raw box in area mode, the text
                // selection's line rects otherwise (also a finished copy selection).
                if let Some((pg, a, b)) = self.sel_drag.or(self.text_sel)
                    && pg == i
                {
                    let rects: Vec<NormRect> = if self.selecting && self.area_mode {
                        vec![norm_rect_between(a, b)]
                    } else if let Some(TextSlot::Ready(pt)) = self.page_text.get(&i)
                        && let Some(sel) = pt.select(a, b)
                    {
                        sel.rects.into_iter().map(|r| tourner_rect(r, self.rotation)).collect()
                    } else {
                        Vec::new()
                    };
                    // Ajout lecteur-pdf : la bande est peinte dans une couche a part, au-dessus de
                    // l'image de la page (sinon l'image peut passer devant et la cacher).
                    // Position de la barre d'actions : au-dessus de la selection, ou dessous
                    // si elle touche le haut de la page.
                    let haut = rects.iter().map(|r| r.y).fold(1.0_f32, f32::min);
                    let bas = rects.iter().map(|r| r.y + r.h).fold(0.0_f32, f32::max);
                    let gauche = rects.iter().map(|r| r.x).fold(1.0_f32, f32::min);
                    let montrer_barre = self.sel_drag.is_none() && self.text_sel.is_some() && !rects.is_empty();
                    let mut bande = div().absolute().inset_0();
                    for r in rects {
                        bande = bande.child(
                            div()
                                .absolute()
                                .left(px(r.x * page_width))
                                .top(px(r.y * disp_h))
                                .w(px(r.w * page_width))
                                .h(px(r.h * disp_h))
                                // Couleur de selection de Quiet : bleu #3a85f7 a 24 %, sans arrondi.
                                .bg({ let c: Hsla = gpui::rgb(0x3a85f7).into(); Hsla { a: 0.24, ..c } }),
                        );
                    }
                    slot = slot.child(bande);
                    if montrer_barre {
                        let y = if haut * disp_h > 50.0 { haut * disp_h - 46.0 } else { bas * disp_h + 8.0 };
                        let x = (gauche * page_width).min(page_width - 330.0).max(0.0);
                        slot = slot.child(deferred(self.barre_selection(style, cx).absolute().top(px(y)).left(px(x))).priority(2));
                    }
                }
                // Find-in-PDF: box every match on this page; emphasize the focused one.
                #[cfg(feature = "search")]
                for (mi, m) in self.matches.iter().enumerate() {
                    if m.page != i {
                        continue;
                    }
                    let current = self.current_match == Some(mi);
                    let fill = hsla(0.09, 0.95, 0.5, if current { 0.55 } else { 0.3 });
                    for r in m.rects.iter().map(|r| tourner_rect(*r, self.rotation)) {
                        let mut b = div()
                            .absolute()
                            .left(px(r.x * page_width))
                            .top(px(r.y * disp_h))
                            .w(px(r.w * page_width))
                            .h(px(r.h * disp_h))
                            .rounded(px(1.0))
                            .bg(fill);
                        if current {
                            b = b.border_1().border_color(hsla(0.09, 0.95, 0.4, 0.95));
                        }
                        slot = slot.child(b);
                    }
                }
                slot
            };
            // Clickable link annotations: transparent overlays that navigate on click
            // (internal page jump or external URL), with a faint hover so they read as
            // links. Coordinates are normalized to the page, like highlights.
            let mut slot = slot;
            if let Some(links) = self.links.get(i) {
                for (li, link) in links.iter().enumerate() {
                    let target = link.target.clone();
                    let lr = tourner_rect(NormRect { x: link.x, y: link.y, w: link.w, h: link.h }, self.rotation);
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!("pdf-link-{i}-{li}")))
                            .absolute()
                            .left(px(lr.x * page_width))
                            .top(px(lr.y * disp_h))
                            .w(px(lr.w * page_width))
                            .h(px(lr.h * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.58, 0.9, 0.55, 0.12)))
                            .on_click(cx.listener(move |this, _, _window, cx| match &target {
                                LinkTarget::Page(p) => this.go_to_page(*p, cx),
                                LinkTarget::Uri(u) => cx.open_url(u),
                            })),
                    );
                }
            }
            // Ajout lecteur-pdf : dessins de l'application.
            let points = if self.rotation % 2 == 1 { self.dims[i].1 } else { self.dims[i].0 };
            let k_pt = page_width / points.max(1.0);
            let ici: Vec<Trace> = self.traces.iter().filter(|t| t.page == i).cloned().collect();
            if !ici.is_empty() {
                let (rot, bleu): (u8, Hsla) = (self.rotation, gpui::rgb(0x3a85f7).into());
                let place = move |p: [f32; 2]| { let r = tourner_rect(NormRect { x: p[0], y: p[1], w: 0.0, h: 0.0 }, rot); (r.x * page_width, r.y * disp_h) };
                for t in ici.iter().filter(|t| t.genre >= 3) {
                    let (x, y) = place(t.points[0]);
                    let r = tourner_rect(NormRect { x: t.cadre[0], y: t.cadre[1], w: t.cadre[2] - t.cadre[0], h: t.cadre[3] - t.cadre[1] }, rot);
                    if let Some(im) = &t.image {
                        slot = slot.child(img(im.clone()).absolute().left(px(r.x * page_width)).top(px(r.y * disp_h)).w(px(r.w * page_width)).h(px(r.h * disp_h)));
                    } else if t.genre == 3 {
                        let corps = t.taille * k_pt;
                        let d = div().absolute().left(px(x)).top(px(y)).font_family("Arial").text_size(px(corps)).line_height(px(corps * 1.2)).text_color(t.couleur);
                        slot = slot.child(match &self.editeur_trace {
                            Some((e, vue)) if *e == t.id => d.w(px((0.98 * page_width - x).max(90.0))).child(vue.clone()),
                            _ => d.whitespace_nowrap().children(t.lignes.iter().map(|l| div().h(px(corps * 1.2)).child(l.clone()))),
                        });
                    }
                }
                slot = slot.child(gpui::canvas(|_, _, _| (), move |b, _, window, _| {
                    let q = |p: [f32; 2]| { let (x, y) = place(p); point(b.origin.x + px(x), b.origin.y + px(y)) };
                    for t in &ici {
                        let l = (t.taille * k_pt).max(0.8);
                        match t.genre {
                            0 => tracer(window, &t.points.iter().map(|p| q(*p)).collect::<Vec<_>>(), l, t.couleur),
                            1 => {
                                let (a, z) = (place(t.points[0]), place(t.points[1]));
                                let v = |p: (f32, f32)| point(b.origin.x + px(p.0), b.origin.y + px(p.1));
                                // Les barbes sont calculees en points, comme dans la copie.
                                let [m, n] = barbes((a.0 / k_pt, a.1 / k_pt), (z.0 / k_pt, z.1 / k_pt), t.taille).map(|p| v((p.0 * k_pt, p.1 * k_pt)));
                                tracer(window, &[v(a), v(z)], l, t.couleur);
                                tracer(window, &[m, v(z)], l, t.couleur);
                                tracer(window, &[n, v(z)], l, t.couleur);
                            }
                            2 => {
                                let (a, z) = (q(t.points[0]), q(t.points[1]));
                                let (x0, y0, x1, y1) = (a.x.min(z.x), a.y.min(z.y), a.x.max(z.x), a.y.max(z.y));
                                let m = px(l / 2.0);
                                let cadre = gpui::Bounds::new(point(x0 - m, y0 - m), gpui::size(x1 - x0 + m * 2.0, y1 - y0 + m * 2.0));
                                window.paint_quad(gpui::outline(cadre, t.couleur, gpui::BorderStyle::Solid).border_widths(px(l)));
                            }
                            _ => {}
                        }
                        if t.choisi {
                            let (a, z) = (q([t.cadre[0], t.cadre[1]]), q([t.cadre[2], t.cadre[3]]));
                            let m = px(5.0);
                            let (x0, y0, x1, y1) = (a.x.min(z.x) - m, a.y.min(z.y) - m, a.x.max(z.x) + m, a.y.max(z.y) + m);
                            if t.genre != 1 { window.paint_quad(gpui::outline(gpui::Bounds::new(point(x0, y0), gpui::size(x1 - x0, y1 - y0)), bleu, gpui::BorderStyle::Dashed)); }
                            for p in &t.poignees {
                                let c = q(*p);
                                window.paint_quad(gpui::fill(gpui::Bounds::new(point(c.x - m, c.y - m), gpui::size(m * 2.0, m * 2.0)), gpui::white()).corner_radii(m).border_widths(px(1.5)).border_color(bleu));
                            }
                        }
                    }
                }).absolute().top_0().left_0().size_full());
            }
            // Ajout lecteur-pdf : champs a remplir, teintes pour qu'on les voie.
            if !self.zones.is_empty() {
                let points = if self.rotation % 2 == 1 { self.dims[i].1 } else { self.dims[i].0 };
                let k = page_width / points.max(1.0);
                for (zi, z) in self.zones.iter().enumerate().filter(|(_, z)| z.page == i) {
                    let r = tourner_rect(NormRect { x: z.cadre[0], y: z.cadre[1], w: z.cadre[2], h: z.cadre[3] }, self.rotation);
                    let base = div().id(("pdf-zone", zi)).absolute().left(px(r.x * page_width)).top(px(r.y * disp_h)).w(px(r.w * page_width));
                    let bleu: Hsla = gpui::rgb(0x3a85f7).into();
                    slot = slot.child(match &self.editeur {
                        Some((e, vue)) if *e == zi => base.min_h(px(r.h * disp_h)).block_mouse_except_scroll().bg(gpui::white()).text_color(gpui::black()).rounded(px(2.0))
                            .border_1().border_color(bleu).px(px(2.0 * k)).flex().flex_col().justify_center()
                            .text_size(px(z.corps * k)).line_height(px(z.corps * k * 1.16)).cursor_text()
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .child(vue.clone()),
                        _ => base.h(px(r.h * disp_h)).rounded(px(2.0)).bg(Hsla { a: if z.texte { 0.09 } else { 0.05 }, ..bleu })
                            .map(|d| if z.texte { d.cursor_text() } else { d.cursor_pointer() })
                            .hover(move |h| h.bg(Hsla { a: 0.2, ..bleu }))
                            .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                            .on_click(cx.listener(move |_, _, _, cx| cx.emit(PdfEvent::ZoneCliquee(zi)))),
                    });
                }
            }
            // Ajout lecteur-pdf : pendant le dessin, la page entiere recoit la souris.
            if let Some(croix) = self.dessin {
                slot = slot.child(div().id(("pdf-dessin", i)).absolute().inset_0().block_mouse_except_scroll()
                    .cursor(if croix { gpui::CursorStyle::Crosshair } else { gpui::CursorStyle::Arrow })
                    .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, _, cx| { cx.stop_propagation(); this.pointer(e.position, 0, cx); }))
                    .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| if e.pressed_button == Some(MouseButton::Left) { this.pointer(e.position, 1, cx) }))
                    .on_mouse_up(MouseButton::Left, cx.listener(|this, e: &gpui::MouseUpEvent, _, cx| { cx.stop_propagation(); this.pointer(e.position, 2, cx); }))
                    .on_mouse_up_out(MouseButton::Left, cx.listener(move |this, e: &gpui::MouseUpEvent, _, cx| if this.dernier_pointeur.0 == i { this.pointer(e.position, 2, cx) })));
            }
            // Form-field widgets (forms): transparent click targets like links,
            // with a faint hover so a fillable field reads as interactive. A
            // click emits FieldClicked with the widget's live window bounds —
            // the host toggles/seats an input and writes via set_form_value.
            #[cfg(feature = "forms")]
            {
                let (pw_pt, ph_pt) = self.dims[i];
                for (fi, field) in self.form_fields.iter().enumerate() {
                    if field.page != i || pw_pt <= 0.0 || ph_pt <= 0.0 {
                        continue;
                    }
                    let (x0, y0, x1, y1) = field.rect;
                    let (nx, ny) = (x0 / pw_pt, 1.0 - y1 / ph_pt);
                    let (nw, nh) = ((x1 - x0) / pw_pt, (y1 - y0) / ph_pt);
                    let f = field.clone();
                    slot = slot.child(
                        div()
                            .id(SharedString::from(format!("pdf-field-{i}-{fi}")))
                            .absolute()
                            .left(px(nx * page_width))
                            .top(px(ny * disp_h))
                            .w(px(nw * page_width))
                            .h(px(nh * disp_h))
                            .rounded(px(2.0))
                            .cursor_pointer()
                            .hover(|h| h.bg(hsla(0.25, 0.8, 0.5, 0.12)))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                if let Some(bounds) =
                                    this.field_screen_bounds(f.page, (nx, ny, nw, nh))
                                {
                                    cx.emit(PdfEvent::FieldClicked {
                                        field: f.clone(),
                                        bounds,
                                    });
                                }
                            })),
                    );
                }
            }
            // Ajout lecteur-pdf : le ruban, en haut de la page. Pose, il est orange ; sinon il
            // se laisse deviner quand la souris passe sur la page.
            let slot = if self.hote {
                let pose = self.signets.contains(&i);
                let l = (page_width * 0.034).clamp(9.0, 26.0);
                let groupe: SharedString = format!("page-{i}").into();
                let ruban = div()
                    .id(("ruban", i)).absolute().top_0().right(px(page_width * 0.07)).w(px(l)).h(px(l * 1.75)).cursor_pointer()
                    .child(gpui::svg().path("i/ruban.svg").size_full().text_color(gpui::rgb(0xe8734a)));
                let ruban = if pose { ruban } else { ruban.opacity(0.4).invisible().group_hover(groupe.clone(), |s| s.visible()) };
                slot.group(groupe).child(ruban
                    .tooltip(self.tip(if pose { "Retirer le ruban (Ctrl+D)" } else { "Marquer cette page (Ctrl+D)" }))
                    .on_mouse_down(MouseButton::Left, |_, _, cx| cx.stop_propagation())
                    .on_click(cx.listener(move |_, _, _, cx| cx.emit(PdfEvent::Ruban(i)))))
            } else { slot };
            slots.push(slot.into_any_element());
            numeros.push(i);
        }
        if fondus { window.request_animation_frame(); }
        // Ajout lecteur-pdf : pages par rangees (deux pages, livre, ou page par page).
        if en_rangees() {
            let mut reste: std::collections::HashMap<usize, gpui::AnyElement> = numeros.into_iter().zip(slots).collect();
            let n = self.dims.len();
            slots = (premiere..=derniere).map(|r| {
                let (a, b) = pages_de(r, n);
                let h = hauteur_rangee(&self.dims, page_width, r);
                let centre = (h - hauteur_pages(&self.dims, page_width, r)) / 2.0;
                let mut prendre = |i: Option<usize>| match i.and_then(|i| reste.remove(&i)) {
                    Some(e) => e,
                    None => div().w(px(page_width)).flex_shrink_0().into_any_element(),
                };
                let d = div().flex().flex_row().items_start().gap(px(ecart_pages())).flex_shrink_0()
                    .w(px(largeur_rangee(page_width))).h(px(h)).pt(px(centre));
                if deux_pages() { d.child(prendre(a)).child(prendre(b)) } else { d.child(prendre(a)) }.into_any_element()
            }).collect();
        }
        // L'espace entre deux rangees est pose par la colonne : le bloc vide en a deja un.
        let vide = |h: f32| div().flex_shrink_0().w(px(1.0)).h(px((h - ecart_rangees()).max(0.0))).into_any_element();
        if premiere > 0 { slots.insert(0, vide(avant)); }
        if derniere + 1 < nb_rangees(total) { slots.push(vide(apres)); }

        // Click-to-edit page counter: shows "N / total", or the typed digits while
        // editing (Enter jumps, Esc cancels — handled in `on_key_down`).
        let counter_label = match &self.page_input {
            Some(buf) if !buf.is_empty() => format!("{buf} / {total}"),
            Some(_) => format!("⌷ / {total}"),
            None => format!("{} / {total}", current + 1),
        };
        let editing = self.page_input.is_some();
        let counter = div()
            .id("pdf-page-counter")
            .min_w(px(78.0))
            .flex()
            .items_center()
            .justify_center()
            .px(px(8.0))
            .py(px(1.0))
            .rounded(px(4.0))
            .border_1()
            .border_color(if editing {
                style.header_fg
            } else {
                style.border
            })
            .text_color(style.header_muted)
            .cursor_pointer()
            .hover(|s| s.bg(style.placeholder_bg))
            .child(counter_label)
            .on_click(cx.listener(|this, _, window, cx| {
                this.page_input.get_or_insert_with(String::new);
                window.focus(&this.focus, cx);
                cx.notify();
            }))
            .tooltip(self.tip("Aller à la page (G)"));

        // The table-of-contents toggle sits at the left, next to the title, since the
        // panel opens on that side. Only shown when the PDF has an outline.
        let toc_toggle = self.has_outline().then(|| {
            let toc_bg = if self.toc_open {
                style.placeholder_bg
            } else {
                Hsla { a: 0.0, ..style.bg }
            };
            self.control("pdf-toc", "≡")
                .bg(toc_bg)
                .on_click(cx.listener(|this, _, _window, cx| this.toggle_toc(cx)))
                .tooltip(self.tip("Table des matières (T)"))
        });

        // Header: [☰] filename · N pages … (spacer) … page nav · zoom.
        let header = div()
            .flex_shrink_0()
            .px(px(16.0))
            .py(px(6.0))
            .border_b_1()
            .border_color(style.border)
            .flex()
            .flex_row()
            .items_center()
            .gap_2()
            .text_size(px(12.0))
            .text_color(style.header_fg)
            .children(toc_toggle)
            .child(format!("{name}"))
            .child(
                div()
                    .text_color(style.header_muted)
                    .child(format!("· {total} pages")),
            )
            .child(div().flex_1())
            .child(
                self.control("pdf-prev", "‹")
                    .on_click(cx.listener(|this, _, _window, cx| this.prev_page(cx)))
                    .tooltip(self.tip("Page précédente (Gauche)")),
            )
            .child(counter)
            .child(
                self.control("pdf-next", "›")
                    .on_click(cx.listener(|this, _, _window, cx| this.next_page(cx)))
                    .tooltip(self.tip("Page suivante (Droite)")),
            )
            .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(style.border))
            .child(
                self.control("pdf-zoom-out", "−")
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_out(cx)))
                    .tooltip(self.tip("Zoom arrière (-)")),
            )
            .child(
                self.control(
                    "pdf-zoom-reset",
                    format!("{}%", (self.zoom * 100.0).round() as i32),
                )
                .on_click(cx.listener(|this, _, _window, cx| this.reset_zoom(cx)))
                .tooltip(self.tip("Zoom 100 % (Ctrl+0)")),
            )
            .child(
                self.control("pdf-zoom-in", "+")
                    .on_click(cx.listener(|this, _, _window, cx| this.zoom_in(cx)))
                    .tooltip(self.tip(if cfg!(target_os = "macos") {
                        "Zoom in (⌘+)"
                    } else {
                        "Zoom in (Ctrl+=)"
                    })),
            )
            .child(div().w(px(1.0)).h(px(14.0)).mx(px(4.0)).bg(style.border))
            .child({
                let mut c = self
                    .control("pdf-fit-width", "↔")
                    .on_click(cx.listener(|this, _, _window, cx| this.fit_width(cx)))
                    .tooltip(self.tip("Ajuster à la largeur (W)"));
                if self.fit == Some(FitMode::Width) {
                    c = c.bg(style.placeholder_bg);
                }
                c
            })
            .child({
                let mut c = self
                    .control("pdf-fit-page", "⤢")
                    .on_click(cx.listener(|this, _, _window, cx| this.fit_page(cx)))
                    .tooltip(self.tip("Page entière (P)"));
                if self.fit == Some(FitMode::Page) {
                    c = c.bg(style.placeholder_bg);
                }
                c
            });

        // Open popovers (color row, find bar), stacked top to bottom under the
        // header's right end so they never overlap each other.
        #[cfg(feature = "markup")]
        let mut popovers: Vec<gpui::AnyElement> = Vec::new();

        // Highlight-mode toggle + color picker (markup): the pen turns drag-to-select
        // on and pops a palette down; the active color shows as a chip beneath it.
        #[cfg(feature = "markup")]
        let header = {
            let mark_bg = if self.selecting {
                style.placeholder_bg
            } else {
                Hsla { a: 0.0, ..style.bg }
            };
            let active = self.active_color_hsla();
            let pen = div()
                .id("pdf-mark")
                .flex()
                .flex_col()
                .items_center()
                .justify_center()
                .gap(px(1.0))
                .min_w(px(20.0))
                .px(px(6.0))
                .py(px(1.0))
                .rounded(px(4.0))
                .cursor_pointer()
                .text_color(style.header_fg)
                .bg(mark_bg)
                .hover(|s| s.bg(style.placeholder_bg))
                .child("Sélection")
                .child(div().w(px(12.0)).h(px(2.0)).rounded(px(1.0)).bg(active))
                .on_click(cx.listener(|this, _, _window, cx| this.toggle_select_mode(cx)))
                .tooltip(self.tip("Sélectionner du texte, puis Ctrl+C pour copier (Ctrl+Maj+H)"));
            // Color-picker row, joining the popover stack below the header.
            if self.palette_open && !self.palette.is_empty() {
                let mut row = div()
                    .flex()
                    .flex_row()
                    .gap_1()
                    .p(px(5.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(style.border)
                    .bg(solid(style.surface));
                for (i, (name, color)) in self.palette.iter().enumerate() {
                    let selected = i == self.active_color;
                    let color = *color;
                    row = row.child(
                        div()
                            .id(SharedString::from(format!("pdf-swatch-{i}")))
                            .w(px(16.0))
                            .h(px(16.0))
                            .rounded(px(8.0))
                            .bg(color)
                            .border_2()
                            .border_color(if selected {
                                style.header_fg
                            } else {
                                Hsla { a: 0.0, ..style.bg }
                            })
                            .cursor_pointer()
                            // Swatch names drop below the row, onto the find bar
                            // when that's open too.
                            .tooltip(self.tip_if(!self.find_open(), name.clone()))
                            .on_click(cx.listener(move |this, _, _window, cx| {
                                this.active_color = i;
                                this.selecting = true;
                                this.palette_open = false;
                                cx.notify();
                            })),
                    );
                }
                popovers.push(row.into_any_element());
            }

            header.child(div().flex().flex_row().gap(px(2.0)).child(pen))
        };

        // Find toggle (search): a magnifier that opens the find bar.
        #[cfg(feature = "search")]
        let header = {
            let bg = if self.search_open {
                style.placeholder_bg
            } else {
                Hsla { a: 0.0, ..style.bg }
            };
            header.child(
                self.control("pdf-find", "Rechercher")
                    .bg(bg)
                    .on_click(cx.listener(|this, _, _window, cx| this.toggle_search(cx)))
                    .tooltip(self.tip("Rechercher (Ctrl+F)")),
            )
        };

        let root = div()
            .track_focus(&self.focus)
            .when(self.pose, |d| d.cursor(gpui::CursorStyle::Crosshair))
            // Ajout lecteur-pdf : boutons « precedent / suivant » de la souris.
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Back), cx.listener(|this, _, _, cx| this.retour(cx)))
            .on_mouse_down(MouseButton::Navigate(gpui::NavigationDirection::Forward), cx.listener(|this, _, _, cx| this.avancer(cx)))
            .size_full()
            .flex()
            .flex_col()
            .bg(style.bg)
            // Click the viewer to focus it (so keyboard shortcuts work); a mouse-down
            // on a page also starts a drag selection — a highlight in highlight
            // mode, else text to copy.
            .on_mouse_down(
                MouseButton::Left,
                cx.listener(|this, _ev: &MouseDownEvent, window, cx| {
                    #[cfg(feature = "markup")]
                    if std::mem::take(&mut this.pose) {
                        match this.point_to_page(_ev.position) {
                            Some((pg, n)) => cx.emit(PdfEvent::Commenter(pg, n.x, n.y)),
                            None => cx.emit(PdfEvent::Commenter(usize::MAX, 0.0, 0.0)),
                        }
                        cx.stop_propagation();
                        cx.notify();
                        return;
                    }
                    window.focus(&this.focus, cx);
                    #[cfg(feature = "markup")]
                    {
                        this.text_sel = None;
                        if let Some((pg, n)) = this.point_to_page(_ev.position) {
                            this.ensure_page_text(pg, cx);
                            this.sel_drag = Some((pg, n, n));
                        }
                        cx.notify();
                    }
                }),
            )
            .on_key_down(cx.listener(|this, ev: &KeyDownEvent, _window, cx| {
                // Une saisie dans la page garde toutes ses touches.
                if this.editeur.is_some() || this.editeur_trace.is_some() { return; }
                let key = ev.keystroke.key.as_str();
                this.derniere_touche = Some((key.to_string(), std::time::Instant::now()));
                // Alt+Gauche / Alt+Droite : revenir / repartir apres un saut.
                if ev.keystroke.modifiers.alt && (key == "left" || key == "right") {
                    if key == "left" { this.retour(cx) } else { this.avancer(cx) }
                    return;
                }
                if key == "escape" && this.text_sel.is_some() && !this.search_open {
                    this.text_sel = None;
                    cx.notify();
                    return;
                }
                // Page-number entry mode swallows keys until Enter/Esc.
                if this.page_input.is_some() {
                    match key {
                        "escape" => {
                            this.page_input = None;
                            cx.notify();
                        }
                        "enter" => {
                            let n = this
                                .page_input
                                .as_deref()
                                .and_then(|s| s.trim().parse::<usize>().ok());
                            this.page_input = None;
                            if let Some(n) = n
                                && !this.dims.is_empty()
                            {
                                this.go_to_page(n.saturating_sub(1).min(this.dims.len() - 1), cx);
                            }
                            cx.notify();
                        }
                        "backspace" => {
                            if let Some(b) = this.page_input.as_mut() {
                                b.pop();
                            }
                            cx.notify();
                        }
                        k if k.len() == 1 && k.chars().all(|c| c.is_ascii_digit()) => {
                            if let Some(b) = this.page_input.as_mut()
                                && b.len() < 7
                            {
                                b.push_str(k);
                            }
                            cx.notify();
                        }
                        _ => {}
                    }
                    return;
                }
                let secondary = ev.keystroke.modifiers.secondary(cx);
                // ⌘⌥G: jump to a page (focus the page-number field to type into).
                if secondary && ev.keystroke.modifiers.alt && key == "g" {
                    this.page_input.get_or_insert_with(String::new);
                    cx.notify();
                    return;
                }
                #[cfg(feature = "search")]
                {
                    // ⌘F toggles the find bar; ⌘G / ⌘⇧G step matches (bar open or not).
                    if secondary && key == "f" {
                        this.toggle_search(cx);
                        return;
                    }
                    if secondary && key == "g" {
                        if ev.keystroke.modifiers.shift {
                            this.prev_match(cx);
                        } else {
                            this.next_match(cx);
                        }
                        return;
                    }
                    // While the bar is open, type to edit the query and Enter/⇧Enter to
                    // step matches. Keys we don't consume (arrows, PageUp/Down…) fall
                    // through, so the page still scrolls with the bar open.
                    if this.search_open {
                        match key {
                            "escape" => {
                                this.close_search(cx);
                                return;
                            }
                            "enter" => {
                                if ev.keystroke.modifiers.shift {
                                    this.prev_match(cx);
                                } else {
                                    this.next_match(cx);
                                }
                                return;
                            }
                            "backspace" => {
                                this.search_query.pop();
                                this.on_search_query_changed(cx);
                                return;
                            }
                            _ => {
                                // Ajout lecteur-pdf : sous Windows, le caractere tape n'est pas
                                // toujours fourni ; on se rabat alors sur le nom de la touche.
                                let m = &ev.keystroke.modifiers;
                                let secours = if m.control || m.alt || m.platform {
                                    None
                                } else if key == "space" {
                                    Some(" ".to_string())
                                } else if key.chars().count() == 1 {
                                    Some(key.to_string())
                                } else {
                                    None
                                };
                                if let Some(ch) = ev
                                    .keystroke
                                    .key_char
                                    .clone()
                                    .filter(|s| !s.is_empty() && !s.chars().any(char::is_control))
                                    .or(secours)
                                {
                                    this.search_query.push_str(&ch);
                                    this.on_search_query_changed(cx);
                                    return;
                                }
                            }
                        }
                    }
                }
                // ⌘⇧H: toggle highlight mode.
                #[cfg(feature = "markup")]
                if secondary && ev.keystroke.modifiers.shift && key == "h" {
                    this.toggle_select_mode(cx);
                    return;
                }
                // ⌘C: copy the selected text.
                #[cfg(feature = "markup")]
                if secondary
                    && key == "c"
                    && let Some((pg, a, b)) = this.text_sel
                    && let Some(TextSlot::Ready(pt)) = this.page_text.get(&pg)
                    && let Some(text) = pt.selected_text(a, b)
                {
                    cx.write_to_clipboard(gpui::ClipboardItem::new_string(text));
                    return;
                }
                // Raccourcis ajoutes pour le lecteur : fleches, espace, lettres.
                let shift = ev.keystroke.modifiers.shift;
                let defiler = |this: &mut Self, d: f32, cx: &mut Context<Self>| this.glisser_de(d, cx);
                if !secondary && !ev.keystroke.modifiers.alt {
                    match key {
                        "right" => { this.next_page(cx); return; }
                        "left" => { this.prev_page(cx); return; }
                        "down" => { defiler(this, -80.0, cx); return; }
                        "up" => { defiler(this, 80.0, cx); return; }
                        "space" => {
                            let h = f32::from(this.scroll.bounds().size.height) * 0.9;
                            defiler(this, if shift { h } else { -h }, cx);
                            return;
                        }
                        "+" | "=" => { this.zoom_in(cx); return; }
                        "-" => { this.zoom_out(cx); return; }
                        "w" => { this.fit_width(cx); return; }
                        "p" => { this.fit_page(cx); return; }
                        "t" => { this.toggle_toc(cx); return; }
                        "r" if shift => { this.tourner_gauche(cx); return; }
                        "r" => { this.tourner(cx); return; }
                        "g" => { this.page_input.get_or_insert_with(String::new); cx.notify(); return; }
                        _ => {}
                    }
                }
                match key {
                    "pagedown" => this.next_page(cx),
                    "pageup" => this.prev_page(cx),
                    "home" => this.go_to_page(0, cx),
                    "end" => {
                        let last = this.dims.len().saturating_sub(1);
                        this.go_to_page(last, cx);
                    }
                    "=" | "+" if secondary => this.zoom_in(cx),
                    "-" if secondary => this.zoom_out(cx),
                    "0" if secondary => this.reset_zoom(cx),
                    _ => {}
                }
            }));

        // Highlight-mode drag handlers (markup): update the selection on move, and on
        // release resolve it to a quote and hand it to the host to store.
        #[cfg(feature = "markup")]
        let root = root
            .on_mouse_move(cx.listener(|this, ev: &MouseMoveEvent, _window, cx| {
                let Some((pg, start, _)) = this.sel_drag else {
                    return;
                };
                if let Some((p, n)) = this.point_to_page(ev.position)
                    && p == pg
                {
                    this.sel_drag = Some((pg, start, n));
                    cx.notify();
                }
            }))
            .on_mouse_up(
                MouseButton::Left,
                cx.listener(|this, _ev, window, cx| {
                    let Some((pg, a, b)) = this.sel_drag.take() else {
                        return;
                    };
                    // Require a real drag: a bare click (or tiny jitter) must not create a
                    // highlight. Threshold is in normalized page coords (~a few pixels).
                    const MIN_DRAG: f32 = 0.005;
                    if (a.x - b.x).abs() < MIN_DRAG && (a.y - b.y).abs() < MIN_DRAG {
                        cx.notify();
                        return;
                    }
                    // Ajout lecteur-pdf : une selection de texte reste affichee, avec sa barre
                    // d'actions (copier, surligner, chercher...). Seul le mode zone cree directement.
                    if !this.area_mode {
                        this.text_sel = Some((pg, a, b));
                        cx.notify();
                        return;
                    }
                    if this.area_mode {
                        if let Some(cb) = this.on_create_area.clone() {
                            let color = this.active_color_name();
                            cb(pg, norm_rect_between(a, b), color, window, cx);
                        }
                        cx.notify();
                        return;
                    }
                    let sel = match this.page_text.get(&pg) {
                        Some(TextSlot::Ready(pt)) => pt.select(a, b),
                        _ => None,
                    };
                    if let Some(sel) = sel
                        && let Some(cb) = this.on_create.clone()
                    {
                        let color = this.active_color_name();
                        cb(pg, sel.quote, sel.occurrence, color, window, cx);
                    }
                    cx.notify();
                }),
            );

        // Find bar (search): a floating bar with the query, match count, and
        // prev/next/close, last in the popover stack.
        #[cfg(feature = "search")]
        if self.search_open && self.show_header {
            let count = if self.search_query.trim().is_empty() {
                // Empty query: the field already shows the "Find…" placeholder, so the
                // count reads "0 / 0" rather than repeating it.
                "0 / 0".to_string()
            } else if self
                .page_text
                .values()
                .any(|s| matches!(s, TextSlot::Loading))
            {
                "searching…".to_string()
            } else if self.matches.is_empty() {
                "no results".to_string()
            } else {
                format!(
                    "{} / {}",
                    self.current_match.map_or(0, |i| i + 1),
                    self.matches.len()
                )
            };
            let has_query = !self.search_query.is_empty();
            // Query field with a caret. It's static: a blinking caret would need either a
            // focused text widget or a per-frame animation that re-renders the whole
            // viewer; the viewer captures keystrokes directly instead.
            let field = div()
                .min_w(px(120.0))
                .flex()
                .flex_row()
                .items_center()
                .gap(px(1.0));
            let caret = || {
                div()
                    .w(px(1.5))
                    .h(px(13.0))
                    .rounded(px(1.0))
                    .bg(style.header_fg)
            };
            let field = if has_query {
                field
                    .text_color(style.header_fg)
                    .child(SharedString::from(self.search_query.clone()))
                    .child(caret())
            } else {
                field
                    .child(caret())
                    .child(div().text_color(style.header_muted).child("Rechercher…"))
            };
            popovers.push(
                div()
                    .flex()
                    .flex_row()
                    .items_center()
                    .gap_2()
                    .px(px(8.0))
                    .py(px(4.0))
                    .rounded(px(6.0))
                    .border_1()
                    .border_color(style.border)
                    .bg(solid(style.surface))
                    .text_size(px(12.0))
                    .child(field)
                    .child(div().text_color(style.header_muted).child(count))
                    .child(
                        self.control("pdf-find-prev", "‹")
                            .on_click(cx.listener(|this, _, _w, cx| this.prev_match(cx)))
                            .tooltip(self.tip_if(true, "Previous match (⇧⏎ / ⌘⇧G)")),
                    )
                    .child(
                        self.control("pdf-find-next", "›")
                            .on_click(cx.listener(|this, _, _w, cx| this.next_match(cx)))
                            .tooltip(self.tip_if(true, "Next match (⏎ / ⌘G)")),
                    )
                    .child(
                        self.control("pdf-find-close", "✕")
                            .on_click(cx.listener(|this, _, _w, cx| this.close_search(cx)))
                            .tooltip(self.tip_if(true, "Close (Esc)")),
                    )
                    .into_any_element(),
            );
        }

        // The popover stack, deferred so it paints over the page area below the
        // header.
        #[cfg(feature = "markup")]
        let root = if popovers.is_empty() {
            root
        } else {
            root.child(deferred(
                div()
                    .absolute()
                    .top(px(if self.show_header { 44.0 } else { 8.0 }))
                    .right(px(12.0))
                    .flex()
                    .flex_col()
                    .items_end()
                    .gap(px(4.0))
                    .children(popovers),
            ))
        };

        // Custom overlay scrollbar: a draggable thumb floating over the viewport's
        // right edge. `None` when the whole document fits (or before first layout), so
        // it only appears when there's something to scroll. The track is transparent
        // and event-transparent (no id/handlers) — only the thumb is grabbable.
        let scrollbar = self.scrollbar_metrics().filter(|_| !self.hote).map(|m| {
            let thumb_bg = Hsla {
                a: 0.45,
                ..style.header_muted
            };
            let thumb_hover = Hsla {
                a: 0.75,
                ..style.header_muted
            };
            div()
                .absolute()
                .top_0()
                .right_0()
                .w(px(SCROLLBAR_W))
                .h(px(m.track_h))
                .child(
                    div()
                        .id("pdf-scrollbar-thumb")
                        .absolute()
                        .top(px(m.thumb_top))
                        .right(px(2.0))
                        .w(px(SCROLLBAR_W - 4.0))
                        .h(px(m.thumb_h))
                        .rounded(px((SCROLLBAR_W - 4.0) / 2.0))
                        .bg(thumb_bg)
                        .hover(|h| h.bg(thumb_hover))
                        .cursor_pointer()
                        .on_mouse_down(
                            MouseButton::Left,
                            cx.listener(|this, ev: &MouseDownEvent, window, cx| {
                                // Remember where on the thumb we grabbed so it tracks the
                                // cursor without jumping; stop propagation so the viewer's
                                // root mouse-down doesn't also start a highlight selection.
                                if let Some(m) = this.scrollbar_metrics() {
                                    window.focus(&this.focus, cx);
                                    this.scrollbar_drag =
                                        Some(f32::from(ev.position.y) - m.track_top - m.thumb_top);
                                }
                                cx.stop_propagation();
                            }),
                        )
                        // `on_drag` + `on_drag_move` (not a bounds-gated root
                        // `on_mouse_move`) so the thumb keeps following the cursor even
                        // when it leaves the element — or the window — mid-drag.
                        .on_drag(ScrollbarDrag, |_, _, _, cx| {
                            cx.stop_propagation();
                            cx.new(|_| ScrollbarDrag)
                        })
                        .on_drag_move(cx.listener(
                            |this, e: &gpui::DragMoveEvent<ScrollbarDrag>, _window, cx| {
                                let Some(grab) = this.scrollbar_drag else {
                                    return;
                                };
                                let Some(m) = this.scrollbar_metrics() else {
                                    return;
                                };
                                if m.thumb_max_travel <= 0.0 {
                                    return;
                                }
                                let pointer = f32::from(e.event.position.y);
                                let thumb_top =
                                    (pointer - m.track_top - grab).clamp(0.0, m.thumb_max_travel);
                                let scroll_y = thumb_top / m.thumb_max_travel * m.max_scroll;
                                this.scroll.set_offset(point(px(0.0), px(-scroll_y)));
                                cx.notify();
                            },
                        )),
                )
        });

        // "Scroll to top": a floating button over the page area, shown once scrolled
        // down past half a viewport. Jumps to the document top (also bound to Home).
        let scroll_top_btn = {
            let viewport_h = f32::from(self.scroll.bounds().size.height);
            let scroll_y = f32::from(-self.scroll.offset().y).max(0.0);
            (!self.hote && viewport_h > 1.0 && scroll_y > viewport_h * 0.5).then(|| {
                div()
                    .id("pdf-scroll-top")
                    .absolute()
                    .bottom(px(16.0))
                    .right(px(SCROLLBAR_W + 10.0))
                    .size(px(34.0))
                    .rounded(px(17.0))
                    .flex()
                    .items_center()
                    .justify_center()
                    .text_size(px(16.0))
                    .bg(solid(style.surface))
                    .text_color(style.header_fg)
                    .border_1()
                    .border_color(style.border)
                    .shadow_md()
                    .cursor_pointer()
                    .hover(|s| s.bg(style.placeholder_bg))
                    .child(gpui::svg().path("i/haut.svg").size(px(15.0)).text_color(style.header_fg))
                    .tooltip(self.tip("Revenir en haut (Début)"))
                    .on_click(cx.listener(|this, _, _window, cx| this.go_to_page(0, cx)))
            })
        };

        // Table-of-contents panel: a scrollable, indented outline; click an entry to
        // jump to its page. Built only when toggled open + the PDF has an outline.
        let toc_t = self.toc_progres();
        let toc_panel = (toc_t > 0.0 && (self.has_outline() || self.auto_toc)).then(|| {
            let mut col = div()
                .id("pdf-toc")
                .flex_shrink_0()
                .w(px(TOC_L))
                .h_full()
                .overflow_y_scroll()
                .border_r_1()
                .border_color(style.border)
                .bg(style.bg)
                .py(px(6.0));
            // Ajout lecteur-pdf : signets en tete de la table des matieres.
            if !self.signets.is_empty() {
                col = col.child(div().px(px(12.0)).pt(px(4.0)).pb(px(2.0)).text_size(px(11.0)).text_color(style.header_muted).child("Signets"));
                for (k, p) in self.signets.clone().into_iter().enumerate() {
                    col = col.child(
                        div().id(("signet", k)).px(px(12.0)).py(px(4.0)).text_size(px(12.0)).text_color(style.header_fg)
                            .cursor_pointer().hover(|s| s.bg(style.placeholder_bg))
                            .child(format!("Page {}", p + 1))
                            .on_click(cx.listener(move |this, _, _, cx| this.go_to_page(p, cx))),
                    );
                }
                col = col.child(div().mx(px(12.0)).my(px(6.0)).h(px(1.0)).bg(style.border));
            }
            if self.auto_toc {
                let msg = if !self.auto_toc_fait {
                    "Analyse du document…"
                } else if self.outline.is_empty() {
                    "Aucun titre détecté dans ce document."
                } else {
                    "Générée automatiquement (ce PDF n'a pas de signets)"
                };
                col = col.child(div().px(px(10.0)).pt(px(2.0)).pb(px(6.0)).text_size(px(11.0)).text_color(style.header_muted).child(msg));
            }
            for (i, item) in self.outline.iter().enumerate() {
                let page = item.page;
                let muted = page.is_none();
                let mut row = div()
                    .id(SharedString::from(format!("pdf-toc-{i}")))
                    .pl(px(10.0 + item.level as f32 * 14.0))
                    .pr(px(10.0))
                    .py(px(3.0))
                    .text_size(px(12.0))
                    .text_color(if muted {
                        style.header_muted
                    } else {
                        style.header_fg
                    })
                    .child(item.title.clone());
                // Resolvable entries are clickable (jump to the page); unresolved ones
                // (named destinations) are shown muted and inert.
                if !muted {
                    row = row
                        .rounded(px(4.0))
                        .cursor_pointer()
                        .hover(|h| h.bg(style.placeholder_bg))
                        .on_click(cx.listener(move |this, _, _window, cx| {
                            if let Some(p) = page {
                                this.go_to_page(p, cx);
                            }
                        }));
                }
                col = col.child(row);
            }
            // Ajout lecteur-pdf : le panneau s'ouvre et se ferme en glissant ; son contenu garde
            // sa largeur (pas de texte qui se recompose pendant l'animation).
            div().flex_shrink_0().w(px(TOC_L * toc_t)).h_full().overflow_hidden().child(col)
        });

        let page_large = largeur_rangee(self.page_width()) + PAGE_GAP * 2.0 > f32::from(self.scroll.bounds().size.width) && f32::from(self.scroll.bounds().size.width) > 0.0;
        let root = if self.show_header { root.child(header) } else { root };
        // Ajout lecteur-pdf : inscription au systeme de saisie de texte (lettres tapees).
        let root = root.child(
            gpui::canvas(|_, _, _| (), {
                let ent = cx.entity();
                let focus = self.focus.clone();
                move |bounds, _, window, cx| {
                    window.handle_input(&focus, gpui::ElementInputHandler::new(bounds, ent.clone()), cx);
                }
            })
            .absolute()
            .size_full(),
        );
        root
            .child(
                // Content row: the optional TOC panel beside the scrollable page column.
                div()
                    .flex_1()
                    .min_h_0()
                    .min_w_0()
                    .w_full()
                    .flex()
                    .flex_row()
                    .children(toc_panel)
                    .child(
                        // A relative wrapper so the scrollbar can float over the scroll
                        // area's right edge without taking layout space (overlay scrollbar).
                        div()
                            .relative()
                            .flex_1()
                            .min_h_0()
                            .min_w_0()
                            .overflow_hidden()
                            .child(
                                div()
                                    .id("pdf-scroll")
                                    .size_full()
                                    // Ajout lecteur-pdf : defilement horizontal quand la page
                                    // zoomee depasse la largeur de la fenetre.
                                    .overflow_scroll()
                                    .track_scroll(&self.scroll)
                                    // The page column lives directly on the scroll element
                                    // (not nested) so each page is a tracked scroll item —
                                    // `point_to_page` reads real bounds via `bounds_for_item`.
                                    .flex()
                                    .flex_col()
                                    .map(|d| if page_large { d.items_start().px(px(PAGE_GAP)) } else { d.items_center() })
                                    .gap(px(ecart_rangees()))
                                    .py(px(marge_haut()))
                                    // Scrolling doesn't re-run render on its own; notify so
                                    // the next frame re-runs `ensure_window` + page counter.
                                    .on_scroll(cx.listener(|_this, _ev, _window, cx| {
                                        cx.notify();
                                    }))
                                    .children(slots),
                            )
                            // Ajout lecteur-pdf : la molette est captee AVANT le defilement natif, sans
                            // calque par-dessus les pages (les clics et la selection passent normalement).
                            // Crans de souris = defilement anime ; Maj + molette = lateral.
                            .child(
                                gpui::canvas(|b, window, _| window.insert_hitbox(b, gpui::HitboxBehavior::Normal), {
                                    let ent = cx.entity().downgrade();
                                    let toc = false;
                                    move |bornes, zone: gpui::Hitbox, window, _| {
                                        let ent = ent.clone();
                                        window.on_mouse_event(move |ev: &gpui::ScrollEvent, phase, window, cx| {
                                            // Un panneau pose par-dessus (parametres, menu) garde la molette pour lui.
                                            if phase != gpui::DispatchPhase::Capture || !bornes.contains(&ev.position) || !zone.should_handle_scroll(window) {
                                                return;
                                            }
                                            // Au-dessus de la table des matieres : c'est elle qui defile.
                                            if toc && f32::from(ev.position.x - bornes.origin.x) < TOC_L {
                                                return;
                                            }
                                            let _ = ent.update(cx, |this, cx| {
                                                let d = ev.delta.pixel_delta(window.line_height());
                                        let dx = if f32::from(d.x).abs() > 0.0 { f32::from(d.x) } else if ev.modifiers.shift { f32::from(d.y) } else { 0.0 };
                                        // Ajout lecteur-pdf : Ctrl + molette = zoom autour du pointeur.
                                        if ev.modifiers.control {
                                            let dy = f32::from(d.y);
                                            if dy != 0.0 {
                                                if dy < 0.0 && this.hote && this.zoom_factor() <= MIN_ZOOM + 0.01 {
                                                    cx.emit(PdfEvent::Ensemble);
                                                    cx.stop_propagation();
                                                    return;
                                                }
                                                this.fit = None;
                                                let p = ev.position - bornes.origin;
                                                let z = this.zoom_factor() * (dy * 0.0022).clamp(-0.25, 0.25).exp();
                                                this.zoomer(z, Some((f32::from(p.x), f32::from(p.y))), cx);
                                            }
                                            cx.stop_propagation();
                                            return;
                                        }
                                        // Ajout lecteur-pdf : « une page a la fois » : chaque cran tourne une page.
                                        this.activer();
                                        let tient = hauteur_pages(&this.dims, this.page_width(), rangee_de(this.current_page_index())) <= haut_vue() + 1.0;
                                        if this.page_par_page() && tient && dx == 0.0 && !ev.modifiers.control {
                                            let dy = f32::from(d.y);
                                            if dy.abs() > 0.5 {
                                                if this.dernier_cran.is_none_or(|t| t.elapsed().as_millis() > 260) {
                                                    this.dernier_cran = Some(std::time::Instant::now());
                                                    if dy < 0.0 { this.next_page(cx) } else { this.prev_page(cx) }
                                                }
                                                cx.stop_propagation();
                                                return;
                                            }
                                        }
                                        // Ajout lecteur-pdf : molette de souris (par crans) = defilement anime,
                                        // comme Quiet. Le pave tactile (deja continu) garde le defilement natif.
                                        if dx == 0.0 && !ev.modifiers.control && matches!(ev.delta, gpui::ScrollDelta::Lines(_)) {
                                            let dy = f32::from(d.y) * 1.4;
                                            if dy != 0.0 {
                                                this.glisser_de(dy, cx);
                                                cx.stop_propagation();
                                                return;
                                            }
                                        }
                                        if dx == 0.0 {
                                            return;
                                        }
                                        let vue = f32::from(this.scroll.bounds().size.width);
                                        let max_x = (largeur_rangee(this.page_width()) + PAGE_GAP * 2.0 - vue).max(0.0);
                                        let off = this.scroll.offset();
                                        let x = (f32::from(off.x) + dx).clamp(-max_x, 0.0);
                                        this.scroll.set_offset(point(px(x), off.y));
                                        cx.stop_propagation();
                                        cx.notify();
                                            });
                                        });
                                    }
                                })
                                // Sans ancrage, le calque se placait sous la vue et ne captait rien.
                                .absolute().top_0().left_0()
                                .size_full(),
                            )
                            .children(scrollbar)
                            .children(scroll_top_btn),
                    ),
            )
            .into_any_element()
    }
}

/// The terminal-failure pane: the file name stays in the tab; the pane says
/// why the viewer is empty (instead of an eternal "Loading PDF…").
fn load_failed(
    style: PdfStyle,
    err: SharedString,
    open_external: Option<OpenExternalFn>,
) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .flex_col()
        .gap(px(6.))
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(
            div()
                .text_color(style.placeholder_fg)
                .child("Ce document ne s'ouvre pas"),
        )
        .child(
            div()
                .text_size(px(12.))
                .text_color(style.placeholder_fg)
                .max_w(px(520.))
                .child(err),
        )
        // Graceful hand-off: the file may still open fine in the OS viewer
        // (unsupported encryption handler, exotic features).
        .children(open_external.map(|handler| {
            div()
                .id("pdf-open-external")
                .mt(px(8.))
                .px(px(10.))
                .py(px(4.))
                .rounded(px(5.))
                .border_1()
                .border_color(style.border)
                .text_size(px(12.))
                .text_color(style.header_fg)
                .cursor_pointer()
                .hover(|s| s.bg(style.placeholder_bg))
                .child("Ouvrir avec un autre programme")
                .on_click(move |_, window, cx| handler(window, cx))
        }))
}

fn loading(style: PdfStyle) -> impl IntoElement {
    div()
        .size_full()
        .flex()
        .items_center()
        .justify_center()
        .bg(style.bg)
        .child(div().text_color(style.placeholder_fg).child("Chargement…"))
}

/// `c` at full opacity: floating surfaces (tooltips, the popover stack, the
/// scroll-to-top button) take the viewer background without its alpha, so a
/// host with a translucent viewer still gets readable popovers.
///
/// Ajout lecteur-pdf : une teinte presque transparente (noir a 5 %) deviendrait un aplat noir.
fn solid(c: Hsla) -> Hsla {
    debug_assert!(c.a > 0.5, "teinte transparente prise pour une couleur pleine");
    Hsla { a: 1.0, ..c }
}

/// A minimal themed tooltip view — gpui's `.tooltip()` takes any view, and we don't
/// pull in a UI crate just for one label.
struct Tip {
    text: SharedString,
    fg: Hsla,
    bg: Hsla,
}

impl Render for Tip {
    fn render(&mut self, _window: &mut Window, _cx: &mut Context<Self>) -> impl IntoElement {
        // gpui anchors the tooltip's top-left at the mouse position (+1px), i.e. *inside*
        // the hovered control. A transparent top padding on the root shifts the visible
        // box down to clear the control + its bar/header padding. (Padding is applied to
        // a `layout_as_root` element; a top *margin* on the root is ignored.)
        if self.text.is_empty() {
            return div();
        }
        div().pt(px(22.0)).child(
            div()
                .px(px(8.0))
                .py(px(4.0))
                .rounded(px(6.0))
                .bg(self.bg)
                .text_color(self.fg)
                .text_size(px(12.0))
                .child(self.text.clone()),
        )
    }
}

/// Mac shortcut glyphs (`⇧⌘X`) as this platform writes them (`Ctrl+Shift+X`);
/// unchanged on macOS. Rewrites every shortcut inside `s`, so whole tooltips
/// like "Zoom in (⌘+)" pass through.
fn platform_keys(s: &str) -> String {
    if cfg!(target_os = "macos") {
        return s.to_string();
    }
    let mut out = String::new();
    let (mut ctrl, mut alt, mut shift) = (false, false, false);
    for c in s.chars() {
        match c {
            '⌘' | '⌃' => ctrl = true,
            '⌥' => alt = true,
            '⇧' => shift = true,
            _ => {
                for (on, name) in [(ctrl, "Ctrl+"), (alt, "Alt+"), (shift, "Shift+")] {
                    if on {
                        out.push_str(name);
                    }
                }
                (ctrl, alt, shift) = (false, false, false);
                out.push(c);
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    #[test]
    fn is_pdf_sees_through_url_queries() {
        assert!(super::is_pdf("report.pdf"));
        assert!(super::is_pdf("Report.PDF "));
        assert!(super::is_pdf("https://x.test/report.pdf?v=2"));
        assert!(!super::is_pdf("report.pdf.png"));
        assert!(!super::is_pdf("a.png?name=report.pdf"));
    }

    use super::*;

    #[test]
    fn detects_pdf_extension() {
        assert!(is_pdf("a.pdf"));
        assert!(is_pdf("images/B.PDF"));
        assert!(!is_pdf("a.png"));
        assert!(!is_pdf("notapdf"));
    }

    // 10 US-Letter-ish pages (portrait): disp_h = 820 * 11/8.5 ≈ 1061.2 px each.
    fn letter_pages(n: usize) -> Vec<(f32, f32)> {
        vec![(8.5, 11.0); n]
    }

    #[test]
    fn window_at_top_covers_first_pages_plus_margin() {
        let dims = letter_pages(10);
        // Top of the document, ~900px viewport → page 0 visible, ±MARGIN(3).
        assert_eq!(keep_window(&dims, PAGE_WIDTH, 0.0, 900.0), (0, 3));
    }

    #[test]
    fn window_follows_scroll() {
        let dims = letter_pages(10);
        // Scrolled into page 2 (page tops ≈ 16, 1087, 2158, …).
        assert_eq!(keep_window(&dims, PAGE_WIDTH, 2200.0, 900.0), (0, 5));
    }

    #[test]
    fn window_clamps_at_the_end() {
        let dims = letter_pages(10);
        // Scrolled near the bottom: last pages, end clamped to the final index.
        let (start, end) = keep_window(&dims, PAGE_WIDTH, 9000.0, 900.0);
        assert_eq!(end, 9);
        assert!(start >= 5);
    }

    #[test]
    fn empty_doc_is_safe() {
        assert_eq!(keep_window(&[], PAGE_WIDTH, 0.0, 900.0), (0, 0));
    }

    #[test]
    fn current_page_tracks_scroll() {
        let dims = letter_pages(10);
        assert_eq!(current_page(&dims, PAGE_WIDTH, 0.0), 0);
        // Page tops ≈ 16, 1087, 2158; scrolled to 2200 sits in page 2.
        assert_eq!(current_page(&dims, PAGE_WIDTH, 2200.0), 2);
    }

    #[test]
    fn page_top_y_accumulates() {
        let dims = letter_pages(10);
        assert_eq!(page_top_y(&dims, PAGE_WIDTH, 0), PAGE_PAD_Y);
        // page 1 top = pad + one page height + gap.
        let expected = PAGE_PAD_Y + display_height((8.5, 11.0), PAGE_WIDTH) + PAGE_GAP;
        assert!((page_top_y(&dims, PAGE_WIDTH, 1) - expected).abs() < 0.01);
    }

    #[test]
    fn zoom_widens_layout() {
        let dims = letter_pages(3);
        // A wider column pushes later pages further down.
        let one = page_top_y(&dims, PAGE_WIDTH, 2);
        let two = page_top_y(&dims, PAGE_WIDTH * 2.0, 2);
        assert!(two > one);
    }

    #[test]
    fn render_scale_scales_with_dpi_quality_and_clamps() {
        // US-Letter (612pt) at base width, native (1×): ~1.34.
        let s = render_scale(PAGE_WIDTH, 1.0, 1.0, 612.0);
        assert!((s - 1.339).abs() < 0.01);
        // 2× display ratio doubles it.
        assert!((render_scale(PAGE_WIDTH, 2.0, 1.0, 612.0) - 2.0 * s).abs() < 0.01);
        // Quality multiplies too.
        assert!((render_scale(PAGE_WIDTH, 1.0, 2.0, 612.0) - 2.0 * s).abs() < 0.01);
        // Clamped at the top end.
        assert_eq!(render_scale(PAGE_WIDTH, 4.0, 3.0, 100.0), MAX_RENDER_SCALE);
        // Zero-width page falls back, never divides by zero.
        assert_eq!(render_scale(PAGE_WIDTH, 2.0, 1.0, 0.0), 1.5);
    }
}

// Ajout lecteur-pdf : permet a l'application de donner le focus clavier au viewer.
impl gpui::Focusable for PdfView {
    fn focus_handle(&self, _cx: &App) -> FocusHandle {
        self.focus.clone()
    }
}

// Ajout lecteur-pdf : etat lisible par l'application, pour sa propre barre d'outils.
impl PdfView {
    pub fn set_header_visible(&mut self, visible: bool, cx: &mut Context<Self>) {
        self.show_header = visible;
        cx.notify();
    }
    pub fn is_loaded(&self) -> bool { !self.dims.is_empty() }
    pub fn page_count(&self) -> usize { self.dims.len() }
    pub fn current_page_number(&self) -> usize {
        if self.dims.is_empty() { 0 } else { self.current_page_index() + 1 }
    }
    /// Zoom vise (celui d'arrivee pendant une animation).
    pub fn zoom_factor(&self) -> f32 { self.zoom_anime.map(|a| a.vers).unwrap_or(self.zoom) }
    pub fn fits_width(&self) -> bool { matches!(self.fit, Some(FitMode::Width)) }
    pub fn fits_page(&self) -> bool { matches!(self.fit, Some(FitMode::Page)) }
    pub fn is_toc_open(&self) -> bool { self.toc_open }
    pub fn is_search_open(&self) -> bool { self.search_open }
    pub fn is_selecting(&self) -> bool { self.selecting }
    pub fn page_input_text(&self) -> Option<String> { self.page_input.clone() }
    pub fn start_page_input(&mut self, cx: &mut Context<Self>) {
        self.page_input.get_or_insert_with(String::new);
        cx.notify();
    }
}
// Ajout lecteur-pdf : etat de la recherche, pour l'afficher dans la barre de l'application.
impl PdfView {
    pub fn search_query_text(&self) -> String { self.search_query.clone() }
    pub fn search_status(&self) -> String {
        if self.search_query.trim().is_empty() {
            String::new()
        } else if self.page_text.values().any(|s| matches!(s, TextSlot::Loading)) {
            "Recherche…".to_string()
        } else if self.matches.is_empty() {
            "Aucun résultat".to_string()
        } else {
            format!("{} / {}", self.current_match.map_or(0, |i| i + 1), self.matches.len())
        }
    }
}
// Ajout lecteur-pdf : table des matieres automatique pour les PDF sans signets.
impl PdfView {
    fn lancer_toc_auto(&mut self, cx: &mut Context<Self>) {
        let Some(pdf) = self.pdf.clone() else { return };
        self.auto_toc = true;
        let n = self.dims.len();
        cx.spawn(async move |this, cx| {
            // Page par page : on ne garde que les lignes, jamais tout le texte.
            // Un gros livre se lit en quatre parts a la fois.
            let ex = cx.background_executor().clone();
            let part = n.div_ceil(4).max(1);
            let parts: Vec<_> = (0..n).step_by(part).map(|debut| {
                let pdf = pdf.clone();
                ex.spawn(async move {
                    let mut lignes = Vec::new();
                    for p in debut..(debut + part).min(n) {
                        if let Some(pt) = extract_page_text(&pdf, p) {
                            lignes.extend(pt.lignes().into_iter().map(|l| (p, l)));
                        }
                    }
                    lignes
                })
            }).collect();
            let mut lignes = Vec::new();
            for p in parts { lignes.extend(p.await); }
            let items = ex.spawn(async move {
                let mut items = construire_sommaire(lignes, n);
                // Un titre courant, repete en haut des pages, n'est pas un titre de chapitre.
                let mut vus = std::collections::HashMap::<String, usize>::new();
                for i in &items { *vus.entry(i.title.clone()).or_default() += 1; }
                items.retain(|i| vus[&i.title] <= 3);
                items
            }).await;
            let _ = this.update(cx, |this, cx| {
                this.outline = items;
                this.auto_toc_fait = true;
                cx.notify();
            });
        })
        .detach();
    }
}

/// Niveau d'un titre numerote ("3", "3.1", "IV."...), sinon None.
fn numerotation(s: &str) -> Option<usize> {
    let tete = s.split_whitespace().next()?;
    let reste = s[tete.len()..].trim_start();
    if !reste.chars().next().is_some_and(char::is_alphabetic) {
        return None;
    }
    let t = tete.trim_end_matches('.');
    let parts: Vec<&str> = t.split('.').collect();
    if parts.is_empty() || parts.len() > 4 {
        return None;
    }
    if parts.iter().all(|p| !p.is_empty() && p.len() <= 3 && p.chars().all(|c| c.is_ascii_digit())) {
        return Some(parts.len() - 1);
    }
    let romain = |p: &str| !p.is_empty() && p.len() <= 5 && p.chars().all(|c| "IVXLC".contains(c));
    (parts.len() == 1 && romain(parts[0]) && tete.ends_with('.')).then_some(0)
}

fn construire_sommaire(lignes: Vec<(usize, crate::text::LigneTexte)>, pages: usize) -> Vec<OutlineItem> {
    use std::collections::HashMap;
    // Taille du corps de texte : mediane ponderee par le nombre de caracteres.
    let mut tailles: Vec<(f32, usize)> = lignes.iter()
        .map(|(_, l)| (l.taille, l.texte.chars().count()))
        .filter(|(_, n)| *n >= 20)
        .collect();
    if tailles.is_empty() {
        return Vec::new();
    }
    tailles.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
    let total: usize = tailles.iter().map(|t| t.1).sum();
    let mut cumul = 0;
    let mut corps = tailles[0].0;
    for (t, n) in &tailles {
        cumul += n;
        if cumul * 2 >= total {
            corps = *t;
            break;
        }
    }
    // En-tetes et pieds de page repetes : a ignorer.
    let mut freq: HashMap<String, usize> = HashMap::new();
    for (_, l) in &lignes {
        *freq.entry(l.texte.to_lowercase()).or_default() += 1;
    }
    let seuil_rep = 3.max(pages / 4);
    // Document a titres numerotes : les autres lignes doivent etre nettement plus grandes.
    let avec_numeros = lignes.iter().filter(|(_, l)| numerotation(&l.texte).is_some() && l.taille >= corps * 1.04 && !l.texte.split_whitespace().last().is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()))).count() >= 3;

    struct Cand { page: usize, texte: String, taille: f32, y: f32, num: Option<usize> }
    let mut cands: Vec<Cand> = Vec::new();
    for (page, l) in lignes {
        let n = l.texte.chars().count();
        if !(2..=110).contains(&n) || !l.texte.chars().any(char::is_alphabetic) {
            continue;
        }
        if freq.get(&l.texte.to_lowercase()).copied().unwrap_or(0) > seuil_rep {
            continue;
        }
        let num = numerotation(&l.texte);
        // Lignes d'un sommaire imprime ("1 Definition .... 2") : ignorees.
        let finit_par_nombre = l.texte.split_whitespace().last().is_some_and(|w| w.chars().all(|c| c.is_ascii_digit()));
        if num.is_some() && finit_par_nombre {
            continue;
        }
        // Formules et phrases : pas des titres.
        let lettres = l.texte.chars().filter(|c| c.is_alphabetic()).count();
        let visibles = l.texte.chars().filter(|c| !c.is_whitespace()).count().max(1);
        let symboles = l.texte.chars().filter(|c| "=+−×·(){}[]<>|∑∫".contains(*c)).count();
        if lettres * 100 / visibles < 70 || symboles >= 2 {
            continue;
        }
        if l.texte.ends_with(',') || l.texte.ends_with(';') || (l.texte.chars().next().is_some_and(char::is_lowercase) && l.taille < corps * 1.3) {
            continue;
        }
        let grand = l.taille >= corps * if avec_numeros { 1.35 } else { 1.18 } || (num.is_some() && l.taille >= corps * 1.18);
        let titre_num = num.is_some() && l.taille >= corps * 1.04 && n <= 90 && !l.texte.ends_with('.');
        if !(grand || titre_num) {
            continue;
        }
        // Titre sur deux lignes : on fusionne avec le precedent.
        if let Some(prev) = cands.last_mut() {
            if prev.page == page && num.is_none() && (prev.taille - l.taille).abs() <= prev.taille * 0.04
                && l.y - prev.y < prev.taille * 2.6 && prev.texte.chars().count() + n < 160 {
                prev.texte.push(' ');
                prev.texte.push_str(&l.texte);
                prev.y = l.y;
                continue;
            }
        }
        cands.push(Cand { page, texte: l.texte, taille: l.taille, y: l.y, num });
    }
    // Niveaux : numerotation si presente, sinon taille (plus grand = niveau 0).
    let mut paliers: Vec<f32> = Vec::new();
    for c in &cands {
        if !paliers.iter().any(|p| (p - c.taille).abs() <= p * 0.04) {
            paliers.push(c.taille);
        }
    }
    paliers.sort_by(|a, b| b.partial_cmp(a).unwrap_or(std::cmp::Ordering::Equal));
    cands.into_iter().take(400).map(|c| {
        let niveau = c.num.unwrap_or_else(|| {
            paliers.iter().position(|p| (p - c.taille).abs() <= p * 0.04).unwrap_or(0).min(2)
        });
        OutlineItem { title: c.texte, level: niveau.min(3), page: Some(c.page) }
    }).collect()
}
// Ajout lecteur-pdf : les lettres tapees arrivent par ici sous Windows.
impl gpui::EntityInputHandler for PdfView {
    fn text_for_range(&mut self, _: std::ops::Range<usize>, _: &mut Option<std::ops::Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> { None }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<gpui::UTF16Selection> { None }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<std::ops::Range<usize>> { None }
    fn unmark_text(&mut self, _: &mut Window, _: &mut Context<Self>) {}
    fn replace_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: &mut Window, cx: &mut Context<Self>) {
        self.saisie_texte(text, cx);
    }
    fn replace_and_mark_text_in_range(&mut self, _: Option<std::ops::Range<usize>>, text: &str, _: Option<std::ops::Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        self.saisie_texte(text, cx);
    }
    fn bounds_for_range(&mut self, _: std::ops::Range<usize>, _: gpui::Bounds<gpui::Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<gpui::Bounds<gpui::Pixels>> { None }
    fn character_index_for_point(&mut self, _: gpui::Point<gpui::Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> { None }
}

impl PdfView {
    fn saisie_texte(&mut self, text: &str, cx: &mut Context<Self>) {
        if text.is_empty() || text.chars().any(char::is_control) {
            return;
        }
        // Deja traitee comme touche (KeyDown) a l'instant : on ne la traite pas deux fois.
        if let Some((k, quand)) = &self.derniere_touche {
            let meme = text.eq_ignore_ascii_case(k) || (k == "space" && text == " ");
            if meme && quand.elapsed() < std::time::Duration::from_millis(80) {
                return;
            }
        }
        if let Some(b) = self.page_input.as_mut() {
            for c in text.chars().filter(|c| c.is_ascii_digit()) {
                if b.len() < 7 { b.push(c); }
            }
            cx.notify();
            return;
        }
        #[cfg(feature = "search")]
        if self.search_open {
            self.search_query.push_str(text);
            self.on_search_query_changed(cx);
            return;
        }
        // Raccourcis a une lettre (Maj+R tourne dans l'autre sens).
        if text == "R" { return self.tourner_gauche(cx); }
        match text.to_lowercase().as_str() {
            "w" => self.fit_width(cx),
            "p" => self.fit_page(cx),
            "t" => self.toggle_toc(cx),
            "r" => self.tourner(cx),
            "g" => self.start_page_input(cx),
            "+" | "=" => self.zoom_in(cx),
            "-" => self.zoom_out(cx),
            " " => {
                let h = f32::from(self.scroll.bounds().size.height) * 0.9;
                self.glisser_de(-h, cx);
            }
            _ => {}
        }
    }
}

/// Ajout lecteur-pdf : encode un texte pour une adresse web.
fn encoder_url(s: &str) -> String {
    let s: String = s.split_whitespace().collect::<Vec<_>>().join(" ");
    s.bytes().take(1500).map(|b| match b {
        b'A'..=b'Z' | b'a'..=b'z' | b'0'..=b'9' | b'-' | b'_' | b'.' | b'~' => (b as char).to_string(),
        b' ' => "+".to_string(),
        _ => format!("%{:02X}", b),
    }).collect()
}
