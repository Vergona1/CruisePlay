//! Turns a recorded Bluetooth log into a list of what was said to **one** device.
//!
//! It reads btsnoop files (Android's "Bluetooth HCI snoop log", `btmon -w`) and the files
//! of Apple's PacketLogger (`.pklg`, from an iPhone with the Bluetooth profile). A phone
//! talks to many devices, so the owner picks one connection first. Packets of all other
//! connections are dropped after their first bytes, which say to whom they belong.
//!
//! A file may be cut anywhere: what stands before the cut is still read.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fmt::{self, Write as _};

use crate::units::{Address, tidy};

const BTSNOOP: &[u8; 8] = b"btsnoop\0";
/// Microseconds between the year 0 and 1970, as btsnoop counts.
const BTSNOOP_EPOCH: i64 = 0x00dc_ddb3_0f2f_8000;
/// No packet of the radio is longer. A length above it is damage.
const LONGEST: usize = 0x2_0000;
/// The channel of the Attribute Protocol in L2CAP.
const ATT: u16 = 4;

/// Why nothing can be read.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CaptureError {
    /// Neither btsnoop nor PacketLogger.
    Unknown,
    /// btsnoop with a kind of record that is not read here.
    Kind(u32),
}

impl fmt::Display for CaptureError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unknown => f.write_str("this is no btsnoop file and none of PacketLogger"),
            Self::Kind(kind) => write!(f, "btsnoop with records of kind {kind} is not read here"),
        }
    }
}

impl std::error::Error for CaptureError {}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Event,
    Acl,
}

/// One packet between the phone and its radio.
#[derive(Debug, Clone, Copy)]
struct Record<'a> {
    at_us: i64,
    /// From the phone to the device.
    sent: bool,
    kind: Kind,
    data: &'a [u8],
    /// The phone kept only the beginning of it.
    short: bool,
}

fn be32(bytes: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_be_bytes(bytes.get(at..at + 4)?.try_into().ok()?))
}

fn le32(bytes: &[u8], at: usize) -> Option<u32> {
    be32(bytes, at).map(u32::swap_bytes)
}

fn le16(bytes: &[u8], at: usize) -> Option<u16> {
    Some(u16::from_le_bytes(bytes.get(at..at + 2)?.try_into().ok()?))
}

/// All records up to the end or the first damage, and whether there was one.
fn records(file: &[u8]) -> Result<(Vec<Record<'_>>, bool), CaptureError> {
    if file.starts_with(BTSNOOP) {
        let kind = be32(file, 12).ok_or(CaptureError::Unknown)?;
        if !matches!(kind, 1001 | 1002 | 2001) {
            return Err(CaptureError::Kind(kind));
        }
        return Ok(btsnoop(&file[16..], kind));
    }
    let swapped = |len: Option<u32>| len.is_some_and(|len| (9..0x1_0000).contains(&len));
    let little = !swapped(be32(file, 0));
    if little && !swapped(le32(file, 0)) {
        return Err(CaptureError::Unknown);
    }
    let (records, cut) = packet_logger(file, little);
    if records.is_empty() && file.len() < 13 {
        return Err(CaptureError::Unknown);
    }
    Ok((records, cut))
}

fn btsnoop(mut rest: &[u8], file_kind: u32) -> (Vec<Record<'_>>, bool) {
    let mut out = Vec::new();
    while !rest.is_empty() {
        let head = (|| {
            let whole = be32(rest, 0)? as usize;
            let len = be32(rest, 4)? as usize;
            let flags = be32(rest, 8)?;
            let time = i64::from_be_bytes(rest.get(16..24)?.try_into().ok()?);
            Some((len, len < whole, flags, time))
        })();
        let Some((len, short, flags, time)) = head else {
            return (out, true);
        };
        let Some(data) = (len <= LONGEST).then(|| rest.get(24..24 + len)).flatten() else {
            return (out, true);
        };
        rest = &rest[24 + len..];
        let received = flags & 1 != 0;
        let read = match file_kind {
            // The first byte says what it is.
            1002 => match data.split_first() {
                Some((2, data)) => Some((Kind::Acl, !received, data)),
                Some((4, data)) => Some((Kind::Event, false, data)),
                _ => None,
            },
            1001 => match flags & 3 {
                3 => Some((Kind::Event, false, data)),
                2 => None,
                _ => Some((Kind::Acl, !received, data)),
            },
            // The monitor of Linux.
            _ => match flags & 0xffff {
                3 => Some((Kind::Event, false, data)),
                4 => Some((Kind::Acl, true, data)),
                5 => Some((Kind::Acl, false, data)),
                _ => None,
            },
        };
        if let Some((kind, sent, data)) = read {
            out.push(Record {
                at_us: time.saturating_sub(BTSNOOP_EPOCH),
                sent,
                kind,
                data,
                short,
            });
        }
    }
    (out, false)
}

fn packet_logger(mut rest: &[u8], little: bool) -> (Vec<Record<'_>>, bool) {
    let number = if little { le32 } else { be32 };
    let mut out = Vec::new();
    while !rest.is_empty() {
        let head = (|| {
            let len = number(rest, 0)? as usize;
            let time = i64::from(number(rest, 4)?) * 1_000_000 + i64::from(number(rest, 8)?);
            Some((len, time, *rest.get(12)?))
        })();
        let Some((len, at_us, what)) = head.filter(|(len, ..)| (9..LONGEST).contains(len)) else {
            return (out, true);
        };
        let Some(data) = rest.get(13..4 + len) else {
            return (out, true);
        };
        rest = &rest[4 + len..];
        let (kind, sent) = match what {
            1 => (Kind::Event, false),
            2 => (Kind::Acl, true),
            3 => (Kind::Acl, false),
            _ => continue,
        };
        out.push(Record {
            at_us,
            sent,
            kind,
            data,
            short: false,
        });
    }
    (out, false)
}

/// One connection of the phone over Bluetooth Low Energy.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Connection {
    /// To choose it with.
    pub number: usize,
    /// The name the device has sent out, if that is in the file.
    pub name: Option<String>,
    /// Not known when the recording began later than the connection.
    pub address: Option<Address>,
    /// Since the first packet of the file.
    pub at_ms: i64,
    /// How much was said.
    pub messages: usize,
}

/// Which device the list is about.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Chosen {
    /// The connection with this number.
    Number(usize),
    /// Every connection with this device.
    Device(Address),
}

/// What kind of message it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Word {
    /// The app reads.
    Read,
    /// What it gets.
    ReadAnswer,
    /// The app writes and wants an answer.
    Write,
    /// The device took it.
    WriteDone,
    /// The app writes without an answer.
    WriteCommand,
    /// A part of a long write.
    WritePart,
    /// The end of a long write.
    WriteEnd,
    /// The device tells something.
    Notify,
    /// The same, with an answer.
    Indicate,
    /// The device refuses; the byte says why.
    Error,
    /// Something was said here, but the recording has only a part of it, or not even
    /// which kind it was. Its content is not shown.
    Cut,
}

impl Word {
    /// For the list.
    pub const fn text(self) -> &'static str {
        match self {
            Self::Read => "read",
            Self::ReadAnswer => "read answer",
            Self::Write => "write",
            Self::WriteDone => "write done",
            Self::WriteCommand => "write command",
            Self::WritePart => "write part",
            Self::WriteEnd => "write end",
            Self::Notify => "notify",
            Self::Indicate => "indicate",
            Self::Error => "error",
            Self::Cut => "CUT",
        }
    }
}

/// One line of the list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Line {
    /// Since the first packet of the file.
    pub at_ms: i64,
    /// From the phone to the device.
    pub sent: bool,
    /// What.
    pub word: Word,
    /// The handle in the device.
    pub handle: Option<u16>,
    /// What stands there, when the file tells it. Phones remember that and often do not ask
    /// again; `carlinkd --pedal-look` shows the handles too.
    pub uuid: Option<String>,
    /// The content.
    pub bytes: Vec<u8>,
}

impl fmt::Display for Line {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let way = if self.sent { "app  >" } else { "unit <" };
        let handle = self.handle.map(|h| format!("{h:#06x}")).unwrap_or_default();
        let mut hex = String::new();
        for byte in &self.bytes {
            let _ = write!(hex, " {byte:02x}");
        }
        write!(
            f,
            "{:>5}.{:03}  {way} {:<13} {handle:<6} {}{}{hex}",
            self.at_ms / 1000,
            (self.at_ms % 1000).abs(),
            self.word.text(),
            self.uuid.as_deref().unwrap_or("?"),
            if self.bytes.is_empty() { "" } else { " " },
        )
    }
}

/// A characteristic or descriptor that the phone has found in the device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Place {
    /// What stands there.
    pub uuid: String,
    /// What it allows, as in the Bluetooth Core specification; 0 for a descriptor.
    pub properties: u8,
}

/// The list about one device.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Report {
    /// In the order of the file.
    pub lines: Vec<Line>,
    /// What was found in the device, by handle.
    pub places: BTreeMap<u16, Place>,
    /// The file ends in the middle of a packet, or is damaged from there on.
    pub cut: bool,
    /// So many messages are only [`Word::Cut`]: a command may be missing from the list.
    pub missing: usize,
}

/// Follows which handle of the radio is which connection.
#[derive(Default)]
struct Links {
    names: HashMap<Address, String>,
    open: HashMap<u16, Option<usize>>,
    all: Vec<Connection>,
}

fn address_of(bytes: &[u8]) -> Option<Address> {
    let b: &[u8; 6] = bytes.get(..6)?.try_into().ok()?;
    Address::parse(&format!(
        "{:02X}:{:02X}:{:02X}:{:02X}:{:02X}:{:02X}",
        b[5], b[4], b[3], b[2], b[1], b[0]
    ))
}

/// The name in the data that a device sends out.
fn name_of(mut data: &[u8]) -> Option<String> {
    while let Some((&len, rest)) = data.split_first() {
        let field = rest.get(..usize::from(len))?;
        if let Some((8 | 9, name)) = field.split_first() {
            return Some(tidy(&String::from_utf8_lossy(name))).filter(|n| !n.is_empty());
        }
        data = &rest[usize::from(len)..];
    }
    None
}

impl Links {
    fn begins(&mut self, handle: u16, address: Option<Address>, at_ms: i64) -> usize {
        let number = self.all.len() + 1;
        self.all.push(Connection {
            number,
            name: None,
            address,
            at_ms,
            messages: 0,
        });
        self.open.insert(handle, Some(number));
        number
    }

    fn event(&mut self, data: &[u8], at_ms: i64) -> Option<()> {
        let (&code, params) = data.split_first()?;
        let params = params.get(1..)?;
        match code {
            // A connection ended.
            0x05 => {
                self.open.remove(&(le16(params, 1)? & 0x0fff));
            }
            // A connection of the older kind: never the unit.
            0x03 if params.first() == Some(&0) => {
                self.open.insert(le16(params, 1)? & 0x0fff, None);
            }
            0x3e => match params.split_first()? {
                (0x01 | 0x0a | 0x29, p) if p.first() == Some(&0) => {
                    let handle = le16(p, 1)? & 0x0fff;
                    self.begins(handle, address_of(p.get(5..)?), at_ms);
                }
                (0x02, p) => self.heard(p, 1, 2, 9),
                (0x0d, p) => self.heard(p, 1, 3, 24),
                _ => {}
            },
            _ => {}
        }
        Some(())
    }

    /// Devices that send their names out: `address` and the length `data` stand at these
    /// places of a report. The strength stands behind the data in the first kind.
    fn heard(&mut self, p: &[u8], reports: usize, address: usize, data: usize) {
        let mut rest = p.get(reports..).unwrap_or_default();
        for _ in 0..p.first().copied().unwrap_or(0) {
            let at_data = data - 1;
            let Some(len) = rest.get(at_data).map(|len| usize::from(*len)) else {
                return;
            };
            let Some(content) = rest.get(at_data + 1..at_data + 1 + len) else {
                return;
            };
            let who = rest.get(address..).and_then(address_of);
            if let (Some(who), Some(name)) = (who, name_of(content)) {
                self.names.insert(who, name);
            }
            let strength = usize::from(data == 9);
            rest = rest.get(at_data + 1 + len + strength..).unwrap_or_default();
        }
    }
}

/// What was begun of a message, and when.
struct Part {
    at_ms: i64,
    bytes: Vec<u8>,
}

/// Goes through a file. `message` gets every message of the Attribute Protocol of a
/// connection that `wants`, and whether it is whole; of the others only their number is
/// known.
fn walk(
    file: &[u8],
    wants: impl Fn(usize) -> bool,
    mut message: impl FnMut(usize, i64, bool, &[u8], bool),
) -> Result<(Vec<Connection>, bool), CaptureError> {
    let (records, cut) = records(file)?;
    let begin = records.first().map_or(0, |r| r.at_us);
    let mut links = Links::default();
    // What was begun, for each connection and direction.
    let mut parts: HashMap<(usize, bool), Part> = HashMap::new();
    for record in &records {
        let at_ms = record.at_us.saturating_sub(begin) / 1000;
        if record.kind == Kind::Event {
            let _ = links.event(record.data, at_ms);
            continue;
        }
        let (Some(head), Some(len)) = (le16(record.data, 0), le16(record.data, 2)) else {
            continue;
        };
        let body = record.data.get(4..).unwrap_or_default();
        let body = &body[..body.len().min(usize::from(len))];
        let (handle, begins) = (head & 0x0fff, (head >> 12) & 3 != 1);
        // The channel stands in the first part.
        let is_att = begins && le16(body, 2) == Some(ATT);
        // Not even the channel is there: it may have been a command.
        let nameless = begins && body.len() < 4 && (record.short || body.len() < usize::from(len));
        let number = match links.open.get(&handle) {
            Some(Some(number)) => *number,
            Some(None) => continue,
            // The recording began later than this connection.
            None if is_att => links.begins(handle, None, at_ms),
            None => continue,
        };
        if is_att {
            links.all[number - 1].messages += 1;
        }
        if !wants(number) {
            continue;
        }
        let key = (number, record.sent);
        if begins {
            // What was there before never became whole.
            if let Some(Part { at_ms, bytes }) = parts.remove(&key) {
                message(number, at_ms, record.sent, &bytes[4..], false);
            }
            if nameless {
                message(number, at_ms, record.sent, &[], false);
            } else if is_att {
                let bytes = body.to_vec();
                parts.insert(key, Part { at_ms, bytes });
            }
        } else if let Some(part) = parts.get_mut(&key) {
            part.bytes.extend_from_slice(body);
        }
        let whole = parts.get(&key).and_then(|Part { bytes, .. }| {
            let len = usize::from(le16(bytes, 0)?);
            bytes.get(4..4 + len).map(<[u8]>::to_vec)
        });
        if let Some(whole) = whole {
            parts.remove(&key);
            message(number, at_ms, record.sent, &whole, true);
        }
    }
    for ((number, sent), Part { at_ms, bytes }) in parts {
        message(number, at_ms, sent, &bytes[4..], false);
    }
    let Links { names, mut all, .. } = links;
    for link in &mut all {
        link.name = link.address.as_ref().and_then(|a| names.get(a).cloned());
    }
    Ok((all, cut))
}

/// The connections in a file, to choose one. Nothing of what was said is read.
pub fn connections(file: &[u8]) -> Result<Vec<Connection>, CaptureError> {
    walk(file, |_| false, |_, _, _, _, _| {}).map(|(all, _)| all)
}

/// UUIDs as BlueZ writes them, short ones with four digits.
fn uuid_of(bytes: &[u8]) -> Option<String> {
    if let [low, high] = bytes {
        return Some(format!("{high:02x}{low:02x}"));
    }
    if bytes.len() != 16 {
        return None;
    }
    let mut out = String::new();
    for (n, byte) in bytes.iter().rev().enumerate() {
        if matches!(n, 4 | 6 | 8 | 10) {
            out.push('-');
        }
        let _ = write!(out, "{byte:02x}");
    }
    Some(out)
}

/// What the phone waits for on one connection.
#[derive(Debug, Clone, Copy, Default)]
struct Asked {
    handle: Option<u16>,
    /// It asks for the characteristics.
    characteristics: bool,
}

impl Report {
    /// Of a message in parts only its place is told, as far as that is there: half of a
    /// command must not be taken for one.
    fn hear_part(&mut self, asked: &mut Asked, at_ms: i64, sent: bool, pdu: &[u8]) {
        self.missing += 1;
        let handle = match pdu.first() {
            Some(0x0a | 0x0c | 0x12 | 0x16 | 0x1b | 0x1d | 0x52 | 0xd2) => le16(pdu, 1),
            _ => None,
        };
        if let Some(0x0a | 0x0c | 0x12) = pdu.first() {
            // The answer to it belongs there.
            asked.handle = handle;
        }
        self.lines.push(Line {
            at_ms,
            sent,
            word: Word::Cut,
            handle,
            uuid: None,
            bytes: Vec::new(),
        });
    }

    fn hear(&mut self, asked: &mut Asked, at_ms: i64, sent: bool, pdu: &[u8]) -> Option<()> {
        let (&code, p) = pdu.split_first()?;
        let handle = le16(p, 0);
        let after = |n: usize| p.get(n..).unwrap_or_default().to_vec();
        let (word, handle, bytes) = match code {
            0x01 => (Word::Error, le16(p, 1), after(3)),
            0x04 | 0x06 | 0x10 => {
                *asked = Asked::default();
                return None;
            }
            0x05 => {
                let size = match p.first()? {
                    1 => 2,
                    _ => 16,
                };
                for entry in p.get(1..)?.chunks_exact(2 + size) {
                    let place = Place {
                        uuid: uuid_of(&entry[2..])?,
                        properties: 0,
                    };
                    self.places.entry(le16(entry, 0)?).or_insert(place);
                }
                return None;
            }
            0x08 => {
                *asked = Asked {
                    handle: None,
                    characteristics: p.get(4..) == Some(&[0x03, 0x28]),
                };
                return None;
            }
            0x09 => {
                let size = usize::from(*p.first()?);
                if asked.characteristics && size >= 7 {
                    for entry in p.get(1..)?.chunks_exact(size) {
                        let place = Place {
                            uuid: uuid_of(&entry[5..])?,
                            properties: entry[2],
                        };
                        self.places.insert(le16(entry, 3)?, place);
                    }
                    return None;
                }
                // A read by its UUID: the handle stands in the answer.
                (Word::ReadAnswer, le16(p, 1), after(3))
            }
            0x0a | 0x0c => {
                asked.handle = handle;
                (Word::Read, handle, Vec::new())
            }
            0x0b | 0x0d => (Word::ReadAnswer, asked.handle.take(), p.to_vec()),
            0x12 => {
                asked.handle = handle;
                (Word::Write, handle, after(2))
            }
            0x13 => (Word::WriteDone, asked.handle.take(), Vec::new()),
            0x16 => (Word::WritePart, handle, after(4)),
            0x18 => (Word::WriteEnd, None, p.to_vec()),
            0x52 | 0xd2 => (Word::WriteCommand, handle, after(2)),
            0x1b => (Word::Notify, handle, after(2)),
            0x1d => (Word::Indicate, handle, after(2)),
            // Sizes, lists of services and plain "yes": nothing about the commands.
            _ => return None,
        };
        self.lines.push(Line {
            at_ms,
            sent,
            word,
            handle,
            uuid: None,
            bytes,
        });
        Some(())
    }
}

/// Everything that was said to one device and by it.
pub fn report(file: &[u8], chosen: &Chosen) -> Result<Report, CaptureError> {
    let wanted: HashSet<usize> = match chosen {
        Chosen::Number(number) => HashSet::from([*number]),
        Chosen::Device(address) => connections(file)?
            .into_iter()
            .filter(|link| link.address.as_ref() == Some(address))
            .map(|link| link.number)
            .collect(),
    };
    let mut out = Report::default();
    let mut asked: HashMap<usize, Asked> = HashMap::new();
    let (_, cut) = walk(
        file,
        |number| wanted.contains(&number),
        |number, at_ms, sent, pdu, whole| {
            let asked = asked.entry(number).or_default();
            if whole {
                let _ = out.hear(asked, at_ms, sent, pdu);
            } else {
                out.hear_part(asked, at_ms, sent, pdu);
            }
        },
    )?;
    out.cut = cut;
    // That one was not whole is known only later.
    out.lines.sort_by_key(|line| line.at_ms);
    // The phone may have asked for them after the first message.
    for line in &mut out.lines {
        let place = line.handle.and_then(|handle| out.places.get(&handle));
        line.uuid = place.map(|place| place.uuid.clone());
    }
    Ok(out)
}

#[cfg(test)]
#[path = "capture_tests.rs"]
mod tests;
