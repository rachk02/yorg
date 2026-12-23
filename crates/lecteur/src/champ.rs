//! Champ de saisie sur plusieurs lignes, pour les commentaires. GPUI n'en fournit pas.
//! Le texte arrive par le systeme de saisie de Windows (accents et touches mortes compris).

use std::ops::Range;

use gpui::{TextStyle, 
    div, fill, point, prelude::*, px, relative, size, App, Bounds, ClipboardItem, Context, CursorStyle, Element,
    ElementId, ElementInputHandler, Entity, EntityInputHandler, EventEmitter, FocusHandle, Focusable, GlobalElementId,
    Hsla, InspectorElementId, KeyDownEvent, LayoutId, MouseButton, MouseDownEvent, MouseMoveEvent, Pixels, Point,
    SharedString, Style, TextRun, UTF16Selection, UnderlineStyle, Window, WrappedLine,
};

const POINT: &str = "•";

pub enum EvtChamp {
    Change,
    Quitte,
    /// Entree, dans un champ d'une ligne.
    Valide,
    /// Tab, ou Maj+Tab (vrai).
    Suivant(bool),
}

pub struct Champ {
    focus: FocusHandle,
    texte: String,
    sel: Range<usize>,
    inverse: bool,
    marque: Option<Range<usize>>,
    invite: SharedString,
    pale: Hsla,
    accent: Hsla,
    /// Lignes affichees (une par paragraphe) avec leur debut dans le texte et leur hauteur.
    lignes: Vec<(usize, Pixels, WrappedLine)>,
    bornes: Bounds<Pixels>,
    hl: Pixels,
    glisse: bool,
    /// Mot de passe : affiche en points, jamais copie.
    secret: bool,
    /// Une seule ligne : Entree valide.
    ligne: bool,
    /// Nombre de caracteres accepte.
    max: Option<usize>,
}

impl EventEmitter<EvtChamp> for Champ {}
impl Focusable for Champ {
    fn focus_handle(&self, _: &App) -> FocusHandle { self.focus.clone() }
}

/// Limite de caractere precedente ou suivante. Les accents combinants restent avec leur lettre.
fn combinant(c: char) -> bool {
    matches!(c as u32, 0x300..=0x36f | 0x200d | 0xfe00..=0xfe0f | 0x1f3fb..=0x1f3ff)
}
fn avant(t: &str, i: usize) -> usize {
    let mut k = i;
    while let Some(c) = t[..k].chars().next_back() {
        k -= c.len_utf8();
        if !combinant(c) { break; }
    }
    k
}
fn apres(t: &str, i: usize) -> usize {
    let mut k = i;
    let mut c = t[i..].chars();
    if let Some(x) = c.next() { k += x.len_utf8(); }
    for x in c {
        if !combinant(x) { break; }
        k += x.len_utf8();
    }
    k
}
fn vers_utf8(t: &str, n: usize) -> usize {
    let (mut o, mut u) = (0, 0);
    for c in t.chars() {
        if u >= n { break; }
        u += c.len_utf16();
        o += c.len_utf8();
    }
    o
}
fn vers_utf16(t: &str, o: usize) -> usize {
    t[..o].encode_utf16().count()
}

impl Champ {
    pub fn new(texte: String, invite: &'static str, pale: Hsla, accent: Hsla, cx: &mut Context<Self>) -> Self {
        let n = texte.len();
        Self {
            focus: cx.focus_handle(), texte, sel: n..n, inverse: false, marque: None, invite: invite.into(), pale, accent,
            lignes: Vec::new(), bornes: Bounds::default(), hl: px(18.), glisse: false, secret: false, ligne: false, max: None,
        }
    }
    pub fn secret(mut self) -> Self { self.secret = true; self.une_ligne() }
    pub fn au_plus(mut self, max: Option<usize>) -> Self { self.max = max; self }
    pub fn une_ligne(mut self) -> Self { self.ligne = true; self }
    pub fn vider(&mut self, cx: &mut Context<Self>) { self.texte.clear(); self.aller(0, false, cx); }
    /// Place dans le texte affiche : un mot de passe montre un point par caractere.
    fn vers_affiche(&self, i: usize) -> usize { if self.secret { self.texte[..i].chars().count() * POINT.len() } else { i } }
    fn depuis_affiche(&self, i: usize) -> usize {
        if !self.secret { return i; }
        self.texte.char_indices().nth(i.div_ceil(POINT.len())).map_or(self.texte.len(), |(k, _)| k)
    }
    pub fn texte(&self) -> &str { &self.texte }

    fn curseur(&self) -> usize { if self.inverse { self.sel.start } else { self.sel.end } }
    fn aller(&mut self, i: usize, etendre: bool, cx: &mut Context<Self>) {
        if etendre {
            let ancre = if self.inverse { self.sel.end } else { self.sel.start };
            self.inverse = i < ancre;
            self.sel = i.min(ancre)..i.max(ancre);
        } else {
            self.sel = i..i;
            self.inverse = false;
        }
        cx.notify();
    }
    fn remplacer(&mut self, r: Range<usize>, neuf: &str, cx: &mut Context<Self>) {
        // Plus de place : seul ce qui tient est garde.
        let neuf: String = match self.max {
            Some(m) => { let pris = self.texte.chars().count() - self.texte[r.clone()].chars().count(); neuf.chars().take(m.saturating_sub(pris)).collect() }
            None => neuf.to_string(),
        };
        self.texte.replace_range(r.clone(), &neuf);
        let fin = r.start + neuf.len();
        self.sel = fin..fin;
        self.inverse = false;
        self.marque = None;
        cx.emit(EvtChamp::Change);
        cx.notify();
    }
    fn place_de(&self, i: usize) -> Point<Pixels> {
        let i = self.vers_affiche(i);
        for (debut, y, l) in self.lignes.iter().rev() {
            if i >= *debut {
                let q = l.position_for_index((i - debut).min(l.len()), self.hl).unwrap_or_default();
                return point(q.x, *y + q.y);
            }
        }
        Point::default()
    }
    fn index_en(&self, q: Point<Pixels>) -> usize {
        if self.texte.is_empty() { return 0; }
        for (debut, y, l) in self.lignes.iter().rev() {
            if q.y >= *y || *debut == 0 {
                let rel = point(q.x.max(px(0.)), (q.y - *y).max(px(0.)));
                let i = match l.closest_index_for_position(rel, self.hl) { Ok(i) | Err(i) => i };
                let mut i = self.depuis_affiche(debut + i).min(self.texte.len());
                while !self.texte.is_char_boundary(i) { i -= 1; }
                return i;
            }
        }
        self.texte.len()
    }

    fn touche(&mut self, e: &KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) {
        let m = e.keystroke.modifiers;
        let c = self.curseur();
        if m.control && !m.alt {
            match e.keystroke.key.as_str() {
                "a" => { self.sel = 0..self.texte.len(); self.inverse = false; cx.notify(); }
                "c" | "x" if self.secret => {}
                "c" | "x" if !self.sel.is_empty() => {
                    cx.write_to_clipboard(ClipboardItem::new_string(self.texte[self.sel.clone()].to_string()));
                    if e.keystroke.key == "x" { self.remplacer(self.sel.clone(), "", cx); }
                }
                "v" => if let Some(t) = cx.read_from_clipboard().and_then(|i| i.text()) {
                    let t = if self.ligne { t.lines().next().unwrap_or("").to_string() } else { t.replace("\r\n", "\n").replace('\t', " ") };
                    self.remplacer(self.sel.clone(), &t, cx);
                },
                "enter" => cx.emit(EvtChamp::Quitte),
                _ => return,
            }
            cx.stop_propagation();
            return;
        }
        match e.keystroke.key.as_str() {
            "backspace" => {
                let r = if self.sel.is_empty() { avant(&self.texte, c)..c } else { self.sel.clone() };
                if !r.is_empty() { self.remplacer(r, "", cx); }
            }
            "delete" => {
                let r = if self.sel.is_empty() { c..apres(&self.texte, c) } else { self.sel.clone() };
                if !r.is_empty() { self.remplacer(r, "", cx); }
            }
            "left" => { let i = if self.sel.is_empty() || m.shift { avant(&self.texte, c) } else { self.sel.start }; self.aller(i, m.shift, cx) }
            "right" => { let i = if self.sel.is_empty() || m.shift { apres(&self.texte, c) } else { self.sel.end }; self.aller(i, m.shift, cx) }
            "up" | "down" => {
                let q = self.place_de(c);
                let y = if e.keystroke.key == "up" { q.y - self.hl } else { q.y + self.hl };
                let i = if y < px(0.) { 0 } else { self.index_en(point(q.x, y + self.hl / 2.)) };
                self.aller(i, m.shift, cx);
            }
            "home" | "end" => {
                let q = self.place_de(c);
                let x = if e.keystroke.key == "home" { px(0.) } else { px(9999.) };
                let i = self.index_en(point(x, q.y + self.hl / 2.));
                self.aller(i, m.shift, cx);
            }
            "enter" if self.ligne => cx.emit(EvtChamp::Valide),
            "enter" => self.remplacer(self.sel.clone(), "\n", cx),
            "escape" => { cx.emit(EvtChamp::Quitte); }
            "tab" => cx.emit(EvtChamp::Suivant(m.shift)),
            _ => {
                // Une lettre : elle arrive par la saisie de Windows. On la garde pour nous
                // (sinon « w » ou « r » agiraient aussi sur la page).
                let _ = window;
                return;
            }
        }
        cx.stop_propagation();
    }

    fn mettre_en_forme(&self, largeur: Pixels, style: &TextStyle, hl: Pixels, window: &mut Window) -> (Vec<(usize, Pixels, WrappedLine)>, Pixels, Pixels) {
        let taille = style.font_size.to_pixels(window.rem_size());
        let vide = self.texte.is_empty();
        let affiche: SharedString = if vide { self.invite.clone() } else if self.secret { POINT.repeat(self.texte.chars().count()).into() } else { self.texte.clone().into() };
        let run = |len: usize, souligne: bool| TextRun {
            len, font: style.font(), color: if vide { self.pale } else { style.color }, background_color: None,
            underline: souligne.then_some(UnderlineStyle { thickness: px(1.), color: None, wavy: false }), strikethrough: None,
        };
        let runs = match &self.marque {
            Some(m) if !vide && !self.secret => vec![run(m.start, false), run(m.len(), true), run(affiche.len() - m.end, false)],
            _ => vec![run(affiche.len(), false)],
        };
        let lignes = window.text_system().shape_text(affiche, taille, &runs, Some(largeur), None).unwrap_or_default();
        let (mut debut, mut y) = (0, px(0.));
        let mut v = Vec::new();
        for l in lignes {
            let (n, h) = (l.len(), l.size(hl).height);
            v.push((debut, y, l));
            debut += n + 1;
            y += h;
        }
        (v, y.max(hl), hl)
    }
}

impl EntityInputHandler for Champ {
    fn text_for_range(&mut self, r: Range<usize>, reel: &mut Option<Range<usize>>, _: &mut Window, _: &mut Context<Self>) -> Option<String> {
        if self.secret { return None; }
        let o = vers_utf8(&self.texte, r.start)..vers_utf8(&self.texte, r.end);
        reel.replace(vers_utf16(&self.texte, o.start)..vers_utf16(&self.texte, o.end));
        Some(self.texte[o].to_string())
    }
    fn selected_text_range(&mut self, _: bool, _: &mut Window, _: &mut Context<Self>) -> Option<UTF16Selection> {
        Some(UTF16Selection { range: vers_utf16(&self.texte, self.sel.start)..vers_utf16(&self.texte, self.sel.end), reversed: self.inverse })
    }
    fn marked_text_range(&self, _: &mut Window, _: &mut Context<Self>) -> Option<Range<usize>> {
        self.marque.as_ref().map(|m| vers_utf16(&self.texte, m.start)..vers_utf16(&self.texte, m.end))
    }
    fn unmark_text(&mut self, _: &mut Window, cx: &mut Context<Self>) {
        self.marque = None;
        cx.notify();
    }
    fn replace_text_in_range(&mut self, r: Option<Range<usize>>, neuf: &str, _: &mut Window, cx: &mut Context<Self>) {
        let neuf: String = neuf.chars().filter(|c| !c.is_control() || *c == '\n').collect();
        let r = r.map(|r| vers_utf8(&self.texte, r.start)..vers_utf8(&self.texte, r.end))
            .or(self.marque.clone()).unwrap_or(self.sel.clone());
        if neuf.is_empty() && r.is_empty() { return; }
        self.remplacer(r, &neuf, cx);
    }
    fn replace_and_mark_text_in_range(&mut self, r: Option<Range<usize>>, neuf: &str, s: Option<Range<usize>>, _: &mut Window, cx: &mut Context<Self>) {
        let r = r.map(|r| vers_utf8(&self.texte, r.start)..vers_utf8(&self.texte, r.end))
            .or(self.marque.clone()).unwrap_or(self.sel.clone());
        let debut = r.start;
        self.remplacer(r, neuf, cx);
        self.marque = (!neuf.is_empty()).then(|| debut..debut + neuf.len());
        if let Some(s) = s {
            self.sel = debut + vers_utf8(neuf, s.start)..debut + vers_utf8(neuf, s.end);
        }
    }
    fn bounds_for_range(&mut self, r: Range<usize>, b: Bounds<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<Bounds<Pixels>> {
        let q = self.place_de(vers_utf8(&self.texte, r.start));
        Some(Bounds::new(b.origin + q, size(px(1.), self.hl)))
    }
    fn character_index_for_point(&mut self, q: Point<Pixels>, _: &mut Window, _: &mut Context<Self>) -> Option<usize> {
        Some(vers_utf16(&self.texte, self.index_en(q - self.bornes.origin)))
    }
}

struct Lignes(Entity<Champ>);
impl Element for Lignes {
    type RequestLayoutState = ();
    type PrepaintState = ();
    fn id(&self) -> Option<ElementId> { None }
    fn source_location(&self) -> Option<&'static std::panic::Location<'static>> { None }
    fn request_layout(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, window: &mut Window, _: &mut App) -> (LayoutId, ()) {
        let mut style = Style::default();
        style.size.width = relative(1.).into();
        let champ = self.0.clone();
        // Le style du texte n'est connu qu'ici, pas pendant la mesure qui a lieu plus tard.
        let (texte, hl) = (window.text_style(), window.line_height());
        (window.request_measured_layout(style, move |connu, dispo, window, cx| {
            // Largeur encore inconnue : celle de l'image precedente, pour ne pas compter une ligne de trop.
            let avant = champ.read(cx).bornes.size.width;
            let l = connu.width.unwrap_or(match dispo.width {
                gpui::AvailableSpace::Definite(l) => l,
                _ => if avant > px(0.) { avant } else { px(216.) },
            });
            let (_, h, _) = champ.read(cx).mettre_en_forme(l, &texte, hl, window);
            size(l, h)
        }), ())
    }
    fn prepaint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), window: &mut Window, cx: &mut App) {
        self.0.update(cx, |c, _| {
            let (texte, hl) = (window.text_style(), window.line_height());
            let (l, _, hl) = c.mettre_en_forme(b.size.width, &texte, hl, window);
            c.lignes = l;
            c.hl = hl;
            c.bornes = b;
        });
    }
    fn paint(&mut self, _: Option<&GlobalElementId>, _: Option<&InspectorElementId>, b: Bounds<Pixels>, _: &mut (), _: &mut (), window: &mut Window, cx: &mut App) {
        let focus = self.0.read(cx).focus.clone();
        window.handle_input(&focus, ElementInputHandler::new(b, self.0.clone()), cx);
        let actif = focus.is_focused(window);
        let c = self.0.read(cx);
        let (hl, accent) = (c.hl, c.accent);
        if actif && !c.sel.is_empty() {
            let (a, z) = (c.place_de(c.sel.start), c.place_de(c.sel.end));
            let bande = |x0: Pixels, y: Pixels, x1: Pixels| Bounds::new(b.origin + point(x0, y), size((x1 - x0).max(px(3.)), hl));
            let mut v = Vec::new();
            if a.y == z.y { v.push(bande(a.x, a.y, z.x)); } else {
                v.push(bande(a.x, a.y, b.size.width));
                let mut y = a.y + hl;
                while y < z.y { v.push(bande(px(0.), y, b.size.width)); y += hl; }
                v.push(bande(px(0.), z.y, z.x));
            }
            for r in v { window.paint_quad(fill(r, accent.opacity(0.22))); }
        }
        let curseur = (actif && c.sel.is_empty()).then(|| if c.texte.is_empty() { Point::default() } else { c.place_de(c.curseur()) });
        // Le dessin a besoin de `cx` : les lignes sortent le temps d'etre peintes.
        let lignes = self.0.update(cx, |c, _| std::mem::take(&mut c.lignes));
        for (_, y, l) in &lignes {
            let _ = l.paint(b.origin + point(px(0.), *y), hl, gpui::TextAlign::Left, None, window, cx);
        }
        self.0.update(cx, |c, _| c.lignes = lignes);
        if let Some(q) = curseur {
            window.paint_quad(fill(Bounds::new(b.origin + q + point(px(0.), px(1.)), size(px(1.5), hl - px(2.))), accent));
        }
    }
}

impl Render for Champ {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        div().w_full().key_context("Champ").track_focus(&self.focus).cursor(CursorStyle::IBeam)
            .on_key_down(cx.listener(Self::touche))
            .on_mouse_down(MouseButton::Left, cx.listener(|this, e: &MouseDownEvent, window, cx| {
                window.focus(&this.focus, cx);
                this.glisse = true;
                let i = this.index_en(e.position - this.bornes.origin);
                this.aller(i, e.modifiers.shift, cx);
                cx.stop_propagation();
            }))
            .on_mouse_move(cx.listener(|this, e: &MouseMoveEvent, _, cx| {
                if this.glisse && e.pressed_button == Some(MouseButton::Left) {
                    let i = this.index_en(e.position - this.bornes.origin);
                    this.aller(i, true, cx);
                }
            }))
            .on_mouse_up(MouseButton::Left, cx.listener(|this, _, _, _| this.glisse = false))
            .child(Lignes(cx.entity()))
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn un_accent_combine_reste_avec_sa_lettre() {
        let t = "ae\u{301}ç€";
        assert_eq!(apres(t, 1), 4);
        assert_eq!(avant(t, 4), 1);
        assert_eq!(avant(t, t.len()), t.len() - '€'.len_utf8());
        assert_eq!((avant(t, 0), apres(t, t.len())), (0, t.len()));
    }

    #[test]
    fn positions_de_windows_et_de_rust() {
        let t = "n° 1 : œuvre à 10 €";
        for (o, _) in t.char_indices() {
            assert_eq!(vers_utf8(t, vers_utf16(t, o)), o);
        }
    }
}
