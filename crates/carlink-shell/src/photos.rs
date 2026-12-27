//! The photos of contacts: small round pictures, in a store of their own beside the
//! covers ([`crate::covers`]), so that neither pushes the other out.
//!
//! One is asked for when somebody who has it is on the screen or about to be, and not
//! for those who fly past. It is unpacked, cut and made small on a thread of its own.
//! What came from the phone is not trusted: it has the limits of the covers.

use std::collections::HashMap;
use std::hash::{DefaultHasher, Hash as _, Hasher as _};
use std::sync::mpsc::{Receiver, Sender, channel};

use base64::Engine as _;
use carlink_core::{Contact, contact_photo};
use egui::{Color32, ColorImage, Context, TextureHandle, TextureOptions};
use image::RgbImage;
use image::imageops::{self, FilterType};

use crate::covers;
use crate::motion;
use crate::sizes::{DESIGN_HEIGHT, phone};

/// Requests on their way at one time, and so also the most threads.
const IN_FLIGHT: usize = 4;
/// Longest wait for an answer, ms.
const ANSWER_MS: u64 = 15_000;
/// A photo that could not be had is asked for again after this time, ms.
const RETRY_MS: u64 = 60_000;
/// Photos kept. In the car each takes 0.2 MB.
const KEPT: usize = 200;
/// Addresses known, also of those that could not be had.
const KNOWN: usize = 1_000;
/// The part of what is too much of a tall photo that goes at the top: the face is there.
const ABOVE_FACE: f32 = 0.25;

/// A photo that is ready to draw. It is square.
#[derive(Clone)]
pub struct Photo {
    /// As large as the largest use.
    large: TextureHandle,
    /// As large as in a list: there it is drawn pixel by pixel.
    small: TextureHandle,
    /// Its colour as a whole.
    pub ground: Color32,
    /// How much one sees of it. It has just come when that is less than all.
    pub share: f32,
    /// The one of the same person that was there before, while this one comes.
    pub below: Option<Box<Photo>>,
}

impl std::fmt::Debug for Photo {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let edges = self.large.resolution();
        f.debug_struct("Photo").field("large", &edges).finish()
    }
}

impl Photo {
    /// The picture for a circle that is `across` pixels wide.
    pub fn texture(&self, across: f32) -> &TextureHandle {
        if across <= self.small.resolution()[0] as f32 + 1.0 {
            &self.small
        } else {
            &self.large
        }
    }
}

enum Slot {
    Wanted,
    Asked(u64),
    Failed(u64),
    /// And when it came.
    Ready(Photo, u64),
}

struct Entry {
    slot: Slot,
    /// The picture of the screen it was wanted in last, and its place among all wants:
    /// who is seen comes before who is about to be.
    seen: u64,
    place: u64,
}

/// A photo in its two sizes, and its colour.
struct Images {
    large: ColorImage,
    small: ColorImage,
    ground: Color32,
}

struct Unpacked {
    url: String,
    /// The sizes that were wanted then.
    edges: [u32; 2],
    images: Option<Images>,
}

/// The photos by address.
pub struct Photos {
    entries: HashMap<String, Entry>,
    /// The address of the photo that was seen last of somebody, by a hash of who it is.
    last: HashMap<u64, String>,
    done: (Sender<Unpacked>, Receiver<Unpacked>),
    /// Wakes the screen when one is unpacked.
    ctx: Option<Context>,
    now: u64,
    /// Counts the pictures of the screen, and the wants.
    frame: u64,
    wants: u64,
    /// Edges of the two sizes, px.
    edges: [u32; 2],
    /// Nothing fades.
    at_once: bool,
}

impl Default for Photos {
    fn default() -> Self {
        Self {
            entries: HashMap::new(),
            last: HashMap::new(),
            done: channel(),
            ctx: None,
            now: 0,
            frame: 0,
            wants: 0,
            edges: edges(1.0),
            at_once: false,
        }
    }
}

impl std::fmt::Debug for Photos {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Photos")
            .field("entries", &self.entries.len())
            .finish_non_exhaustive()
    }
}

/// The sizes of a photo on a screen of this scale, px.
fn edges(scale: f32) -> [u32; 2] {
    let largest = phone::PORTRAIT.max(phone::FACE_ALONE);
    let most = 4_096.0 / DESIGN_HEIGHT;
    let scale = if scale.is_finite() { scale } else { 1.0 };
    [largest, phone::PERSON].map(|px| (px * scale.clamp(0.1, most)).ceil() as u32)
}

impl Photos {
    /// A new picture of the screen begins. `scale` is its pixels for each design pixel.
    pub fn begin(&mut self, now_ms: u64, scale: f32, at_once: bool) {
        (self.now, self.at_once) = (now_ms, at_once);
        self.frame += 1;
        let edges = edges(scale);
        if self.edges != edges {
            self.edges = edges;
            // They are asked for again in the size of this screen.
            self.entries.clear();
            self.last.clear();
        }
    }

    /// The photo of somebody, who has this name and number where it is shown: at the first
    /// of these addresses, or at the second one when that could not be had. One that was
    /// changed stays until the new one is there.
    pub fn of(
        &mut self,
        who: (&str, &str),
        urls: [Option<&str>; 2],
        flying: bool,
    ) -> Option<Photo> {
        let mut hasher = DefaultHasher::new();
        who.hash(&mut hasher);
        let who = hasher.finish();
        let mut urls = urls.into_iter().flatten();
        let Some(first) = urls.next() else {
            self.last.remove(&who);
            return None;
        };
        let other = urls.next().filter(|_| self.has_failed(first));
        let url = other.unwrap_or(first);
        match self.get(Some(url), flying) {
            Some(photo) if photo.share >= 1.0 => {
                if self.last.get(&who).is_none_or(|last| last != url) {
                    if self.last.len() >= KNOWN {
                        self.last.clear();
                    }
                    self.last.insert(who, url.to_owned());
                }
                Some(photo)
            }
            Some(photo) => {
                let below = self.before(who, url).map(Box::new);
                Some(Photo { below, ..photo })
            }
            None if self.has_failed(url) => {
                self.last.remove(&who);
                None
            }
            None => self.before(who, url),
        }
    }

    /// The photo of a contact.
    pub fn of_contact(&mut self, contact: &Contact, flying: bool) -> Option<Photo> {
        let number = contact.numbers.first().map_or("", |n| &n.number);
        let urls = [contact.photo.as_deref(), None];
        self.of((&contact.name, number), urls, flying)
    }

    fn has_failed(&self, url: &str) -> bool {
        let entry = self.entries.get(url);
        entry.is_some_and(|entry| matches!(entry.slot, Slot::Failed(_)))
    }

    /// The photo that was seen of `who` before the one at `url`, if it is still there.
    fn before(&mut self, who: u64, url: &str) -> Option<Photo> {
        let last = self.last.get(&who).filter(|last| *last != url)?;
        let entry = self.entries.get_mut(last)?;
        let Slot::Ready(photo, _) = &entry.slot else {
            return None;
        };
        entry.seen = self.frame;
        Some(photo.clone())
    }

    /// The photo at this address, or `None` while it is not there. Asking for it is what
    /// gets it loaded, unless the list is `flying` past.
    pub fn get(&mut self, url: Option<&str>, flying: bool) -> Option<Photo> {
        let url = url.filter(|url| contact_photo::hash_of(url).is_some())?;
        if !self.entries.contains_key(url) {
            if flying {
                return None;
            }
            let entry = Entry {
                slot: Slot::Wanted,
                seen: 0,
                place: 0,
            };
            self.entries.insert(url.to_owned(), entry);
        }
        self.wants += 1;
        let entry = self.entries.get_mut(url)?;
        // In two places of one picture the first one counts.
        if entry.seen != self.frame {
            (entry.seen, entry.place) = (self.frame, self.wants);
        }
        match &entry.slot {
            Slot::Ready(photo, since) => {
                let share = if self.at_once {
                    1.0
                } else {
                    motion::photo(*since, self.now)
                };
                let photo = photo.clone();
                Some(Photo { share, ..photo })
            }
            Slot::Failed(since) if !flying && self.now.saturating_sub(*since) > RETRY_MS => {
                entry.slot = Slot::Wanted;
                None
            }
            _ => None,
        }
    }

    /// Some photo is still on its way.
    #[cfg(test)]
    pub(crate) fn busy(&self) -> bool {
        let mut slots = self.entries.values().map(|entry| &entry.slot);
        slots.any(|slot| matches!(slot, Slot::Wanted | Slot::Asked(_)))
    }

    #[cfg(test)]
    pub(crate) fn known(&self) -> usize {
        self.entries.len()
    }

    /// The photo at `url` was asked for.
    #[cfg(test)]
    pub(crate) fn waits(&self, url: &str) -> bool {
        let entry = self.entries.get(url);
        entry.is_some_and(|e| matches!(e.slot, Slot::Asked(_)))
    }

    /// The addresses to ask the daemon for now: only of photos that the last picture of
    /// the screen had a place for.
    pub fn due(&mut self, now_ms: u64) -> Vec<String> {
        let frame = self.frame;
        let gone = |e: &Entry| matches!(e.slot, Slot::Wanted) && e.seen != frame;
        self.entries.retain(|_, e| !gone(e));
        let mut asked = 0;
        for entry in self.entries.values_mut() {
            match entry.slot {
                Slot::Asked(since) if now_ms.saturating_sub(since) > ANSWER_MS => {
                    entry.slot = Slot::Failed(now_ms);
                }
                Slot::Asked(_) => asked += 1,
                _ => {}
            }
        }
        let free = IN_FLIGHT.saturating_sub(asked);
        if free == 0 {
            return Vec::new();
        }
        let wanted = self.entries.iter_mut();
        let mut wanted: Vec<(&String, &mut Entry)> = wanted
            .filter(|(_, e)| matches!(e.slot, Slot::Wanted))
            .collect();
        wanted.sort_by_key(|(_, e)| e.place);
        wanted
            .into_iter()
            .take(free)
            .map(|(url, entry)| {
                entry.slot = Slot::Asked(now_ms);
                url.clone()
            })
            .collect()
    }

    /// Takes the daemon's answer: the file in base64, or `None`.
    pub fn answer(&mut self, url: String, data: Option<String>, now_ms: u64) {
        let Some(entry) = self.entries.get_mut(&url) else {
            return;
        };
        if matches!(entry.slot, Slot::Ready(..)) {
            return;
        }
        let Some(data) = data else {
            entry.slot = Slot::Failed(now_ms);
            return;
        };
        let (done, ctx, edges) = (self.done.0.clone(), self.ctx.clone(), self.edges);
        let spawned = std::thread::Builder::new()
            .name("photo".into())
            .spawn(move || {
                let images = base64::engine::general_purpose::STANDARD
                    .decode(data)
                    .ok()
                    .and_then(|bytes| unpack(&bytes, edges));
                let _ = done.send(Unpacked { url, edges, images });
                if let Some(ctx) = ctx {
                    ctx.request_repaint();
                }
            });
        if let Err(e) = spawned {
            tracing::warn!(error = %e, "no thread for a photo");
        }
    }

    /// Forgets what was asked of a daemon that is gone.
    pub fn ask_again(&mut self) {
        self.entries
            .retain(|_, e| matches!(e.slot, Slot::Ready(..)));
    }

    /// Hands unpacked photos to the graphics card, [`IN_FLIGHT`] at most, and drops those
    /// that were not seen for longest.
    pub fn receive(&mut self, ctx: &Context, now_ms: u64) {
        if self.ctx.is_none() {
            self.ctx = Some(ctx.clone());
        }
        while let Ok(Unpacked { url, edges, images }) = self.done.1.try_recv() {
            let Some(entry) = self.entries.get_mut(&url) else {
                continue;
            };
            if edges != self.edges {
                entry.slot = Slot::Wanted;
                continue;
            }
            let load = |image| ctx.load_texture("photo", image, TextureOptions::LINEAR);
            entry.slot = match images {
                Some(images) => {
                    let photo = Photo {
                        large: load(images.large),
                        small: load(images.small),
                        ground: images.ground,
                        share: 1.0,
                        below: None,
                    };
                    Slot::Ready(photo, now_ms)
                }
                None => Slot::Failed(now_ms),
            };
        }
        self.drop_oldest(KEPT, |e| matches!(e.slot, Slot::Ready(..)));
        self.drop_oldest(KNOWN, |_| true);
    }

    /// Leaves `most` of the entries that `kind` means. What was in the last picture of
    /// the screen stays.
    fn drop_oldest(&mut self, most: usize, kind: impl Fn(&Entry) -> bool) {
        let ages = self.entries.values().filter(|e| kind(e)).map(|e| e.seen);
        let mut ages: Vec<u64> = ages.collect();
        if ages.len() > most {
            ages.sort_unstable();
            let oldest = ages[ages.len() - most].min(self.frame);
            self.entries.retain(|_, e| !kind(e) || e.seen >= oldest);
        }
    }

    /// How long until the next picture of the screen is needed for them, ms.
    pub fn wait(&self) -> Option<u64> {
        let seen = self.entries.values().filter(|e| e.seen == self.frame);
        let (mut wanted, mut fades) = (false, false);
        for entry in seen {
            match &entry.slot {
                Slot::Wanted => wanted = true,
                Slot::Ready(_, since) => {
                    fades |= !self.at_once && motion::photo(*since, self.now) < 1.0;
                }
                _ => {}
            }
        }
        // With all requests on their way the next answer wakes the screen.
        let asked = self.entries.values();
        let asked = asked.filter(|e| matches!(e.slot, Slot::Asked(_))).count();
        if wanted && asked < IN_FLIGHT {
            Some(1)
        } else {
            fades.then_some(motion::STEP.as_millis() as u64)
        }
    }
}

/// The square to keep of a picture: from the middle of a wide one, and nearer to the
/// top of a tall one. Left, top, edge.
fn square(w: u32, h: u32) -> [u32; 3] {
    let edge = w.min(h);
    let above = ((h - edge) as f32 * ABOVE_FACE) as u32;
    [(w - edge) / 2, above, edge]
}

/// The photo in the sizes to keep. A smaller one stays as it is.
fn unpack(bytes: &[u8], edges: [u32; 2]) -> Option<Images> {
    if bytes.len() > contact_photo::MAX_BYTES {
        return None;
    }
    let picture = covers::decode(bytes)?;
    let [x, y, edge] = square(picture.width(), picture.height());
    if edge == 0 {
        return None;
    }
    let part = imageops::crop_imm(&picture, x, y, edge, edge);
    let sized = |to: u32| -> RgbImage {
        if edge > to {
            imageops::resize(&*part, to, to, FilterType::CatmullRom)
        } else {
            part.to_image()
        }
    };
    let [large, small] = edges.map(sized);
    let one = imageops::resize(&small, 1, 1, FilterType::Triangle);
    let [r, g, b] = one.get_pixel(0, 0).0;
    Some(Images {
        large: covers::to_egui(&large),
        small: covers::to_egui(&small),
        ground: Color32::from_rgb(r, g, b),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::{ImageFormat, Rgb};

    fn url(n: u8) -> String {
        contact_photo::address(&[n; contact_photo::HASH_BYTES])
    }

    fn file(picture: &RgbImage) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        picture
            .write_to(&mut bytes, ImageFormat::Png)
            .expect("a file");
        bytes.into_inner()
    }

    fn encoded(picture: &RgbImage) -> Option<String> {
        Some(base64::engine::general_purpose::STANDARD.encode(file(picture)))
    }

    /// Draws a picture of the screen that has places for these.
    fn draw(photos: &mut Photos, now: u64, urls: &[String]) -> Vec<Option<Photo>> {
        photos.begin(now, 1.0, false);
        let all = urls.iter().map(|url| photos.get(Some(url), false));
        all.collect()
    }

    fn receive(photos: &mut Photos, ctx: &Context, now: u64) {
        for _ in 0..500 {
            photos.receive(ctx, now);
            if !photos.busy() {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(5));
        }
        ctx.tex_manager().write().take_delta().clear();
    }

    #[test]
    fn a_photo_is_asked_for_once_and_kept_in_two_sizes() {
        let (ctx, mut photos) = (Context::default(), Photos::default());
        let one = [url(1)];
        assert!(draw(&mut photos, 1, &one)[0].is_none());
        assert_eq!(photos.wait(), Some(1));
        assert_eq!(photos.due(2), one);
        draw(&mut photos, 3, &one);
        assert!(photos.due(3).is_empty() && photos.wait().is_none());
        let blue = RgbImage::from_pixel(640, 480, Rgb([20, 40, 200]));
        photos.answer(url(1), encoded(&blue), 4);
        receive(&mut photos, &ctx, 5);
        let photo = draw(&mut photos, 5, &one)[0].clone().expect("ready");
        assert!(photo.share < 1.0 && photos.wait().is_some());
        assert_eq!(photo.texture(220.0).resolution(), [220, 220]);
        assert_eq!(photo.texture(76.0).resolution(), [76, 76]);
        assert_eq!(photo.ground, Color32::from_rgb(20, 40, 200));
        let photo = draw(&mut photos, 900, &one)[0].clone().expect("ready");
        assert!(photo.share == 1.0 && photos.wait().is_none());
        // A screen of another height gets its own size.
        photos.begin(901, 2.0, false);
        assert!(photos.get(Some(&one[0]), false).is_none());
    }

    #[test]
    fn only_who_is_on_the_screen_is_asked_for_and_few_at_a_time() {
        let mut photos = Photos::default();
        let all: Vec<String> = (0..20).map(url).collect();
        draw(&mut photos, 1, &all[..10]);
        assert_eq!(photos.due(1), all[..IN_FLIGHT]);
        assert!(photos.due(1).is_empty());
        // The list goes on before the answers come.
        draw(&mut photos, 2, &all[10..]);
        for url in &all[..IN_FLIGHT] {
            photos.answer(url.clone(), None, 2);
        }
        assert_eq!(photos.due(2), all[10..10 + IN_FLIGHT]);
        assert_eq!(photos.known(), IN_FLIGHT + 10);
        // Nobody who flies past, and no other address than one of a photo.
        photos.begin(3, 1.0, false);
        assert!(photos.get(Some(&url(99)), true).is_none());
        for other in ["", "contact-photo:../x", "https://example.org/a.jpg"] {
            assert!(photos.get(Some(other), false).is_none());
        }
        assert_eq!(photos.known(), IN_FLIGHT + 10);
    }

    #[test]
    fn what_fails_is_tried_again_later() {
        let mut photos = Photos::default();
        let one = [url(1)];
        draw(&mut photos, 1, &one);
        photos.due(1);
        photos.answer(url(1), None, 1);
        draw(&mut photos, 1_000, &one);
        assert!(photos.due(1_000).is_empty());
        draw(&mut photos, RETRY_MS + 2, &one);
        assert_eq!(photos.due(RETRY_MS + 2), one);
        // Without an answer as well.
        let late = RETRY_MS + ANSWER_MS + 3;
        draw(&mut photos, late, &one);
        assert!(photos.due(late).is_empty());
        draw(&mut photos, late + RETRY_MS + 1, &one);
        assert_eq!(photos.due(late + RETRY_MS + 1), one);
        // Another daemon is asked at once.
        photos.ask_again();
        draw(&mut photos, late + RETRY_MS + 2, &one);
        assert_eq!(photos.due(late + RETRY_MS + 2), one);
    }

    #[test]
    fn the_ones_seen_last_are_kept() {
        let (ctx, mut photos) = (Context::default(), Photos::default());
        let all: Vec<String> = (0..=u8::MAX).map(url).collect();
        let tiny = encoded(&RgbImage::from_pixel(4, 4, Rgb([9; 3])));
        for (n, url) in all.iter().enumerate() {
            let one = std::slice::from_ref(url);
            draw(&mut photos, n as u64, one);
            assert_eq!(photos.due(n as u64), one);
            photos.answer(url.clone(), tiny.clone(), n as u64);
            receive(&mut photos, &ctx, n as u64);
        }
        assert_eq!(photos.known(), KEPT);
        let seen = draw(&mut photos, 9_999, &all[all.len() - KEPT..]);
        assert!(seen.iter().all(Option::is_some));
        assert!(draw(&mut photos, 9_999, &all[..1])[0].is_none());
    }

    #[test]
    fn a_changed_photo_takes_the_place_of_the_old_one() {
        let (ctx, mut photos) = (Context::default(), Photos::default());
        let (old, new) = (url(1), url(2));
        let mom = ("Mom", "555 0100");
        let of = |photos: &mut Photos, now, who, urls: [&str; 2]| {
            photos.begin(now, 1.0, false);
            let photo = photos.of(who, urls.map(Some), false);
            for url in photos.due(now) {
                let grey = RgbImage::from_pixel(4, 4, Rgb([9; 3]));
                let data = encoded(&grey).filter(|_| url != self::url(3));
                photos.answer(url, data, now);
            }
            receive(photos, &ctx, now);
            photo.map(|p| (p.large.id(), p.share, p.below.is_some()))
        };
        assert_eq!(of(&mut photos, 1, mom, [&old, &old]), None);
        let whole = of(&mut photos, 1_000, mom, [&old, &old]).expect("ready");
        assert_eq!((whole.1, whole.2), (1.0, false));
        // The new one is on its way, then it comes over the old one.
        assert_eq!(of(&mut photos, 2_000, mom, [&new, &new]), Some(whole));
        let comes = of(&mut photos, 2_050, mom, [&new, &new]).expect("ready");
        assert!(comes.0 != whole.0 && comes.1 < 1.0 && comes.2);
        let there = of(&mut photos, 3_000, mom, [&new, &new]).expect("ready");
        assert_eq!(there, (comes.0, 1.0, false));
        // Nobody else gets it meanwhile.
        let dad = ("Dad", "555 0100");
        assert_eq!(of(&mut photos, 4_000, dad, [&url(4), &url(4)]), None);
        // One that cannot be had: the other address, else the letters.
        assert_eq!(
            of(&mut photos, 5_000, mom, [&url(3), &new]),
            Some(there),
            "until that is known"
        );
        assert_eq!(of(&mut photos, 5_050, mom, [&url(3), &new]), Some(there));
        assert_eq!(of(&mut photos, 5_100, mom, [&url(3), &url(3)]), None);
        // Without an address there is no photo, also not the last one.
        of(&mut photos, 6_000, mom, [&new, &new]).expect("ready");
        assert!(photos.of(mom, [None, None], false).is_none());
        assert_eq!(of(&mut photos, 6_050, mom, [&url(5), &url(5)]), None);
    }

    #[test]
    fn a_tall_photo_keeps_the_face() {
        assert_eq!(square(300, 400), [0, 25, 300]);
        assert_eq!(square(400, 300), [50, 0, 300]);
        assert_eq!(square(1, 3_000), [0, 749, 1]);
        // Small ones are not made larger.
        let small = RgbImage::from_pixel(40, 60, Rgb([1, 2, 3]));
        let images = unpack(&file(&small), [220, 76]).expect("a photo");
        assert_eq!(
            [images.large.resolution(), images.small.resolution()],
            [[40, 40]; 2]
        );
    }

    #[test]
    fn what_is_no_small_picture_is_not_unpacked() {
        assert!(unpack(b"not a picture", [220, 76]).is_none());
        assert!(unpack(&[], [220, 76]).is_none());
        let wide = RgbImage::from_pixel(3_001, 2, Rgb([0; 3]));
        assert!(unpack(&file(&wide), [220, 76]).is_none());
        let mut long = file(&RgbImage::from_pixel(8, 8, Rgb([0; 3])));
        assert!(unpack(&long, [220, 76]).is_some());
        long.resize(contact_photo::MAX_BYTES + 1, 0);
        assert!(unpack(&long, [220, 76]).is_none());
        // One that ends too early.
        let whole = file(&RgbImage::from_fn(90, 90, |x, y| {
            Rgb([x as u8, y as u8, 7])
        }));
        assert!(unpack(&whole[..whole.len() / 2], [220, 76]).is_none());
    }
}
