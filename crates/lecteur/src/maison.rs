//! La bibliotheque par-dessus la lecture : une feuille monte sur le document assombri, sans
//! changer de programme ni de fenetre. Sans document ouvert, elle occupe toute la carte.

use super::*;
use crate::champ::{Champ, EvtChamp};
use gpui::{AnyElement, ScrollHandle};
use std::{collections::HashMap, path::Path};
use yorg_commun::fiches::nom_lisible;

const L_COUV: f32 = 132.;
const H_COUV: f32 = 176.;
const ECART: f32 = 24.;
const H_RANG: f32 = H_COUV + 46. + 20.;
const H_TITRE: f32 = 40.;
const BORD: f32 = 30.;
const NOMS: [&str; 3] = ["En cours", "À lire", "Terminés"];
const TEINTES: [u32; 3] = [0xe8734a, 0xa0a3a8, 0x4caf50];

#[derive(Clone)]
struct Livre {
    chemin: PathBuf,
    titre: SharedString,
    meta: SharedString,
    /// Titre, auteur et nom du fichier sans accents ni majuscules, pour la recherche.
    cherche: String,
    page: usize,
    total: usize,
    ouvert_le: u64,
    en_ligne: bool,
    groupe: usize,
}

#[derive(Default)]
pub struct Maison {
    pub ouverte: bool,
    /// La liste a ete lue depuis la derniere ouverture.
    prete: bool,
    livres: Arc<Vec<Livre>>,
    champ: Option<(Entity<Champ>, Subscription)>,
    /// Couvertures a la taille affichee ; `None` : le livre n'en a pas (encore).
    images: HashMap<PathBuf, Option<Arc<RenderImage>>>,
    demandees: Vec<(PathBuf, u32)>,
    en_cours: bool,
    defil: ScrollHandle,
}

/// Texte compare sans tenir compte des accents ni des majuscules.
fn plat(t: &str) -> String {
    t.to_lowercase().chars().map(|c| match c {
        'à' | 'â' | 'ä' | 'á' | 'ã' => 'a', 'ç' => 'c', 'é' | 'è' | 'ê' | 'ë' => 'e', 'î' | 'ï' | 'í' => 'i',
        'ô' | 'ö' | 'ó' | 'õ' => 'o', 'ù' | 'û' | 'ü' | 'ú' => 'u', 'ñ' => 'n', '_' | '-' => ' ', c => c,
    }).collect()
}

fn groupe(page: usize, total: usize) -> usize {
    if total > 0 && page + 1 >= total { 2 } else if page > 0 { 0 } else { 1 }
}

fn lire_livres(biblio: &Bibliotheque) -> Vec<Livre> {
    let positions: HashMap<String, (usize, usize)> = lire_table("positions.txt").into_iter().filter_map(|(k, v)| {
        let mut t = v.split_whitespace();
        Some((k, (t.next()?.parse().ok()?, t.nth(1).and_then(|x| x.parse().ok()).unwrap_or(0))))
    }).collect();
    let dates: HashMap<String, u64> = lire_table("ouvertures.txt").into_iter().filter_map(|(k, v)| Some((k, v.parse().ok()?))).collect();
    let donnees = dossier_donnees();
    let mut vus = std::collections::HashSet::new();
    let mut livres: Vec<Livre> = biblio.dossiers.iter().flat_map(|d| &d.fichiers).chain(&biblio.fichiers)
        .filter(|f| vus.insert((*f).clone()))
        .map(|f| {
            let cle = f.to_string_lossy();
            let (page, total) = positions.get(cle.as_ref()).copied().unwrap_or((0, 0));
            let fiche = Fiche::decoder(&fs::read_to_string(chemin_fiche(&donnees, f)).unwrap_or_default());
            let titre = fiche.get("Titre").map(str::to_string).unwrap_or_else(|| nom_lisible(f));
            let auteur = fiche.get("Auteur").unwrap_or("").to_string();
            let (g, nuage) = (groupe(page, total), en_ligne(f));
            let meta = match g {
                _ if nuage => "En ligne".to_string(),
                0 if total > 0 => format!("{} % lu", (page + 1) * 100 / total),
                0 => format!("Page {}", page + 1),
                2 => "Terminé".to_string(),
                _ if auteur.is_empty() => "Pas encore ouvert".to_string(),
                _ => auteur.clone(),
            };
            Livre {
                cherche: plat(&format!("{titre} {auteur} {}", nom_lisible(f))), chemin: f.clone(), titre: titre.into(), meta: meta.into(),
                page, total, ouvert_le: dates.get(cle.as_ref()).copied().unwrap_or(0), en_ligne: nuage, groupe: g,
            }
        }).collect();
    // Les groupes dans l'ordre ; les livres en cours du plus recent au plus ancien.
    livres.sort_by_key(|l| (l.groupe, std::cmp::Reverse(if l.groupe == 0 { l.ouvert_le } else { 0 })));
    livres
}

/// Couverture reduite a la taille d'affichage : quelques centaines de Ko chacune, pas plus.
fn charger_couverture(f: &Path, largeur: u32) -> Option<Arc<RenderImage>> {
    let fichier = fichier_couverture(f);
    if !fichier.is_file() { return None; }
    let im = image::open(fichier).ok()?;
    let hauteur = (largeur as f32 * H_COUV / L_COUV).round() as u32;
    let mut im = im.resize_to_fill(largeur, hauteur, image::imageops::FilterType::CatmullRom).to_rgba8();
    for px in im.pixels_mut() { px.0.swap(0, 2); }
    Some(Arc::new(RenderImage::new(vec![image::Frame::new(im)])))
}

impl Lecteur {
    /// Bouton maison et Alt+Origine : la bibliotheque vient par-dessus le document, ou repart.
    pub fn basculer_maison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        // Parametres ouverts depuis l'accueil : on y retourne.
        if self.mode_reglages && self.coquille { return self.aller_accueil(window, cx); }
        if self.maison.ouverte { return self.fermer_maison(window, cx); }
        if self.vue.is_none() || self.rangement_retient(cx) { return; }
        self.fermer_saisie(false, window, cx);
        self.oublier_mode_dessin(cx);
        self.panneau_reglages = false;
        self.menu = false;
        self.vs.volet = false;
        self.vs.ensemble = false;
        self.maison.ouverte = true;
        self.maison.prete = false;
        self.maison.defil = ScrollHandle::new();
        self.preparer_maison(true, window, cx);
        cx.notify();
    }
    pub fn fermer_maison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.maison.ouverte = false;
        self.refocaliser(window, cx);
        cx.notify();
    }

    /// Lit la liste des livres en arriere-plan et prepare le champ de recherche.
    fn preparer_maison(&mut self, clavier: bool, window: &mut Window, cx: &mut Context<Self>) {
        self.maison.prete = true;
        let p = palette(self.sombre.get());
        let champ = cx.new(|cx| Champ::new(String::new(), "Chercher un livre", p.texte_pale, p.accent, cx).une_ligne());
        let s = cx.subscribe_in(&champ, window, |this, c, e: &EvtChamp, window, cx| match e {
            EvtChamp::Change => { this.maison.defil = ScrollHandle::new(); cx.notify(); }
            EvtChamp::Quitte if !c.read(cx).texte().is_empty() => { c.update(cx, |c, cx| c.vider(cx)); cx.notify(); }
            EvtChamp::Quitte => this.fermer_maison(window, cx),
            EvtChamp::Suivant(_) => {}
            // Entree ouvre le premier livre trouve.
            EvtChamp::Valide => {
                let mot = plat(c.read(cx).texte());
                let premier = this.maison.livres.iter().find(|l| mot.split_whitespace().all(|m| l.cherche.contains(m))).cloned();
                if let Some(l) = premier.filter(|_| !mot.trim().is_empty()) { this.ouvrir_livre(&l, window, cx); }
            }
        });
        if clavier {
            let f = champ.focus_handle(cx);
            window.defer(cx, move |window, cx| window.focus(&f, cx));
        }
        self.maison.champ = Some((champ, s));
        self.relire_maison(cx);
    }
    pub fn relire_maison(&mut self, cx: &mut Context<Self>) {
        self.biblio = Bibliotheque::lire(&dossier_donnees());
        let b = Bibliotheque::lire(&dossier_donnees());
        cx.spawn(async move |this, cx| {
            let livres = cx.background_executor().spawn(async move { lire_livres(&b) }).await;
            let _ = this.update(cx, |this, cx| {
                this.maison.images.retain(|_, i| i.is_some());
                this.maison.livres = Arc::new(livres);
                cx.notify();
            });
        }).detach();
    }

    fn ouvrir_livre(&mut self, l: &Livre, window: &mut Window, cx: &mut Context<Self>) {
        // Un livre reste en ligne se telecharge depuis la bibliotheque complete.
        if l.en_ligne { return self.aller_accueil(window, cx); }
        self.maison.ouverte = false;
        self.afficher(l.chemin.clone(), window, cx);
    }

    /// Feuille refermee : ses images sont rendues.
    pub fn oublier_maison(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.maison.champ.is_none() { return; }
        for (_, im) in self.maison.images.drain() { if let Some(im) = im { cx.drop_image(im, Some(window)); } }
        self.maison.champ = None;
        self.maison.demandees.clear();
        self.maison.prete = false;
    }

    fn couverture_livre(&mut self, f: &Path, largeur: u32) -> Option<Arc<RenderImage>> {
        if let Some(im) = self.maison.images.get(f) { return im.clone(); }
        if !self.maison.demandees.iter().any(|d| d.0 == f) { self.maison.demandees.push((f.to_path_buf(), largeur)); }
        None
    }
    fn charger_couvertures(&mut self, cx: &mut Context<Self>) {
        if self.maison.en_cours || self.maison.demandees.is_empty() { return; }
        self.maison.en_cours = true;
        cx.spawn(async move |this, cx| {
            loop {
                let lot = this.update(cx, |this, _| std::mem::take(&mut this.maison.demandees)).unwrap_or_default();
                if lot.is_empty() { break; }
                // Un rang a la fois : les couvertures arrivent sans attendre les dernieres.
                for part in lot.chunks(8) {
                    let part = part.to_vec();
                    let faites = cx.background_executor().spawn(async move {
                        part.into_iter().map(|(f, l)| { let im = charger_couverture(&f, l); (f, im) }).collect::<Vec<_>>()
                    }).await;
                    let _ = this.update(cx, |this, cx| {
                        if this.maison.champ.is_none() { return; }
                        this.maison.images.extend(faites);
                        cx.notify();
                    });
                }
            }
            let _ = this.update(cx, |this, _| this.maison.en_cours = false);
        }).detach();
    }

    /// Bibliotheque a la place du document quand rien n'est ouvert.
    pub fn page_maison(&mut self, l: f32, haut: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        // Fenetre voilee : rien ne se charge pour personne.
        if VEILLE_PID.load(Ordering::Relaxed) != 0 && !PRINCIPALE_VISIBLE.load(Ordering::Relaxed) { return div().size_full().into_any_element(); }
        if !self.maison.prete { self.preparer_maison(!self.panneau_reglages, window, cx); }
        let t = apparait("maison-page", 220);
        div().size_full().bg(p.contenu).opacity(t).pt(px((1. - t) * 14.)).child(self.feuille(false, l, haut, p, window, cx)).into_any_element()
    }

    /// La feuille posee sur le document ; `t` va de 0 (partie) a 1 (en place).
    pub fn voile_maison(&mut self, t: f32, l: f32, haut: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let lf = (l - 56.).clamp(300., 1140.);
        let hf = (haut - 44.).max(200.);
        let feuille = self.feuille(true, lf, hf, p, window, cx);
        div().id("maison-voile").absolute().inset_0().occlude().flex().justify_center().pt(px(20. + (1. - t) * 30.))
            .bg(ha(if self.sombre.get() { 0x00000099 } else { 0x00000059 })).opacity(t)
            .on_click(cx.listener(|this, _, window, cx| this.fermer_maison(window, cx)))
            .child(div().id("maison-feuille").flex_none().w(px(lf)).h(px(hf)).rounded(px(14.)).overflow_hidden()
                .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
                .on_click(|_, _, cx| cx.stop_propagation())
                .child(feuille))
            .into_any_element()
    }

    fn feuille(&mut self, posee: bool, l: f32, haut: f32, p: Pal, window: &mut Window, cx: &mut Context<Self>) -> AnyElement {
        let livres = self.maison.livres.clone();
        let champ = self.maison.champ.as_ref().map(|c| c.0.clone());
        let mot = champ.as_ref().map(|c| plat(c.read(cx).texte())).unwrap_or_default();
        let mots: Vec<&str> = mot.split_whitespace().collect();
        let mut groupes: [Vec<&Livre>; 3] = Default::default();
        for x in livres.iter().filter(|x| mots.iter().all(|m| x.cherche.contains(m))) { groupes[x.groupe].push(x); }
        let trouves: usize = groupes.iter().map(Vec::len).sum();
        let place = l - 2. * BORD;
        let cols = (((place + ECART) / (L_COUV + ECART)) as usize).max(1);
        let ecart = if cols > 1 { ((place - cols as f32 * L_COUV) / (cols - 1) as f32).max(ECART * 0.5) } else { 0. };
        let largeur = (L_COUV * window.scale_factor()).round() as u32;

        let entete = div().flex_none().h(px(64.)).pl(px(BORD)).pr(px(if posee { 16. } else { BORD })).flex().items_center().gap(px(8.))
            .child(div().text_size(px(18.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child("Bibliothèque"))
            .child(div().text_color(p.texte_pale).child(if mots.is_empty() { livres.len().to_string() } else { format!("{trouves} sur {}", livres.len()) }))
            .child(div().flex_1())
            .child(div().w(px(230.)).min_w(px(90.)).h(px(30.)).px(px(9.)).flex().items_center().gap(px(7.)).rounded(px(8.)).bg(p.survol).overflow_hidden()
                .child(icone("i/recherche.svg", p.texte_pale, 18.))
                .child(div().flex_1().min_w_0().line_height(px(20.)).children(champ)))
            .child(bouton_icone("maison-fichiers", "i/fichier-plus.svg", false, "Ajouter des documents (Ctrl+O)", p)
                .on_click(cx.listener(|this, _, window, cx| this.demander_fichier(window, cx))))
            .child(bouton_icone("maison-dossier", "i/dossier-plus.svg", false, "Ajouter un dossier (Ctrl+Maj+O)", p)
                .on_click(cx.listener(|this, _, window, cx| this.demander_dossier(window, cx))))
            .child(bouton_texte("maison-gerer", "Gérer", p)
                .tooltip(move |_, cx| cx.new(|_| Bulle("Accueil complet : détails des livres et téléchargements".into(), p)).into())
                .on_click(cx.listener(|this, _, window, cx| this.aller_accueil(window, cx))))
            .when(!posee, |d| d.child(div().relative().child(bouton_icone("maison-reglages", "i/reglages.svg", false, "Paramètres (Ctrl+,)", p)
                .on_click(cx.listener(|this, _, window, cx| this.ouvrir_reglages(window, cx))))
                .when(self.maj_a_signaler(), |d| d.child(point().absolute().top(px(3.)).right(px(3.))))))
            .when(posee, |d| d.child(bouton_icone("maison-fermer", "i/croix.svg", false, "Revenir à la lecture (Échap)", p)
                .on_click(cx.listener(|this, _, window, cx| this.fermer_maison(window, cx)))));

        // Seuls les rangs visibles sont dessines : la feuille reste legere avec des centaines de livres.
        let (vu_haut, vu_bas) = { let y = -f32::from(self.maison.defil.offset().y); (y - H_RANG, y + haut) };
        let mut corps = div().id("maison-livres").flex_1().min_h_0().overflow_y_scroll().track_scroll(&self.maison.defil).px(px(BORD)).pb(px(10.));
        let mut y = 0.;
        for (g, liste) in groupes.iter().enumerate().filter(|(_, l)| !l.is_empty()) {
            corps = corps.child(div().h(px(H_TITRE)).flex_none().flex().items_center().gap(px(8.))
                .child(div().size(px(7.)).rounded_full().bg(h(TEINTES[g])))
                .child(div().font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(NOMS[g]))
                .child(div().px(px(6.)).rounded(px(5.)).bg(p.actif).text_size(px(11.)).text_color(p.texte_doux).child(liste.len().to_string())));
            y += H_TITRE;
            for rang in liste.chunks(cols) {
                let mut r = div().h(px(H_RANG)).flex_none().flex().gap(px(ecart));
                if y + H_RANG > vu_haut && y < vu_bas { for x in rang { r = r.child(self.tuile_livre(x, largeur, p, cx)); } }
                corps = corps.child(r);
                y += H_RANG;
            }
        }
        if trouves == 0 {
            let (titre, aide) = if livres.is_empty() { ("Votre bibliothèque est vide", "Ajoutez des PDF, des EPUB, des CBZ ou un dossier, ou glissez-les dans cette fenêtre.") }
                else { ("Aucun livre trouvé", "Essayez un autre mot du titre, de l'auteur ou du fichier.") };
            corps = corps.child(div().h(px((haut - 120.).max(80.))).flex().flex_col().items_center().justify_center().gap(px(6.))
                .child(icone("i/fichier.svg", p.texte_pale, 36.))
                .child(div().pt(px(6.)).text_size(px(16.)).font_weight(FontWeight::SEMIBOLD).text_color(p.texte).child(titre))
                .child(div().text_color(p.texte_doux).child(aide)));
        }
        self.charger_couvertures(cx);
        div().size_full().flex().flex_col().child(entete).child(corps).into_any_element()
    }

    fn tuile_livre(&mut self, x: &Livre, largeur: u32, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let im = self.couverture_livre(&x.chemin, largeur);
        let ici = self.courant.as_ref() == Some(&x.chemin);
        let ouvert = ici || self.onglets.position(&x.chemin).is_some();
        let cle = format!("livre-{}", x.chemin.display());
        let s = survol(&cle);
        let image = match im {
            Some(im) => img(im).size_full().rounded(px(8.)).into_any_element(),
            None => div().size_full().rounded(px(8.)).bg(p.survol).p(px(12.)).flex().flex_col().gap(px(8.))
                .child(icone("i/fichier.svg", p.texte_pale, 18.))
                .child(div().text_size(px(12.)).text_color(p.texte_doux).line_clamp(5).child(x.titre.clone())).into_any_element(),
        };
        let livre = x.clone();
        div().id(SharedString::from(cle.clone())).w(px(L_COUV)).flex_none().flex().flex_col().cursor_pointer().suivre_survol(cle)
            .on_click(cx.listener(move |this, _, window, cx| { cx.stop_propagation(); this.ouvrir_livre(&livre, window, cx); }))
            .child(div().relative().w(px(L_COUV)).h(px(H_COUV)).mt(px(-3. * s)).mb(px(3. * s)).rounded(px(8.))
                .map(|d| if s > 0.5 { d.shadow_md() } else { d.shadow_sm() })
                .child(image)
                .child(div().absolute().inset_0().rounded(px(8.)).border_1().border_color(if ici { p.texte } else { p.bordure }).when(ici, |d| d.border_2()))
                .when(ouvert, |d| d.child(div().absolute().top(px(8.)).left(px(8.)).px(px(7.)).py(px(1.)).rounded_full().bg(h(0x1d1f21)).text_color(h(0xffffff))
                    .text_size(px(11.)).child(if ici { "En lecture" } else { "Ouvert" })))
                .when(x.groupe == 0 && x.total > 0, |d| d.child(div().absolute().left(px(8.)).right(px(8.)).bottom(px(8.)).h(px(4.)).rounded_full().bg(ha(0x00000066))
                    .child(div().h_full().rounded_full().bg(h(TEINTES[0])).w(gpui::relative(((x.page + 1) as f32 / x.total as f32).clamp(0.04, 1.)))))))
            .child(div().pt(px(7.)).truncate().line_height(px(18.)).text_color(p.texte).when(ici, |d| d.font_weight(FontWeight::SEMIBOLD)).child(x.titre.clone()))
            .child(div().truncate().line_height(px(16.)).text_size(px(12.)).text_color(p.texte_pale).child(x.meta.clone()))
            .into_any_element()
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn la_recherche_ignore_accents_et_majuscules() {
        assert_eq!(plat("Économétrie_Avancée"), "econometrie avancee");
    }
    #[test]
    fn un_livre_va_dans_le_bon_groupe() {
        assert_eq!((groupe(0, 0), groupe(0, 300), groupe(12, 300), groupe(299, 300)), (1, 1, 0, 2));
    }
}
