//! Code commun a l'accueil (Win32) et au lecteur (GPUI) de Yorg, sans aucune dependance :
//! reglages et theme (couleurs, grain), bibliotheque de documents, onglets et liste des raccourcis.

pub mod bibliotheque;
pub mod fiches;
pub mod maj;
pub mod onglets;
pub mod raccourcis;
pub mod theme;
pub mod transitions;

/// Numéro de version de Yorg (celui de Cargo.toml).
pub const VERSION: &str = env!("CARGO_PKG_VERSION");

// Règle de docs/versions.md, vérifiée à la compilation : Yorg reste en 0.0.x à 0.9.x.
// Un numéro 1.x ou 0.10 et au-delà fait échouer la compilation.
const _: () = assert!(
    env!("CARGO_PKG_VERSION_MAJOR").len() == 1
        && env!("CARGO_PKG_VERSION_MAJOR").as_bytes()[0] == b'0'
        && env!("CARGO_PKG_VERSION_MINOR").len() == 1,
    "Version refusée : Yorg ne dépasse jamais 0.9.x (voir docs/versions.md)."
);