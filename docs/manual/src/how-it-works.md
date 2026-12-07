# Architecture and strategy

## How it fits into OxiGuitar

The plugin is an *instrument*. OxiGuitar hands it each track's notes, already turned into a timeline of MIDI-like events, and the plugin renders audio on the audio thread with no memory allocated and no waiting while it plays. The audio then goes through the track's effects (the wah, the amp, the equalizer, if you use them), the mixer and an audio output plugin.

Two engines do the work:

- **SoundFonts and DLS files** go through the [rustysynth](https://github.com/sinshu/rustysynth) library, used as published.
- **SFZ** is our own player: 256 voices, with samples in WAV, FLAC or Ogg Vorbis held whole in memory. It follows [sfizz](https://github.com/sfztools/sfizz)'s behaviour as the reference for what each SFZ setting means, and takes none of its code. Ogg Vorbis is decoded with lewton, FLAC with claxon.

Each string of a guitar track gets its own MIDI channel where the 16 channels allow, so a bend moves one string and not the whole chord.

Most SFZ guitars are recorded in standard tuning, from low E up. When a guitar or bass note goes below (or above) what an SFZ set has, the plugin plays the set's nearest note retuned to it, so dropped and lowered tunings still sound. That differs from sfizz, which plays nothing there.

Notes that aren't picked change the string's pitch two ways. A **hammer-on or a pull-off**, and every note of a trill or an ornament after the first, strikes the string again at 70 % of its velocity: the finger hammering on to the fret or pulling off it sets the string going, so each change of note has its own attack, softer than the pick's. A **legato slide** (or a bend) has already brought the string to the next note's pitch when it starts, so that note carries on the ringing string with no new attack. Sets that recorded their own hammer-ons (Black and Green) play those instead.

Sound sets have no palm-muted samples, so the plugin damps the set's ordinary note itself, the way a palm on the strings does: the pick's click comes through, then a filter closes over the note's upper harmonics within a few hundredths of a second and the note fades to silence in under a second. Clean, that gives the percussive thump; through a distorted amp, the chug. SoundFont sets mix every string into one sound, so a track's palm mutes play on a synthesiser of their own whose sound goes through that filter.

A sound set holds one recording of each note, struck one way: with the fingers for the nylon guitar and the fingered bass, with a pick for everything else, and down. When OxiGuitar says a note was struck otherwise (written in the score, or worked out by the [picking plugin](https://mateusrdp.github.io/oxiguitar-picking/)), the plugin plays the difference:

- **Fingers on a set recorded with a pick** sound rounder: a gentle filter over the highs, and an onset a few thousandths of a second softer (the thumb's a little more). A **pick on a set recorded with the fingers** gets a lift in the highs instead.
- **An upstroke** is a little softer than a downstroke (1.5 dB) and less sudden. Fingers strike up and the thumb down as their natural strokes, so for them the direction changes nothing.
- **The same stroke twice on a ringing string** (a restrike) adds the tick of the pick landing on the vibrating string: a short burst of high noise, about 12 dB under what was ringing, gone within 5 thousandths of a second. A finger lands softer.
- **The same stroke on to another string** (a glide, as in a sweep) is a touch softer and smoother, with no tick.

A note OxiGuitar says nothing about plays exactly as before. With SoundFonts, notes struck with another tone play on a synthesiser of their own, as palm mutes do.

Those levels, times and tones can be tuned by ear in the picking plugin's **Plugins → Picking…** window. Each time it gets a song ready to play, the MIDI plugin asks the picking plugin for them (its `picking-sound` service); without the picking plugin it plays the numbers above.

The plugin's **Sound Sets** dialog picks one set for each kind of track (clean, overdriven and distorted electric guitars, nylon and steel guitars, basses, drums, everything else). Every track plays its instrument's row. Each row also has a level slider, from 24 dB quieter to 12 dB louder: sets are recorded at very different levels, and this evens them out. You hear a move at once, even while the song plays, and OK keeps it. An `oxiguitar-set.json` file beside a set gives it a short name, a role, a licence and a credit.

## The strategy

Make sound with no setup, then make it better with files you drop in a folder. The plugin never downloads anything. Sound sets are plain files, so any set you already own works, and a set's licence stays its own.

## Current limitations

- **SFZ coverage.** The SFZ player handles what the sets we recommend use, and much more, but SFZ is a big format. Some advanced opcodes (scripting, some modulation and effect settings) are ignored.
- **Samples load whole.** Big SFZ sets are loaded into memory in full, with no streaming from disk. A huge orchestral library may not fit.
- **No built-in effects from the set.** Reverb and chorus settings in a SoundFont are not applied; OxiGuitar's own effect plugins shape the sound instead.
- **16 channels.** A song with many guitar tracks can run out of channels to give each string its own; strings then share a channel, and a bend on one moves the others on it.
- **No live MIDI.** It plays scores. It doesn't take a MIDI keyboard or guitar as input, and doesn't send MIDI to external synths.

## Left out on purpose

- **Downloading or bundling sound sets.** OxiGuitar never connects to the internet, and every set has its own author and licence. The sound set installer is a separate, optional package that asks first.
- **A synthesiser of our own for SoundFonts.** rustysynth does it well; we use it as published and fix nothing in a fork.
- **sfizz's code.** It is a C++ library; using it would mean bundling native code on every system. We follow its behaviour and write our own Rust.

## Where you can help

- **SFZ opcodes.** If a set you love sounds wrong, tell us which, or add the missing opcode with a test (`src/sfz/`).
- **Streaming samples from disk**, so large libraries fit.
- **Checking sets.** Try free SFZ instruments and report what doesn't play right.

Every change needs its tests and a row on the [Features](features.md) page; the [Testing](testing.md) page says how to run them.
