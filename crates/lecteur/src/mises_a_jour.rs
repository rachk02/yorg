//! Mises a jour vues par le lecteur : la page des parametres et le petit message de la barre
//! laterale. Le travail est fait par `Yorg.exe --maj` ; ici on lit seulement ou il en est.

use super::*;
use gpui::AnyElement;
use yorg_commun::maj::{self, Choix, Etat, Phase, Version};

/// Rang de la page dans `RUBRIQUES`.
pub const RUBRIQUE: usize = 6;

#[derive(Default)]
pub struct Suivi {
    etat: Etat,
    choix: Choix,
    nouveau: Option<Version>,
    notes: Option<(Version, String)>,
    lu: bool,
}

fn programme() -> Option<PathBuf> { Some(std::env::current_exe().ok()?.parent()?.join("Yorg.exe")).filter(|p| p.is_file()) }
fn installee() -> bool { programme().is_some_and(|p| maj::installee(&p)) }
fn demander(quoi: &str) -> bool { programme().is_some_and(|p| std::process::Command::new(p).args(["--maj", quoi]).spawn().is_ok()) }

fn il_y_a(quand: u64) -> String {
    let s = maj::maintenant().saturating_sub(quand);
    match s {
        0..=59 => "à l'instant".into(),
        60..=3599 => format!("il y a {} min", s / 60),
        3600..=86399 => format!("il y a {} h", s / 3600),
        _ => format!("il y a {} jour{}", s / 86400, if s >= 172800 { "s" } else { "" }),
    }
}
fn taille(o: u64) -> String { format!("{:.1} Mo", o as f64 / 1048576.).replace('.', ",") }
/// Une ligne de Markdown simple, sans ses marques.
fn sans_marques(t: &str) -> String { t.replace("**", "").replace('`', "") }

impl Lecteur {
    pub fn relire_maj(&mut self, cx: &mut Context<Self>) {
        let d = dossier_donnees();
        let etat = Etat::lire(&d);
        let (choix, nouveau) = (Choix::lire(&d), maj::nouveau(&d));
        let s = &mut self.maj;
        if s.lu && s.etat == etat && s.choix == choix && s.nouveau == nouveau { return; }
        let v = etat.version.unwrap_or(Version::courante());
        s.notes = fs::read_to_string(maj::fichier_notes(&d, v)).ok().map(|t| (v, t));
        (s.etat, s.choix, s.nouveau, s.lu) = (etat, choix, nouveau, true);
        cx.notify();
    }
    /// Relit l'etat de temps en temps ; plus souvent quand la page est ouverte.
    pub fn suivre_maj(cx: &mut Context<Self>) {
        cx.spawn(async move |this, cx| {
            let mut attente = 1;
            loop {
                cx.background_executor().timer(Duration::from_millis(attente)).await;
                let Ok(n) = this.update(cx, |this, cx| {
                    // Fenetre voilee : rien a montrer.
                    if VEILLE_PID.load(Ordering::Relaxed) != 0 && !PRINCIPALE_VISIBLE.load(Ordering::Relaxed) { return 2000; }
                    this.relire_maj(cx);
                    if this.panneau_reglages && this.rubrique == RUBRIQUE { 400 } else { 8000 }
                }) else { return };
                attente = n;
            }
        }).detach();
    }
    /// Un reglage des mises a jour vient de changer : on cherche tout de suite si c'est voulu.
    pub fn maj_reglee(&mut self, cx: &mut Context<Self>) {
        if matches!(self.reglages.maj, maj::AUTOMATIQUE | maj::PREVENIR) { self.verifier_maj(cx); }
    }
    fn verifier_maj(&mut self, cx: &mut Context<Self>) {
        if self.maj.etat.en_cours() || !maj::actives() || !demander("verifier") { return; }
        (self.maj.etat.phase, self.maj.etat.essai) = (Phase::Recherche, maj::maintenant());
        cx.notify();
    }
    fn repondre_maj(&mut self, f: impl FnOnce(&mut Choix), cx: &mut Context<Self>) {
        f(&mut self.maj.choix);
        self.maj.choix.ecrire(&dossier_donnees());
        cx.notify();
    }
    fn telecharger_maj(&mut self, cx: &mut Context<Self>) {
        let Some(v) = self.maj.etat.version else { return };
        if !installee() { return ouvrir_externe(&format!("https://github.com/rachk02/yorg/releases/tag/v{v}")); }
        self.repondre_maj(|c| { c.installer = Some(v); c.plus_tard = None; }, cx);
        if self.maj.etat.tentatives >= maj::TENTATIVES_MAX {
            self.maj.etat.tentatives = 0;
            self.maj.etat.ecrire(&dossier_donnees());
        }
        if demander("installer") { (self.maj.etat.phase, self.maj.etat.part, self.maj.etat.essai) = (Phase::Telechargement, 0, maj::maintenant()); }
    }
    /// Ferme Yorg pour installer tout de suite ; il revient avec les memes onglets.
    fn redemarrer_maj(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        if self.rangement_retient(cx) { return; }
        if self.impression.is_some() { return self.avertir("Une impression est en cours : attendez qu'elle finisse.", None, cx); }
        let v = self.maj.etat.version;
        self.repondre_maj(|c| { c.installer = v; c.relancer = true; }, cx);
        // Le document lu d'abord, puis tous les onglets dans l'ordre.
        let liste: Vec<String> = self.courant.iter().cloned().chain(self.onglets.liste().iter().map(|o| o.chemin.clone())).map(|c| c.display().to_string()).collect();
        maj::poser(&maj::dossier(&dossier_donnees()).join("onglets.txt"), liste.join("\n").as_bytes());
        self.ecrire_fenetre(window, 0);
        cx.quit();
    }
    /// Onglets d'avant une mise a jour : le premier est celui qu'on lisait.
    pub fn rouvrir_onglets(&mut self, chemins: Vec<PathBuf>, window: &mut Window, cx: &mut Context<Self>) {
        let Some(lu) = chemins.first().cloned() else { return };
        for c in chemins.iter().skip(1) { self.onglets.ouvrir(c); }
        self.ouvrir_chemin(lu, window, cx);
    }
    pub fn ouvrir_maj(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.rubrique = RUBRIQUE;
        self.ouvrir_reglages(window, cx);
        if self.maj.nouveau.take().is_some() { maj::nouveautes_vues(&dossier_donnees()); }
    }

    /// Message discret en bas de la barre laterale.
    pub fn pastille_maj(&self, p: Pal, cx: &mut Context<Self>) -> Option<AnyElement> {
        let s = &self.maj;
        let texte = maj::message(&s.etat, self.reglages.maj, &s.choix, s.nouveau)?;
        Some(div().flex_none().px(px(8.)).pb(px(8.)).pt(px(4.)).opacity(apparait("pastille-maj", 240)).child(
            div().id("pastille-maj").h(px(32.)).px(px(8.)).flex().items_center().gap(px(8.)).rounded(px(8.)).cursor_pointer().bg(p.accent.opacity(0.1)).hover(move |s| s.bg(p.accent.opacity(0.17)))
                .child(icone("i/maj.svg", p.accent, 18.)).child(div().flex_1().min_w_0().truncate().text_color(p.texte).child(texte))
                .on_click(cx.listener(|this, _, window, cx| this.ouvrir_maj(window, cx)))).into_any_element())
    }

    pub fn page_maj(&self, p: Pal, cx: &mut Context<Self>) -> AnyElement {
        let (s, r) = (&self.maj, self.reglages);
        let e = &s.etat;
        let page = div().flex().flex_col();
        let nom: &'static str = concat!("Yorg ", env!("CARGO_PKG_VERSION"));
        if !maj::actives() {
            return page.child(div().h(px(18.))).child(Self::carte(p).child(Self::ligne(nom, "Les mises à jour ne sont pas encore ouvertes dans cette version.", div(), p))).into_any_element();
        }
        let prete = maj::a_installer(e, r.maj, r.canal == 1, &s.choix);
        let v = e.version.map(|v| v.to_string()).unwrap_or_default();
        let verifie = if e.verifie == 0 { "Pas encore vérifié".to_string() } else { format!("À jour, vérifié {}", il_y_a(e.verifie)) };
        let verifier = |cx: &mut Context<Self>| bouton_texte("maj-verifier", "Vérifier maintenant", p).on_click(cx.listener(|this, _, _, cx| this.verifier_maj(cx)));
        let plus_tard = |cx: &mut Context<Self>| bouton_texte("maj-plus-tard", "Plus tard", p).on_click(cx.listener(|this, _, _, cx| { let v = this.maj.etat.version; this.repondre_maj(|c| c.plus_tard = v, cx); }));
        let plein = |id: &'static str, t: &'static str| div().id(id).flex_none().h(px(28.)).px(px(12.)).flex().items_center().rounded(px(7.)).bg(p.texte).text_color(p.contenu).text_size(px(12.)).font_weight(FontWeight::MEDIUM)
            .cursor_pointer().hover(|s| s.opacity(0.88)).child(t);
        let deux = |a: AnyElement, b: AnyElement| div().flex().gap(px(6.)).child(a).child(b).into_any_element();
        let ici = installee();
        let (texte, action): (String, AnyElement) = match e.phase {
            Phase::Recherche if e.en_cours() => ("Recherche d'une nouvelle version…".into(), div().into_any_element()),
            Phase::Telechargement if e.en_cours() => (format!("Téléchargement de la {v} : {} %. Vous pouvez continuer à lire.", e.part), div().into_any_element()),
            Phase::Prete if e.tentatives >= maj::TENTATIVES_MAX => (format!("La {v} n'a pas pu s'installer. Votre version actuelle n'a pas changé."), plein("maj-refaire", "Réessayer").on_click(cx.listener(|this, _, _, cx| this.telecharger_maj(cx))).into_any_element()),
            Phase::Prete => (if prete.is_some() { format!("La {v} est prête : elle s'installera quand vous fermerez Yorg.") } else { format!("La {v} est prête.") },
                plein("maj-redemarrer", "Redémarrer maintenant").on_click(cx.listener(|this, _, window, cx| this.redemarrer_maj(window, cx))).into_any_element()),
            _ if e.version.is_some() => {
                let taille = if e.taille > 0 { format!(" ({})", taille(e.taille)) } else { String::new() };
                let suite = if !e.erreur.is_empty() { format!(" {}", e.erreur) } else if !ici { " Cette copie portable se remplace à la main.".into() } else if r.maj == maj::AUTOMATIQUE { " Connexion au forfait : le téléchargement attend votre accord.".into() } else { String::new() };
                let b = plein("maj-installer", if ici { "Télécharger" } else { "Voir la page" }).on_click(cx.listener(|this, _, _, cx| this.telecharger_maj(cx))).into_any_element();
                (format!("La version {v} est disponible{taille}.{suite}"), if s.choix.plus_tard == e.version { b } else { deux(plus_tard(cx).into_any_element(), b) })
            }
            _ if !e.erreur.is_empty() => (e.erreur.clone(), verifier(cx).into_any_element()),
            _ => (verifie, verifier(cx).into_any_element()),
        };
        let mut etat = Self::carte(p).child(Self::ligne(nom, texte, action, p));
        if e.phase == Phase::Telechargement && e.en_cours() {
            etat = etat.child(div().h(px(3.)).w_full().bg(p.survol).child(div().h_full().w(gpui::relative(anime("maj-part", e.part as f32 / 100., 300))).bg(p.accent)));
        }
        let quand = match r.maj {
            maj::AUTOMATIQUE if ici => "Yorg télécharge la nouvelle version, puis l'installe quand vous le fermez.",
            maj::AUTOMATIQUE => "Cette copie portable ne se remplace pas seule : Yorg vous préviendra.",
            maj::PREVENIR => "Un petit message apparaît en bas de la barre latérale.",
            maj::JAMAIS => "Yorg ne se connecte pas. Vous pouvez vérifier vous-même.",
            _ => "À vous de choisir : tant que rien n'est choisi, Yorg ne cherche pas.",
        };
        let canal = if r.canal == 1 { "Les nouveautés plus tôt, avec parfois des défauts." } else { "Seulement les versions finies et testées." };
        let reglages = Self::carte(p)
            .child(Self::ligne("Quand une version sort", quand, self.segments("maj-mode", vec!["Installer", "Me prévenir", "Ne rien faire"], r.maj.wrapping_sub(1), |r, i| r.maj = i + 1, p, cx), p))
            .child(Self::ligne("Versions", canal, self.segments("maj-canal", vec!["Stables", "Bêta"], r.canal, |r, i| r.canal = i, p, cx), p));
        let mut page = page.child(Self::titre_section("Version", p)).child(etat).child(Self::titre_section("Réglages", p)).child(reglages)
            .child(div().pt(px(10.)).px(px(2.)).text_size(px(12.)).text_color(p.texte_doux)
                .child("Yorg demande à GitHub, une fois par jour au plus, s'il existe une nouvelle version. Vos documents et vos notes ne sont jamais envoyés. Chaque version est vérifiée avec une signature avant d'être installée."));
        if let Some((v, t)) = &s.notes {
            let mut liste = Self::carte(p).px(px(16.)).py(px(12.)).gap(px(7.));
            for l in t.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with("## ")) {
                liste = liste.child(match (l.strip_prefix("- "), l.strip_prefix("### ")) {
                    (Some(x), _) => div().flex().gap(px(9.)).child(div().flex_none().mt(px(8.)).size(px(4.)).rounded_full().bg(p.texte_pale)).child(div().flex_1().min_w_0().child(sans_marques(x))),
                    (_, Some(x)) => div().pt(px(6.)).font_weight(FontWeight::MEDIUM).child(sans_marques(x)),
                    _ => div().child(sans_marques(l)),
                });
            }
            page = page.child(div().pt(px(22.)).pb(px(8.)).px(px(2.)).text_size(px(12.)).font_weight(FontWeight::MEDIUM).text_color(p.texte_doux).child(format!("Nouveautés de la {v}")))
                .child(liste.text_size(px(13.)).line_height(px(20.)).text_color(p.texte));
        }
        page.into_any_element()
    }
}
