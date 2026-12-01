// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! OxiGuitar's MIDI plugin, `oxiguitar.midi` (docs/design/player.md): the
//! instrument
//! `soundfont`, shown as "MIDI (SoundFont, SFZ)", which plays every
//! class of track through rustysynth 1.3.8, used exactly as published.
//!
//! - `sets` finds the sound sets: the user's `soundfonts` folder (beside
//!   `plugins`), the sets the sound-set installer put in
//!   `/usr/share/oxiguitar/soundfonts` and the system's own, read only;
//!   nothing is ever fetched. `info` reads the `oxiguitar-set.json` beside
//!   a set (name, role, licence, credit).
//! - `settings` is the Sound Sets dialog (Plugins → MIDI Sound Sets…): a set for guitars, basses, drums
//!   and everything else; until the user picks, the best set found (the
//!   user's before the system's, the larger before the smaller).
//! - `play` turns the timeline's notes into rustysynth's: one synthesiser
//!   per track, a channel per string, notes starting within 7 frames.
//! - rustysynth reads only SoundFont 2, so `sf3` (SoundFont 3: Ogg Vorbis
//!   samples, decoded with lewton) and `dls` (Downloadable Sounds, as
//!   Windows and macOS ship their General MIDI set) turn the others into
//!   SoundFont 2 in memory, written by `sf2`. A decoded SoundFont 3 is kept
//!   in the plugin's cache folder, so it is decoded once.
//! - `sfz` reads SFZ instruments and their samples and plays them: our own
//!   sampler (an SFZ instrument plays only where the settings pick it).

use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use oxiguitar_plugin::audio::Prepare;
use oxiguitar_plugin::{
    Advice, Error, ErrorKind, Host, Instrument, Level, Link, Plugin, Renderer, Tool, TrackView, Ui,
    Value as View,
};
use rustysynth::SoundFont;

pub(crate) mod biquad;
pub(crate) mod dls;
pub(crate) mod info;
pub(crate) mod levels;
pub(crate) mod links;
pub(crate) mod palm;
pub(crate) mod play;
pub(crate) mod pluck;
pub(crate) mod riff;
pub(crate) mod sets;
pub(crate) mod settings;
pub(crate) mod sf2;
pub(crate) mod sf3;
pub(crate) mod sfz;

/// The instrument's id in the manifest.
pub const INSTRUMENT: &str = "soundfont";

/// The advice's id when only the system's sets play.
pub const ADVICE_NO_SOUND_SETS: &str = "no-sound-sets";

/// The sound-set installer's manual, where better sets come from, which the
/// `no-sound-sets` advice and the Sound Sets dialog link to.
pub const BETTER_SOUNDS: &str = "https://mateusrdp.github.io/oxiguitar-bettersounds-soundfonts/";

/// A set loaded once and kept while it is in use, so opening another file
/// doesn't load it again.
struct Loaded {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    font: Arc<SoundFont>,
}

/// An SFZ instrument loaded, as its file was then.
struct LoadedSfz {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    sfz: Arc<sfz::Loaded>,
}

/// The plugin.
pub struct MidiPlugin {
    host: Host,
    /// The sets loaded for the last preparation.
    loaded: Mutex<Vec<Loaded>>,
    /// The SFZ instruments loaded for it, and their samples.
    loaded_sfz: Mutex<Vec<LoadedSfz>>,
    samples: sfz::Samples,
    window: settings::Window,
    /// Whether the footer has said there is no sound set at all (once, until
    /// a set is there again).
    told_no_sets: Mutex<bool>,
}

impl std::fmt::Debug for MidiPlugin {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MidiPlugin").finish_non_exhaustive()
    }
}

/// The name of the folder the plugin shares with the user (the manifest's
/// `folders`), where sound sets go.
pub(crate) const FOLDER: &str = "soundfonts";

/// The picking plugin's service that tunes how each kind of stroke sounds
/// (mateusrdp/oxiguitar-picking: Plugins > Picking…), and its method: a
/// JSON object of numbers ([`pluck::Calibration::from_json`]).
const PICKING_SOUND: (&str, &str) = ("picking-sound", "constants");

/// The user's `soundfonts` folder, asked for by its name (OxiGuitar
/// knows no folder's name).
pub(crate) fn user_folder(host: &Host) -> Option<PathBuf> {
    host.folder(FOLDER).ok().map(|f| f.user)
}

/// The sets this plugin can play, the best first.
pub(crate) fn playable(host: &Host) -> Vec<sets::Found> {
    sets::find(
        user_folder(host).as_deref(),
        &sets::installed_places(),
        &sets::system_places(),
    )
}

/// A short, stable name for a file's contents: its path, size and time
/// (FNV-1a), for the cache of decoded sets.
fn fingerprint(path: &Path, size: u64, modified: Option<SystemTime>) -> u64 {
    let since = modified
        .and_then(|m| m.duration_since(SystemTime::UNIX_EPOCH).ok())
        .map_or(0, |d| d.as_nanos());
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let bytes = path
        .as_os_str()
        .to_string_lossy()
        .into_owned()
        .into_bytes()
        .into_iter()
        .chain(size.to_le_bytes())
        .chain(since.to_le_bytes());
    for b in bytes {
        h ^= u64::from(b);
        h = h.wrapping_mul(0x0100_0000_01b3);
    }
    h
}

fn read_error(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::new(
        ErrorKind::Failed,
        format!("cannot read {}: {e}", path.display()),
    )
}

fn unplayable(path: &Path, e: impl std::fmt::Display) -> Error {
    Error::new(
        ErrorKind::Invalid,
        format!("{} isn't a sound set it can play: {e}", path.display()),
    )
}

impl MidiPlugin {
    /// The SFZ instrument `found` with its samples, loaded, or taken from
    /// those already loaded. Samples it can't read are said in the footer.
    fn load_sfz(&self, found: &sets::Found) -> Result<Arc<sfz::Loaded>, Error> {
        let meta = std::fs::metadata(&found.path).map_err(|e| read_error(&found.path, e))?;
        let modified = meta.modified().ok();
        let size = meta.len();
        if let Ok(loaded) = self.loaded_sfz.lock()
            && let Some(l) = loaded
                .iter()
                .find(|l| l.path == found.path && l.modified == modified && l.size == size)
        {
            return Ok(l.sfz.clone());
        }
        let sfz = Arc::new(
            sfz::load(&found.path, &self.samples).map_err(|e| unplayable(&found.path, e))?,
        );
        if let Some(first) = sfz.missing.first() {
            let name = found.path.file_name().map_or_else(
                || found.path.display().to_string(),
                |n| n.to_string_lossy().into_owned(),
            );
            self.host.notify(
                Level::Warning,
                format!("{name} plays without some of its samples: {first}"),
            );
        }
        if let Ok(mut loaded) = self.loaded_sfz.lock() {
            loaded.push(LoadedSfz {
                path: found.path.clone(),
                modified,
                size,
                sfz: sfz.clone(),
            });
        }
        Ok(sfz)
    }

    /// The set `found`, loaded, or taken from those already loaded.
    fn load(&self, found: &sets::Found) -> Result<Arc<SoundFont>, Error> {
        let meta = std::fs::metadata(&found.path).map_err(|e| read_error(&found.path, e))?;
        let modified = meta.modified().ok();
        let size = meta.len();
        if let Ok(loaded) = self.loaded.lock()
            && let Some(l) = loaded
                .iter()
                .find(|l| l.path == found.path && l.modified == modified && l.size == size)
        {
            return Ok(l.font.clone());
        }
        let font = Arc::new(self.read(&found.path, size, modified)?);
        if let Ok(mut loaded) = self.loaded.lock() {
            loaded.push(Loaded {
                path: found.path.clone(),
                modified,
                size,
                font: font.clone(),
            });
        }
        Ok(font)
    }

    /// Reads the set at `path`, whatever its kind: what its first bytes
    /// say, not its name.
    fn read(
        &self,
        path: &Path,
        size: u64,
        modified: Option<SystemTime>,
    ) -> Result<SoundFont, Error> {
        let mut head = [0u8; 4096];
        let n = std::fs::File::open(path)
            .and_then(|mut f| f.read(&mut head))
            .map_err(|e| read_error(path, e))?;
        let head = &head[..n];
        if head.starts_with(b"RIFF") && head.get(8..12) == Some(b"DLS ") {
            let file = std::fs::read(path).map_err(|e| read_error(path, e))?;
            let (sf2, _left_out) = dls::to_sf2(&file).map_err(|e| unplayable(path, e.message))?;
            return SoundFont::new(&mut std::io::Cursor::new(&sf2))
                .map_err(|e| unplayable(path, e));
        }
        if !sf3::is_sf3(head) {
            // SoundFont 2, read straight from the file.
            let file = std::fs::File::open(path).map_err(|e| read_error(path, e))?;
            return SoundFont::new(&mut std::io::BufReader::new(file))
                .map_err(|e| unplayable(path, e));
        }
        // SoundFont 3: decoded once, then kept in the cache folder.
        let cache = self.host.folders().ok().map(|f| {
            f.cache
                .join(format!("{:016x}.sf2", fingerprint(path, size, modified)))
        });
        if let Some(cached) = &cache
            && let Ok(file) = std::fs::File::open(cached)
            && let Ok(font) = SoundFont::new(&mut std::io::BufReader::new(file))
        {
            return Ok(font);
        }
        let file = std::fs::read(path).map_err(|e| read_error(path, e))?;
        let sf2 = sf3::to_sf2(&file).map_err(|e| unplayable(path, e.message))?;
        drop(file);
        let font =
            SoundFont::new(&mut std::io::Cursor::new(&sf2)).map_err(|e| unplayable(path, e))?;
        if let Some(cached) = &cache {
            // Written whole under another name, then renamed: a set half
            // written is never read. A cache that can't be written only
            // means decoding again next time.
            let part = cached.with_extension("part");
            if std::fs::write(&part, &sf2).is_ok() {
                let _ = std::fs::rename(&part, cached);
            }
            let _ = std::fs::remove_file(&part);
        }
        Ok(font)
    }

    /// No sound set at all: the footer says where one goes (the host's own
    /// `soundfonts` folder, which inside OxiGuitar's Flatpak is the
    /// Flatpak's) and links to the page on getting one, the sound-set
    /// installer first (#163).
    fn tell_no_sets(&self) {
        let place = user_folder(&self.host).map_or_else(
            || "OxiGuitar's soundfonts folder".to_owned(),
            |p| p.display().to_string(),
        );
        self.host.notify_with_link(
            Level::Warning,
            format!(
                "No sound set found. Put a SoundFont (.sf2 or .sf3) or SFZ set in {place}, \
                 or install the recommended ones with the sound-set installer."
            ),
            "Better sounds",
            BETTER_SOUNDS,
        );
    }

    /// Advises, once (the host keeps what the user silenced), that only the
    /// system's sets play, with a link to the manual's page on better ones.
    fn advise_sets(&self) {
        let advice = Advice {
            id: ADVICE_NO_SOUND_SETS.into(),
            title: "Only basic sounds are installed".into(),
            text: "OxiGuitar is playing with your system's basic sound set. \
                   Free recorded sets for guitars, basses and drums sound far \
                   better. The sound-set installer fetches the ones we \
                   recommend, after asking you (on Linux: oxiguitar-install-sounds); \
                   then pick them in Tools, Plugins, MIDI settings. OxiGuitar \
                   itself downloads nothing; the page below says how."
                .into(),
            links: vec![Link {
                text: "Better sounds: the sound-set installer".into(),
                url: BETTER_SOUNDS.into(),
            }],
        };
        // Shown once, unless the user silences it; a host that can't show
        // it now has nothing better to do with it.
        let _ = self.host.advise(advice);
    }
}

impl Plugin for MidiPlugin {
    fn start(host: Host) -> Result<MidiPlugin, Error> {
        Ok(MidiPlugin {
            window: settings::Window::new(host.clone()),
            host,
            loaded: Mutex::default(),
            loaded_sfz: Mutex::default(),
            samples: sfz::Samples::default(),
            told_no_sets: Mutex::default(),
        })
    }

    fn instrument(&self, id: &str) -> Option<&dyn Instrument> {
        (id == INSTRUMENT).then_some(self as &dyn Instrument)
    }

    fn tool(&self, id: &str) -> Option<&dyn Tool> {
        (id == settings::DIALOG).then_some(&self.window as &dyn Tool)
    }

    fn ui(&self) -> Option<&dyn Ui> {
        Some(self)
    }
}

/// A callback's argument `i`, a whole number from 0.
fn index(args: &[View], i: usize) -> Option<usize> {
    match args.get(i) {
        Some(View::Number(n)) if *n >= 0.0 && n.fract() == 0.0 => Some(*n as usize),
        _ => None,
    }
}

/// The plugin's view (`ui/midi.slint`): the Sound Sets window.
impl Ui for MidiPlugin {
    fn shown(&self, view: &str, _track: Option<&TrackView>) -> Result<(), Error> {
        match view {
            settings::DIALOG => self.host.set_view(view, self.window.properties()),
            _ => Ok(()),
        }
    }

    fn callback(&self, view: &str, callback: &str, args: Vec<View>) -> Result<(), Error> {
        match (view, callback) {
            (settings::DIALOG, "chosen") => {
                let (Some(row), Some(i)) = (index(&args, 0), index(&args, 1)) else {
                    return Ok(());
                };
                self.window.choose(row, i)?;
                self.host.set_view(view, self.window.properties())
            }
            // Not answered with the properties: the slider holds its own
            // value while it is dragged.
            (settings::DIALOG, "level") => match (index(&args, 0), args.get(1)) {
                (Some(row), Some(View::Number(db))) => self.window.set_level(row, *db as f32),
                _ => Ok(()),
            },
            (settings::DIALOG, "better-sounds") => links::open(BETTER_SOUNDS)
                .map_err(|why| Error::new(oxiguitar_plugin::ErrorKind::Failed, why)),
            (settings::DIALOG, "ok" | "cancel") => {
                self.window.finish(callback == "ok")?;
                self.host.close_view(view)
            }
            _ => Ok(()),
        }
    }

    /// The window closed by the user (its close button, Escape) forgets
    /// the picks, as Cancel does.
    fn closed(&self, view: &str, _accepted: bool) -> Result<(), Error> {
        match view {
            settings::DIALOG => self.window.finish(false),
            _ => Ok(()),
        }
    }
}

impl Instrument for MidiPlugin {
    fn prepare(&self, prepare: &Prepare) -> Result<Box<dyn Renderer>, Error> {
        let found = playable(&self.host);
        if let Ok(mut told) = self.told_no_sets.lock() {
            if found.is_empty() && !*told {
                self.tell_no_sets();
            }
            *told = found.is_empty();
        }
        if found.is_empty() {
            let place = user_folder(&self.host).map_or_else(
                || "the soundfonts folder".to_owned(),
                |p| p.display().to_string(),
            );
            return Err(Error::new(
                ErrorKind::NotFound,
                format!("no sound set found: put a SoundFont (.sf2 or .sf3) file in {place}"),
            ));
        }
        let picks = self.host.settings().unwrap_or_default();
        let mut used: Vec<&sets::Found> = Vec::new();
        let mut sounds = Vec::with_capacity(prepare.tracks.len());
        let mut said: Vec<&std::path::Path> = Vec::new();
        for t in &prepare.tracks {
            // The Sound Sets dialog's row for the track's instrument: a track
            // gets another sound by changing its instrument (the Track tab's
            // section Sound is gone, mateusrdp/oxiguitar#353).
            let pick = settings::chosen(&picks, settings::Role::of(t), &found);
            // The pick, then every General MIDI set in order, until one
            // loads.
            let mut first_error = None;
            let mut sound = None;
            for f in pick
                .into_iter()
                .chain(found.iter().filter(|f| f.kind != sets::Kind::Sfz))
            {
                let loaded = if f.kind == sets::Kind::Sfz {
                    self.load_sfz(f).map(play::Sound::Sfz)
                } else {
                    self.load(f).map(play::Sound::Font)
                };
                match loaded {
                    Ok(loaded) => {
                        if !used.iter().any(|u| u.path == f.path) {
                            used.push(f);
                        }
                        sound = Some(loaded);
                        break;
                    }
                    Err(e) => {
                        if f.kind == sets::Kind::Sfz && !said.contains(&f.path.as_path()) {
                            said.push(&f.path);
                            self.host.notify(
                                Level::Warning,
                                format!("{}; playing a General MIDI set instead", e.message),
                            );
                        }
                        first_error.get_or_insert(e);
                    }
                }
            }
            match sound {
                Some(s) => sounds.push(s),
                None => {
                    return Err(first_error
                        .unwrap_or_else(|| Error::new(ErrorKind::NotFound, "no sound set loads")));
                }
            }
        }
        // Only the sets in use stay loaded, and only their samples.
        if let Ok(mut loaded) = self.loaded.lock() {
            loaded.retain(|l| used.iter().any(|u| u.path == l.path));
        }
        if let Ok(mut loaded) = self.loaded_sfz.lock() {
            loaded.retain(|l| used.iter().any(|u| u.path == l.path));
        }
        self.samples.trim();
        if settings::only_basic(&used) {
            self.advise_sets();
        }
        // How each kind of stroke sounds, as the picking plugin's settings
        // window tunes it; our defaults (the same numbers) without it.
        let calibration = self
            .host
            .call_service(PICKING_SOUND.0, PICKING_SOUND.1, b"")
            .map_or_else(
                |_| pluck::Calibration::default(),
                |b| pluck::Calibration::from_json(&b),
            );
        Ok(Box::new(
            play::Player::new(prepare, &sounds, calibration)?
                .with_levels(self.window.levels(&picks)),
        ))
    }
}

oxiguitar_plugin::export_plugin!(MidiPlugin);

#[cfg(test)]
mod ui_tests {
    use super::*;

    /// The file compiles as OxiGuitar compiles it, and its two components
    /// have every property and callback the plugin sets and hears.
    #[test]
    fn the_slint_file_has_what_the_plugin_sets_and_hears() {
        let file = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("ui/midi.slint");
        let compiled = oxiguitar_plugin_test::compile_ui_file(&file).unwrap();
        let component = |name: &str| {
            compiled
                .components
                .iter()
                .find(|c| c.name == name)
                .unwrap_or_else(|| panic!("{name}"))
        };
        let window = settings::Window::new(Host::detached());
        let dialog = component("SoundSetsWindow");
        for (name, _) in window.properties() {
            assert!(dialog.properties.contains(&name), "{name}");
        }
        for name in ["chosen", "level", "better-sounds", "ok", "cancel"] {
            assert!(dialog.callbacks.iter().any(|p| p == name), "{name}");
        }
    }

    /// A row's slider is heard at once; Cancel puts the saved level back.
    #[test]
    fn a_rows_level_is_heard_at_once_and_cancel_puts_it_back() {
        let window = settings::Window::new(Host::detached());
        let levels = window.levels(&Default::default());
        let drums = settings::Role::Drums;
        let row = settings::Role::ALL
            .iter()
            .position(|&r| r == drums)
            .unwrap();
        window.set_level(row, -6.0).unwrap();
        assert!((levels.gain(drums) - 0.501).abs() < 0.001);
        assert!(window.set_level(99, 0.0).is_err());
        let rows = window.properties();
        let View::List(rows) = &rows.iter().find(|(n, _)| n == "rows").unwrap().1 else {
            panic!()
        };
        let View::Struct(fields) = &rows[row] else {
            panic!()
        };
        assert!(fields.contains(&("level".into(), View::Number(-6.0))));
        window.finish(false).unwrap();
        assert_eq!(levels.gain(drums), 1.0);
    }

    /// A pick in the window is a draft: Cancel forgets it, and the rows
    /// show Automatic again.
    #[test]
    fn the_window_s_picks_are_a_draft_until_ok() {
        let window = settings::Window::new(Host::detached());
        assert!(window.choose(99, 0).is_err());
        window.choose(0, 0).unwrap();
        window.finish(false).unwrap();
        let rows = window.properties();
        let View::List(rows) = &rows.iter().find(|(n, _)| n == "rows").unwrap().1 else {
            panic!()
        };
        assert_eq!(rows.len(), settings::Role::ALL.len());
    }
}
