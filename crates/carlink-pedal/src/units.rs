//! The units that were added: address, serial number, name, favourites and own names of
//! modes. They lie in a small file that only the daemon can read, and in a second copy
//! beside it: without it a locked unit could not be reached any more.

use std::collections::BTreeMap;
use std::fmt;
use std::path::Path;

use carlink_core::pair::{Files, Paired};
use carlink_core::{
    CoreError, PedalFavourite, PedalMode, PedalSerial, PedalUnit, ServiceError, ServiceResult,
};
use serde::{Deserialize, Serialize};

/// Longest name, characters.
pub const MAX_NAME: usize = 30;
/// More than this fit on no screen.
pub const MAX_UNITS: usize = 8;
/// The same for the favourites of one unit.
pub const MAX_FAVOURITES: usize = 6;
/// The name of a unit whose owner gave none.
const PLAIN_NAME: &str = "Pedal Commander";

/// The Bluetooth address of a unit. It says which vehicle this is, so it is never printed.
#[derive(Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(transparent)]
pub struct Address(String);

impl Address {
    /// `AA:BB:CC:DD:EE:FF`, in upper case. `None` for anything else.
    pub fn parse(text: &str) -> Option<Self> {
        let parts: Vec<&str> = text.split(':').collect();
        let ok = parts.len() == 6
            && parts
                .iter()
                .all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_hexdigit()));
        ok.then(|| Self(text.to_ascii_uppercase()))
    }

    /// The address. Only for the radio.
    pub fn expose(&self) -> &str {
        &self.0
    }
}

impl fmt::Debug for Address {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str("Address([REDACTED])")
    }
}

/// What is kept of one unit.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
struct Kept {
    id: u32,
    address: Address,
    serial: PedalSerial,
    name: String,
    #[serde(default)]
    favourites: Vec<PedalFavourite>,
    #[serde(default)]
    mode_names: BTreeMap<PedalMode, String>,
}

/// All units. Every change is made here first and then saved.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(default)]
pub struct Units {
    /// Grows with each write.
    number: u64,
    in_use: Option<u32>,
    /// A removed number is not given again.
    last_id: u32,
    units: Vec<Kept>,
}

impl Paired for Units {
    const NAME: &str = "pedal";
    fn number(&self) -> u64 {
        self.number
    }
    fn count(&mut self) {
        self.number += 1;
    }
    fn from_older(bytes: &[u8]) -> Option<Self> {
        let file: serde_json::Value = serde_json::from_slice(bytes).ok()?;
        // Something else that can be read is no empty list.
        file.get("units")?;
        serde_json::from_value(file).ok()
    }
}

/// One line, without what steers a screen or a terminal.
pub(crate) fn tidy(name: &str) -> String {
    let words = name.split(|c: char| c.is_control() || c.is_whitespace());
    let words: Vec<&str> = words.filter(|w| !w.is_empty()).collect();
    let name: String = words.join(" ").chars().take(MAX_NAME).collect();
    name.trim_end().to_owned()
}

fn unknown() -> ServiceError {
    ServiceError::not_found("this unit was removed")
}

impl Units {
    /// Reads the file and its copy. `true`: there were some, and both are damaged. The log
    /// does not quote them.
    pub fn load(path: &Path) -> (Self, bool) {
        Files::<Self>::at(path).read()
    }

    /// Writes both, safe against a power cut and only for the daemon. Without units there
    /// are none.
    pub fn save(&mut self, path: &Path) -> Result<(), CoreError> {
        let files = Files::<Self>::at(path);
        if self.units.is_empty() {
            return files.clear(self);
        }
        files.write(self)
    }

    /// Without any unit.
    pub fn is_empty(&self) -> bool {
        self.units.is_empty()
    }

    fn used(&self) -> Option<&Kept> {
        self.units.iter().find(|u| Some(u.id) == self.in_use)
    }

    fn used_mut(&mut self) -> ServiceResult<&mut Kept> {
        let in_use = self.in_use;
        self.units
            .iter_mut()
            .find(|u| Some(u.id) == in_use)
            .ok_or_else(|| ServiceError::unavailable("no pedal unit was added yet"))
    }

    fn get_mut(&mut self, id: u32) -> ServiceResult<&mut Kept> {
        let unit = self.units.iter_mut().find(|u| u.id == id);
        unit.ok_or_else(unknown)
    }

    /// The address of the unit in use.
    pub fn address(&self) -> Option<Address> {
        self.used().map(|u| u.address.clone())
    }

    /// Its serial number.
    pub fn serial(&self) -> Option<&PedalSerial> {
        self.used().map(|u| &u.serial)
    }

    /// Whether this number is one of them, but not the one in use.
    pub fn is_other(&self, id: u32) -> bool {
        self.in_use != Some(id) && self.units.iter().any(|u| u.id == id)
    }

    /// The number of the unit in use.
    pub fn in_use(&self) -> Option<u32> {
        self.used().map(|u| u.id)
    }

    /// Whether this one was added.
    pub fn has(&self, address: &Address) -> bool {
        self.units.iter().any(|u| u.address == *address)
    }

    /// For the screen: without addresses and serial numbers.
    pub fn shown(&self) -> Vec<PedalUnit> {
        let shown = self.units.iter().map(|u| PedalUnit {
            id: u.id,
            name: u.name.clone(),
            in_use: Some(u.id) == self.in_use,
            favourites: u.favourites.clone(),
            mode_names: u.mode_names.clone(),
        });
        shown.collect()
    }

    /// Adds a unit and uses it. One that is there already gets the new serial number and
    /// name and keeps its favourites. A new one gets a number of ours above `last`.
    pub fn add(
        &mut self,
        address: Address,
        serial: PedalSerial,
        name: &str,
        last: u32,
    ) -> ServiceResult<()> {
        if !serial.is_possible() {
            return Err(ServiceError::invalid(
                "the serial number has six digits; it is on the back of the unit",
            ));
        }
        let name = Some(tidy(name)).filter(|n| !n.is_empty());
        if let Some(old) = self.units.iter_mut().find(|u| u.address == address) {
            old.serial = serial;
            if let Some(name) = name {
                old.name = name;
            }
            self.in_use = Some(old.id);
            return Ok(());
        }
        if self.units.len() >= MAX_UNITS {
            return Err(ServiceError::denied("remove another unit first"));
        }
        self.last_id = self.last_id.max(last) + 1;
        self.units.push(Kept {
            id: self.last_id,
            address,
            serial,
            name: name.unwrap_or_else(|| PLAIN_NAME.to_owned()),
            favourites: Vec::new(),
            mode_names: BTreeMap::new(),
        });
        self.in_use = Some(self.last_id);
        Ok(())
    }

    /// Uses this one.
    pub fn choose(&mut self, id: u32) -> ServiceResult<()> {
        self.get_mut(id)?;
        self.in_use = Some(id);
        Ok(())
    }

    /// Another name.
    pub fn rename(&mut self, id: u32, name: &str) -> ServiceResult<()> {
        let name = tidy(name);
        if name.is_empty() {
            return Err(ServiceError::invalid("the unit needs a name"));
        }
        self.get_mut(id)?.name = name;
        Ok(())
    }

    /// Nothing of it stays. If it was in use the first of the others is used.
    pub fn remove(&mut self, id: u32) -> ServiceResult<()> {
        self.get_mut(id)?;
        self.units.retain(|u| u.id != id);
        if self.in_use == Some(id) {
            self.in_use = self.units.first().map(|u| u.id);
        }
        Ok(())
    }

    /// Keeps a favourite of the unit in use.
    pub fn add_favourite(&mut self, favourite: PedalFavourite) -> ServiceResult<()> {
        let list = &mut self.used_mut()?.favourites;
        if list.contains(&favourite) {
            return Ok(());
        }
        if list.len() >= MAX_FAVOURITES {
            return Err(ServiceError::denied("remove another favourite first"));
        }
        list.push(favourite);
        Ok(())
    }

    /// Takes it away.
    pub fn remove_favourite(&mut self, favourite: PedalFavourite) -> ServiceResult<()> {
        self.used_mut()?.favourites.retain(|f| *f != favourite);
        Ok(())
    }

    /// An own name for a mode of the unit in use; without one the usual name again.
    pub fn name_mode(&mut self, mode: PedalMode, name: Option<&str>) -> ServiceResult<()> {
        let names = &mut self.used_mut()?.mode_names;
        match name.map(tidy).filter(|n| !n.is_empty()) {
            Some(name) => names.insert(mode, name),
            None => names.remove(&mode),
        };
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::PedalLevel;

    fn address(last: u8) -> Address {
        Address::parse(&format!("02:00:00:00:00:{last:02x}")).unwrap()
    }

    fn two() -> Units {
        let mut units = Units::default();
        for (n, name) in [(1, " My\n truck "), (2, "")] {
            let serial = PedalSerial::new(format!("00000{n}"));
            units.add(address(n), serial, name, 0).unwrap();
        }
        units
    }

    const FAVOURITE: PedalFavourite = PedalFavourite {
        mode: PedalMode::Sport,
        level: PedalLevel::MAX,
    };

    #[test]
    fn units_have_names_and_one_is_in_use() {
        let mut units = two();
        let shown = units.shown();
        assert_eq!(shown[0].name, "My truck");
        assert_eq!(
            shown[1].name, "Pedal Commander",
            "a plain name for one without"
        );
        assert_eq!((shown[0].in_use, shown[1].in_use), (false, true));
        units.choose(1).unwrap();
        assert_eq!(units.address(), Some(address(1)));
        assert_eq!(units.serial().unwrap().expose(), "000001");
        units.rename(1, "Bronco").unwrap();
        assert!(units.rename(1, " \t").is_err());
        assert_eq!(units.shown()[0].name, "Bronco");
        assert!(units.choose(9).is_err() && units.remove(9).is_err());
        assert!(units.rename(9, "x").is_err());
    }

    #[test]
    fn a_wrong_serial_number_adds_nothing() {
        let mut units = Units::default();
        for wrong in ["", "12345", "12345x", "1234567"] {
            let added = units.add(address(1), PedalSerial::new(wrong), "x", 0);
            assert!(added.is_err(), "{wrong}");
        }
        assert!(units.is_empty() && units.address().is_none());
    }

    #[test]
    fn favourites_and_names_of_modes_belong_to_one_unit() {
        let mut units = two();
        units.add_favourite(FAVOURITE).unwrap();
        units.add_favourite(FAVOURITE).unwrap();
        units.name_mode(PedalMode::Eco, Some("Trail")).unwrap();
        units.choose(1).unwrap();
        let shown = units.shown();
        assert!(shown[0].favourites.is_empty() && shown[0].mode_names.is_empty());
        assert_eq!(shown[1].favourites, [FAVOURITE]);
        assert_eq!(shown[1].mode_name(PedalMode::Eco), "Trail");
        units.choose(2).unwrap();
        // Added once more: the same unit.
        units
            .add(address(2), PedalSerial::new("000009"), "", 7)
            .unwrap();
        assert_eq!(units.shown().len(), 2);
        assert_eq!(units.shown()[1].favourites, [FAVOURITE]);
        assert_eq!(units.serial().unwrap().expose(), "000009");
        units.name_mode(PedalMode::Eco, None).unwrap();
        units.remove_favourite(FAVOURITE).unwrap();
        let shown = units.shown().remove(1);
        assert!(shown.favourites.is_empty() && shown.mode_names.is_empty());
        for level in -4..=1 {
            let level = PedalLevel::new(level).unwrap();
            units
                .add_favourite(PedalFavourite { level, ..FAVOURITE })
                .unwrap();
        }
        assert!(units.add_favourite(FAVOURITE).is_err(), "the row is full");
    }

    #[test]
    fn a_removed_unit_leaves_nothing_in_the_file() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pedal.json");
        let mut units = two();
        units.add_favourite(FAVOURITE).unwrap();
        units.name_mode(PedalMode::Eco, Some("Trail")).unwrap();
        units.save(&path).unwrap();
        assert_eq!(Units::load(&path), (units.clone(), false));
        let copy = dir.path().join("pedal.copy.json");
        #[cfg(unix)]
        for path in [&path, &copy] {
            use std::os::unix::fs::PermissionsExt;
            let mode = std::fs::metadata(path).unwrap().permissions().mode();
            assert_eq!(mode & 0o777, 0o600);
        }
        units.remove(2).unwrap();
        assert_eq!(units.address(), Some(address(1)), "the other one is used");
        units.save(&path).unwrap();
        for path in [&path, &copy] {
            let text = std::fs::read_to_string(path).unwrap();
            for gone in ["000002", "Trail", "sport", "00:02"] {
                assert!(!text.contains(gone), "{gone}");
            }
        }
        units.remove(1).unwrap();
        units.save(&path).unwrap();
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn a_damaged_file_is_replaced_by_its_copy_and_two_are_told() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("pedal.json");
        assert_eq!(Units::load(&path), (Units::default(), false));
        // As the version before has written it: one file, without a number.
        let old = br#"{"in_use":1,"last_id":1,"units":[{"id":1,"address":"02:00:00:00:00:01","serial":"000001","name":"Truck"}]}"#;
        std::fs::write(&path, old).unwrap();
        let (mut units, lost) = Units::load(&path);
        assert_eq!((units.in_use(), lost), (Some(1), false));
        units.save(&path).unwrap();
        for damage in [&b"{\"units\":[{\"id\":1,"[..], b"{}", b"", &[0; 300]] {
            std::fs::write(&path, damage).unwrap();
            assert_eq!(Units::load(&path), (units.clone(), false), "{damage:?}");
        }
        std::fs::write(dir.path().join("pedal.copy.json"), b"{}").unwrap();
        assert_eq!(Units::load(&path), (Units::default(), true));
    }

    #[test]
    fn a_new_unit_never_gets_a_number_that_something_is_kept_for() {
        let mut units = Units::default();
        let serial = PedalSerial::new("000001");
        units.add(address(1), serial, "x", 4).unwrap();
        assert_eq!(units.in_use(), Some(5));
        assert!(!units.is_other(5) && !units.is_other(1));
    }

    #[test]
    fn nothing_private_is_printed() {
        let text = format!("{:?}", two());
        assert!(!text.contains("00000") && !text.contains("00:00"), "{text}");
        assert_eq!(Address::parse("nonsense"), None);
        assert_eq!(Address::parse("02:00:00:00:00:0g"), None);
    }
}
