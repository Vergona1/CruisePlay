//! The throttle controller of the demo. All of it is invented, and nothing is sent to
//! anything: it answers a second after it was asked.

use std::collections::BTreeMap;

use carlink_core::{
    PedalAbilities, PedalAsked, PedalCommand, PedalFavourite, PedalFound, PedalLevel, PedalLink,
    PedalMode, PedalProof, PedalStatus, PedalUnit,
};

/// Where the made-up unit begins.
const START: (PedalMode, i8) = (PedalMode::Sport, 2);

fn level(value: i8) -> PedalLevel {
    PedalLevel::new(value).unwrap_or(PedalLevel::BASE)
}

fn favourite((mode, value): (PedalMode, i8)) -> PedalFavourite {
    PedalFavourite {
        mode,
        level: level(value),
    }
}

/// A unit that is there and does what it is asked.
fn ready() -> PedalStatus {
    let kept = [(PedalMode::Eco, -2), (PedalMode::City, 0), START];
    PedalStatus {
        link: PedalLink::Ready,
        commands_known: true,
        mode: Some(START.0),
        level: Some(level(START.1)),
        on: Some(true),
        brightness: Some(3),
        control_lock: Some(false),
        serial: PedalProof::Accepted,
        abilities: PedalAbilities {
            brightness_steps: 4,
            control_lock: true,
        },
        units: vec![
            unit(1, "My truck", true, kept.map(favourite).to_vec()),
            unit(2, "The old pickup", false, Vec::new()),
        ],
        ..PedalStatus::default()
    }
}

fn unit(id: u32, name: &str, in_use: bool, favourites: Vec<PedalFavourite>) -> PedalUnit {
    PedalUnit {
        id,
        name: name.to_owned(),
        in_use,
        favourites,
        mode_names: BTreeMap::new(),
    }
}

fn heard() -> Vec<PedalFound> {
    let found = |id, name: &str, bars| PedalFound {
        id,
        name: name.to_owned(),
        bars,
        added: false,
    };
    vec![found(1, "Pedal unit", 4), found(2, "Another unit", 2)]
}

/// A step of the film: it is asked, and the unit confirms it a little later.
pub(super) fn film(picture: u64) -> Option<PedalStatus> {
    const CONFIRMS: u64 = 10;
    let steps = [
        (0, PedalMode::Eco, 0),
        (28, PedalMode::City, 0),
        (66, PedalMode::Sport, 0),
        (104, PedalMode::SportPlus, 0),
        (142, PedalMode::SportPlus, 1),
        (162, PedalMode::SportPlus, 2),
        (182, PedalMode::SportPlus, 3),
        (202, PedalMode::SportPlus, 4),
    ];
    let (at, mode, now) = steps
        .into_iter()
        .rfind(|(at, ..)| [*at, at + CONFIRMS].contains(&picture))?;
    let asks = at == picture && at > 0;
    Some(PedalStatus {
        mode: Some(mode),
        level: Some(level(now)),
        asked: PedalAsked {
            mode: asks && now == 0,
            level: asks && now != 0,
            ..PedalAsked::default()
        },
        ..ready()
    })
}

/// The made-up unit and what it still has to say.
#[derive(Debug)]
pub(super) struct Unit {
    pub status: PedalStatus,
    /// It has this many seconds until it answers.
    due: Option<u8>,
}

impl Default for Unit {
    fn default() -> Self {
        Self {
            status: ready(),
            due: None,
        }
    }
}

impl Unit {
    /// Does what the page asks for; the unit confirms it with [`Self::tick`].
    pub(super) fn handle(&mut self, command: PedalCommand) {
        let status = &mut self.status;
        let now = status.units.iter_mut().find(|unit| unit.in_use);
        match command {
            PedalCommand::SetMode { mode } => {
                (status.mode, status.asked.mode) = (Some(mode), true);
            }
            // Meant for the mode that was on the screen before.
            PedalCommand::SetLevel { mode, .. } | PedalCommand::StepLevel { mode, .. }
                if status.mode != Some(mode) => {}
            PedalCommand::SetLevel { level, .. } => {
                (status.level, status.asked.level) = (Some(level), true);
            }
            PedalCommand::StepLevel { by, .. } => {
                status.level = status.level.map(|level| level.step(by));
                status.asked.level = true;
            }
            PedalCommand::Apply { favourite } => {
                (status.mode, status.level) = (Some(favourite.mode), Some(favourite.level));
                (status.asked.mode, status.asked.level) = (true, true);
            }
            PedalCommand::SetBrightness { step } => {
                (status.brightness, status.asked.brightness) = (Some(step), true);
            }
            PedalCommand::SetControlLock { locked } => {
                (status.control_lock, status.asked.control_lock) = (Some(locked), true);
            }
            PedalCommand::Seek => {
                if matches!(status.link, PedalLink::Gone | PedalLink::Searching) {
                    (status.link, status.waits_for_music) = (PedalLink::Searching, false);
                    self.due = Some(2);
                }
            }
            PedalCommand::Look { on } => {
                status.looking = on;
                if on {
                    status.found.clear();
                }
            }
            // As the real service: only one of the last search, which may have ended.
            PedalCommand::Add { found, .. } if !status.found.iter().any(|f| f.id == found) => {}
            PedalCommand::Add { name, .. } => {
                let id = status.units.iter().map(|unit| unit.id).max().unwrap_or(0) + 1;
                status.units.iter_mut().for_each(|unit| unit.in_use = false);
                let name = Some(name).filter(|name| !name.is_empty());
                let name = name.unwrap_or_else(|| "Pedal Commander".to_owned());
                status.units.push(unit(id, &name, true, Vec::new()));
                status.looking = false;
                status.found.clear();
            }
            PedalCommand::Use { id } => {
                for unit in &mut status.units {
                    unit.in_use = unit.id == id;
                }
            }
            PedalCommand::Rename { id, name } => {
                if let Some(unit) = status.units.iter_mut().find(|unit| unit.id == id) {
                    unit.name = name;
                }
            }
            PedalCommand::Remove { id, .. } => {
                status.units.retain(|unit| unit.id != id);
                if !status.units.iter().any(|unit| unit.in_use)
                    && let Some(unit) = status.units.first_mut()
                {
                    unit.in_use = true;
                }
            }
            PedalCommand::AddFavourite { favourite } => {
                if let Some(unit) = now {
                    unit.favourites.push(favourite);
                }
            }
            PedalCommand::RemoveFavourite { favourite } => {
                if let Some(unit) = now {
                    unit.favourites.retain(|f| *f != favourite);
                }
            }
            PedalCommand::NameMode { mode, name } => {
                if let Some(unit) = now {
                    match name {
                        Some(name) => unit.mode_names.insert(mode, name),
                        None => unit.mode_names.remove(&mode),
                    };
                }
            }
        }
        if self.status.asked.any() || self.status.looking {
            self.due = Some(1);
        }
    }

    /// A second went by. `true` when there is something new.
    pub(super) fn tick(&mut self) -> bool {
        let Some(due) = self.due.take() else {
            return false;
        };
        if due > 1 {
            self.due = Some(due - 1);
            return false;
        }
        if self.status.link == PedalLink::Searching {
            self.status.link = PedalLink::Ready;
        }
        self.status.asked = PedalAsked::default();
        if self.status.looking {
            self.status.found = heard();
        }
        true
    }
}

/// The states that have a look of their own. `None` for a name that is not here.
pub(crate) fn special(name: &str) -> Option<PedalStatus> {
    let mut status = ready();
    let mut set = |(mode, value)| {
        (status.mode, status.level) = (Some(mode), Some(level(value)));
    };
    match name {
        "" | "-options" | "-devices" | "-remove" | "-rename" | "-modes" | "-mode-name"
        | "-about" | "-help" => {}
        "-eco" => set((PedalMode::Eco, -4)),
        "-city" => set((PedalMode::City, 0)),
        "-sport" => set((PedalMode::Sport, -1)),
        "-plus" => set((PedalMode::SportPlus, 4)),
        "-asked" => {
            set((PedalMode::City, 1));
            (status.asked.mode, status.asked.level) = (true, true);
        }
        "-level-unknown" => status.level = None,
        "-silent" => (status.mode, status.level) = (None, None),
        "-unconfirmed" => {
            status.trouble = Some("The unit did not confirm it. Try it again.".to_owned());
        }
        "-off" => status.on = Some(false),
        "-searching" => status.link = PedalLink::Searching,
        "-connecting" => status.link = PedalLink::Connecting,
        "-gone" => status.link = PedalLink::Gone,
        "-music" => (status.link, status.waits_for_music) = (PedalLink::Gone, true),
        "-bluetooth" => status.link = PedalLink::Off,
        "-refused" => {
            (status.link, status.serial) = (PedalLink::Gone, PedalProof::Refused);
        }
        "-new" | "-options-new" => {
            status.commands_known = false;
            (status.link, status.serial) = (PedalLink::Off, PedalProof::Unknown);
            (status.mode, status.level) = (None, None);
            status.abilities = PedalAbilities::default();
        }
        "-bare" => status.units[0].favourites.clear(),
        "-full" => {
            let all = [
                (PedalMode::Eco, -4),
                (PedalMode::Eco, 0),
                (PedalMode::City, 0),
                (PedalMode::City, 3),
                (PedalMode::Sport, 2),
                (PedalMode::SportPlus, 4),
            ];
            status.units[0].favourites = all.map(favourite).to_vec();
        }
        "-names" => {
            let names = &mut status.units[0].mode_names;
            names.insert(PedalMode::Eco, "Snow".to_owned());
            names.insert(PedalMode::Sport, "Sunday mountain road".to_owned());
        }
        "-find" => (status.looking, status.found) = (true, heard()),
        "-find-none" => status.looking = true,
        "-find-ended" => {}
        "-find-first" | "-digits" | "-digits-short" | "-digits-all" | "-name" | "-adding" => {
            (status.looking, status.found) = (true, heard());
            status.units.clear();
        }
        _ => return None,
    }
    Some(status)
}
