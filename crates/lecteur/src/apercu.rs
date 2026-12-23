//! Fenetre d'impression de Yorg : les reglages a gauche, la feuille telle qu'elle sortira a droite.

use super::*;
use crate::{champ::{Champ, EvtChamp}, imprimer::{self, Capacites, Feuille, Imprimante, Pose, Travail}};
use gpui::AnyElement;

const L_FENETRE: f32 = 960.;
const H_FENETRE: f32 = 640.;
const L_REGLAGES: f32 = 384.;
const IMAGES_MAX: usize = 12;

#[derive(Clone, Copy, PartialEq)]
enum Menu { Imprimante, Papier }

pub struct FenetreImpression {
    doc: Arc<gpui_pdf::Document>,
    rotation: u8,
    courante: usize,
    /// Rien tant que Windows n'a pas repondu.
    imprimantes: Option<Vec<Imprimante>>,
    choisie: Option<String>,
    capacites: Option<Result<Capacites, String>>,
    demande: u32,
    copies: u32,
    /// 0 : toutes ; 1 : la page lue ; 2 : celles ecrites dans le champ.
    quoi: usize,
    champ: Entity<Champ>,
    _champ: Subscription,
    gris: bool,
    recto_verso: bool,
    pose: Pose,
    face: usize,
    /// Pages dessinees : numero, largeur en pixels.
    images: Vec<((usize, u32), Arc<RenderImage>)>,
    en_cours: bool,
    menu: Option<Menu>,
    preferences: bool,
}
impl FenetreImpression {
    fn pages(&self, cx: &App) -> Option<Vec<usize>> {
        let n = self.doc.pages().len();
        match self.quoi { 0 => Some((0..n).collect()), 1 => Some(vec![self.courante.min(n.saturating_sub(1))]), _ => imprimer::lire_pages(self.champ.read(cx).texte(), n) }
    }
    fn faces(&self, cx: &App) -> Vec<Vec<usize>> { self.pages(cx).unwrap_or_default().chunks(self.pose.par_feuille).map(<[usize]>::to_vec).collect() }
    fn capacites(&self) -> Option<&Capacites> { self.capacites.as_ref()?.as_ref().ok() }
    fn deux_faces(&self) -> bool { self.recto_verso && self.capacites().is_some_and(|c| c.recto_verso) }
    fn en_gris(&self) -> bool { self.gris || self.capacites().is_some_and(|c| !c.couleur) }
}

/// Derniere imprimante et derniers choix : « nom <tab> gris recto_verso ».
fn lire_choix() -> (Option<String>, bool, bool) {
    let t = fs::read_to_string(dossier_donnees().join("impression.txt")).unwrap_or_default();
    let mut m = t.trim_end().split('\t');
    (m.next().filter(|n| !n.is_empty()).map(str::to_string), m.next() == Some("1"), m.next() == Some("1"))
}

/// Les pilotes d'imprimante peuvent laisser leur fil dans un mauvais etat (l'executeur de GPUI, qui
/// partage les siens avec Windows, s'arreterait net) : chaque question a donc un fil a elle.
async fn interroger<T: Send + 'static>(ex: gpui::BackgroundExecutor, f: impl FnOnce() -> T + Send + 'static) -> Option<T> {
    use std::sync::mpsc::TryRecvError;
    let (dire, reponse) = std::sync::mpsc::channel();
    std::thread::spawn(move || { let _ = dire.send(f()); });
    loop {
        match reponse.try_recv() { Ok(v) => return Some(v), Err(TryRecvError::Disconnected) => return None, Err(TryRecvError::Empty) => ex.timer(Duration::from_millis(25)).await }
    }
}

impl Lecteur {
    pub fn ouvrir_impression(&mut self, doc: Arc<gpui_pdf::Document>, rotation: u8, courante: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.fermer_impression(window, cx);
        self.menu = false;
        let p = palette(self.sombre.get());
        let champ = cx.new(|cx| Champ::new(format!("{}", courante + 1), "1-5, 8", p.texte_pale, p.accent, cx).une_ligne());
        let suivi = cx.subscribe_in(&champ, window, |this: &mut Lecteur, _, e: &EvtChamp, window, cx| match e {
            EvtChamp::Change => { if let Some(f) = &mut this.fenetre_impression { f.face = 0; } cx.notify(); }
            EvtChamp::Valide => this.confirmer_impression(window, cx),
            EvtChamp::Quitte => this.fermer_impression(window, cx),
            EvtChamp::Suivant(_) => window.focus(&this.focus, cx),
        });
        let (retenue, gris, recto_verso) = lire_choix();
        self.fenetre_impression = Some(FenetreImpression {
            doc, rotation, courante, imprimantes: None, choisie: None, capacites: None, demande: 0, copies: 1, quoi: 0, champ, _champ: suivi, gris, recto_verso,
            pose: Pose { par_feuille: 1, couche: None, remplir: false }, face: courante, images: vec![], en_cours: false, menu: None, preferences: false,
        });
        window.focus(&self.focus, cx);
        cx.notify();
        cx.spawn(async move |this, cx| {
            let liste = interroger(cx.background_executor().clone(), imprimer::imprimantes).await.unwrap_or_default();
            let _ = this.update(cx, |this, cx| {
                let Some(f) = &mut this.fenetre_impression else { return };
                let nom = retenue.filter(|r| liste.iter().any(|i| i.nom == *r && !i.hors_ligne)).or(liste.first().map(|i| i.nom.clone()));
                f.imprimantes = Some(liste);
                if let Some(n) = nom { this.choisir_imprimante(n, cx); }
                cx.notify();
            });
        }).detach();
    }
    pub fn fermer_impression(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fenetre_impression.take() else { return };
        for (_, im) in f.images { cx.drop_image(im, Some(window)); }
        self.refocaliser(window, cx);
        cx.notify();
    }
    fn choisir_imprimante(&mut self, nom: String, cx: &mut Context<Self>) {
        let Some(f) = &mut self.fenetre_impression else { return };
        f.choisie = Some(nom);
        f.capacites = None;
        self.examiner_imprimante(None, None, cx);
    }
    /// Interroge le pilote a part ; la feuille change quand il a repondu.
    fn examiner_imprimante(&mut self, mode: Option<imprimer::Mode>, papier: Option<i16>, cx: &mut Context<Self>) {
        let Some(f) = &mut self.fenetre_impression else { return };
        let Some(nom) = f.choisie.clone() else { return };
        f.demande += 1;
        let k = f.demande;
        cx.notify();
        cx.spawn(async move |this, cx| {
            let r = interroger(cx.background_executor().clone(), move || imprimer::examiner(&nom, mode, papier)).await.unwrap_or(Err("Cette imprimante ne répond pas. Vérifiez qu'elle est allumée et connectée.".into()));
            let _ = this.update(cx, |this, cx| {
                if let Some(f) = this.fenetre_impression.as_mut().filter(|f| f.demande == k) { f.capacites = Some(r); cx.notify(); }
            });
        }).detach();
    }
    /// Preferences du pilote (bac, qualite...), dans sa propre fenetre.
    fn preferences_imprimante(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = self.fenetre_impression.as_mut().filter(|f| !f.preferences) else { return };
        let (Some(nom), Some(c)) = (f.choisie.clone(), f.capacites().cloned()) else { return };
        f.preferences = true;
        let (k, fenetre) = (f.demande, hwnd_de(window));
        cx.spawn(async move |this, cx| {
            let mode = interroger(cx.background_executor().clone(), move || imprimer::preferences(&nom, &c.mode, fenetre)).await.flatten();
            let _ = this.update(cx, |this, cx| {
                let Some(f) = &mut this.fenetre_impression else { return };
                f.preferences = false;
                let Some(m) = mode.filter(|_| f.demande == k) else { return };
                let (couleur, recto_verso, copies) = imprimer::lire_mode(&m);
                (f.gris, f.recto_verso) = (!couleur, recto_verso);
                if copies > 1 { f.copies = copies; }
                this.examiner_imprimante(Some(m), None, cx);
            });
        }).detach();
    }
    pub fn confirmer_impression(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &self.fenetre_impression else { return };
        let faces = f.faces(cx);
        let (Some(imprimante), Some(c)) = (f.choisie.clone(), f.capacites().cloned()) else { return };
        if faces.is_empty() || f.preferences || self.impression.is_some() { return; }
        let b = |v: bool| if v { "1" } else { "0" };
        let _ = fs::write(dossier_donnees().join("impression.txt"), format!("{imprimante}\t{}\t{}\n", b(f.gris), b(f.recto_verso)));
        let nom = self.courant.as_ref().map(|c| nom_court(c).to_string()).unwrap_or_default();
        let t = Travail { doc: f.doc.clone(), nom, rotation: f.rotation, imprimante, capacites: c, faces, pose: f.pose, copies: f.copies, recto_verso: f.recto_verso, gris: f.en_gris() };
        self.fermer_impression(window, cx);
        self.lancer_impression(t, cx);
    }
    /// Touches de la fenetre ; vrai si elle a pris celle-ci.
    pub fn touche_impression(&mut self, touche: &str, window: &mut Window, cx: &mut Context<Self>) -> bool {
        let Some(f) = &mut self.fenetre_impression else { return false };
        match touche {
            "escape" if f.menu.is_some() => { f.menu = None; cx.notify(); }
            "escape" => self.fermer_impression(window, cx),
            "enter" => self.confirmer_impression(window, cx),
            "left" | "up" | "pageup" => self.changer_face(-1, cx),
            "right" | "down" | "pagedown" => self.changer_face(1, cx),
            _ => return false,
        }
        true
    }
    fn changer_face(&mut self, d: i32, cx: &mut Context<Self>) {
        let Some(f) = &mut self.fenetre_impression else { return };
        let n = f.faces(cx).len();
        f.face = (f.face.min(n.saturating_sub(1)) as i32 + d).clamp(0, n.saturating_sub(1) as i32) as usize;
        cx.notify();
    }

    /// Dessine a part les pages de la feuille montree.
    fn images_apercu(&mut self, voulues: &[(usize, u32)], window: &mut Window, cx: &mut Context<Self>) {
        let Some(f) = &mut self.fenetre_impression else { return };
        while f.images.len() > IMAGES_MAX {
            let Some(k) = f.images.iter().position(|i| !voulues.contains(&i.0)) else { break };
            let (_, im) = f.images.remove(k);
            cx.drop_image(im, Some(window));
        }
        let Some(&i) = voulues.iter().find(|i| !f.images.iter().any(|x| x.0 == **i)) else { return };
        if f.en_cours { return; }
        f.en_cours = true;
        let (doc, tours) = (f.doc.clone(), f.rotation);
        let meme = doc.clone();
        cx.spawn(async move |this, cx| {
            let im = cx.background_executor().spawn(async move { gpui_pdf::vignette(&doc, i.0, i.1 as f32, tours, 0) }).await;
            let _ = this.update(cx, |this, cx| {
                let Some(f) = this.fenetre_impression.as_mut().filter(|f| Arc::ptr_eq(&f.doc, &meme)) else { return };
                f.en_cours = false;
                if let Some(im) = im { f.images.push((i, im)); cx.notify(); }
            });
        }).detach();
    }

    // ---------- Ecran ----------
    fn choix_impression(&self, id: &'static str, noms: &[&'static str], choisi: usize, changer: fn(&mut FenetreImpression, usize), p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let mut r = div().w_full().flex().p(px(3.)).gap(px(2.)).rounded(px(9.)).bg(p.survol);
        for (i, nom) in noms.iter().enumerate() {
            let actif = i == choisi;
            let t = anime(&format!("impr-{id}-{i}"), oui(actif), 170);
            r = r.child(div().id((id, i)).flex_1().h(px(26.)).flex().items_center().justify_center().rounded(px(7.)).cursor_pointer().text_size(px(12.))
                .text_color(if actif { p.texte } else { p.texte_doux })
                .when(t > 0., |d| d.bg(p.contenu.opacity(t))).when(t > 0.6, |d| d.shadow_sm())
                .when(!actif, |d| d.hover(move |s| s.text_color(p.texte)))
                .child(*nom)
                .on_click(cx.listener(move |this, _, _, cx| { if let Some(f) = &mut this.fenetre_impression { changer(f, i); } cx.notify(); })));
        }
        r.into_any_element()
    }
    /// Liste deroulante : le choix en cours, et la liste dessous quand elle est ouverte.
    #[allow(clippy::too_many_arguments)]
    fn liste_impression(&self, menu: Menu, id: &'static str, montre: SharedString, lignes: Vec<(SharedString, SharedString, bool)>, choisir: fn(&mut Lecteur, usize, &mut Context<Lecteur>), p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let ouvert = self.fenetre_impression.as_ref().is_some_and(|f| f.menu == Some(menu));
        let bouton = div().id(id).w_full().h(px(32.)).px(px(10.)).flex().items_center().gap(px(8.)).rounded(px(8.)).border_1()
            .border_color(if ouvert { p.accent.opacity(0.6) } else { p.bordure }).bg(p.contenu).shadow_sm().cursor_pointer().hover(move |s| s.bg(p.fond_pages))
            .child(div().flex_1().min_w_0().truncate().child(montre)).child(icone("i/chevron-b.svg", p.texte_doux, 16.))
            .on_click(cx.listener(move |this, _, _, cx| { if let Some(f) = &mut this.fenetre_impression { f.menu = Some(menu); } cx.notify(); }));
        div().relative().w_full().child(bouton).when(ouvert, |d| {
            let mut liste = div().id("impr-liste").occlude().min_w(px(268.)).max_w(px(360.)).max_h(px(320.)).overflow_y_scroll().p(px(5.)).rounded(px(10.))
                .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().flex().flex_col().opacity(apparait(id, 120));
            for (k, (nom, note, ici)) in lignes.into_iter().enumerate() {
                liste = liste.child(div().id(("impr-choix", k)).flex_none().h(px(32.)).px(px(8.)).flex().items_center().gap(px(10.)).rounded(px(7.)).cursor_pointer().hover(move |s| s.bg(p.survol))
                    .child(div().flex_1().min_w_0().truncate().when(note == "Hors ligne", |d| d.text_color(p.texte_doux)).child(nom))
                    .when(!note.is_empty(), |d| d.child(div().flex_none().text_size(px(11.5)).text_color(p.texte_pale).child(note)))
                    .child(div().w(px(16.)).flex_none().when(ici, |d| d.child(icone("i/coche.svg", p.texte, 16.))))
                    .on_click(cx.listener(move |this, _, _, cx| { if let Some(f) = &mut this.fenetre_impression { f.menu = None; } choisir(this, k, cx); cx.notify(); })));
            }
            d.child(div().absolute().top_full().left_0().child(gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(10.)).child(div().pt(px(4.)).child(liste)
                .on_mouse_down_out(cx.listener(|this, _, _, cx| { if let Some(f) = &mut this.fenetre_impression { f.menu = None; } cx.notify(); })))).with_priority(3)))
        }).into_any_element()
    }

    pub fn vue_impression(&mut self, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> Option<AnyElement> {
        let f = self.fenetre_impression.as_ref()?;
        let vue = window.viewport_size();
        let (l, h) = ((f32::from(vue.width) - 40.).min(L_FENETRE), (f32::from(vue.height) - 40.).min(H_FENETRE));
        let t = apparait("impression", 200);
        let faces = f.faces(cx);
        let i = f.face.min(faces.len().saturating_sub(1));
        let face = faces.get(i).cloned().unwrap_or_default();

        // ----- Reglages -----
        let nom = |t: &'static str| div().w(px(84.)).flex_none().text_color(p.texte_doux).child(t);
        let rangee = |t: &'static str, c: AnyElement| div().flex_none().flex().items_center().gap(px(10.)).child(nom(t)).child(div().flex_1().min_w_0().child(c));
        let liste = f.imprimantes.clone();
        let vide = liste.as_ref().is_some_and(Vec::is_empty);
        let montre: SharedString = match (&f.choisie, &liste) { (Some(n), _) => n.clone().into(), (None, None) => "Recherche des imprimantes…".into(), _ => "Aucune imprimante".into() };
        let lignes = liste.unwrap_or_default().into_iter().map(|i| {
            let note = if i.hors_ligne { "Hors ligne" } else if i.defaut { "Par défaut" } else { "" };
            (SharedString::from(i.nom.clone()), SharedString::from(note), Some(&i.nom) == f.choisie.as_ref())
        }).collect();
        let c = f.capacites().cloned();
        let erreur = match &f.capacites {
            Some(Err(e)) => Some(SharedString::from(e.clone())),
            None if f.choisie.is_some() && apparait("impr-attente", 600) >= 1. => Some("Connexion à l'imprimante…".into()),
            _ => None,
        };
        let mut reglages = div().id("impr-reglages").flex_1().min_h_0().overflow_y_scroll().px(px(20.)).pt(px(2.)).pb(px(14.)).flex().flex_col().gap(px(13.))
            .child(rangee("Imprimante", self.liste_impression(Menu::Imprimante, "impr-imprimante", montre, lignes, |this, k, cx| {
                if let Some(n) = this.fenetre_impression.as_ref().and_then(|f| Some(f.imprimantes.as_ref()?.get(k)?.nom.clone())) { this.choisir_imprimante(n, cx); }
            }, p, cx)))
            .when(vide, |d| d.child(div().text_color(p.texte_doux).child("Ajoutez une imprimante dans les paramètres de Windows, puis rouvrez cette fenêtre.")))
            .children(erreur.map(|e| div().pl(px(94.)).text_color(p.texte_doux).child(e)));
        let copies = f.copies;
        let pas = |id: &'static str, ico: &'static str, d: i32, inerte: bool, cx: &mut Context<Self>| div().id(id).size(px(28.)).flex().items_center().justify_center().rounded(px(7.))
            .map(|x| if inerte { x.opacity(0.35) } else { x.cursor_pointer().hover(move |s| s.bg(p.survol)) }).child(icone(ico, p.texte, 16.))
            .on_click(cx.listener(move |this, _, _, cx| { if let Some(f) = &mut this.fenetre_impression { f.copies = (f.copies as i32 + d).clamp(1, 99) as u32; } cx.notify(); }));
        reglages = reglages.child(rangee("Copies", div().flex().child(div().h(px(32.)).px(px(2.)).flex().items_center().rounded(px(8.)).border_1().border_color(p.bordure).bg(p.contenu).shadow_sm()
            .child(pas("impr-moins", "i/moins.svg", -1, copies <= 1, cx)).child(div().w(px(34.)).flex().justify_center().child(copies.to_string())).child(pas("impr-plus", "i/plus.svg", 1, copies >= 99, cx))).into_any_element()));
        let (quoi, total, bonnes, champ) = (f.quoi, f.doc.pages().len(), f.pages(cx).is_some(), f.champ.clone());
        reglages = reglages.child(rangee("Pages", self.choix_impression("impr-pages", &["Toutes", "Actuelle", "Choisies"], quoi, |f, i| { f.quoi = i; f.face = if i == 0 { f.courante / f.pose.par_feuille } else { 0 }; }, p, cx)));
        if quoi == 2 {
            let foyer = champ.focus_handle(cx);
            reglages = reglages.child(div().flex_none().pl(px(94.)).flex().flex_col().gap(px(5.))
                .child(div().id("impr-champ").h(px(32.)).px(px(10.)).flex().items_center().rounded(px(8.)).border_1().border_color(if bonnes { p.accent.opacity(0.5) } else { rgb(0xd9362b).into() }).bg(p.contenu).cursor_text()
                    .on_click(move |_, window, cx| window.focus(&foyer, cx)).child(div().flex_1().min_w_0().child(champ)))
                .child(div().text_size(px(12.)).text_color(p.texte_pale).child(if bonnes { "Exemple : 1-5, 8".to_string() } else { format!("Écrivez des pages entre 1 et {total}, par exemple 1-5, 8.") })));
        }
        if c.as_ref().is_some_and(|c| c.couleur) {
            reglages = reglages.child(rangee("Couleur", self.choix_impression("impr-couleur", &["Couleur", "Noir et blanc"], f.gris as usize, |f, i| f.gris = i == 1, p, cx)));
        }
        if c.as_ref().is_some_and(|c| c.recto_verso) {
            reglages = reglages.child(rangee("Faces", self.choix_impression("impr-faces", &["Recto", "Recto verso"], f.recto_verso as usize, |f, i| f.recto_verso = i == 1, p, cx)));
        }
        if let Some(c) = c.as_ref().filter(|c| c.papiers.len() > 1) {
            let montre = c.papiers.iter().find(|x| x.0 == c.papier).map_or("Format de l'imprimante".to_string(), |x| x.1.clone());
            let lignes = c.papiers.iter().map(|x| (SharedString::from(x.1.clone()), SharedString::default(), x.0 == c.papier)).collect();
            reglages = reglages.child(rangee("Papier", self.liste_impression(Menu::Papier, "impr-papier", montre.into(), lignes, |this, k, cx| {
                let Some((m, n)) = this.fenetre_impression.as_ref().and_then(|f| { let c = f.capacites()?; Some((c.mode.clone(), c.papiers.get(k)?.0)) }) else { return };
                this.examiner_imprimante(Some(m), Some(n), cx);
            }, p, cx)));
        }
        let pose = f.pose;
        reglages = reglages
            .child(rangee("Sens", self.choix_impression("impr-sens", &["Auto", "Portrait", "Paysage"], match pose.couche { None => 0, Some(false) => 1, _ => 2 }, |f, i| f.pose.couche = match i { 0 => None, 1 => Some(false), _ => Some(true) }, p, cx)))
            .child(rangee("Par feuille", self.choix_impression("impr-par", &["1 page", "2 pages", "4 pages"], match pose.par_feuille { 2 => 1, 4 => 2, _ => 0 }, |f, i| {
                // On reste sur la meme page du document.
                let k = f.face * f.pose.par_feuille;
                f.pose.par_feuille = [1, 2, 4][i.min(2)];
                f.face = k / f.pose.par_feuille;
            }, p, cx)))
            .child(rangee("Taille", self.choix_impression("impr-taille", &["Normale", "Remplir la feuille"], pose.remplir as usize, |f, i| f.pose.remplir = i == 1, p, cx)))
            .when(c.is_some(), |d| d.child(div().pl(px(94.)).flex().child(bouton_texte("impr-preferences", "Réglages de l'imprimante", p).on_click(cx.listener(|this, _, window, cx| this.preferences_imprimante(window, cx))))));

        // ----- Bas : resume et boutons -----
        let feuilles = if f.deux_faces() { faces.len().div_ceil(2) } else { faces.len() } * copies as usize;
        let pret = c.is_some() && !faces.is_empty() && !f.preferences && self.impression.is_none();
        let resume: SharedString = if faces.is_empty() { "Aucune page".into() } else { format!("{feuilles} feuille{}", if feuilles > 1 { "s" } else { "" }).into() };
        let bas = div().flex_none().h(px(60.)).px(px(20.)).flex().items_center().gap(px(8.)).border_t_1().border_color(p.bordure)
            .child(div().flex_1().text_color(p.texte_doux).child(resume))
            .child(bouton_texte("impr-annuler", "Annuler", p).h(px(32.)).on_click(cx.listener(|this, _, window, cx| this.fermer_impression(window, cx))))
            .child(div().id("impr-imprimer").h(px(32.)).px(px(16.)).flex().items_center().gap(px(7.)).rounded(px(8.)).bg(p.texte).text_color(p.contenu).font_weight(FontWeight::MEDIUM)
                .map(|d| if pret { d.cursor_pointer().hover(|s| s.opacity(0.88)) } else { d.opacity(0.35) })
                .child(icone("i/imprimer.svg", p.contenu, 16.)).child("Imprimer").on_click(cx.listener(|this, _, window, cx| this.confirmer_impression(window, cx))));

        // ----- Apercu -----
        let la = l - L_REGLAGES;
        let mut voulues = vec![];
        let apercu = (la > 200.).then(|| {
            let a4 = Feuille { papier: (595., 842.), marge: (12., 12.), utile: (571., 818.) };
            let u = c.as_ref().map_or(a4, |c| c.feuille);
            let dims: Vec<_> = face.iter().map(|&i| imprimer::taille(&f.doc, i, f.rotation)).collect();
            let (tourne, places) = imprimer::disposer(&dims, u.utile, pose);
            // La feuille couchee est montree couchee, avec ses bords a leur place.
            let (papier, marge) = if tourne { ((u.papier.1, u.papier.0), (u.marge.1, u.papier.0 - u.marge.0 - u.utile.0)) } else { (u.papier, u.marge) };
            let k = ((la - 56.) / papier.0).min((h - 112.) / papier.1).max(0.05);
            let mut feuille = div().relative().flex_none().w(px(papier.0 * k)).h(px(papier.1 * k)).bg(gpui::white()).shadow_md().border_1().border_color(p.bordure);
            for (&i, &(x, y, lp, hp)) in face.iter().zip(&places) {
                let boite = div().absolute().left(px((marge.0 + x) * k)).top(px((marge.1 + y) * k)).w(px(lp * k)).h(px(hp * k)).when(pose.par_feuille > 1, |d| d.border_1().border_color(ha(0x00000018)));
                let cle = (i, (lp * k * window.scale_factor()).round().max(1.) as u32);
                voulues.push(cle);
                // En attendant la bonne taille, celle qu'on a deja.
                feuille = feuille.child(match f.images.iter().find(|x| x.0 == cle).or(f.images.iter().find(|x| x.0.0 == i)) {
                    Some((_, im)) => boite.child(img(im.clone()).size_full().grayscale(f.en_gris())),
                    None => boite.bg(ha(0x0000000a)),
                });
            }
            let n = faces.len();
            let verso = f.deux_faces() && i % 2 == 1;
            let tour = |id: &'static str, ico: &'static str, bulle: &'static str, d: i32, inerte: bool, cx: &mut Context<Self>| bouton_icone(id, ico, false, bulle, p).when(inerte, |d| d.opacity(0.3))
                .on_click(cx.listener(move |this, _, _, cx| this.changer_face(d, cx)));
            let legende: SharedString = if n == 0 { "Aucune page".into() } else { format!("{} sur {n}{}", i + 1, if verso { ", verso" } else { "" }).into() };
            div().w(px(la)).h_full().flex_none().flex().flex_col().bg(p.fond_pages).border_l_1().border_color(p.bordure).rounded_r(px(16.))
                .on_scroll(cx.listener(|this, e: &gpui::ScrollEvent, _, cx| {
                    let dy = f32::from(e.delta.pixel_delta(px(20.)).y);
                    if dy.abs() > 1. { this.changer_face(if dy < 0. { 1 } else { -1 }, cx); }
                    cx.stop_propagation();
                }))
                .child(div().flex_1().min_h_0().pt(px(14.)).flex().items_center().justify_center().when(n > 0, |d| d.child(feuille)))
                .child(div().flex_none().h(px(60.)).flex().items_center().justify_center().gap(px(8.))
                    .child(tour("impr-avant", "i/gauche.svg", "Feuille précédente", -1, i == 0, cx))
                    .child(div().min_w(px(96.)).flex().justify_center().text_color(p.texte_doux).child(legende))
                    .child(tour("impr-apres", "i/droite.svg", "Feuille suivante", 1, i + 1 >= n, cx)))
        });

        self.images_apercu(&voulues, window, cx);
        Some(div().id("impr-fond").occlude().absolute().inset_0().flex().items_center().justify_center().bg(ha(0x00000040)).opacity(t).pt(px((1. - t) * 18.))
            .on_click(cx.listener(|this, _, window, cx| if this.fenetre_impression.as_ref().is_some_and(|f| f.menu.is_none()) { this.fermer_impression(window, cx) }))
            .child(div().id("impression").w(px(l)).h(px(h)).rounded(px(16.)).bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().flex().text_size(px(13.)).text_color(p.texte)
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(div().flex_1().min_w_0().h_full().flex().flex_col()
                    .child(div().flex_none().px(px(20.)).pt(px(18.)).pb(px(16.)).text_size(px(17.)).font_weight(FontWeight::SEMIBOLD).child("Imprimer"))
                    .child(reglages).child(bas))
                .children(apercu))
            .into_any_element())
    }
}
