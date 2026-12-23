// Bibliotheque partagee entre le visualiseur (GPUI) et la coquille (Win32), comme la
// barre laterale de Quiet : des dossiers suivis (depliables) et des fichiers ajoutes un a un.
// Inclus tel quel dans les deux avec include!().
// Fichier bibliotheque.txt, une entree par ligne :
//   D<TAB>chemin   dossier deplie      d<TAB>chemin   dossier replie      F<TAB>chemin   fichier

use std::path::{Path, PathBuf};

pub fn cle_nom(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().to_lowercase()).unwrap_or_default()
}

/// Livre transforme en PDF a l'ouverture (EPUB, CBZ) : son genre, tel qu'on l'affiche.
pub fn genre_livre(p: &Path) -> Option<&'static str> {
    let e = p.extension()?;
    ["EPUB", "CBZ"].into_iter().find(|g| e.eq_ignore_ascii_case(g))
}
/// Document que Yorg sait ouvrir.
pub fn est_document(p: &Path) -> bool {
    p.extension().is_some_and(|e| e.eq_ignore_ascii_case("pdf")) || genre_livre(p).is_some()
}

/// Les documents d'un dossier et de ses sous-dossiers (deux niveaux), tries par nom.
pub fn pdfs_du_dossier(d: &Path) -> Vec<PathBuf> {
    fn parcourir(d: &Path, profondeur: u32, sortie: &mut Vec<PathBuf>) {
        let Ok(it) = std::fs::read_dir(d) else { return };
        for e in it.flatten() {
            if sortie.len() >= 500 { return; }
            let p = e.path();
            let Ok(t) = e.file_type() else { continue };
            if t.is_dir() {
                if profondeur > 0 && !cle_nom(&p).starts_with('.') { parcourir(&p, profondeur - 1, sortie); }
            } else if est_document(&p) {
                sortie.push(p);
            }
        }
    }
    let mut v = Vec::new();
    parcourir(d, 2, &mut v);
    v.sort_by_key(|p| cle_nom(p));
    v
}

#[derive(Clone, Default)]
pub struct Dossier {
    pub chemin: PathBuf,
    pub ouvert: bool,
    pub fichiers: Vec<PathBuf>,
}

#[derive(Clone, Default)]
pub struct Bibliotheque {
    pub dossiers: Vec<Dossier>,
    pub fichiers: Vec<PathBuf>,
}

/// Une ligne affichee dans la barre laterale.
#[derive(Clone, PartialEq, Debug)]
pub enum Ligne {
    /// Dossier suivi (index dans `dossiers`).
    Dossier(usize),
    /// Fichier d'un dossier (index du dossier, chemin).
    DansDossier(usize, PathBuf),
    /// Fichier ajoute seul (index dans `fichiers`).
    Fichier(usize),
}

impl Bibliotheque {
    pub fn lire(donnees: &Path) -> Self {
        let mut b = Bibliotheque::default();
        match std::fs::read_to_string(donnees.join("bibliotheque.txt")) {
            Ok(t) => {
                for l in t.lines() {
                    let Some((k, c)) = l.split_once('\t') else { continue };
                    let p = PathBuf::from(c.trim());
                    match k {
                        "D" | "d" if p.is_dir() => b.dossiers.push(Dossier { chemin: p, ouvert: k == "D", fichiers: Vec::new() }),
                        "F" if p.is_file() => b.fichiers.push(p),
                        _ => {}
                    }
                }
            }
            // Premiere fois : la bibliotheque reprend les fichiers recents.
            Err(_) => {
                for l in std::fs::read_to_string(donnees.join("recents.txt")).unwrap_or_default().lines() {
                    let p = PathBuf::from(l.trim());
                    if p.is_file() && !b.fichiers.contains(&p) { b.fichiers.push(p); }
                }
                b.ecrire(donnees);
            }
        }
        b.trier();
        b.actualiser();
        b
    }

    pub fn ecrire(&self, donnees: &Path) {
        let mut t = String::new();
        for d in &self.dossiers {
            t += &format!("{}\t{}\n", if d.ouvert { "D" } else { "d" }, d.chemin.display());
        }
        for f in &self.fichiers {
            t += &format!("F\t{}\n", f.display());
        }
        let _ = std::fs::write(donnees.join("bibliotheque.txt"), t);
    }

    fn trier(&mut self) {
        self.dossiers.sort_by_key(|d| cle_nom(&d.chemin));
        self.fichiers.sort_by_key(|f| cle_nom(f));
    }

    /// Relit le contenu des dossiers suivis (fichiers ajoutes ou supprimes entre-temps).
    pub fn actualiser(&mut self) {
        for d in &mut self.dossiers {
            d.fichiers = pdfs_du_dossier(&d.chemin);
        }
        self.fichiers.retain(|f| f.is_file());
    }

    /// Le fichier est-il deja dans la bibliotheque (seul ou dans un dossier suivi) ?
    pub fn contient(&self, p: &Path) -> bool {
        self.fichiers.iter().any(|f| f == p) || self.dossiers.iter().any(|d| d.fichiers.iter().any(|f| f == p))
    }

    pub fn ajouter_fichier(&mut self, p: &Path) -> bool {
        if !p.is_file() || self.contient(p) { return false; }
        self.fichiers.push(p.to_path_buf());
        self.trier();
        true
    }

    pub fn ajouter_dossier(&mut self, p: &Path) -> bool {
        if !p.is_dir() || self.dossiers.iter().any(|d| d.chemin == p) { return false; }
        let fichiers = pdfs_du_dossier(p);
        // Les fichiers deja ajoutes seuls et qui sont dans ce dossier y sont ranges.
        self.fichiers.retain(|f| !fichiers.contains(f));
        self.dossiers.push(Dossier { chemin: p.to_path_buf(), ouvert: true, fichiers });
        self.trier();
        true
    }

    pub fn nombre_fichiers(&self) -> usize {
        self.fichiers.len() + self.dossiers.iter().map(|d| d.fichiers.len()).sum::<usize>()
    }

    pub fn est_vide(&self) -> bool {
        self.dossiers.is_empty() && self.fichiers.is_empty()
    }

    /// Lignes de la barre laterale : dossiers (avec leur contenu s'ils sont deplies),
    /// puis les fichiers ajoutes seuls.
    pub fn lignes(&self) -> Vec<Ligne> {
        let mut v = Vec::new();
        for (i, d) in self.dossiers.iter().enumerate() {
            v.push(Ligne::Dossier(i));
            if d.ouvert {
                for f in &d.fichiers { v.push(Ligne::DansDossier(i, f.clone())); }
            }
        }
        for i in 0..self.fichiers.len() { v.push(Ligne::Fichier(i)); }
        v
    }

    /// Chemin du fichier d'une ligne (None pour un dossier).
    pub fn chemin_ligne(&self, l: &Ligne) -> Option<PathBuf> {
        match l {
            Ligne::Dossier(_) => None,
            Ligne::DansDossier(_, p) => Some(p.clone()),
            Ligne::Fichier(i) => self.fichiers.get(*i).cloned(),
        }
    }
}

/// Nom affiche d'un dossier ou d'un fichier.
pub fn nom_affiche(p: &Path) -> String {
    p.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| p.display().to_string())
}
/// Cle courte et stable d'un fichier (FNV-1a 64 bits du chemin en minuscules), pour
/// nommer sa couverture et ses surlignages.
pub fn cle_fichier(p: &Path) -> String {
    let mut h: u64 = 0xcbf29ce484222325;
    for b in p.to_string_lossy().to_lowercase().bytes() {
        h ^= b as u64;
        h = h.wrapping_mul(0x100000001b3);
    }
    format!("{h:016x}")
}