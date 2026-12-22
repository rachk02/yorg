//! **Text layer** (`markup` feature): pull a page's text and per-glyph rectangles
//! out of the PDF by running a custom [`hayro`] [`Device`] over it — no
//! rasterization, no heavyweight PDF library (only `kurbo` geometry, already in
//! hayro's tree).
//!
//! This is the substrate for text-anchored markup. A host can take a quote stored in
//! a note, [`PageText::locate`] it on the page, and draw a highlight over the
//! returned rectangles — all in **normalized** (0..1) page coordinates, so it's
//! independent of zoom and display DPI. Matching ignores whitespace, so a quote
//! survives the small spacing quirks of PDF text extraction.

use hayro::hayro_interpret::font::{Glyph, GlyphRun};
use hayro::hayro_interpret::hayro_cmap::BfString;
use hayro::hayro_interpret::{
    BlendMode, ClipPath, Context, Device, DrawMode, DrawProps, Image, ImageDrawProps,
    InterpreterCache, InterpreterSettings, SoftMask, TransformExt, interpret_page,
};
use kurbo::{BezPath, Point, Rect, Shape};

use crate::Document;

/// A rectangle in normalized page coordinates: each component is a fraction (0..1) of
/// the page's width/height, origin at the top-left. Resolution- and zoom-independent,
/// so a host maps it to the on-screen page rect at paint time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormRect {
    pub x: f32,
    pub y: f32,
    pub w: f32,
    pub h: f32,
}

impl NormRect {
    fn right(&self) -> f32 {
        self.x + self.w
    }
    fn bottom(&self) -> f32 {
        self.y + self.h
    }
    fn center_y(&self) -> f32 {
        self.y + self.h / 2.0
    }
}

/// A point in normalized page coordinates (0..1 of width/height, top-left origin).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct NormPoint {
    pub x: f32,
    pub y: f32,
}

/// The result of a drag selection: the selected text (as a single-line quote), which
/// occurrence of that quote on the page it is (so it re-locates unambiguously), and
/// the rects to draw while selecting.
#[derive(Clone, Debug)]
pub struct Selection {
    pub quote: String,
    pub occurrence: usize,
    pub rects: Vec<NormRect>,
}

/// Squared distance from a normalized point to a rect (0 if inside).
fn dist2(p: NormPoint, r: NormRect) -> f32 {
    let dx = (r.x - p.x).max(p.x - r.right()).max(0.0);
    let dy = (r.y - p.y).max(p.y - r.bottom()).max(0.0);
    dx * dx + dy * dy
}

/// One extracted glyph cluster: its text (usually one char; a ligature may be
/// several) and its bounding rect on the page.
struct Run {
    text: String,
    rect: NormRect,
}

/// A device that ignores everything except glyphs, recording each one's unicode text
/// and normalized bounding rect — the entire text layer in one interpret pass.
struct Collector {
    runs: Vec<Run>,
    page_w: f32,
    page_h: f32,
}

impl<'a> Device<'a> for Collector {
    fn draw_path(&mut self, _: &BezPath, _: DrawProps<'a>, _: &DrawMode) {}
    fn push_clip_path(&mut self, _: &ClipPath) {}
    fn push_transparency_group(&mut self, _: f32, _: Option<SoftMask<'a>>, _: BlendMode) {}
    fn draw_image(&mut self, _: Image<'a, '_>, _: ImageDrawProps<'a>) {}
    fn pop_clip(&mut self) {}
    fn pop_transparency_group(&mut self) {}

    fn draw_glyph_run(
        &mut self,
        run: &GlyphRun<'_, 'a>,
        props: DrawProps<'a>,
        // Note: we record *all* glyphs, including `Invisible` ones — that's the
        // searchable text layer over scanned/OCR'd page images.
        _draw_mode: &DrawMode,
    ) {
        for glyph in run.glyphs() {
            // Mirrors hayro's own renderer: text space → device.
            self.glyph(glyph, props.transform * glyph.transform());
        }
    }
}

impl Collector {
    fn glyph(&mut self, glyph: &Glyph<'_>, m: kurbo::Affine) {
        let text = match glyph.as_unicode() {
            Some(BfString::Char(c)) => c.to_string(),
            Some(BfString::String(s)) => s,
            None => return, // no unicode → can't match against a quote; skip
        };
        // On-page bbox: the glyph outline transformed by `m`. Device space here is
        // page points with a top-left origin (we run at scale 1 with
        // `initial_transform(true)`).
        // Keep the PDF's own whitespace glyphs (normalized to one space): they mark
        // real word boundaries, so words aren't run together and — crucially — a font's
        // intra-word letter-spacing isn't mistaken for a space. They have no outline,
        // so use a thin box at the pen origin.
        let (text, bbox) = if text.chars().all(char::is_whitespace) {
            let p = m.translation();
            (" ".to_string(), Rect::new(p.x, p.y, p.x + 1.0, p.y + 1.0))
        } else {
            let bbox = match glyph {
                Glyph::Outline(o) => {
                    // Transform the glyph-space bbox corners by `m`, take their extent.
                    let gb = o.outline().bounding_box();
                    let corners = [
                        m * Point::new(gb.x0, gb.y0),
                        m * Point::new(gb.x1, gb.y0),
                        m * Point::new(gb.x1, gb.y1),
                        m * Point::new(gb.x0, gb.y1),
                    ];
                    let mut min = corners[0];
                    let mut max = corners[0];
                    for c in &corners[1..] {
                        min.x = min.x.min(c.x);
                        min.y = min.y.min(c.y);
                        max.x = max.x.max(c.x);
                        max.y = max.y.max(c.y);
                    }
                    Rect::new(min.x, min.y, max.x, max.y)
                }
                // Type3 glyphs (rare: procedural/bitmap) — point box at the pen origin.
                Glyph::Type3(_) => {
                    let p = m.translation();
                    Rect::new(p.x, p.y - 1.0, p.x + 1.0, p.y)
                }
            };
            (text, bbox)
        };
        if self.page_w <= 0.0 || self.page_h <= 0.0 {
            return;
        }
        let rect = NormRect {
            x: (bbox.x0 as f32 / self.page_w).clamp(0.0, 1.0),
            y: (bbox.y0 as f32 / self.page_h).clamp(0.0, 1.0),
            w: ((bbox.x1 - bbox.x0) as f32 / self.page_w).clamp(0.0, 1.0),
            h: ((bbox.y1 - bbox.y0) as f32 / self.page_h).clamp(0.0, 1.0),
        };
        self.runs.push(Run { text, rect });
    }
}

/// Extract the text layer of page `index` (0-based). Runs a non-rasterizing
/// interpret pass — cheaper than rendering, but still parses the page, so a host
/// should cache the result. Returns `None` if the page doesn't exist.
pub fn extract_page_text(doc: &Document, index: usize) -> Option<PageText> {
    let page = doc.pages().get(index)?;
    let (page_w, page_h) = page.render_dimensions();
    // Scale 1 + `initial_transform(true)` → device space is page points, top-left
    // origin, which we normalize by the page size.
    let initial = page.initial_transform(true).to_kurbo();
    let cache = InterpreterCache::new();
    let mut ctx = Context::new(
        initial,
        Rect::new(0.0, 0.0, page_w as f64, page_h as f64),
        &cache,
        page.xref(),
        InterpreterSettings::default(),
    );
    let mut collector = Collector {
        runs: Vec::new(),
        page_w,
        page_h,
    };
    interpret_page(page, &mut ctx, &mut collector);
    Some(PageText::new(collector.runs))
}

/// A page's extracted text: the runs in draw order, plus a whitespace-stripped,
/// lowercased index for robust quote matching.
pub struct PageText {
    runs: Vec<Run>,
    /// Lowercased, whitespace-removed concatenation of every run's text — what
    /// [`locate`](PageText::locate) searches.
    letters: String,
    /// `owner[b]` is the run index that produced byte `b` of `letters` (byte-aligned,
    /// so byte offsets from `find` / slicing map straight to runs, even across
    /// multi-byte chars).
    owner: Vec<usize>,
}

impl PageText {
    fn new(runs: Vec<Run>) -> Self {
        let mut letters = String::new();
        let mut owner = Vec::new();
        for (ri, run) in runs.iter().enumerate() {
            for ch in run.text.chars() {
                if ch.is_whitespace() {
                    continue;
                }
                for lc in ch.to_lowercase() {
                    let before = letters.len();
                    letters.push(lc);
                    // One owner entry per *byte*, so byte indices from `find` /
                    // slicing line up with `owner` even for multi-byte (non-ASCII)
                    // chars — otherwise a byte index can land mid-char and panic.
                    for _ in before..letters.len() {
                        owner.push(ri);
                    }
                }
            }
        }
        Self {
            runs,
            letters,
            owner,
        }
    }

    /// Whether the page has any extractable text (false for pure scans with no OCR
    /// layer — the host should then fall back to area markup).
    pub fn is_empty(&self) -> bool {
        self.runs.is_empty()
    }

    /// The whitespace-stripped, lowercased search key for `s` — the same normalization
    /// `letters` is built with, so a key produced here matches against it.
    fn search_key(s: &str) -> String {
        s.chars()
            .filter(|c| !c.is_whitespace())
            .flat_map(|c| c.to_lowercase())
            .collect()
    }

    /// A readable reconstruction of the page text (spaces inserted on horizontal
    /// gaps, newlines on baseline changes). For search / display — `locate` uses the
    /// whitespace-insensitive index instead.
    pub fn text(&self) -> String {
        Self::join_runs(&self.runs, true)
    }

    /// Walk `runs`, appending each run's text with a break inserted between two *real*
    /// glyphs (the PDF's own space glyphs carry word breaks, so spaces are excluded from
    /// the compare — an unreliable space rect mustn't force a break). With `newlines`, a
    /// baseline change becomes a newline and a horizontal gap a space (the readable
    /// reconstruction); without it, either one becomes a single space (the one-line join).
    fn join_runs(runs: &[Run], newlines: bool) -> String {
        // Ajout lecteur-pdf : 1er passage, lignes et ecart habituel entre lettres par ligne,
        // pour reconnaitre les espaces que le PDF ne contient pas (ex. "ofthe").
        let mut line_of = vec![0usize; runs.len()];
        let mut stats: Vec<(f32, Vec<f32>)> = Vec::new();
        let mut cur = 0usize;
        let mut prev_i: Option<usize> = None;
        for (i, r) in runs.iter().enumerate() {
            if r.text == " " {
                line_of[i] = cur;
                continue;
            }
            if let Some(pi) = prev_i {
                let p = &runs[pi];
                let lh = r.rect.h.max(p.rect.h).max(stats.get(cur).map_or(0.0, |s| s.0)).max(0.001);
                if (r.rect.center_y() - p.rect.center_y()).abs() > lh * 0.6 {
                    cur += 1;
                } else if let Some(s) = stats.get_mut(cur) {
                    s.1.push(r.rect.x - p.rect.right());
                }
            }
            while stats.len() <= cur {
                stats.push((0.0, Vec::new()));
            }
            if r.text.chars().all(char::is_alphanumeric) {
                stats[cur].0 = stats[cur].0.max(r.rect.h);
            }
            line_of[i] = cur;
            prev_i = Some(i);
        }
        let seuils: Vec<f32> = stats
            .iter_mut()
            .map(|(taille, ecarts)| {
                ecarts.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
                let mediane = ecarts.get(ecarts.len() / 2).copied().unwrap_or(0.0).max(0.0);
                (*taille * 0.22).max(mediane * 2.2 + *taille * 0.02)
            })
            .collect();

        let mut out = String::new();
        let mut prev: Option<(usize, &Run)> = None;
        for (i, run) in runs.iter().enumerate() {
            if let Some((pi, p)) = prev
                && run.text != " "
                && p.text != " "
            {
                let line_h = run.rect.h.max(p.rect.h).max(stats.get(line_of[pi]).map_or(0.0, |s| s.0)).max(0.001);
                let new_line = (run.rect.center_y() - p.rect.center_y()).abs() > line_h * 0.6;
                // Pas d'espace avant une ponctuation, apres une ouverture, ni dans un nombre (1.2).
                let ponct_apres = run.text.starts_with(|c: char| ".,;:!?)]}%’”'\"".contains(c));
                let ouvrant = p.text.ends_with(|c: char| "([{“‘".contains(c));
                let avant = out.chars().rev().nth(p.text.chars().count());
                let nombre = (p.text == "." || p.text == ",")
                    && run.text.starts_with(|c: char| c.is_ascii_digit())
                    && avant.is_some_and(|c| c.is_ascii_digit());
                let seuil = seuils.get(line_of[pi]).copied().unwrap_or(line_h * 0.6);
                // Les chiffres occupent tous la meme place : le 1, plus etroit, laisse un vide qui
                // n'est pas une espace (« 2016 » se lisait « 20 1 6 »).
                let chiffres = p.text.ends_with(|c: char| c.is_ascii_digit()) && run.text.starts_with(|c: char| c.is_ascii_digit());
                let seuil = if chiffres { seuil.max(stats.get(line_of[pi]).map_or(0.0, |s| s.0) * 0.5) } else { seuil };
                let gap = !new_line && !ponct_apres && !ouvrant && !nombre && run.rect.x - p.rect.right() > seuil;
                if newlines {
                    if new_line {
                        out.push('\n');
                    } else if gap && !out.ends_with(|c: char| c.is_whitespace()) {
                        out.push(' ');
                    }
                } else if new_line || gap {
                    out.push(' ');
                }
            }
            out.push_str(&run.text);
            prev = Some((i, run));
        }
        out
    }
    /// Locate the `occurrence`-th (0-based) case- and whitespace-insensitive match of
    /// `needle` on the page and return one normalized rect per line it spans (so a
    /// wrapped quote highlights as multiple line boxes). Empty if not found.
    pub fn locate(&self, needle: &str, occurrence: usize) -> Vec<NormRect> {
        let key = Self::search_key(needle);
        if key.is_empty() {
            return Vec::new();
        }
        // Find the nth occurrence's byte range in `letters`.
        let mut from = 0;
        let mut hit = None;
        for _ in 0..=occurrence {
            match self.letters[from..].find(&key) {
                Some(rel) => {
                    let start = from + rel;
                    hit = Some(start);
                    from = start + 1;
                }
                None => {
                    hit = None;
                    break;
                }
            }
        }
        let Some(start) = hit else {
            return Vec::new();
        };
        let end = start + key.len();
        // Map the matched byte range to the set of runs it covers (in order).
        let mut run_ids: Vec<usize> = self.owner[start..end].to_vec();
        run_ids.dedup();
        self.group_lines(&run_ids)
    }

    /// Every (non-overlapping) case- and whitespace-insensitive match of `needle` on
    /// the page, each as one normalized rect per line it spans (for find-in-PDF).
    /// Matches are returned in reading order. (`search` feature.)
    #[cfg(feature = "search")]
    pub fn find_matches(&self, needle: &str) -> Vec<Vec<NormRect>> {
        let key = Self::search_key(needle);
        if key.is_empty() {
            return Vec::new();
        }
        let mut out = Vec::new();
        let mut from = 0;
        while let Some(rel) = self.letters[from..].find(&key) {
            let start = from + rel;
            let end = start + key.len();
            let mut run_ids: Vec<usize> = self.owner[start..end].to_vec();
            run_ids.dedup();
            out.push(self.group_lines(&run_ids));
            from = end; // non-overlapping
        }
        out
    }

    /// Merge a set of run indices into one rect per text line (runs sharing a
    /// baseline), so a multi-line match yields one box per line.
    fn group_lines(&self, run_ids: &[usize]) -> Vec<NormRect> {
        // Les espaces (boites d'un point sur la ligne de base) ne dessinent rien.
        let mut rects: Vec<NormRect> = run_ids.iter().filter(|&&i| self.runs[i].text != " ").map(|&i| self.runs[i].rect).collect();
        // Reading order: top-to-bottom, then left-to-right.
        rects.sort_by(|a, b| {
            a.y.partial_cmp(&b.y)
                .unwrap_or(std::cmp::Ordering::Equal)
                .then(a.x.partial_cmp(&b.x).unwrap_or(std::cmp::Ordering::Equal))
        });
        let mut lines: Vec<NormRect> = Vec::new();
        for r in rects {
            if let Some(last) = lines.last_mut() {
                let line_h = last.h.max(r.h).max(0.001);
                if (r.center_y() - last.center_y()).abs() <= line_h * 0.6 {
                    // Same line — extend the union.
                    let x = last.x.min(r.x);
                    let y = last.y.min(r.y);
                    let right = last.right().max(r.right());
                    let bottom = last.bottom().max(r.bottom());
                    *last = NormRect {
                        x,
                        y,
                        w: right - x,
                        h: bottom - y,
                    };
                    continue;
                }
            }
            lines.push(r);
        }
        lines
    }

    /// The index of the run nearest a normalized point (0 distance if inside it).
    fn nearest_run(&self, p: NormPoint) -> Option<usize> {
        self.runs
            .iter()
            .enumerate()
            .min_by(|(_, a), (_, b)| {
                dist2(p, a.rect)
                    .partial_cmp(&dist2(p, b.rect))
                    .unwrap_or(std::cmp::Ordering::Equal)
            })
            .map(|(i, _)| i)
    }

    /// The text of runs `lo..=hi` joined into one line (gaps and line breaks become
    /// spaces), suitable for storing as a one-line quote.
    fn runs_text(&self, lo: usize, hi: usize) -> String {
        let out = Self::join_runs(&self.runs[lo..=hi], false);
        // Collapse recorded + inserted spaces to single spaces, trim.
        out.split_whitespace().collect::<Vec<_>>().join(" ")
    }

    /// Which occurrence (0-based) of `quote` on the page the run at `lo` begins — so
    /// the stored highlight re-locates to the right match.
    fn occurrence_at(&self, lo: usize, quote: &str) -> usize {
        let key = Self::search_key(quote);
        if key.is_empty() {
            return 0;
        }
        let start = self.owner.iter().position(|&r| r == lo).unwrap_or(0);
        self.letters
            .get(..start)
            .map_or(0, |s| s.matches(&key).count())
    }

    /// The text a drag from `from` to `to` covers, for copying: line breaks kept,
    /// each line's spaces collapsed. `None` if there's no text there.
    pub fn selected_text(&self, from: NormPoint, to: NormPoint) -> Option<String> {
        let i0 = self.nearest_run(from)?;
        let i1 = self.nearest_run(to)?;
        let raw = Self::join_runs(&self.runs[i0.min(i1)..=i0.max(i1)], true);
        let text = raw
            .lines()
            .map(|l| l.split_whitespace().collect::<Vec<_>>().join(" "))
            .collect::<Vec<_>>()
            .join("\n");
        (!text.trim().is_empty()).then_some(text)
    }

    /// Resolve a drag from `from` to `to` into a [`Selection`]: the run range between
    /// the nearest glyphs (draw order ≈ reading order), its one-line quote, the
    /// occurrence index, and the rects to draw. `None` if there's no text or the
    /// selection is empty.
    pub fn select(&self, from: NormPoint, to: NormPoint) -> Option<Selection> {
        let i0 = self.nearest_run(from)?;
        let i1 = self.nearest_run(to)?;
        let (lo, hi) = (i0.min(i1), i0.max(i1));
        let quote = self.runs_text(lo, hi);
        if quote.trim().is_empty() {
            return None;
        }
        let occurrence = self.occurrence_at(lo, &quote);
        let rects = self.selection_rects(lo, hi);
        Some(Selection {
            quote,
            occurrence,
            rects,
        })
    }
}

// ---------- Ajout lecteur-pdf : selection facon Quiet, adaptee au PDF ----------
impl PageText {
    /// Ligne de chaque run (espaces rattaches a la ligne en cours) et boite de chaque ligne.
    fn line_boxes(&self) -> (Vec<usize>, Vec<NormRect>) {
        struct L { x0: f32, x1: f32, top: f32, bottom: f32, size: f32, cy: f32 }
        let mut of = vec![usize::MAX; self.runs.len()];
        let mut lines: Vec<L> = Vec::new();
        for (i, r) in self.runs.iter().enumerate() {
            if r.text == " " {
                if !lines.is_empty() { of[i] = lines.len() - 1; }
                continue;
            }
            let rc = r.rect;
            let nouvelle = match lines.last() {
                Some(l) => (rc.center_y() - l.cy).abs() > l.size.max(rc.h).max(0.001) * 0.6,
                None => true,
            };
            if nouvelle {
                lines.push(L { x0: rc.x, x1: rc.right(), top: rc.y, bottom: rc.bottom(), size: rc.h, cy: rc.center_y() });
            } else if let Some(l) = lines.last_mut() {
                l.x0 = l.x0.min(rc.x);
                l.x1 = l.x1.max(rc.right());
                l.top = l.top.min(rc.y);
                l.bottom = l.bottom.max(rc.bottom());
                if r.text.chars().all(char::is_alphanumeric) { l.size = l.size.max(rc.h); }
            }
            of[i] = lines.len() - 1;
        }
        let boxes = lines.iter().map(|l| {
            // Hauteur de ligne reguliere, comme un editeur de texte.
            let h = (l.size * 1.3).max(l.bottom - l.top);
            let c = (l.top + l.bottom) / 2.0;
            NormRect { x: l.x0, y: c - h / 2.0, w: l.x1 - l.x0, h }
        }).collect();
        (of, boxes)
    }

    /// Rectangles d'une selection des runs lo..=hi : premiere ligne depuis le point de
    /// depart, lignes du milieu entieres, derniere ligne jusqu'au point d'arrivee ;
    /// les lignes successives se touchent pour former un seul bloc.
    fn selection_rects(&self, lo: usize, hi: usize) -> Vec<NormRect> {
        let (of, boxes) = self.line_boxes();
        let a = (lo..=hi).find(|&i| self.runs[i].text != " " && of[i] != usize::MAX);
        let b = (lo..=hi).rev().find(|&i| self.runs[i].text != " " && of[i] != usize::MAX);
        let (Some(a), Some(b)) = (a, b) else { return Vec::new() };
        let (la, lb) = (of[a], of[b]);
        let mut out: Vec<NormRect> = Vec::new();
        if la == lb {
            let bx = boxes[la];
            let x0 = self.runs[a].rect.x.min(self.runs[b].rect.x);
            let x1 = self.runs[a].rect.right().max(self.runs[b].rect.right());
            out.push(NormRect { x: x0, y: bx.y, w: x1 - x0, h: bx.h });
        } else {
            for l in la.min(lb)..=la.max(lb) {
                let bx = boxes[l];
                let x0 = if l == la { self.runs[a].rect.x.max(bx.x) } else { bx.x };
                let x1 = if l == lb { self.runs[b].rect.right().min(bx.right()) } else { bx.right() };
                if x1 > x0 { out.push(NormRect { x: x0, y: bx.y, w: x1 - x0, h: bx.h }); }
            }
        }
        // Bloc continu : on comble l'interligne entre deux lignes qui se suivent.
        for k in 1..out.len() {
            let (haut, bas) = (out[k - 1], out[k]);
            let ecart = bas.y - haut.bottom();
            if ecart > 0.0 && ecart < haut.h * 0.9 {
                let milieu = haut.bottom() + ecart / 2.0;
                out[k - 1].h = milieu - haut.y;
                out[k].h = bas.bottom() - milieu;
                out[k].y = milieu;
            }
        }
        out
    }
}
#[cfg(test)]
mod tests {
    use super::*;

    fn run(text: &str, x: f32, y: f32, w: f32, h: f32) -> Run {
        Run {
            text: text.to_string(),
            rect: NormRect { x, y, w, h },
        }
    }

    // "Hello World" on one line, then "second" on the next.
    fn sample() -> PageText {
        PageText::new(vec![
            run("Hello", 0.10, 0.10, 0.10, 0.02),
            run("World", 0.22, 0.10, 0.10, 0.02),
            run("second", 0.10, 0.14, 0.12, 0.02),
        ])
    }

    #[test]
    fn locate_ignores_case_and_whitespace() {
        let pt = sample();
        // "hello world" with a space matches "Hello"+"World" (no space stored).
        let rects = pt.locate("hello world", 0);
        assert_eq!(rects.len(), 1); // one line
        let r = rects[0];
        // Spans from Hello's x to World's right edge.
        assert!((r.x - 0.10).abs() < 1e-4);
        assert!((r.right() - 0.32).abs() < 1e-4);
    }

    #[test]
    fn selected_text_keeps_line_breaks() {
        let pt = sample();
        let from = NormPoint { x: 0.11, y: 0.11 };
        let to = NormPoint { x: 0.2, y: 0.15 };
        assert_eq!(
            pt.selected_text(from, to).as_deref(),
            Some("Hello World\nsecond")
        );
    }

    #[test]
    fn locate_missing_is_empty() {
        assert!(sample().locate("absent", 0).is_empty());
    }

    #[test]
    fn locate_occurrence_index() {
        let pt = PageText::new(vec![
            run("cat", 0.1, 0.1, 0.06, 0.02),
            run("cat", 0.1, 0.2, 0.06, 0.02),
        ]);
        assert_eq!(pt.locate("cat", 0)[0].y, 0.1);
        assert_eq!(pt.locate("cat", 1)[0].y, 0.2);
        assert!(pt.locate("cat", 2).is_empty());
    }

    #[test]
    fn multi_line_match_yields_a_rect_per_line() {
        // "Helloworldsecond" spans two lines (Hello+World on line 1, second on line 2).
        let rects = sample().locate("HelloWorldsecond", 0);
        assert_eq!(rects.len(), 2);
        assert!(rects[0].y < rects[1].y);
    }

    #[test]
    fn le_chiffre_un_ne_coupe_pas_une_annee() {
        let g = |t: &str, x: f32, w: f32| Run { text: t.into(), rect: NormRect { x, y: 0.1, w, h: 0.014 } };
        // Chiffres au pas de 0,010 ; le 1 n'en occupe que 0,004.
        let pt = PageText::new(vec![g("2", 0.1, 0.009), g("0", 0.11, 0.009), g("1", 0.123, 0.004), g("6", 0.13, 0.009)]);
        assert_eq!(pt.text(), "2016");
    }

    #[test]
    fn text_reconstruction_inserts_space_and_newline() {
        let t = sample().text();
        assert_eq!(t, "Hello World\nsecond");
    }

    #[test]
    fn letter_spacing_keeps_words_whole_and_recorded_space_breaks_them() {
        // Tracked "Counters for": the letters have small intra-word gaps that must NOT
        // split (the old 0.25*line_h gap heuristic mis-read them as spaces — "Co u nte
        // rs"), and the PDF's own space glyph (text " ", sitting low at the baseline so
        // its center_y differs from the letters') provides the single word break —
        // without forcing a line break (it must be excluded from the baseline compare).
        let mut runs = Vec::new();
        for (i, c) in "Counters".chars().enumerate() {
            runs.push(run(
                &c.to_string(),
                0.10 + i as f32 * 0.025,
                0.10,
                0.02,
                0.02,
            ));
        }
        runs.push(run(" ", 0.30, 0.125, 0.002, 0.002));
        for (i, c) in "for".chars().enumerate() {
            runs.push(run(
                &c.to_string(),
                0.31 + i as f32 * 0.025,
                0.10,
                0.02,
                0.02,
            ));
        }
        let pt = PageText::new(runs);
        assert_eq!(pt.text(), "Counters for");
        // And a drag across both words yields the same clean, single-spaced quote.
        let sel = pt
            .select(
                NormPoint { x: 0.105, y: 0.11 },
                NormPoint { x: 0.370, y: 0.11 },
            )
            .unwrap();
        assert_eq!(sel.quote, "Counters for");
    }

    #[test]
    fn select_spans_runs_into_a_quote() {
        let pt = sample();
        // Drag from inside "Hello" to inside "World".
        let sel = pt
            .select(
                NormPoint { x: 0.12, y: 0.11 },
                NormPoint { x: 0.27, y: 0.11 },
            )
            .unwrap();
        assert_eq!(sel.quote, "Hello World");
        assert_eq!(sel.occurrence, 0);
        assert_eq!(sel.rects.len(), 1);
    }

    #[test]
    fn select_occurrence_counts_earlier_matches() {
        let pt = PageText::new(vec![
            run("cat", 0.1, 0.1, 0.06, 0.02),
            run("cat", 0.1, 0.2, 0.06, 0.02),
        ]);
        // Selecting the second "cat" reports occurrence 1.
        let sel = pt
            .select(NormPoint { x: 0.12, y: 0.2 }, NormPoint { x: 0.14, y: 0.2 })
            .unwrap();
        assert_eq!(sel.quote, "cat");
        assert_eq!(sel.occurrence, 1);
    }

    #[cfg(feature = "search")]
    #[test]
    fn find_matches_returns_all_occurrences_in_reading_order() {
        let pt = PageText::new(vec![
            run("cat", 0.1, 0.1, 0.06, 0.02),
            run("dog", 0.1, 0.2, 0.06, 0.02),
            run("cat", 0.1, 0.3, 0.06, 0.02),
        ]);
        let ms = pt.find_matches("CAT"); // case-insensitive
        assert_eq!(ms.len(), 2);
        assert_eq!(ms[0][0].y, 0.1); // first occurrence, top
        assert_eq!(ms[1][0].y, 0.3); // second, lower
        assert!(pt.find_matches("zebra").is_empty());
    }
}

// ---------- Ajout lecteur-pdf : lignes de texte pour la table des matieres automatique ----------

/// Une ligne de texte d'une page, avec la hauteur de ses lettres (proche de la taille de police).
pub struct LigneTexte {
    pub texte: String,
    pub taille: f32,
    pub y: f32,
}

fn ligne_depuis(runs: &[&Run]) -> Option<LigneTexte> {
    let mut texte = String::new();
    let mut taille: f32 = 0.0;
    let mut y: f32 = 1.0;
    let mut prev: Option<&Run> = None;
    for r in runs {
        if r.text != " " {
            if r.text.chars().all(char::is_alphanumeric) {
                taille = taille.max(r.rect.h);
            }
            y = y.min(r.rect.y);
            if let Some(p) = prev {
                let lh = r.rect.h.max(p.rect.h).max(0.001);
                if r.rect.x - p.rect.right() > lh * 0.6 && !texte.ends_with(' ') {
                    texte.push(' ');
                }
            }
            prev = Some(r);
        }
        texte.push_str(&r.text);
    }
    let texte = texte.split_whitespace().collect::<Vec<_>>().join(" ");
    (!texte.is_empty() && taille > 0.0).then_some(LigneTexte { texte, taille, y })
}

impl PageText {
    /// Les lignes de la page, dans l'ordre de lecture.
    pub fn lignes(&self) -> Vec<LigneTexte> {
        let mut out = Vec::new();
        let mut cur: Vec<&Run> = Vec::new();
        for run in &self.runs {
            if run.text != " " {
                if let Some(last) = cur.iter().rev().find(|r| r.text != " ") {
                    let lh = run.rect.h.max(last.rect.h).max(0.001);
                    if (run.rect.center_y() - last.rect.center_y()).abs() > lh * 0.6 {
                        if let Some(l) = ligne_depuis(&cur) { out.push(l); }
                        cur.clear();
                    }
                }
            } else if cur.is_empty() {
                continue;
            }
            cur.push(run);
        }
        if let Some(l) = ligne_depuis(&cur) { out.push(l); }
        out
    }
}