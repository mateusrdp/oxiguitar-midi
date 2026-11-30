// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! How a note is struck (mateusrdp/oxiguitar#364): down or up, with a
//! plectrum or a finger, landing on its ringing string or carrying on from
//! another, as its flags say (plugin interface 3.1: the timeline writes what
//! the score marks, the picking plugin decides the rest). A note whose flags
//! say nothing of it plays as before.
//!
//! Sound sets hold one recording of each note, struck one way: the fingers
//! for the nylon guitar (24) and the fingered bass (33), a plectrum for
//! every other program, and downstrokes. So every treatment here is a
//! difference from that recording:
//!
//! - **Plectrum or flesh.** A plectrum bends the string to a sharp corner,
//!   which brings out the upper harmonics; a fingertip bends it round and
//!   gives fewer (Campbell and Greated, *The Musician's Guide to
//!   Acoustics*, 1987). Flesh on a set recorded with a plectrum plays
//!   through a gentle low-pass (6 dB an octave from 2.5 kHz) and starts
//!   softer (its onset rises over 2.5 ms, the thumb's over 4 ms); a
//!   plectrum on a set recorded with the fingers plays through the
//!   opposite, a 4 dB lift above 2.5 kHz.
//! - **Down or up.** A guitar's bridge gives way to the string moving
//!   towards the top far more than sideways, so vertical vibration loses
//!   its energy faster (J. O. Smith, *Physical Audio Signal Processing*,
//!   "Asymmetry of horizontal and vertical terminations"). Held at the
//!   usual angle, a pick tends to push a downstroke towards the top and
//!   lift an upstroke away from it, and players hear upstrokes duller: an
//!   upstroke is a little softer (−1.5 dB) and less sudden (its onset
//!   rises over 1.5 ms). Fingers strike up as their natural
//!   stroke and the thumb down, so the direction changes nothing for them.
//! - **Restrike.** A stroke in the same direction as the one before, on
//!   the same ringing string, lands on the vibrating string first: for a
//!   moment the pick stops it like a fret, which makes a short high tick
//!   (measured by a player in Troy Grady's forum, "Some thoughts on
//!   picks"). It plays a band of noise about the note's eighth harmonic
//!   (1.5 to 5 kHz), falling 8.7 dB every 0.8 ms, as loud as the string
//!   was ringing allows (12 dB under the track's level just before, a
//!   finger's 20 dB), and the note with the set's own attack.
//! - **Glide.** A stroke that carries on from another string in the same
//!   direction (a sweep, a rest stroke) is a little smoother: half a
//!   decibel softer, its onset rising over 1 ms, with no tick.

use oxiguitar_plugin::audio::{RtNote, flags};

use crate::biquad::{Biquad, Coefficients, Shape, coefficients};

/// An upstroke's level against a downstroke's: −1.5 dB.
const UP_GAIN: f32 = 0.841;
/// How long an upstroke's onset takes to rise, in seconds.
const UP_RISE: f64 = 0.0015;
/// How long a finger's and the thumb's onsets take to rise.
const FINGER_RISE: f64 = 0.0025;
const THUMB_RISE: f64 = 0.004;
/// A glide's level, against the stroke's: −0.5 dB; and its onset's rise.
const GLIDE_GAIN: f32 = 0.944;
const GLIDE_RISE: f64 = 0.001;
/// Where flesh's low-pass and a plectrum's lift start, in hertz.
const TONE_HZ: f32 = 2500.0;
/// A plectrum's lift: this much of the highs added, +4 dB.
const LIFT: f32 = 0.585;
/// A restrike's tick: its peak against the track's level just before it
/// (what was ringing), from a plectrum (−12 dB) and from a finger, which
/// lands softer (−20 dB).
const PICK_TICK: f32 = 0.25;
const FLESH_TICK: f32 = 0.1;
/// How fast the track's level, which the tick follows, falls back: its
/// time constant, in seconds.
const FOLLOW: f64 = 0.05;
/// The tick's frequency, in harmonics of the note, and its bounds.
const TICK_HARMONIC: f64 = 8.0;
const TICK_HZ: (f64, f64) = (1500.0, 5000.0);
/// How fast the tick falls: its time constant, in seconds; it ends after
/// six (−52 dB).
const TICK_DECAY: f64 = 0.0008;
/// The band of white noise's level at the top of the tick's range, made
/// up for: its peak, measured, is about a third of the noise's.
const TICK_MAKE_UP: f32 = 3.0;

/// Whether a set's notes of General MIDI program `program` were recorded
/// played with the fingers (nylon guitar, fingered bass), not a plectrum.
pub(crate) fn recorded_with_fingers(program: u8) -> bool {
    matches!(program, 24 | 33)
}

/// A note's tone against its set's recording.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) enum Tone {
    /// As recorded.
    #[default]
    Set,
    /// Flesh on a set recorded with a plectrum: darker.
    Flesh,
    /// A plectrum on a set recorded with the fingers: brighter.
    Plectrum,
}

/// How a note is struck, as its set should play it.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Strike {
    /// Its level against the set's note, at most 1.
    pub(crate) gain: f32,
    /// How long its onset takes to rise, in seconds; 0 for the set's own
    /// attack.
    pub(crate) rise: f64,
    /// Its tone.
    pub(crate) tone: Tone,
    /// The tick's peak against the track's level; 0 for none.
    pub(crate) tick: f32,
}

impl Strike {
    /// As recorded: nothing changes.
    pub(crate) const AS_RECORDED: Strike = Strike {
        gain: 1.0,
        rise: 0.0,
        tone: Tone::Set,
        tick: 0.0,
    };

    /// How `note` is struck on a track of `program`.
    pub(crate) fn of(note: &RtNote, program: u8) -> Strike {
        let f = note.flags;
        let up = f & flags::UPSTROKE != 0 && f & flags::DOWNSTROKE == 0;
        let finger = flags::finger(f);
        if f & (flags::DOWNSTROKE | flags::UPSTROKE) == 0 && finger.is_none() {
            return Strike::AS_RECORDED;
        }
        let by_fingers = recorded_with_fingers(program);
        let mut s = Strike::AS_RECORDED;
        match finger {
            Some(finger) if !by_fingers => {
                s.tone = Tone::Flesh;
                s.rise = if finger == 0 { THUMB_RISE } else { FINGER_RISE };
            }
            Some(_) => {}
            None => {
                if by_fingers {
                    s.tone = Tone::Plectrum;
                }
                if up {
                    s.gain = UP_GAIN;
                    s.rise = UP_RISE;
                }
            }
        }
        if f & flags::RESTRIKE != 0 {
            s.rise = 0.0;
            s.tick = if finger.is_some() {
                FLESH_TICK
            } else {
                PICK_TICK
            };
        } else if f & flags::GLIDE != 0 {
            s.gain *= GLIDE_GAIN;
            s.rise = s.rise.max(GLIDE_RISE);
        }
        s
    }

    /// Its onset's level `seconds` after it starts, 0 to 1.
    pub(crate) fn onset(&self, seconds: f64) -> f64 {
        if self.rise <= 0.0 {
            1.0
        } else {
            (seconds / self.rise).clamp(0.0, 1.0)
        }
    }
}

/// A tone's filter, for both channels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct ToneFilter {
    tone: Tone,
    coefficients: Coefficients,
    state: [Biquad; 2],
}

impl ToneFilter {
    /// The filter for `tone` at `rate` frames a second.
    pub(crate) fn new(tone: Tone, rate: f32) -> ToneFilter {
        let shape = match tone {
            Tone::Plectrum => Shape::HighPass1,
            _ => Shape::LowPass1,
        };
        ToneFilter {
            tone,
            coefficients: coefficients(shape, TONE_HZ, 0.0, rate),
            state: [Biquad::default(); 2],
        }
    }

    /// Filters one frame of `channel` (0 left, 1 right).
    #[inline]
    pub(crate) fn run(&mut self, channel: usize, x: f32) -> f32 {
        let y = self.state[channel].run(&self.coefficients, x);
        match self.tone {
            Tone::Set => x,
            Tone::Flesh => y,
            Tone::Plectrum => x + LIFT * y,
        }
    }
}

/// The tick of a pick landing on its vibrating string: a short band of
/// noise, the same in both channels.
#[derive(Clone, Copy, Debug)]
pub(crate) struct Tick {
    rate: f64,
    /// The track's level, as it falls back between peaks, and what it is
    /// multiplied by each frame.
    heard: f32,
    release: f32,
    /// Frames left, the level now and what it is multiplied by each frame.
    left: u32,
    level: f32,
    fall: f32,
    coefficients: Coefficients,
    band: Biquad,
    /// The noise's state (xorshift32): the same tick on every play.
    noise: u32,
}

impl Tick {
    /// Silent, at `rate` frames a second.
    pub(crate) fn new(rate: f64) -> Tick {
        Tick {
            rate,
            heard: 0.0,
            release: (-1.0 / (FOLLOW * rate)).exp() as f32,
            left: 0,
            level: 0.0,
            fall: (-1.0 / (TICK_DECAY * rate)).exp() as f32,
            coefficients: Coefficients::default(),
            band: Biquad::default(),
            noise: 0x2545_F491,
        }
    }

    /// Follows the track's level through its frames `left` and `right`
    /// (before the tick is added).
    pub(crate) fn listen(&mut self, left: &[f32], right: &[f32]) {
        for (l, r) in left.iter().zip(right) {
            self.heard = (self.heard * self.release).max(l.abs().max(r.abs()));
        }
    }

    /// A note of `key` restrikes with a tick of `peak` against the track's
    /// level. Ticks that meet (a chord) sound as the loudest.
    pub(crate) fn strike(&mut self, key: u8, peak: f32) {
        let fundamental = 440.0 * ((f64::from(key) - 69.0) / 12.0).exp2();
        let hz = (fundamental * TICK_HARMONIC).clamp(TICK_HZ.0, TICK_HZ.1);
        // Its noise is quieter the narrower its band (lower down): made up
        // for, so its peak comes near `peak` of what rang wherever it is.
        let level = peak * self.heard * TICK_MAKE_UP * (TICK_HZ.1 / hz).sqrt() as f32;
        if level <= 0.0 || (self.left > 0 && level < self.level) {
            return;
        }
        // A band about an octave wide (Q 1.4).
        self.coefficients = coefficients(Shape::BandPass, hz as f32, 6.0, self.rate as f32);
        self.level = level;
        self.left = (6.0 * TICK_DECAY * self.rate) as u32;
    }

    /// Adds its next frames into `left` and `right`.
    pub(crate) fn add(&mut self, left: &mut [f32], right: &mut [f32]) {
        for (l, r) in left.iter_mut().zip(right.iter_mut()) {
            if self.left == 0 {
                return;
            }
            self.noise ^= self.noise << 13;
            self.noise ^= self.noise >> 17;
            self.noise ^= self.noise << 5;
            let white = self.noise as f32 / u32::MAX as f32 * 2.0 - 1.0;
            let x = self.band.run(&self.coefficients, white) * self.level;
            *l += x;
            *r += x;
            self.level *= self.fall;
            self.left -= 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn note(flags: u16) -> RtNote {
        RtNote {
            key: 64,
            velocity: 100,
            string: 1,
            flags,
            ..RtNote::default()
        }
    }

    #[test]
    fn a_note_that_says_nothing_of_its_stroke_plays_as_recorded() {
        assert_eq!(Strike::of(&note(0), 29), Strike::AS_RECORDED);
        assert_eq!(
            Strike::of(&note(flags::GHOST | flags::VIBRATO), 24),
            Strike::AS_RECORDED
        );
        // A downstroke with a plectrum is what a steel or electric set
        // recorded.
        assert_eq!(
            Strike::of(&note(flags::DOWNSTROKE), 29),
            Strike::AS_RECORDED
        );
    }

    #[test]
    fn an_upstroke_is_softer_and_less_sudden() {
        let up = Strike::of(&note(flags::UPSTROKE), 29);
        assert!(up.gain < 0.9 && up.rise > 0.0 && up.tone == Tone::Set);
        assert_eq!(up.onset(0.0), 0.0);
        assert_eq!(up.onset(1.0), 1.0);
    }

    #[test]
    fn flesh_and_plectrum_differ_from_what_the_set_recorded() {
        let finger = flags::with_finger(flags::UPSTROKE, Some(1));
        let thumb = flags::with_finger(flags::DOWNSTROKE, Some(0));
        // A steel guitar recorded with a pick: fingers darker and softer.
        let f = Strike::of(&note(finger), 25);
        assert_eq!((f.tone, f.gain), (Tone::Flesh, 1.0));
        let t = Strike::of(&note(thumb), 25);
        assert!(t.tone == Tone::Flesh && t.rise > f.rise);
        // A nylon guitar recorded with the fingers: fingers as recorded,
        // a plectrum brighter.
        assert_eq!(Strike::of(&note(finger), 24), Strike::AS_RECORDED);
        assert_eq!(
            Strike::of(&note(flags::DOWNSTROKE), 24).tone,
            Tone::Plectrum
        );
    }

    #[test]
    fn a_restrike_ticks_and_a_glide_is_smoother() {
        let r = Strike::of(&note(flags::DOWNSTROKE | flags::RESTRIKE), 29);
        assert!(r.gain == 1.0 && r.rise == 0.0 && r.tick == PICK_TICK);
        let up = Strike::of(&note(flags::UPSTROKE | flags::RESTRIKE), 29);
        assert_eq!(up.rise, 0.0);
        let fingered = flags::with_finger(flags::UPSTROKE | flags::RESTRIKE, Some(2));
        assert_eq!(Strike::of(&note(fingered), 29).tick, FLESH_TICK);
        let g = Strike::of(&note(flags::DOWNSTROKE | flags::GLIDE), 29);
        assert!(g.gain < 1.0 && g.rise > 0.0 && g.tick == 0.0);
    }

    /// The level of a sine of `hz` through `tone`, against the sine's.
    fn through(tone: Tone, hz: f64) -> f64 {
        let rate = 48_000.0;
        let mut filter = ToneFilter::new(tone, rate as f32);
        // Its amplitude from its power over the second half second.
        let mut power = 0.0f64;
        for i in 0..48_000 {
            let x = (std::f64::consts::TAU * hz * f64::from(i) / rate).sin() as f32;
            let y = filter.run(0, x);
            if i >= 24_000 {
                power += f64::from(y) * f64::from(y);
            }
        }
        (2.0 * power / 24_000.0).sqrt()
    }

    #[test]
    fn flesh_darkens_and_a_plectrum_brightens_the_highs_only() {
        assert!(through(Tone::Flesh, 200.0) > 0.98);
        assert!(through(Tone::Flesh, 8000.0) < 0.35);
        assert!((through(Tone::Plectrum, 200.0) - 1.0).abs() < 0.05);
        // About +3.8 dB at 8 kHz.
        assert!(through(Tone::Plectrum, 8000.0) > 1.5);
        assert!((through(Tone::Set, 8000.0) - 1.0).abs() < 1e-3);
    }

    #[test]
    fn a_tick_is_short_high_and_the_loudest_of_a_chord() {
        let rate = 48_000.0;
        let mut tick = Tick::new(rate);
        // Nothing ringing, nothing to hear.
        tick.strike(64, PICK_TICK);
        assert_eq!(tick.left, 0);
        tick.listen(&[0.5, -0.8], &[0.2, 0.1]);
        tick.strike(64, PICK_TICK);
        tick.strike(52, FLESH_TICK);
        let first = tick.level;
        assert!(first > 0.0);
        tick.strike(64, PICK_TICK);
        assert_eq!(tick.level, first, "the quieter one is ignored");
        let (mut l, mut r) = (vec![0.0f32; 480], vec![0.0f32; 480]);
        tick.add(&mut l, &mut r);
        assert_eq!(l, r);
        // About −12 dB under the 0.8 it heard.
        let peak = l.iter().fold(0.0f32, |p, x| p.max(x.abs()));
        assert!(peak > 0.1 && peak < 0.3, "{peak}");
        // Gone within 5 ms.
        assert_eq!(tick.left, 0);
        assert!(l[240..].iter().all(|x| *x == 0.0));
    }
}
