//! The address of a contact's photo: [`PREFIX`] and a hash of the picture file, so a
//! changed photo has a new address. The shell asks for it like for a cover
//! ([`crate::ipc::MusicCommand::Picture`]). It says nothing about the person.

/// What the address of every photo of a contact begins with.
pub const PREFIX: &str = "contact-photo:";

/// Bytes of the hash: the first ones of the SHA-256 of the picture file. Short, because
/// the list of all contacts has to fit in one message to the shell.
pub const HASH_BYTES: usize = 16;

/// Characters of the hash in the address.
pub const HASH_CHARS: usize = 2 * HASH_BYTES;

/// Largest photo passed on, bytes. It travels as base64 in one line of at most
/// [`crate::ipc::MAX_LINE_BYTES`].
pub const MAX_BYTES: usize = 150 * 1024;

/// The address of the photo with this hash.
pub fn address(hash: &[u8; HASH_BYTES]) -> String {
    use std::fmt::Write as _;
    let mut address = String::with_capacity(PREFIX.len() + HASH_CHARS);
    address.push_str(PREFIX);
    for byte in hash {
        let _ = write!(address, "{byte:02x}");
    }
    address
}

/// The hash in the address of a photo, or `None` when it is anything else. It has
/// [`HASH_CHARS`] characters of `0-9a-f` and nothing more, so it is safe as a file name.
pub fn hash_of(address: &str) -> Option<&str> {
    let hash = address.strip_prefix(PREFIX)?;
    let hex = |b: u8| matches!(b, b'0'..=b'9' | b'a'..=b'f');
    (hash.len() == HASH_CHARS && hash.bytes().all(hex)).then_some(hash)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_gives_its_hash_back() {
        let address = address(&[0x0a; HASH_BYTES]);
        assert_eq!(address, format!("contact-photo:{}", "0a".repeat(16)));
        assert_eq!(hash_of(&address), Some("0a".repeat(16).as_str()));
    }

    #[test]
    fn nothing_else_is_a_hash() {
        let good = "0a".repeat(16);
        for bad in [
            String::new(),
            PREFIX.into(),
            good.clone(),
            format!("{PREFIX}{good}0"),
            format!("{PREFIX}{}", &good[1..]),
            format!("{PREFIX}{}", good.to_uppercase()),
            format!("{PREFIX}{}/", &good[1..]),
            format!("{PREFIX}{}", "../".repeat(11)),
            format!("{PREFIX}../{}", &good[3..]),
            format!("{PREFIX}{}", "é".repeat(16)),
            format!(" {PREFIX}{good}"),
            format!("https://i.scdn.co/{PREFIX}{good}"),
        ] {
            assert_eq!(hash_of(&bad), None, "{bad}");
        }
    }

    #[test]
    fn the_largest_photo_fits_in_a_line() {
        assert!(MAX_BYTES.div_ceil(3) * 4 + 1024 < crate::ipc::MAX_LINE_BYTES);
    }
}
