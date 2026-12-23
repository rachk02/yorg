//! Deux documents cote a cote : le second dans un volet a droite, avec un defilement lie ou libre.

use super::*;
use gpui::AnyElement;

const H_TETE: f32 = 36.;

struct Volet {
    vue: Entity<PdfView>,
    chemin: PathBuf,
    lie: bool,
    /// Pages d'ecart entre les deux, gardees par le defilement lie.
    ecart: f32,
    /// Vue de gauche suivie, et dernieres places (gauche, droite), en pages.
    gauche: Option<gpui::EntityId>,
    places: (f32, f32),
    page: usize,
    pret: bool,
    /// Affichage du document de gauche avant l'ouverture : zoom, largeur, page entiere.
    avant: (f32, bool, bool),
    _suivi: Subscription,
}
pub struct Comparer {
    volet: Option<Volet>,
    /// Part de la largeur donnee au volet.
    part: f32,
    pub glisse: bool,
    pub choix: bool,
}
impl Default for Comparer {
    fn default() -> Self { Self { volet: None, part: 0.5, glisse: false, choix: false } }
}

/// Ou l'autre document doit aller quand l'un des deux a bouge : (gauche, droite).
fn suite((g, d): (f32, f32), avant: (f32, f32), ecart: f32) -> (Option<f32>, Option<f32>) {
    const PEU: f32 = 0.0015;
    if (d - g - ecart).abs() < PEU { return (None, None); }
    if (g - avant.0).abs() >= PEU { (None, Some(g + ecart)) } else if (d - avant.1).abs() >= PEU { (Some(d - ecart), None) } else { (None, None) }
}

impl Lecteur {
    pub fn basculer_comparer(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        cx.notify();
        if self.comparer.volet.is_some() { return self.fermer_volet(window, cx); }
        if self.vue.is_some() && !self.rangement_retient(cx) { self.comparer.choix = !self.comparer.choix; self.maison.ouverte = false; }
    }
    fn ouvrir_volet(&mut self, chemin: PathBuf, window: &mut Window, cx: &mut Context<Self>) {
        self.comparer.choix = false;
        self.fermer_volet(window, cx);
        let Some(g) = self.vue.clone() else { return };
        self.oublier_mode_dessin(cx);
        let avant = { let v = g.read(cx); (v.zoom_factor(), v.fits_width(), v.fits_page()) };
        let vue = self.creer_vue(&chemin, cx);
        vue.update(cx, |v, cx| { v.set_lecture_seule(); v.set_filtre(0, cx); v.set_mise_en_page(0, cx); v.set_signets(lire_signets(&chemin), cx); });
        let suivi = cx.observe_in(&vue, window, |this: &mut Lecteur, _, window, cx| this.volet_bouge(window, cx));
        self.comparer.volet = Some(Volet { vue, chemin, lie: true, ecart: 0., gauche: None, places: (0., 0.), page: usize::MAX, pret: false, avant, _suivi: suivi });
        if !avant.1 { g.update(cx, |v, cx| v.fit_width(cx)); }
        self.refocaliser(window, cx);
        cx.notify();
    }
    pub fn fermer_volet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = self.comparer.volet.take() else { return };
        v.vue.update(cx, |v, cx| v.release(window, cx));
        // Le document de gauche retrouve son affichage.
        if let Some(g) = self.vue.clone().filter(|g| v.gauche.is_none_or(|id| id == g.entity_id())) {
            g.update(cx, |w, cx| if v.avant.2 { w.fit_page(cx) } else if !v.avant.1 { w.set_zoom(v.avant.0, cx) });
        }
        self.refocaliser(window, cx);
        cx.notify();
    }

    fn volet_bouge(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(v) = &mut self.comparer.volet else { return };
        let (charge, page) = { let w = v.vue.read(cx); (w.is_loaded(), w.current_page_number()) };
        if charge && !v.pret {
            v.pret = true;
            let (vue, c) = (v.vue.clone(), v.chemin.clone());
            // Ses surlignages se voient aussi, en lecture seule.
            let notes = lire_surlignages(&c);
            vue.update(cx, |v, cx| { v.fit_width(cx); let n = surbrillances(notes, v); v.set_highlights(n, cx); });
            cx.notify();
        }
        if let Some(v) = &mut self.comparer.volet { if v.page != page { v.page = page; cx.notify(); } }
        let _ = window;
        self.lier_volets(cx);
    }
    /// L'un des deux documents a bouge : l'autre suit, au meme ecart.
    pub fn lier_volets(&mut self, cx: &mut Context<Self>) {
        let (Some(g), Some(v)) = (self.vue.clone().filter(|_| self.precedente.is_none()), &mut self.comparer.volet) else { return };
        let places = (g.read(cx).position(), v.vue.read(cx).position());
        if !v.pret || !g.read(cx).is_loaded() { return; }
        // Autre document a gauche : l'ecart repart de la.
        if v.gauche != Some(g.entity_id()) { v.gauche = Some(g.entity_id()); v.ecart = places.1 - places.0; v.places = places; return; }
        if !v.lie { v.places = places; return; }
        let (a, b) = suite(places, v.places, v.ecart);
        let d = v.vue.clone();
        if let Some(x) = a { g.update(cx, |w, cx| w.aller_position(x, cx)); }
        if let Some(x) = b { d.update(cx, |w, cx| w.aller_position(x, cx)); }
        let places = (g.read(cx).position(), d.read(cx).position());
        if let Some(v) = &mut self.comparer.volet { v.places = places; }
    }

    /// Place prise a droite, de 0 a 1.
    pub fn ouverture_volet(&self) -> f32 { anime("volet-comparer", oui(self.comparer.volet.is_some()), 220) * self.comparer.part }
    pub fn glisser_volet(&mut self, x: f32, droite: f32, largeur: f32, cx: &mut Context<Self>) {
        self.comparer.part = ((droite - x) / largeur.max(1.)).clamp(0.25, 0.75);
        cx.notify();
    }

    pub fn volet_comparer(&self, l: f32, p: Pal, cx: &mut Context<Self>) -> Option<AnyElement> {
        let v = self.comparer.volet.as_ref()?;
        let w = v.vue.read(cx);
        let total = w.page_count();
        let nom: SharedString = v.chemin.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default().into();
        let corps = if w.is_locked() {
            div().size_full().flex().flex_col().items_center().justify_center().gap(px(8.)).child(icone("i/cadenas.svg", p.texte_doux, 32.))
                .child(div().text_color(p.texte_doux).child("Ce PDF est protégé : la comparaison ne peut pas l'ouvrir.")).into_any_element()
        } else { v.vue.clone().into_any_element() };
        let tete = div().h(px(H_TETE)).flex_none().pl(px(12.)).pr(px(6.)).flex().items_center().gap(px(6.)).bg(p.contenu).border_b_1().border_color(p.bordure)
            .child(icone("i/fichier.svg", p.texte, 18.))
            .child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::MEDIUM).child(nom))
            .when(total > 0, |d| d.child(div().flex_none().text_size(px(12.)).text_color(p.texte_doux).child(format!("{} sur {total}", v.page.min(total)))))
            .child(bouton_icone("volet-lier", "i/lier.svg", v.lie, if v.lie { "Défilement lié : cliquez pour le libérer" } else { "Défilement libre : cliquez pour le lier ici" }, p)
                .on_click(cx.listener(|this, _, _, cx| {
                    // Relie a l'endroit ou sont les deux documents, pour comparer deux versions decalees.
                    if let Some(v) = &mut this.comparer.volet { v.lie = !v.lie; v.gauche = None; }
                    this.lier_volets(cx);
                    cx.notify();
                })))
            .child(bouton_icone("volet-changer", "i/dossier.svg", false, "Comparer avec un autre document", p).on_click(cx.listener(|this, _, _, cx| { this.comparer.choix = true; cx.notify(); })))
            .child(bouton_icone("volet-fermer", "i/croix.svg", false, "Fermer la comparaison (Ctrl+Maj+K)", p).on_click(cx.listener(|this, _, window, cx| this.fermer_volet(window, cx))));
        Some(div().relative().flex_none().h_full().w(px(l)).flex().flex_col().bg(p.fond_pages).border_l_1().border_color(p.bordure)
            .child(tete).child(div().flex_1().min_h_0().child(corps))
            // Le bord se glisse pour changer la part de chacun.
            .child(div().id("volet-bord").absolute().left(px(-4.)).top_0().bottom_0().w(px(8.)).cursor(gpui::CursorStyle::ResizeLeftRight)
                .on_mouse_down(gpui::MouseButton::Left, cx.listener(|this, _, _, cx| { cx.stop_propagation(); this.comparer.glisse = true; })))
            .into_any_element())
    }

    /// Avec quoi comparer : un onglet, un livre recent, ou un fichier.
    pub fn choix_comparer(&self, p: Pal, cx: &mut Context<Self>) -> Option<AnyElement> {
        if !self.comparer.choix { return None; }
        let t = apparait("choix-comparer", 180);
        let courant = self.courant.clone()?;
        let mut vus = vec![courant.clone()];
        let mut liste = div().id("choix-liste").max_h(px(300.)).overflow_y_scroll().flex().flex_col();
        let mut k = 0usize;
        let mut ligne = |c: PathBuf, nom: SharedString, note: &'static str, cx: &mut Context<Self>| {
            k += 1;
            div().id(("choix-comparer", k)).flex_none().h(px(34.)).px(px(10.)).flex().items_center().gap(px(10.)).rounded(px(8.)).cursor_pointer().hover(move |s| s.bg(p.survol))
                .child(icone("i/fichier.svg", p.texte, 18.)).child(div().flex_1().min_w_0().truncate().child(nom))
                .child(div().flex_none().text_size(px(12.)).text_color(p.texte_pale).child(note))
                .on_click(cx.listener(move |this, _, window, cx| this.ouvrir_volet(c.clone(), window, cx)))
        };
        let nom = |c: &std::path::Path| SharedString::from(yorg_commun::fiches::nom_lisible(c));
        for c in self.onglets.liste().iter().map(|o| o.chemin.clone()).filter(|c| *c != courant).collect::<Vec<_>>() { liste = liste.child(ligne(c.clone(), nom(&c), "Onglet ouvert", cx)); vus.push(c); }
        for c in self.recents.iter().filter(|c| !vus.contains(c) && c.is_file()).take(8).cloned().collect::<Vec<_>>() { liste = liste.child(ligne(c.clone(), nom(&c), "Récent", cx)); }
        liste = liste.child(ligne(courant.clone(), nom(&courant), "Le même, à un autre endroit", cx));
        Some(div().id("comparer-fond").occlude().absolute().inset_0().flex().items_center().justify_center().bg(ha(0x00000040)).opacity(t).pt(px((1. - t) * 20.))
            .on_click(cx.listener(|this, _, _, cx| { this.comparer.choix = false; cx.notify(); }))
            .child(div().id("comparer").w(px(460.)).max_w(gpui::relative(0.92)).p(px(18.)).rounded(px(14.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().flex().flex_col().gap(px(10.))
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(div().px(px(4.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).child("Comparer avec"))
                .child(liste)
                .child(div().flex().gap(px(8.)).child(bouton_texte("comparer-fichier", "Choisir un fichier", p).on_click(cx.listener(|this, _, window, cx| this.demander_volet(window, cx))))
                    .child(div().flex_1())
                    .child(bouton_texte("comparer-fermer", "Fermer", p).on_click(cx.listener(|this, _, _, cx| { this.comparer.choix = false; cx.notify(); })))))
            .into_any_element())
    }
    fn demander_volet(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: false, prompt: Some("Comparer".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(c))) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| if let Some(c) = c.into_iter().find(|c| est_document(c)) { this.ouvrir_volet(c, window, cx) });
        }).detach();
    }
}

#[cfg(test)]
mod essais {
    use super::suite;

    #[test]
    fn celui_qui_bouge_entraine_l_autre() {
        assert_eq!(suite((3., 5.), (2., 5.), 2.), (None, None));
        assert_eq!(suite((4., 5.), (3., 5.), 2.), (None, Some(6.)));
        assert_eq!(suite((3., 6.5), (3., 5.), 2.), (Some(4.5), None));
        // En butee, celui qui n'a pas pu suivre ne ramene pas l'autre.
        assert_eq!(suite((4., 5.5), (4., 5.5), 2.), (None, None));
    }
}
