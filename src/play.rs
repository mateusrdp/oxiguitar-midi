// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! Playing the timeline's notes through rustysynth 1.3.8, as it is
//! published: one synthesiser per track, each rendering into its track's
//! buffers. A fretted track gives each string a channel of its own, so a
//! string's pitch moves alone (bends, slides, vibrato) and a new note on a
//! string ends the one before it, as on the instrument; other tracks share
//! one channel, and drum kits play on the General MIDI drum channel.
//!
//! The effects in MIDI terms (PLAY-3), through rustysynth's public API
//! only, every 8 frames:
//!
//! - **Bends, the whammy bar and slides** are the notes' pitch curves, as
//!   the timeline gives them, sent as pitch bend on the string's channel
//!   (a range of 24 semitones, so 0.3 cents a step; deeper dives stop
//!   there).
//! - **Vibrato** is a pitch curve of our own on top: 30 cents at 5.5 Hz
//!   for the fretting hand's, 60 cents at 4.5 Hz for the whammy bar's,
//!   reaching full depth over its first 0.1 s.
//! - **Hammer-ons, pull-offs, trills and ornaments** (notes not picked
//!   that change the string's pitch) strike the string again, at 70 % of
//!   their velocity: the finger hammering or pulling sets the string
//!   going, so every change of note has an attack (mateusrdp/oxiguitar#385;
//!   carried on with no attack, a trill sounded slid). A **legato slide**
//!   or a bend arriving at the next note's pitch carries on the note
//!   sounding on its string instead, bent to the new note: the string
//!   keeps ringing, as it does. Where nothing rings (or it is more than 24
//!   semitones away), the note starts softer too.
//! - **Palm mutes** are the set's own note under a palm (`palm.rs`): a
//!   low-pass falling from the pick's click to a few harmonics of the
//!   note, and a level falling to −60 dB in 0.69 s. A track's palm mutes
//!   play on synthesisers of their own, whose sound goes through the
//!   palm's filter: rustysynth mixes its channels and has no controller
//!   for a filter. **Dead notes** end after 30 ms, much softer.
//! - **How a note is struck** (`pluck.rs`): fingers or a pick against
//!   what the set recorded, through the tone on a third pair of
//!   synthesisers; an upstroke's level and onset, through expression on
//!   its string's channel; a restrike's tick, added to the track.
//! - **Harmonics** sound at the harmonic's pitch (the timeline's key);
//!   natural, artificial and tapped ones on clean guitars play General
//!   MIDI's Guitar Harmonics (program 31). **Slapped and popped** notes on
//!   a bass play Slap Bass 1 and 2 (programs 36 and 37).
//! - **Fades**: a swell rises from silence over the note, a fade out
//!   falls over its second half (expression).
//! - Ghost notes, let ring, grace notes, strums, tremolo picking and
//!   trills come from the timeline as they are (softer, longer, earlier,
//!   repeated).
//!
//! rustysynth renders in blocks of 8 frames and starts a note at its next
//! block, so a note starts at most 7 frames after its event (0.15 ms at
//! 48 kHz, 0.16 ms at 44.1 kHz): the renderer declares that resolution.
//!
//! When everything stops at once (stop, seek, a loop's jump, a change of
//! speed), what sounds fades out over 2.5 ms instead of being cut, which
//! would click, while the notes that follow start at full level: each
//! track has a second synthesiser, and the one that sounded fades out while
//! the other takes over.
//!
//! Nothing here allocates, locks or waits once prepared: the synthesisers,
//! their voices and the scratch buffers are made in `Player::new`.

use std::sync::Arc;

use oxiguitar_plugin::audio::{
    Piece, PitchPoint, Prepare, PreparedTrack, RtEvent, RtEventKind, RtNote, attack, cents_at,
    flags, harmonic, sound,
};
use oxiguitar_plugin::{Error, ErrorKind, Renderer};
use rustysynth::{SoundFont, Synthesizer, SynthesizerSettings};

use crate::levels::Levels;
use crate::palm::{self, Mute};
use crate::pluck::{self, Calibration, Pluck, Strike, Tick, Tone, ToneFilter};
use crate::settings::Role;
use crate::sfz::maps::Map;
use crate::sfz::sampler::Sampler;

/// rustysynth's smallest block: notes start at most `BLOCK - 1` frames
/// late, and controllers change every `BLOCK` frames.
pub(crate) const BLOCK: usize = 8;

/// The most voices one track sounds at once (a note can take several: a
/// stereo pair, layers).
const POLYPHONY: usize = 128;

/// The most notes a renderer follows at once; later ones still sound but
/// can't be told apart when they end, so they end with their channel.
const NOTES: usize = 256;

/// The General MIDI drum channel (rustysynth's percussion channel).
const DRUM_CHANNEL: u8 = 9;

/// How long sound fades out when everything stops at once: 2.5 ms, the
/// rate over this.
const FADE_PER_SECOND: u32 = 400;

/// The pitch bend range, in semitones each way.
const BEND_RANGE: f64 = 24.0;

/// Vibrato: depth in cents and rate in hertz, for the fretting hand's and
/// the whammy bar's; and how long it takes to reach full depth.
const VIBRATO: (f64, f64) = (30.0, 5.5);
const WIDE_VIBRATO: (f64, f64) = (60.0, 4.5);
pub(crate) const VIBRATO_RISE: f64 = 0.1;

/// A note's vibrato, if it has one: its depth in cents and rate in hertz.
pub(crate) fn vibrato_of(note: &RtNote) -> Option<(f64, f64)> {
    if note.flags & flags::WIDE_VIBRATO != 0 {
        Some(WIDE_VIBRATO)
    } else if note.flags & flags::VIBRATO != 0 {
        Some(VIBRATO)
    } else {
        None
    }
}

/// How long a dead note sounds, in seconds of the score, and its velocity
/// against the written one.
const DEAD: (f64, f32) = (0.03, 0.6);

/// A note not picked that strikes its string (a hammer-on, a pull-off, or
/// one with nothing to carry on) starts this much softer: chosen by ear
/// against 85 % and against no new attack (Mateus, mateusrdp/oxiguitar#385).
const UNPICKED: f32 = 0.7;

/// How near, in cents, a ringing string must already sound to a note not
/// picked for that note to carry it on: a legato slide or a bend arrives
/// at the new pitch, while a hammer-on or a pull-off jumps to it.
const ARRIVED: f64 = 50.0;

/// Whether a string sounding `ringing` cents has reached a note not picked
/// at `target` cents (from the same key), so it carries on rather than
/// striking the string again.
pub(crate) fn arrived(ringing: f64, target: f64) -> bool {
    (ringing - target).abs() < ARRIVED
}

/// A fade's quietest point: −60 dB.
const FADE_FLOOR: f64 = 0.001;

/// MIDI messages, by their status byte, and the controllers used.
mod midi {
    pub(super) const CONTROL: i32 = 0xB0;
    pub(super) const PROGRAM: i32 = 0xC0;
    pub(super) const PITCH_BEND: i32 = 0xE0;
    pub(super) const BANK_SELECT: i32 = 0x00;
    pub(super) const DATA_ENTRY: i32 = 0x06;
    pub(super) const DATA_ENTRY_FINE: i32 = 0x26;
    pub(super) const EXPRESSION: i32 = 0x0B;
    pub(super) const RPN_FINE: i32 = 0x64;
    pub(super) const RPN: i32 = 0x65;
    /// The centre of pitch bend's 14 bits.
    pub(super) const BEND_CENTRE: i32 = 8192;
}

/// A track's layers of synthesisers, by index: the open strings', the
/// palm-muted ones' (heard through the palm), and the ones struck otherwise
/// than the set recorded them (heard through the tone, `pluck.rs`): rustysynth
/// mixes its channels and has no controller for a filter.
mod layer {
    pub(super) const OPEN: usize = 0;
    pub(super) const MUTED: usize = 1;
    pub(super) const TONED: usize = 2;
    pub(super) const COUNT: usize = 3;
}

/// General MIDI programs the effects switch to.
mod program {
    pub(super) const GUITAR_HARMONICS: u8 = 31;
    pub(super) const SLAP_BASS_1: u8 = 36;
    pub(super) const SLAP_BASS_2: u8 = 37;
}

/// A note sounding: which track and channel it went to, on which of the
/// track's synthesisers, and the key rustysynth plays it at (a note
/// carried on keeps the first one's).
#[derive(Clone, Copy, Debug)]
struct Sounding {
    id: u32,
    track: u16,
    channel: u8,
    /// Its layer of synthesisers ([`layer`]): the muted one for a palm mute
    /// or a note carrying one on.
    layer: usize,
    key: u8,
    /// Its end came, but a note not picked on its string takes it over in
    /// the same call.
    held: bool,
}

/// What a channel plays now, for its controllers.
#[derive(Clone, Copy, Debug)]
struct Voice {
    /// The note heard (the last one carried on, for its curve and flags).
    note: RtNote,
    /// Cents from the key rustysynth plays to the note's.
    offset: f64,
    /// The vibrato's phase, in radians, and its seconds so far.
    phase: f64,
    vibrating: f64,
    /// When it ends early (palm mute, dead note), in seconds of the score.
    cut: f64,
    /// When the palm mute it is (or carries on) started: its level falls
    /// from there.
    damped: Option<f64>,
    /// How it was struck: its onset rises from its note's start.
    strike: Strike,
}

/// A channel's state on the playing synthesiser.
#[derive(Clone, Copy, Debug)]
struct Channel {
    voice: Option<Voice>,
    /// The pitch bend and expression last sent.
    bend: i32,
    expression: i32,
    /// Its program now.
    program: u8,
}

impl Channel {
    const fn new(program: u8) -> Channel {
        Channel {
            voice: None,
            bend: midi::BEND_CENTRE,
            expression: 127,
            program,
        }
    }
}

/// One track's synthesisers and how it maps strings to channels.
struct Track {
    /// A pair for each [`layer`], the same channels and controllers on all.
    /// In each pair, `live` plays and the other fades out what sounded when
    /// everything last stopped at once.
    synths: [[Synthesizer; 2]; layer::COUNT],
    live: usize,
    /// Frames left of the other synthesiser's fade.
    fading: usize,
    /// The channel of each string, the highest string first; empty when
    /// the track has no strings.
    strings: Vec<u8>,
    /// The channel for notes without a string.
    channel: u8,
    /// The track's own program.
    program: u8,
    /// The live synthesisers' channels.
    channels: [Channel; 16],
    /// The palm on the muted pair: the last palm mute's, so a chord's
    /// lowest note keeps its body.
    palm: Mute,
    /// The tone on the toned pair: the fingers' on a set recorded with a
    /// plectrum, the plectrum's on one recorded with the fingers.
    tone: ToneFilter,
    /// The pick landing on its ringing string.
    tick: Tick,
    /// Which layers have played: a layer renders from then on, and a track
    /// that never uses one costs nothing more.
    heard: [bool; layer::COUNT],
}

impl Track {
    /// The live synthesiser of a [`layer`].
    fn synth(&mut self, layer: usize) -> &mut Synthesizer {
        &mut self.synths[layer][self.live]
    }

    /// Sends a MIDI message to both pairs' live synthesisers, so a note
    /// finds its channel as set whichever plays it.
    fn send(&mut self, channel: u8, command: i32, data1: i32, data2: i32) {
        let live = self.live;
        for pair in &mut self.synths {
            pair[live].process_midi_message(i32::from(channel), command, data1, data2);
        }
    }

    /// Everything stops at once: what sounds fades out over `fade`
    /// frames, on the synthesiser that played it, and the other takes
    /// over, its controllers as at the start.
    fn stop(&mut self, fade: usize) {
        let other = 1 - self.live;
        for pair in &mut self.synths {
            // A fade still going is cut short: it is quiet already.
            pair[other].note_off_all(true);
            pair[other].reset_all_controllers();
        }
        let previous = self.channels;
        self.live = other;
        self.fading = fade;
        for (c, was) in self.channels.iter_mut().zip(previous) {
            *c = Channel::new(was.program);
        }
        // Programs a note switched to go back to the track's.
        for c in 0..16u8 {
            self.set_program(c, self.program);
        }
    }

    fn set_program(&mut self, channel: u8, program: u8) {
        if channel == DRUM_CHANNEL || self.channels[usize::from(channel)].program == program {
            return;
        }
        self.channels[usize::from(channel)].program = program;
        self.send(channel, midi::PROGRAM, i32::from(program), 0);
    }

    fn send_bend(&mut self, channel: u8, cents: f64) {
        let steps = (cents / (BEND_RANGE * 100.0) * f64::from(midi::BEND_CENTRE)).round() as i32;
        let value = (midi::BEND_CENTRE + steps).clamp(0, 16383);
        let c = &mut self.channels[usize::from(channel)];
        if c.bend != value {
            c.bend = value;
            self.send(channel, midi::PITCH_BEND, value & 0x7F, value >> 7);
        }
    }

    fn send_expression(&mut self, channel: u8, value: i32) {
        let value = value.clamp(0, 127);
        let c = &mut self.channels[usize::from(channel)];
        if c.expression != value {
            c.expression = value;
            self.send(channel, midi::CONTROL, midi::EXPRESSION, value);
        }
    }

    /// Adds the next frames (at most `BLOCK`) of the layers that have
    /// played into `out_l` and `out_r`, the muted pair's through the palm and
    /// the toned pair's through the tone, then any tick; a fade, if one is
    /// going, falls over `fade` frames; `rate` frames a second.
    fn render(&mut self, out_l: &mut [f32], out_r: &mut [f32], fade: usize, rate: f32) {
        let n = out_l.len().min(out_r.len()).min(BLOCK);
        let other = 1 - self.live;
        // Scratch on the stack: a block is 8 frames.
        let (mut l, mut r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
        for (index, pair) in self.synths.iter_mut().enumerate() {
            if !self.heard[index] {
                continue;
            }
            let (mut sum_l, mut sum_r) = ([0.0f32; BLOCK], [0.0f32; BLOCK]);
            pair[self.live].render(&mut l[..n], &mut r[..n]);
            for i in 0..n {
                sum_l[i] += l[i];
                sum_r[i] += r[i];
            }
            if self.fading > 0 {
                pair[other].render(&mut l[..n], &mut r[..n]);
                for i in 0..n {
                    let gain = self.fading.saturating_sub(i) as f32 / fade as f32;
                    sum_l[i] += l[i] * gain;
                    sum_r[i] += r[i] * gain;
                }
            }
            match index {
                layer::MUTED => {
                    self.palm.advance(n, rate);
                    for i in 0..n {
                        out_l[i] += self.palm.run(0, sum_l[i]);
                        out_r[i] += self.palm.run(1, sum_r[i]);
                    }
                }
                layer::TONED => {
                    for i in 0..n {
                        out_l[i] += self.tone.run(0, sum_l[i]);
                        out_r[i] += self.tone.run(1, sum_r[i]);
                    }
                }
                _ => {
                    for i in 0..n {
                        out_l[i] += sum_l[i];
                        out_r[i] += sum_r[i];
                    }
                }
            }
        }
        self.tick.listen(&out_l[..n], &out_r[..n]);
        self.tick.add(&mut out_l[..n], &mut out_r[..n]);
        if self.fading > 0 {
            self.fading = self.fading.saturating_sub(n);
            if self.fading == 0 {
                for pair in &mut self.synths {
                    pair[other].note_off_all(true);
                }
            }
        }
    }

    /// The channel a note goes to.
    fn channel_of(&self, note: &RtNote) -> u8 {
        match (note.string as usize).checked_sub(1) {
            Some(s) if !self.strings.is_empty() => self.strings[s.min(self.strings.len() - 1)],
            _ => self.channel,
        }
    }

    /// The program a note plays: the track's, unless its effect has a
    /// General MIDI sound of its own.
    fn program_for(&self, note: &RtNote) -> u8 {
        let p = self.program;
        let clean_guitar = (24..=28).contains(&p);
        let bass = (32..=35).contains(&p);
        if note.sound == sound::HARMONIC
            && clean_guitar
            && matches!(
                note.harmonic,
                harmonic::NATURAL | harmonic::ARTIFICIAL | harmonic::TAPPED
            )
        {
            program::GUITAR_HARMONICS
        } else if bass && note.attack == attack::SLAPPED {
            program::SLAP_BASS_1
        } else if bass && note.attack == attack::POPPED {
            program::SLAP_BASS_2
        } else {
            p
        }
    }
}

/// A note's run of the pitch points: its curve, empty for a steady pitch.
pub(crate) fn run<'a>(pitch: &'a [PitchPoint], note: &RtNote) -> &'a [PitchPoint] {
    let start = note.pitch_start as usize;
    pitch
        .get(start..start.saturating_add(note.pitch_len as usize))
        .unwrap_or(&[])
}

/// A note's level at `t`: a swell rises from −60 dB to full over the note,
/// a fade out falls from full to −60 dB over its second half, a palm
/// mute started at `damped` falls from there, and its onset rises as it
/// was struck; full otherwise. As expression, whose square rustysynth
/// applies.
fn expression(note: &RtNote, t: f64, damped: Option<f64>, strike: &Strike) -> i32 {
    let len = (note.end - note.start).max(1e-6);
    let mut level = damped.map_or(1.0, |start| palm::level(t - start));
    level *= f64::from(strike.gain) * strike.onset(t - note.start);
    if note.flags & flags::FADE_IN != 0 {
        let p = ((t - note.start) / len).clamp(0.0, 1.0);
        level *= FADE_FLOOR.powf(1.0 - p);
    }
    if note.flags & flags::FADE_OUT != 0 {
        let half = note.start + len / 2.0;
        let p = ((t - half) / (len / 2.0)).clamp(0.0, 1.0);
        level *= FADE_FLOOR.powf(p);
    }
    (127.0 * level.sqrt()).round() as i32
}

/// What plays a track: a SoundFont through rustysynth, or an SFZ
/// instrument through our sampler.
pub(crate) enum Sound {
    Font(Arc<SoundFont>),
    Sfz(Arc<crate::sfz::Loaded>),
}

/// A track as it plays.
enum Part {
    Synth(Box<Track>),
    Sampler {
        sampler: Box<Sampler>,
        /// It has strings: a string sounds one note at a time.
        strings: bool,
        /// What OxiGuitar knows of the set: its articulations, its drums.
        map: Option<&'static Map>,
        /// The track's program: what the set was recorded struck with.
        program: u8,
        /// The pick landing on its ringing string.
        tick: Box<Tick>,
    },
}

/// What the score asks of a note, for an SFZ set's articulations.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Asked {
    Normal,
    Legato,
    PalmMute,
    Dead,
    Ghost,
}

fn asked(note: &RtNote) -> Asked {
    if note.sound == sound::DEAD {
        Asked::Dead
    } else if note.sound == sound::PALM_MUTE {
        Asked::PalmMute
    } else if note.attack == attack::LEGATO {
        Asked::Legato
    } else if note.flags & flags::GHOST != 0 {
        Asked::Ghost
    } else {
        Asked::Normal
    }
}

/// Starts an SFZ note: its drum's key, its articulation from the set's
/// map (recorded hammer-ons and pull-offs where the set has them: they
/// sound more natural, Mateus, 26 Oct 2026), or else the SoundFont path's
/// treatment (a dead note ended early and softer, a note not picked
/// carrying on its string); a palm mute is damped either way.
fn sampler_note_on(
    sampler: &mut Sampler,
    strings: bool,
    map: Option<&Map>,
    note: &RtNote,
    pitch: &[PitchPoint],
    pluck: Pluck,
) {
    let mut n = *note;
    if let Some(map) = map {
        let Some((key, controller)) = map.key(n.key) else {
            return;
        };
        n.key = key;
        if let Some((cc, value)) = controller {
            sampler.set_controller(cc, value);
        }
    }
    let what = asked(note);
    let articulation = map.and_then(|m| match what {
        Asked::PalmMute => m.palm_mute,
        Asked::Dead => m.dead,
        Asked::Ghost => m.ghost,
        Asked::Legato => m.legato,
        _ => None,
    });
    if what == Asked::Legato && strings && articulation.is_none() && sampler.carry(&n, pitch) {
        return;
    }
    // Dead notes softer as on the SoundFont path, whoever plays them: a
    // set's own staccato is often its loudest sample (Black and Green's
    // peak near 0 dBFS, its ordinary notes near −15); and ended early where
    // the set has no articulation of its own for them.
    let (cut, scale) = match (articulation.is_some(), what) {
        (true, Asked::Dead) => (f64::INFINITY, DEAD.1),
        (false, Asked::PalmMute) => (n.start + palm::LENGTH, 1.0),
        (false, Asked::Dead) => (n.start + DEAD.0, DEAD.1),
        (false, Asked::Legato) => (f64::INFINITY, UNPICKED),
        _ => (f64::INFINITY, 1.0),
    };
    if let Some(a) = articulation.or_else(|| map.and_then(|m| m.normal)) {
        if let Some(key) = a.switch {
            sampler.set_switch(key);
        }
        for &(cc, value) in a.controllers {
            sampler.set_controller(cc, value);
        }
    }
    n.velocity = (f32::from(n.velocity) * scale).round().clamp(1.0, 127.0) as u8;
    if strings {
        // A string sounds one note: a new one ends the one before.
        sampler.end_string(n.string, pitch);
    }
    // The palm damps a palm mute's highs whoever plays it: a set's own
    // articulation for it (Black and Green's controller 70) only shortens
    // it, so its level falls only where the set has none.
    let mute =
        (what == Asked::PalmMute).then(|| Mute::new(f64::from(note.key), articulation.is_none()));
    sampler.note_on(&n, pitch, cut, mute, pluck);
}

/// How `note` is struck on a track of `program`, by `c`'s numbers: a note
/// not picked (hammered, tapped, slapped) is no stroke.
fn struck(note: &RtNote, program: u8, c: &Calibration) -> Strike {
    if note.attack == attack::PICKED {
        Strike::of(note, program, c)
    } else {
        Strike::AS_RECORDED
    }
}

/// A prepared instrument.
pub(crate) struct Player {
    tracks: Vec<Part>,
    /// The notes sounding, in the order they started.
    sounding: [Option<Sounding>; NOTES],
    /// The frames a fade lasts.
    fade: usize,
    /// Frames a second.
    rate: f64,
    /// The numbers notes are struck by.
    calibration: Calibration,
    /// The Sound Sets rows' levels, which the window moves while playing.
    levels: Arc<Levels>,
    /// Each track's row and the gain its last block ended at.
    gains: Vec<(Role, f32)>,
    /// The share of the way a gain glides each frame ([`GLIDE`]).
    glide: f32,
}

impl std::fmt::Debug for Player {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Player")
            .field("tracks", &self.tracks.len())
            .finish_non_exhaustive()
    }
}

/// The channels for a track with `strings` strings: 0 upwards, past the
/// drum channel. A track has at most 15 strings' channels; more strings
/// share the last.
fn string_channels(strings: usize) -> Vec<u8> {
    (0u8..16)
        .filter(|&c| c != DRUM_CHANNEL)
        .chain(std::iter::repeat(15))
        .take(strings)
        .collect()
}

/// Whether, among `events` from `from` on, a note not picked starts on
/// `note`'s string of its track: then `note`'s end is carried on rather
/// than ended.
fn carried_on(events: &[RtEvent], note: &RtNote) -> bool {
    note.string > 0
        && events.iter().any(|e| {
            e.kind == RtEventKind::NOTE_ON
                && e.note.attack == attack::LEGATO
                && e.note.track == note.track
                && e.note.string == note.string
        })
}

/// How fast a track's gain follows its row's level: a level moved while
/// playing glides there (most of the way in this many seconds), without a
/// click, however far the slider jumps.
const GLIDE: f64 = 0.02;

/// Scales a block by a gain gliding from `from` towards `to`, each frame a
/// share `glide` of the way; returns where it ended.
fn apply_gain(left: &mut [f32], right: &mut [f32], from: f32, to: f32, glide: f32) -> f32 {
    if from == to {
        if to != 1.0 {
            for (l, r) in left.iter_mut().zip(right.iter_mut()) {
                *l *= to;
                *r *= to;
            }
        }
        return to;
    }
    let mut g = from;
    for (l, r) in left.iter_mut().zip(right.iter_mut()) {
        g += (to - g) * glide;
        *l *= g;
        *r *= g;
    }
    // Close enough to stop gliding (a thousandth of a decibel).
    if (g - to).abs() <= to * 1e-4 { to } else { g }
}

impl Player {
    /// Gets ready to play `prepare.tracks`, each with its `sounds`:
    /// synthesisers at `prepare.rate`, set to each track's program, or an
    /// SFZ instrument's sampler.
    pub(crate) fn new(
        prepare: &Prepare,
        sounds: &[Sound],
        calibration: Calibration,
    ) -> Result<Player, Error> {
        let mut settings = SynthesizerSettings::new(prepare.rate as i32);
        settings.block_size = BLOCK;
        settings.maximum_polyphony = POLYPHONY;
        // Dry: the sound is the instrument's, and a track's effects (the
        // amp, M4 slice 5) come after it.
        settings.enable_reverb_and_chorus = false;
        if sounds.len() != prepare.tracks.len() {
            return Err(Error::new(ErrorKind::Failed, "a sound set for each track"));
        }
        let tracks = prepare
            .tracks
            .iter()
            .zip(sounds)
            .enumerate()
            .map(|(i, (t, sound))| match sound {
                Sound::Font(font) => Ok(Part::Synth(Box::new(track(
                    t,
                    font,
                    &settings,
                    &calibration,
                )?))),
                Sound::Sfz(sfz) => {
                    let strings = !t.percussion && !t.tuning.is_empty();
                    // Each track's own random numbers, the same on every
                    // play: renders are repeatable.
                    let sampler = Sampler::new(
                        sfz.clone(),
                        prepare.rate,
                        0x9E37_79B9_7F4A_7C15 ^ (i as u64 + 1),
                    );
                    Ok(Part::Sampler {
                        program: t.program.min(127),
                        tick: Box::new(Tick::new(f64::from(prepare.rate.max(1)), &calibration)),
                        map: crate::sfz::maps::for_instrument(&sfz.instrument.path),
                        sampler: Box::new(if strings {
                            sampler.for_strings()
                        } else {
                            sampler
                        }),
                        strings,
                    })
                }
            })
            .collect::<Result<Vec<_>, Error>>()?;
        let levels = Arc::new(Levels::default());
        let gains = prepare
            .tracks
            .iter()
            .map(|t| {
                let role = Role::of(t);
                (role, levels.gain(role))
            })
            .collect();
        Ok(Player {
            tracks,
            sounding: [None; NOTES],
            fade: (prepare.rate / FADE_PER_SECOND).max(1) as usize,
            rate: f64::from(prepare.rate.max(1)),
            calibration,
            levels,
            gains,
            glide: (1.0 - (-1.0 / (GLIDE * f64::from(prepare.rate.max(1)))).exp()) as f32,
        })
    }

    /// Plays each track at its Sound Sets row's level in `levels`, as it
    /// is now and as it moves while playing.
    pub(crate) fn with_levels(mut self, levels: Arc<Levels>) -> Player {
        for (role, now) in &mut self.gains {
            *now = levels.gain(*role);
        }
        self.levels = levels;
        self
    }

    fn note_on(&mut self, note: &RtNote, pitch: &[PitchPoint]) {
        let track = match self.tracks.get_mut(note.track as usize) {
            Some(Part::Synth(track)) => track,
            Some(Part::Sampler {
                sampler,
                strings,
                map,
                program,
                tick,
            }) => {
                let strike = struck(note, *program, &self.calibration);
                if strike.tick > 0.0 {
                    tick.strike(note.key, strike.tick);
                }
                let pluck = Pluck::new(strike, self.rate as f32, &self.calibration);
                sampler_note_on(sampler, *strings, *map, note, pitch, pluck);
                return;
            }
            None => return,
        };
        let channel = track.channel_of(note);
        let on_string = !track.strings.is_empty() && note.string > 0;
        let muted = note.sound == sound::PALM_MUTE;
        let strike = struck(note, track.program, &self.calibration);
        let layer = if muted {
            layer::MUTED
        } else if strike.tone != Tone::Set {
            layer::TONED
        } else {
            layer::OPEN
        };
        let cut = match note.sound {
            sound::PALM_MUTE => note.start + palm::LENGTH,
            sound::DEAD => note.start + DEAD.0,
            _ => f64::INFINITY,
        };
        let damped = muted.then_some(note.start);
        // Not picked, where the string already sounds its pitch (a legato
        // slide's end): carry on the note sounding on the string.
        if on_string && note.attack == attack::LEGATO {
            let base = self
                .sounding
                .iter_mut()
                .flatten()
                .find(|s| s.track == note.track as u16 && s.channel == channel);
            if let Some(s) = base {
                let offset = (f64::from(note.key) - f64::from(s.key)) * 100.0;
                let target = offset + cents_at(run(pitch, note), note.start);
                let reached = track.channels[usize::from(channel)].voice.is_some_and(|v| {
                    arrived(v.offset + cents_at(run(pitch, &v.note), note.start), target)
                });
                if offset.abs() <= BEND_RANGE * 100.0 && reached {
                    s.id = note.id;
                    s.held = false;
                    let c = &mut track.channels[usize::from(channel)];
                    let (phase, vibrating) = c.voice.map_or((0.0, 0.0), |v| (v.phase, v.vibrating));
                    // A palm mute carried on stays under the palm.
                    let (cut, damped) = match c.voice.and_then(|v| v.damped.map(|d| (v.cut, d))) {
                        Some((cut, start)) => (cut, Some(start)),
                        None => (cut, damped),
                    };
                    // Not struck: no onset of its own.
                    c.voice = Some(Voice {
                        note: *note,
                        offset,
                        phase,
                        vibrating,
                        cut,
                        damped,
                        strike: Strike::AS_RECORDED,
                    });
                    return;
                }
            }
        }
        if on_string {
            // A string sounds one note: a new one ends the one before.
            for s in self.sounding.iter_mut() {
                if let Some(old) = *s
                    && old.track == note.track as u16
                    && old.channel == channel
                {
                    track
                        .synth(old.layer)
                        .note_off(i32::from(channel), i32::from(old.key));
                    *s = None;
                }
            }
        }
        let scale = match note.sound {
            sound::DEAD => DEAD.1,
            _ if note.attack == attack::LEGATO => UNPICKED,
            _ => 1.0,
        };
        let velocity = (f32::from(note.velocity) * scale).round().clamp(1.0, 127.0) as i32;
        if channel != DRUM_CHANNEL {
            let program = track.program_for(note);
            track.set_program(channel, program);
            // The channel's pitch and level as the note starts.
            track.send_bend(channel, cents_at(run(pitch, note), note.start));
            track.send_expression(channel, expression(note, note.start, damped, &strike));
            track.channels[usize::from(channel)].voice = Some(Voice {
                note: *note,
                offset: 0.0,
                phase: 0.0,
                vibrating: 0.0,
                cut,
                damped,
                strike,
            });
        }
        if muted {
            // The pick strikes under the palm: its filter opens to the
            // click, keyed to the lowest palm mute sounding on the track.
            let lowest = self
                .sounding
                .iter()
                .flatten()
                .filter(|s| s.track == note.track as u16 && s.layer == layer::MUTED)
                .map(|s| s.key)
                .fold(note.key, u8::min);
            track.palm.strike(f64::from(lowest));
        }
        if strike.tick > 0.0 {
            track.tick.strike(note.key, strike.tick);
        }
        track.heard[layer] = true;
        track
            .synth(layer)
            .note_on(i32::from(channel), i32::from(note.key), velocity);
        let sounding = Sounding {
            id: note.id,
            track: note.track as u16,
            channel,
            layer,
            key: note.key,
            held: false,
        };
        if let Some(free) = self.sounding.iter_mut().find(|s| s.is_none()) {
            *free = Some(sounding);
        }
    }

    /// Ends the note `id`, unless another note of the same key on its
    /// channel still sounds (rustysynth would end both).
    fn end(&mut self, i: usize) {
        let Some(ending) = self.sounding[i].take() else {
            return;
        };
        let shared = self.sounding.iter().flatten().any(|s| {
            s.track == ending.track
                && s.channel == ending.channel
                && s.layer == ending.layer
                && s.key == ending.key
        });
        if let Some(Part::Synth(track)) = self.tracks.get_mut(usize::from(ending.track)) {
            let c = &mut track.channels[usize::from(ending.channel)];
            if c.voice.is_some_and(|v| v.note.id == ending.id) {
                c.voice = None;
            }
            if !shared {
                track
                    .synth(ending.layer)
                    .note_off(i32::from(ending.channel), i32::from(ending.key));
            }
        }
    }

    fn note_off(&mut self, note: &RtNote, later: &[RtEvent], pitch: &[PitchPoint]) {
        if let Some(Part::Sampler {
            sampler, strings, ..
        }) = self.tracks.get_mut(note.track as usize)
        {
            if *strings && carried_on(later, note) {
                sampler.hold(note.id);
            } else {
                sampler.note_off(note.id, pitch);
            }
            return;
        }
        let Some(i) = self
            .sounding
            .iter()
            .position(|s| s.is_some_and(|s| s.id == note.id))
        else {
            // Already ended by a later note on its string, or early (palm
            // mute, dead note), or never followed: nothing to end.
            return;
        };
        if carried_on(later, note) {
            if let Some(s) = &mut self.sounding[i] {
                s.held = true;
            }
            return;
        }
        self.end(i);
    }

    fn all_off(&mut self) {
        self.sounding = [None; NOTES];
        for t in &mut self.tracks {
            match t {
                Part::Synth(t) => t.stop(self.fade),
                Part::Sampler { sampler, .. } => sampler.stop(),
            }
        }
    }

    /// Every channel's pitch and level at `t` (seconds of the score), and
    /// the notes that end early ending; `seconds` of sound go by until the
    /// next update.
    fn update(&mut self, pitch: &[PitchPoint], t: f64, seconds: f64) {
        for ti in 0..self.tracks.len() {
            if let Part::Sampler { sampler, .. } = &mut self.tracks[ti] {
                sampler.update(pitch, t, seconds);
                continue;
            }
            for c in 0..16u8 {
                let Part::Synth(track) = &self.tracks[ti] else {
                    break;
                };
                let Some(mut v) = track.channels[usize::from(c)].voice else {
                    continue;
                };
                if t >= v.cut {
                    if let Some(i) = self
                        .sounding
                        .iter()
                        .position(|s| s.is_some_and(|s| s.id == v.note.id))
                    {
                        self.end(i);
                    }
                    if let Part::Synth(track) = &mut self.tracks[ti] {
                        track.channels[usize::from(c)].voice = None;
                    }
                    continue;
                }
                let curve = run(pitch, &v.note);
                let mut cents = v.offset + cents_at(curve, t);
                if let Some((depth, hz)) = vibrato_of(&v.note) {
                    let rise = (v.vibrating / VIBRATO_RISE).min(1.0);
                    cents += depth * rise * v.phase.sin();
                    v.phase =
                        (v.phase + std::f64::consts::TAU * hz * seconds) % std::f64::consts::TAU;
                    v.vibrating += seconds;
                }
                if let Part::Synth(track) = &mut self.tracks[ti] {
                    track.send_bend(c, cents);
                    track.send_expression(c, expression(&v.note, t, v.damped, &v.strike));
                    track.channels[usize::from(c)].voice = Some(v);
                }
            }
        }
    }
}

/// The synthesisers for `t`, with every channel it uses set to its program
/// and, for strings, a pitch bend range of `BEND_RANGE`.
fn track(
    t: &PreparedTrack,
    font: &Arc<SoundFont>,
    settings: &SynthesizerSettings,
    calibration: &Calibration,
) -> Result<Track, Error> {
    let synth = || {
        Synthesizer::new(font, settings)
            .map_err(|e| Error::new(ErrorKind::Failed, format!("the synthesiser: {e}")))
    };
    let mut synths = [
        [synth()?, synth()?],
        [synth()?, synth()?],
        [synth()?, synth()?],
    ];
    let (strings, channel) = if t.percussion {
        (Vec::new(), DRUM_CHANNEL)
    } else if t.tuning.is_empty() {
        (Vec::new(), 0)
    } else {
        (string_channels(t.tuning.len()), 0)
    };
    let program = t.program.min(127);
    let mut used: Vec<u8> = strings.clone();
    used.push(channel);
    used.sort_unstable();
    used.dedup();
    for synth in synths.iter_mut().flatten() {
        for &c in &used {
            let c = i32::from(c);
            if c != i32::from(DRUM_CHANNEL) {
                synth.process_midi_message(c, midi::CONTROL, midi::BANK_SELECT, 0);
                // Pitch bend range (registered parameter 0): BEND_RANGE
                // semitones.
                synth.process_midi_message(c, midi::CONTROL, midi::RPN, 0);
                synth.process_midi_message(c, midi::CONTROL, midi::RPN_FINE, 0);
                synth.process_midi_message(c, midi::CONTROL, midi::DATA_ENTRY, BEND_RANGE as i32);
                synth.process_midi_message(c, midi::CONTROL, midi::DATA_ENTRY_FINE, 0);
            }
            // On the drum channel rustysynth plays bank 128, and the
            // program is the kit (0, the standard kit, for Guitar Pro's).
            synth.process_midi_message(c, midi::PROGRAM, i32::from(program), 0);
        }
    }
    Ok(Track {
        synths,
        live: 0,
        fading: 0,
        strings,
        channel,
        program,
        channels: [Channel::new(program); 16],
        // Its key until the first palm mute strikes: the lowest string.
        palm: Mute::new(
            f64::from(t.tuning.iter().copied().min().unwrap_or(40)),
            false,
        ),
        tone: ToneFilter::new(
            if pluck::recorded_with_fingers(program) {
                Tone::Plectrum
            } else {
                Tone::Flesh
            },
            settings.sample_rate as f32,
            calibration,
        ),
        tick: Tick::new(f64::from(settings.sample_rate), calibration),
        heard: [true, false, false],
    })
}

impl Renderer for Player {
    fn render(&mut self, piece: &mut Piece<'_, '_>) {
        let events = piece.events();
        // The pitch curves, as a whole: the notes' runs of it.
        let pitch = piece.pitch();
        for (i, e) in events.iter().enumerate() {
            match e.kind {
                RtEventKind::NOTE_ON => self.note_on(&e.note, pitch),
                RtEventKind::NOTE_OFF => self.note_off(&e.note, &events[i + 1..], pitch),
                RtEventKind::ALL_OFF => self.all_off(),
                _ => {}
            }
        }
        // Ends held for a note to carry them on that didn't.
        for i in 0..NOTES {
            if self.sounding[i].is_some_and(|s| s.held) {
                self.end(i);
            }
        }
        for part in &mut self.tracks {
            if let Part::Sampler { sampler, .. } = part {
                sampler.end_pending(pitch);
            }
        }
        let frames = piece.frames();
        let (time, step) = (piece.time(), piece.step());
        let (fade, rate) = (self.fade, self.rate as f32);
        let mut f = 0;
        while f < frames {
            let n = (frames - f).min(BLOCK);
            self.update(pitch, time + f as f64 * step, n as f64 / self.rate);
            for (slot, part) in self.tracks.iter_mut().enumerate() {
                let Some((out_l, out_r)) = piece.track(slot) else {
                    continue;
                };
                let (out_l, out_r) = (&mut out_l[f..f + n], &mut out_r[f..f + n]);
                match part {
                    Part::Synth(t) => t.render(out_l, out_r, fade, rate),
                    Part::Sampler { sampler, tick, .. } => {
                        sampler.render(out_l, out_r);
                        tick.listen(out_l, out_r);
                        tick.add(out_l, out_r);
                    }
                }
                if let Some((role, now)) = self.gains.get_mut(slot) {
                    *now = apply_gain(out_l, out_r, *now, self.levels.gain(*role), self.glide);
                }
            }
            f += n;
        }
    }

    fn resolution(&self) -> u32 {
        (BLOCK - 1) as u32
    }
}

#[cfg(test)]
mod tests {
    use oxiguitar_plugin::api::class::InstrumentClass;
    use oxiguitar_plugin::api::message::TrackInfo;
    use oxiguitar_plugin::audio::RtEvent;

    use super::*;

    impl Player {
        fn synth(&self, i: usize) -> &Track {
            match &self.tracks[i] {
                Part::Synth(t) => t,
                Part::Sampler { .. } => panic!("track {i} is a sampler"),
            }
        }
    }

    fn font() -> Arc<SoundFont> {
        let bytes = crate::sf2::test_set();
        Arc::new(SoundFont::new(&mut std::io::Cursor::new(bytes)).unwrap())
    }

    fn guitar() -> PreparedTrack {
        PreparedTrack {
            info: TrackInfo {
                index: 0,
                name: "Guitar".into(),
                class: InstrumentClass::Fretted,
            },
            program: 29,
            percussion: false,
            tuning: vec![64, 59, 55, 50, 45, 40],
            capo: 0,
            settings: "{}".into(),
        }
    }

    fn prepare(tracks: Vec<PreparedTrack>) -> Prepare {
        Prepare {
            instrument: "soundfont".into(),
            rate: 48_000,
            frames: 256,
            tracks,
        }
    }

    fn note(id: u32, string: u8, key: u8) -> RtNote {
        RtNote {
            id,
            key,
            string,
            velocity: 100,
            ..RtNote::default()
        }
    }

    /// Renders `frames` frames of one track with `events`; returns left.
    fn render(p: &mut Player, events: &[RtEvent], frames: usize) -> Vec<f32> {
        let (mut l, mut r) = (vec![0.0; frames], vec![0.0; frames]);
        {
            let mut out = [&mut l[..], &mut r[..]];
            p.render(&mut Piece::new(
                events,
                &[],
                0.0,
                1.0 / 48_000.0,
                frames,
                &mut out,
            ));
        }
        l
    }

    fn on(n: RtNote) -> RtEvent {
        RtEvent {
            kind: RtEventKind::NOTE_ON,
            note: n,
        }
    }

    fn off(n: RtNote) -> RtEvent {
        RtEvent {
            kind: RtEventKind::NOTE_OFF,
            note: n,
        }
    }

    /// Plays `script` (events at their times, in seconds) for `seconds`
    /// of one guitar track, with `pitch` as the timeline's pitch points;
    /// returns the left channel and the player.
    fn play(
        script: &[(f64, RtEvent)],
        pitch: &[PitchPoint],
        seconds: f64,
        program: u8,
    ) -> (Vec<f32>, Player) {
        let mut t = guitar();
        t.program = program;
        play_with(script, pitch, seconds, t, Sound::Font(font()))
    }

    /// `play`, for track `t` played by `sound`.
    fn play_with(
        script: &[(f64, RtEvent)],
        pitch: &[PitchPoint],
        seconds: f64,
        t: PreparedTrack,
        sound: Sound,
    ) -> (Vec<f32>, Player) {
        let mut p = Player::new(&prepare(vec![t]), &[sound], Calibration::default()).unwrap();
        let step = 1.0 / 48_000.0;
        let total = (seconds * 48_000.0) as usize;
        let mut out = Vec::with_capacity(total);
        let mut at = 0usize;
        let mut next = 0;
        while at < total {
            let now = at as f64 * step;
            let mut events = Vec::new();
            while next < script.len() && script[next].0 <= now + 1e-9 {
                events.push(script[next].1);
                next += 1;
            }
            // Up to the next event, at most 256 frames.
            let until = script
                .get(next)
                .map_or(total, |(t, _)| ((t / step).round() as usize).max(at + 1));
            let n = (until - at).min(256).min(total - at);
            let (mut l, mut r) = (vec![0.0; n], vec![0.0; n]);
            {
                let mut bufs = [&mut l[..], &mut r[..]];
                p.render(&mut Piece::new(&events, pitch, now, step, n, &mut bufs));
            }
            out.extend_from_slice(&l);
            at += n;
        }
        (out, p)
    }

    /// The frequency of `sound` from `from` to `to` seconds, by rising zero
    /// crossings.
    fn hz(sound: &[f32], from: f64, to: f64) -> f64 {
        let part = &sound[(from * 48_000.0) as usize..(to * 48_000.0) as usize];
        let crossings = part
            .windows(2)
            .filter(|w| w[0] < 0.0 && w[1] >= 0.0)
            .count();
        crossings as f64 / (to - from)
    }

    fn peak(sound: &[f32], from: f64, to: f64) -> f32 {
        sound[(from * 48_000.0) as usize..(to * 48_000.0) as usize]
            .iter()
            .fold(0f32, |m, v| m.max(v.abs()))
    }

    #[test]
    fn a_bend_moves_the_strings_pitch() {
        // The test set's sine sounds 480 Hz at key 70.506; key 69 is 440 Hz.
        let pitch = [
            PitchPoint {
                time: 0.1,
                cents: 0,
            },
            PitchPoint {
                time: 0.2,
                cents: 1200,
            },
        ];
        let mut a = note(1, 1, 69);
        a.end = 1.0;
        a.pitch_len = 2;
        let (sound, _) = play(&[(0.0, on(a))], &pitch, 0.5, 29);
        let (low, high) = (hz(&sound, 0.0, 0.1), hz(&sound, 0.3, 0.5));
        assert!((low - 440.0).abs() < 15.0, "{low}");
        assert!((high - 880.0).abs() < 20.0, "{high}");
    }

    /// A, then a note not picked a tone up, B, at 0.2 s; with `slide`,
    /// A slides up to B over its last tenth of a second first.
    fn a_then_b_not_picked(slide: bool) -> (Vec<(f64, RtEvent)>, Vec<PitchPoint>) {
        let mut a = note(1, 1, 69);
        a.end = 0.2;
        let mut pitch = Vec::new();
        if slide {
            pitch = vec![
                PitchPoint {
                    time: 0.1,
                    cents: 0,
                },
                PitchPoint {
                    time: 0.2,
                    cents: 200,
                },
            ];
            a.pitch_len = 2;
        }
        let mut b = note(2, 1, 71);
        b.start = 0.2;
        b.end = 0.5;
        b.attack = attack::LEGATO;
        (vec![(0.0, on(a)), (0.2, off(a)), (0.2, on(b))], pitch)
    }

    #[test]
    fn a_hammer_on_strikes_the_string_again_softer() {
        let (script, pitch) = a_then_b_not_picked(false);
        let (sound, p) = play(&script, &pitch, 0.45, 29);
        let s: Vec<_> = p.sounding.iter().flatten().collect();
        assert_eq!(s.len(), 1);
        // A note of its own at its key (#385): a trill's or a mordent's
        // notes each have an attack, not one ringing note bent about.
        assert_eq!((s[0].id, s[0].key), (2, 71));
        let up = hz(&sound, 0.25, 0.45);
        assert!((up - 493.9).abs() < 15.0, "{up}");
    }

    #[test]
    fn a_legato_slide_carries_on_the_strings_note() {
        let (script, pitch) = a_then_b_not_picked(true);
        let (sound, p) = play(&script, &pitch, 0.45, 29);
        let s: Vec<_> = p.sounding.iter().flatten().collect();
        assert_eq!(s.len(), 1);
        // The slide reached B: the same voice goes on, a tone up.
        assert_eq!((s[0].id, s[0].key), (2, 69));
        let up = hz(&sound, 0.25, 0.45);
        assert!((up - 493.9).abs() < 15.0, "{up}");
        // No new attack: no silence and no jump in level at the change.
        assert!(peak(&sound, 0.2, 0.21) > peak(&sound, 0.15, 0.2) * 0.8);
    }

    #[test]
    fn a_hammer_on_with_nothing_to_carry_on_starts_softer() {
        let mut picked = note(1, 1, 69);
        picked.end = 0.5;
        let mut hammered = picked;
        hammered.attack = attack::LEGATO;
        let (a, _) = play(&[(0.0, on(picked))], &[], 0.2, 29);
        let (b, _) = play(&[(0.0, on(hammered))], &[], 0.2, 29);
        assert!(peak(&b, 0.1, 0.2) < peak(&a, 0.1, 0.2) * 0.85);
    }

    /// The largest step between frames from `from` to `to` seconds: a
    /// sound's highs, which it weighs by their frequency.
    fn highs(sound: &[f32], from: f64, to: f64) -> f32 {
        sound[(from * 48_000.0) as usize..(to * 48_000.0) as usize]
            .windows(2)
            .fold(0f32, |m, w| m.max((w[1] - w[0]).abs()))
    }

    #[test]
    fn a_palm_mute_starts_as_hard_as_written_falls_away_and_ends() {
        let mut open = note(1, 6, 40);
        open.end = 1.0;
        let mut muted = open;
        muted.sound = sound::PALM_MUTE;
        let (open, _) = play(&[(0.0, on(open))], &[], 1.0, 29);
        let (sound, p) = play(&[(0.0, on(muted))], &[], 1.0, 29);
        // The pick strikes as hard (the low E's fundamental passes the
        // palm), then the level falls: 26 dB down after 0.3 s.
        assert!(peak(&sound, 0.0, 0.02) > 0.8 * peak(&open, 0.0, 0.02));
        assert!(peak(&sound, 0.3, 0.4) < 0.1 * peak(&open, 0.3, 0.4));
        // Over after `palm::LENGTH` and the set's release.
        assert!(peak(&sound, 0.8, 1.0) < 1e-4);
        assert_eq!(p.sounding.iter().flatten().count(), 0);
    }

    #[test]
    fn a_palm_mutes_highs_go_and_its_lowest_note_keeps_its_body() {
        // E2 on the sixth string and E7 on the first, both under the palm:
        // the filter closes to E2's sixth harmonic, so E7 (2.6 kHz) goes.
        let chord = |sound: u8| {
            let mut low = note(1, 6, 40);
            let mut high = note(2, 1, 100);
            low.end = 1.0;
            high.end = 1.0;
            low.sound = sound;
            high.sound = sound;
            play(&[(0.0, on(low)), (0.0, on(high))], &[], 0.2, 29).0
        };
        let open = chord(sound::NORMAL);
        let muted = chord(sound::PALM_MUTE);
        assert!(
            // What is left is the low E's own step, at the palm's level.
            highs(&muted, 0.1, 0.2) < 0.02 * highs(&open, 0.1, 0.2),
            "{} against {}",
            highs(&muted, 0.1, 0.2),
            highs(&open, 0.1, 0.2)
        );
        // The low E sounds on, at the palm's level.
        let level = palm::level(0.15) as f32;
        assert!(peak(&muted, 0.1, 0.2) > 0.3 * level * peak(&open, 0.1, 0.2));
    }

    #[test]
    fn a_track_without_palm_mutes_or_other_strokes_renders_only_its_open_pair() {
        let mut a = note(1, 1, 69);
        a.end = 0.5;
        let (_, p) = play(&[(0.0, on(a)), (0.5, off(a))], &[], 0.6, 29);
        assert_eq!(p.synth(0).heard, [true, false, false]);
        // Picked down and up with a plectrum, as a steel set was recorded:
        // still the open pair alone.
        a.flags = flags::UPSTROKE;
        let (_, p) = play(&[(0.0, on(a)), (0.5, off(a))], &[], 0.6, 29);
        assert_eq!(p.synth(0).heard, [true, false, false]);
    }

    /// The sum of squares of `sound` from `from` to `to` seconds.
    fn energy(sound: &[f32], from: f64, to: f64) -> f32 {
        sound[(from * 48_000.0) as usize..(to * 48_000.0) as usize]
            .iter()
            .map(|v| v * v)
            .sum()
    }

    #[test]
    fn an_upstroke_starts_softer_than_a_downstroke() {
        let render = |stroke: u16| {
            let mut a = note(1, 1, 69);
            a.end = 0.5;
            a.flags = stroke;
            play(&[(0.0, on(a))], &[], 0.3, 29).0
        };
        let (down, up) = (render(flags::DOWNSTROKE), render(flags::UPSTROKE));
        // A downstroke is the set's own note.
        assert_eq!(down, render(0));
        // About 1.5 dB down once sounding, and slower out of the start.
        let ratio = peak(&up, 0.1, 0.2) / peak(&down, 0.1, 0.2);
        assert!((0.78..0.9).contains(&ratio), "{ratio}");
        let start = energy(&up, 0.0, 0.001) / energy(&down, 0.0, 0.001);
        assert!(start < 0.5 * ratio * ratio, "{start}");
    }

    #[test]
    fn fingers_play_on_a_toned_layer_where_the_set_was_picked() {
        let fingered = |program: u8, finger: u8| {
            let mut a = note(1, 1, 69);
            a.end = 0.5;
            a.flags = flags::with_finger(flags::UPSTROKE, Some(finger));
            play(&[(0.0, on(a))], &[], 0.1, program).1
        };
        // A steel guitar's set was picked: a finger sounds through flesh's
        // tone. A nylon guitar's was fingered: as recorded.
        assert_eq!(fingered(25, 1).synth(0).heard, [true, false, true]);
        assert_eq!(fingered(24, 1).synth(0).heard, [true, false, false]);
        // A plectrum on the nylon guitar: through the plectrum's tone.
        let mut a = note(1, 1, 69);
        a.end = 0.5;
        a.flags = flags::DOWNSTROKE;
        let (_, p) = play(&[(0.0, on(a))], &[], 0.1, 24);
        assert_eq!(p.synth(0).heard, [true, false, true]);
    }

    #[test]
    fn a_restrike_ticks_as_the_pick_lands_on_the_ringing_string() {
        let render = |again: u16| {
            let mut a = note(1, 1, 69);
            a.end = 0.25;
            a.flags = flags::DOWNSTROKE;
            let mut b = note(2, 1, 69);
            b.start = 0.25;
            b.end = 0.5;
            b.flags = flags::DOWNSTROKE | again;
            play(&[(0.0, on(a)), (0.25, off(a)), (0.25, on(b))], &[], 0.4, 29).0
        };
        let (plain, restruck) = (render(0), render(flags::RESTRIKE));
        // Before it, the same; at it, a tick about 12 dB under what rang,
        // gone within 5 ms.
        assert_eq!(plain[..12_000], restruck[..12_000]);
        let tick: Vec<f32> = plain.iter().zip(&restruck).map(|(a, b)| b - a).collect();
        let ratio = peak(&tick, 0.25, 0.255) / peak(&plain, 0.2, 0.25);
        assert!((0.12..0.4).contains(&ratio), "{ratio}");
        assert_eq!(peak(&tick, 0.256, 0.4), 0.0);
        // A glide is a little softer than the stroke, with no tick.
        let glided = render(flags::GLIDE);
        assert!(peak(&glided, 0.3, 0.4) < peak(&plain, 0.3, 0.4));
        assert!(highs(&glided, 0.25, 0.252) <= highs(&plain, 0.25, 0.252));
    }

    #[test]
    fn a_dead_note_ends_early() {
        let mut dead = note(1, 1, 69);
        dead.end = 1.0;
        dead.sound = sound::DEAD;
        let (sound, _) = play(&[(0.0, on(dead))], &[], 0.4, 29);
        assert!(peak(&sound, 0.15, 0.4) < 1e-4);
    }

    #[test]
    fn a_swell_rises_from_silence_and_a_fade_out_falls() {
        let mut swell = note(1, 1, 69);
        swell.end = 1.0;
        swell.flags = flags::FADE_IN;
        let (sound, _) = play(&[(0.0, on(swell))], &[], 1.0, 29);
        assert!(peak(&sound, 0.0, 0.05) < peak(&sound, 0.9, 1.0) * 0.1);
        let mut fading = swell;
        fading.flags = flags::FADE_OUT;
        let (sound, _) = play(&[(0.0, on(fading))], &[], 1.0, 29);
        assert!(peak(&sound, 0.9, 1.0) < peak(&sound, 0.1, 0.4) * 0.1);
        assert!(peak(&sound, 0.1, 0.4) > 0.01);
    }

    #[test]
    fn vibrato_moves_the_pitch_both_ways() {
        let mut v = note(1, 1, 69);
        v.end = 1.0;
        v.flags = flags::VIBRATO;
        let (sound, _) = play(&[(0.0, on(v))], &[], 1.0, 29);
        // Over quarters of a 5.5 Hz cycle the pitch differs by up to 60
        // cents (3.5 %): measured over 40 ms windows, the highest and lowest
        // are apart.
        let rates: Vec<f64> = (0..20)
            .map(|i| hz(&sound, 0.2 + i as f64 * 0.04, 0.24 + i as f64 * 0.04))
            .collect();
        let (lo, hi) = rates
            .iter()
            .fold((f64::MAX, 0f64), |(l, h), r| (l.min(*r), h.max(*r)));
        assert!(hi - lo > 20.0, "{rates:?}");
        let (steady, _) = play(&[(0.0, on(note(1, 1, 69)))], &[], 1.0, 29);
        let flat: Vec<f64> = (0..20)
            .map(|i| hz(&steady, 0.2 + i as f64 * 0.04, 0.24 + i as f64 * 0.04))
            .collect();
        let (lo, hi) = flat
            .iter()
            .fold((f64::MAX, 0f64), |(l, h), r| (l.min(*r), h.max(*r)));
        assert!(hi - lo <= 25.0 + 1e-9, "{flat:?}");
    }

    #[test]
    fn harmonics_and_slaps_switch_program_and_switch_back() {
        let mut h = note(1, 1, 76);
        h.end = 0.1;
        h.sound = sound::HARMONIC;
        h.harmonic = harmonic::NATURAL;
        let mut plain = note(2, 1, 64);
        plain.start = 0.1;
        plain.end = 0.2;
        let (_, p) = play(&[(0.0, on(h))], &[], 0.05, 25);
        assert_eq!(p.synth(0).channels[0].program, program::GUITAR_HARMONICS);
        let (_, p) = play(
            &[(0.0, on(h)), (0.1, off(h)), (0.1, on(plain))],
            &[],
            0.15,
            25,
        );
        assert_eq!(p.synth(0).channels[0].program, 25);
        // A distorted guitar's harmonic keeps its own sound.
        let (_, p) = play(&[(0.0, on(h))], &[], 0.05, 30);
        assert_eq!(p.synth(0).channels[0].program, 30);
        let mut slap = note(3, 1, 40);
        slap.end = 0.1;
        slap.attack = attack::SLAPPED;
        let (_, p) = play(&[(0.0, on(slap))], &[], 0.05, 33);
        assert_eq!(p.synth(0).channels[0].program, program::SLAP_BASS_1);
    }

    #[test]
    fn strings_get_channels_of_their_own_past_the_drums() {
        assert_eq!(string_channels(6), [0, 1, 2, 3, 4, 5]);
        assert_eq!(string_channels(11), [0, 1, 2, 3, 4, 5, 6, 7, 8, 10, 11]);
        assert_eq!(string_channels(17).len(), 17);
        assert_eq!(string_channels(17)[16], 15);
    }

    #[test]
    fn a_note_sounds_within_the_resolution_and_stops_after_its_release() {
        let mut p = Player::new(
            &prepare(vec![guitar()]),
            &[Sound::Font(font())],
            Calibration::default(),
        )
        .unwrap();
        assert!(render(&mut p, &[], 64).iter().all(|v| *v == 0.0));
        let a = note(1, 1, 64);
        let l = render(&mut p, &[on(a)], 64);
        let first = l.iter().position(|v| v.abs() > 1e-4).unwrap();
        assert!(first < BLOCK, "first sound on frame {first}");
        let _ = render(&mut p, &[off(a)], 64);
        // The test set's release is short (6000 timecents below a second).
        let mut tail = Vec::new();
        for _ in 0..40 {
            tail = render(&mut p, &[], 256);
        }
        assert!(tail.iter().all(|v| v.abs() < 1e-4));
    }

    #[test]
    fn a_new_note_on_a_string_ends_the_one_before() {
        let mut p = Player::new(
            &prepare(vec![guitar()]),
            &[Sound::Font(font())],
            Calibration::default(),
        )
        .unwrap();
        let (a, b) = (note(1, 2, 60), note(2, 2, 62));
        let _ = render(&mut p, &[on(a)], 64);
        let _ = render(&mut p, &[on(b)], 64);
        assert_eq!(p.sounding.iter().flatten().count(), 1);
        assert_eq!(p.sounding.iter().flatten().next().map(|s| s.id), Some(2));
        // The first note's own end changes nothing now.
        let _ = render(&mut p, &[off(a)], 64);
        assert_eq!(p.sounding.iter().flatten().count(), 1);
    }

    #[test]
    fn stopping_fades_out_at_once_and_the_next_notes_start_at_full_level() {
        let mut p = Player::new(
            &prepare(vec![guitar()]),
            &[Sound::Font(font())],
            Calibration::default(),
        )
        .unwrap();
        let a = note(1, 1, 64);
        let _ = render(&mut p, &[on(a)], 256);
        let full = render(&mut p, &[], 256);
        let level = full.iter().fold(0f32, |m, v| m.max(v.abs()));
        let stop = RtEvent {
            kind: RtEventKind::ALL_OFF,
            note: RtNote::default(),
        };
        // 2.5 ms at 48 kHz: 120 frames, then silence.
        let faded = render(&mut p, &[stop], 256);
        assert!(faded[..8].iter().any(|v| v.abs() > level / 2.0));
        assert!(
            faded[120..].iter().all(|v| v.abs() < 1e-6),
            "{:?}",
            &faded[118..130]
        );
        // A note right after a stop, on the same piece, sounds fully.
        let _ = render(&mut p, &[on(a)], 64);
        let _ = render(&mut p, &[stop, on(note(2, 1, 64))], 256);
        let after = render(&mut p, &[], 256);
        let again = after.iter().fold(0f32, |m, v| m.max(v.abs()));
        assert!(
            (again - level).abs() < level * 0.05,
            "{again} against {level}"
        );
    }

    #[test]
    fn notes_on_other_strings_ring_together() {
        let mut p = Player::new(
            &prepare(vec![guitar()]),
            &[Sound::Font(font())],
            Calibration::default(),
        )
        .unwrap();
        let _ = render(&mut p, &[on(note(1, 1, 64)), on(note(2, 2, 59))], 64);
        assert_eq!(p.sounding.iter().flatten().count(), 2);
    }

    #[test]
    fn two_tracks_render_into_their_own_buffers() {
        let mut bass = guitar();
        bass.program = 33;
        bass.tuning = vec![43, 38, 33, 28];
        let mut p = Player::new(
            &prepare(vec![guitar(), bass]),
            &[Sound::Font(font()), Sound::Font(font())],
            Calibration::default(),
        )
        .unwrap();
        let mut n = note(1, 1, 40);
        n.track = 1;
        let (mut b0, mut b1, mut b2, mut b3) =
            (vec![0.0; 64], vec![0.0; 64], vec![0.0; 64], vec![0.0; 64]);
        {
            let mut out = [&mut b0[..], &mut b1[..], &mut b2[..], &mut b3[..]];
            p.render(&mut Piece::new(
                &[on(n)],
                &[],
                0.0,
                1.0 / 48_000.0,
                64,
                &mut out,
            ));
        }
        assert!(b0.iter().all(|v| *v == 0.0));
        assert!(b2.iter().any(|v| *v != 0.0));
    }

    /// An SFZ instrument at `path` from `text`, its samples by name in
    /// its folder.
    fn sfz(path: &str, text: &str, samples: Vec<(&str, crate::sfz::Sample)>) -> Sound {
        let path = std::path::PathBuf::from(path);
        let bytes = text.as_bytes().to_vec();
        let top = path.clone();
        let load = move |p: &std::path::Path| {
            if p == top {
                Ok(bytes.clone())
            } else {
                Err(std::io::Error::from(std::io::ErrorKind::NotFound))
            }
        };
        let instrument = crate::sfz::instrument::build(
            &path,
            crate::sfz::text::read_with(&path, &load).unwrap(),
        );
        let folder = path.parent().unwrap().to_path_buf();
        let samples = instrument
            .samples
            .iter()
            .map(|p| {
                samples
                    .iter()
                    .find(|(n, _)| folder.join(n) == *p)
                    .map(|(_, s)| Arc::new(s.clone()))
            })
            .collect();
        Sound::Sfz(Arc::new(crate::sfz::Loaded {
            instrument,
            samples,
            missing: Vec::new(),
        }))
    }

    fn sine_sample(level: f32) -> crate::sfz::Sample {
        let values: Vec<f32> = (0..48_000)
            .map(|i| (std::f64::consts::TAU * 440.0 * f64::from(i) / 48_000.0).sin() as f32 * level)
            .collect();
        crate::sfz::Sample {
            rate: 48_000,
            channels: 1,
            frames: values.len(),
            pcm: crate::sfz::sample::Pcm::F32(values.into()),
            looped: Some((0, 47_999)),
            unity: None,
        }
    }

    #[test]
    fn a_rows_level_moved_while_playing_glides_to_it_without_a_jump() {
        let levels = Arc::new(Levels::default());
        let sound = sfz(
            "/s/sine.sfz",
            SINE_GUITAR,
            vec![("sine.wav", sine_sample(0.5))],
        );
        let mut p = Player::new(&prepare(vec![guitar()]), &[sound], Calibration::default())
            .unwrap()
            .with_levels(levels.clone());
        let mut a = note(1, 1, 69);
        a.end = 10.0;
        let mut out = render(&mut p, &[on(a)], 24_000);
        // Moved while the note sounds: 6 dB down.
        levels.set(Role::of(&guitar()), -6.0);
        out.extend(render(&mut p, &[], 24_000));
        let (before, after) = (peak(&out, 0.25, 0.5), peak(&out, 0.75, 1.0));
        assert!(before > 0.1, "{before}");
        assert!((after / before - 0.501).abs() < 0.01, "{before} {after}");
        // No step anywhere bigger than the sine's own at full level.
        let step = |from: f64, to: f64| {
            out[(from * 48_000.0) as usize..(to * 48_000.0) as usize]
                .windows(2)
                .fold(0f32, |m, w| m.max((w[1] - w[0]).abs()))
        };
        assert!(step(0.45, 0.6) <= step(0.25, 0.45) * 1.01);
    }

    #[test]
    fn a_track_plays_at_its_rows_level_from_the_start() {
        let at = |db: f32| {
            let levels = Arc::new(Levels::default());
            levels.set(Role::of(&guitar()), db);
            let sound = sfz(
                "/s/sine.sfz",
                SINE_GUITAR,
                vec![("sine.wav", sine_sample(0.5))],
            );
            let mut p = Player::new(&prepare(vec![guitar()]), &[sound], Calibration::default())
                .unwrap()
                .with_levels(levels);
            let mut a = note(1, 1, 69);
            a.end = 10.0;
            let out = render(&mut p, &[on(a)], 24_000);
            peak(&out, 0.0, 0.5)
        };
        let (plain, louder) = (at(0.0), at(6.0));
        assert!((louder / plain - 1.995).abs() < 0.01, "{plain} {louder}");
    }

    const SINE_GUITAR: &str =
        "<region> sample=sine.wav pitch_keycenter=69 lokey=30 hikey=100 ampeg_release=0.01";

    /// What an SFZ guitar of a sine does with `a_then_b_not_picked`: its
    /// sound, and whether B carried A's voice on.
    fn sfz_a_then_b(slide: bool) -> (Vec<f32>, bool) {
        let (script, pitch) = a_then_b_not_picked(slide);
        let sound = sfz(
            "/s/guitar.sfz",
            SINE_GUITAR,
            vec![("sine.wav", sine_sample(0.5))],
        );
        let (out, p) = play_with(&script, &pitch, 0.45, guitar(), sound);
        let carried = match &p.tracks[0] {
            Part::Sampler { sampler, .. } => sampler.carried_from(69),
            Part::Synth(_) => false,
        };
        (out, carried)
    }

    #[test]
    fn an_sfz_hammer_on_strikes_the_string_again_softer() {
        let (out, carried) = sfz_a_then_b(false);
        assert!(!carried, "struck again, not carried on (#385)");
        let f = hz(&out, 0.25, 0.45);
        assert!((f - 493.9).abs() < 4.0, "{f}");
    }

    #[test]
    fn an_sfz_legato_slide_carries_on_the_ringing_string() {
        let (out, carried) = sfz_a_then_b(true);
        assert!(carried, "carried on, not started again");
        let f = hz(&out, 0.25, 0.45);
        assert!((f - 493.9).abs() < 4.0, "{f}");
        // No gap and no new attack where it carries on.
        assert!(peak(&out, 0.19, 0.21) > 0.15, "{}", peak(&out, 0.19, 0.21));
    }

    #[test]
    fn an_sfz_palm_mute_falls_away_and_ends_without_a_map() {
        let render = |sound: u8| {
            let mut a = note(1, 1, 69);
            a.end = 1.0;
            a.sound = sound;
            let set = sfz(
                "/s/guitar.sfz",
                SINE_GUITAR,
                vec![("sine.wav", sine_sample(0.5))],
            );
            play_with(&[(0.0, on(a))], &[], 1.0, guitar(), set).0
        };
        let (open, out) = (render(sound::NORMAL), render(sound::PALM_MUTE));
        // As hard as written (A4 passes the palm), then down 26 dB at 0.3 s.
        assert!(peak(&out, 0.0, 0.02) > 0.8 * peak(&open, 0.0, 0.02));
        assert!(peak(&out, 0.3, 0.4) < 0.1 * peak(&open, 0.3, 0.4));
        assert!(peak(&out, 0.8, 1.0) < 1e-3, "{}", peak(&out, 0.8, 1.0));
    }

    #[test]
    fn an_sfz_palm_mutes_highs_go() {
        // Noise under the palm on a low E: what is left is its low end.
        let render = |sound: u8| {
            let mut a = note(1, 6, 40);
            a.end = 1.0;
            a.sound = sound;
            let set = sfz(
                "/s/guitar.sfz",
                "<region> sample=*noise lokey=30 hikey=100 ampeg_release=0.01",
                vec![],
            );
            play_with(&[(0.0, on(a))], &[], 0.2, guitar(), set).0
        };
        let (open, muted) = (render(sound::NORMAL), render(sound::PALM_MUTE));
        let ratio = highs(&muted, 0.1, 0.2) / highs(&open, 0.1, 0.2);
        assert!(ratio < 0.02, "{ratio}");
        assert!(peak(&muted, 0.1, 0.2) > 0.0);
    }

    #[test]
    fn an_sfz_note_is_struck_as_its_flags_say() {
        // Noise on a steel guitar's set: fingers darker than the pick it
        // was recorded with, an upstroke softer, a restrike ticking.
        let render = |first: u16, second: u16| {
            let mut a = note(1, 1, 64);
            a.end = 0.2;
            a.flags = first;
            let mut b = note(2, 1, 64);
            b.start = 0.2;
            b.end = 0.4;
            b.flags = second;
            let set = sfz(
                "/s/guitar.sfz",
                "<region> sample=*noise lokey=30 hikey=100 ampeg_release=0.001",
                vec![],
            );
            let mut t = guitar();
            t.program = 25;
            let script = [(0.0, on(a)), (0.2, off(a)), (0.2, on(b))];
            play_with(&script, &[], 0.3, t, set).0
        };
        let down = flags::DOWNSTROKE;
        let picked = render(down, down);
        let fingered = render(flags::with_finger(flags::UPSTROKE, Some(1)), down);
        let ratio = highs(&fingered, 0.1, 0.2) / highs(&picked, 0.1, 0.2);
        assert!(ratio < 0.6, "{ratio}");
        let up = render(flags::UPSTROKE, down);
        let ratio = peak(&up, 0.1, 0.2) / peak(&picked, 0.1, 0.2);
        assert!((0.7..0.95).contains(&ratio), "{ratio}");
        // A restrike: a tick on top, gone within 5 ms.
        let restruck = render(down, down | flags::RESTRIKE);
        let tick: Vec<f32> = picked.iter().zip(&restruck).map(|(a, b)| b - a).collect();
        assert!(peak(&tick, 0.2, 0.205) > 0.05 * peak(&picked, 0.1, 0.2));
        assert_eq!(peak(&tick, 0.206, 0.3), 0.0);
    }

    #[test]
    fn a_lowered_tunings_notes_below_an_sfz_guitar_play_retuned() {
        // Karoryfer's Green from E2 (#351): D2 on a drop D sixth string.
        let mut d = note(1, 6, 38);
        d.end = 1.0;
        let sound = sfz(
            "/s/karoryfer.black-and-green-guitars/Programs/06-green_hammer-on.sfz",
            "<region> sample=sine.wav pitch_keycenter=69 lokey=40 hikey=86",
            vec![("sine.wav", sine_sample(0.5))],
        );
        let (out, _) = play_with(&[(0.0, on(d))], &[], 0.5, guitar(), sound);
        let f = hz(&out, 0.1, 0.5);
        assert!((f - 73.4).abs() < 2.0, "{f}");
    }

    #[test]
    fn an_sfz_kits_drums_move_to_its_keys() {
        let mut kit = guitar();
        kit.percussion = true;
        kit.tuning = Vec::new();
        kit.program = 0;
        let crash = note(1, 0, 49);
        let sound = sfz(
            "/s/SMDrums/Programs/SM_Drums_kit.sfz",
            "<region> sample=sine.wav key=56",
            vec![("sine.wav", sine_sample(0.5))],
        );
        let (out, _) = play_with(&[(0.0, on(crash))], &[], 0.2, kit, sound);
        assert!(
            peak(&out, 0.0, 0.2) > 0.1,
            "General MIDI's crash plays the kit's"
        );
    }

    fn drum_kit() -> PreparedTrack {
        let mut kit = guitar();
        kit.percussion = true;
        kit.tuning = Vec::new();
        kit.program = 0;
        kit
    }

    const MULDJORD_KIT: &str = "/s/drums/DrumGizmo/MuldjordKit/Stereo/Drum Kit.sfz";

    #[test]
    fn the_muldjordkits_missing_drums_play_its_nearest() {
        // Its keymap has no electric snare (40): Guitar Pro tabs often
        // write the snare there (mateusrdp/oxiguitar-midi#46).
        let snare = note(1, 0, 40);
        let sound = sfz(
            MULDJORD_KIT,
            "<region> sample=sine.wav key=38",
            vec![("sine.wav", sine_sample(0.5))],
        );
        let (out, _) = play_with(&[(0.0, on(snare))], &[], 0.2, drum_kit(), sound);
        assert!(
            peak(&out, 0.0, 0.2) > 0.1,
            "the electric snare plays its snare"
        );
    }

    #[test]
    fn general_midis_congas_leave_the_muldjordkits_cymbals_ringing() {
        // Its 62 is a silent region that chokes the left crash.
        let crash = note(1, 0, 49);
        let mut conga = note(2, 0, 62);
        conga.start = 0.1;
        let sound = sfz(
            MULDJORD_KIT,
            "<region> sample=sine.wav key=49 group=1 off_by=2 loop_mode=one_shot\n\
             <region> sample=*silence key=62 group=2",
            vec![("sine.wav", sine_sample(0.5))],
        );
        let (out, _) = play_with(
            &[(0.0, on(crash)), (0.1, on(conga))],
            &[],
            0.3,
            drum_kit(),
            sound,
        );
        assert!(peak(&out, 0.2, 0.3) > 0.1, "the crash rings on");
    }

    #[test]
    fn an_sfz_sets_articulations_come_from_its_map() {
        // Black and Green Guitars' layout: Twang on 36, Staccato on 37.
        let text = "<global> sw_lokey=36 sw_hikey=38 sw_default=36 ampeg_release=0.01\n\
                    <group> sw_last=36 <region> sample=sine.wav pitch_keycenter=69 lokey=40 hikey=90\n\
                    <group> sw_last=37 <region> sample=soft.wav pitch_keycenter=69 lokey=40 hikey=90";
        let path = "/s/karoryfer.black-and-green-guitars/Programs/01-green_keyswitch.sfz";
        let level = |n: RtNote| {
            let sound = sfz(
                path,
                text,
                vec![
                    ("sine.wav", sine_sample(0.5)),
                    ("soft.wav", sine_sample(0.1)),
                ],
            );
            let (out, _) = play_with(&[(0.0, on(n))], &[], 0.4, guitar(), sound);
            (peak(&out, 0.05, 0.1), peak(&out, 0.3, 0.4))
        };
        let mut n = note(1, 1, 69);
        n.end = 1.0;
        let (normal, _) = level(n);
        n.sound = sound::DEAD;
        let (dead, later) = level(n);
        // The dead note plays the staccato samples, softer as on the
        // SoundFont path, and isn't cut short: the samples are short
        // already.
        assert!(
            normal > 0.15 && dead < 0.03 && dead > 0.005,
            "{normal} {dead}"
        );
        assert!(later > 0.005, "{later}");
    }

    #[test]
    fn an_sfz_hammer_on_plays_the_sets_recorded_ones() {
        // Black and Green Guitars' layout: Twang on 36, Hammer-on on 38.
        let text = "<global> sw_lokey=36 sw_hikey=38 sw_default=36 ampeg_release=0.01\n\
                    <group> sw_last=36 <region> sample=sine.wav pitch_keycenter=69 lokey=40 hikey=90\n\
                    <group> sw_last=38 <region> sample=soft.wav pitch_keycenter=69 lokey=40 hikey=90";
        let sound = sfz(
            "/s/karoryfer.black-and-green-guitars/Programs/01-green_keyswitch.sfz",
            text,
            vec![
                ("sine.wav", sine_sample(0.5)),
                ("soft.wav", sine_sample(0.1)),
            ],
        );
        let mut a = note(1, 1, 69);
        a.end = 0.5;
        let mut b = note(2, 1, 71);
        b.start = 0.5;
        b.end = 1.0;
        b.attack = attack::LEGATO;
        let script = [(0.0, on(a)), (0.5, off(a)), (0.5, on(b)), (1.0, off(b))];
        let (out, _) = play_with(&script, &[], 0.9, guitar(), sound);
        // Not carried on: the recorded hammer-on's quieter samples, at the
        // new note's pitch.
        assert!(peak(&out, 0.6, 0.9) < 0.05, "{}", peak(&out, 0.6, 0.9));
        assert!(peak(&out, 0.6, 0.9) > 0.005);
        let f = hz(&out, 0.6, 0.9);
        assert!((f - 493.9).abs() < 4.0, "{f}");
    }
}
