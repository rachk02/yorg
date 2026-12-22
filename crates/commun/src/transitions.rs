//! Transitions de l'interface : chaque valeur animée (largeur d'un panneau, opacité d'un
//! survol...) a une clé. On redemande sa valeur à chaque image ; si la cible change en
//! route, elle repart de l'endroit où elle se trouve, sans à-coup.

use std::{collections::HashMap, time::{Duration, Instant}};

struct Entree {
    de: f32,
    vers: f32,
    debut: Instant,
    duree: Duration,
    trame: u64,
}

pub struct Transitions {
    entrees: HashMap<String, Entree>,
    trame: u64,
    /// Réglage « Animations » : sans lui, chaque valeur prend sa cible tout de suite.
    pub actives: bool,
}

impl Default for Transitions {
    fn default() -> Self {
        Self { entrees: HashMap::new(), trame: 0, actives: true }
    }
}

/// Départ franc, arrivée en douceur.
pub fn douceur(x: f32) -> f32 {
    1.0 - (1.0 - x.clamp(0.0, 1.0)).powi(3)
}

impl Entree {
    fn avance(&self, t: Instant) -> f32 {
        let d = self.duree.as_secs_f32();
        if d <= 0.0 { 1.0 } else { (t.saturating_duration_since(self.debut).as_secs_f32() / d).min(1.0) }
    }
    fn valeur(&self, t: Instant) -> f32 {
        let x = self.avance(t);
        if x >= 1.0 { self.vers } else { self.de + (self.vers - self.de) * douceur(x) }
    }
}

impl Transitions {
    /// À appeler au début de chaque image : oublie ce qui n'est plus affiché.
    pub fn nouvelle_trame(&mut self) {
        self.trame += 1;
        let t = self.trame;
        self.entrees.retain(|_, e| e.trame + 1 >= t);
    }

    /// Valeur de `cle` à l'instant `t`, en route vers `cible`. Une clé nouvelle part de `initiale`.
    pub fn vers(&mut self, cle: &str, cible: f32, initiale: f32, ms: u64, t: Instant) -> f32 {
        let trame = self.trame;
        let duree = if self.actives { Duration::from_millis(ms) } else { Duration::ZERO };
        if !self.entrees.contains_key(cle) {
            self.entrees.insert(cle.to_string(), Entree { de: initiale, vers: initiale, debut: t, duree: Duration::ZERO, trame });
        }
        let Some(e) = self.entrees.get_mut(cle) else { return cible };
        e.trame = trame;
        if (e.vers - cible).abs() > 0.0001 {
            e.de = e.valeur(t);
            e.vers = cible;
            e.debut = t;
            e.duree = duree;
        }
        e.valeur(t)
    }

    pub fn contient(&self, cle: &str) -> bool {
        self.entrees.contains_key(cle)
    }

    /// Reste-t-il une valeur en mouvement ? (il faut alors redemander une image)
    pub fn en_cours(&self, t: Instant) -> bool {
        self.entrees.values().any(|e| e.avance(t) < 1.0)
    }
}

#[cfg(test)]
mod essais {
    use super::*;

    fn ms(n: u64) -> Duration { Duration::from_millis(n) }

    #[test]
    fn va_de_la_valeur_initiale_a_la_cible() {
        let (mut a, t) = (Transitions::default(), Instant::now());
        assert_eq!(a.vers("reçu", 1.0, 0.0, 200, t), 0.0);
        let milieu = a.vers("reçu", 1.0, 0.0, 200, t + ms(100));
        assert!(milieu > 0.5 && milieu < 1.0);
        assert!(a.en_cours(t + ms(100)));
        assert_eq!(a.vers("reçu", 1.0, 0.0, 200, t + ms(200)), 1.0);
        assert!(!a.en_cours(t + ms(200)));
    }

    #[test]
    fn change_de_sens_sans_saut() {
        let (mut a, t) = (Transitions::default(), Instant::now());
        a.vers("x", 1.0, 0.0, 200, t);
        let avant = a.vers("x", 1.0, 0.0, 200, t + ms(80));
        let apres = a.vers("x", 0.0, 0.0, 200, t + ms(80));
        assert!((avant - apres).abs() < 0.001);
        assert_eq!(a.vers("x", 0.0, 0.0, 200, t + ms(280)), 0.0);
    }

    #[test]
    fn sans_animations_la_cible_est_immediate() {
        let (mut a, t) = (Transitions { actives: false, ..Default::default() }, Instant::now());
        assert_eq!(a.vers("x", 1.0, 0.0, 200, t), 1.0);
        assert!(!a.en_cours(t));
    }

    #[test]
    fn oublie_ce_qui_n_est_plus_affiche() {
        let (mut a, t) = (Transitions::default(), Instant::now());
        a.nouvelle_trame();
        a.vers("x", 1.0, 0.0, 0, t);
        a.nouvelle_trame();
        assert!(a.contient("x"));
        a.nouvelle_trame();
        assert!(!a.contient("x"));
    }
}
