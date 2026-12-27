//! How the phone packs its music for the radio (A2DP), read from what BlueZ says about the
//! transport: `Codec` and `Configuration` of `org.bluez.MediaTransport1`.

use std::fmt;

/// The codec that the phone and the Pi agreed on.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PhoneCodec {
    pub name: String,
    pub rate_hz: Option<u32>,
    pub channels: Option<u8>,
    /// The most it may take. The phone may stay below it.
    pub kbps: Option<u32>,
    /// SBC only: the highest bitpool that was agreed on.
    pub bitpool: Option<u8>,
}

impl PhoneCodec {
    /// Reads the codec number and its settings. Unknown parts stay open.
    pub fn read(codec: u8, settings: &[u8]) -> Self {
        match codec {
            0x00 => sbc(settings),
            0x01 => named("MPEG-1/2 Audio"),
            0x02 => aac(settings),
            0xFF => vendor(settings),
            other => named(&format!("Codec {other}")),
        }
    }
}

/// For the screen, such as "AAC, 44.1 kHz".
impl fmt::Display for PhoneCodec {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.name)?;
        match self.rate_hz {
            Some(rate) => write!(f, ", {} kHz", f64::from(rate) / 1_000.0),
            None => Ok(()),
        }
    }
}

fn named(name: &str) -> PhoneCodec {
    PhoneCodec {
        name: name.to_owned(),
        ..PhoneCodec::default()
    }
}

/// The value of the one bit that is set.
fn chosen<T: Copy>(bits: u8, values: &[(u8, T)]) -> Option<T> {
    let mut set = values.iter().filter(|(bit, _)| bits & bit != 0);
    let (_, value) = set.next()?;
    set.next().is_none().then_some(*value)
}

/// SBC and aptX name their rates in the same way.
const RATES: [(u8, u32); 4] = [
    (0x80, 16_000),
    (0x40, 32_000),
    (0x20, 44_100),
    (0x10, 48_000),
];

fn sbc(settings: &[u8]) -> PhoneCodec {
    let mut codec = named("SBC");
    let [first, second, _, bitpool, ..] = *settings else {
        return codec;
    };
    codec.rate_hz = chosen(first, &RATES);
    codec.bitpool = Some(bitpool);
    // Two channels of their own, or sharing the bits, or that with a joint part.
    const MONO: u8 = 0x08;
    const DUAL: u8 = 0x04;
    const JOINT: u8 = 0x01;
    let mode = first & 0x0F;
    codec.channels = chosen(mode, &[(MONO, 1), (DUAL, 2), (0x02, 2), (JOINT, 2)]);
    let blocks = chosen(second, &[(0x80, 4u32), (0x40, 8), (0x20, 12), (0x10, 16)]);
    let bands = chosen(second, &[(0x08, 4u32), (0x04, 8)]);
    if let (Some(rate), Some(channels), Some(blocks), Some(bands)) =
        (codec.rate_hz, codec.channels, blocks, bands)
    {
        let shares = if mode == DUAL { 2 } else { 1 };
        let joint = if mode == JOINT { bands } else { 0 };
        let bits = joint + shares * blocks * u32::from(bitpool);
        let frame = 4 + bands * u32::from(channels) / 2 + bits.div_ceil(8);
        codec.kbps = Some((8 * frame * rate / (bands * blocks) + 500) / 1_000);
    }
    codec
}

fn aac(settings: &[u8]) -> PhoneCodec {
    let mut codec = named("AAC");
    let [_, low, high, rate_1, rate_2, rate_3, ..] = *settings else {
        return codec;
    };
    let rates = [
        (0x80, 8_000),
        (0x40, 11_025),
        (0x20, 12_000),
        (0x10, 16_000),
        (0x08, 22_050),
        (0x04, 24_000),
        (0x02, 32_000),
        (0x01, 44_100),
    ];
    let more = [
        (0x80, 48_000),
        (0x40, 64_000),
        (0x20, 88_200),
        (0x10, 96_000),
    ];
    codec.rate_hz = chosen(low, &rates).or_else(|| chosen(high, &more));
    codec.channels = chosen(high, &[(0x08, 1), (0x04, 2)]);
    // The highest bit of the first byte means a variable rate.
    let most = u32::from_be_bytes([0, rate_1 & 0x7F, rate_2, rate_3]);
    codec.kbps = (most > 0).then_some((most + 500) / 1_000);
    codec
}

/// Codecs of a company: its number, the number of the codec, and the settings.
fn vendor(settings: &[u8]) -> PhoneCodec {
    let [a, b, c, d, e, f, rest @ ..] = settings else {
        return named("Unknown codec");
    };
    let company = u32::from_le_bytes([*a, *b, *c, *d]);
    let number = u16::from_le_bytes([*e, *f]);
    let first = rest.first().copied().unwrap_or(0);
    let (name, rate_hz) = match (company, number) {
        (0x4F, 0x0001) => ("aptX", chosen(first, &RATES)),
        (0xD7, 0x0024) => ("aptX HD", chosen(first, &RATES)),
        (0x0A | 0xD7, 0x0002) => ("aptX Low Latency", chosen(first, &RATES)),
        (0x12D, 0x00AA) => {
            let rates = [
                (0x20, 44_100),
                (0x10, 48_000),
                (0x08, 88_200),
                (0x04, 96_000),
            ];
            ("LDAC", chosen(first, &rates))
        }
        (0xE0, 0x0001) | (0x5F1, 0x1005) => ("Opus", Some(48_000)),
        _ => return named(&format!("Codec {company:x}:{number:x}")),
    };
    PhoneCodec {
        rate_hz,
        ..named(name)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sbc_is_read_with_its_bit_rate() {
        // 44.1 kHz joint stereo, 16 blocks, 8 bands, bitpool 2 to 53.
        let codec = PhoneCodec::read(0, &[0x21, 0x15, 2, 53]);
        assert_eq!(
            codec,
            PhoneCodec {
                name: "SBC".into(),
                rate_hz: Some(44_100),
                channels: Some(2),
                kbps: Some(328),
                bitpool: Some(53),
            }
        );
        assert_eq!(codec.to_string(), "SBC, 44.1 kHz");
        // Without the joint part it is a little less; two separate channels take twice.
        assert_eq!(PhoneCodec::read(0, &[0x22, 0x15, 2, 53]).kbps, Some(325));
        assert_eq!(PhoneCodec::read(0, &[0x14, 0x15, 2, 35]).kbps, Some(456));
    }

    #[test]
    fn aac_is_read_with_its_bit_rate() {
        // MPEG-2 LC, 44.1 kHz, stereo, variable, at most 264600 bit/s.
        let codec = PhoneCodec::read(2, &[0x80, 0x01, 0x04, 0x84, 0x09, 0x98]);
        assert_eq!((codec.rate_hz, codec.channels), (Some(44_100), Some(2)));
        assert_eq!((codec.kbps, codec.bitpool), (Some(265), None));
        assert_eq!(codec.to_string(), "AAC, 44.1 kHz");
        let codec = PhoneCodec::read(2, &[0x40, 0x00, 0x84, 0, 0, 0]);
        assert_eq!((codec.rate_hz, codec.kbps), (Some(48_000), None));
    }

    #[test]
    fn other_codecs_have_a_name_and_odd_settings_do_no_harm() {
        let hd = PhoneCodec::read(0xFF, &[0xD7, 0, 0, 0, 0x24, 0, 0x12, 0, 0, 0, 0]);
        assert_eq!(hd.to_string(), "aptX HD, 48 kHz");
        let ldac = PhoneCodec::read(0xFF, &[0x2D, 1, 0, 0, 0xAA, 0, 0x04, 1]);
        assert_eq!(ldac.to_string(), "LDAC, 96 kHz");
        for codec in 0..=255 {
            for length in 0..12 {
                for byte in [0, 0x55, 0xFF] {
                    let read = PhoneCodec::read(codec, &vec![byte; length]);
                    assert!(!read.name.is_empty());
                }
            }
        }
    }
}
