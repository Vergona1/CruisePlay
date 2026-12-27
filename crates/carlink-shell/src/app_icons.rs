//! The own icons of apps. Waydroid saves one for each installed Android app, and
//! the owner may put others into a folder; an app without one keeps the drawn icon.

use std::collections::HashMap;
use std::io::Read as _;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use carlink_core::AppId;
use egui::{Color32, ColorImage, Context, Id, TextureHandle, TextureOptions};
use image::{ImageReader, Limits};

/// Where Waydroid keeps them, under the home folder.
const FOLDER: &str = ".local/share/waydroid/data/icons";
/// Where the owner puts icons, under the home folder: `destination.png`, `waze.png`,
/// `google-maps.png`, `spotify.png`, `youtube.png`. They win over the drawn ones.
const OWN_FOLDER: &str = "icons";
/// Largest file that is read, bytes.
const LARGEST_FILE: u64 = 512 * 1024;
/// Largest picture that is unpacked, px per edge.
const LARGEST_EDGE: u32 = 512;
/// A missing icon is looked for again after this time: the app may be new.
const RETRY: Duration = Duration::from_secs(10);

/// An app's own icon.
#[derive(Clone)]
pub struct AppIcon {
    /// The picture, usually a disc.
    pub picture: TextureHandle,
    /// The colour at its edge, which fills the corners around the disc.
    pub edge: Color32,
    /// The colour by which one knows it.
    pub tone: Color32,
}

impl std::fmt::Debug for AppIcon {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("AppIcon")
            .field("edge", &self.edge)
            .finish_non_exhaustive()
    }
}

#[derive(Clone)]
enum Known {
    Icon(AppIcon),
    Missing(Instant),
}

type Icons = HashMap<String, Known>;

/// The folder and the name, without `.png`, of the icon of a tile.
fn file(app: &AppId) -> Option<(&'static str, &str)> {
    match app {
        AppId::Search => Some((OWN_FOLDER, "destination")),
        AppId::Waze => Some((OWN_FOLDER, "waze")),
        AppId::GoogleMaps => Some((OWN_FOLDER, "google-maps")),
        AppId::Spotify => Some((OWN_FOLDER, "spotify")),
        AppId::YouTube => Some((OWN_FOLDER, "youtube")),
        app => package(app).map(|name| (FOLDER, name)),
    }
}

/// The Android package whose icon a tile has.
fn package(app: &AppId) -> Option<&str> {
    // The apps we know have a drawing of ours, all in one style.
    let AppId::Android(name) = app else {
        return None;
    };
    // The name becomes a file name.
    let plain = |c: char| c.is_ascii_alphanumeric() || c == '.' || c == '_';
    (!name.is_empty() && !name.starts_with('.') && name.chars().all(plain)).then_some(name)
}

/// The icon of `app`, once it is there.
pub fn get(ctx: &Context, app: &AppId) -> Option<AppIcon> {
    let (folder, name) = file(app)?;
    let id = Id::unique("app icons");
    let known = ctx.data_mut(|d| {
        let icons: &mut Icons = d.get_temp_mut_or_default(id);
        icons.get(name).cloned()
    });
    match known {
        Some(Known::Icon(icon)) => return Some(icon),
        Some(Known::Missing(since)) if since.elapsed() < RETRY => return None,
        _ => {}
    }
    let loaded = home().and_then(|home| load(&home.join(folder), name));
    // Not inside `data_mut`: loading a texture locks the context too.
    let icon = loaded.map(|(image, edge)| AppIcon {
        tone: tone(&image, edge),
        picture: ctx.load_texture(name, image, TextureOptions::LINEAR),
        edge,
    });
    let now = match &icon {
        Some(icon) => Known::Icon(icon.clone()),
        None => Known::Missing(Instant::now()),
    };
    ctx.data_mut(|d| {
        let icons: &mut Icons = d.get_temp_mut_or_default(id);
        icons.insert(name.to_owned(), now);
    });
    icon
}

/// The mean of the colours of a picture, where a strong one counts the most. A picture
/// without any has the colour of its edge.
fn tone(image: &ColorImage, edge: Color32) -> Color32 {
    let mut sum = [0_u64; 4];
    // Every third pixel tells the same.
    for pixel in image.pixels().iter().step_by(3).filter(|p| p.a() > 250) {
        let rgb = [pixel.r(), pixel.g(), pixel.b()];
        let (least, most) = (rgb.iter().min(), rgb.iter().max());
        let strong = u64::from(most.zip(least).map_or(0, |(most, least)| most - least));
        // Gray and nearly gray say nothing.
        let weight = if strong < 40 { 0 } else { strong * strong };
        for (sum, part) in sum.iter_mut().zip(rgb) {
            *sum += u64::from(part) * weight;
        }
        sum[3] += weight;
    }
    let part = |i: usize| (sum[i] / sum[3].max(1)) as u8;
    if sum[3] == 0 {
        edge
    } else {
        Color32::from_rgb(part(0), part(1), part(2))
    }
}

fn home() -> Option<PathBuf> {
    std::env::var_os("HOME").map(PathBuf::from)
}

fn load(folder: &Path, name: &str) -> Option<(ColorImage, Color32)> {
    let path = folder.join(format!("{name}.png"));
    if !path.is_file() {
        return None;
    }
    let mut bytes = Vec::new();
    let file = std::fs::File::open(path).ok()?;
    file.take(LARGEST_FILE).read_to_end(&mut bytes).ok()?;
    let mut reader = ImageReader::new(std::io::Cursor::new(bytes))
        .with_guessed_format()
        .ok()?;
    let mut limits = Limits::default();
    limits.max_image_width = Some(LARGEST_EDGE);
    limits.max_image_height = Some(LARGEST_EDGE);
    reader.limits(limits);
    let picture = reader.decode().ok()?.into_rgba8();
    let (w, h) = picture.dimensions();
    // The first solid pixel below the middle of the top edge.
    let edge = (0..h / 4)
        .map(|y| picture.get_pixel(w / 2, y).0)
        .find(|p| p[3] > 250)?;
    let size = [w as usize, h as usize];
    let image = ColorImage::from_rgba_unmultiplied(size, picture.as_raw());
    Some((image, Color32::from_rgb(edge[0], edge[1], edge[2])))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_android_apps_with_a_plain_name_have_one() {
        let other = AppId::Android("com.example.app".into());
        assert_eq!(file(&other), Some((FOLDER, "com.example.app")));
        assert_eq!(package(&AppId::Waze), None);
        assert_eq!(package(&AppId::Spotify), None);
        assert_eq!(file(&AppId::Spotify), Some((OWN_FOLDER, "spotify")));
        assert_eq!(file(&AppId::Waze), Some((OWN_FOLDER, "waze")));
        assert_eq!(file(&AppId::Phone), None);
        for bad in ["", "../x", "..", "a/b", "a\\b"] {
            assert_eq!(package(&AppId::Android(bad.into())), None, "{bad}");
        }
    }

    #[test]
    fn a_saved_icon_is_read_with_the_colour_of_its_edge() {
        let dir = std::env::temp_dir().join(format!("carlink-icons-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let disc = image::RgbaImage::from_fn(90, 90, |_, y| {
            image::Rgba(if y < 2 {
                [0, 0, 0, 0]
            } else {
                [51, 204, 255, 255]
            })
        });
        disc.save(dir.join("com.waze.png")).unwrap();
        std::fs::write(dir.join("broken.png"), b"no picture").unwrap();
        let (image, edge) = load(&dir, "com.waze").unwrap();
        assert_eq!(image.resolution(), [90, 90]);
        assert_eq!(edge, Color32::from_rgb(51, 204, 255));
        assert!(load(&dir, "broken").is_none());
        assert!(load(&dir, "com.missing").is_none());
        std::fs::remove_dir_all(&dir).unwrap();
    }
}
