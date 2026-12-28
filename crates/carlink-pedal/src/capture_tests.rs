//! All bytes here are made up.

use super::*;

const UNIT: [u8; 6] = [0x01, 0, 0, 0, 0, 0x02];
const WATCH: [u8; 6] = [0x02, 0, 0, 0, 0, 0x02];

#[derive(Clone, Copy)]
enum Form {
    H4,
    H1,
    Monitor,
    Pklg { little: bool },
}

const FORMS: [Form; 5] = [
    Form::H4,
    Form::H1,
    Form::Monitor,
    Form::Pklg { little: false },
    Form::Pklg { little: true },
];

struct Tape {
    form: Form,
    bytes: Vec<u8>,
    ms: i64,
}

impl Tape {
    fn new(form: Form) -> Self {
        let kind = match form {
            Form::H4 => 1002_u32,
            Form::H1 => 1001,
            Form::Monitor => 2001,
            Form::Pklg { .. } => 0,
        };
        let mut bytes = Vec::new();
        if kind != 0 {
            bytes.extend(BTSNOOP);
            bytes.extend(1_u32.to_be_bytes());
            bytes.extend(kind.to_be_bytes());
        }
        Self { form, bytes, ms: 0 }
    }

    /// `kind`: 1 command, 2 ACL, 4 event.
    fn packet(&mut self, kind: u8, sent: bool, data: &[u8]) {
        self.ms += 10;
        let us = 1_700_000_000_000_000 + self.ms * 1000;
        if let Form::Pklg { little } = self.form {
            let what = match (kind, sent) {
                (1, _) => 0,
                (4, _) => 1,
                (_, true) => 2,
                (_, false) => 3,
            };
            for number in [data.len() as i64 + 9, us / 1_000_000, us % 1_000_000] {
                let number = number as u32;
                self.bytes.extend(if little {
                    number.to_le_bytes()
                } else {
                    number.to_be_bytes()
                });
            }
            self.bytes.push(what);
            self.bytes.extend(data);
            return;
        }
        let mut data = data.to_vec();
        let mut flags = u32::from(!sent) | (u32::from(kind != 2) << 1);
        match self.form {
            Form::H4 => data.insert(0, kind),
            Form::Monitor => {
                flags = match (kind, sent) {
                    (1, _) => 2,
                    (4, _) => 3,
                    (_, true) => 4,
                    (_, false) => 5,
                }
            }
            _ => {}
        }
        let len = data.len() as u32;
        for number in [len, len, flags, 0] {
            self.bytes.extend(number.to_be_bytes());
        }
        self.bytes.extend((us + BTSNOOP_EPOCH).to_be_bytes());
        self.bytes.extend(data);
    }

    fn event(&mut self, code: u8, params: &[u8]) {
        let head = [code, params.len() as u8];
        self.packet(4, false, &[&head, params].concat());
    }

    fn connect(&mut self, handle: u8, who: [u8; 6]) {
        let params = [&[0x01, 0, handle, 0, 0, 0][..], &who, &[0; 7]].concat();
        self.event(0x3e, &params);
    }

    fn names(&mut self, who: [u8; 6], name: &[u8]) {
        let data = [&[2, 1, 6, name.len() as u8 + 1, 9], name].concat();
        let head = [&[0x02, 1, 0, 0][..], &who, &[data.len() as u8]].concat();
        self.event(0x3e, &[&head, &data[..], &[0xc4]].concat());
    }

    fn att(&mut self, handle: u8, sent: bool, pdu: &[u8]) {
        let body = [&[pdu.len() as u8, 0, 4, 0], pdu].concat();
        let head = [handle, if sent { 0 } else { 0x20 }, body.len() as u8, 0];
        self.packet(2, sent, &[&head, &body[..]].concat());
    }
}

/// A phone with a watch and the unit.
fn tape(form: Form) -> Tape {
    let mut t = Tape::new(form);
    t.packet(1, true, &[0x03, 0x0c, 0]);
    t.names(UNIT, b"Made-up pedal");
    t.names(WATCH, b"Somebody's watch");
    t.connect(0x40, WATCH);
    t.connect(0x41, UNIT);
    t.att(0x40, true, &[0x12, 0x09, 0x00, b'h', b'i']);
    // Asks for the characteristics; one with a short, one with a long UUID.
    t.att(0x41, true, &[0x08, 1, 0, 0xff, 0xff, 0x03, 0x28]);
    t.att(0x41, false, &[0x09, 7, 2, 0, 0x0a, 3, 0, 0xf1, 0xff]);
    let long: Vec<u8> = (0..16).collect();
    let found = [&[0x09, 21, 5, 0, 0x10, 6, 0][..], &long].concat();
    t.att(0x41, true, &[0x08, 4, 0, 0xff, 0xff, 0x03, 0x28]);
    t.att(0x41, false, &found);
    t.att(0x41, true, &[0x04, 7, 0, 7, 0]);
    t.att(0x41, false, &[0x05, 1, 7, 0, 0x02, 0x29]);
    t.att(0x41, true, &[0x12, 7, 0, 1, 0]);
    t.att(0x41, false, &[0x13]);
    t.att(0x41, true, &[0x12, 3, 0, 0xaa, 0x01]);
    t.att(0x41, false, &[0x13]);
    t.att(0x41, false, &[0x1b, 6, 0, 0xbb, 0x02]);
    t.att(0x41, true, &[0x0a, 3, 0]);
    t.att(0x41, false, &[0x0b, 0xcc]);
    t.att(0x41, true, &[0x52, 3, 0, 0xdd]);
    t.att(0x41, false, &[0x01, 0x12, 3, 0, 0x03]);
    t
}

fn unit() -> Chosen {
    Chosen::Device(address_of(&UNIT).unwrap())
}

#[test]
fn every_form_of_file_gives_the_same_list() {
    let mut first: Option<Report> = None;
    for form in FORMS {
        let file = tape(form).bytes;
        let links = connections(&file).unwrap();
        let names: Vec<_> = links.iter().map(|l| l.name.as_deref()).collect();
        assert_eq!(names, [Some("Somebody's watch"), Some("Made-up pedal")]);
        assert_eq!((links[0].messages, links[1].messages), (1, 15));
        let report = report(&file, &unit()).unwrap();
        assert!(!report.cut);
        assert_eq!(first.get_or_insert_with(|| report.clone()), &report);
    }
    let report = first.unwrap();
    let list: Vec<String> = report
        .lines
        .iter()
        .map(|l| {
            let uuid = l.uuid.as_deref().unwrap_or("?");
            format!("{} {} {:02x?}", l.word.text(), &uuid[..4], l.bytes)
        })
        .collect();
    assert_eq!(
        list,
        [
            "write 2902 [01, 00]",
            "write done 2902 []",
            "write fff1 [aa, 01]",
            "write done fff1 []",
            "notify 0f0e [bb, 02]",
            "read fff1 []",
            "read answer fff1 [cc]",
            "write command fff1 [dd]",
            "error fff1 [03]",
        ]
    );
    let long = &report.places[&6];
    assert_eq!(long.uuid, "0f0e0d0c-0b0a-0908-0706-050403020100");
    assert_eq!((long.properties, report.places[&7].properties), (0x10, 0));
    let line = report.lines[2].to_string();
    assert!(line.contains("app  > write"), "{line}");
    assert!(line.ends_with("0x0003 fff1  aa 01"), "{line}");
}

#[test]
fn other_devices_are_not_in_the_list() {
    let file = tape(Form::H4).bytes;
    let text = format!("{:?}", report(&file, &unit()).unwrap());
    assert!(
        !text.contains("104, 105") && !text.contains("watch"),
        "{text}"
    );
    let watch = report(&file, &Chosen::Number(1)).unwrap();
    assert_eq!(watch.lines.len(), 1);
    assert!(report(&file, &Chosen::Number(9)).unwrap().lines.is_empty());
}

#[test]
fn a_file_may_be_cut_or_damaged_anywhere() {
    for form in FORMS {
        let file = tape(form).bytes;
        let whole = report(&file, &unit()).unwrap();
        for end in 0..file.len() {
            // Never a panic, and never something that is not in the whole file.
            if let Ok(part) = report(&file[..end], &unit()) {
                assert!(part.lines.len() <= whole.lines.len());
                for (a, b) in part.lines.iter().zip(&whole.lines) {
                    assert_eq!((a.word, &a.bytes), (b.word, &b.bytes));
                }
            }
        }
        for at in 0..file.len() {
            for flip in [0x01, 0x80, 0xff] {
                let mut bad = file.clone();
                bad[at] ^= flip;
                let _ = connections(&bad);
                let _ = report(&bad, &unit());
                let _ = report(&bad, &Chosen::Number(2));
            }
        }
        let cut = report(&file[..file.len() - 1], &unit()).unwrap();
        assert!(cut.cut);
        assert_eq!(cut.lines.len(), whole.lines.len() - 1);
    }
}

#[test]
fn what_is_no_recording_is_refused() {
    for bad in [&b""[..], b"PK\x03\x04", &[0; 40], b"btsnoop\0"] {
        assert_eq!(connections(bad), Err(CaptureError::Unknown), "{bad:?}");
    }
    let mut other = Tape::new(Form::H4).bytes;
    other[15] = 0;
    assert!(matches!(connections(&other), Err(CaptureError::Kind(_))));
}

#[test]
fn a_message_in_parts_is_put_together() {
    let mut t = Tape::new(Form::H4);
    t.connect(0x41, UNIT);
    let pdu = [&[0x52, 3, 0][..], &[7; 30]].concat();
    let body = [&[pdu.len() as u8, 0, 4, 0], &pdu[..]].concat();
    let (first, second) = body.split_at(20);
    t.packet(2, true, &[&[0x41, 0, 20, 0], first].concat());
    // Something of another connection comes in between.
    t.att(0x40, true, &[0x52, 3, 0, 9]);
    let head = [0x41, 0x10, second.len() as u8, 0];
    t.packet(2, true, &[&head, second].concat());
    let report = report(&t.bytes, &unit()).unwrap();
    assert_eq!(report.lines.len(), 1);
    assert_eq!(report.lines[0].bytes, [7; 30]);
}

#[test]
fn a_connection_older_than_the_recording_can_be_chosen_by_its_number() {
    let mut t = Tape::new(Form::H4);
    t.att(0x41, true, &[0x52, 3, 0, 1]);
    t.event(0x05, &[0, 0x41, 0, 0x13]);
    // The same number of the radio, now for another device.
    t.connect(0x41, WATCH);
    t.att(0x41, true, &[0x52, 3, 0, 2]);
    // And one of the older kind, for the sound.
    t.event(0x03, &[0, 0x50, 0, 1, 2, 3, 4, 5, 6, 1, 0]);
    t.att(0x50, true, &[0x52, 3, 0, 3]);
    let links = connections(&t.bytes).unwrap();
    assert_eq!(links.len(), 2);
    assert_eq!((&links[0].address, links[0].messages), (&None, 1));
    let old = report(&t.bytes, &Chosen::Number(1)).unwrap();
    assert_eq!(old.lines.len(), 1);
    assert_eq!((&old.lines[0].bytes, &old.lines[0].uuid), (&vec![1], &None));
}

/// Android can keep only the beginning of a packet.
#[test]
fn a_message_that_was_kept_only_in_part_is_named() {
    let long = [&[0x52, 3, 0][..], &[7; 30]].concat();
    // Up to the channel, up to the handle, and up to the last byte but one. The first
    // byte of a record says what it is, then come 4 of the radio and 4 of the channel.
    for (kept, handle) in [(8, None), (12, Some(3)), (9 + 32, Some(3))] {
        let mut t = Tape::new(Form::H4);
        t.connect(0x41, UNIT);
        t.att(0x41, true, &[0x52, 3, 0, 1]);
        let begin = t.bytes.len();
        t.att(0x41, true, &long);
        let whole = t.bytes.len() - begin - 24;
        t.bytes.truncate(begin + 24 + kept);
        t.bytes[begin + 4..begin + 8].copy_from_slice(&(kept as u32).to_be_bytes());
        assert!(kept < whole);
        let last = report(&t.bytes, &unit()).unwrap();
        assert_eq!((last.missing, last.cut), (1, false), "at the end, {kept}");
        t.att(0x41, true, &[0x52, 3, 0, 2]);
        let report = report(&t.bytes, &unit()).unwrap();
        assert_eq!(report.missing, 1);
        let lines: Vec<_> = report
            .lines
            .iter()
            .map(|l| (l.word, &l.bytes[..]))
            .collect();
        let command = Word::WriteCommand;
        let wanted = [(command, &[1][..]), (Word::Cut, &[]), (command, &[2])];
        assert_eq!(lines, wanted, "{kept}");
        assert_eq!(report.lines[1].handle, handle);
        assert!(report.lines[1].to_string().contains("app  > CUT"));
    }
    // A part in the middle is not there.
    let mut t = Tape::new(Form::Pklg { little: true });
    t.connect(0x41, UNIT);
    t.packet(2, true, &[0x41, 0, 9, 0, 33, 0, 4, 0, 0x52, 3, 0, 7, 7]);
    t.att(0x41, true, &[0x52, 3, 0, 2]);
    let report = report(&t.bytes, &unit()).unwrap();
    assert_eq!((report.missing, report.lines.len()), (1, 2));
    assert_eq!(report.lines[0].word, Word::Cut);
}
