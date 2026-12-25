//! Autour du document : panneau (Biblio, Pages, Plan, Notes), volet Affichage, vue
//! d'ensemble, tranche du livre a droite et commentaires dans la marge.

use super::*;
use crate::champ::{Champ, EvtChamp};
use gpui::{uniform_list, AnyElement, ScrollStrategy, UniformListScrollHandle};
use std::cell::RefCell;
use std::collections::HashMap;

pub const RUBAN: u32 = 0xe8734a;
pub const L_TRANCHE: f32 = 34.;
pub const L_INFOS: f32 = 330.;
const L_MARGE: f32 = 256.;
/// Largeur (pixels) et nombre des miniatures gardees : environ 7 Mo au plus.
const L_VIGNETTE: f32 = 170.;
const VIGNETTES_MAX: usize = 48;

pub const BIBLIO: usize = 0;
pub const PAGES: usize = 1;
pub const PLAN: usize = 2;

#[derive(Default)]
pub struct Miniatures {
    images: HashMap<usize, (Arc<RenderImage>, u64)>,
    demandees: Vec<usize>,
    en_cours: Option<usize>,
    generation: u64,
    trame: u64,
    cle: (u8, u8),
}

pub struct Vues {
    /// Onglet du panneau : BIBLIO, PAGES, PLAN, ou 3 pour les notes.
    pub cote: usize,
    /// Affichage de ce document : mise en page et couleur des pages.
    pub mise: u8,
    pub papier: u8,
    pub volet: bool,
    pub ensemble: bool,
    pub mini: Miniatures,
    defil_pages: UniformListScrollHandle,
    defil_plan: UniformListScrollHandle,
    /// Ligne du plan deja amenee a l'ecran, et derniere ligne cliquee (ligne, page).
    plan_vu: Cell<Option<usize>>,
    plan_clic: Option<(usize, usize)>,
    /// La page a-t-elle deja fait place a la marge, et le zoom (avant, apres) si elle a retreci.
    /// Ce qui prend de la place a droite de la page : (commentaires, infos).
    a_droite: (bool, bool),
    /// Saisie du mot de passe d'un document protege.
    pub mdp: Option<(Entity<Champ>, Subscription)>,
    /// Surlignage sous la souris : son commentaire apparait dans une bande.
    survole: Option<u64>,
    survol_n: u32,
    zoom_marge: Option<(f32, f32)>,
    defil_ensemble: UniformListScrollHandle,
    apercu: Option<(usize, f32)>,
    bornes_tranche: Rc<Cell<Bounds<gpui::Pixels>>>,
    /// Commentaire en cours d'ecriture, champs de saisie et hauteurs des cartes.
    pub actif: Option<u64>,
    champs: HashMap<u64, (Entity<Champ>, [Subscription; 2])>,
    hauteurs: Rc<RefCell<HashMap<u64, f32>>>,
    pub pose: bool,
    /// Titre des pages marquees d'un ruban, quand le PDF n'a pas de plan.
    titres: HashMap<usize, String>,
}
impl Default for Vues {
    fn default() -> Self {
        Self {
            cote: BIBLIO, mise: 0, papier: 0, volet: false, ensemble: false, mini: Miniatures::default(),
            defil_pages: UniformListScrollHandle::new(), defil_plan: UniformListScrollHandle::new(), plan_vu: Cell::new(None), plan_clic: None, a_droite: (false, false), mdp: None, survole: None, survol_n: 0, zoom_marge: None, defil_ensemble: UniformListScrollHandle::new(),
            apercu: None, bornes_tranche: Rc::default(), actif: None, champs: HashMap::new(), hauteurs: Rc::default(),
            pose: false, titres: HashMap::new(),
        }
    }
}

fn pastille(c: Hsla, t: f32) -> gpui::Div { div().size(px(t)).flex_none().rounded_full().bg(c) }

impl Lecteur {
    // ---------- Document courant ----------
    /// Un autre document prend la place : rien de l'ancien ne reste.
    pub fn oublier_vues(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vider_miniatures(window, cx);
        self.vs.apercu = None;
        self.vs.actif = None;
        self.vs.champs.clear();
        self.vs.hauteurs.borrow_mut().clear();
        self.vs.pose = false;
        self.vs.ensemble = false;
        self.vs.volet = false;
        self.vs.titres.clear();
        self.vs.plan_vu.set(None);
        self.vs.plan_clic = None;
        self.vs.mdp = None;
        self.oublier_reponses(cx);
        self.oublier_dessins(cx);
        self.vs.a_droite = (false, false);
        self.vs.survole = None;
        self.vs.zoom_marge = None;
    }

    /// Affichage retenu pour ce document, sinon celui des parametres. Renvoie la rotation.
    pub fn lire_affichage(&mut self, chemin: &std::path::Path) -> u8 {
        let v = lire_entree("affichage.txt", chemin).unwrap_or_default();
        let n: Vec<u8> = v.split_whitespace().filter_map(|t| t.parse().ok()).collect();
        self.vs.mise = n.first().copied().unwrap_or(self.reglages.mise_en_page as u8).min(5);
        self.vs.papier = n.get(1).copied().unwrap_or(self.reglages.couleur_pages as u8).min(3);
        n.get(2).copied().unwrap_or(0) % 4
    }
    pub fn ecrire_affichage(&self, cx: &App) {
        let (Some(c), Some(v)) = (&self.courant, &self.vue) else { return };
        ecrire_entree("affichage.txt", c, Some(format!("{} {} {}", self.vs.mise, self.vs.papier, v.read(cx).rotation())));
    }
    fn regler_affichage(&mut self, mise: u8, papier: u8, cx: &mut Context<Self>) {
        self.vs.ensemble = false;
        self.vs.mise = mise;
        self.vs.papier = papier;
        if let Some(v) = self.vue.clone() {
            v.update(cx, |v, cx| { v.set_filtre(papier, cx); v.set_mise_en_page(mise, cx); });
        }
        self.ecrire_affichage(cx);
        cx.notify();
    }

    pub fn aller_page(&mut self, page: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.vs.ensemble = false;
        if let Some(v) = self.vue.clone() {
            v.update(cx, |v, cx| v.go_to_page(page, cx));
            window.focus(&v.focus_handle(cx), cx);
        }
        cx.notify();
    }

    /// Titre du chapitre ou se trouve la page (d'apres le plan).
    fn chapitre(&self, page: usize, cx: &App) -> Option<SharedString> {
        self.ligne_plan(page, cx).and_then(|i| self.vue.as_ref()?.read(cx).plan().get(i).map(|o| o.title.clone().into()))
    }
    /// Ligne du plan ou se trouve la page : la derniere commencee. Quand plusieurs titres sont
    /// sur la meme page, celui qu'on vient de cliquer l'emporte.
    fn ligne_plan(&self, page: usize, cx: &App) -> Option<usize> {
        if let Some((i, _)) = self.vs.plan_clic.filter(|c| c.1 == page) { return Some(i); }
        let plan = self.vue.as_ref()?.read(cx).plan();
        ligne_du_plan(plan.iter().map(|o| o.page), page)
    }
    fn titre_ruban(&self, page: usize, cx: &App) -> SharedString {
        let plan = self.vue.as_ref().and_then(|v| v.read(cx).plan().iter().find(|o| o.page == Some(page)).map(|o| o.title.clone()));
        plan.or_else(|| self.vs.titres.get(&page).cloned()).unwrap_or_else(|| format!("Page {}", page + 1)).into()
    }
    /// Cherche en arriere-plan le titre des pages marquees.
    pub fn chercher_titres(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.vue.as_ref().and_then(|v| v.read(cx).document()) else { return };
        let pages: Vec<usize> = self.signets.iter().copied().filter(|p| !self.vs.titres.contains_key(p)).collect();
        if pages.is_empty() { return; }
        let c = self.courant.clone();
        cx.spawn(async move |this, cx| {
            let t = cx.background_executor().spawn(async move {
                pages.into_iter().filter_map(|p| Some((p, gpui_pdf::titre_page(&doc, p)?))).collect::<Vec<_>>()
            }).await;
            let _ = this.update(cx, |this, cx| if this.courant == c { this.vs.titres.extend(t); cx.notify(); });
        }).detach();
    }

    // ---------- Miniatures ----------
    pub fn vider_miniatures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        for (_, (im, _)) in self.vs.mini.images.drain() { cx.drop_image(im, Some(window)); }
        let g = self.vs.mini.generation + 1;
        self.vs.mini = Miniatures { generation: g, ..Default::default() };
    }
    /// Debut d'une image : les miniatures les plus anciennes partent, la file repart de zero.
    pub fn trame_miniatures(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let cle = (self.vs.papier, self.vue.as_ref().map(|v| v.read(cx).rotation()).unwrap_or(0));
        if cle != self.vs.mini.cle {
            self.vider_miniatures(window, cx);
            self.vs.mini.cle = cle;
        }
        let m = &mut self.vs.mini;
        m.trame += 1;
        m.demandees.clear();
        while m.images.len() > VIGNETTES_MAX {
            let Some(k) = m.images.iter().min_by_key(|(_, v)| v.1).map(|(k, _)| *k) else { break };
            if m.images.get(&k).is_some_and(|v| v.1 + 1 >= m.trame) { break; }
            if let Some((im, _)) = m.images.remove(&k) { cx.drop_image(im, Some(window)); }
        }
    }
    fn miniature(&mut self, page: usize, cx: &mut Context<Self>) -> Option<Arc<RenderImage>> {
        let m = &mut self.vs.mini;
        if let Some(v) = m.images.get_mut(&page) {
            v.1 = m.trame;
            return Some(v.0.clone());
        }
        if m.en_cours != Some(page) && !m.demandees.contains(&page) { m.demandees.push(page); }
        if m.en_cours.is_none() { self.dessiner_miniatures(cx); }
        None
    }
    fn dessiner_miniatures(&mut self, cx: &mut Context<Self>) {
        let Some(doc) = self.vue.as_ref().and_then(|v| v.read(cx).document()) else { return };
        let g = self.vs.mini.generation;
        let (papier, rotation) = self.vs.mini.cle;
        self.vs.mini.en_cours = Some(usize::MAX);
        cx.spawn(async move |this, cx| {
            loop {
                let suivante = this.update(cx, |this, _| {
                    let m = &mut this.vs.mini;
                    if m.generation != g { return None; }
                    m.en_cours = (!m.demandees.is_empty()).then(|| m.demandees.remove(0));
                    m.en_cours
                });
                let Ok(Some(page)) = suivante else { return };
                let d = doc.clone();
                let im = cx.background_executor().spawn(async move { gpui_pdf::vignette(&d, page, L_VIGNETTE, rotation, papier) }).await;
                let _ = this.update(cx, |this, cx| {
                    let m = &mut this.vs.mini;
                    if m.generation != g { return; }
                    if let Some(im) = im { m.images.insert(page, (im, m.trame)); }
                    cx.notify();
                });
            }
        }).detach();
    }

    /// Une page en petit : son image, son numero, son ruban ; un contour si elle est affichee.
    fn carte_page(&mut self, prefixe: &'static str, i: usize, l: f32, h: f32, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let im = self.miniature(i, cx);
        let ici = self.dernier_etat.as_ref().is_some_and(|e| i >= e.pages.0 && i <= e.pages.1);
        let cle = format!("{prefixe}-{i}");
        let t = survol(&cle);
        let paru = im.as_ref().map(|_| apparait(&format!("mini-{cle}"), 160)).unwrap_or(0.);
        let ruban = self.signets.contains(&i);
        let notes = self.surlignages.iter().filter(|s| s.page == i && !s.note.is_empty()).count();
        div().id((prefixe, i)).w(px(l)).flex().flex_col().items_center().gap(px(5.)).cursor_pointer().suivre_survol(cle)
            .child(div().relative().w(px(l)).h(px(h)).bg(p.contenu).rounded(px(3.))
                .map(|d| if ici { d.border_2().border_color(p.accent) } else { d.border_1().border_color(p.bordure) })
                .map(|d| if t > 0.5 { d.shadow_md() } else { d.shadow_sm() })
                .children(im.map(|im| img(im).size_full().rounded(px(2.)).object_fit(gpui::ObjectFit::Contain).opacity(paru)))
                .when(ruban, |d| d.child(div().absolute().top_0().right(px(l * 0.08)).w(px(l * 0.085)).h(px(l * 0.15))
                    .child(svg().path("i/ruban.svg").size_full().text_color(h_ruban()))))
                .when(notes > 0, |d| d.child(div().absolute().bottom(px(5.)).right(px(5.)).min_w(px(16.)).h(px(16.)).px(px(4.)).rounded_full()
                    .bg(p.accent).text_color(p.contenu).text_size(px(10.)).flex().items_center().justify_center().child(notes.to_string()))))
            .child(div().text_size(px(12.)).text_color(if ici { p.accent } else { p.texte_doux }).when(ici, |d| d.font_weight(FontWeight::SEMIBOLD)).child((i + 1).to_string()))
            .on_click(cx.listener(move |this, _, window, cx| this.aller_page(i, window, cx)))
            .into_any_element()
    }

    // ---------- Panneau ----------
    /// En-tete du panneau : quatre vues, une pastille glisse vers la vue choisie.
    pub fn choix_panneau(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let l = (LATERALE - 20.) / 4.;
        let x = anime("panneau-choix", self.vs.cote as f32, 240);
        let mut r = div().relative().flex().w(px(LATERALE - 20.)).h(px(28.))
            .child(div().absolute().top_0().left(px(x * l)).w(px(l)).h(px(28.)).rounded(px(7.)).bg(p.contenu).shadow_sm());
        for (k, nom) in ["Biblio", "Pages", "Plan", "Notes"].into_iter().enumerate() {
            let ici = self.vs.cote == k;
            r = r.child(div().id(("panneau", k)).w(px(l)).h(px(28.)).flex().items_center().justify_center().cursor_pointer()
                .text_size(px(12.5)).text_color(if ici { p.accent } else { p.texte_doux })
                .when(ici, |d| d.font_weight(FontWeight::SEMIBOLD))
                .when(!ici, |d| d.hover(move |s| s.text_color(p.texte)))
                .child(nom)
                .on_click(cx.listener(move |this, _, _, cx| this.montrer_panneau(k, cx))));
        }
        r.into_any_element()
    }
    pub fn montrer_panneau(&mut self, k: usize, cx: &mut Context<Self>) {
        self.vs.cote = k;
        if let Some(v) = self.vue.clone() {
            if k == PLAN { self.vs.plan_vu.set(None); v.update(cx, |v, cx| { v.demander_plan(cx); }); }
            if k == PAGES {
                let page = v.read(cx).page_courante();
                self.vs.defil_pages.scroll_to_item(page / 2, ScrollStrategy::Center);
            }
        }
        cx.notify();
    }

    pub fn vue_panneau(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        match self.vs.cote {
            PAGES => self.panneau_pages(p, cx),
            PLAN => self.panneau_plan(p, cx),
            _ => self.panneau_notes(p, cx),
        }
    }

    fn proportion(&self, cx: &App) -> (usize, f32) {
        let Some(v) = self.vue.as_ref().map(|v| v.read(cx)) else { return (0, 1.4) };
        let (w, h) = v.taille_page(0);
        (v.page_count(), (h / w.max(1.)).clamp(0.4, 1.8))
    }

    fn panneau_pages(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let (n, k) = self.proportion(cx);
        let l = 98.;
        let h = l * k;
        uniform_list("panneau-pages", n.div_ceil(2), cx.processor(move |this, r: std::ops::Range<usize>, _, cx| {
            r.map(|r| div().h(px(h + 36.)).w_full().flex().justify_center().gap(px(14.)).pt(px(6.))
                .children((2 * r..(2 * r + 2).min(n)).map(|i| this.carte_page("mini", i, l, h, p, cx)).collect::<Vec<_>>())
                .when(2 * r + 1 >= n, |d| d.child(div().w(px(l))))).collect::<Vec<_>>()
        })).track_scroll(&self.vs.defil_pages).size_full().into_any_element()
    }

    fn panneau_plan(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(v) = self.vue.as_ref().map(|v| v.read(cx)) else { return div().into_any_element() };
        let n = v.plan().len();
        if n == 0 {
            let t = if v.plan_en_cours() { "Recherche des titres dans le document…" } else { "Aucun titre trouvé dans ce document." };
            return div().px(px(18.)).py(px(8.)).text_color(p.texte_doux).child(t).into_any_element();
        }
        let page = self.dernier_etat.as_ref().map(|e| e.pages.1).unwrap_or(0);
        let ici = self.ligne_plan(page, cx);
        // Les titres qui contiennent la ligne en cours restent bien lisibles.
        let mut parents = Vec::new();
        if let Some(i) = ici {
            let mut niveau = v.plan()[i].level;
            for k in (0..i).rev() {
                if v.plan()[k].level < niveau { niveau = v.plan()[k].level; parents.push(k); }
                if niveau == 0 { break; }
            }
            // Le plan suit la lecture ; il ne bouge pas si la ligne est deja a l'ecran.
            if self.vs.plan_vu.replace(ici) != ici { self.vs.defil_plan.scroll_to_item(i, ScrollStrategy::Center); }
        }
        uniform_list("panneau-plan", n, cx.processor(move |this, r: std::ops::Range<usize>, _, cx| {
            let lignes: Vec<_> = this.vue.as_ref().map(|v| v.read(cx).plan()[r.start.min(n)..r.end.min(n)].to_vec()).unwrap_or_default();
            lignes.into_iter().zip(r).map(|(o, i)| {
                let cle = format!("plan-{i}");
                let (choisi, parent) = (Some(i) == ici, parents.contains(&i));
                let t = anime(&format!("plan-ici-{i}"), oui(choisi), 170);
                let d = div().id(("plan", i)).relative().h(px(30.)).w(px(LATERALE - 16.)).ml(px(8.)).pl(px(10. + 14. * o.level.min(5) as f32)).pr(px(8.)).rounded(px(7.)).flex().items_center().gap(px(8.))
                    .text_color(if choisi || parent || o.level == 0 { p.texte } else { p.texte_doux })
                    .when(choisi, |d| d.font_weight(FontWeight::SEMIBOLD))
                    .when(parent, |d| d.font_weight(FontWeight::MEDIUM))
                    // Ou l'on en est : la meme pastille que le document ouvert.
                    .when(t > 0., |d| d.child(div().absolute().inset_0().rounded(px(7.)).bg(p.contenu.opacity(t)).when(t > 0.6, |d| d.shadow_sm())))
                    .child(div().flex_1().min_w_0().truncate().child(o.title));
                match o.page {
                    Some(pg) => d.cursor_pointer().map(|d| if choisi { d } else { d.doux(cle, p.survol) })
                        .child(div().text_size(px(11.)).text_color(p.texte_pale).child((pg + 1).to_string()))
                        .on_click(cx.listener(move |this, _, window, cx| {
                            this.vs.plan_clic = Some((i, pg));
                            this.aller_page(pg, window, cx);
                        })),
                    None => d,
                }
            }).collect::<Vec<_>>()
        })).track_scroll(&self.vs.defil_plan).size_full().into_any_element()
    }

    fn panneau_notes(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let groupe = |t: &'static str| div().px(px(10.)).pt(px(12.)).pb(px(5.)).text_size(px(12.)).text_color(p.texte_pale).child(t);
        let mut l = div().id("panneau-notes").size_full().overflow_y_scroll().px(px(8.)).pb(px(12.)).flex().flex_col();
        if self.signets.is_empty() && self.surlignages.is_empty() {
            return l.child(div().px(px(10.)).py(px(8.)).text_color(p.texte_doux)
                .child("Cliquez en haut d'une page pour y poser un ruban. Sélectionnez un passage pour le surligner ou le commenter.")).into_any_element();
        }
        if !self.signets.is_empty() { l = l.child(groupe("Pages marquées")); }
        for &pg in &self.signets {
            let cle = format!("ruban-{pg}");
            l = l.child(div().id(("ligne-ruban", pg)).group("ligne-ruban").h(px(32.)).px(px(10.)).rounded(px(8.)).flex().flex_none().items_center().gap(px(10.)).cursor_pointer().doux(cle, p.survol)
                .child(div().w(px(10.)).h(px(17.)).flex_none().child(svg().path("i/ruban.svg").size_full().text_color(h_ruban())))
                .child(div().flex_1().min_w_0().truncate().child(self.titre_ruban(pg, cx)))
                .child(div().text_size(px(11.)).text_color(p.texte_pale).child((pg + 1).to_string()))
                .child(div().id(("oter-ruban", pg)).invisible().group_hover("ligne-ruban", |s| s.visible()).size(px(20.)).rounded(px(5.)).flex().items_center().justify_center()
                    .hover(move |s| s.bg(p.actif)).child(icone("i/croix.svg", p.texte, 18.))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Retirer le ruban".into(), p)).into())
                    .on_click(cx.listener(move |this, _, _, cx| { cx.stop_propagation(); this.basculer_ruban(pg, cx); })))
                .on_click(cx.listener(move |this, _, window, cx| this.aller_page(pg, window, cx))));
        }
        if !self.surlignages.is_empty() { l = l.child(groupe("Commentaires et surlignages")); }
        for s in &self.surlignages {
            let (id, pg) = (s.id, s.page);
            let c = couleur_surlignage(&s.couleur);
            l = l.child(div().id(("ligne-note", id as usize)).px(px(10.)).py(px(8.)).rounded(px(8.)).flex().flex_none().flex_col().gap(px(3.)).cursor_pointer().doux(format!("note-{id}"), p.survol)
                .when(!s.citation.is_empty(), |d| d.child(div().px(px(5.)).py(px(1.)).ml(px(-5.)).rounded(px(3.)).bg(c.opacity(0.28)).max_h(px(38.)).overflow_hidden().text_size(px(12.)).text_color(p.texte_doux).child(s.citation.clone())))
                .when(!s.note.is_empty(), |d| d.child(div().max_h(px(76.)).overflow_hidden().child(s.note.clone())))
                .child(div().flex().items_center().gap(px(6.)).text_size(px(11.)).text_color(p.texte_pale).when(s.citation.is_empty(), |d| d.child(pastille(c, 8.))).child(format!("Page {}", pg + 1)))
                .on_click(cx.listener(move |this, _, window, cx| {
                    this.vs.ensemble = false;
                    if let Some(v) = this.vue.clone() {
                        v.update(cx, |v, cx| v.reveal_highlight(pg, cx));
                        window.focus(&v.focus_handle(cx), cx);
                    }
                    if this.surlignages.iter().any(|s| s.id == id && !s.note.is_empty()) { this.vs.actif = Some(id); }
                    cx.notify();
                })));
        }
        l.child(div().px(px(10.)).pt(px(12.)).flex().flex_wrap().gap(px(6.))
            .child(bouton_texte("notes-copie", "Enregistrer une copie en PDF", p)
                .on_click(cx.listener(|this, _, window, cx| this.enregistrer_copie(window, cx))))
            .child(bouton_texte("notes-copier", "Tout copier en Markdown", p)
                .on_click(cx.listener(|this, _, _, cx| this.exporter_surlignages(cx))))).into_any_element()
    }

    // ---------- Document protege ----------
    /// Demande le mot de passe. Il sert a ouvrir le document et n'est garde nulle part.
    pub fn panneau_mdp(&mut self, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let refuse = self.vue.as_ref().is_some_and(|v| v.read(cx).unlock_failed());
        if self.vs.mdp.is_none() {
            let champ = cx.new(|cx| Champ::new(String::new(), "Mot de passe", p.texte_pale, p.accent, cx).secret());
            let s = cx.subscribe_in(&champ, window, |this, _, e: &EvtChamp, window, cx| match e {
                EvtChamp::Valide => this.deverrouiller(cx),
                EvtChamp::Quitte => this.refocaliser(window, cx),
                EvtChamp::Change => cx.notify(),
                EvtChamp::Suivant(_) => {}
            });
            let f = champ.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&f, cx));
            self.vs.mdp = Some((champ, s));
        }
        let champ = self.vs.mdp.as_ref().map(|m| m.0.clone());
        let pret = champ.as_ref().is_some_and(|c| !c.read(cx).texte().is_empty());
        div().size_full().flex().flex_col().items_center().justify_center().gap(px(8.)).bg(p.fond_pages)
            .child(icone("i/cadenas.svg", p.texte_doux, 40.))
            .child(div().pt(px(6.)).text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child("Ce PDF est protégé"))
            .child(div().text_color(p.texte_doux).child("Entrez son mot de passe pour l'ouvrir. Yorg ne le garde pas."))
            .child(div().pt(px(10.)).flex().items_center().gap(px(8.))
                .child(div().w(px(270.)).px(px(11.)).py(px(7.)).rounded(px(8.)).bg(p.contenu).border_1()
                    .border_color(if refuse { h(0xd9534f) } else { p.bordure }).line_height(px(20.)).children(champ))
                .child(div().id("mdp-ouvrir").h(px(36.)).px(px(15.)).flex().items_center().rounded(px(8.)).font_weight(FontWeight::MEDIUM)
                    .bg(p.texte).text_color(p.contenu).when(!pret, |d| d.opacity(0.4)).when(pret, |d| d.cursor_pointer()).child("Ouvrir")
                    .on_click(cx.listener(|this, _, _, cx| this.deverrouiller(cx)))))
            .child(div().h(px(20.)).text_color(h(0xd9534f)).when(refuse, |d| d.child("Ce mot de passe n'est pas le bon.")))
            .into_any_element()
    }
    fn deverrouiller(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some((c, _))) = (self.vue.clone(), &self.vs.mdp) else { return };
        let mot = c.read(cx).texte().to_string();
        if !mot.is_empty() { v.update(cx, |v, cx| v.unlock(mot, cx)); }
    }
    /// Le document vient de s'ouvrir, ou son mot de passe d'etre refuse.
    pub fn verrou_change(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let (ferme, refuse) = self.vue.as_ref().map(|v| { let v = v.read(cx); (v.is_locked(), v.unlock_failed()) }).unwrap_or_default();
        if !ferme && self.vs.mdp.take().is_some() { self.refocaliser(window, cx); }
        if refuse { if let Some((c, _)) = &self.vs.mdp { c.update(cx, |c, cx| c.vider(cx)); } }
        cx.notify();
    }

    // ---------- Impression ----------
    /// Ouvre la fenetre d'impression ; Ctrl+P la referme.
    pub fn imprimer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.fenetre_impression.is_some() { return self.fermer_impression(window, cx); }
        let Some((doc, rotation, page)) = self.vue.as_ref().and_then(|v| { let v = v.read(cx); Some((v.document()?, v.rotation(), v.page_courante())) }) else { return };
        if self.impression.is_some() { return; }
        // Dessins et signature s'impriment ; surlignages et commentaires, seulement par une copie.
        if let (false, Some(c)) = (self.dessins.liste.is_empty(), self.courant.clone()) {
            let (reponses, dessins) = (self.reponses.a_ecrire(), self.dessins.liste.clone());
            cx.spawn_in(window, async move |this, cx| {
                let d = c.clone();
                let r = cx.background_executor().spawn(async move { fabriquer_copie(&d, vec![], vec![], reponses, dessins) }).await;
                let _ = this.update_in(cx, |this, window, cx| match r {
                    Ok((_, doc, _)) => if this.courant.as_ref() == Some(&c) { this.ouvrir_impression(doc, rotation, page, window, cx) },
                    Err(e) => this.avertir(e, None, cx),
                });
            }).detach();
            return;
        }
        self.ouvrir_impression(doc, rotation, page, window, cx);
    }
    pub fn lancer_impression(&mut self, travail: imprimer::Travail, cx: &mut Context<Self>) {
        let arret = Arc::new(std::sync::atomic::AtomicBool::new(false));
        self.impression = Some(arret.clone());
        let suivi = imprimer::lancer(travail, arret);
        cx.spawn(async move |this, cx| {
            use imprimer::Suivi;
            use std::sync::mpsc::TryRecvError;
            loop {
                cx.background_executor().timer(std::time::Duration::from_millis(90)).await;
                // Seule la derniere nouvelle compte.
                let mut derniere = None;
                let fini = loop {
                    match suivi.try_recv() {
                        Ok(s @ Suivi::Page(..)) => derniere = Some(s),
                        Ok(s) => { derniere = Some(s); break true; }
                        Err(TryRecvError::Empty) => break false,
                        Err(TryRecvError::Disconnected) => { derniere = Some(Suivi::Echec("L'impression s'est interrompue.".into())); break true; }
                    }
                };
                let Some(s) = derniere else { continue };
                let r = this.update(cx, |this, cx| {
                    if fini { this.impression = None; }
                    match s {
                        Suivi::Page(i, n) => {
                            this.avis = Some((format!("Impression : page {i} sur {n}").into(), None));
                            cx.notify();
                        }
                        Suivi::Fini(n) => this.avertir(format!("Impression envoyée : {n} page{}.", if n > 1 { "s" } else { "" }), None, cx),
                        Suivi::Annule => { if this.avis.is_some() { this.avertir("Impression arrêtée.", None, cx); } cx.notify(); }
                        Suivi::Echec(e) => this.avertir(e, None, cx),
                    }
                });
                if fini || r.is_err() { return; }
            }
        }).detach();
    }

    /// Demande ou enregistrer, puis ecrit une copie du PDF qui porte les notes. L'original
    /// n'est jamais modifie.
    pub fn enregistrer_copie(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(source) = self.courant.clone().filter(|_| self.vue.is_some()) else { return };
        let reponses = self.reponses.a_ecrire();
        if self.surlignages.is_empty() && self.signets.is_empty() && reponses.is_empty() && self.dessins.liste.is_empty() {
            self.avertir("Rien à ajouter à une copie : pas encore de note, de dessin ni de réponse dans ce document.", None, cx);
            return;
        }
        let rubans: Vec<(usize, String)> = self.signets.iter().map(|&p| (p, self.titre_ruban(p, cx).to_string())).collect();
        let (notes, dessins) = (self.surlignages.clone(), self.dessins.liste.clone());
        let nom = source.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let dossier = source.parent().map(|d| d.to_path_buf()).unwrap_or_default();
        let choix = cx.prompt_for_new_path(&dossier, Some(&format!("{nom} ({}).pdf", if notes.is_empty() && rubans.is_empty() && dessins.is_empty() { "rempli" } else { "avec notes" })));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut cible))) = choix.await else { return };
            if !est_pdf(&cible) { let mut n = cible.into_os_string(); n.push(".pdf"); cible = n.into(); }
            let f = cible.clone();
            let r = cx.background_executor().spawn(async move { ecrire_copie(&source, &f, notes, rubans, reponses, dessins) }).await;
            let _ = this.update(cx, |this, cx| match r {
                Ok(0) => this.avertir("Copie enregistrée.", Some(cible), cx),
                Ok(n) => this.avertir(format!("Copie enregistrée, mais {n} surlignage{} n'a pas été retrouvé dans le texte.", if n > 1 { "s" } else { "" }), Some(cible), cx),
                Err(e) => this.avertir(e, None, cx),
            });
        }).detach();
    }

    // ---------- Vue d'ensemble ----------
    pub fn basculer_ensemble(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.vs.ensemble = !self.vs.ensemble && self.vue.is_some();
        self.vs.volet = false;
        if self.vs.ensemble {
            let page = self.vue.as_ref().map(|v| v.read(cx).page_courante()).unwrap_or(0);
            let k = self.colonnes(f32::from(window.viewport_size().width));
            self.vs.defil_ensemble.scroll_to_item(page / k, ScrollStrategy::Center);
        }
        self.refocaliser(window, cx);
        cx.notify();
    }
    fn colonnes(&self, fenetre: f32) -> usize {
        let l = fenetre - if self.barre { LATERALE } else { 0. } - 60.;
        ((l + 30.) / (L_VIGNETTE + 30.)).floor().max(1.) as usize
    }
    pub fn vue_ensemble(&self, t: f32, fenetre: f32, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let (n, r) = self.proportion(cx);
        let k = self.colonnes(fenetre);
        let h = L_VIGNETTE * r;
        div().absolute().inset_0().occlude().bg(p.fond_pages).opacity(t).pt(px(14. + (1. - t) * 18.)).pb(px(8.))
            .child(uniform_list("ensemble", n.div_ceil(k), cx.processor(move |this, l: std::ops::Range<usize>, _, cx| {
                l.map(|l| {
                    let fin = (l * k + k).min(n);
                    div().h(px(h + 48.)).w_full().flex().justify_center().gap(px(30.)).pt(px(10.))
                        .children((l * k..fin).map(|i| this.carte_page("ensemble", i, L_VIGNETTE, h, p, cx)).collect::<Vec<_>>())
                        .children((fin..l * k + k).map(|_| div().w(px(L_VIGNETTE))))
                }).collect::<Vec<_>>()
            })).track_scroll(&self.vs.defil_ensemble).size_full())
            .into_any_element()
    }

    // ---------- Tranche ----------
    /// Le bord du livre : un trait par page, plus long au debut d'un chapitre ; les rubans et
    /// les commentaires y sont places. Survol : apercu de la page. Clic ou glisser : on y va.
    pub fn tranche(&mut self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let Some(e) = self.dernier_etat.clone().filter(|e| e.charge && e.total > 0) else {
            return div().w(px(L_TRANCHE)).h_full().flex_none().into_any_element();
        };
        let n = e.total;
        let b = self.vs.bornes_tranche.get();
        let haut = f32::from(b.size.height).max(120.);
        let pas = (haut - 32.) / n as f32;
        let y = |i: f32| 16. + pas * i;
        let vise = self.vs.apercu.map(|a| a.0);
        let mut d = div().id("tranche").relative().w(px(L_TRANCHE)).h_full().flex_none().cursor_pointer();
        let chapitres: std::collections::BTreeSet<usize> = self.vue.as_ref()
            .map(|v| v.read(cx).plan().iter().filter(|o| o.level == 0).filter_map(|o| o.page).collect()).unwrap_or_default();
        // (distance au bord droit, haut, largeur, hauteur, couleur) : une seule passe de dessin.
        let mut barres: Vec<(f32, f32, f32, f32, Hsla)> = Vec::with_capacity(160);
        let souris = self.vs.apercu.map(|a| a.1);
        // Ou l'on en est : un trait fin, dans l'encre qui tranche le plus sur le fond du theme.
        let repere = anime("tranche-repere", y(e.page.saturating_sub(1) as f32), 160);
        // Beaucoup de pages : un trait pour plusieurs. Peu de pages : quelques traits par page.
        let (saut, sous) = if pas < 5. { ((5. / pas).ceil() as usize, 1) } else { (1, ((pas / 7.) as usize).clamp(1, 6)) };
        for i in (0..n).step_by(saut) {
            let c = chapitres.range(i..i + saut).next().is_some();
            for s in 0..sous {
                let haut = y(i as f32 + s as f32 / sous as f32);
                // Pas deux traits colles : le repere resterait fin mais paraitrait epais.
                if (haut - repere).abs() < 1.5 { continue; }
                // Sous la souris, les traits s'allongent en vague, sans rien a animer.
                let t = souris.map_or(0., |m| (1. - (haut - m).abs() / 22.).max(0.));
                let l = if c && s == 0 { 18. } else { 12. };
                barres.push((9., haut, l + (23. - l) * t * t, 1., p.texte.opacity(if c && s == 0 { 0.6 } else { 0.24 } + 0.4 * t)));
            }
        }
        for &s in &self.signets {
            barres.push((8., y(s as f32) + 1., 20., 7., h_ruban()));
        }
        barres.push((9., repere, 23., 1., encre_sur(p.fond_pages)));
        for s in &self.surlignages {
            d = d.child(div().absolute().right(px(2.)).top(px(y(s.page as f32 + s.y.clamp(0., 0.98)) - 2.)).child(pastille(couleur_surlignage(&s.couleur), 5.)));
        }
        let cellule = self.vs.bornes_tranche.clone();
        d = d.child(gpui::canvas(move |b, _, cx| {
            if cellule.replace(b).size != b.size { if let Some(v) = VUE_RACINE.get() { cx.defer(move |cx| cx.notify(v)); } }
        }, move |b, _, window, _| {
            let droite = b.origin.x + b.size.width;
            for (x, y, l, h, c) in barres {
                window.paint_quad(gpui::fill(Bounds::new(gpui::point(droite - px(x + l), b.origin.y + px(y.round())), gpui::size(px(l), px(h))), c));
            }
        }).absolute().size_full());
        let page_en = move |b: Bounds<gpui::Pixels>, q: gpui::Point<gpui::Pixels>| {
            let h = f32::from(b.size.height) - 32.;
            (((f32::from(q.y - b.origin.y) - 16.) / h.max(1.) * n as f32).max(0.) as usize).min(n - 1)
        };
        d.on_mouse_move(cx.listener(move |this, ev: &gpui::MouseMoveEvent, _, cx| {
                let b = this.vs.bornes_tranche.get();
                let i = page_en(b, ev.position);
                let tire = ev.pressed_button == Some(gpui::MouseButton::Left);
                let y = f32::from(ev.position.y - b.origin.y);
                if this.vs.apercu != Some((i, y)) || tire {
                    this.vs.apercu = Some((i, y));
                    if let (true, Some(v)) = (tire, this.vue.clone()) { v.update(cx, |v, cx| v.go_to_page_direct(i, cx)); }
                    cx.notify();
                }
            }))
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, ev: &gpui::MouseDownEvent, window, cx| {
                let i = page_en(this.vs.bornes_tranche.get(), ev.position);
                cx.stop_propagation();
                this.aller_page(i, window, cx);
            }))
            .on_hover(cx.listener(|this, dessus: &bool, _, cx| if !dessus { this.vs.apercu = None; cx.notify(); }))
            .children(vise.map(|i| self.apercu_page(i, haut, p, cx)))
            .into_any_element()
    }
    fn apercu_page(&mut self, i: usize, haut: f32, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let y = self.vs.apercu.map(|a| a.1).unwrap_or(0.);
        let (w, h) = self.vue.as_ref().map(|v| v.read(cx).taille_page(i)).unwrap_or((1., 1.4));
        let (l, hp) = (150., (150. * h / w.max(1.)).min(230.));
        let im = self.miniature(i, cx);
        let nb = self.surlignages.iter().filter(|s| s.page == i && !s.note.is_empty()).count();
        let titre = self.chapitre(i, cx);
        let t = apparait("apercu", 130);
        gpui::deferred(div().absolute().right(px(L_TRANCHE + 6. - (1. - t) * 8.)).top(px((y - hp / 2.).clamp(6., (haut - hp - 64.).max(6.)))).w(px(l + 16.)).p(px(8.)).rounded(px(10.))
            .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().opacity(t).flex().flex_col().gap(px(5.)).text_size(px(12.)).text_color(p.texte_doux)
            .child(div().w(px(l)).h(px(hp)).bg(p.fond_pages).children(im.map(|im| img(im).size_full().object_fit(gpui::ObjectFit::Contain))))
            .child(div().flex().gap(px(8.)).child(div().flex_1().min_w_0().truncate().child(titre.unwrap_or_default())).child(div().text_color(p.texte).child((i + 1).to_string())))
            .when(nb > 0, |d| d.child(format!("{nb} commentaire{}", if nb > 1 { "s" } else { "" }))))
            .with_priority(2).into_any_element()
    }

    // ---------- Volet Affichage ----------
    pub fn icone_affichage(&self) -> &'static str {
        if self.vs.ensemble { return "i/aff-ensemble.svg"; }
        ["i/aff-page.svg", "i/aff-deux.svg", "i/aff-livre.svg"][(self.vs.mise / 2).min(2) as usize]
    }
    pub fn volet_affichage(&self, t: f32, haut: f32, droite: f32, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let e = self.etat(cx);
        let (mise, papier) = (self.vs.mise, self.vs.papier);
        let modes = [("i/aff-page.svg", "Une page"), ("i/aff-deux.svg", "Deux pages"), ("i/aff-livre.svg", "Livre"), ("i/aff-ensemble.svg", "Toutes les pages")];
        let titre = |t: &'static str| div().h(px(28.)).px(px(10.)).flex().items_center().text_size(px(12.)).text_color(p.texte_doux).child(t);
        let trait_ = || div().my(px(5.)).mx(px(10.)).h(px(1.)).bg(p.bordure);
        let choix = div().flex().flex_col().children(modes.into_iter().enumerate().map(|(k, (ico, nom))| {
            let ici = if k == 3 { self.vs.ensemble } else { !self.vs.ensemble && (mise / 2) as usize == k };
            div().id(("mode", k)).h(px(32.)).px(px(10.)).rounded(px(7.)).flex().items_center().gap(px(10.)).cursor_pointer().doux(format!("mode-{k}"), p.survol)
                .child(icone(ico, p.texte, 18.)).child(div().flex_1().child(nom))
                .when(ici, |d| d.child(icone("i/coche.svg", p.texte, 18.)))
                .on_click(cx.listener(move |this, _, window, cx| match k {
                    3 => { if !this.vs.ensemble { this.basculer_ensemble(window, cx); this.vs.volet = true; } }
                    // Un livre se feuillette ; les autres gardent le defilement choisi.
                    2 => this.regler_affichage(5, papier, cx),
                    _ => this.regler_affichage(k as u8 * 2 + mise % 2, papier, cx),
                }))
        }));
        let rang = |nom: &'static str| div().min_h(px(36.)).px(px(10.)).flex().items_center().justify_between().gap(px(12.)).child(nom);
        let continu = mise % 2 == 0;
        let tc = anime("aff-continu", oui(continu), 180);
        let bascule = div().id("aff-continu").relative().w(px(36.)).h(px(20.)).flex_none().rounded_full().cursor_pointer().bg(p.actif)
            .child(div().absolute().inset_0().rounded_full().bg(p.accent.opacity(tc)))
            .child(div().absolute().top(px(2.)).left(px(2. + 16. * tc)).size(px(16.)).rounded_full().bg(h(0xffffff)).shadow_sm())
            .on_click(cx.listener(move |this, _, _, cx| this.regler_affichage(mise ^ 1, papier, cx)));
        let zoom = e.as_ref().map(|e| (e.zoom * 100.).round() as i32).unwrap_or(100);
        let (large, entiere) = e.as_ref().map(|e| (e.largeur, e.entiere)).unwrap_or_default();
        // Chaque couleur porte son nom : on quitte le sepia sans avoir a deviner.
        let papiers = div().flex().gap(px(4.)).px(px(6.)).pb(px(2.)).children([(0xffffffu32, 0x26282bu32), (0xe9d6b3, 0x4a3a28), (0x1f2225, 0xd7d8da), (0xfdeed8, 0x2c2620)].into_iter().enumerate().map(|(k, (f, enc))| {
            let ici = papier as usize == k;
            div().id(("papier", k)).flex_1().min_w_0().py(px(6.)).rounded(px(7.)).flex().flex_col().items_center().gap(px(5.)).cursor_pointer()
                .doux(format!("papier-{k}"), p.survol)
                .child(div().w(px(30.)).h(px(38.)).rounded(px(3.)).bg(h(f)).text_color(h(enc)).font_family("Georgia").text_size(px(15.))
                    .flex().items_center().justify_center().child("a")
                    .map(|d| if ici { d.border_2().border_color(p.accent) } else { d.border_1().border_color(p.bordure) }))
                .child(div().text_size(px(11.5)).text_color(if ici { p.texte } else { p.texte_doux })
                    .when(ici, |d| d.font_weight(FontWeight::MEDIUM)).child(COULEURS_PAGES[k]))
                .on_click(cx.listener(move |this, _, _, cx| this.regler_affichage(mise, k as u8, cx)))
        }));
        let tourner = |id, ico, bulle| bouton_icone_taille(id, ico, 21., false, bulle, p);
        let volet = div().w(px(292.)).p(px(6.)).rounded(px(12.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().opacity(t)
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(titre("Affichage")).child(choix).child(trait_())
            .child(titre("Couleur des pages")).child(papiers).child(trait_())
            .child(rang("Défilement continu").child(bascule))
            .child(trait_())
            .child(rang("Taille").child(div().flex().items_center().gap(px(2.))
                .child(bouton_icone("zmoins", "i/moins.svg", false, "Zoom arrière (-)", p).on_click(sur_vue(|v, cx| v.zoom_out(cx), cx)))
                .child(div().id("zoom").w(px(50.)).h(px(26.)).rounded(px(6.)).flex().items_center().justify_center().cursor_pointer().doux("zoom", p.survol).child(format!("{zoom} %"))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Taille réelle (Ctrl+0)".into(), p)).into())
                    .on_click(sur_vue(|v, cx| v.reset_zoom(cx), cx)))
                .child(bouton_icone("zplus", "i/plus.svg", false, "Zoom avant (+)", p).on_click(sur_vue(|v, cx| v.zoom_in(cx), cx)))
                .child(separateur(p))
                .child(bouton_icone("largeur", "i/largeur.svg", large, "Ajuster à la largeur (W)", p).on_click(sur_vue(|v, cx| v.fit_width(cx), cx)))
                .child(bouton_icone("entiere", "i/entiere.svg", entiere, "Page entière (P)", p).on_click(sur_vue(|v, cx| v.fit_page(cx), cx)))))

            .child(rang("Tourner").child(div().flex().gap(px(4.))
                .child(tourner("tourner-g", "i/rotation-g.svg", "Tourner de 90° à gauche (Maj+R)").on_click(sur_vue(|v, cx| v.tourner_gauche(cx), cx)))
                .child(tourner("tourner-d", "i/rotation-d.svg", "Tourner de 90° à droite (R)").on_click(sur_vue(|v, cx| v.tourner(cx), cx)))));
        gpui::deferred(div().absolute().inset_0()
            .when(self.vs.volet, |d| d.occlude().on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| { this.vs.volet = false; cx.notify(); })))
            .child(div().absolute().top(px(haut - (1. - t) * 8.)).right(px(droite)).child(volet))).with_priority(3).into_any_element()
    }

    // ---------- Commentaires ----------
    fn champ_de(&mut self, id: u64, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> Entity<Champ> {
        if let Some((c, _)) = self.vs.champs.get(&id) { return c.clone(); }
        let note = self.surlignages.iter().find(|s| s.id == id).map(|s| s.note.clone()).unwrap_or_default();
        let champ = cx.new(|cx| Champ::new(note, "Votre commentaire", p.texte_pale, p.accent, cx));
        let a = cx.subscribe_in(&champ, window, move |this, c, e: &EvtChamp, window, cx| match e {
            EvtChamp::Change => {
                let t = c.read(cx).texte().to_string();
                if let Some(s) = this.surlignages.iter_mut().find(|s| s.id == id) { s.note = t; }
                this.garder_surlignages();
                cx.notify();
            }
            EvtChamp::Quitte | EvtChamp::Valide | EvtChamp::Suivant(_) => this.refocaliser(window, cx),
        });
        let f = champ.focus_handle(cx);
        let b = cx.on_blur(&f, window, move |this, _, cx| this.finir_commentaire(id, cx));
        self.vs.champs.insert(id, (champ.clone(), [a, b]));
        champ
    }
    pub fn garder_surlignages(&self) {
        if let Some(c) = &self.courant { ecrire_surlignages(c, &self.surlignages); }
    }
    /// On quitte la saisie : un commentaire libre reste vide n'est pas garde.
    fn finir_commentaire(&mut self, id: u64, cx: &mut Context<Self>) {
        if self.vs.actif == Some(id) { self.vs.actif = None; }
        if self.surlignages.iter().any(|s| s.id == id && s.citation.is_empty() && s.note.trim().is_empty()) {
            self.supprimer_surlignage(id, cx);
        }
        cx.notify();
    }
    pub fn supprimer_surlignage(&mut self, id: u64, cx: &mut Context<Self>) {
        self.surlignages.retain(|s| s.id != id);
        self.vs.survole = None;
        if self.vs.actif == Some(id) { self.vs.actif = None; }
        self.vs.hauteurs.borrow_mut().remove(&id);
        self.garder_surlignages();
        self.pousser_surlignages(cx);
        // Le champ est peut-etre en train de signaler sa fermeture : il part juste apres.
        let moi = cx.entity().downgrade();
        cx.defer(move |cx| { let _ = moi.update(cx, |this, cx| { this.vs.champs.remove(&id); cx.notify(); }); });
        cx.notify();
    }
    /// Ouvre la carte d'un commentaire et place le curseur dedans.
    pub fn ecrire_commentaire(&mut self, id: u64, window: &mut Window, cx: &mut Context<Self>) {
        self.vs.actif = Some(id);
        let p = palette(self.sombre.get());
        let c = self.champ_de(id, p, window, cx);
        let f = c.focus_handle(cx);
        window.defer(cx, move |window, cx| window.focus(&f, cx));
        cx.notify();
    }
    /// Commentaire libre, a l'endroit clique.
    pub fn commenter_ici(&mut self, page: usize, x: f32, y: f32, window: &mut Window, cx: &mut Context<Self>) {
        self.vs.pose = false;
        let id = self.id_libre();
        self.surlignages.push(Surlignage { id, page, occurrence: 0, couleur: "rose".into(), citation: String::new(), note: String::new(), x, y });
        self.surlignages.sort_by(|a, b| (a.page as f32 + a.y).total_cmp(&(b.page as f32 + b.y)));
        self.garder_surlignages();
        self.pousser_surlignages(cx);
        self.ecrire_commentaire(id, window, cx);
    }
    pub fn id_libre(&self) -> u64 { self.surlignages.iter().map(|s| s.id + 1).max().unwrap_or(0) }
    pub fn armer_pose(&mut self, oui: bool, cx: &mut Context<Self>) {
        self.vs.pose = oui;
        self.vs.ensemble = false;
        if oui { self.oublier_mode_dessin(cx); }
        if let Some(v) = self.vue.clone() { v.update(cx, |v, cx| v.set_pose(oui, cx)); }
        cx.notify();
    }

    /// Place de la marge, de 0 a 1 : elle s'ouvre quand le document a des commentaires.
    pub fn marge_voulue(&self, largeur: f32) -> bool {
        let assez = largeur > if self.vs.mise >= 2 { 1050. } else { 800. };
        let notes = self.surlignages.iter().any(|s| !s.note.is_empty() || self.vs.actif == Some(s.id));
        self.reglages.notes && assez && notes && self.vue.is_some()
    }
    pub fn marge_visible(&self, largeur: f32) -> f32 { anime("marge", oui(self.marge_voulue(largeur)), 240) }
    /// La souris arrive sur un passage (ou sur sa bande) ou s'en va. Un petit delai evite que la
    /// bande clignote au passage, et laisse le temps d'aller cliquer dessus.
    pub fn survoler_note(&mut self, id: Option<u64>, cx: &mut Context<Self>) {
        self.vs.survol_n += 1;
        let n = self.vs.survol_n;
        if id.is_some() && id == self.vs.survole { return; }
        let delai = if id.is_some() { 130 } else { 300 };
        cx.spawn(async move |this, cx| {
            cx.background_executor().timer(std::time::Duration::from_millis(delai)).await;
            let _ = this.update(cx, |this, cx| if this.vs.survol_n == n && this.vs.survole != id { this.vs.survole = id; cx.notify(); });
        }).detach();
    }
    /// Un commentaire, dans une bande sous son passage : lu au survol, ecrit sur place.
    fn bande_note(&mut self, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.vue.clone()?;
        let id = self.vs.actif.or(self.vs.survole)?;
        let s = self.surlignages.iter().find(|s| s.id == id)?.clone();
        let ecrire = self.vs.actif == Some(id);
        if !ecrire && s.note.trim().is_empty() { return None; }
        let ((x, haut, bas), (lv, hv)) = {
            let v = v.read(cx);
            let (w, h) = v.taille_page(s.page);
            let (l, k) = (0.024, w / h.max(1.));
            let zone = gpui_pdf::NormRect { x: s.x - l / 2., y: s.y - l * k / 2., w: l, h: l * k };
            (v.cadre_dans_vue(s.page, &s.citation, s.occurrence, zone)?, v.taille_vue())
        };
        if !ecrire && (bas < 0. || haut > hv) { return None; }
        let l = 380_f32.min(lv - 16.);
        let cle = id | 1 << 62;
        let hb = self.vs.hauteurs.borrow().get(&cle).copied().unwrap_or(if ecrire { 84. } else { 44. });
        // Sous le passage ; au-dessus quand la place manque en bas.
        let y = if bas + 8. + hb <= hv - 8. { bas + 8. } else { haut - 8. - hb }.clamp(8., (hv - hb - 8.).max(8.));
        let t = apparait(&format!("bande-{id}"), 130);
        let hauteurs = self.vs.hauteurs.clone();
        let petit = |nom: &'static str, ico: &'static str, bulle: &'static str| div().id(nom).size(px(26.)).flex_none().rounded(px(7.)).flex().items_center().justify_center().cursor_pointer()
            .hover(move |s| s.bg(p.survol)).child(icone(ico, p.texte, 18.)).tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into());
        let oter = petit("bande-oter", "i/supprimer.svg", if s.citation.is_empty() { "Supprimer" } else { "Supprimer le surlignage et son commentaire" })
            .on_click(cx.listener(move |this, _, window, cx| { this.supprimer_surlignage(id, cx); this.refocaliser(window, cx); }));
        let corps = if ecrire {
            let champ = self.champ_de(id, p, window, cx);
            let mut pied = div().flex().items_center().gap(px(7.)).pt(px(8.));
            for (k, (nom, coul)) in PdfView::COULEURS_SURLIGNAGE.iter().enumerate() {
                pied = pied.child(div().id(("bande-couleur", k)).size(px(16.)).rounded_full().border_2()
                    .border_color(if s.couleur == *nom { p.texte } else { ha(0) }).bg(h(*coul)).cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.surlignages.iter_mut().find(|s| s.id == id) { s.couleur = nom.to_string(); }
                        this.garder_surlignages();
                        this.pousser_surlignages(cx);
                        cx.notify();
                    })));
            }
            div().flex().flex_col().px(px(12.)).pt(px(9.)).pb(px(7.)).child(div().line_height(px(19.)).child(champ))
                .child(pied.child(div().flex_1()).child(oter)
                    .child(div().id("bande-garder").flex_none().h(px(26.)).px(px(11.)).flex().items_center().rounded(px(7.)).cursor_pointer()
                        .bg(p.texte).text_color(p.contenu).text_size(px(12.)).font_weight(FontWeight::MEDIUM).child("Enregistrer")
                        .tooltip(move |_, cx| cx.new(|_| Bulle("Ctrl+Entrée".into(), p)).into())
                        .on_click(cx.listener(move |this, _, window, cx| { this.refocaliser(window, cx); this.finir_commentaire(id, cx); }))))
        } else {
            div().flex().items_start().gap(px(8.)).pl(px(12.)).pr(px(7.)).py(px(7.))
                .child(div().h(px(26.)).flex().flex_none().items_center().child(pastille(couleur_surlignage(&s.couleur), 9.)))
                .child(div().id("bande-texte").flex_1().min_w_0().max_h(px(190.)).overflow_y_scroll().py(px(3.5)).line_height(px(19.)).child(s.note.clone()))
                .child(petit("bande-modifier", "i/modifier.svg", "Modifier").on_click(cx.listener(move |this, _, window, cx| this.ecrire_commentaire(id, window, cx))))
                .child(oter)
        };
        Some(div().id("bande").absolute().left(px(x.clamp(8., (lv - l - 8.).max(8.)))).top(px(y + 5. * (1. - t))).w(px(l)).opacity(t).block_mouse_except_scroll()
            .rounded(px(11.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
            .on_hover(cx.listener(move |this, dessus: &bool, _, cx| this.survoler_note(dessus.then_some(id), cx)))
            .on_mouse_down(gpui::MouseButton::Left, |_, _, cx| cx.stop_propagation())
            .child(corps)
            .child(gpui::canvas(move |b, _, cx| {
                let n = f32::from(b.size.height);
                if hauteurs.borrow_mut().insert(cle, n).is_none_or(|v| (v - n).abs() > 0.5) {
                    if let Some(v) = VUE_RACINE.get() { cx.defer(move |cx| cx.notify(v)); }
                }
            }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
            .into_any_element())
    }
    pub fn a_des_commentaires(&self) -> bool { self.surlignages.iter().any(|s| !s.note.is_empty()) }
    pub fn basculer_notes(&mut self, cx: &mut Context<Self>) {
        self.reglages.notes = !self.reglages.notes;
        ecrire_reglages(&self.reglages);
        cx.notify();
    }
    /// La marge et les infos ne doivent pas couper la page : si la place manque, la page retrecit
    /// quand elles s'ouvrent et reprend sa taille quand elles se ferment (sauf si on a zoome entre-temps).
    pub fn faire_place(&mut self, ouverte: bool, largeur: f32, cx: &mut Context<Self>) {
        let etat = (ouverte, self.infos);
        if etat == self.vs.a_droite || self.reprise.is_some() || self.zoom_en_attente || self.precedente.is_some() { return; }
        let Some(v) = self.vue.clone().filter(|v| v.read(cx).is_loaded()) else { return };
        self.vs.a_droite = etat;
        let (zoom, rangee, suit) = { let v = v.read(cx); (v.zoom_factor(), v.largeur_rangee(), v.fits_width() || v.fits_page()) };
        // Un zoom ajuste a la fenetre suit deja la place disponible.
        if suit { self.vs.zoom_marge = None; return; }
        // Zoom choisi par l'utilisateur, avant que la page ne retrecisse.
        let voulu = self.vs.zoom_marge.take().filter(|z| (z.1 - zoom).abs() < 0.01).map_or(zoom, |z| z.0);
        let place = largeur - 2. * self.marge() - L_TRANCHE - 26.;
        let z = zoom_place(voulu, rangee * voulu / zoom.max(0.01), place, ouverte, self.infos);
        if z < voulu { self.vs.zoom_marge = Some((voulu, z)); }
        if (z - zoom).abs() > 0.001 { cx.defer(move |cx| v.update(cx, |v, cx| v.set_zoom(z, cx))); }
    }
    pub fn marge_notes(&mut self, t: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.vue.clone()?;
        // La hauteur exacte d'un passage n'est connue qu'une fois le texte de sa page lu.
        let mut change = false;
        for s in self.surlignages.iter_mut().filter(|s| s.y < 0.) {
            if let Some(r) = v.read(cx).rect_citation(s.page, &s.citation, s.occurrence) {
                (s.x, s.y) = (r.x, r.y);
                change = true;
            }
        }
        if change { self.garder_surlignages(); }
        // Commentaires masques a droite (ou fenetre etroite) : la bande, pres du passage.
        if t <= 0. { return self.bande_note(p, window, cx); }
        let mut cartes: Vec<(f32, Surlignage)> = self.surlignages.iter()
            .filter(|s| !s.note.is_empty() || self.vs.actif == Some(s.id))
            .map(|s| (v.read(cx).y_dans_vue(s.page, s.x, s.y.max(0.)) - 8., s.clone())).collect();
        cartes.sort_by(|a, b| a.0.total_cmp(&b.0));
        let vue_h = f32::from(window.viewport_size().height);
        let mut bas = f32::MIN;
        let mut col = div().relative().h_full().w(px(L_MARGE)).flex_none();
        for (y, s) in cartes {
            let haut = self.vs.hauteurs.borrow().get(&s.id).copied().unwrap_or(66.);
            let y = y.max(bas);
            bas = y + haut + 8.;
            if bas < -20. || y > vue_h { continue; }
            col = col.child(self.carte_note(&s, y, p, window, cx));
        }
        Some(div().h_full().flex_none().w(px(L_MARGE * t)).overflow_hidden().opacity(t).child(col).into_any_element())
    }
    fn carte_note(&mut self, s: &Surlignage, y: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> gpui::Stateful<gpui::Div> {
        let id = s.id;
        let actif = self.vs.actif == Some(id);
        let champ = self.champ_de(id, p, window, cx);
        let cle = format!("carte-{id}");
        let (dessus, a) = (survol(&cle), anime(&format!("carte-active-{id}"), oui(actif), 160));
        let hauteurs = self.vs.hauteurs.clone();
        let petit = |nom: &'static str, ico: &'static str, bulle: &'static str| div().id((nom, id as usize)).size(px(22.)).rounded(px(6.)).flex().items_center().justify_center().cursor_pointer()
            .hover(move |s| s.bg(p.survol)).child(icone(ico, p.texte, 18.)).tooltip(move |_, cx| cx.new(|_| Bulle(bulle.into(), p)).into());
        let c = couleur_surlignage(&s.couleur);
        let (page, texte) = (s.page, if s.note.is_empty() { s.citation.clone() } else { s.note.clone() });
        let mut tete = div().h(px(22.)).flex().items_center().gap(px(7.)).text_size(px(12.)).text_color(p.texte_pale);
        if actif {
            for (k, (nom, coul)) in PdfView::COULEURS_SURLIGNAGE.iter().enumerate() {
                let choisie = s.couleur == *nom;
                tete = tete.child(div().id(("carte-couleur", id as usize * 8 + k)).size(px(16.)).rounded_full().border_2()
                    .border_color(if choisie { p.texte } else { ha(0) }).bg(h(*coul)).cursor_pointer()
                    .on_click(cx.listener(move |this, _, _, cx| {
                        if let Some(s) = this.surlignages.iter_mut().find(|s| s.id == id) { s.couleur = nom.to_string(); }
                        this.garder_surlignages();
                        this.pousser_surlignages(cx);
                        cx.notify();
                    })));
            }
        } else {
            tete = tete.child(pastille(c, 9.)).child(format!("Page {}", page + 1));
        }
        tete = tete.child(div().flex_1()).when(actif || dessus > 0., |d| d.child(div().flex().opacity(dessus.max(a))
            .child(petit("carte-copier", "i/copier.svg", "Copier").on_click(move |_, _, cx| cx.write_to_clipboard(gpui::ClipboardItem::new_string(texte.clone()))))
            .child(petit("carte-oter", "i/supprimer.svg", "Supprimer").on_click(cx.listener(move |this, _, window, cx| {
                this.supprimer_surlignage(id, cx);
                this.refocaliser(window, cx);
            })))));
        div().id(("carte", id as usize)).absolute().left(px(4.)).top(px(y)).w(px(L_MARGE - 14.)).px(px(11.)).pt(px(7.)).pb(px(10.)).rounded(px(9.))
            .bg(p.contenu).border_1().border_color(if actif { p.accent.opacity(0.5) } else { p.bordure })
            .map(|d| if actif || dessus > 0.5 { d.shadow_md() } else { d.shadow_sm() })
            .suivre_survol(cle)
            .on_mouse_down(gpui::MouseButton::Left, cx.listener(move |this, _, window, cx| {
                cx.stop_propagation();
                if this.vs.actif != Some(id) { this.ecrire_commentaire(id, window, cx); }
            }))
            .child(tete).child(div().pt(px(3.)).line_height(px(19.)).child(champ))
            .child(gpui::canvas(move |b, _, cx| {
                let n = f32::from(b.size.height);
                if hauteurs.borrow_mut().insert(id, n).is_none_or(|v| (v - n).abs() > 0.5) {
                    if let Some(v) = VUE_RACINE.get() { cx.defer(move |cx| cx.notify(v)); }
                }
            }, |_, _, _, _| {}).absolute().top_0().left_0().size_full())
    }

    // ---------- Barre d'outils ----------
    pub fn barre_outils(&self, p: Pal, largeur: f32, cx: &mut Context<Self>) -> AnyElement {
        let etat = self.etat(cx);
        let recherche = anime("recherche", oui(etat.as_ref().is_some_and(|e| e.recherche)), 220);
        let l_recherche = (largeur - 330.).clamp(200., 340.);
        let place = largeur - l_recherche * recherche;
        let chapitre = etat.as_ref().filter(|e| e.charge && !self.vs.ensemble && place > 460.).and_then(|e| self.chapitre(e.pages.1, cx));
        // Titre du chapitre, sous le nom de l'onglet. Toute la place sert a deplacer la fenetre.
        let gauche = div().flex_1().flex_basis(px(0.)).min_w_0().h_full().flex().items_center().pl(px(66.)).pr(px(10.)).overflow_hidden()
            .window_control_area(WindowControlArea::Drag)
            .when_some(chapitre, |d, titre| d.child(div().min_w_0().truncate().text_color(p.texte_doux).child(titre)));
        let mut milieu = div().flex().flex_none().items_center().gap(px(2.));
        let mut droite = div().flex_1().flex_basis(px(0.)).flex().items_center().justify_end().gap(px(3.));
        if let Some(e) = etat.as_ref().filter(|e| e.charge) {
            let saisie = e.saisie_page.is_some();
            let nombre = div().id("champ-page").min_w(px(84.)).h(px(28.)).px(px(8.)).flex().flex_none().items_center().justify_center().gap(px(5.)).rounded(px(7.)).cursor_pointer()
                .map(|d| if saisie { d.border_1().border_color(p.accent) } else { d.doux("champ-page", p.survol) })
                .child(match &e.saisie_page {
                    Some(s) => div().child(format!("{s}|")).into_any_element(),
                    None => div().flex().gap(px(4.)).child(div().font_weight(FontWeight::SEMIBOLD).child(e.page.to_string()))
                        .child(div().text_color(p.texte_doux).child(format!("sur {}", e.total))).into_any_element(),
                })
                .tooltip(move |_, cx| cx.new(|_| Bulle("Vue d'ensemble des pages (G : aller à une page)".into(), p)).into())
                .on_click(cx.listener(|this, _, window, cx| this.basculer_ensemble(window, cx)));
            milieu = milieu
                .child(bouton_icone("prec", "i/gauche.svg", false, "Page précédente (Gauche)", p).on_click(sur_vue(|v, cx| v.prev_page(cx), cx)))
                .child(nombre)
                .child(bouton_icone("suiv", "i/droite.svg", false, "Page suivante (Droite)", p).on_click(sur_vue(|v, cx| v.next_page(cx), cx)));
            if recherche > 0. {
                let vide = e.requete.is_empty();
                droite = droite.child(div().flex().flex_none().items_center().gap(px(2.)).w(px(l_recherche * recherche)).overflow_hidden().opacity(recherche)
                    .child(div().id("zone-recherche").flex_1().min_w(px(90.)).flex().items_center().gap(px(6.)).h(px(28.)).px(px(8.)).mr(px(4.))
                        .rounded(px(7.)).border_1().border_color(p.accent).bg(p.contenu)
                        .child(div().flex_1().min_w_0().truncate().text_size(px(12.)).text_color(if vide { p.texte_pale } else { p.texte })
                            .child(if vide { SharedString::from("Rechercher") } else { format!("{}|", e.requete).into() }))
                        .child(div().text_size(px(11.)).text_color(p.texte_pale).child(e.statut.clone()))
                        .on_click(sur_vue(|_, _| {}, cx)))
                    .child(bouton_icone("res-prec", "i/haut.svg", false, "Résultat précédent (Maj+Entrée)", p).on_click(sur_vue(|v, cx| v.prev_match(cx), cx)))
                    .child(bouton_icone("res-suiv", "i/bas.svg", false, "Résultat suivant (Entrée)", p).on_click(sur_vue(|v, cx| v.next_match(cx), cx))));
            }
            let volet = self.vs.volet;
            droite = droite
                .child(bouton_icone("dessiner", "i/stylo.svg", self.dessins.actif, "Dessiner et signer (Ctrl+Maj+D)", p).on_click(cx.listener(|this, _, window, cx| this.basculer_dessin(window, cx))))
                .child(bouton_icone("commenter", "i/commentaire.svg", self.vs.pose, "Commenter : cliquez ensuite dans la page", p)
                    .on_click(cx.listener(|this, _, _, cx| { let o = !this.vs.pose; this.armer_pose(o, cx); })))
                .when(self.a_des_commentaires(), |d| d.child(bouton_icone("marge", "i/marge.svg", self.reglages.notes, if self.reglages.notes { "Masquer les commentaires à droite (Ctrl+Maj+M)" } else { "Afficher tous les commentaires à droite (Ctrl+Maj+M)" }, p)
                    .on_click(cx.listener(|this, _, _, cx| this.basculer_notes(cx)))))
                .child(bouton_icone("recherche", "i/recherche.svg", e.recherche, "Rechercher (Ctrl+F)", p).on_click(sur_vue(|v, cx| v.toggle_search(cx), cx)))
                .child(div().id("affichage").size(px(28.)).rounded(px(7.)).flex().flex_none().items_center().justify_center().cursor_pointer()
                    .map(|d| if volet { d.bg(p.actif) } else { d.doux("affichage", p.survol) })
                    .child(svg().path(self.icone_affichage()).size(px(18.)).text_color(p.texte))
                    .tooltip(move |_, cx| cx.new(|_| Bulle("Affichage et couleur des pages".into(), p)).into())
                    .on_click(cx.listener(|this, _, _, cx| { this.vs.volet = !this.vs.volet; this.menu = false; cx.notify(); })))
                .child(bouton_icone("menu", "i/menu.svg", self.menu, "Plus d'outils", p)
                    .on_click(cx.listener(|this, _, _, cx| { this.menu = !this.menu; this.vs.volet = false; cx.notify(); })));
        }
        div().h(px(HAUT_OUTILS)).flex_none().w_full().flex().items_center().px(px(8.)).bg(p.laterale).child(gauche).child(milieu).child(droite).into_any_element()
    }
}

/// Ecrit la copie annotee ; renvoie le nombre de passages introuvables. Le fichier n'apparait
/// a sa place qu'une fois complet et relu.
fn ecrire_copie(source: &std::path::Path, cible: &std::path::Path, notes: Vec<Surlignage>, rubans: Vec<(usize, String)>, reponses: Vec<(String, String)>, dessins: Vec<dessin::Trait>) -> Result<usize, String> {
    let meme = |a: &std::path::Path, b: &std::path::Path| matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b);
    if meme(source, cible) { return Err("Choisissez un autre nom : l'original n'est jamais remplacé.".into()); }
    let (sortie, _, perdus) = fabriquer_copie(source, notes, rubans, reponses, dessins)?;
    poser_fichier(cible, &sortie)?;
    Ok(perdus)
}
/// La copie en memoire : ses octets, le document relu, et le nombre de passages introuvables.
type Copie = (Arc<Vec<u8>>, Arc<gpui_pdf::Document>, usize);
fn fabriquer_copie(source: &std::path::Path, notes: Vec<Surlignage>, rubans: Vec<(usize, String)>, reponses: Vec<(String, String)>, dessins: Vec<dessin::Trait>) -> Result<Copie, String> {
    let mut octets = documents::lire(source)?;
    if !reponses.is_empty() { octets = formulaire::remplir(&octets, &reponses, false)?; }
    let doc = gpui_pdf::parse(Arc::new(octets.clone())).map_err(|e| match e {
        gpui_pdf::LoadError::Locked => copie::PROTEGE.to_string(),
        gpui_pdf::LoadError::Other(_) => "Ce PDF n'a pas pu être relu pour en faire une copie.".to_string(),
    })?;
    let pages = gpui_pdf::page_dims(&doc);
    let mut textes: HashMap<usize, Option<gpui_pdf::PageText>> = HashMap::new();
    let mut perdus = 0;
    let marques: Vec<copie::Marque> = notes.into_iter().filter_map(|s| {
        let libre = s.citation.is_empty();
        let rects: Vec<[f32; 4]> = if libre {
            vec![[s.x, s.y, 0., 0.]]
        } else {
            let t = textes.entry(s.page).or_insert_with(|| gpui_pdf::extract_page_text(&doc, s.page));
            t.as_ref().map(|t| t.locate(&s.citation, s.occurrence).into_iter().map(|r| [r.x, r.y, r.w, r.h]).collect()).unwrap_or_default()
        };
        if rects.is_empty() { perdus += 1; return None; }
        let couleur = PdfView::COULEURS_SURLIGNAGE.iter().find(|c| c.0 == s.couleur).map_or(0xf5c518, |c| c.1);
        Some(copie::Marque { id: s.id, page: s.page, couleur, rects, note: s.note, libre })
    }).collect();
    let dessins = dessin::pour_copie(dessins, &pages);
    let sortie = if marques.is_empty() && rubans.is_empty() && dessins.is_empty() { octets } else { copie::copie_annotee(octets, &marques, &rubans, &dessins, &copie::maintenant())? };
    let sortie = Arc::new(sortie);
    // Relue avant d'etre posee : une copie abimee ne doit jamais remplacer un bon fichier.
    let relu = gpui_pdf::parse(sortie.clone()).ok().filter(|d| gpui_pdf::page_dims(d).len() == pages.len());
    let relu = relu.ok_or("La copie n'a pas pu être vérifiée ; rien n'a été enregistré.")?;
    Ok((sortie, relu, perdus))
}
/// Ecrit a cote puis renomme : un arret en route ne laisse jamais un fichier a moitie ecrit.
pub fn poser_fichier(cible: &std::path::Path, octets: &[u8]) -> Result<(), String> {
    let ecrit = |e: std::io::Error| format!("Le fichier n'a pas pu être enregistré ({e}).");
    let provisoire = cible.with_extension("pdf.partiel");
    fs::write(&provisoire, octets).map_err(ecrit)?;
    fs::rename(&provisoire, cible).map_err(|e| { let _ = fs::remove_file(&provisoire); ecrit(e) })
}

pub fn h_ruban() -> Hsla { h(RUBAN) }

/// Presque noir sur un fond clair, blanc sur un fond sombre, quelle que soit sa teinte :
/// c'est la luminance percue qui decide (un jaune vif est clair, un bleu vif est sombre).
fn encre_sur(fond: Hsla) -> Hsla {
    let c = fond.to_rgb();
    let lin = |v: f32| if v <= 0.04045 { v / 12.92 } else { ((v + 0.055) / 1.055).powf(2.4) };
    let lum = 0.2126 * lin(c.r) + 0.7152 * lin(c.g) + 0.0722 * lin(c.b);
    if lum > 0.18 { h(0x111214) } else { h(0xffffff) }
}

/// Derniere ligne du plan commencee a cette page. Une ligne qui renvoie loin devant (annexe,
/// index cite au debut) n'arrete pas la recherche.
fn ligne_du_plan(pages: impl Iterator<Item = Option<usize>>, page: usize) -> Option<usize> {
    pages.enumerate().filter_map(|(i, p)| p.filter(|p| *p <= page).map(|p| (p, i))).max().map(|(_, i)| i)
}

/// Zoom qui garde la rangee entiere (50 % au moins, comme le lecteur). `place` : largeur libre, infos deja retirees.
fn zoom_place(voulu: f32, rangee: f32, place: f32, marge: bool, infos: bool) -> f32 {
    // Page deja plus large que la fenetre sans les infos : c'est un choix, on n'y touche pas.
    let choisi = infos && !marge && rangee > place + L_INFOS;
    let place = if marge { place - L_MARGE } else { place };
    if (marge || infos) && !choisi && rangee > place && place > 200. { (voulu * place / rangee).max(0.5).min(voulu) } else { voulu }
}

#[cfg(test)]
mod essais {
    use super::*;
    #[test]
    fn la_page_reste_entiere_a_cote_des_infos() {
        // Rien a droite : le zoom choisi.
        assert_eq!(zoom_place(1., 800., 900., false, false), 1.);
        // Infos ouvertes : la page rentre juste, ou ne change pas si elle avait la place.
        assert_eq!(zoom_place(1., 800., 600., false, true), 0.75);
        assert_eq!(zoom_place(1., 500., 600., false, true), 1.);
        // Page volontairement tres agrandie : on n'y touche pas.
        assert_eq!(zoom_place(3., 2400., 600., false, true), 3.);
        // Commentaires a droite.
        assert_eq!(zoom_place(1., 800., 400. + L_MARGE, true, false), 0.5);
    }
    #[test]
    fn le_plan_suit_la_page() {
        let plan = [Some(4), None, Some(300), Some(16), Some(16), Some(23), Some(40)];
        let l = |p| ligne_du_plan(plan.into_iter(), p);
        assert_eq!((l(0), l(4), l(16), l(22), l(23), l(39)), (None, Some(0), Some(4), Some(4), Some(5), Some(5)));
        assert_eq!((l(41), l(400)), (Some(6), Some(2)));
    }
    #[test]
    fn l_encre_tranche_sur_le_fond() {
        let (noir, blanc) = (h(0x111214), h(0xffffff));
        for clair in [0xffffff, 0xf4f4f5, 0xe9d6b3, 0xffe000] { assert_eq!(encre_sur(h(clair)), noir); }
        for sombre in [0x1a1c1e, 0x000000, 0x1020c0, 0x4a2f44] { assert_eq!(encre_sur(h(sombre)), blanc); }
    }
}
