// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Mateus Rocha de Paula and the OxiGuitar contributors

//! The plugin's Sound Sets window (Plugins → MIDI Sound Sets…, drawn by
//! `ui/midi.slint`'s `SoundSetsWindow`; it was the core's settings window
//! until the core stopped owning anything of a plugin, ADR 0012 of
//! OxiGuitar, and #19): a set for clean,
//! overdriven and distorted
//! electric guitars, nylon and steel-string guitars, basses, drums and everything else,
//! for every file (Mateus, 21 Oct 2026; Guitars split in two on 26 Oct 2026,
//! since an SFZ guitar is one or the other; electric guitars split in three
//! on 3 Nov 2026, #152, as General MIDI names them; acoustic guitars split
//! into nylon and steel strings on 4 Nov 2026), kept in the plugin's
//! own settings as each set's path.
//! Until the user picks, the best General MIDI set found plays; an SFZ
//! instrument plays only where picked.
//!
//! The dialog changes a draft and lists the sets found when it opened, so a
//! pick is answered at once and nothing is saved or loaded: OK writes the
//! draft to the settings (and OxiGuitar then loads the new sets, once),
//! Cancel forgets it (#19: each pick used to be saved and loaded at once,
//! and picks made meanwhile queued up).

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::SystemTime;

use oxiguitar_plugin::audio::PreparedTrack;
use oxiguitar_plugin::serde_json::{Map, Value};
use oxiguitar_plugin::{Error, Host, InstrumentClass, Tool, Value as View};

use crate::levels::{self, Levels};
use crate::sets::{self, Found, Kind, Origin};

/// The kinds of track the window picks a set for.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Role {
    CleanGuitars,
    OverdrivenGuitars,
    DistortedGuitars,
    NylonGuitars,
    SteelGuitars,
    Basses,
    Drums,
    Other,
}

/// The key 0.9's settings kept one pick for both kinds of guitar under.
const GUITARS: &str = "guitars";

/// The key the settings (and a set's `oxiguitar-set.json`) named acoustic
/// guitars under, one row for nylon and steel strings alike, until they were
/// split (4 Nov 2026).
pub(crate) const ACOUSTIC_GUITARS: &str = "acoustic-guitars";

/// The key the settings kept one pick for every electric guitar under,
/// until the three electric rows (#152).
pub(crate) const ELECTRIC_GUITARS: &str = "electric-guitars";

impl Role {
    pub(crate) const ALL: [Role; 8] = [
        Role::CleanGuitars,
        Role::OverdrivenGuitars,
        Role::DistortedGuitars,
        Role::NylonGuitars,
        Role::SteelGuitars,
        Role::Basses,
        Role::Drums,
        Role::Other,
    ];

    /// Its key in the settings and its widget's id.
    pub(crate) fn key(self) -> &'static str {
        match self {
            Role::CleanGuitars => "clean-guitars",
            Role::OverdrivenGuitars => "overdriven-guitars",
            Role::DistortedGuitars => "distorted-guitars",
            Role::NylonGuitars => "nylon-guitars",
            Role::SteelGuitars => "steel-guitars",
            Role::Basses => "basses",
            Role::Drums => "drums",
            Role::Other => "other",
        }
    }

    /// The role a key names (as `oxiguitar-set.json` writes it).
    pub(crate) fn from_key(key: &str) -> Option<Role> {
        Role::ALL.into_iter().find(|r| r.key() == key)
    }

    /// The roles a set's `oxiguitar-set.json` key names: one, the three
    /// electric ones for the key before #152, `electric-guitars`, or both
    /// acoustic ones for the key before they were split, `acoustic-guitars`.
    pub(crate) fn of_key(key: &str) -> Vec<Role> {
        if key == ELECTRIC_GUITARS {
            Role::ALL.into_iter().filter(|r| r.electric()).collect()
        } else if key == ACOUSTIC_GUITARS {
            Role::ALL.into_iter().filter(|r| r.acoustic()).collect()
        } else {
            Role::from_key(key).into_iter().collect()
        }
    }

    pub(crate) fn title(self) -> &'static str {
        match self {
            Role::CleanGuitars => "Clean guitars",
            Role::OverdrivenGuitars => "Overdriven guitars",
            Role::DistortedGuitars => "Distorted guitars",
            Role::NylonGuitars => "Nylon-string guitars",
            Role::SteelGuitars => "Steel-string guitars",
            Role::Basses => "Basses",
            Role::Drums => "Drums",
            Role::Other => "Everything else",
        }
    }

    fn guitar(self) -> bool {
        self.electric() || self.acoustic()
    }

    fn acoustic(self) -> bool {
        matches!(self, Role::NylonGuitars | Role::SteelGuitars)
    }

    fn electric(self) -> bool {
        matches!(
            self,
            Role::CleanGuitars | Role::OverdrivenGuitars | Role::DistortedGuitars
        )
    }

    /// The role of a track: drum kits; basses by their General MIDI
    /// program (32 to 39: acoustic, electric, fretless, slap and synth);
    /// guitars, nylon (24), steel (25), overdriven (29), distorted (30) or
    /// clean (26 jazz, 27 clean, 28 muted, 31 harmonics); then the rest,
    /// the other fretted instruments (banjo, sitar…) among them, so they
    /// keep their General MIDI sounds whatever the guitars play.
    pub(crate) fn of(track: &PreparedTrack) -> Role {
        if track.percussion {
            Role::Drums
        } else if (32..=39).contains(&track.program) {
            Role::Basses
        } else if track.info.class == InstrumentClass::Fretted && track.program == 24 {
            Role::NylonGuitars
        } else if track.info.class == InstrumentClass::Fretted && track.program == 25 {
            Role::SteelGuitars
        } else if track.info.class == InstrumentClass::Fretted && (26..=31).contains(&track.program)
        {
            match track.program {
                29 => Role::OverdrivenGuitars,
                30 => Role::DistortedGuitars,
                _ => Role::CleanGuitars,
            }
        } else {
            Role::Other
        }
    }

    /// What `settings` picks for this role: its own key; for electric
    /// guitars, the one pick they shared before #152; for guitars, 0.9's
    /// one pick for both kinds.
    fn pick(self, settings: &Map<String, Value>) -> Option<&str> {
        settings
            .get(self.key())
            .or_else(|| {
                self.electric()
                    .then(|| settings.get(ELECTRIC_GUITARS))
                    .flatten()
            })
            .or_else(|| {
                self.acoustic()
                    .then(|| settings.get(ACOUSTIC_GUITARS))
                    .flatten()
            })
            .or_else(|| self.guitar().then(|| settings.get(GUITARS)).flatten())
            .and_then(Value::as_str)
    }
}

/// The set `settings` picks for `role` among `found`, if it picks one that
/// is still there; else [`automatic`].
pub(crate) fn chosen<'a>(
    settings: &Map<String, Value>,
    role: Role,
    found: &'a [Found],
) -> Option<&'a Found> {
    role.pick(settings)
        .and_then(|p| {
            found
                .iter()
                .find(|f| f.path.as_os_str() == std::ffi::OsStr::new(p))
        })
        .or_else(|| automatic(role, found))
}

/// What `role` plays where nothing is picked: the best set whose
/// `oxiguitar-set.json` names the role (the sound-set installer's sets do),
/// so better sounds are used as soon as they are installed; else the best
/// General MIDI set. An SFZ instrument that doesn't name its role plays only
/// where picked (Mateus, 26 Oct 2026; 4 Nov 2026 for the sets that do).
/// `found` is best first: the user's before the installed ones, those before
/// the system's, then the larger before the smaller. Among the sets that
/// name the role, the lowest `order` plays (the installer's drum kits: the
/// one it recommends, whichever others are installed too); a set without
/// one comes after those with one.
pub(crate) fn automatic(role: Role, found: &[Found]) -> Option<&Found> {
    let named = |f: &&Found| f.info.as_ref().is_some_and(|i| i.roles.contains(&role));
    let order = |f: &&Found| f.info.as_ref().and_then(|i| i.order).unwrap_or(u32::MAX);
    // A set with several patches plays only its recommended one unpicked.
    found
        .iter()
        .filter(|f| named(f) && f.info.as_ref().is_some_and(|i| i.plays_unpicked(&f.path)))
        .min_by_key(order)
        .or_else(|| found.iter().filter(named).min_by_key(order))
        .or_else(|| found.iter().find(|f| f.kind != Kind::Sfz))
}

/// How the window names an SFZ instrument: its set's folder (the first
/// folder under the `soundfonts` folder) and its own name.
fn sfz_label(f: &Found, user: Option<&Path>) -> String {
    let stem = f
        .path
        .file_stem()
        .map_or_else(String::new, |s| s.to_string_lossy().into_owned());
    let set = user
        .and_then(|u| f.path.strip_prefix(u).ok())
        .and_then(|rest| rest.components().next())
        .map(|c| c.as_os_str().to_string_lossy().into_owned())
        .filter(|s| f.path.file_name().is_none_or(|n| n != s.as_str()));
    match set {
        Some(set) => format!("{set}: {stem} (SFZ)"),
        None => format!("{stem} (SFZ)"),
    }
}

/// How the window names a set: by the file's name, or by the name its
/// `oxiguitar-set.json` gives, with the licence and the credit it names.
fn label(f: &Found) -> String {
    let file = f.path.file_name().map_or_else(
        || f.path.display().to_string(),
        |n| n.to_string_lossy().into_owned(),
    );
    let whose = match f.origin {
        Origin::User => "yours",
        Origin::Installed => "installed",
        Origin::System => "the system's",
    };
    let size = f.size.div_ceil(1_000_000);
    let Some(info) = f.info.as_ref() else {
        return format!("{file} ({whose}, {size} MB)");
    };
    if let Some(short) = info.short_label(&f.path) {
        return short;
    }
    let mut label = match &info.name {
        Some(name) => format!("{name}: {file}"),
        None => file,
    };
    let mut notes = vec![whose.to_string(), format!("{size} MB")];
    notes.extend(info.licence.clone());
    notes.extend(info.credit.as_ref().map(|c| format!("by {c}")));
    label.push_str(&format!(" ({})", notes.join(", ")));
    label
}

/// Whether an SFZ file plays as an instrument, as it was when checked.
#[derive(Debug)]
struct Checked {
    path: PathBuf,
    modified: Option<SystemTime>,
    size: u64,
    instrument: bool,
}

/// The id of the dialog (a tab whose area is `dialog`) and of the tool
/// that opens it, in the manifest.
pub(crate) const DIALOG: &str = "sound-sets";

/// The Sound Sets dialog and the tool that opens it.
#[derive(Debug)]
pub(crate) struct Window {
    pub(crate) host: Host,
    /// The SFZ files checked so far.
    checked: Mutex<Vec<Checked>>,
    /// While the dialog is open: the sets found when it opened, which it
    /// lists until it closes.
    listed: Mutex<Option<Vec<Found>>>,
    /// While the dialog is open and something was picked: the settings as
    /// the dialog has them, which OK writes.
    draft: Mutex<Option<Map<String, Value>>>,
    /// Each row's level, as heard now: the saved one, or the draft's while
    /// a slider moves it. Shared with every playing song.
    levels: Arc<Levels>,
}

impl Window {
    pub(crate) fn new(host: Host) -> Window {
        Window {
            host,
            checked: Mutex::new(Vec::new()),
            listed: Mutex::new(None),
            draft: Mutex::new(None),
            levels: Arc::new(Levels::default()),
        }
    }

    /// The rows' levels for a song to play at: `saved`'s, unless a slider
    /// in the open window is moving them.
    pub(crate) fn levels(&self, saved: &Map<String, Value>) -> Arc<Levels> {
        if self.draft.lock().is_ok_and(|d| d.is_none()) {
            self.levels.load(saved);
        }
        self.levels.clone()
    }

    /// The sets the dialog lists: those found when it opened, or now.
    fn listed(&self) -> Vec<Found> {
        let listed = self.listed.lock().ok().and_then(|l| l.as_ref().cloned());
        listed.unwrap_or_else(|| self.found())
    }

    /// The settings as the dialog has them: its draft, or what is saved.
    fn current(&self) -> Map<String, Value> {
        let draft = self.draft.lock().ok().and_then(|d| d.as_ref().cloned());
        draft.unwrap_or_else(|| self.host.settings().unwrap_or_default())
    }

    /// Every set found, the General MIDI ones first, then the SFZ
    /// instruments that play on their own.
    pub(crate) fn found(&self) -> Vec<Found> {
        let found = crate::playable(&self.host);
        let (sfz, mut sets): (Vec<Found>, Vec<Found>) =
            found.into_iter().partition(|f| f.kind == Kind::Sfz);
        let mut sfz: Vec<Found> = sfz
            .into_iter()
            .filter(|f| self.instrument(&f.path))
            .collect();
        sfz.sort_by(|a, b| a.path.cmp(&b.path));
        sets.extend(sfz);
        sets
    }

    /// Whether the SFZ file at `path` is an instrument, not a part others
    /// include: it has regions, and every `$name` it uses is defined
    /// (Karoryfer's sets keep parts that work only when included). Kept
    /// while the file is unchanged.
    fn instrument(&self, path: &Path) -> bool {
        let meta = std::fs::metadata(path).ok();
        let modified = meta.as_ref().and_then(|m| m.modified().ok());
        let size = meta.as_ref().map_or(0, std::fs::Metadata::len);
        if let Ok(checked) = self.checked.lock()
            && let Some(c) = checked
                .iter()
                .find(|c| c.path == path && c.modified == modified && c.size == size)
        {
            return c.instrument;
        }
        let instrument = crate::sfz::text::read(path).is_ok_and(|t| {
            t.items
                .iter()
                .any(|i| matches!(i, crate::sfz::text::Item::Header(h) if h == "region"))
                && !t.problems.iter().any(|p| p.ends_with("isn't defined"))
                && !matches!(t.items.first(), Some(crate::sfz::text::Item::Opcode(..)))
        });
        if let Ok(mut checked) = self.checked.lock() {
            checked.retain(|c| c.path != path);
            checked.push(Checked {
                path: path.to_path_buf(),
                modified,
                size,
                instrument,
            });
        }
        instrument
    }

    pub(crate) fn label(&self, f: &Found) -> String {
        let short = f.info.as_ref().and_then(|i| i.short_label(&f.path));
        if let Some(short) = short {
            short
        } else if f.kind == Kind::Sfz {
            sfz_label(f, crate::user_folder(&self.host).as_deref())
        } else {
            label(f)
        }
    }
}

/// Whether the window advises better sounds at its top in full (Mateus,
/// 27 Oct 2026: in the settings window, now the Sound Sets window, and the
/// footer both, with the link, towards SFZ): when only the system's sets
/// play. Otherwise it gives the link in a line. OxiGuitar downloads
/// nothing, so the link opens the manual's page, which says what to get,
/// where, and what to pick here.
fn only_system(found: &[Found]) -> bool {
    found.iter().all(|f| f.origin == Origin::System)
}

/// Plugins → MIDI Sound Sets…: it doesn't edit the score, so it works with
/// no score open and while the song plays. Each opening starts from what
/// is saved, with the sets there are now.
impl Tool for Window {
    fn run(&self, _options: Option<&oxiguitar_plugin::serde_json::Value>) -> Result<String, Error> {
        let found = self.found();
        if let Ok(mut listed) = self.listed.lock() {
            *listed = Some(found);
        }
        if let Ok(mut draft) = self.draft.lock() {
            *draft = None;
        }
        self.host.set_view(DIALOG, self.properties())?;
        self.host.show_view(DIALOG)?;
        Ok(String::new())
    }
}

impl Window {
    /// The window's properties: the advice, a choice per row, the folder.
    pub(crate) fn properties(&self) -> Vec<(String, View)> {
        let settings = self.current();
        let found = self.listed();
        let labels: Vec<String> = found.iter().map(|f| self.label(f)).collect();
        let rows = Role::ALL
            .into_iter()
            .map(|role| {
                let plays = automatic(role, &found)
                    .map_or_else(|| "none found".to_owned(), |f| self.label(f));
                let mut options = vec![View::String(format!("Automatic: {plays}"))];
                options.extend(labels.iter().cloned().map(View::String));
                let picked = role
                    .pick(&settings)
                    .and_then(|p| {
                        found
                            .iter()
                            .position(|f| f.path.as_os_str() == std::ffi::OsStr::new(p))
                    })
                    .map_or(0, |i| i + 1);
                View::Struct(vec![
                    ("title".into(), View::String(role.title().into())),
                    ("options".into(), View::List(options)),
                    ("picked".into(), View::Number(picked as f64)),
                    (
                        "level".into(),
                        View::Number(f64::from(levels::saved(&settings, role))),
                    ),
                ])
            })
            .collect();
        let folder = crate::user_folder(&self.host).map_or_else(
            || "the soundfonts folder".to_owned(),
            |p| p.display().to_string(),
        );
        vec![
            ("level-min".into(), View::Number(f64::from(levels::RANGE.0))),
            ("level-max".into(), View::Number(f64::from(levels::RANGE.1))),
            ("only-basic".into(), View::Bool(only_system(&found))),
            ("rows".into(), View::List(rows)),
            ("can-pick".into(), View::Bool(!found.is_empty())),
            ("folder".into(), View::String(folder)),
        ]
    }

    /// The user picked option `i` of the row `row` (in [`Role::ALL`]'s
    /// order): Automatic, then each set listed.
    pub(crate) fn choose(&self, row: usize, i: usize) -> Result<(), Error> {
        let Some(role) = Role::ALL.get(row).copied() else {
            return Err(Error::not_found(format!("no row {row}")));
        };
        let found = self.listed();
        let mut settings = self.current();
        // The older shared picks go to every row they stood for, so
        // picking one row leaves the others as they were: the electric one
        // (before #152) to the three electric rows, then 0.9's one for
        // guitars to every guitar row still without a pick.
        if role.guitar() {
            if let Some(old) = settings.remove(ELECTRIC_GUITARS) {
                for r in Role::ALL.into_iter().filter(|r| r.electric()) {
                    settings.entry(r.key()).or_insert_with(|| old.clone());
                }
            }
            if let Some(old) = settings.remove(ACOUSTIC_GUITARS) {
                for r in Role::ALL.into_iter().filter(|r| r.acoustic()) {
                    settings.entry(r.key()).or_insert_with(|| old.clone());
                }
            }
            if let Some(old) = settings.remove(GUITARS) {
                for r in Role::ALL.into_iter().filter(|r| r.guitar()) {
                    settings.entry(r.key()).or_insert_with(|| old.clone());
                }
            }
        }
        match i.checked_sub(1).and_then(|i| found.get(i)) {
            Some(f) => {
                settings.insert(role.key().into(), f.path.display().to_string().into());
            }
            None => {
                settings.remove(role.key());
            }
        }
        if let Ok(mut draft) = self.draft.lock() {
            *draft = Some(settings);
        }
        Ok(())
    }

    /// The user moved row `row`'s slider to `db`: heard at once, in the
    /// song playing now, and kept in the draft for OK.
    pub(crate) fn set_level(&self, row: usize, db: f32) -> Result<(), Error> {
        let Some(role) = Role::ALL.get(row).copied() else {
            return Err(Error::not_found(format!("no row {row}")));
        };
        let mut settings = self.current();
        levels::save(&mut settings, role, db);
        self.levels.set(role, levels::saved(&settings, role));
        if let Ok(mut draft) = self.draft.lock() {
            *draft = Some(settings);
        }
        Ok(())
    }

    /// OK writes the picks and levels, if any were changed; Cancel (or
    /// closing the window) forgets them, and the levels go back to the
    /// saved ones. Either way the window lets go of its list.
    pub(crate) fn finish(&self, ok: bool) -> Result<(), Error> {
        let draft = self.draft.lock().ok().and_then(|mut d| d.take());
        if let Ok(mut listed) = self.listed.lock() {
            *listed = None;
        }
        match draft {
            Some(settings) if ok => self.host.set_settings(&settings),
            Some(_) => {
                self.levels.load(&self.host.settings().unwrap_or_default());
                Ok(())
            }
            None => Ok(()),
        }
    }
}

/// Whether every set in `used` is the system's (all basic, Mateus, 25 Oct
/// 2026: every system set counts as basic, any set of the user's doesn't).
pub(crate) fn only_basic(used: &[&Found]) -> bool {
    !used.is_empty() && used.iter().all(|f| f.origin == sets::Origin::System)
}

#[cfg(test)]
mod tests {
    use std::path::PathBuf;

    use oxiguitar_plugin::api::message::TrackInfo;

    use super::*;
    use crate::sets::Kind;

    fn track(program: u8, percussion: bool, class: InstrumentClass) -> PreparedTrack {
        PreparedTrack {
            info: TrackInfo {
                index: 0,
                name: String::new(),
                class,
            },
            program,
            percussion,
            tuning: Vec::new(),
            capo: 0,
            settings: "{}".into(),
        }
    }

    #[test]
    fn tracks_fall_into_the_eight_roles() {
        let electric = |p| Role::of(&track(p, false, InstrumentClass::Fretted));
        assert_eq!(
            [26, 27, 28, 29, 30, 31].map(electric),
            [
                Role::CleanGuitars,
                Role::CleanGuitars,
                Role::CleanGuitars,
                Role::OverdrivenGuitars,
                Role::DistortedGuitars,
                Role::CleanGuitars
            ]
        );
        assert_eq!(
            Role::of(&track(24, false, InstrumentClass::Fretted)),
            Role::NylonGuitars
        );
        assert_eq!(
            Role::of(&track(25, false, InstrumentClass::Fretted)),
            Role::SteelGuitars
        );
        assert_eq!(
            Role::of(&track(105, false, InstrumentClass::Fretted)),
            Role::Other
        );
        assert_eq!(
            Role::of(&track(33, false, InstrumentClass::Fretted)),
            Role::Basses
        );
        assert_eq!(
            Role::of(&track(35, false, InstrumentClass::Fretless)),
            Role::Basses
        );
        assert_eq!(
            Role::of(&track(38, false, InstrumentClass::Synth)),
            Role::Basses
        );
        assert_eq!(
            Role::of(&track(0, true, InstrumentClass::Drums)),
            Role::Drums
        );
        assert_eq!(
            Role::of(&track(0, false, InstrumentClass::Keyboard)),
            Role::Other
        );
    }

    fn found(name: &str, origin: Origin) -> Found {
        Found {
            path: PathBuf::from(format!("/sets/{name}")),
            size: 1,
            origin,
            kind: Kind::Sf2,
            info: None,
        }
    }

    #[test]
    fn the_lowest_order_plays_among_sets_of_one_role() {
        let kit = |name: &str, json: &str| {
            let mut f = found(name, Origin::Installed);
            f.kind = Kind::Sfz;
            f.info = crate::info::Info::parse(json);
            f
        };
        // Found larger first: the MuldjordKit's file happens to be biggest.
        let sets = [
            kit("drums/Drum Kit.sfz", r#"{"role": "drums", "order": 2}"#),
            kit(
                "naked-drums/Naked Drums GM.sfz",
                r#"{"role": "drums", "order": 1}"#,
            ),
            kit("sm-drums/SM Drums.sfz", r#"{"role": "drums", "order": 0}"#),
            found("FluidR3_GM.sf2", Origin::System),
        ];
        let plays =
            |sets: &[Found]| automatic(Role::Drums, sets).map(|f| f.path.display().to_string());
        assert_eq!(plays(&sets).as_deref(), Some("/sets/sm-drums/SM Drums.sfz"));
        assert_eq!(
            plays(&sets[..2]).as_deref(),
            Some("/sets/naked-drums/Naked Drums GM.sfz")
        );
        // A set that gives no order comes after those that do.
        let mine = kit("mine/Kit.sfz", r#"{"role": "drums"}"#);
        assert_eq!(
            plays(&[mine.clone(), sets[0].clone()]).as_deref(),
            Some("/sets/drums/Drum Kit.sfz")
        );
        assert_eq!(
            plays(&[mine, sets[3].clone()]).as_deref(),
            Some("/sets/mine/Kit.sfz")
        );
    }

    #[test]
    fn a_pick_holds_while_its_set_is_there() {
        let sets = [
            found("best.sf2", Origin::User),
            found("other.sf2", Origin::System),
        ];
        let mut s = Map::new();
        assert_eq!(chosen(&s, Role::Drums, &sets).unwrap().path, sets[0].path);
        s.insert("drums".into(), "/sets/other.sf2".into());
        assert_eq!(chosen(&s, Role::Drums, &sets).unwrap().path, sets[1].path);
        assert_eq!(chosen(&s, Role::Basses, &sets).unwrap().path, sets[0].path);
        s.insert("drums".into(), "/sets/gone.sf2".into());
        assert_eq!(chosen(&s, Role::Drums, &sets).unwrap().path, sets[0].path);
        assert!(chosen(&s, Role::Drums, &[]).is_none());
    }

    #[test]
    fn a_set_s_old_acoustic_role_stands_for_nylon_and_steel() {
        assert_eq!(
            Role::of_key("acoustic-guitars"),
            [Role::NylonGuitars, Role::SteelGuitars]
        );
        assert_eq!(Role::of_key("steel-guitars"), [Role::SteelGuitars]);
        assert!(Role::of_key("tubas").is_empty());
    }

    #[test]
    fn sets_that_name_a_role_play_it_without_a_pick() {
        let mut clean = found("clean/guitar.sfz", Origin::Installed);
        clean.kind = Kind::Sfz;
        clean.info = crate::info::Info::parse(r#"{"role": "clean-guitars"}"#);
        let mut distorted = found("dist/guitar.sfz", Origin::Installed);
        distorted.kind = Kind::Sfz;
        distorted.info = crate::info::Info::parse(r#"{"role": "distorted-guitars"}"#);
        let mut bare = found("bare/guitar.sfz", Origin::User);
        bare.kind = Kind::Sfz;
        let sets = [bare, found("best.sf2", Origin::User), clean, distorted];
        let mut s = Map::new();
        let path = |s: &Map<String, Value>, r| chosen(s, r, &sets).unwrap().path.clone();
        // Each row plays the set made for it; an SFZ set that names no role
        // is not used; the rows nobody made a set for play the best GM set.
        assert_eq!(path(&s, Role::CleanGuitars), sets[2].path);
        assert_eq!(path(&s, Role::DistortedGuitars), sets[3].path);
        assert_eq!(path(&s, Role::OverdrivenGuitars), sets[1].path);
        assert_eq!(path(&s, Role::Drums), sets[1].path);
        // A pick still wins, and so does falling back when the pick is gone.
        s.insert("clean-guitars".into(), "/sets/best.sf2".into());
        assert_eq!(path(&s, Role::CleanGuitars), sets[1].path);
        s.insert("clean-guitars".into(), "/sets/gone.sf2".into());
        assert_eq!(path(&s, Role::CleanGuitars), sets[2].path);
    }

    #[test]
    fn the_old_guitars_pick_holds_for_both_kinds_and_sfz_only_where_picked() {
        let mut sfz = found("kit/guitar.sfz", Origin::User);
        sfz.kind = Kind::Sfz;
        let sets = [sfz, found("best.sf2", Origin::User)];
        let mut s = Map::new();
        // An SFZ instrument is never the best found.
        assert_eq!(
            chosen(&s, Role::DistortedGuitars, &sets).unwrap().path,
            sets[1].path
        );
        s.insert("guitars".into(), "/sets/kit/guitar.sfz".into());
        assert_eq!(
            chosen(&s, Role::DistortedGuitars, &sets).unwrap().path,
            sets[0].path
        );
        assert_eq!(
            chosen(&s, Role::SteelGuitars, &sets).unwrap().path,
            sets[0].path
        );
        assert_eq!(chosen(&s, Role::Basses, &sets).unwrap().path, sets[1].path);
        // The one acoustic pick of before the split stands for both rows.
        s.insert("acoustic-guitars".into(), "/sets/best.sf2".into());
        for r in [Role::NylonGuitars, Role::SteelGuitars] {
            assert_eq!(chosen(&s, r, &sets).unwrap().path, sets[1].path, "{r:?}");
        }
        assert_eq!(
            chosen(&s, Role::DistortedGuitars, &sets).unwrap().path,
            sets[0].path
        );
    }

    /// #152: the one electric pick of before stands for the three electric
    /// rows until each has its own, and picking one row keeps it for the
    /// other two.
    #[test]
    fn the_old_electric_pick_holds_for_the_three_electric_rows() {
        let sets = [found("a.sf2", Origin::User), found("b.sf2", Origin::User)];
        let mut s = Map::new();
        s.insert(ELECTRIC_GUITARS.into(), "/sets/b.sf2".into());
        s.insert(GUITARS.into(), "/sets/a.sf2".into());
        for r in [
            Role::CleanGuitars,
            Role::OverdrivenGuitars,
            Role::DistortedGuitars,
        ] {
            assert_eq!(chosen(&s, r, &sets).unwrap().path, sets[1].path, "{r:?}");
        }
        assert_eq!(
            chosen(&s, Role::SteelGuitars, &sets).unwrap().path,
            sets[0].path,
            "0.9's pick still holds for acoustic guitars"
        );
        s.insert("distorted-guitars".into(), "/sets/a.sf2".into());
        assert_eq!(
            chosen(&s, Role::DistortedGuitars, &sets).unwrap().path,
            sets[0].path
        );
        assert_eq!(
            chosen(&s, Role::CleanGuitars, &sets).unwrap().path,
            sets[1].path
        );
    }

    #[test]
    fn sfz_instruments_are_named_by_their_set_and_their_own_name() {
        let mut f = found("x", Origin::User);
        f.kind = Kind::Sfz;
        f.path = PathBuf::from(
            "/home/u/soundfonts/karoryfer.black-and-green-guitars/Programs/01-green_keyswitch.sfz",
        );
        assert_eq!(
            sfz_label(&f, Some(Path::new("/home/u/soundfonts"))),
            "karoryfer.black-and-green-guitars: 01-green_keyswitch (SFZ)"
        );
        f.path = PathBuf::from("/home/u/soundfonts/loose.sfz");
        assert_eq!(
            sfz_label(&f, Some(Path::new("/home/u/soundfonts"))),
            "loose (SFZ)"
        );
    }

    #[test]
    fn only_the_systems_sets_are_basic() {
        let (mine, theirs) = (found("a.sf2", Origin::User), found("b.dls", Origin::System));
        assert!(only_basic(&[&theirs]));
        assert!(!only_basic(&[&theirs, &mine]));
        assert!(!only_basic(&[]));
    }

    #[test]
    fn better_sounds_are_advised_in_full_while_only_the_systems_sets_play() {
        assert!(only_system(&[found("gm.dls", Origin::System)]));
        assert!(only_system(&[]));
        assert!(!only_system(&[
            found("gm.dls", Origin::System),
            found("FluidR3_GM.sf2", Origin::User),
        ]));
        assert!(crate::BETTER_SOUNDS.starts_with("https://"));
    }

    #[test]
    fn a_sets_info_names_it() {
        let mut set = found("guitars/a.sf2", Origin::Installed);
        assert_eq!(label(&set), "a.sf2 (installed, 1 MB)");
        set.info = crate::info::Info::parse(
            r#"{"name": "Black and Green Guitars", "licence": "CC0", "credit": "Karoryfer"}"#,
        );
        // Short: the source and the patch, nothing else.
        assert_eq!(label(&set), "Black and Green Guitars: a");
        set.info = crate::info::Info::parse(
            r#"{"name": "FreePats", "role": "clean-guitars", "licence": "CC0 1.0",
                "credit": "FreePats (Electric Guitar FSBS, clean)"}"#,
        );
        assert_eq!(label(&set), "FreePats: Electric Guitar FSBS (clean)");
    }

    #[test]
    fn only_the_recommended_patch_plays_unpicked() {
        let info = crate::info::Info::parse(
            r#"{"name": "Karoryfer", "role": "basses", "credit": "Karoryfer (Black and Blue Basses, plucked)",
                "recommended": "Programs/Bass.sfz",
                "patches": {"Programs/Bass.sfz": "plucked", "Programs/01-dark.sfz": "dark"}}"#,
        )
        .map(|i| crate::info::Info {
            dir: Some(PathBuf::from("/sets/bass")),
            ..i
        });
        let mut dark = found("bass/Programs/01-dark.sfz", Origin::Installed);
        dark.info = info.clone();
        let mut plucked = found("bass/Programs/Bass.sfz", Origin::Installed);
        plucked.info = info;
        assert_eq!(label(&dark), "Karoryfer: Black and Blue Basses (dark)");
        assert_eq!(
            label(&plucked),
            "Karoryfer: Black and Blue Basses (plucked)"
        );
        let both = [dark, plucked];
        let plays = automatic(Role::Basses, &both).unwrap();
        assert!(plays.path.ends_with("Bass.sfz"));
    }
}
