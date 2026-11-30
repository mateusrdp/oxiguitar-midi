// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! How a palm mute sounds (mateusrdp/oxiguitar#356). The picking hand's
//! palm rests on the strings by the bridge: the pick still strikes them,
//! but the palm stops their upper partials almost at once and the whole
//! note soon after. Clean, that is a thump; through a distorted amp, a
//! chug. Sound sets have no palm-muted samples (General MIDI has no such
//! program), so the damping is ours, on top of the set's ordinary note:
//!
//! - **The highs go first**: a four-pole low-pass whose cutoff falls from
//!   the pick's click (3 kHz) to six times the note's fundamental, with a
//!   time constant of 20 ms. Keyed to the note, so a low E keeps its body
//!   (about 500 Hz) and a higher note keeps as many partials.
//! - **The note is short**: its level falls 8.7 dB every 0.1 s, and it
//!   ends at −60 dB (0.69 s after its start) unless it ends sooner.
//! - **Played as hard as written**: the damping already takes what the
//!   palm takes, and a set's harder velocity layers have the attack a
//!   chug needs.

use crate::biquad::{Biquad, Coefficients, Shape, coefficients};

/// Where the cutoff starts: the pick's click.
const CLICK_HZ: f64 = 3000.0;
/// Where it settles, in harmonics of the note's fundamental.
const HARMONICS: f64 = 6.0;
/// How fast it falls there: its time constant, in seconds.
const CLOSING: f64 = 0.02;
/// How fast the level falls: its time constant, in seconds (−8.7 dB each).
const DECAY: f64 = 0.1;

/// How long a palm mute sounds at most, in seconds: until it is 60 dB
/// down (ln 1000 time constants).
pub(crate) const LENGTH: f64 = DECAY * 3.0 * std::f64::consts::LN_10;

/// A palm mute's level `seconds` after its start, against the note's.
pub(crate) fn level(seconds: f64) -> f64 {
    (-seconds.max(0.0) / DECAY).exp()
}

/// A palm mute's cutoff `seconds` after its start, for a note of `key`.
fn cutoff(key: f64, seconds: f64) -> f64 {
    let settled = HARMONICS * 440.0 * ((key - 69.0) / 12.0).exp2();
    let click = CLICK_HZ.max(settled);
    settled + (click - settled) * (-seconds.max(0.0) / CLOSING).exp()
}

/// The palm on a note, or on the notes a track's muted layer plays: its
/// filter, for both channels, and how long since the pick struck.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Mute {
    coefficients: Coefficients,
    state: [[Biquad; 2]; 2],
    key: f64,
    seconds: f64,
    /// Its level falls too (where nothing else shortens the note).
    fades: bool,
}

impl Mute {
    /// The palm on a note of `key` as the pick strikes it.
    pub(crate) fn new(key: f64, fades: bool) -> Mute {
        Mute {
            coefficients: Coefficients::default(),
            state: [[Biquad::default(); 2]; 2],
            key,
            seconds: 0.0,
            fades,
        }
    }

    /// The pick strikes again, a note of `key`: the cutoff opens to the
    /// click and closes from there. The filter keeps what it holds, so
    /// what still rings goes on without a click of its own.
    pub(crate) fn strike(&mut self, key: f64) {
        self.key = key;
        self.seconds = 0.0;
    }

    /// Sets the filter for the next `frames` frames (`rate` a second):
    /// the cutoff as it is now, updated once a block like the sampler's
    /// own filters.
    pub(crate) fn advance(&mut self, frames: usize, rate: f32) {
        let hz = cutoff(self.key, self.seconds) as f32;
        self.coefficients = coefficients(Shape::LowPass, hz, 0.0, rate);
        self.seconds += frames as f64 / f64::from(rate);
    }

    /// The level the palm leaves now (1 when it doesn't fade).
    pub(crate) fn gain(&self) -> f32 {
        if self.fades {
            level(self.seconds) as f32
        } else {
            1.0
        }
    }

    /// Filters one frame of `channel` (0 left, 1 right).
    #[inline]
    pub(crate) fn run(&mut self, channel: usize, x: f32) -> f32 {
        let c = self.coefficients;
        self.state[channel]
            .iter_mut()
            .fold(x, |y, stage| stage.run(&c, y))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level of a sine of `hz` through a mute held at its settled
    /// cutoff, against the sine's.
    fn through(key: f64, hz: f64) -> f64 {
        let rate = 48_000.0f32;
        let mut m = Mute::new(key, false);
        m.seconds = 1.0;
        m.advance(1, rate);
        let frames = 48_000;
        let mut peak = 0.0f32;
        for i in 0..frames {
            let x = (std::f64::consts::TAU * hz * f64::from(i) / f64::from(rate)).sin() as f32;
            let y = m.run(0, x);
            if i > frames / 2 {
                peak = peak.max(y.abs());
            }
        }
        f64::from(peak)
    }

    #[test]
    fn the_cutoff_falls_from_the_click_to_the_notes_harmonics() {
        // Low E (E2, key 40): 82.4 Hz, so it settles near 494 Hz.
        assert!((cutoff(40.0, 0.0) - CLICK_HZ).abs() < 1e-9);
        assert!((cutoff(40.0, 1.0) - 494.4).abs() < 0.5);
        assert!(cutoff(40.0, 0.01) < cutoff(40.0, 0.005));
        // A high note's settled cutoff is above the click: it stays there.
        assert!((cutoff(88.0, 0.0) - cutoff(88.0, 1.0)).abs() < 1e-9);
    }

    #[test]
    fn a_muted_low_e_keeps_its_fundamental_and_loses_its_highs() {
        assert!(through(40.0, 82.4) > 0.95);
        assert!(through(40.0, 2000.0) < 0.01);
    }

    #[test]
    fn the_level_falls_to_minus_60_db_over_its_length() {
        assert!((level(0.0) - 1.0).abs() < 1e-12);
        assert!((level(LENGTH) - 0.001).abs() < 1e-9);
        let m = Mute::new(40.0, false);
        assert_eq!(m.gain(), 1.0);
    }
}
