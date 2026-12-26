# Changelog

All notable changes to this project are documented here. The format follows
[Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the project
follows [Semantic Versioning](https://semver.org/).

## [Unreleased]

### Added

- The README and the manual say how to install the plugin with Homebrew on macOS.

## [1.0.0] - 2026-12-24

The first public, stable release, made for OxiGuitar 1.0. The versions before it were for testers and aren't supported.

### Changed

- Built on OxiGuitar's v1.0.0 SDK.

## [0.8.5] - 2026-12-20

### Changed

- **OxiGuitar's SDK v0.29.3** (from v0.29.0), and the manifest asks for plugin interface 3.3 (from 3.1). The README and the manual's Requirements say OxiGuitar 0.29 or later, without the notes on what older releases of the plugin needed; the Cargo.toml comments no longer tell the SDK's history. Dependencies updated in Cargo.lock.
- Screenshots retaken in the dark theme, with the current window: the MIDI Sound Sets window.
- Fewer needless copies: clones the compiler doesn't need, and conversions that only cloned, are gone.

### Fixed

- **The Listening pack workflow** builds OxiGuitar's command line at the tag this plugin's SDK comes from and takes the Guitar Pro plugins from their newest release (`scripts/listening-cli.sh`, one script for its three jobs), instead of OxiGuitar v0.11.0, whose command line can't load today's plugins.

### Security

- **serde 1.0.230**: the version we used (serde 1.0.229, with serde_core and serde_derive) was yanked from crates.io.

## [0.8.4] - 2026-12-07

### Changed

- **Hammer-ons, pull-offs, trills and ornaments have an attack** (mateusrdp/oxiguitar#385). Each of these notes strikes its string again at 70 % of its velocity, as the finger hammering on or pulling off does, instead of bending the note already ringing to the new pitch with no attack, which made a trill or a mordent sound slid. A legato slide or a bend that has already brought the string to the next note's pitch still carries the ringing note on. Sets that recorded their own hammer-ons (Black and Green) play those, as before.

### Security

- **serde_json 1.0.157** (RUSTSEC-2026-0649, RUSTSEC-2026-0650): a JSON value from untrusted input could overflow the stack, and a `RawValue` read from a map skipped validation.

## [0.8.2] - 2026-12-07

### Added

- **The manifest names the manual** (mateusrdp/oxiguitar-ai#29): its new `manual` key gives the address of this plugin's manual, https://mateusrdp.github.io/oxiguitar-midi/, where OxiGuitar's AI assistant reads how to use the plugin. Older versions of OxiGuitar ignore the key. The SDK is at its tag, `v0.29.0` (plugin interface 3.3), whose manifest check knows the key; the plugin still asks for interface 3.1.

## [0.8.1] - 2026-12-01

### Changed

- **The installer's drum kits** (SM Drums, Naked Drums and the MuldjordKit, any of them): SM Drums plays as the sound-set installer names it (`SM Drums.sfz`), and Naked Drums' General MIDI program gets a map of its own (one kick, so 35 plays 36; its high tom; its second ride). With any of the three, a General MIDI drum the kit has nothing like (clap, tambourine, cowbell, vibraslap, bongos, congas) plays nothing rather than another drum or cymbal: SM Drums played a crash for a tambourine and its rides for bongos, Naked Drums its hi-hats for a tambourine and a cowbell.
- **Which set plays a row nobody picked, when several name it**: the one with the lowest `order` in its `oxiguitar-set.json`, which the installer writes. With several of its drum kits installed, the one it recommends (SM Drums) plays; before, whichever instrument file happened to be largest.

### Added

- **A level for each row of the Sound Sets dialog**: a slider beside each row's set makes every track that row plays quieter or louder, from 24 dB down to 12 dB up, in songs and audio exports alike. Sets are recorded at very different levels (SM Drums plays about 10 dB louder than a General MIDI kit), so this evens them out by ear: a move is heard at once, even while the song plays, and glides there without a click. OK keeps the levels; Cancel or closing the window puts the saved ones back.

### Fixed

- **The default drum kit left out some of a song's drums** (#46): DrumGizmo's MuldjordKit, the drums the sound-set installer sets up, has its own keymap, so a drum it has no key for played nothing. Guitar Pro tabs often write the snare as General MIDI's electric snare (40), which it lacks, and its 44 (General MIDI's pedal hi-hat) only cuts the cymbals short. The electric snare now plays its snare, the high floor tom and high tom its nearest toms, the pedal hi-hat its closed hi-hat, and a splash a crash rather than its ride bell. General MIDI's bongos and congas (60 to 64), which it has nothing for, play nothing rather than choke its cymbals.

## [0.8.0] - 2026-11-30

### Added

- **Notes sound as they are struck** (mateusrdp/oxiguitar#364): down or up, with a pick or the fingers, landing on a ringing string or carrying on from another, as OxiGuitar says (what the score writes, and what the picking plugin works out). Fingers sound rounder on a set recorded with a pick (a gentle filter over the highs, a softer onset), a pick brighter on a set recorded with the fingers (the nylon guitar, the fingered bass). An upstroke is 1.5 dB softer and less sudden than a downstroke. The same stroke twice on a ringing string adds the tick of the pick landing on it; on to another string it is a touch smoother. A note OxiGuitar says nothing about plays as before. The levels, onsets, tone and tick are tuned in the picking plugin's Plugins → Picking… window, which the MIDI plugin asks (its `picking-sound` service) each time it gets a song ready; without it, the same numbers are the defaults. Needs OxiGuitar 0.26 (plugin interface 3.1).

## [0.7.0] - 2026-11-30

### Changed

- **Palm mutes sound palm-muted** (mateusrdp/oxiguitar#356): they played like ordinary notes cut short, so they neither chugged through a distorted amp nor thumped clean. A palm-muted note now keeps the pick's attack, then a filter closes over its upper harmonics within a few hundredths of a second, down to about six times the note's fundamental, and its level falls to silence in 0.69 s. It plays as hard as written (it was 10 % softer). This works with SoundFonts and SFZ sets alike, and on top of a set's own palm-mute articulation.

### Fixed

- **Notes below an SFZ guitar's lowest key were silent** (mateusrdp/oxiguitar#351): the clean guitars' set (Karoryfer's Green) is recorded from E2, so Eb, D and lower tunings lost their lowest notes. A string track's note past an SFZ instrument's keys now plays the nearest key retuned to it, and a guitar's note on a key switch's key (drop C on the key-switched programs) plays instead of switching.

## [0.6.2] - 2026-11-30

### Removed

- **The Track tab's Sound section** (mateusrdp/oxiguitar#353): every track plays the Sound Sets dialog's row for its instrument, and changing the instrument gives it another sound, in as many clicks. A pick that 0.6 saved with a track is no longer read.

## [0.6.1] - 2026-11-29

### Changed

- The SDK is at its tag, `v0.25.0` (plugin interface 3.0), where the last release named the commit of mateusrdp/oxiguitar#358 before the tag existed.

## [0.6.0] - 2026-11-29

### Changed

- **Plugin interface 3.0** (mateusrdp/oxiguitar#358): the manifest asks for `"3.0"` and the SDK is at the commit of that pull request until OxiGuitar 0.25.0 tags it. Interface 3.0 keeps one version of every message and nothing for older plugins. The Sound track section is a view of place `track` in the manifest, and the manifest no longer names `oxiguitar.soundfont` as the plugin it replaces: OxiGuitar 0.25 carries nothing over from it. The advice about better sound sets no longer falls back to a footer message. It needs OxiGuitar 0.25 or later, which no longer loads plugins built for interface 2.
- **The SDK is at the tag `v0.24.0`** (OxiGuitar 0.24.0) instead of a commit of mateusrdp/oxiguitar#350 from before its release.

## [0.5.0] - 2026-11-29

### Changed

- **Plugin interface 2.0** (mateusrdp/oxiguitar#346): the manifest asks for `"2.0"` and the SDK is at the commit of mateusrdp/oxiguitar#350 until OxiGuitar 0.24.0 tags it. Interface 2.0 is 1.16 without the plugin UI OxiGuitar drew itself; nothing else changes for this plugin. It needs OxiGuitar 0.24 or later, which no longer loads plugins built for interface 1.

## [0.4.0] - 2026-11-25

### Changed

- **The Sound Sets dialog and the Sound section are drawn in Slint** (mateusrdp/oxiguitar#346, plugin interface 1.16): `ui/midi.slint`, packed in the plugin file, which OxiGuitar runs with its own widgets, fonts and colours. The dialog is a window of the plugin's own with OK and Cancel; closing it forgets the picks, as Cancel does. Its link to better sounds is opened by the plugin itself (`https://` only). The plugin needs OxiGuitar 0.23.0 or later (it already did, since its plugin file is an archive); the README and the manual now say so.

## [0.3.0] - 2026-11-25

### Changed

- **The plugin file is a tar archive** (mateusrdp/oxiguitar#347): `build-oxp.sh` packs `manifest.json` first and the library second (`plugin.so`, `plugin.dll` or `plugin.dylib`), as OxiGuitar 0.23 and later read plugin files, which older OxiGuitars can't load. The SDK is at OxiGuitar v0.23.0 (interface 1.16). `scripts/test-all.py` 1.1.0, as in every repository.
- **CI outlasts a slow Ubuntu mirror**: it installs packages with `scripts/apt-install.sh`, the same file as in every OxiGuitar repository. apt is stopped only when its downloads have not grown for 2 minutes, then tried again on the next mirror; while they grow, it may take as long as it needs (24 Nov 2026: fixed 5-minute tries failed jobs on mirrors at 80 to 185 kB/s).
- **The manual explains the ideas behind the plugin** (its overview, with pictures), shows how to use it with screenshots, says in Architecture and strategy what it can't do yet, what is left out on purpose and where help is wanted, and has a Credits page listing every project it uses, with links and thanks. The README has a plain-words introduction and a Credits section.

## [0.2.6] - 2026-11-22

### Added

- **Every test with one command** (mateusrdp/oxiguitar#273): `scripts/test-all.py` builds and runs all of this repository's tests, and tests the plugin against the newest OxiGuitar release, with a progress bar, a summary to paste into an issue and a log to diagnose from. The manual has a Features page naming the tests of every feature (CI checks it) and a Testing page.

### Changed

- **The manual is the plugin's own** (OxiGuitar #325): `docs/manual`, published at https://mateusrdp.github.io/oxiguitar-midi/. The no-sound-set advice and the Sound Sets dialog now link to the sound-set installer's manual instead of a page of OxiGuitar's.

## [0.2.5] - 2026-11-17

### Changed

- **The Sound Sets dialog** (#19): the sound sets are picked in the plugin's own dialog, **Plugins → MIDI Sound Sets…**, with **OK** and **Cancel**, where OxiGuitar's settings window (Tools → Plugins…, Settings…) used to be. A pick is kept only when you press OK, and the new sets load then, once: going down a list no longer saves and loads each entry on the way, so the lists no longer lag, close or jump to picks made seconds before. Cancel leaves the sets as they were. The dialog works with or without a song open, and while it plays. It lists the sets found when it opened, so each pick is answered at once.
- The `soundfonts` folder is asked for by its name (interface 1.8), as OxiGuitar no longer knows it (mateusrdp/oxiguitar#308).
- Plugin interface 1.9 (from mateusrdp/oxiguitar#306, the SDK at that commit until OxiGuitar's next release is tagged): OxiGuitar retired the settings window it drew for plugins. This version needs that release; older OxiGuitar versions refuse it.
- Dependabot leaves every `oxiguitar-*` crate alone (it proposed `oxiguitar-host` v0.13.1, which the tests do not build against); they move by hand with the interface.

## [0.2.4] - 2026-11-16

### Added

- **No sound set at all** (as in OxiGuitar's Flatpak until a set is added, #163): the footer says once, with a **Better sounds** link to the manual's page on the sound-set installer, where a set goes (the host's `soundfonts` folder, the Flatpak's own inside it). Playing still fails as before until a set is there.
- **Knowledge graph analysis** (Understand Anything): the `.ua/knowledge-graph.json` captures the project's architecture — 224 nodes, 332 edges across 10 layers and a 12-step guided tour — for navigation and documentation. Generated by the `/understand` command.

## [0.2.2] - 2026-11-04

### Changed

- **Sets with an `oxiguitar-set.json` are listed by a short name**: the source and the patch, such as `FreePats: Electric Guitar FSBS (clean)`, instead of `FreePats: Clean Guitar.sfz (installed, 1 MB, CC0 1.0, by FreePats (Electric Guitar FSBS, clean))`. The source is the file's `name`; the product and variant are the innermost parentheses of its `credit`, split at the first comma. The "Automatic:" row of each kind of track uses the same name.

### Added

- `oxiguitar-set.json` may name a `recommended` patch and give each patch of the set a name in `patches` (by path from the set's folder). A set with several patches plays only its recommended one where nothing is picked, and the others are listed by their names to pick; the sound-set installer writes both when asked to install every patch (oxiguitar-bettersounds-soundfonts after 0.1.2).

## [0.2.1] - 2026-11-04

### Changed

- **Better sounds are used as soon as they are installed.** A row of the settings window with no pick (and a track whose Sound is Automatic) now plays the best set whose `oxiguitar-set.json` names that row's role, as the sound-set installer's sets do: the clean, overdriven and distorted guitar sets, the bass and the drums play where nobody picked them. A set that names no role still plays only where picked, and a row nobody has a set for plays the best General MIDI set, as before. Each row's first entry now says what it plays ("Automatic: ..."). A pick still wins.
- **Acoustic guitars are two rows: Nylon-string guitars (General MIDI program 24) and Steel-string guitars (25).** Before, one row served both, so a recorded steel guitar played a nylon-string part. A pick made for Acoustic guitars (`acoustic-guitars` in the settings) still holds for both rows until each has its own, and a set whose `oxiguitar-set.json` says `"role": "acoustic-guitars"` stands for both; the new keys are `nylon-guitars` and `steel-guitars`. The track's Sound list has a "Like nylon-string guitars" and a "Like steel-string guitars" entry in place of "Like acoustic guitars" (a song saved with the old entry plays that track as Automatic).

## [0.2.0] - 2026-11-04

### Changed

- The advice that only basic sounds are installed, and the settings window, point to the sound-set installer (oxiguitar-bettersounds-soundfonts; `oxiguitar-install-sounds` on Linux), the manual's Better sounds page opening there.
- The `.deb` and `.rpm` suggest `oxiguitar-bettersounds-soundfonts`, the installer of the recommended recorded sound sets. The packages are made by oxiguitar-packages' release workflows now.
- The settings window's "Electric guitars" row is three: Clean guitars (General MIDI programs 26 jazz, 27 clean, 28 muted, 31 harmonics), Overdriven guitars (29) and Distorted guitars (30), so clean and distorted guitars in one song get sets of their own (mateusrdp/oxiguitar#152). The one electric pick of before (`electric-guitars` in settings.json) still holds for all three until each has its own; `oxiguitar-set.json`'s `role` takes `clean-guitars`, `overdriven-guitars` and `distorted-guitars`, and `electric-guitars` there stands for all three.

### Added

- The track dialog's section **Sound** (mateusrdp/oxiguitar#152): a track plays **Automatic** (the settings window's row its General MIDI program names; the default), **a row** of the settings window whatever its program says (a distorted guitar played clean into an amp model), or **a set**, exactly. Kept in the song's `.oxg` file. A set picked there that isn't on this computer plays as Automatic, and the footer says so once.

## [0.1.0] - 2026-11-02

First release in a repository of its own (mateusrdp/oxiguitar#165). The
plugin is the one of OxiGuitar 0.11.0, with its history: id
`oxiguitar.midi`, file `midi.oxp`, replacing `oxiguitar.soundfont`.

### Added

- Playing with SoundFont (2 and 3), DLS and SFZ sound sets; the settings
  window; sets in the user's, the system's and `/usr/share/oxiguitar/soundfonts`
  folders; `oxiguitar-set.json` metadata; the `no-sound-sets` advice (plugin
  interface 1.0 to 1.4).
- `build-oxp.sh`, a contract test that checks the built `.oxp` file through
  OxiGuitar's plugin host, and `tests/realtime.rs`, which plays an SFZ
  instrument through the real-time checks.
- `release.yml`: test builds, and on a `v*` tag a draft release with a zip
  per system, `.deb` and `.rpm` packages, a per-user Windows installer and a
  macOS `.pkg`.

### Changed

- The plugin SDK is a git dependency on the `v0.11.0` tag of
  mateusrdp/oxiguitar. The plugin sits at the repository's root.
- The listening packs use OxiGuitar's command line, Guitar Pro plugins and
  reference songs from the `v0.11.0` tag.
