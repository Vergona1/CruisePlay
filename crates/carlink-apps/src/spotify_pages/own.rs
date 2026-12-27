//! Finds what the owner has by its name: the liked songs, playlists, artists, albums and
//! podcasts of the library. Spotify's own search does not find them for this player.

use carlink_core::apps::{MusicItem, MusicKind, MusicPage};

/// Other words for the liked songs.
const LIKED_NAMES: [&str; 8] = [
    "liked songs",
    "liked",
    "liked music",
    "likes",
    "favorites",
    "favourites",
    "saved songs",
    "favorite songs",
];

/// Words around a name that say what is meant: "my playlist road trip", "the road trip list".
const AROUND: [&str; 6] = ["my", "the", "playlist", "podcast", "album", "artist"];

/// A name as it is compared: small letters without accents, words with one space between.
pub fn fold(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut space = false;
    for c in text.chars().flat_map(char::to_lowercase) {
        let plain = match c {
            'à' | 'á' | 'â' | 'ã' | 'ä' | 'å' | 'ā' | 'ă' | 'ą' => "a",
            'ç' | 'ć' | 'č' => "c",
            'ď' | 'đ' | 'ð' => "d",
            'è' | 'é' | 'ê' | 'ë' | 'ē' | 'ė' | 'ę' | 'ě' => "e",
            'ğ' | 'ģ' => "g",
            'ì' | 'í' | 'î' | 'ï' | 'ī' | 'į' | 'ı' => "i",
            'ķ' => "k",
            'ł' | 'ļ' | 'ľ' => "l",
            'ñ' | 'ń' | 'ň' | 'ņ' => "n",
            'ò' | 'ó' | 'ô' | 'õ' | 'ö' | 'ø' | 'ō' | 'ő' => "o",
            'ŕ' | 'ř' => "r",
            'ś' | 'š' | 'ş' | 'ș' => "s",
            'ť' | 'ț' | 'ţ' => "t",
            'ù' | 'ú' | 'û' | 'ü' | 'ū' | 'ů' | 'ű' => "u",
            'ý' | 'ÿ' => "y",
            'ź' | 'ż' | 'ž' => "z",
            'ß' => "ss",
            'æ' => "ae",
            'œ' => "oe",
            // "Don't" is "dont", and an accent of its own goes with its letter.
            '\'' | '\u{2018}' | '\u{2019}' | '\u{0300}'..='\u{036f}' => continue,
            c if c.is_alphanumeric() => {
                if std::mem::take(&mut space) && !out.is_empty() {
                    out.push(' ');
                }
                out.push(c);
                continue;
            }
            _ => {
                space = true;
                continue;
            }
        };
        if std::mem::take(&mut space) && !out.is_empty() {
            out.push(' ');
        }
        out.push_str(plain);
    }
    out
}

/// Whether every word begins a word of the text. Both are folded.
pub(super) fn has_words(text: &str, words: &str) -> bool {
    words.split(' ').all(|word| {
        text.split(' ')
            .any(|there| !word.is_empty() && there.starts_with(word))
    })
}

/// The name in a wish, without the words around it. A list may have them in its name, so
/// both ways are compared.
fn bare(words: &str) -> String {
    let mut left: Vec<&str> = words.split(' ').collect();
    while left.len() > 1 && AROUND.contains(&left[0]) {
        left.remove(0);
    }
    while left.len() > 1 && matches!(left.last(), Some(&("playlist" | "podcast" | "list"))) {
        left.pop();
    }
    left.join(" ")
}

/// How well something of the library fits.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord)]
pub enum Fit {
    /// It has this name.
    Exact,
    /// All the words are in its name.
    Words,
}

/// What of a library fits some words, the best first. No `kinds` means all of them.
pub fn own(library: &MusicPage, words: &str, kinds: &[MusicKind]) -> Vec<(Fit, MusicItem)> {
    let whole = fold(words);
    if whole.is_empty() {
        return Vec::new();
    }
    let bare = bare(&whole);
    let fit = |item: &MusicItem| {
        let name = fold(&item.title);
        let liked = item.uri == MusicPage::LIKED;
        if name == whole || name == bare || (liked && LIKED_NAMES.contains(&bare.as_str())) {
            Some(Fit::Exact)
        } else {
            (has_words(&name, &whole) || has_words(&name, &bare)).then_some(Fit::Words)
        }
    };
    let items = library.sections.iter().flat_map(|s| &s.items);
    let items = items.filter(|i| kinds.is_empty() || kinds.contains(&i.kind));
    let mut found: Vec<_> = items
        .filter_map(|item| Some((fit(item)?, item.clone())))
        .collect();
    // Stable: the library has its own order. The shorter name has fewer words nobody said.
    found.sort_by_key(|(fit, item)| (*fit, item.title.chars().count()));
    found
}

/// Puts the kind in front whose name the words are: "Tom Petty" is the artist, and the name
/// of a song with its artist is the song.
pub fn best_first(words: &str, items: &mut [MusicItem]) {
    let words = fold(words);
    let fit = |item: &MusicItem| {
        let title = fold(&item.title);
        let by = item.subtitle.as_deref().map(fold).unwrap_or_default();
        if title == words {
            0
        } else if has_words(&format!("{title} {by}"), &words) {
            1
        } else {
            2
        }
    };
    // Only the first of each kind counts: a later one is what Spotify found less fitting.
    let mut best: Option<(u8, MusicKind)> = None;
    let mut seen = Vec::new();
    for item in items.iter() {
        if seen.contains(&item.kind) {
            continue;
        }
        seen.push(item.kind);
        let fit = fit(item);
        if best.is_none_or(|(before, _)| fit < before) {
            best = Some((fit, item.kind));
        }
    }
    if let Some((_, kind)) = best {
        items.sort_by_key(|item| item.kind != kind);
    }
}

#[cfg(test)]
mod tests {
    use super::super::fake::uri;
    use super::*;
    use carlink_core::apps::MusicSection;

    fn item(kind: MusicKind, title: &str) -> MusicItem {
        MusicItem {
            kind,
            uri: uri("x", title),
            title: title.into(),
            ..MusicItem::default()
        }
    }

    #[test]
    fn names_are_compared_without_case_accents_and_signs() {
        assert_eq!(fold("  Día  de  PLAYA! "), "dia de playa");
        assert_eq!(fold("Don\u{2019}t (Live)"), "dont live");
        assert_eq!(fold("Strau\u{df}e & A\u{301}"), "strausse a");
        assert_eq!(fold("!?"), "");
        assert!(has_words("road trip 2026", "tri road") && !has_words("road trip", "road x"));
    }

    #[test]
    fn a_playlist_is_found_by_its_name_first() {
        let library = MusicPage {
            sections: vec![MusicSection {
                items: vec![
                    MusicItem {
                        uri: MusicPage::LIKED.into(),
                        ..item(MusicKind::Playlist, "Liked Songs")
                    },
                    item(MusicKind::Playlist, "Road Trip with the Family"),
                    item(MusicKind::Playlist, "Road Trip"),
                    item(MusicKind::Artist, "Road Trippers"),
                ],
                ..MusicSection::default()
            }],
            ..MusicPage::default()
        };
        let names = |words: &str, kinds: &[MusicKind]| -> Vec<(Fit, String)> {
            let found = own(&library, words, kinds).into_iter();
            found.map(|(fit, item)| (fit, item.title)).collect()
        };
        let lists = [MusicKind::Playlist];
        for words in [
            "road trip",
            "My playlist Road Trip",
            "the ROAD-trip playlist",
        ] {
            let found = names(words, &lists);
            assert_eq!(found[0], (Fit::Exact, "Road Trip".into()), "{words}");
            assert_eq!(found.len(), 2, "{words}");
        }
        assert_eq!(names("road trip", &[]).len(), 3);
        for words in ["liked songs", "my liked songs", "favorites"] {
            assert_eq!(names(words, &[])[0].1, "Liked Songs", "{words}");
        }
        assert!(names("jazz", &[]).is_empty() && names("", &[]).is_empty());
    }

    #[test]
    fn the_kind_that_is_meant_comes_first() {
        let song = |title: &str| MusicItem {
            subtitle: Some("Tom Petty".into()),
            ..item(MusicKind::Track, title)
        };
        let all = || {
            vec![
                song("Song"),
                song("Other"),
                item(MusicKind::Artist, "Tom Petty"),
                item(MusicKind::Album, "Wildflowers"),
            ]
        };
        let first = |words: &str| {
            let mut items = all();
            best_first(words, &mut items);
            (items[0].title.clone(), items.len())
        };
        assert_eq!(first("tom petty"), ("Tom Petty".into(), 4));
        assert_eq!(first("wildflowers"), ("Wildflowers".into(), 4));
        assert_eq!(first("song tom petty"), ("Song".into(), 4));
        // Nothing fits: songs stay on top.
        assert_eq!(first("zzz"), ("Song".into(), 4));
    }
}
