//! Mises a jour, partie reseau et installation. La recherche et le telechargement se font dans un
//! programme a part, court (`Yorg.exe --maj`), pour que l'accueil reste leger ; l'installation
//! part quand Yorg se ferme. Rien n'est lance sans signature et empreinte justes.

use crate::{dossier_donnees, lire_reglages, w};
use std::{ffi::c_void, fs, io::{Read, Seek, SeekFrom, Write}, path::{Path, PathBuf}, ptr::{null, null_mut as nul}};
use windows_sys::core::GUID;
use windows_sys::Win32::{Foundation::*, Networking::WinHttp::*, Security::Cryptography::*, System::{Com::*, Threading::*}};
use yorg_commun::maj::{self, Avis, Choix, Etat, Phase, Version};

/// Adresse de remplacement pour les essais, fixee en compilant (jamais dans une version publiee).
const ESSAI: Option<&str> = option_env!("YORG_ESSAI_ADRESSE");
const DEPOT: &str = "rachk02/yorg";
const SANS_RESEAU: &str = "Pas de connexion, ou GitHub ne répond pas.";

fn adresse_liste() -> String { ESSAI.map_or(format!("https://api.github.com/repos/{DEPOT}/releases?per_page=20"), |b| format!("{b}/releases.json")) }
fn adresse_fichier(v: Version, nom: &str) -> String { format!("{}/v{v}/{nom}", ESSAI.map_or(format!("https://github.com/{DEPOT}/releases/download"), |b| format!("{b}/download"))) }

// ---------- Reseau ----------

struct Poignee(*mut c_void);
impl Drop for Poignee { fn drop(&mut self) { if !self.0.is_null() { unsafe { WinHttpCloseHandle(self.0); } } } }

/// Lit une adresse, a partir de l'octet `depuis`. `recevoir(debut, morceau)` : `debut` est vrai
/// si le serveur a repris au commencement ; faux en retour arrete tout.
fn obtenir(url: &str, depuis: u64, recevoir: &mut dyn FnMut(bool, &[u8]) -> bool) -> Result<(), String> {
    let sans = || SANS_RESEAU.to_string();
    let (sur, reste) = match url.split_once("://") { Some(("https", r)) => (true, r), Some(("http", r)) if ESSAI.is_some() => (false, r), _ => return Err(sans()) };
    let (hote, chemin) = reste.split_once('/').ok_or_else(sans)?;
    let (hote, port) = match hote.split_once(':') { Some((h, p)) => (h, p.parse().map_err(|_| sans())?), None => (hote, if sur { 443u16 } else { 80 }) };
    unsafe {
        // Le proxy regle dans Windows est respecte ; les certificats sont verifies par Windows.
        let s = Poignee(WinHttpOpen(w(&format!("Yorg/{}", yorg_commun::VERSION)).as_ptr(), WINHTTP_ACCESS_TYPE_AUTOMATIC_PROXY, null(), null(), 0));
        if s.0.is_null() { return Err(sans()); }
        WinHttpSetTimeouts(s.0, 15000, 15000, 30000, 30000);
        let c = Poignee(WinHttpConnect(s.0, w(hote).as_ptr(), port, 0));
        if c.0.is_null() { return Err(sans()); }
        let r = Poignee(WinHttpOpenRequest(c.0, w("GET").as_ptr(), w(&format!("/{chemin}")).as_ptr(), null(), null(), null(), if sur { WINHTTP_FLAG_SECURE } else { 0 }));
        if r.0.is_null() { return Err(sans()); }
        if depuis > 0 { WinHttpAddRequestHeaders(r.0, w(&format!("Range: bytes={depuis}-")).as_ptr(), u32::MAX, WINHTTP_ADDREQ_FLAG_ADD); }
        if WinHttpSendRequest(r.0, null(), 0, null(), 0, 0, 0) == 0 || WinHttpReceiveResponse(r.0, nul()) == 0 { return Err(sans()); }
        let (mut code, mut n) = (0u32, 4u32);
        WinHttpQueryHeaders(r.0, WINHTTP_QUERY_STATUS_CODE | WINHTTP_QUERY_FLAG_NUMBER, null(), &mut code as *mut u32 as _, &mut n, nul());
        let debut = match code { 200 => true, 206 if depuis > 0 => false, 403 | 429 => return Err("GitHub limite les demandes pour l'instant. Réessayez dans une heure.".into()), _ => return Err(format!("GitHub a répondu par une erreur ({code}).")) };
        let mut bloc = vec![0u8; 64 << 10];
        loop {
            let mut lus = 0u32;
            if WinHttpReadData(r.0, bloc.as_mut_ptr() as _, bloc.len() as u32, &mut lus) == 0 { return Err(sans()); }
            if lus == 0 { return Ok(()); }
            if !recevoir(debut, &bloc[..lus as usize]) { return Err("Le fichier reçu n'a pas la bonne taille.".into()); }
        }
    }
}
/// Petit fichier, en memoire.
fn lire_adresse(url: &str, max: usize) -> Result<Vec<u8>, String> {
    let mut v = Vec::new();
    obtenir(url, 0, &mut |_, m| { v.extend_from_slice(m); v.len() <= max })?;
    Ok(v)
}

/// Connexion au forfait ou presque epuisee, d'apres Windows : le telechargement automatique attend.
fn connexion_comptee() -> bool {
    const LISTE: GUID = GUID::from_u128(0xDCB00C01_570F_4A9B_8D69_199FDBA5723B);
    const COUT: GUID = GUID::from_u128(0xDCB00008_570F_4A9B_8D69_199FDBA5723B);
    unsafe {
        CoInitializeEx(null(), COINIT_MULTITHREADED as u32);
        let mut p: *mut c_void = nul();
        if CoCreateInstance(&LISTE, nul(), CLSCTX_ALL, &COUT, &mut p) < 0 || p.is_null() { return false; }
        // INetworkCostManager : QueryInterface, AddRef, Release, GetCost.
        let table = *(p as *const *const [*const c_void; 4]);
        let cout: unsafe extern "system" fn(*mut c_void, *mut u32, *mut c_void) -> i32 = std::mem::transmute((*table)[3]);
        let rendre: unsafe extern "system" fn(*mut c_void) -> u32 = std::mem::transmute((*table)[2]);
        let mut c = 0u32;
        let ok = cout(p, &mut c, nul()) >= 0;
        rendre(p);
        // Fixe, a l'usage, forfait depasse, itinerance.
        ok && c & (0x2 | 0x4 | 0x10000 | 0x40000) != 0
    }
}

// ---------- Verification ----------

/// Empreinte SHA-256 de tout ce que donne `lire`.
fn empreinte(lire: &mut dyn Read) -> Option<[u8; 32]> {
    unsafe {
        let (mut a, mut h) = (nul(), nul());
        if BCryptOpenAlgorithmProvider(&mut a, BCRYPT_SHA256_ALGORITHM, null(), 0) != 0 { return None; }
        let r = (|| {
            if BCryptCreateHash(a, &mut h, nul(), 0, null(), 0, 0) != 0 { return None; }
            let mut bloc = vec![0u8; 256 << 10];
            loop {
                let n = lire.read(&mut bloc).ok()?;
                if n == 0 { break; }
                if BCryptHashData(h, bloc.as_ptr(), n as u32, 0) != 0 { return None; }
            }
            let mut e = [0u8; 32];
            (BCryptFinishHash(h, e.as_mut_ptr(), 32, 0) == 0).then_some(e)
        })();
        if !h.is_null() { BCryptDestroyHash(h); }
        BCryptCloseAlgorithmProvider(a, 0);
        r
    }
}
fn hexa(e: [u8; 32]) -> String { e.iter().map(|o| format!("{o:02x}")).collect() }
fn empreinte_fichier(f: &Path) -> Option<String> { empreinte(&mut fs::File::open(f).ok()?).map(hexa) }

/// Signature ECDSA P-256 (r et s, 64 octets) d'un message, par l'une des cles connues.
fn signature_juste(message: &[u8], signature: &[u8], cles: &[Vec<u8>]) -> bool {
    let Some(e) = empreinte(&mut &message[..]) else { return false };
    signature.len() == 64 && cles.iter().filter(|c| c.len() == 64).any(|c| unsafe {
        let (mut a, mut k) = (nul(), nul());
        if BCryptOpenAlgorithmProvider(&mut a, BCRYPT_ECDSA_P256_ALGORITHM, null(), 0) != 0 { return false; }
        // BCRYPT_ECCKEY_BLOB : « ECS1 », longueur, X, Y.
        let mut b = b"ECS1\x20\0\0\0".to_vec();
        b.extend_from_slice(c);
        let ok = BCryptImportKeyPair(a, nul(), BCRYPT_ECCPUBLIC_BLOB, &mut k, b.as_ptr(), b.len() as u32, 0) == 0
            && BCryptVerifySignature(k, null(), e.as_ptr(), 32, signature.as_ptr(), 64, 0) == 0;
        if !k.is_null() { BCryptDestroyKey(k); }
        BCryptCloseAlgorithmProvider(a, 0);
        ok
    })
}
fn lire_avis(texte: &[u8], signature: &[u8], v: Version) -> Option<Avis> {
    let s = maj::base64(std::str::from_utf8(signature).ok()?)?;
    if !signature_juste(texte, &s, &maj::cles()) { return None; }
    // La version signee doit etre celle demandee : une vieille version ne peut pas se faire passer pour une neuve.
    Avis::lire(std::str::from_utf8(texte).ok()?).filter(|a| a.version == v)
}

// ---------- Recherche et telechargement (Yorg.exe --maj) ----------

fn fichiers_avis(d: &Path, v: Version) -> (PathBuf, PathBuf) { (d.join(format!("avis-{v}.txt")), d.join(format!("avis-{v}.sig"))) }

fn pousser(donnees: &Path, e: &mut Etat, force: bool) -> Result<(), String> {
    let r = lire_reglages();
    let d = maj::dossier(donnees);
    let _ = fs::create_dir_all(&d);
    let liste = String::from_utf8_lossy(&lire_adresse(&adresse_liste(), 8 << 20)?).into_owned();
    let trouvee = maj::meilleure(&maj::versions_signees(&liste), r.canal == 1, Version::courante());
    e.verifie = maj::maintenant();
    nettoyer(&d, trouvee);
    let Some(v) = trouvee else { *e = Etat { verifie: e.verifie, essai: e.essai, ..Default::default() }; return Ok(()) };
    if e.version != Some(v) { *e = Etat { version: Some(v), verifie: e.verifie, essai: e.essai, ..Default::default() }; }
    let nom = |suite: &str| adresse_fichier(v, &format!("yorg-{v}-{suite}"));
    let (texte, signature) = (lire_adresse(&nom("maj.txt"), 4096)?, lire_adresse(&nom("maj.sig"), 4096)?);
    let Some(avis) = lire_avis(&texte, &signature, v) else {
        *e = Etat { verifie: e.verifie, essai: e.essai, ..Default::default() };
        return Err(format!("La version {v} n'a pas une signature valable : elle est ignorée."));
    };
    let (fa, fs_) = fichiers_avis(&d, v);
    if !maj::poser(&fa, &texte) || !maj::poser(&fs_, &signature) { return Err("Le dossier des mises à jour ne peut pas être écrit.".into()); }
    e.taille = avis.taille;
    // Les nouveautes sont un plus : leur absence n'arrete rien.
    let notes = maj::fichier_notes(donnees, v);
    if !notes.is_file() {
        if let Ok(n) = lire_adresse(&nom("notes.md"), 256 << 10) { if empreinte(&mut &n[..]).map(hexa).as_ref() == Some(&avis.notes) { maj::poser(&notes, &n); } }
    }
    let cible = d.join(&avis.fichier);
    if cible.is_file() && empreinte_fichier(&cible).as_ref() == Some(&avis.sha256) { e.phase = Phase::Prete; return Ok(()); }
    let seule = std::env::current_exe().is_ok_and(|x| maj::installee(&x));
    if !seule || !(force || (r.maj == maj::AUTOMATIQUE && !connexion_comptee())) { e.phase = Phase::Disponible; return Ok(()); }
    telecharger(donnees, e, &avis, &cible)
}

fn telecharger(donnees: &Path, e: &mut Etat, avis: &Avis, cible: &Path) -> Result<(), String> {
    let partiel = cible.with_extension("partiel");
    let plein = || "Le disque ne peut pas recevoir la mise à jour.".to_string();
    e.phase = Phase::Telechargement;
    // Coupures de suite sans rien recevoir, et fichiers abimes.
    let (mut vaines, mut abimes) = (0, 0);
    loop {
        // Une coupure ne fait pas tout recommencer : on repart d'ou on s'etait arrete.
        let mut recus = fs::metadata(&partiel).map(|m| m.len()).unwrap_or(0);
        if recus > avis.taille { let _ = fs::remove_file(&partiel); recus = 0; }
        if recus < avis.taille {
            let mut f = fs::OpenOptions::new().write(true).create(true).truncate(false).open(&partiel).map_err(|_| plein())?;
            f.seek(SeekFrom::End(0)).map_err(|_| plein())?;
            let (mut premier, mut ecrit) = (true, true);
            let avant = recus;
            e.part = (recus * 100 / avis.taille) as u8;
            e.ecrire(donnees);
            let r = obtenir(&adresse_fichier(avis.version, &avis.fichier), recus, &mut |debut, m| {
                if premier && debut && recus > 0 { if f.set_len(0).and_then(|_| f.seek(SeekFrom::Start(0))).is_err() { ecrit = false; return false; } recus = 0; }
                premier = false;
                if f.write_all(m).is_err() { ecrit = false; return false; }
                recus += m.len() as u64;
                let part = (recus * 100 / avis.taille).min(100) as u8;
                if part >= e.part + 2 { e.part = part; e.essai = maj::maintenant(); e.ecrire(donnees); }
                recus <= avis.taille
            });
            if !ecrit { return Err(plein()); }
            // Une connexion rompue peut aussi finir sans erreur, avec un fichier trop court.
            if let Err(m) = r.and_then(|_| if recus < avis.taille { Err(SANS_RESEAU.to_string()) } else { Ok(()) }) {
                vaines = if recus > avant { 0 } else { vaines + 1 };
                if vaines >= 4 { return Err(m); }
                std::thread::sleep(std::time::Duration::from_secs(2 << vaines));
                continue;
            }
        }
        if recus == avis.taille && empreinte_fichier(&partiel).as_ref() == Some(&avis.sha256) {
            fs::rename(&partiel, cible).map_err(|_| plein())?;
            (e.phase, e.part) = (Phase::Prete, 100);
            return Ok(());
        }
        // Fichier abime : on repart de zero, une fois.
        let _ = fs::remove_file(&partiel);
        abimes += 1;
        if abimes > 1 { break; }
    }
    Err("Le fichier reçu ne correspond pas à la version signée : il a été supprimé.".into())
}

/// Retire ce qui appartient a d'autres versions que `garder`.
fn nettoyer(d: &Path, garder: Option<Version>) {
    let actuelle = Version::courante().to_string();
    for f in fs::read_dir(d).into_iter().flatten().flatten().map(|f| f.path()) {
        let nom = f.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let version = nom.strip_prefix("avis-").and_then(|n| n.strip_suffix(".txt").or(n.strip_suffix(".sig")))
            .or(nom.strip_prefix("notes-").and_then(|n| n.strip_suffix(".md")))
            .or(nom.strip_prefix("yorg-").and_then(|n| n.split_once("-windows-")).map(|n| n.0));
        // Les notes de la version installee restent lisibles.
        let Some(v) = version.filter(|v| !(nom.starts_with("notes-") && *v == actuelle)) else { continue };
        if garder.is_none_or(|g| g.to_string() != v) { let _ = fs::remove_file(&f); }
    }
}

/// `force` : demande de l'utilisateur, qui passe avant les limites de connexion.
pub fn travailler(force: bool) {
    unsafe {
        CreateMutexW(nul(), 0, w("Local\\Yorg-maj").as_ptr());
        if GetLastError() == ERROR_ALREADY_EXISTS || !maj::actives() { return; }
        SetPriorityClass(GetCurrentProcess(), BELOW_NORMAL_PRIORITY_CLASS);
    }
    let donnees = dossier_donnees();
    let mut e = Etat::lire(&donnees);
    let avant = e.phase;
    (e.essai, e.phase) = (maj::maintenant(), Phase::Recherche);
    e.erreur.clear();
    e.ecrire(&donnees);
    if let Err(m) = pousser(&donnees, &mut e, force) {
        e.erreur = m;
        // Une mise a jour deja prete le reste, meme sans reseau.
        e.phase = if avant == Phase::Prete && e.version.is_some_and(|v| maj::dossier(&donnees).join(maj::nom_installateur(v)).is_file()) { Phase::Prete } else { Phase::Erreur };
    }
    e.ecrire(&donnees);
}

// ---------- Cote accueil ----------

fn demarrer(programme: &Path, suite: &str) -> bool {
    unsafe {
        let mut cmd = w(&format!("\"{}\" {suite}", programme.display()));
        let mut si: STARTUPINFOW = std::mem::zeroed();
        si.cb = std::mem::size_of::<STARTUPINFOW>() as u32;
        let mut pi: PROCESS_INFORMATION = std::mem::zeroed();
        if CreateProcessW(nul(), cmd.as_mut_ptr(), nul(), nul(), 0, 0, nul(), nul(), &si, &mut pi) == 0 { return false; }
        CloseHandle(pi.hThread);
        CloseHandle(pi.hProcess);
        true
    }
}

/// Appele de temps en temps par l'accueil : une verification par jour, pas plus.
pub fn verifier_si_besoin() {
    if !maj::actives() { return; }
    let donnees = dossier_donnees();
    let e = Etat::lire(&donnees);
    // L'installateur qui vient de servir n'a pu partir qu'une fois termine.
    static PROPRE: std::sync::Once = std::sync::Once::new();
    if e.version.is_none() { PROPRE.call_once(|| nettoyer(&maj::dossier(&donnees), None)); }
    if maj::est_l_heure(&e, lire_reglages().maj, maj::maintenant()) {
        if let Ok(x) = std::env::current_exe() { demarrer(&x, "--maj auto"); }
    }
}

/// Au demarrage : une installation est-elle en train de remplacer Yorg ? Alors elle le relancera.
pub fn installation_en_cours(fichier: Option<&Path>) -> bool {
    unsafe {
        let m = OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, 0, w("Local\\Yorg-installation").as_ptr());
        if m.is_null() { return false; }
        CloseHandle(m);
    }
    let d = maj::dossier(&dossier_donnees());
    // Seulement une mise a jour partie de Yorg : l'installateur ordinaire, lui, ne relance rien.
    if !fs::metadata(d.join("en-cours.txt")).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() < 180) { return false; }
    if let Some(f) = fichier { maj::poser(&d.join("onglets.txt"), f.to_string_lossy().as_bytes()); }
    maj::poser(&d.join("relancer.txt"), b"1\n")
}

/// Au demarrage : remarque un changement de version, et rend les documents a rouvrir.
pub fn apres_demarrage() -> Vec<PathBuf> {
    let donnees = dossier_donnees();
    let d = maj::dossier(&donnees);
    for f in ["relancer.txt", "en-cours.txt"] { let _ = fs::remove_file(d.join(f)); }
    let derniere = d.join("derniere.txt");
    let avant = fs::read_to_string(&derniere).ok().and_then(|t| Version::lire(t.trim()));
    let actuelle = Version::courante();
    if avant != Some(actuelle) {
        if avant.is_some_and(|a| a < actuelle) {
            maj::poser(&d.join("nouveau.txt"), actuelle.to_string().as_bytes());
            nettoyer(&d, None);
            Etat::lire(&donnees).ecrire(&donnees);
            Choix::default().ecrire(&donnees);
        }
        maj::poser(&derniere, actuelle.to_string().as_bytes());
    }
    // Onglets laisses par « Redemarrer maintenant » : seulement s'ils sont tout recents.
    let f = d.join("onglets.txt");
    let recent = fs::metadata(&f).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|t| t.as_secs() < 900);
    let v = if recent { fs::read_to_string(&f).unwrap_or_default().lines().map(PathBuf::from).filter(|p| p.is_file()).collect() } else { vec![] };
    let _ = fs::remove_file(&f);
    v
}

/// Yorg vient de se fermer : lance l'installateur si une version est prete et voulue. Il attend
/// que les programmes soient libres, puis les remplace ; s'il echoue, l'ancienne version reste.
pub fn installer_en_quittant() {
    let donnees = dossier_donnees();
    let (mut e, r, mut c) = (Etat::lire(&donnees), lire_reglages(), Choix::lire(&donnees));
    let relancer = std::mem::take(&mut c.relancer);
    if relancer { c.ecrire(&donnees); }
    let Ok(programme) = std::env::current_exe() else { return };
    let v = maj::a_installer(&e, r.maj, r.canal == 1, &c).filter(|_| maj::installee(&programme));
    let Some(v) = v else { if relancer { demarrer(&programme, "--apres-maj"); } return };
    let d = maj::dossier(&donnees);
    let (fa, fs_) = fichiers_avis(&d, v);
    // Tout est verifie de nouveau : le fichier a pu changer depuis le telechargement.
    let avis = fs::read(fa).ok().zip(fs::read(fs_).ok()).and_then(|(t, s)| lire_avis(&t, &s, v));
    let setup = d.join(maj::nom_installateur(v));
    e.tentatives += 1;
    let bon = avis.is_some_and(|a| empreinte_fichier(&setup).as_ref() == Some(&a.sha256));
    if !bon { let _ = fs::remove_file(&setup); (e.phase, e.erreur) = (Phase::Erreur, "Le fichier téléchargé a changé : il a été supprimé.".into()); }
    e.ecrire(&donnees);
    let dossier = programme.parent().unwrap_or(Path::new("")).display().to_string();
    if bon { maj::poser(&d.join("en-cours.txt"), b"1\n"); }
    let parti = bon && demarrer(&setup, &format!("/VERYSILENT /SUPPRESSMSGBOXES /NORESTART /SP- /NOCLOSEAPPLICATIONS /RELANCER={} /SIGNAL=\"{}\" /LOG=\"{}\" /DIR=\"{dossier}\"", relancer as u8, d.join("relancer.txt").display(), d.join("installation.log").display()));
    if !parti && relancer { demarrer(&programme, "--apres-maj"); }
}

#[cfg(test)]
mod essais {
    use super::*;

    #[test]
    fn empreinte_connue() {
        assert_eq!(empreinte(&mut &b"abc"[..]).map(hexa).unwrap(), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }
    #[test]
    fn seule_la_bonne_signature_passe() {
        // RFC 6979, A.2.5 : P-256 et SHA-256, message « sample ».
        let h = |t: &str| (0..t.len() / 2).map(|i| u8::from_str_radix(&t[2 * i..2 * i + 2], 16).unwrap()).collect::<Vec<u8>>();
        let cle = h("60FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB67903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299");
        let mut s = h("EFD48B2AACB6A8FD1140DD9CD45E81D69D2C877B56AAF991C34D0EA84EAF3716F7CB1C942D657C41D436C7A1B6E29F65F3E900DBB9AFF4064DC4AB2F843ACDA8");
        assert!(signature_juste(b"sample", &s, &[vec![7; 64], cle.clone()]));
        assert!(!signature_juste(b"samplf", &s, std::slice::from_ref(&cle)) && !signature_juste(b"sample", &s, &[]) && !signature_juste(b"sample", &s[..63], std::slice::from_ref(&cle)));
        s[5] ^= 1;
        assert!(!signature_juste(b"sample", &s, &[cle]));
    }
}
