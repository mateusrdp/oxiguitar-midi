// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! Each Sound Sets row's level: how much quieter or louder every track the
//! row plays sounds, in decibels, wherever the plugin plays (the song,
//! an export). The window's slider moves it while the song plays, so it is
//! tuned by ear: the window and every playing song share one [`Levels`],
//! whose numbers the audio thread reads without a lock.
//!
//! Saved in the plugin's settings as `"levels": {"drums": -4.5, ...}`,
//! by row key; a row not there is at 0 dB.

use std::sync::atomic::{AtomicU32, Ordering};

use oxiguitar_plugin::serde_json::{Map, Number, Value};

use crate::settings::Role;

/// The settings' key.
pub(crate) const KEY: &str = "levels";

/// The quietest and loudest a row goes, in dB.
pub(crate) const RANGE: (f32, f32) = (-24.0, 12.0);

/// Every row's gain (a factor, as `f32` bits), in [`Role::ALL`]'s order.
#[derive(Debug)]
pub(crate) struct Levels([AtomicU32; Role::ALL.len()]);

impl Default for Levels {
    fn default() -> Levels {
        Levels(std::array::from_fn(|_| AtomicU32::new(1f32.to_bits())))
    }
}

/// The level `settings` saves for `role`, in dB, within [`RANGE`].
pub(crate) fn saved(settings: &Map<String, Value>, role: Role) -> f32 {
    settings
        .get(KEY)
        .and_then(|l| l.get(role.key()))
        .and_then(Value::as_f64)
        .map_or(0.0, |db| clamp(db as f32))
}

/// `db` within [`RANGE`]; 0 for a number that isn't one.
pub(crate) fn clamp(db: f32) -> f32 {
    if db.is_finite() {
        db.clamp(RANGE.0, RANGE.1)
    } else {
        0.0
    }
}

/// `settings` with `role` at `db` (0 dB is left out).
pub(crate) fn save(settings: &mut Map<String, Value>, role: Role, db: f32) {
    let db = clamp(db);
    let levels = settings
        .entry(KEY)
        .or_insert_with(|| Value::Object(Map::new()));
    if !levels.is_object() {
        *levels = Value::Object(Map::new());
    }
    if let Value::Object(levels) = levels {
        match Number::from_f64(f64::from(db)).filter(|_| db != 0.0) {
            Some(n) => {
                levels.insert(role.key().into(), Value::Number(n));
            }
            None => {
                levels.remove(role.key());
            }
        }
        if levels.is_empty() {
            settings.remove(KEY);
        }
    }
}

impl Levels {
    /// Sets `role`'s level to `db`, heard from the next block on.
    pub(crate) fn set(&self, role: Role, db: f32) {
        let gain = 10f32.powf(clamp(db) / 20.0);
        self.0[index(role)].store(gain.to_bits(), Ordering::Relaxed);
    }

    /// Every row as `settings` saves it.
    pub(crate) fn load(&self, settings: &Map<String, Value>) {
        for role in Role::ALL {
            self.set(role, saved(settings, role));
        }
    }

    /// `role`'s gain, a factor (1 at 0 dB). Lock-free, for the audio thread.
    pub(crate) fn gain(&self, role: Role) -> f32 {
        f32::from_bits(self.0[index(role)].load(Ordering::Relaxed))
    }
}

fn index(role: Role) -> usize {
    Role::ALL.iter().position(|&r| r == role).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_rows_level_is_saved_by_its_key_and_read_back_within_range() {
        let mut settings = Map::new();
        save(&mut settings, Role::Drums, -4.5);
        save(&mut settings, Role::Basses, 40.0);
        assert_eq!(saved(&settings, Role::Drums), -4.5);
        assert_eq!(saved(&settings, Role::Basses), RANGE.1);
        assert_eq!(saved(&settings, Role::Other), 0.0);
        // 0 dB is the default: left out, and the key goes with the last.
        save(&mut settings, Role::Drums, 0.0);
        save(&mut settings, Role::Basses, 0.0);
        assert!(!settings.contains_key(KEY));
        assert_eq!(clamp(f32::NAN), 0.0);
    }

    #[test]
    fn levels_turn_decibels_into_gains() {
        let levels = Levels::default();
        assert_eq!(levels.gain(Role::Drums), 1.0);
        levels.set(Role::Drums, -6.0);
        assert!((levels.gain(Role::Drums) - 0.501).abs() < 0.001);
        assert_eq!(levels.gain(Role::Basses), 1.0);
        let mut settings = Map::new();
        save(&mut settings, Role::Basses, 6.0);
        levels.load(&settings);
        assert!((levels.gain(Role::Basses) - 1.995).abs() < 0.001);
        assert_eq!(levels.gain(Role::Drums), 1.0, "a row not saved is at 0 dB");
    }
}
