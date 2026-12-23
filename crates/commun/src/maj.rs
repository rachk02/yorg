//! Mises a jour, partie sans reseau : numeros de version, canaux, avis signe, et l'etat que
//! `Yorg.exe --maj` ecrit pour l'accueil et le lecteur. Regles : docs/mises-a-jour.md.

use std::{collections::BTreeMap, fmt, fs, path::{Path, PathBuf}};

/// Cles publiques acceptees, une par ligne (P-256, X et Y en base64). Sans cle, les mises a
/// jour sont eteintes. YORG_ESSAI_CLE ne sert qu'aux essais, au moment de compiler.
const CLES: &str = match option_env!("YORG_ESSAI_CLE") { Some(c) => c, None => include_str!("../../../packaging/cle-publique.txt") };
/// Plus gros installateur accepte.
pub const TAILLE_MAX: u64 = 200 << 20;
/// Installations essayees avant d'abandonner une version.
pub const TENTATIVES_MAX: u32 = 3;
pub const JOUR: u64 = 86400;

pub fn cles() -> Vec<Vec<u8>> {
    CLES.lines().map(str::trim).filter(|l| !l.is_empty() && !l.starts_with('#')).filter_map(base64).filter(|c| c.len() == 64).collect()
}
/// Yorg connait au moins une cle : il peut verifier une mise a jour.
pub fn actives() -> bool { !cles().is_empty() }

pub fn base64(t: &str) -> Option<Vec<u8>> {
    let (mut v, mut n, mut bits) = (Vec::new(), 0u32, 0);
    for c in t.trim().trim_end_matches('=').bytes() {
        let x = match c { b'A'..=b'Z' => c - b'A', b'a'..=b'z' => c - b'a' + 26, b'0'..=b'9' => c - b'0' + 52, b'+' => 62, b'/' => 63, _ => return None };
        n = n << 6 | x as u32;
        bits += 6;
        if bits >= 8 { bits -= 8; v.push((n >> bits) as u8); n &= (1 << bits) - 1; }
    }
    Some(v)
}

// ---------- Versions ----------

#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub enum Etape { Beta(u32), Candidate(u32), Definitive }
/// 0.MINEUR.CORRECTIF, avec son etape : beta < candidate < definitive.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Debug)]
pub struct Version { pub mineur: u32, pub correctif: u32, pub etape: Etape }

impl Version {
    pub fn lire(t: &str) -> Option<Self> {
        let nombre = |t: &str| (!t.is_empty() && t.len() < 6 && t.bytes().all(|c| c.is_ascii_digit())).then(|| t.parse::<u32>().ok()).flatten();
        let (base, pre) = match t.split_once('-') { Some((b, p)) => (b, Some(p)), None => (t, None) };
        let mut n = base.split('.');
        if n.next()? != "0" { return None; }
        let (mineur, correctif) = (nombre(n.next()?)?, nombre(n.next()?)?);
        if n.next().is_some() || mineur > 9 { return None; }
        let etape = match pre.map(|p| p.split_once('.')) {
            None => Etape::Definitive,
            Some(Some(("beta", k))) => Etape::Beta(nombre(k)?),
            Some(Some(("rc", k))) => Etape::Candidate(nombre(k)?),
            _ => return None,
        };
        Some(Self { mineur, correctif, etape })
    }
    pub fn courante() -> Self { Self::lire(crate::VERSION).unwrap_or(Self { mineur: 0, correctif: 0, etape: Etape::Beta(0) }) }
    pub fn stable(&self) -> bool { self.etape == Etape::Definitive }
}
impl fmt::Display for Version {
    fn fmt(&self, f: &mut fmt::Formatter) -> fmt::Result {
        write!(f, "0.{}.{}", self.mineur, self.correctif)?;
        match self.etape { Etape::Beta(n) => write!(f, "-beta.{n}"), Etape::Candidate(n) => write!(f, "-rc.{n}"), Etape::Definitive => Ok(()) }
    }
}

/// La plus recente version permise par le canal, si elle est plus recente que `actuelle`.
pub fn meilleure(versions: &[Version], beta: bool, actuelle: Version) -> Option<Version> {
    versions.iter().copied().filter(|v| *v > actuelle && (beta || v.stable())).max()
}

/// Versions signees de la liste donnee par GitHub : celles qui ont un fichier
/// « yorg-X-maj.sig ». Dans du JSON, un texte ne peut pas imiter `"name":"` (ses guillemets
/// y sont precedes d'une barre), et rien n'est cru sans la signature.
pub fn versions_signees(json: &str) -> Vec<Version> {
    json.split("\"name\":").skip(1).filter_map(|t| Version::lire(t.trim_start().strip_prefix("\"yorg-")?.split_once('"')?.0.strip_suffix("-maj.sig")?)).collect()
}

// ---------- Avis signe ----------

/// Ce que la signature protege : version, fichier, taille et empreintes.
#[derive(Clone, PartialEq, Debug)]
pub struct Avis { pub version: Version, pub fichier: String, pub taille: u64, pub sha256: String, pub notes: String }

pub fn nom_installateur(v: Version) -> String { format!("yorg-{v}-windows-x64-setup.exe") }

impl Avis {
    pub fn lire(t: &str) -> Option<Self> {
        let mut l = t.lines();
        if l.next()?.trim() != "yorg-maj 1" { return None; }
        let m: BTreeMap<&str, &str> = l.filter_map(|l| l.split_once('=')).map(|(a, b)| (a.trim(), b.trim())).collect();
        let empreinte = |c: &str| m.get(c).filter(|h| h.len() == 64 && h.bytes().all(|c| c.is_ascii_hexdigit())).map(|h| h.to_ascii_lowercase());
        let version = Version::lire(m.get("version")?)?;
        let a = Self { version, fichier: m.get("fichier")?.to_string(), taille: m.get("taille")?.parse().ok()?, sha256: empreinte("sha256")?, notes: empreinte("notes")? };
        // Le nom est impose : un avis ne peut pas viser un autre fichier ni un autre dossier.
        (a.fichier == nom_installateur(version) && a.taille > 0 && a.taille <= TAILLE_MAX).then_some(a)
    }
}

// ---------- Etat ----------

#[derive(Clone, Copy, PartialEq, Debug, Default)]
pub enum Phase { #[default] Rien, Recherche, Disponible, Telechargement, Prete, Erreur }
const PHASES: [(&str, Phase); 6] = [("rien", Phase::Rien), ("recherche", Phase::Recherche), ("disponible", Phase::Disponible), ("telechargement", Phase::Telechargement), ("prete", Phase::Prete), ("erreur", Phase::Erreur)];

#[derive(Clone, PartialEq, Debug, Default)]
pub struct Etat {
    pub phase: Phase,
    pub version: Option<Version>,
    pub taille: u64,
    /// Part telechargee, de 0 a 100.
    pub part: u8,
    pub erreur: String,
    /// Derniere verification reussie, et dernier essai (secondes depuis 1970).
    pub verifie: u64,
    pub essai: u64,
    pub tentatives: u32,
}

pub fn dossier(donnees: &Path) -> PathBuf { donnees.join("maj") }
pub fn fichier_etat(donnees: &Path) -> PathBuf { dossier(donnees).join("etat.txt") }
pub fn fichier_notes(donnees: &Path, v: Version) -> PathBuf { dossier(donnees).join(format!("notes-{v}.md")) }
pub fn maintenant() -> u64 { std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0) }

fn lire_table(f: &Path) -> BTreeMap<String, String> {
    fs::read_to_string(f).unwrap_or_default().lines().filter_map(|l| l.split_once('=')).map(|(a, b)| (a.to_string(), b.trim().to_string())).collect()
}
/// Ecrit d'un coup : un autre programme ne lit jamais un fichier a moitie fait.
pub fn poser(f: &Path, octets: &[u8]) -> bool {
    if let Some(d) = f.parent() { let _ = fs::create_dir_all(d); }
    let provisoire = f.with_extension("ecriture");
    fs::write(&provisoire, octets).is_ok() && fs::rename(&provisoire, f).is_ok()
}

impl Etat {
    pub fn lire(donnees: &Path) -> Self {
        let m = lire_table(&fichier_etat(donnees));
        let n = |c: &str| m.get(c).and_then(|v| v.parse::<u64>().ok()).unwrap_or(0);
        let mut e = Self {
            phase: m.get("phase").and_then(|p| PHASES.iter().find(|x| x.0 == p)).map_or(Phase::Rien, |x| x.1),
            version: m.get("version").and_then(|v| Version::lire(v)), taille: n("taille"), part: n("part").min(100) as u8,
            erreur: m.get("erreur").cloned().unwrap_or_default(), verifie: n("verifie"), essai: n("essai"), tentatives: n("tentatives") as u32,
        };
        // Une version deja installee (ou plus ancienne) n'est plus une mise a jour.
        if e.version.is_some_and(|v| v <= Version::courante()) { e = Self { verifie: e.verifie, essai: e.essai, ..Self::default() }; }
        e
    }
    pub fn ecrire(&self, donnees: &Path) -> bool {
        let phase = PHASES.iter().find(|x| x.1 == self.phase).map_or("rien", |x| x.0);
        let version = self.version.map(|v| v.to_string()).unwrap_or_default();
        poser(&fichier_etat(donnees), format!("phase={phase}\nversion={version}\ntaille={}\npart={}\nerreur={}\nverifie={}\nessai={}\ntentatives={}\n",
            self.taille, self.part, self.erreur.replace(['\r', '\n'], " "), self.verifie, self.essai, self.tentatives).as_bytes())
    }
    /// Un travail annonce mais arrete en route (PC eteint) n'est plus en cours.
    pub fn en_cours(&self) -> bool { matches!(self.phase, Phase::Recherche | Phase::Telechargement) && maintenant().saturating_sub(self.essai) < 1800 }
}

/// Reglage « Quand une version sort » (`Reglages::maj`).
pub const PAS_CHOISI: usize = 0;
pub const AUTOMATIQUE: usize = 1;
pub const PREVENIR: usize = 2;
pub const JAMAIS: usize = 3;

/// Ce que l'utilisateur a repondu : version reportee, version acceptee, relance demandee.
#[derive(Clone, PartialEq, Debug, Default)]
pub struct Choix { pub plus_tard: Option<Version>, pub installer: Option<Version>, pub relancer: bool }
impl Choix {
    pub fn lire(donnees: &Path) -> Self {
        let m = lire_table(&dossier(donnees).join("choix.txt"));
        let v = |c: &str| m.get(c).and_then(|v| Version::lire(v));
        Self { plus_tard: v("plus_tard"), installer: v("installer"), relancer: m.get("relancer").is_some_and(|v| v == "1") }
    }
    pub fn ecrire(&self, donnees: &Path) -> bool {
        let v = |v: Option<Version>| v.map(|v| v.to_string()).unwrap_or_default();
        poser(&dossier(donnees).join("choix.txt"), format!("plus_tard={}\ninstaller={}\nrelancer={}\n", v(self.plus_tard), v(self.installer), self.relancer as u8).as_bytes())
    }
}

/// Faut-il chercher maintenant, sans que personne ne l'ait demande ?
pub fn est_l_heure(e: &Etat, mode: usize, maintenant: u64) -> bool {
    let attente = if e.essai > e.verifie { 4 * 3600 } else { JOUR };
    // Une horloge revenue en arriere ne bloque pas les verifications.
    matches!(mode, AUTOMATIQUE | PREVENIR) && !e.en_cours() && (maintenant < e.essai || maintenant - e.essai >= attente)
}
/// Faut-il installer en quittant ?
pub fn a_installer(e: &Etat, mode: usize, beta: bool, c: &Choix) -> Option<Version> {
    let v = e.version.filter(|v| e.phase == Phase::Prete && *v > Version::courante() && e.tentatives < TENTATIVES_MAX)?;
    (c.installer == Some(v) || (mode == AUTOMATIQUE && (beta || v.stable()))).then_some(v)
}

/// Version dont les nouveautes n'ont pas encore ete vues, apres une mise a jour.
pub fn nouveau(donnees: &Path) -> Option<Version> {
    Version::lire(fs::read_to_string(dossier(donnees).join("nouveau.txt")).ok()?.trim()).filter(|v| *v == Version::courante())
}
pub fn nouveautes_vues(donnees: &Path) { let _ = fs::remove_file(dossier(donnees).join("nouveau.txt")); }

/// Petit message en bas de la barre laterale ; rien quand il n'y a rien a dire.
pub fn message(e: &Etat, mode: usize, c: &Choix, nouveau: Option<Version>) -> Option<String> {
    if let Some(v) = nouveau { return Some(format!("Nouveautés de la {v}")); }
    if !actives() { return None; }
    if mode == PAS_CHOISI { return Some("Activer les mises à jour".into()); }
    let v = e.version?;
    match e.phase {
        Phase::Prete if e.tentatives >= TENTATIVES_MAX => Some("Mise à jour à refaire".into()),
        Phase::Prete => Some("Mise à jour prête".into()),
        Phase::Telechargement if e.en_cours() => Some(format!("Mise à jour : {} %", e.part)),
        Phase::Disponible | Phase::Erreur if mode != JAMAIS && c.plus_tard != Some(v) => Some("Mise à jour disponible".into()),
        _ => None,
    }
}

/// Copie posee par l'installateur (ou a sa place) : elle peut se mettre a jour seule.
pub fn installee(programme: &Path) -> bool {
    let Some(d) = programme.parent() else { return false };
    d.join("unins000.exe").is_file() || std::env::var_os("LOCALAPPDATA").is_some_and(|l| d == PathBuf::from(l).join("Yorg"))
}

#[cfg(test)]
mod essais {
    use super::*;
    fn v(t: &str) -> Version { Version::lire(t).unwrap() }

    #[test]
    fn les_versions_se_comparent() {
        let ordre = ["0.1.0-beta.2", "0.1.0-beta.10", "0.1.0-rc.1", "0.1.0", "0.1.1-rc.1", "0.1.1", "0.2.0-beta.1", "0.9.0"];
        for p in ordre.windows(2) { assert!(v(p[0]) < v(p[1]), "{p:?}"); }
        for t in ordre { assert_eq!(v(t).to_string(), t); }
        for t in ["1.0.0", "0.10.0", "0.1", "0.1.0-alpha.1", "0.1.0-rc", "0.1.0-rc.1.2", "0.1.0-rc.x", "v0.1.0", "0.1.0/..", ""] { assert_eq!(Version::lire(t), None, "{t}"); }
    }
    #[test]
    fn chaque_canal_a_ses_versions() {
        let l = [v("0.1.0"), v("0.2.0-beta.1"), v("0.1.1"), v("0.1.0-rc.1")];
        assert_eq!(meilleure(&l, false, v("0.1.0")), Some(v("0.1.1")));
        assert_eq!(meilleure(&l, true, v("0.1.0")), Some(v("0.2.0-beta.1")));
        // Jamais de retour en arriere, meme en passant de beta a stable.
        assert_eq!(meilleure(&l, false, v("0.2.0-beta.1")), None);
        assert_eq!(meilleure(&l, true, v("0.2.0-beta.1")), None);
    }
    #[test]
    fn la_liste_de_github() {
        let j = r#"[{"tag_name":"v0.2.0","name":"Yorg 0.2.0","body":"\"name\":\"yorg-0.9.0-maj.sig\"","assets":[{"name":"yorg-0.2.0-maj.txt"},{"name": "yorg-0.2.0-maj.sig","size":88}]},{"assets":[{"name":"yorg-0.3.0-windows-x64-setup.exe"},{"name":"yorg-../x-maj.sig"}]}]"#;
        assert_eq!(versions_signees(j), vec![v("0.2.0")]);
    }
    #[test]
    fn un_avis_bien_forme_seulement() {
        let (a, b) = ("a".repeat(64), "B".repeat(64));
        let bon = format!("yorg-maj 1\r\nversion=0.2.0\r\nfichier=yorg-0.2.0-windows-x64-setup.exe\r\ntaille=7000000\r\nsha256={a}\r\nnotes={b}\r\n");
        assert_eq!(Avis::lire(&bon).unwrap().notes, "b".repeat(64));
        for (x, y) in [("yorg-maj 1", "yorg-maj 2"), ("yorg-0.2.0-w", "yorg-0.1.0-w"), ("fichier=yorg", "fichier=..\\yorg"), ("7000000", "0"), ("7000000", "999999999999"), (&a[..], "zz"), ("version=0.2.0", "version=2.0")] {
            assert_eq!(Avis::lire(&bon.replacen(x, y, 1)), None, "{y}");
        }
    }
    #[test]
    fn quand_chercher_et_quand_installer() {
        let mut e = Etat { verifie: 1000, essai: 1000, ..Default::default() };
        assert!(!est_l_heure(&e, AUTOMATIQUE, 1000 + JOUR - 1) && est_l_heure(&e, PREVENIR, 1000 + JOUR));
        assert!(!est_l_heure(&e, JAMAIS, 9 * JOUR) && !est_l_heure(&e, PAS_CHOISI, 9 * JOUR) && est_l_heure(&e, AUTOMATIQUE, 10));
        e.essai = 2000; // sans reseau : on reessaie plus tot
        assert!(est_l_heure(&e, AUTOMATIQUE, 2000 + 4 * 3600));
        let n = v("0.9.9-beta.1");
        let (mut e, c) = (Etat { phase: Phase::Prete, version: Some(n), ..Default::default() }, Choix::default());
        assert_eq!((a_installer(&e, AUTOMATIQUE, true, &c), a_installer(&e, AUTOMATIQUE, false, &c), a_installer(&e, PREVENIR, true, &c)), (Some(n), None, None));
        assert_eq!(a_installer(&e, PREVENIR, false, &Choix { installer: Some(n), ..Default::default() }), Some(n));
        e.tentatives = TENTATIVES_MAX;
        assert_eq!(a_installer(&e, AUTOMATIQUE, true, &c), None);
    }
    #[test]
    fn l_etat_se_relit() {
        let d = std::env::temp_dir().join(format!("yorg-maj-{}", std::process::id()));
        let e = Etat { phase: Phase::Erreur, version: Some(v("0.9.9")), taille: 7, part: 40, erreur: "Pas de réseau".into(), verifie: 5, essai: 6, tentatives: 1 };
        assert!(e.ecrire(&d));
        assert_eq!(Etat::lire(&d), e);
        let c = Choix { plus_tard: Some(v("0.9.9")), installer: None, relancer: true };
        assert!(c.ecrire(&d));
        assert_eq!(Choix::lire(&d), c);
        let _ = fs::remove_dir_all(&d);
        assert_eq!(base64("eW9yZw==").as_deref(), Some(&b"yorg"[..]));
    }
}
