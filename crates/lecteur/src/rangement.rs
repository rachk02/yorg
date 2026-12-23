//! Ranger les pages : les glisser, les tourner, les retirer, en extraire, y ajouter un autre PDF.
//! Rien n'est ecrit avant « Enregistrer », et toujours dans un nouveau fichier.

use super::*;
use crate::pages;
use gpui::{uniform_list, AnyElement, DragMoveEvent, ScrollStrategy, UniformListScrollHandle};
use std::{collections::{BTreeSet, HashMap}, path::Path};

const L: f32 = 140.;
const H: f32 = 186.;
const RANG: f32 = H + 60.;
const ECART: f32 = 26.;
const IMAGES_MAX: usize = 80;

#[derive(Clone, Copy)]
struct Feuille { id: u64, source: usize, page: usize, tours: u8 }
struct Source { chemin: PathBuf, doc: Arc<gpui_pdf::Document>, nom: String }
/// Pages en train d'etre glissees.
#[derive(Clone)]
struct Glissees(Vec<u64>);
type Cle = (usize, usize, u8);

pub struct Rangement {
    pub ouvert: bool,
    sources: Vec<Source>,
    feuilles: Vec<Feuille>,
    choix: BTreeSet<u64>,
    ancre: Option<u64>,
    /// Etats precedents, pour « Annuler ».
    passe: Vec<Vec<Feuille>>,
    prochain: u64,
    images: HashMap<Cle, (Arc<RenderImage>, u64)>,
    demandees: Vec<Cle>,
    en_cours: bool,
    trame: u64,
    generation: u32,
    defil: UniformListScrollHandle,
    /// Defilement pendant qu'on glisse pres d'un bord (pixels par image).
    vitesse: f32,
    confirmer: bool,
    ecriture: bool,
}
impl Default for Rangement {
    fn default() -> Self {
        Self {
            ouvert: false, sources: vec![], feuilles: vec![], choix: BTreeSet::new(), ancre: None, passe: vec![], prochain: 0, images: HashMap::new(),
            demandees: vec![], en_cours: false, trame: 0, generation: 0, defil: UniformListScrollHandle::new(), vitesse: 0., confirmer: false, ecriture: false,
        }
    }
}
impl Rangement {
    fn change(&self) -> bool {
        let n = self.sources.first().map_or(0, |s| s.doc.pages().len());
        self.feuilles.len() != n || self.feuilles.iter().enumerate().any(|(i, f)| f.source != 0 || f.page != i || f.tours != 0)
    }
    fn retenir(&mut self) {
        self.passe.push(self.feuilles.clone());
        if self.passe.len() > 100 { self.passe.remove(0); }
        self.confirmer = false;
    }
    fn deplacer(&mut self, ids: &[u64], cible: u64, apres: bool) {
        if ids.contains(&cible) { return; }
        let v = deplacees(&self.feuilles, ids, cible, apres, |f| f.id);
        self.retenir();
        self.feuilles = v;
        self.choix = ids.iter().copied().collect();
    }
}

/// La liste, avec les elements `ids` reposes ensemble juste avant ou apres `cible`.
fn deplacees<T: Copy>(v: &[T], ids: &[u64], cible: u64, apres: bool, id: impl Fn(&T) -> u64) -> Vec<T> {
    let (pris, mut reste): (Vec<T>, Vec<T>) = v.iter().copied().partition(|f| ids.contains(&id(f)));
    let i = reste.iter().position(|f| id(f) == cible).map_or(reste.len(), |i| i + apres as usize);
    reste.splice(i..i, pris);
    reste
}
/// Un point de la page (fractions, depuis le haut a gauche) apres des quarts de tour a droite.
pub fn tourner_point(x: f32, y: f32, tours: u8) -> (f32, f32) {
    match tours % 4 { 1 => (1. - y, x), 2 => (1. - x, 1. - y), 3 => (y, 1. - x), _ => (x, y) }
}

fn ecrire_pages(sources: Vec<(PathBuf, Vec<(f32, f32)>)>, plan: Vec<pages::Feuille>, reponses: Vec<(String, String)>, ouverts: Vec<PathBuf>, cible: &Path) -> Result<(), String> {
    let meme = |a: &Path, b: &Path| matches!((fs::canonicalize(a), fs::canonicalize(b)), (Ok(a), Ok(b)) if a == b);
    if sources.iter().any(|s| meme(&s.0, cible)) { return Err("Choisissez un autre nom : l'original n'est jamais remplacé.".into()); }
    if ouverts.iter().any(|c| meme(c, cible)) { return Err("Ce fichier est ouvert dans Yorg : choisissez un autre nom, ou fermez son onglet.".into()); }
    let mut octets = Vec::new();
    for (c, _) in &sources { octets.push(documents::lire(c)?); }
    if !reponses.is_empty() { octets[0] = formulaire::remplir(&octets[0], &reponses, false)?; }
    let sortie = Arc::new(pages::composer(&octets.iter().map(|o| &o[..]).collect::<Vec<_>>(), &plan)?);
    // Relu avant d'etre pose : chaque page doit avoir la taille et le sens prevus.
    let bon = gpui_pdf::parse(sortie.clone()).ok().map(|d| gpui_pdf::page_dims(&d)).is_some_and(|d| d.len() == plan.len() && d.iter().zip(&plan).all(|(d, f)| {
        sources[f.source].1.get(f.page).is_some_and(|a| { let a = if f.tours % 2 == 1 { (a.1, a.0) } else { *a }; (a.0 - d.0).abs() < 1.5 && (a.1 - d.1).abs() < 1.5 })
    }));
    if !bon { return Err("Le nouveau PDF n'a pas pu être vérifié ; rien n'a été enregistré.".into()); }
    vues::poser_fichier(cible, &sortie)
}

impl Lecteur {
    pub fn ouvrir_rangement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.menu = false;
        cx.notify();
        if self.rangement.ouvert { return self.quitter_rangement(false, window, cx); }
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
        if v.read(cx).est_protege() { return self.avertir(pages::PROTEGE, None, cx); }
        let Some(doc) = v.read(cx).document() else { return };
        let page = v.read(cx).page_courante();
        self.fermer_saisie(false, window, cx);
        self.oublier_mode_dessin(cx);
        self.oublier_rangement(window, cx);
        self.maison.ouverte = false;
        self.panneau_reglages = false;
        self.vs.ensemble = false;
        self.vs.volet = false;
        let k = self.colonnes_rangement(self.largeur_carte(window));
        let r = &mut self.rangement;
        r.feuilles = (0..doc.pages().len()).map(|i| Feuille { id: i as u64, source: 0, page: i, tours: 0 }).collect();
        r.prochain = r.feuilles.len() as u64;
        r.sources = vec![Source { nom: nom_court(&c).to_string(), chemin: c, doc }];
        r.ouvert = true;
        r.defil = UniformListScrollHandle::new();
        r.defil.scroll_to_item(page / k, ScrollStrategy::Center);
        window.focus(&self.focus, cx);
    }
    /// Referme le rangement ; avec des changements en attente, demande d'abord.
    pub fn quitter_rangement(&mut self, sur: bool, window: &mut Window, cx: &mut Context<Self>) {
        cx.notify();
        if !sur && self.rangement.change() { self.rangement.confirmer = true; return; }
        self.rangement.ouvert = false;
        self.rangement.confirmer = false;
        self.refocaliser(window, cx);
    }
    /// Vrai si des pages rangees et pas enregistrees retiennent ici ; la question est alors posee.
    pub fn rangement_retient(&mut self, cx: &mut Context<Self>) -> bool {
        if !self.rangement.ouvert { return false; }
        cx.notify();
        if self.rangement.change() { self.rangement.confirmer = true; return true; }
        self.rangement.ouvert = false;
        false
    }
    pub fn oublier_rangement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rangement.sources.is_empty() { return; }
        for (_, (im, _)) in self.rangement.images.drain() { cx.drop_image(im, Some(window)); }
        self.rangement = Rangement { generation: self.rangement.generation + 1, ..Default::default() };
    }

    fn largeur_carte(&self, window: &Window) -> f32 { f32::from(window.viewport_size().width) - if self.barre && !self.zen { LATERALE } else { 0. } - 2. * self.marge() }
    fn colonnes_rangement(&self, l: f32) -> usize { (((l - 40. + ECART) / (L + ECART)) as usize).max(1) }

    fn choisir(&mut self, id: u64, m: gpui::Modifiers, cx: &mut Context<Self>) {
        let r = &mut self.rangement;
        r.confirmer = false;
        let place = |x: u64| r.feuilles.iter().position(|f| f.id == x);
        if let (true, Some(a), Some(b)) = (m.shift, r.ancre.and_then(place), place(id)) {
            let ids: Vec<u64> = r.feuilles[a.min(b)..=a.max(b)].iter().map(|f| f.id).collect();
            if !m.control { r.choix.clear(); }
            r.choix.extend(ids);
        } else {
            if m.control { if !r.choix.remove(&id) { r.choix.insert(id); } }
            else if r.choix.len() == 1 && r.choix.contains(&id) { r.choix.clear(); }
            else { r.choix.clear(); r.choix.insert(id); }
            r.ancre = Some(id);
        }
        cx.notify();
    }
    fn tourner_pages(&mut self, sens: u8, cx: &mut Context<Self>) {
        let r = &mut self.rangement;
        if r.choix.is_empty() { return; }
        r.retenir();
        for f in r.feuilles.iter_mut().filter(|f| r.choix.contains(&f.id)) { f.tours = (f.tours + sens) % 4; }
        cx.notify();
    }
    fn retirer_pages(&mut self, cx: &mut Context<Self>) {
        let r = &mut self.rangement;
        if r.choix.is_empty() { return; }
        if r.choix.len() == r.feuilles.len() { return self.avertir("Il faut garder au moins une page.", None, cx); }
        r.retenir();
        let choix = std::mem::take(&mut r.choix);
        r.feuilles.retain(|f| !choix.contains(&f.id));
        cx.notify();
    }
    fn annuler_pages(&mut self, cx: &mut Context<Self>) {
        let r = &mut self.rangement;
        if let Some(v) = r.passe.pop() { r.feuilles = v; r.choix.retain(|c| r.feuilles.iter().any(|f| f.id == *c)); r.confirmer = false; }
        cx.notify();
    }
    /// Pages d'autres PDF, apres la derniere page choisie ou a la fin.
    fn ajouter_pdf(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let rx = cx.prompt_for_paths(PathPromptOptions { files: true, directories: false, multiple: true, prompt: Some("Ajouter".into()) });
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(chemins))) = rx.await else { return };
            let _ = this.update_in(cx, |this, window, cx| this.ajouter_fichiers(chemins, window, cx));
        }).detach();
    }
    pub fn ajouter_fichiers(&mut self, chemins: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let g = self.rangement.generation;
        cx.spawn_in(window, async move |this, cx| {
            for c in chemins.into_iter().filter(|c| est_document(c)) {
                let f = c.clone();
                let lu = cx.background_executor().spawn(async move { gpui_pdf::parse(Arc::new(documents::lire(&f).ok()?)).ok() }).await;
                let _ = this.update_in(cx, |this, window, cx| {
                    if this.rangement.generation != g || !this.rangement.ouvert { return; }
                    let Some(doc) = lu else { return this.avertir(format!("« {} » n'a pas pu être ajouté : il est protégé ou abîmé.", nom_court(&c)), None, cx) };
                    let k = this.colonnes_rangement(this.largeur_carte(window));
                    let r = &mut this.rangement;
                    r.retenir();
                    let i = r.feuilles.iter().rposition(|f| r.choix.contains(&f.id)).map_or(r.feuilles.len(), |i| i + 1);
                    let (s, n, p) = (r.sources.len(), doc.pages().len(), r.prochain);
                    r.prochain += n as u64;
                    r.feuilles.splice(i..i, (0..n).map(|j| Feuille { id: p + j as u64, source: s, page: j, tours: 0 }));
                    r.choix = (p..p + n as u64).collect();
                    r.sources.push(Source { nom: nom_court(&c).to_string(), chemin: c, doc });
                    r.defil.scroll_to_item(i / k, ScrollStrategy::Center);
                    cx.notify();
                });
            }
        }).detach();
    }

    /// Enregistre toutes les pages, ou seulement celles choisies, dans un nouveau PDF. Les notes et
    /// les rubans et les dessins de Yorg suivent leurs pages.
    pub fn sauver_pages(&mut self, choisies: bool, window: &mut Window, cx: &mut Context<Self>) {
        let r = &self.rangement;
        let liste: Vec<Feuille> = r.feuilles.iter().filter(|f| !choisies || r.choix.contains(&f.id)).copied().collect();
        if r.ecriture || liste.is_empty() { return; }
        let source = r.sources[0].chemin.clone();
        let nom = source.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let suite = match liste.len() { _ if !choisies => "rangé".to_string(), 1 => format!("page {}", liste[0].page + 1), n => format!("{n} pages") };
        let sources: Vec<_> = r.sources.iter().map(|s| (s.chemin.clone(), gpui_pdf::page_dims(&s.doc))).collect();
        let plan: Vec<_> = liste.iter().map(|f| pages::Feuille { source: f.source, page: f.page, tours: f.tours }).collect();
        let reponses = self.reponses.a_ecrire();
        let ouverts: Vec<PathBuf> = self.onglets.liste().iter().map(|o| o.chemin.clone()).collect();
        let notes: Vec<Surlignage> = liste.iter().enumerate().filter(|(_, f)| f.source == 0).flat_map(|(i, f)| self.surlignages.iter().filter(|s| s.page == f.page).map(move |s| {
            let mut s = s.clone();
            s.page = i;
            if s.y >= 0. { (s.x, s.y) = tourner_point(s.x, s.y, f.tours); }
            s
        })).collect();
        let dims = sources[0].1.clone();
        let dessins: Vec<_> = liste.iter().enumerate().filter(|(_, f)| f.source == 0).flat_map(|(i, f)| self.dessins.liste.iter().filter(|t| t.page == f.page).map(|t| dessin::suivre_page(t, i, f.tours, dims[f.page])).collect::<Vec<_>>()).collect();
        let rubans: Vec<String> = liste.iter().enumerate().filter(|(_, f)| f.source == 0 && self.signets.contains(&f.page)).map(|(i, _)| i.to_string()).collect();
        let choix = cx.prompt_for_new_path(source.parent().unwrap_or(Path::new("")), Some(&format!("{nom} ({suite}).pdf")));
        cx.spawn_in(window, async move |this, cx| {
            let Ok(Ok(Some(mut cible))) = choix.await else { return };
            if !est_pdf(&cible) { let mut n = cible.into_os_string(); n.push(".pdf"); cible = n.into(); }
            let _ = this.update(cx, |this, cx| { this.rangement.ecriture = true; cx.notify(); });
            let (f, n) = (cible.clone(), plan.len());
            let r = cx.background_executor().spawn(async move { ecrire_pages(sources, plan, reponses, ouverts, &f) }).await;
            let _ = this.update_in(cx, |this, window, cx| {
                this.rangement.ecriture = false;
                cx.notify();
                if let Err(e) = r { return this.avertir(e, None, cx); }
                // Un fichier du meme nom a pu exister : rien de l'ancien ne doit rester.
                let _ = fs::remove_file(fichier_couverture(&cible));
                let _ = fs::remove_file(chemin_fiche(&dossier_donnees(), &cible));
                ecrire_entree("positions.txt", &cible, None);
                ecrire_surlignages(&cible, &notes);
                let _ = dessin::ecrire_dessins(&cible, &dessins);
                ecrire_entree("signets.txt", &cible, (!rubans.is_empty()).then(|| rubans.join(",")));
                this.avertir(format!("Nouveau PDF enregistré : {n} page{}.", if n > 1 { "s" } else { "" }), Some(cible.clone()), cx);
                if !choisies {
                    this.rangement.ouvert = false;
                    this.afficher(cible, window, cx);
                }
            });
        }).detach();
    }

    /// Touches pendant le rangement ; vrai si la touche a servi.
    pub fn touche_rangement(&mut self, e: &gpui::KeyDownEvent, window: &mut Window, cx: &mut Context<Self>) -> bool {
        if !self.rangement.ouvert || self.aide { return false; }
        let k = &e.keystroke;
        match (k.modifiers.control, k.key.as_str()) {
            (false, "escape") if self.rangement.confirmer => { self.rangement.confirmer = false; cx.notify(); }
            (false, "escape") if !self.rangement.choix.is_empty() => { self.rangement.choix.clear(); cx.notify(); }
            (false, "escape") => self.quitter_rangement(false, window, cx),
            (false, "delete" | "backspace") => self.retirer_pages(cx),
            (true, "a") => { self.rangement.choix = self.rangement.feuilles.iter().map(|f| f.id).collect(); cx.notify(); }
            (true, "z") => self.annuler_pages(cx),
            _ => return false,
        }
        true
    }

    // ---------- Images ----------
    fn image_page(&mut self, cle: Cle) -> Option<Arc<RenderImage>> {
        let r = &mut self.rangement;
        let t = r.trame;
        if let Some(v) = r.images.get_mut(&cle) { v.1 = t; return Some(v.0.clone()); }
        if !r.demandees.contains(&cle) { r.demandees.push(cle); }
        None
    }
    /// Avant chaque image : les plus anciennes partent, et ce qui n'est plus visible n'est plus demande.
    fn trame_rangement(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let r = &mut self.rangement;
        r.trame += 1;
        r.demandees.clear();
        while r.images.len() > IMAGES_MAX {
            let Some((k, t)) = r.images.iter().min_by_key(|(_, v)| v.1).map(|(k, v)| (*k, v.1)) else { break };
            if t + 1 >= r.trame { break; }
            if let Some((im, _)) = r.images.remove(&k) { cx.drop_image(im, Some(window)); }
        }
    }
    fn dessiner_pages(&mut self, largeur: f32, cx: &mut Context<Self>) {
        if self.rangement.en_cours { return; }
        self.rangement.en_cours = true;
        let g = self.rangement.generation;
        cx.spawn(async move |this, cx| {
            loop {
                let suivante = this.update(cx, |this, _| {
                    let r = &mut this.rangement;
                    if r.generation != g { return None; }
                    if r.demandees.is_empty() { r.en_cours = false; return None; }
                    let k = r.demandees.remove(0);
                    Some((k, r.sources.get(k.0)?.doc.clone()))
                });
                let Ok(Some((k, doc))) = suivante else { return };
                let im = cx.background_executor().spawn(async move { gpui_pdf::vignette(&doc, k.1, largeur, k.2, 0) }).await;
                let _ = this.update(cx, |this, cx| {
                    let r = &mut this.rangement;
                    if r.generation != g { return; }
                    if let Some(im) = im { r.images.insert(k, (im, r.trame)); }
                    cx.notify();
                });
            }
        }).detach();
    }

    // ---------- Ecran ----------
    pub fn vue_rangement(&mut self, t: f32, l: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        self.trame_rangement(window, cx);
        // Glisser pres d'un bord fait defiler.
        if self.rangement.vitesse != 0. {
            if cx.has_active_drag() {
                let s = self.rangement.defil.0.borrow().base_handle.clone();
                let y = (f32::from(s.offset().y) - self.rangement.vitesse).clamp(-f32::from(s.max_offset().y).max(0.), 0.);
                s.set_offset(gpui::point(s.offset().x, px(y)));
                window.request_animation_frame();
            } else { self.rangement.vitesse = 0.; }
        }
        let k = self.colonnes_rangement(l);
        let r = &self.rangement;
        let (n, c, change) = (r.feuilles.len(), r.choix.len(), r.change());
        let largeur = L * window.scale_factor();
        let actif = |b: gpui::Stateful<gpui::Div>, oui: bool| if oui { b } else { b.opacity(0.35).cursor_default() };
        let entete = div().flex_none().h(px(54.)).pl(px(20.)).pr(px(12.)).flex().items_center().gap(px(6.)).border_b_1().border_color(p.bordure).bg(p.contenu);
        let entete = if r.confirmer {
            entete.child(div().flex_1().min_w_0().truncate().font_weight(FontWeight::SEMIBOLD).child("Vos pages rangées ne sont pas enregistrées."))
                .child(bouton_texte("rg-rester", "Continuer à ranger", p).on_click(cx.listener(|this, _, _, cx| { this.rangement.confirmer = false; cx.notify(); })))
                .child(bouton_texte("rg-abandon", "Quitter sans enregistrer", p).text_color(h(0xd9534f)).on_click(cx.listener(|this, _, window, cx| this.quitter_rangement(true, window, cx))))
        } else {
            entete.child(div().flex_none().text_size(px(15.)).font_weight(FontWeight::SEMIBOLD).child("Ranger les pages"))
                .child(div().flex_1().min_w_0().truncate().pl(px(6.)).text_color(p.texte_pale).child(if c > 0 { format!("{c} choisie{} sur {n}", if c > 1 { "s" } else { "" }) } else { format!("{n} page{}", if n > 1 { "s" } else { "" }) }))
                .child(actif(bouton_icone("rg-gauche", "i/rotation-g.svg", false, "Tourner à gauche", p), c > 0).on_click(cx.listener(|this, _, _, cx| this.tourner_pages(3, cx))))
                .child(actif(bouton_icone("rg-droite", "i/rotation-d.svg", false, "Tourner à droite", p), c > 0).on_click(cx.listener(|this, _, _, cx| this.tourner_pages(1, cx))))
                .child(actif(bouton_icone("rg-retirer", "i/supprimer.svg", false, "Retirer ces pages (Suppr)", p), c > 0).on_click(cx.listener(|this, _, _, cx| this.retirer_pages(cx))))
                .child(actif(bouton_icone("rg-annuler", "i/annuler.svg", false, "Annuler (Ctrl+Z)", p), !r.passe.is_empty()).on_click(cx.listener(|this, _, _, cx| this.annuler_pages(cx))))
                .child(div().w(px(1.)).h(px(20.)).mx(px(4.)).bg(p.bordure))
                .child(bouton_icone("rg-ajouter", "i/fichier-plus.svg", false, "Ajouter les pages d'un autre document", p).on_click(cx.listener(|this, _, window, cx| this.ajouter_pdf(window, cx))))
                .child(actif(bouton_texte("rg-extraire", "Extraire", p), c > 0).on_click(cx.listener(|this, _, window, cx| if !this.rangement.choix.is_empty() { this.sauver_pages(true, window, cx) })))
                .child(div().id("rg-enregistrer").flex_none().h(px(28.)).px(px(12.)).flex().items_center().rounded(px(7.)).bg(p.texte).text_color(p.contenu)
                    .text_size(px(12.)).font_weight(FontWeight::MEDIUM).when(change && !r.ecriture, |d| d.cursor_pointer()).when(!change || r.ecriture, |d| d.opacity(0.35))
                    .child(if r.ecriture { "Enregistrement…" } else { "Enregistrer une copie" })
                    .on_click(cx.listener(|this, _, window, cx| if this.rangement.change() { this.sauver_pages(false, window, cx) })))
                .child(bouton_icone("rg-fermer", "i/croix.svg", false, "Fermer (Échap)", p).on_click(cx.listener(|this, _, window, cx| this.quitter_rangement(false, window, cx))))
        };
        let grille = uniform_list("rangement", n.div_ceil(k), cx.processor(move |this, rangs: std::ops::Range<usize>, _, cx| {
            let v = rangs.map(|g| {
                let fin = (g * k + k).min(this.rangement.feuilles.len());
                div().h(px(RANG)).w_full().flex().justify_center().gap(px(ECART)).pt(px(16.))
                    .children((g * k..fin).map(|i| this.carte_rangement(i, p, cx)).collect::<Vec<_>>())
                    .children((fin..g * k + k).map(|_| div().w(px(L)).flex_none()))
            }).collect::<Vec<_>>();
            if !this.rangement.demandees.is_empty() { this.dessiner_pages(largeur, cx); }
            v
        })).track_scroll(&self.rangement.defil).size_full();
        div().absolute().inset_0().occlude().bg(p.fond_pages).opacity(t).flex().flex_col().child(entete)
            .child(div().id("rg-corps").flex_1().min_h_0().pt(px((1. - t) * 16.))
                .on_click(cx.listener(|this, _, _, cx| { this.rangement.choix.clear(); cx.notify(); }))
                .on_drag_move(cx.listener(|this, e: &DragMoveEvent<Glissees>, _, cx| {
                    let (y, b) = (f32::from(e.event.position.y - e.bounds.origin.y), f32::from(e.bounds.size.height));
                    let v = if y < 60. { (y - 60.) / 4. } else if y > b - 60. { (y - b + 60.) / 4. } else { 0. }.clamp(-22., 22.);
                    if v != this.rangement.vitesse { this.rangement.vitesse = v; cx.notify(); }
                }))
                .child(grille))
            .into_any_element()
    }

    fn carte_rangement(&mut self, i: usize, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let f = self.rangement.feuilles[i];
        let im = self.image_page((f.source, f.page, f.tours));
        let r = &self.rangement;
        let (id, choisie) = (f.id, r.choix.contains(&f.id));
        let cle = format!("rg-{id}");
        let s = survol(&cle);
        let ids: Vec<u64> = if choisie { r.feuilles.iter().map(|f| f.id).filter(|x| r.choix.contains(x)).collect() } else { vec![id] };
        // D'ou vient la page, quand elle n'est plus a sa place.
        let origine: Option<String> = if f.source > 0 { Some(format!("{}, p. {}", Path::new(&r.sources[f.source].nom).file_stem().unwrap_or_default().to_string_lossy(), f.page + 1)) } else if f.page != i { Some(format!("était p. {}", f.page + 1)) } else { None };
        let bulle: SharedString = if ids.len() > 1 { format!("{} pages", ids.len()) } else { format!("Page {}", i + 1) }.into();
        let zone = |apres: bool, cx: &mut Context<Self>| div().absolute().top_0().h(px(H)).w(px(L / 2. + ECART / 2.)).map(|d| if apres { d.right(px(-ECART / 2.)).border_r_2() } else { d.left(px(-ECART / 2.)).border_l_2() })
            .border_color(gpui::transparent_black())
            .drag_over::<Glissees>(move |s, _, _, _| s.border_color(p.accent))
            .on_drop(cx.listener(move |this, g: &Glissees, _, cx| { this.rangement.vitesse = 0.; this.rangement.deplacer(&g.0, id, apres); cx.notify(); }));
        div().id(("rg-page", id)).relative().w(px(L)).flex_none().flex().flex_col().items_center().cursor_pointer().suivre_survol(cle)
            .on_click(cx.listener(move |this, e: &ClickEvent, _, cx| { cx.stop_propagation(); this.choisir(id, e.modifiers(), cx); }))
            .on_drag(Glissees(ids), move |_, _, _, cx| cx.new(|_| Bulle(bulle.clone(), p)))
            .child(div().relative().w(px(L)).h(px(H)).flex().items_center().justify_center().rounded(px(8.)).p(px(6.))
                .bg(if choisie { p.accent.opacity(0.16) } else { p.survol.opacity(p.survol.a * s) }).border_2().border_color(if choisie { p.accent } else { gpui::transparent_black() })
                .map(|d| match im { Some(im) => d.child(img(im).size_full().object_fit(gpui::ObjectFit::Contain)), None => d.child(div().w(px(L * 0.75)).h(px(H * 0.8)).bg(p.contenu).rounded(px(2.))) }))
            .child(div().pt(px(5.)).line_height(px(16.)).text_size(px(12.)).text_color(if choisie { p.accent } else { p.texte }).when(choisie, |d| d.font_weight(FontWeight::SEMIBOLD)).child((i + 1).to_string()))
            .children(origine.map(|o| div().max_w(px(L)).truncate().line_height(px(14.)).text_size(px(11.)).text_color(p.texte_pale).child(o)))
            .child(zone(false, cx)).child(zone(true, cx))
            .into_any_element()
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn les_pages_glissees_restent_ensemble() {
        let d = |ids: &[u64], cible, apres| deplacees(&[0u64, 1, 2, 3, 4], ids, cible, apres, |x| *x);
        assert_eq!(d(&[3], 0, false), [3, 0, 1, 2, 4]);
        assert_eq!(d(&[0, 2], 4, true), [1, 3, 4, 0, 2]);
        assert_eq!(d(&[1, 4], 2, true), [0, 2, 1, 4, 3]);
    }
    #[test]
    fn une_note_suit_sa_page_tournee() {
        // En haut a gauche, puis un quart de tour a droite : en haut a droite.
        assert_eq!(tourner_point(0., 0., 1), (1., 0.));
        let (x, y) = tourner_point(0.2, 0.3, 1);
        assert_eq!(tourner_point(x, y, 3), (0.2, 0.3));
    }
}
