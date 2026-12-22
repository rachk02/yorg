//! Partie de l'interface gardee d'une image a l'autre. Pendant le defilement, seul le document
//! change : le panneau de gauche et la tranche sont rejoues tels quels. Une partie n'est
//! recalculee que si l'etat du lecteur change, ou tant qu'une de ses valeurs est en mouvement.
//!
//! Ne pas y mettre de zone de deplacement ni de bouton de fenetre pendant qu'un document est
//! ouvert : GPUI ne les rejoue pas.

use super::*;

type Dessin = fn(&mut Lecteur, Pal, &mut Context<Lecteur>) -> gpui::AnyElement;

pub struct Section {
    lecteur: gpui::WeakEntity<Lecteur>,
    dessin: Dessin,
    _suivi: Subscription,
}

impl Section {
    pub fn nouvelle(dessin: Dessin, cx: &mut Context<Lecteur>) -> Entity<Self> {
        let lecteur = cx.entity();
        cx.new(|cx| Self {
            _suivi: cx.observe(&lecteur, |_, _, cx| cx.notify()),
            lecteur: lecteur.downgrade(),
            dessin,
        })
    }

    /// Place la partie, sur toute la hauteur.
    pub fn poser(moi: &Entity<Self>, largeur: f32) -> gpui::AnyElement {
        moi.clone().cached(gpui::StyleRefinement::default().w(px(largeur)).h_full().flex_none()).into_any_element()
    }
}

impl Render for Section {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let dessin = self.dessin;
        let contenu = self.lecteur.update(cx, |l, cx| dessin(l, palette(l.sombre.get()), cx)).ok();
        div().size_full().relative().children(contenu)
            // Apres le reste, listes comprises : tant qu'une valeur bouge, l'image suivante est demandee.
            .child(gpui::canvas(|_, window, _| {
                if ANIMATIONS.with_borrow(|a| a.en_cours(std::time::Instant::now())) { window.request_animation_frame(); }
            }, |_, _, _, _| {}).absolute().size_0())
    }
}
