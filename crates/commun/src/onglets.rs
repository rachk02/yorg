//! Onglets du lecteur : ordre, voisins, fermeture et documents gardés prêts.
//!
//! Un onglet inactif ne coûte presque rien : on garde son chemin, et la vue de quelques
//! onglets récents seulement (sans leurs images). Les autres se rouvrent depuis le disque
//! à la page où on les avait laissés.

use std::path::{Path, PathBuf};

/// Vues gardées prêtes en plus du document affiché, et leur poids total au plus (octets).
pub const VUES_GARDEES: usize = 2;
pub const POIDS_GARDE: u64 = 24 << 20;

pub struct Onglet<V> {
    pub chemin: PathBuf,
    vue: Option<V>,
    poids: u64,
    vu: u64,
}

pub struct Onglets<V> {
    liste: Vec<Onglet<V>>,
    horloge: u64,
}

impl<V> Default for Onglets<V> {
    fn default() -> Self {
        Self { liste: Vec::new(), horloge: 0 }
    }
}

/// Windows ne distingue pas les majuscules dans un chemin.
pub fn meme_fichier(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_lowercase() == b.to_string_lossy().to_lowercase()
}

impl<V> Onglets<V> {
    pub fn liste(&self) -> &[Onglet<V>] {
        &self.liste
    }

    pub fn position(&self, chemin: &Path) -> Option<usize> {
        self.liste.iter().position(|o| meme_fichier(&o.chemin, chemin))
    }

    /// Onglet de ce fichier : celui qui existe déjà, sinon un nouveau à la fin.
    pub fn ouvrir(&mut self, chemin: &Path) -> usize {
        self.position(chemin).unwrap_or_else(|| {
            self.liste.push(Onglet { chemin: chemin.to_path_buf(), vue: None, poids: 0, vu: 0 });
            self.liste.len() - 1
        })
    }

    /// Reprend la vue gardée de cet onglet, s'il y en a une.
    pub fn prendre(&mut self, chemin: &Path) -> Option<V> {
        let i = self.position(chemin)?;
        self.liste[i].vue.take()
    }

    /// Garde la vue d'un onglet qu'on quitte. Renvoie les vues à libérer : les plus
    /// anciennes au-delà des limites, ou celle-ci si l'onglet n'existe plus.
    pub fn garer(&mut self, chemin: &Path, vue: V, poids: u64) -> Vec<V> {
        let Some(i) = self.position(chemin) else { return vec![vue] };
        self.horloge += 1;
        let o = &mut self.liste[i];
        let mut a_liberer: Vec<V> = o.vue.replace(vue).into_iter().collect();
        o.poids = poids;
        o.vu = self.horloge;
        loop {
            let gardees = self.liste.iter().filter(|o| o.vue.is_some());
            let (n, total) = gardees.fold((0, 0u64), |(n, t), o| (n + 1, t.saturating_add(o.poids)));
            if n <= VUES_GARDEES && total <= POIDS_GARDE {
                return a_liberer;
            }
            let ancien = self.liste.iter_mut().filter(|o| o.vue.is_some()).min_by_key(|o| o.vu);
            a_liberer.extend(ancien.and_then(|o| o.vue.take()));
        }
    }

    /// Ferme un onglet : sa vue gardée, et l'onglet à afficher ensuite (celui de droite,
    /// sinon celui de gauche).
    pub fn fermer(&mut self, chemin: &Path) -> Option<(Option<V>, Option<PathBuf>)> {
        let i = self.position(chemin)?;
        let o = self.liste.remove(i);
        let suivant = self.liste.get(i).or(self.liste.last()).map(|o| o.chemin.clone());
        Some((o.vue, suivant))
    }

    /// Onglet suivant (`sens` = 1) ou précédent (-1), en boucle.
    pub fn voisin(&self, chemin: &Path, sens: isize) -> Option<PathBuf> {
        let i = self.position(chemin)? as isize;
        let k = (i + sens).rem_euclid(self.liste.len() as isize) as usize;
        Some(self.liste[k].chemin.clone())
    }

    /// Glisser-déposer : l'onglet `de` prend la place `vers`.
    pub fn deplacer(&mut self, de: usize, vers: usize) {
        if de < self.liste.len() && vers < self.liste.len() {
            let o = self.liste.remove(de);
            self.liste.insert(vers, o);
        }
    }

    /// Ferme tout et rend les vues à libérer.
    pub fn vider(&mut self) -> Vec<V> {
        std::mem::take(&mut self.liste).into_iter().filter_map(|o| o.vue).collect()
    }

    /// Titres affichés : le nom sans extension, suivi du dossier si deux onglets ont le même.
    pub fn titres(&self) -> Vec<String> {
        let nom = |p: &Path| p.file_stem().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let noms: Vec<String> = self.liste.iter().map(|o| nom(&o.chemin)).collect();
        self.liste.iter().zip(&noms).map(|(o, n)| {
            let double = noms.iter().filter(|m| m.to_lowercase() == n.to_lowercase()).count() > 1;
            match o.chemin.parent().and_then(|d| d.file_name()) {
                Some(d) if double => format!("{n} ({})", d.to_string_lossy()),
                _ => n.clone(),
            }
        }).collect()
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    fn trois() -> Onglets<u8> {
        let mut o = Onglets::default();
        for c in ["C:/été/reçu n° 1.pdf", "C:/été/œuvre à lire.pdf", "C:/été/coût 10 €.pdf"] {
            o.ouvrir(Path::new(c));
        }
        o
    }
    fn chemins(o: &Onglets<u8>) -> Vec<String> {
        o.liste().iter().map(|o| o.chemin.to_string_lossy().into_owned()).collect()
    }

    #[test]
    fn un_fichier_n_a_qu_un_onglet() {
        let mut o = trois();
        assert_eq!(o.ouvrir(Path::new("c:/ÉTÉ/Reçu N° 1.PDF")), 0);
        assert_eq!(o.liste().len(), 3);
    }

    #[test]
    fn fermer_affiche_le_voisin() {
        let mut o = trois();
        let milieu = o.fermer(Path::new("C:/été/œuvre à lire.pdf")).unwrap().1;
        assert_eq!(milieu, Some("C:/été/coût 10 €.pdf".into()));
        let dernier = o.fermer(Path::new("C:/été/coût 10 €.pdf")).unwrap().1;
        assert_eq!(dernier, Some("C:/été/reçu n° 1.pdf".into()));
        assert_eq!(o.fermer(Path::new("C:/été/reçu n° 1.pdf")).unwrap().1, None);
        assert!(o.fermer(Path::new("C:/absent.pdf")).is_none());
    }

    #[test]
    fn suivant_et_precedent_en_boucle() {
        let o = trois();
        let premier = Path::new("C:/été/reçu n° 1.pdf");
        assert_eq!(o.voisin(premier, -1), Some("C:/été/coût 10 €.pdf".into()));
        assert_eq!(o.voisin(premier, 1), Some("C:/été/œuvre à lire.pdf".into()));
    }

    #[test]
    fn deplacer_garde_tous_les_onglets() {
        let mut o = trois();
        o.deplacer(0, 2);
        assert_eq!(chemins(&o), ["C:/été/œuvre à lire.pdf", "C:/été/coût 10 €.pdf", "C:/été/reçu n° 1.pdf"]);
        o.deplacer(9, 0);
        assert_eq!(o.liste().len(), 3);
    }

    #[test]
    fn les_vues_gardees_sont_limitees() {
        let mut o = trois();
        let c: Vec<PathBuf> = o.liste().iter().map(|o| o.chemin.clone()).collect();
        assert!(o.garer(&c[0], 1, 10).is_empty());
        assert!(o.garer(&c[1], 2, 10).is_empty());
        // Une vue de trop : la plus ancienne part.
        assert_eq!(o.garer(&c[2], 3, 10), [1]);
        assert_eq!(o.prendre(&c[0]), None);
        assert_eq!(o.prendre(&c[2]), Some(3));
        // Un document trop lourd n'est pas gardé, un onglet fermé non plus.
        assert_eq!(o.garer(&c[2], 4, POIDS_GARDE + 1), [2, 4]);
        assert_eq!(o.garer(Path::new("C:/absent.pdf"), 5, 1), [5]);
    }

    #[test]
    fn deux_fichiers_du_meme_nom_montrent_leur_dossier() {
        let mut o: Onglets<u8> = Onglets::default();
        for c in ["C:/février/Facture.pdf", "C:/août/facture.pdf", "C:/août/Reçu.pdf"] {
            o.ouvrir(Path::new(c));
        }
        assert_eq!(o.titres(), ["Facture (février)", "facture (août)", "Reçu"]);
    }
}
