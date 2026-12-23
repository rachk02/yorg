//! Remplir un formulaire dans la page. Les reponses sont gardees par Yorg au fur et a mesure, comme
//! les notes ; le PDF d'origine n'est jamais modifie, une copie porte les reponses.

use super::*;
use crate::champ::{Champ, EvtChamp};
use formulaire::{ChampPdf, Genre};
use std::{collections::{BTreeMap, BTreeSet}, path::Path};

#[derive(Default)]
pub struct Reponses {
    octets: Option<Arc<Vec<u8>>>,
    champs: Arc<Vec<ChampPdf>>,
    /// Reponses differentes de celles du PDF : nom du champ, valeur.
    valeurs: BTreeMap<String, String>,
    /// Champ en cours d'ecriture.
    pub edite: Option<usize>,
    abos: Vec<Subscription>,
    numero: u32,
    masque: bool,
    effacer: bool,
}
impl Reponses {
    pub fn a_ecrire(&self) -> Vec<(String, String)> { self.valeurs.iter().map(|(k, v)| (k.clone(), v.clone())).collect() }
    fn valeur(&self, c: &ChampPdf) -> String { self.valeurs.get(&c.nom).unwrap_or(&c.valeur).clone() }
}

fn fichier_reponses(c: &Path) -> PathBuf { dossier_donnees().join("reponses").join(format!("{}.txt", cle_fichier(c))) }
/// Une ligne par reponse : nom, tabulation, valeur ; les retours a la ligne sont proteges.
fn coder(v: &BTreeMap<String, String>) -> String {
    let p = |t: &str| t.replace('\\', "\\\\").replace('\n', "\\n").replace(['\t', '\r'], " ");
    v.iter().map(|(k, v)| format!("{}\t{}", p(k), p(v))).collect::<Vec<_>>().join("\n")
}
fn decoder(t: &str) -> BTreeMap<String, String> {
    t.lines().filter_map(|l| l.split_once('\t')).map(|(k, v)| (lire_note(k), lire_note(v))).collect()
}

impl Lecteur {
    /// Le document affiche est-il un formulaire ? Ses champs et les reponses deja donnees sont lus.
    pub fn chercher_formulaire(&mut self, cx: &mut Context<Self>) {
        let (Some(v), Some(c)) = (self.vue.clone(), self.courant.clone()) else { return };
        if v.read(cx).est_protege() || !v.read(cx).document().is_some_and(|d| gpui_pdf::a_un_formulaire(&d)) { return; }
        self.reponses.numero += 1;
        let n = self.reponses.numero;
        cx.spawn(async move |this, cx| {
            let lu = cx.background_executor().spawn(async move {
                let octets = documents::lire(&c).ok()?;
                let champs = formulaire::champs(&octets);
                Some((octets, champs, decoder(&fs::read_to_string(fichier_reponses(&c)).unwrap_or_default())))
            }).await;
            let Some((octets, champs, valeurs)) = lu else { return };
            let _ = this.update(cx, |this, cx| {
                if this.reponses.numero != n { return; }
                let zones = champs.iter().map(|c| gpui_pdf::Zone { page: c.page, cadre: c.cadre, corps: c.corps, texte: matches!(c.genre, Genre::Texte | Genre::Liste) }).collect();
                if let Some(v) = &this.vue { v.update(cx, |v, cx| v.set_zones(zones, cx)); }
                this.reponses.octets = Some(Arc::new(octets));
                this.reponses.champs = Arc::new(champs);
                this.reponses.valeurs = valeurs;
                this.redessiner_formulaire(cx);
                cx.notify();
            });
        }).detach();
    }

    /// Le document affiche prend les reponses ; les pages gardent leur image d'ici la.
    fn redessiner_formulaire(&mut self, cx: &mut Context<Self>) {
        let (Some(o), Some(v)) = (self.reponses.octets.clone(), self.vue.clone()) else { return };
        self.reponses.numero += 1;
        let (n, r) = (self.reponses.numero, self.reponses.a_ecrire());
        cx.spawn(async move |this, cx| {
            let neuf = cx.background_executor().spawn(async move { formulaire::remplir(&o, &r, true) }).await;
            let _ = this.update(cx, |this, cx| if let (Ok(b), true) = (neuf, this.reponses.numero == n) { v.update(cx, |v, cx| v.replace_bytes(b, cx)); });
        }).detach();
    }

    fn repondre(&mut self, i: usize, valeur: String, cx: &mut Context<Self>) {
        let (Some(c), Some(f)) = (self.reponses.champs.get(i).cloned(), self.courant.clone()) else { return };
        let origine = c.valeur == valeur || (valeur == "Off" && c.valeur.is_empty());
        if origine { self.reponses.valeurs.remove(&c.nom); } else { self.reponses.valeurs.insert(c.nom, valeur); }
        self.reponses.effacer = false;
        self.garder_reponses(&f, cx);
    }
    fn garder_reponses(&mut self, c: &Path, cx: &mut Context<Self>) {
        let f = fichier_reponses(c);
        let ecrit = if self.reponses.valeurs.is_empty() { if f.is_file() { fs::remove_file(&f) } else { Ok(()) } }
            else { f.parent().map_or(Ok(()), fs::create_dir_all).and_then(|_| fs::write(&f, coder(&self.reponses.valeurs))) };
        if let Err(e) = ecrit { self.avertir(format!("Vos réponses n'ont pas pu être gardées ({e})."), None, cx); }
        cx.notify();
    }

    /// Clic sur un champ.
    pub fn cliquer_zone(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        self.fermer_saisie(true, window, cx);
        let Some(c) = self.reponses.champs.get(i).cloned() else { return };
        match (c.genre, c.options.first()) {
            (Genre::Texte | Genre::Liste, _) => self.saisir(i, window, cx),
            (g, Some((etat, _))) => {
                let coche = self.reponses.valeur(&c) == *etat;
                self.repondre(i, if coche && g == Genre::Case { "Off".into() } else { etat.clone() }, cx);
                self.redessiner_formulaire(cx);
            }
            _ => {}
        }
    }

    fn saisir(&mut self, i: usize, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(c), Some(v)) = (self.reponses.champs.get(i).cloned(), self.vue.clone()) else { return };
        let p = palette(false);
        let valeur = self.reponses.valeur(&c);
        let vue: gpui::AnyView = if c.genre == Genre::Texte {
            let champ = cx.new(|cx| {
                let k = Champ::new(valeur, "", p.texte_pale, p.accent, cx).au_plus(c.max);
                if c.lignes { k } else { k.une_ligne() }
            });
            let f = champ.focus_handle(cx);
            self.reponses.abos = vec![
                cx.subscribe_in(&champ, window, move |this, k, e: &EvtChamp, window, cx| match e {
                    EvtChamp::Change => { let t = k.read(cx).texte().to_string(); this.repondre(i, t, cx); }
                    EvtChamp::Quitte | EvtChamp::Valide => this.fermer_saisie(true, window, cx),
                    EvtChamp::Suivant(arriere) => this.champ_suivant(*arriere, window, cx),
                }),
                cx.on_blur(&f, window, move |this, window, cx| if this.reponses.edite == Some(i) { this.fermer_saisie(false, window, cx) }),
            ];
            window.defer(cx, move |window, cx| window.focus(&f, cx));
            champ.into()
        } else {
            let moi = cx.entity().downgrade();
            window.focus(&self.focus, cx);
            cx.new(|_| ListeChamp { options: c.options.clone(), valeur, p, moi, i }).into()
        };
        self.reponses.edite = Some(i);
        v.update(cx, |v, cx| {
            let (a, b) = v.pages_affichees();
            if c.page < a || c.page > b { v.go_to_page(c.page, cx); }
            v.set_editeur(Some((i, vue)), cx);
        });
        cx.notify();
    }
    /// Tab : champ de texte ou liste suivant.
    pub fn champ_suivant(&mut self, arriere: bool, window: &mut Window, cx: &mut Context<Self>) {
        let (Some(i), n) = (self.reponses.edite, self.reponses.champs.len()) else { return };
        let suite = (1..n).map(|k| if arriere { (i + n - k) % n } else { (i + k) % n }).find(|&j| matches!(self.reponses.champs[j].genre, Genre::Texte | Genre::Liste));
        self.fermer_saisie(suite.is_none(), window, cx);
        if let Some(j) = suite { self.saisir(j, window, cx); }
    }
    pub fn fermer_saisie(&mut self, clavier: bool, window: &mut Window, cx: &mut Context<Self>) {
        if self.reponses.edite.take().is_none() { return; }
        self.reponses.abos.clear();
        if let Some(v) = self.vue.clone() { v.update(cx, |v, cx| v.set_editeur(None, cx)); }
        self.redessiner_formulaire(cx);
        if clavier { self.refocaliser(window, cx); }
        cx.notify();
    }
    /// Document quitte : la saisie s'arrete, les reponses sont deja sur le disque.
    pub fn oublier_reponses(&mut self, cx: &mut Context<Self>) {
        for v in self.vue.iter().chain(self.precedente.as_ref().map(|p| &p.0)).cloned().collect::<Vec<_>>() { v.update(cx, |v, cx| v.set_editeur(None, cx)); }
        self.reponses = Reponses { numero: self.reponses.numero + 1, ..Default::default() };
    }

    /// Rappel discret en bas de la page : ce document se remplit.
    pub fn bandeau_formulaire(&self, p: Pal, cx: &mut Context<Self>) -> Option<gpui::AnyElement> {
        let r = &self.reponses;
        if r.champs.is_empty() || r.masque || self.avis.is_some() || self.maison.ouverte || self.rangement.ouvert || self.dessins.actif || self.panneau_reglages || self.vue.is_none() { return None; }
        let t = apparait("formulaire", 220);
        let tous: BTreeSet<&str> = r.champs.iter().map(|c| c.nom.as_str()).collect();
        let faits: BTreeSet<&str> = r.champs.iter().filter(|c| { let v = r.valeur(c); !v.is_empty() && v != "Off" }).map(|c| c.nom.as_str()).collect();
        let texte = if r.valeurs.is_empty() { "Formulaire : cliquez dans un champ pour le remplir".to_string() } else { format!("Formulaire : {} champ{} rempli{} sur {}", faits.len(), if faits.len() > 1 { "s" } else { "" }, if faits.len() > 1 { "s" } else { "" }, tous.len()) };
        Some(div().absolute().left_0().right_0().bottom(px(18. - 8. * (1. - t))).flex().justify_center().child(
            div().id("formulaire").block_mouse_except_scroll().opacity(t).flex().items_center().gap(px(8.)).pl(px(12.)).pr(px(6.)).py(px(6.)).rounded(px(11.))
                .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg()
                .child(icone("i/modifier.svg", p.texte, 18.))
                .child(div().min_w_0().truncate().pr(px(4.)).child(texte))
                .when(!r.valeurs.is_empty(), |d| d
                    .child(bouton_texte("fm-effacer", if r.effacer { "Confirmer l'effacement" } else { "Effacer" }, p).when(r.effacer, |d| d.text_color(h(0xd9534f)))
                        .on_click(cx.listener(|this, _, window, cx| {
                            if !std::mem::replace(&mut this.reponses.effacer, true) { cx.notify(); return; }
                            this.fermer_saisie(true, window, cx);
                            this.reponses.effacer = false;
                            this.reponses.valeurs.clear();
                            if let Some(c) = this.courant.clone() { this.garder_reponses(&c, cx); }
                            this.redessiner_formulaire(cx);
                        })))
                    .child(bouton_texte("fm-copie", "Enregistrer une copie", p).on_click(cx.listener(|this, _, window, cx| this.enregistrer_copie(window, cx)))))
                .child(div().id("fm-fermer").size(px(22.)).flex_none().rounded(px(6.)).flex().items_center().justify_center().cursor_pointer()
                    .hover(move |s| s.bg(p.survol)).child(icone("i/croix.svg", p.texte, 14.))
                    .on_click(cx.listener(|this, _, _, cx| { this.reponses.masque = true; cx.notify(); }))),
        ).into_any_element())
    }
}

/// Choix d'une liste, deplies sous le champ.
struct ListeChamp { options: Vec<(String, String)>, valeur: String, p: Pal, moi: gpui::WeakEntity<Lecteur>, i: usize }
impl Render for ListeChamp {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let (p, i) = (self.p, self.i);
        let montre = self.options.iter().find(|o| o.0 == self.valeur).map_or(self.valeur.clone(), |o| o.1.clone());
        let mut menu = div().id("liste-champ").occlude().min_w(px(150.)).max_h(px(260.)).overflow_y_scroll().p(px(5.)).rounded(px(9.))
            .bg(p.contenu).border_1().border_color(p.bordure).shadow_lg().text_size(px(13.)).line_height(px(20.)).text_color(p.texte);
        for (k, (v, t)) in self.options.iter().enumerate() {
            let (v, moi, ici) = (v.clone(), self.moi.clone(), *v == self.valeur);
            menu = menu.child(div().id(("choix", k)).px(px(8.)).py(px(4.)).rounded(px(6.)).cursor_pointer().hover(move |s| s.bg(p.survol))
                .when(ici, |d| d.font_weight(FontWeight::SEMIBOLD)).child(if t.is_empty() { " ".to_string() } else { t.clone() })
                .on_click(move |_, window, cx| { let v = v.clone(); let _ = moi.update(cx, |this, cx| { this.repondre(i, v, cx); this.fermer_saisie(true, window, cx); }); }));
        }
        let _ = cx;
        let moi = self.moi.clone();
        div().relative().size_full().child(div().truncate().child(montre))
            // Toujours en entier dans la fenetre, meme pour un champ en bas de page.
            .child(div().absolute().top_full().left_0().child(gpui::deferred(gpui::anchored().snap_to_window_with_margin(px(10.)).child(div().pt(px(3.)).child(menu)
                .on_mouse_down_out(move |_, window, cx| { let _ = moi.update(cx, |this, cx| this.fermer_saisie(true, window, cx)); }))).with_priority(2)))
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn les_reponses_se_relisent() {
        let v: BTreeMap<String, String> = [("adresse.rue", "Secteur 4\nporte \\ 12"), ("nom", "Zoé")].map(|(a, b)| (a.into(), b.into())).into();
        assert_eq!(decoder(&coder(&v)), v);
    }
}
