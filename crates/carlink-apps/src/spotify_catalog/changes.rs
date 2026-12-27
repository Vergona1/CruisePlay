//! Changes of playlists and of the list of playlists, and the pages they are read in.
//!
//! ASSUMED: these requests were never tried from here. What Spotify does not want comes back
//! as a refusal, and the control for it goes.

use carlink_core::time::unix_ms;
use librespot_core::{Error, Session, SpotifyId, SpotifyUri};
use librespot_protocol::playlist4_external::op::Kind;
use librespot_protocol::playlist4_external::{
    Add, ChangeInfo, CreateListReply, Delta, Item, ItemAttributes, ListAttributes,
    ListAttributesPartialState, ListChanges, Op, OpList, Rem, SelectedListContent, SourceInfo,
    UpdateListAttributes, source_info,
};
use protobuf::Message;
use reqwest::Method;

use super::MAX_LISTS;
use crate::spotify_pages::{ListChange, ListEntry};

/// Playlists asked for in one request.
const LISTS_PAGE: usize = 200;
/// Lines of one playlist. Spotify allows no more.
const MAX_LINES: usize = 11_000;

fn now_ms() -> i64 {
    i64::try_from(unix_ms()).unwrap_or(i64::MAX)
}

pub(super) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || !text.is_ascii() || !text.len().is_multiple_of(2) {
        return None;
    }
    let pairs = (0..text.len()).step_by(2);
    pairs
        .map(|at| u8::from_str_radix(&text[at..at + 2], 16).ok())
        .collect()
}

/// The lines of a playlist.
pub(super) fn entries(found: &SelectedListContent) -> Vec<ListEntry> {
    let line = |item: &Item| ListEntry {
        uri: item.uri().into(),
        uid: Some(hex(item.attributes.item_id())).filter(|id| !id.is_empty()),
        added: item.attributes.timestamp(),
    };
    found.contents.items.iter().map(line).collect()
}

/// A playlist to its end; `false` when Spotify did not send all of it.
pub(super) async fn read(
    session: &Session,
    uri: &str,
) -> Result<(SelectedListContent, bool), Error> {
    let id = SpotifyId::try_from(&SpotifyUri::from_uri(uri)?)?;
    let answer = session.spclient().get_playlist(&id).await?;
    let mut found = SelectedListContent::parse_from_bytes(&answer)?;
    let length = usize::try_from(found.length()).unwrap_or(0);
    let path = format!("/playlist/v2/playlist/{}", id.to_base62()?);
    let mut all = std::mem::take(&mut found.contents.mut_or_insert_default().items);
    while all.len() < length.min(MAX_LINES) && !all.is_empty() {
        let path = format!("{path}?from={}&length={LISTS_PAGE}", all.len());
        let more = session.spclient().request(&Method::GET, &path, None, None);
        let Ok(more) = more.await else {
            break;
        };
        let mut more = SelectedListContent::parse_from_bytes(&more)?;
        let at = more.contents.pos();
        // The same part again: Spotify does not give parts of it.
        if more.contents.items.is_empty() || usize::try_from(at).ok() != Some(all.len()) {
            break;
        }
        all.append(&mut more.contents.mut_or_insert_default().items);
    }
    let whole = all.len() >= length;
    found.contents.mut_or_insert_default().items = all;
    Ok((found, whole))
}

/// The list of playlists, part by part; `false` when it is not all of it.
pub(super) async fn library(session: &Session) -> Result<(Vec<SelectedListContent>, bool), Error> {
    let mut parts = Vec::new();
    let mut read = 0;
    loop {
        let answer = session.spclient().get_rootlist(read, Some(LISTS_PAGE));
        let answer = match answer.await {
            Ok(answer) => answer,
            Err(e) if parts.is_empty() => return Err(e),
            Err(_) => return Ok((parts, false)),
        };
        let part = SelectedListContent::parse_from_bytes(&answer)?;
        let (items, length) = (part.contents.items.len(), part.length());
        read += items;
        let again = usize::try_from(part.contents.pos()).ok() != Some(read - items);
        if again && !parts.is_empty() {
            return Ok((parts, false));
        }
        parts.push(part);
        let over = usize::try_from(length).is_ok_and(|length| read >= length);
        if over || items == 0 || read >= MAX_LISTS {
            return Ok((parts, over));
        }
    }
}

fn item(uri: &str) -> Item {
    let mut item = Item::new();
    item.set_uri(uri.into());
    item
}

fn added(uri: &str) -> Item {
    let mut item = item(uri);
    let mut about = ItemAttributes::new();
    about.set_timestamp(now_ms());
    item.attributes = Some(about).into();
    item
}

fn add(items: Vec<Item>, last: bool) -> Op {
    let mut add = Add::new();
    add.items = items;
    if last {
        add.set_add_last(true);
    } else {
        add.set_add_first(true);
    }
    let mut op = Op::new();
    op.set_kind(Kind::ADD);
    op.add = Some(add).into();
    op
}

fn remove(rem: Rem) -> Op {
    let mut op = Op::new();
    op.set_kind(Kind::REM);
    op.rem = Some(rem).into();
    op
}

/// Goes by what the line is, not by its place.
fn remove_item(item: Item) -> Op {
    let mut rem = Rem::new();
    rem.items.push(item);
    rem.set_items_as_key(true);
    remove(rem)
}

fn changes(who: &str, revision: Option<Vec<u8>>, op: Op) -> Result<Vec<u8>, Error> {
    let mut source = SourceInfo::new();
    source.set_client(source_info::Client::CLIENT);
    let mut info = ChangeInfo::new();
    info.set_user(who.into());
    info.set_timestamp(now_ms());
    info.source = Some(source).into();
    let mut delta = Delta::new();
    delta.ops.push(op);
    delta.info = Some(info).into();
    let mut changes = ListChanges::new();
    changes.base_revision = revision;
    changes.deltas.push(delta);
    // A request that librespot sends once more is the same change.
    changes.nonces.push(now_ms());
    Ok(changes.write_to_bytes()?)
}

async fn send(session: &Session, path: &str, body: &[u8]) -> Result<Vec<u8>, Error> {
    let sent = super::send_library(session, path, body);
    sent.await
}

/// Adds a playlist to the library or takes it out.
pub(super) async fn follow(session: &Session, uri: &str, on: bool) -> Result<(), Error> {
    let who = session.username();
    let op = if on {
        add(vec![added(uri)], false)
    } else {
        remove_item(item(uri))
    };
    let body = changes(&who, None, op)?;
    let path = format!("/playlist/v2/user/{who}/rootlist/changes");
    send(session, &path, &body).await.map(drop)
}

/// How a line goes: by its mark, or by its place when it has none.
fn removal(found: &SelectedListContent, uri: &str, uid: Option<&str>) -> Option<Op> {
    let items = &found.contents.items;
    let mark = uid.and_then(from_hex);
    let place = items.iter().position(|item| match &mark {
        Some(mark) => item.attributes.item_id() == mark.as_slice(),
        None => item.uri() == uri,
    })?;
    if let Some(mark) = mark {
        let mut line = item(items[place].uri());
        let mut about = ItemAttributes::new();
        about.set_item_id(mark);
        line.attributes = Some(about).into();
        return Some(remove_item(line));
    }
    let mut rem = Rem::new();
    rem.set_from_index(i32::try_from(place).ok()?);
    rem.set_length(1);
    Some(remove(rem))
}

/// What to send for a change; `None` when it is so already.
fn op_for(
    found: &SelectedListContent,
    whole: bool,
    change: &ListChange,
) -> Result<Option<Op>, Error> {
    match change {
        ListChange::Add(uris) => {
            let lines = uris.iter().map(|uri| added(uri)).collect();
            Ok(Some(add(lines, true)))
        }
        ListChange::Remove { uri, uid } => match removal(found, uri, uid.as_deref()) {
            // It may stand in the part that did not come.
            None if !whole => Err(Error::unavailable("only a part of the playlist came")),
            // Somebody else took it out already.
            op => Ok(op),
        },
    }
}

/// Changes a playlist of the owner.
pub(super) async fn change(session: &Session, uri: &str, change: &ListChange) -> Result<(), Error> {
    let (found, whole) = read(session, uri).await?;
    let Some(op) = op_for(&found, whole, change)? else {
        return Ok(());
    };
    let revision = found.revision().to_vec();
    let revision = Some(revision).filter(|revision| !revision.is_empty());
    let body = changes(&session.username(), revision, op)?;
    let id = uri.rsplit(':').next().unwrap_or_default();
    let path = format!("/playlist/v2/playlist/{id}/changes");
    send(session, &path, &body).await.map(drop)
}

/// Makes an empty playlist; returns its URI. It is in no library yet.
pub(super) async fn create(session: &Session, name: &str) -> Result<String, Error> {
    let answer = send(session, "/playlist/v2/playlist", &new_list(name)?).await?;
    let reply = CreateListReply::parse_from_bytes(&answer)?;
    Ok(reply.uri().to_string())
}

fn new_list(name: &str) -> Result<Vec<u8>, Error> {
    let mut about = ListAttributes::new();
    about.set_name(name.into());
    let mut state = ListAttributesPartialState::new();
    state.values = Some(about).into();
    let mut update = UpdateListAttributes::new();
    update.new_attributes = Some(state).into();
    let mut op = Op::new();
    op.set_kind(Kind::UPDATE_LIST_ATTRIBUTES);
    op.update_list_attributes = Some(update).into();
    let mut ops = OpList::new();
    ops.ops.push(op);
    Ok(ops.write_to_bytes()?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(uri: &str, id: &[u8]) -> Item {
        let mut line = added(uri);
        line.attributes
            .mut_or_insert_default()
            .set_item_id(id.into());
        line
    }

    #[test]
    fn a_line_is_added_and_removed() {
        let body = changes(
            "me",
            Some(vec![1]),
            add(vec![added("spotify:track:a")], true),
        );
        let sent = ListChanges::parse_from_bytes(&body.unwrap()).unwrap();
        assert_eq!((sent.base_revision(), sent.nonces.len()), (&[1][..], 1));
        let op = &sent.deltas[0].ops[0];
        assert!(op.kind() == Kind::ADD && op.add.add_last());
        assert!(op.add.items[0].attributes.timestamp() > 0);

        let mut found = SelectedListContent::new();
        found.contents.mut_or_insert_default().items = vec![
            line("spotify:track:a", &[1, 0xab]),
            line("spotify:track:b", &[2]),
            line("spotify:track:a", &[3]),
        ];
        let read = entries(&found);
        assert_eq!(read[0].uid.as_deref(), Some("01ab"));
        assert!(read[0].added > 0);
        // The second one of the two, not the first.
        let op = removal(&found, "spotify:track:a", Some("03")).unwrap();
        assert!(op.kind() == Kind::REM && op.rem.items_as_key());
        assert_eq!(op.rem.items[0].attributes.item_id(), [3]);
        let op = removal(&found, "spotify:track:b", None).unwrap();
        assert_eq!((op.rem.from_index(), op.rem.length()), (1, 1));
        assert!(removal(&found, "spotify:track:a", Some("09")).is_none());
    }

    #[test]
    fn a_line_that_did_not_come_is_not_taken_for_gone() {
        let mut found = SelectedListContent::new();
        found.contents.mut_or_insert_default().items = vec![line("spotify:track:a", &[1])];
        let remove = |uid: &str| ListChange::Remove {
            uri: "spotify:track:b".into(),
            uid: Some(uid.into()),
        };
        assert!(op_for(&found, true, &remove("02")).unwrap().is_none());
        assert!(op_for(&found, false, &remove("02")).is_err());
        assert!(op_for(&found, false, &remove("01")).unwrap().is_some());
    }

    #[test]
    fn a_new_list_has_a_name() {
        let sent = OpList::parse_from_bytes(&new_list("My playlist 1").unwrap()).unwrap();
        let about = &sent.ops[0].update_list_attributes.new_attributes.values;
        assert_eq!(about.name(), "My playlist 1");
    }

    #[test]
    fn marks_are_written_and_read() {
        assert_eq!(from_hex(&hex(&[0, 9, 0xff])), Some(vec![0, 9, 0xff]));
        for wrong in ["", "0", "zz", "\u{e4}"] {
            assert!(from_hex(wrong).is_none(), "{wrong}");
        }
    }
}
