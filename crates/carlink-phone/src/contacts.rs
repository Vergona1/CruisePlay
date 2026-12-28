//! The phone book held by the car: lookup by number and fuzzy name search,
//! with a cache file that survives a power cut.
//!
//! Contacts are personal data. They stay on the device, the cache file is
//! written with mode 0600, and nothing here logs a name or a number.

use std::collections::HashMap;
use std::path::Path;
use std::sync::Arc;

use carlink_core::{Contact, fsutil};
use unicode_normalization::UnicodeNormalization;
use unicode_normalization::char::is_combining_mark;

use crate::error::PhoneError;
use crate::number;

/// Most results a search returns.
pub const MAX_RESULTS: usize = 50;

/// Longest list of all contacts, in bytes. It has to fit in one message to the
/// screen ([`carlink_core::ipc::MAX_LINE_BYTES`]).
const MAX_LIST_BYTES: usize = 200 * 1024;

/// The contacts downloaded from the phone (or loaded from the cache). Cheap to clone.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct ContactBook {
    contacts: Arc<Vec<Contact>>,
    /// The place of the first contact with a number, by its [`number::match_key`]: a
    /// call that rings has its name at once.
    by_number: Arc<HashMap<String, usize>>,
}

impl ContactBook {
    /// An empty book.
    pub fn new() -> Self {
        Self::default()
    }

    /// A book with the given contacts.
    pub fn from_contacts(contacts: Vec<Contact>) -> Self {
        let mut by_number = HashMap::new();
        for (place, contact) in contacts.iter().enumerate() {
            let keys = contact.numbers.iter();
            for key in keys.filter_map(|n| number::match_key(&n.number)) {
                by_number.entry(key).or_insert(place);
            }
        }
        Self {
            contacts: Arc::new(contacts),
            by_number: Arc::new(by_number),
        }
    }

    /// The same people, each with the photo that `photo_of` names. A book in which nothing
    /// changes by that is not copied.
    pub fn with_photos(&self, photo_of: impl Fn(&Contact) -> Option<String>) -> Self {
        let photos: Vec<Option<String>> = self.contacts.iter().map(photo_of).collect();
        let mut both = self.contacts.iter().zip(&photos);
        if both.all(|(contact, photo)| contact.photo == *photo) {
            return self.clone();
        }
        let mut contacts = Vec::clone(&self.contacts);
        for (contact, photo) in contacts.iter_mut().zip(photos) {
            contact.photo = photo;
        }
        Self {
            contacts: Arc::new(contacts),
            by_number: Arc::clone(&self.by_number),
        }
    }

    /// Whether the same people are in both, whatever photos they have.
    pub(crate) fn is_like(&self, other: &Self) -> bool {
        let same = |(a, b): (&Contact, &Contact)| {
            (&a.name, &a.numbers, &a.address) == (&b.name, &b.numbers, &b.address)
        };
        self.len() == other.len() && self.contacts.iter().zip(other.contacts.iter()).all(same)
    }

    /// Loads the cache. A missing or unreadable cache yields an empty book:
    /// the cache is an optimisation, never a reason to fail.
    pub fn load(path: &Path) -> Self {
        match fsutil::read_optional(path) {
            Ok(Some(bytes)) => match serde_json::from_slice::<Vec<Contact>>(&bytes) {
                Ok(contacts) => Self::from_contacts(contacts),
                Err(_) => {
                    tracing::warn!("phone book cache is unreadable; starting empty");
                    Self::new()
                }
            },
            Ok(None) => Self::new(),
            Err(e) => {
                tracing::warn!(error = %e, "phone book cache could not be read");
                Self::new()
            }
        }
    }

    /// Writes the cache atomically with mode 0600.
    pub fn save(&self, path: &Path) -> Result<(), PhoneError> {
        let bytes = serde_json::to_vec(&*self.contacts)
            .map_err(|e| PhoneError::Start(format!("phone book encoding: {e}")))?;
        fsutil::write_atomic_private(path, &bytes)?;
        Ok(())
    }

    /// Everybody by name, without the postal addresses.
    pub fn all(&self) -> Vec<Contact> {
        let mut sorted: Vec<(String, &Contact)> = self
            .contacts
            .iter()
            .map(|c| (c.name.to_lowercase(), c))
            .collect();
        sorted.sort_by(|a, b| a.0.cmp(&b.0));
        // What a contact takes in the message, without the photo.
        let size = |c: &Contact| {
            let numbers = c.numbers.iter();
            let numbers = numbers.map(|n| 32 + n.label.len() + n.number.len());
            48 + c.name.len() + numbers.sum::<usize>()
        };
        let mut left = MAX_LIST_BYTES;
        let fits = sorted.iter().take_while(|(_, c)| {
            let rest = left.checked_sub(size(c));
            left = rest.unwrap_or(left);
            rest.is_some()
        });
        sorted.truncate(fits.count());
        // A photo costs nobody the place in the list: they have what is left.
        sorted
            .into_iter()
            .map(|(_, c)| {
                let photo = c.photo.clone().filter(|photo| {
                    let rest = left.checked_sub(16 + photo.len());
                    left = rest.unwrap_or(left);
                    rest.is_some()
                });
                Contact {
                    name: c.name.clone(),
                    numbers: c.numbers.clone(),
                    address: None,
                    photo,
                }
            })
            .collect()
    }

    /// Everybody, in the order of the phone.
    pub(crate) fn contacts(&self) -> &[Contact] {
        &self.contacts
    }

    /// Number of contacts.
    pub fn len(&self) -> usize {
        self.contacts.len()
    }

    /// `true` when there are no contacts.
    pub fn is_empty(&self) -> bool {
        self.contacts.is_empty()
    }

    /// The name of the contact that owns `number`, matching the last ten digits.
    pub fn name_for_number(&self, number_text: &str) -> Option<String> {
        self.by_number(number_text).map(|c| c.name.clone())
    }

    fn by_number(&self, number_text: &str) -> Option<&Contact> {
        let key = number::match_key(number_text)?;
        self.contacts.get(*self.by_number.get(&key)?)
    }

    /// The contact that owns `number` and is called `name`; without a name the one that
    /// [`name_for_number`](Self::name_for_number) names. Two can share a number, and the book
    /// can be older than a call: nobody is better than somebody else.
    pub fn who(&self, number_text: &str, name: Option<&str>) -> Option<&Contact> {
        let first = self.by_number(number_text)?;
        let Some(name) = name.filter(|name| *name != first.name) else {
            return Some(first);
        };
        let mut named = self.contacts.iter().filter(|c| c.name == name);
        named.find(|c| has_number(c, number_text))
    }

    /// The contact that a favourite is: one with the same name and one of its numbers.
    pub fn same_person(&self, favourite: &Contact) -> Option<&Contact> {
        let mut numbers = favourite.numbers.iter();
        numbers.find_map(|n| self.who(&n.number, Some(&favourite.name)))
    }

    /// Fuzzy search by name (and by digits for numbers), best match first.
    /// `limit` is capped at [`MAX_RESULTS`].
    pub fn find(&self, query: &str, limit: usize) -> Vec<Contact> {
        let limit = limit.clamp(1, MAX_RESULTS);
        let asked = Spellings::of(query);
        let query_digits = number::digits(query);
        if asked.apart.is_empty() && query_digits.is_empty() {
            return Vec::new();
        }
        let mut scored: Vec<(u32, &Contact)> = self
            .contacts
            .iter()
            .filter_map(|c| {
                let s = score(c, &asked, &query_digits);
                (s > 0).then_some((s, c))
            })
            .collect();
        scored.sort_by(|a, b| b.0.cmp(&a.0).then_with(|| a.1.name.cmp(&b.1.name)));
        scored
            .into_iter()
            .take(limit)
            .map(|(_, c)| c.clone())
            .collect()
    }
}

/// `true` when one of the numbers of this contact is `number_text`.
pub(crate) fn has_number(contact: &Contact, number_text: &str) -> bool {
    let mut numbers = contact.numbers.iter();
    numbers.any(|n| number::same_number(&n.number, number_text))
}

/// A name in the ways it may be written: without accents, and with an apostrophe as a gap
/// or as nothing.
struct Spellings {
    /// As it was written.
    exact: Vec<String>,
    /// "o", "brien".
    apart: Vec<String>,
    /// "obrien".
    joined: Vec<String>,
}

impl Spellings {
    fn of(text: &str) -> Self {
        let plain = without_accents(text);
        let joined: String = plain.chars().filter(|c| !is_apostrophe(*c)).collect();
        Self {
            exact: words(text),
            apart: words(&plain),
            joined: words(&joined),
        }
    }
}

fn is_apostrophe(c: char) -> bool {
    matches!(
        c,
        '\'' | '\u{2019}' | '\u{2018}' | '\u{2bc}' | '`' | '\u{b4}'
    )
}

/// The text with the plain letter for each one with a mark.
fn without_accents(text: &str) -> String {
    let mut plain = String::with_capacity(text.len());
    for c in text.nfd().filter(|c| !is_combining_mark(*c)) {
        match c {
            'ß' => plain.push_str("ss"),
            'æ' | 'Æ' => plain.push_str("ae"),
            'œ' | 'Œ' => plain.push_str("oe"),
            'ø' | 'Ø' => plain.push('o'),
            'ł' | 'Ł' => plain.push('l'),
            'đ' | 'Đ' => plain.push('d'),
            'ı' => plain.push('i'),
            c => plain.push(c),
        }
    }
    plain
}

/// Lower-cased alphanumeric words of a text.
fn words(text: &str) -> Vec<String> {
    text.split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_lowercase)
        .collect()
}

/// Relevance of one contact to a query; 0 means no match.
fn score(c: &Contact, asked: &Spellings, query_digits: &str) -> u32 {
    let name = Spellings::of(&c.name);
    let mut best = score_name(&name.apart, &asked.apart);
    best = best.max(score_name(&name.joined, &asked.joined));
    if best > 0 && name.exact == asked.exact {
        // "Zoe" is Zoe before she is Zoë.
        best += 1;
    }
    if !query_digits.is_empty() && query_digits.len() >= 3 {
        let hit = c
            .numbers
            .iter()
            .any(|n| number::digits(&n.number).contains(query_digits));
        if hit {
            best = best.max(60);
        }
    }
    best
}

/// Relevance of a name to the words that were asked for; 0 means no match.
fn score_name(name: &[String], asked: &[String]) -> u32 {
    let (Some(first), Some(first_asked)) = (name.first(), asked.first()) else {
        return 0;
    };
    if name == asked {
        return 100;
    }
    let all = |fits: fn(&str, &str) -> bool| {
        let mut asked = asked.iter();
        asked.all(|t| name.iter().any(|w| fits(w, t)))
    };
    if all(|word, asked| word.starts_with(asked)) {
        return 80 + 5 * u32::from(first.starts_with(first_asked.as_str()));
    }
    50 * u32::from(all(|word, asked| word.contains(asked)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use carlink_core::PhoneNumber;

    fn contact(name: &str, numbers: &[&str]) -> Contact {
        Contact {
            name: name.into(),
            numbers: numbers
                .iter()
                .map(|n| PhoneNumber {
                    label: "mobile".into(),
                    number: (*n).into(),
                })
                .collect(),
            address: None,
            photo: None,
        }
    }

    fn book() -> ContactBook {
        ContactBook::from_contacts(vec![
            contact("Ana Lopez", &["+1 (555) 010-2030"]),
            contact("Bob Stone", &["555-0199"]),
            contact("Anabel Ruiz", &["555-7777"]),
            contact("Mom", &["555-1000"]),
        ])
    }

    #[test]
    fn finds_by_number_ignoring_formatting_and_country() {
        let b = book();
        assert_eq!(
            b.name_for_number("5550102030").as_deref(),
            Some("Ana Lopez")
        );
        assert_eq!(
            b.name_for_number("15550102030").as_deref(),
            Some("Ana Lopez")
        );
        assert_eq!(b.name_for_number("555 0199").as_deref(), Some("Bob Stone"));
        assert_eq!(b.name_for_number("999"), None);
        assert_eq!(b.name_for_number("unknown"), None);
    }

    #[test]
    fn a_number_that_two_share_belongs_to_the_one_who_is_named() {
        let b = ContactBook::from_contacts(vec![
            contact("Mom", &["555-1000", "555-1001"]),
            contact("Dad", &["555-1000"]),
            contact("Dad", &["555-1002"]),
        ]);
        let who = |number, name| b.who(number, name).map(|c| c.numbers[0].number.as_str());
        assert_eq!(b.who("5551000", None).unwrap().name, "Mom");
        assert_eq!(who("5551000", Some("Dad")), Some("555-1000"));
        assert_eq!(b.who("5551000", Some("Dad")).unwrap().name, "Dad");
        assert_eq!(who("5551000", Some("Nobody")), None);
        assert_eq!(who("5559999", Some("Dad")), None);

        let same = |name, number| b.same_person(&contact(name, &[number]));
        assert_eq!(same("Dad", "555-1002"), Some(&b.contacts[2]));
        assert_eq!(same("Mom", "555-1001"), Some(&b.contacts[0]));
        assert_eq!(same("Dad", "555-7777"), None, "another one of that name");
        assert_eq!(same("Mum", "555-1001"), None);
        assert_eq!(same("Al", "555-7777"), None);
    }

    #[test]
    fn photos_are_filled_in_and_taken_out() {
        let b = book();
        let photo = |c: &Contact| (c.name == "Mom").then(|| "contact-photo:x".to_owned());
        let with = b.with_photos(photo);
        assert_eq!(with.find("mom", 1)[0].photo, photo(&contact("Mom", &[])));
        assert_eq!(with.find("ana", 1)[0].photo, None);
        assert_eq!(with.name_for_number("5551000").as_deref(), Some("Mom"));
        assert!(Arc::ptr_eq(
            &with.contacts,
            &with.with_photos(photo).contacts
        ));
        assert_eq!(with.with_photos(|_| None), b);
        // The list for the screen stays within one message with photos too.
        let one = |i| contact(&format!("Somebody {i:05}"), &["+1 555 010 2030"]);
        let many = ContactBook::from_contacts((0..5_000).map(one).collect());
        let address = carlink_core::contact_photo::address(&[7; 16]);
        let all = many.with_photos(|_| Some(address.clone())).all();
        assert!(all.len() > 900);
        let line = serde_json::to_string(&all).unwrap();
        assert!(line.len() + 100 < carlink_core::ipc::MAX_LINE_BYTES);
        // Before that some of them have no photo, and nobody is missing.
        let many = ContactBook::from_contacts((0..1_400).map(one).collect());
        let all = many.with_photos(|_| Some(address.clone())).all();
        assert_eq!((all.len(), many.all().len()), (1_400, 1_400));
        let with = all.iter().filter(|c| c.photo.is_some()).count();
        assert!((100..1_400).contains(&with), "{with}");
    }

    #[test]
    fn the_whole_book_is_by_name_and_fits_in_one_message() {
        let names: Vec<String> = book().all().into_iter().map(|c| c.name).collect();
        assert_eq!(names, ["Ana Lopez", "Anabel Ruiz", "Bob Stone", "Mom"]);
        let many = |n: usize| {
            let one = |i| contact(&format!("Somebody {i:05}"), &["+1 555 010 2030"]);
            ContactBook::from_contacts((0..n).map(one).collect()).all()
        };
        assert_eq!(many(900).len(), 900);
        let line = serde_json::to_string(&many(5_000)).unwrap();
        assert!(line.len() + 100 < carlink_core::ipc::MAX_LINE_BYTES);
        // A search for nothing is no list: the first of it might be called.
        assert!(book().find("", 5).is_empty());
    }

    #[test]
    fn exact_name_ranks_first() {
        let b = book();
        let hits = b.find("mom", 5);
        assert_eq!(hits[0].name, "Mom");
    }

    #[test]
    fn prefix_and_case_insensitive_search() {
        let b = book();
        let names: Vec<String> = b.find("ANA", 10).into_iter().map(|c| c.name).collect();
        assert_eq!(
            names,
            vec!["Ana Lopez".to_owned(), "Anabel Ruiz".to_owned()]
        );
        let names: Vec<String> = b
            .find("stone bob", 10)
            .into_iter()
            .map(|c| c.name)
            .collect();
        assert_eq!(names, vec!["Bob Stone".to_owned()]);
    }

    #[test]
    fn substring_and_digit_matches() {
        let b = book();
        assert_eq!(b.find("opez", 5)[0].name, "Ana Lopez");
        assert_eq!(b.find("0199", 5)[0].name, "Bob Stone");
        assert!(b.find("zzz", 5).is_empty());
        assert!(b.find("  ", 5).is_empty());
    }

    #[test]
    fn accents_and_apostrophes_do_not_hide_a_name() {
        let b = ContactBook::from_contacts(vec![
            contact("Zoë Example", &[]),
            contact("Pat O'Brien", &[]),
            contact("Søren Muster", &[]),
            contact("Rene Sample", &[]),
            contact("René Sample", &[]),
        ]);
        for (asked, found) in [
            ("Zoe", "Zoë Example"),
            ("zoe\u{308} example", "Zoë Example"),
            ("OBrien", "Pat O'Brien"),
            ("O Brien", "Pat O'Brien"),
            ("Pat O\u{2019}Brien", "Pat O'Brien"),
            ("brien", "Pat O'Brien"),
            ("Soren", "Søren Muster"),
            ("rené sample", "René Sample"),
            ("rene sample", "Rene Sample"),
        ] {
            let hits = b.find(asked, 5);
            assert_eq!(
                hits.first().map(|c| c.name.as_str()),
                Some(found),
                "{asked}"
            );
        }
        assert!(b.find("'", 5).is_empty());
    }

    #[test]
    fn limit_is_respected_and_capped() {
        let many: Vec<Contact> = (0..80).map(|i| contact(&format!("Sam {i}"), &[])).collect();
        let b = ContactBook::from_contacts(many);
        assert_eq!(b.find("sam", 3).len(), 3);
        assert_eq!(b.find("sam", 1000).len(), MAX_RESULTS);
        assert_eq!(b.find("sam", 0).len(), 1);
    }

    #[test]
    fn cache_round_trips_privately() {
        let dir = tempfile::tempdir().unwrap();
        let path = dir.path().join("contacts.json");
        let b = book();
        b.save(&path).unwrap();
        let loaded = ContactBook::load(&path);
        assert_eq!(loaded, b);
        assert_eq!(loaded.len(), 4);
    }

    #[test]
    fn corrupt_or_missing_cache_is_empty() {
        let dir = tempfile::tempdir().unwrap();
        let missing = dir.path().join("none.json");
        assert!(ContactBook::load(&missing).is_empty());
        let bad = dir.path().join("bad.json");
        std::fs::write(&bad, b"{ not json").unwrap();
        assert!(ContactBook::load(&bad).is_empty());
    }
}
