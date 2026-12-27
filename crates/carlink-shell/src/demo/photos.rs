//! The photos of the made-up people of the demo: simple portraits, painted here. They
//! show nobody.

use std::sync::OnceLock;

use base64::Engine as _;
use carlink_core::contact_photo::{self, HASH_BYTES};

type Colour = [f32; 3];

const fn rgb(r: u8, g: u8, b: u8) -> Colour {
    [r as f32 / 255.0, g as f32 / 255.0, b as f32 / 255.0]
}

/// How the hair of a portrait is cut.
#[derive(Clone, Copy, PartialEq)]
enum Hair {
    Short,
    Long,
    Bun,
}

struct Portrait {
    name: &'static str,
    /// The wall behind, at the top and at the bottom.
    wall: [Colour; 2],
    skin: Colour,
    hair: (Hair, Colour),
    shirt: Colour,
    /// Width and height of the file, px.
    size: [u32; 2],
}

const BLACK: Colour = rgb(0x26, 0x20, 0x24);
const BROWN: Colour = rgb(0x5A, 0x38, 0x28);
const COPPER: Colour = rgb(0xA8, 0x55, 0x2C);
const BLOND: Colour = rgb(0xD9, 0xA9, 0x5B);
const SILVER: Colour = rgb(0xB9, 0xBC, 0xC4);

/// Who has one. Some are bright and some are dark, and not all are square.
const PORTRAITS: [Portrait; 8] = [
    Portrait {
        name: "Alex Demo",
        wall: [rgb(0x8E, 0xD0, 0xE8), rgb(0x4C, 0x9F, 0xC8)],
        skin: rgb(0xE8, 0xB4, 0x92),
        hair: (Hair::Short, BROWN),
        shirt: rgb(0x24, 0x3B, 0x63),
        size: [320, 320],
    },
    Portrait {
        name: "Mom",
        wall: [rgb(0xF7, 0xD9, 0xA8), rgb(0xEE, 0xA8, 0x7C)],
        skin: rgb(0xF0, 0xC4, 0xA6),
        hair: (Hair::Bun, SILVER),
        shirt: rgb(0x9A, 0x3F, 0x5C),
        size: [300, 400],
    },
    Portrait {
        name: "Sam Sample",
        wall: [rgb(0x2C, 0x3A, 0x3A), rgb(0x16, 0x20, 0x24)],
        skin: rgb(0x9A, 0x63, 0x45),
        hair: (Hair::Short, BLACK),
        shirt: rgb(0xD8, 0x8B, 0x2E),
        size: [320, 320],
    },
    Portrait {
        name: "Ada Sample",
        wall: [rgb(0xBF, 0xE3, 0xC2), rgb(0x79, 0xBB, 0x92)],
        skin: rgb(0x7C, 0x4D, 0x36),
        hair: (Hair::Long, BLACK),
        shirt: rgb(0xF2, 0xEE, 0xE4),
        size: [320, 320],
    },
    Portrait {
        name: "Bruno Sample",
        wall: [rgb(0xF4, 0xF3, 0xF0), rgb(0xD9, 0xD8, 0xD6)],
        skin: rgb(0xF0, 0xC4, 0xA6),
        hair: (Hair::Short, COPPER),
        shirt: rgb(0x2F, 0x6B, 0x57),
        size: [400, 300],
    },
    Portrait {
        name: "Carla Example",
        wall: [rgb(0xC9, 0xB7, 0xEE), rgb(0x86, 0x74, 0xC9)],
        skin: rgb(0xE8, 0xB4, 0x92),
        hair: (Hair::Long, BLOND),
        shirt: rgb(0x3A, 0x2E, 0x6B),
        size: [320, 320],
    },
    Portrait {
        name: "Greta Example",
        wall: [rgb(0xF2, 0xA0, 0x9A), rgb(0xCF, 0x5F, 0x68)],
        skin: rgb(0xF0, 0xC4, 0xA6),
        hair: (Hair::Bun, BROWN),
        shirt: rgb(0xFB, 0xE9, 0xD2),
        size: [320, 320],
    },
    Portrait {
        name: "Kira Sample",
        wall: [rgb(0x5B, 0x8D, 0xB8), rgb(0x2C, 0x4F, 0x7E)],
        skin: rgb(0xC9, 0x8E, 0x6A),
        hair: (Hair::Long, BROWN),
        shirt: rgb(0xE4, 0x5C, 0x4A),
        size: [300, 400],
    },
];

/// The address of the photo of a made-up person who has one.
pub fn of(name: &str) -> Option<String> {
    let at = PORTRAITS.iter().position(|p| p.name == name)?;
    Some(contact_photo::address(&[at as u8 + 1; HASH_BYTES]))
}

/// The file at such an address, in base64.
pub(crate) fn file(url: &str) -> Option<String> {
    static FILES: [OnceLock<String>; PORTRAITS.len()] =
        [const { OnceLock::new() }; PORTRAITS.len()];
    let hash = contact_photo::hash_of(url)?;
    let at = usize::from_str_radix(&hash[..2], 16).ok()?.checked_sub(1)?;
    let (portrait, file) = (PORTRAITS.get(at)?, FILES.get(at)?);
    Some(file.get_or_init(|| paint(portrait)).clone())
}

/// How much of a pixel lies in an ellipse: around `x, y`, with these half axes. All in
/// shares of the edge of the square, of which a pixel is `px`.
fn oval([u, v]: [f32; 2], [x, y, a, b]: [f32; 4], px: f32) -> f32 {
    let (dx, dy) = ((u - x) / a, (v - y) / b);
    let from = dx.hypot(dy);
    // Along the way to the middle; near enough for a soft edge.
    let slope = (dx / a).hypot(dy / b) / from.max(1e-4);
    ((1.0 - from) / slope.max(1e-4) / px + 0.5).clamp(0.0, 1.0)
}

fn paint(portrait: &Portrait) -> String {
    let [w, h] = portrait.size;
    let edge = w.min(h) as f32;
    let px = 1.0 / edge;
    // In a tall picture the head is where it is in most photos: above the middle.
    let [left, top] = [(w as f32 - edge) / 2.0, (h as f32 - edge) * 0.25];
    let (cut, hair) = portrait.hair;
    let picture = image::RgbImage::from_fn(w, h, |x, y| {
        let at = [
            (x as f32 + 0.5 - left) / edge,
            (y as f32 + 0.5 - top) / edge,
        ];
        let [u, v] = at;
        let [high, low] = portrait.wall;
        let down = (y as f32 / h as f32).clamp(0.0, 1.0);
        let mut colour: Colour = std::array::from_fn(|i| high[i] + (low[i] - high[i]) * down);
        let mut lay = |over: Colour, share: f32| {
            for (under, over) in colour.iter_mut().zip(over) {
                *under += (over - *under) * share;
            }
        };
        let shade = |c: Colour, by: f32| c.map(|c| c * by);
        let part = |place: [f32; 4]| oval(at, place, px);
        let above = |y: f32| ((y - v) / px + 0.5).clamp(0.0, 1.0);
        match cut {
            Hair::Short => {}
            Hair::Long => {
                lay(shade(hair, 0.86), part([0.5, 0.44, 0.235, 0.27]));
                let sides = part([0.5, 0.62, 0.23, 0.22]);
                lay(shade(hair, 0.86), sides);
            }
            Hair::Bun => lay(shade(hair, 0.9), part([0.5, 0.135, 0.095, 0.085])),
        }
        // Neck and shoulders. What stands below the body belongs to it.
        lay(shade(portrait.skin, 0.84), part([0.5, 0.66, 0.085, 0.15]));
        let body = part([0.5, 1.06, 0.40, 0.33]).max(1.0 - above(1.06));
        let wide = f32::from((u - 0.5).abs() < 0.40);
        lay(portrait.shirt, body * if v > 1.06 { wide } else { 1.0 });
        lay(shade(portrait.skin, 0.84), part([0.5, 0.735, 0.105, 0.055]));
        // The ears, the hair around the head and the face in it.
        for side in [-1.0, 1.0] {
            let ear = [0.5 + side * 0.17, 0.44, 0.035, 0.05];
            lay(shade(portrait.skin, 0.9), part(ear));
        }
        lay(hair, part([0.5, 0.375, 0.19, 0.205]) * above(0.44));
        lay(portrait.skin, part([0.5, 0.445, 0.163, 0.2]));
        // The hair falls to one side of the forehead.
        let fringe = part([0.43, 0.27, 0.19, 0.105]) * part([0.5, 0.375, 0.19, 0.205]);
        lay(hair, fringe);
        let dark = shade(portrait.skin, 0.32);
        for side in [-1.0, 1.0] {
            lay(dark, part([0.5 + side * 0.066, 0.45, 0.0145, 0.019]));
        }
        // A smile: the lower edge of an oval.
        let smile = part([0.5, 0.52, 0.062, 0.05]) - part([0.5, 0.503, 0.075, 0.052]);
        lay(dark, smile.clamp(0.0, 1.0) * 0.85);
        image::Rgb(colour.map(|c| (c * 255.0).round() as u8))
    });
    let mut file = std::io::Cursor::new(Vec::new());
    let _ = picture.write_to(&mut file, image::ImageFormat::Png);
    base64::engine::general_purpose::STANDARD.encode(file.into_inner())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn some_of_the_people_have_a_photo_that_fits_in_a_message() {
        let mut files = std::collections::HashSet::new();
        for portrait in &PORTRAITS {
            let url = of(portrait.name).expect("an address");
            let file = file(&url).expect("a file");
            assert!(file.len() < contact_photo::MAX_BYTES, "{}", portrait.name);
            assert!(files.insert(file));
        }
        assert_eq!(of("Office"), None);
        assert_eq!(file("contact-photo:"), None);
        assert_eq!(file(&contact_photo::address(&[0xFF; HASH_BYTES])), None);
        assert_eq!(file("demo:2"), None);
    }
}
