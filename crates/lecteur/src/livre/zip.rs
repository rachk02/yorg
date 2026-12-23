//! Lecture d'une archive ZIP deja en memoire (EPUB, CBZ) : repertoire central, sans rien ecrire.

use std::{collections::HashMap, io::Read};

/// Un seul fichier ne peut pas gonfler au-dela (archives piegees).
const FICHIER_MAX: u64 = 400 << 20;

pub struct Archive<'a> { octets: &'a [u8], pub noms: Vec<String>, entrees: HashMap<String, (u16, usize, usize, usize)> }

fn n16(o: &[u8], i: usize) -> Option<usize> { Some(u16::from_le_bytes(o.get(i..i + 2)?.try_into().ok()?) as usize) }
fn n32(o: &[u8], i: usize) -> Option<usize> { Some(u32::from_le_bytes(o.get(i..i + 4)?.try_into().ok()?) as usize) }

impl<'a> Archive<'a> {
    pub fn ouvrir(o: &'a [u8]) -> Option<Self> {
        // Fin du repertoire central : cherchee depuis la fin, derriere un commentaire eventuel.
        let debut = o.len().saturating_sub(66000);
        let f = (debut..o.len().saturating_sub(21)).rev().find(|&i| o[i..].starts_with(b"PK\x05\x06"))?;
        let (n, mut i) = (n16(o, f + 10)?, n32(o, f + 16)?);
        let (mut noms, mut entrees) = (Vec::new(), HashMap::new());
        for _ in 0..n {
            if !o.get(i..)?.starts_with(b"PK\x01\x02") { break; }
            let (methode, serre, plein, lieu) = (n16(o, i + 10)? as u16, n32(o, i + 20)?, n32(o, i + 24)?, n32(o, i + 42)?);
            let (ln, lx, lc) = (n16(o, i + 28)?, n16(o, i + 30)?, n16(o, i + 32)?);
            let nom = String::from_utf8_lossy(o.get(i + 46..i + 46 + ln)?).replace('\\', "/");
            if !nom.ends_with('/') { noms.push(nom.clone()); entrees.insert(nom, (methode, serre, plein, lieu)); }
            i += 46 + ln + lx + lc;
        }
        Some(Self { octets: o, noms, entrees })
    }
    pub fn lire(&self, nom: &str) -> Option<Vec<u8>> {
        let &(methode, serre, plein, l) = self.entrees.get(nom).or_else(|| {
            // Certains livres se trompent de majuscules dans leurs propres chemins.
            self.noms.iter().find(|n| n.eq_ignore_ascii_case(nom)).and_then(|n| self.entrees.get(n))
        })?;
        let o = self.octets;
        if !o.get(l..)?.starts_with(b"PK\x03\x04") { return None; }
        let d = l + 30 + n16(o, l + 26)? + n16(o, l + 28)?;
        let brut = o.get(d..d.checked_add(serre)?)?;
        match methode {
            0 => Some(brut.to_vec()),
            8 => {
                let mut v = Vec::with_capacity(plein.min(64 << 20));
                flate2::read::DeflateDecoder::new(brut).take(FICHIER_MAX).read_to_end(&mut v).ok()?;
                Some(v)
            }
            _ => None,
        }
    }
    pub fn texte(&self, nom: &str) -> Option<String> {
        let v = self.lire(nom)?;
        Some(match v.get(..2) {
            Some([0xff, 0xfe]) => String::from_utf16_lossy(&v[2..].as_chunks::<2>().0.iter().map(|c| u16::from_le_bytes(*c)).collect::<Vec<_>>()),
            Some([0xfe, 0xff]) => String::from_utf16_lossy(&v[2..].as_chunks::<2>().0.iter().map(|c| u16::from_be_bytes(*c)).collect::<Vec<_>>()),
            _ => match String::from_utf8(v) {
                Ok(t) => t.trim_start_matches('\u{feff}').to_string(),
                // Vieux fichiers en Latin-1.
                Err(e) => e.into_bytes().iter().map(|&c| c as char).collect(),
            },
        })
    }
}
