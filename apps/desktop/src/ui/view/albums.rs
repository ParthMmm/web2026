//! The sidebar's albums: one row per album with its count and, while the photo API is
//! connected, a mark for an album the server doesn't have as the library does. The "New album"
//! field at the end makes one from the selected photos on Return.

use super::super::{
    format,
    gallery::{AlbumName, Destination, Gallery},
    icons,
    look::Look,
};
use crate::{
    albums::{ALBUM_TITLE_LIMIT, AlbumRecord, AlbumSync},
    single_line,
};
use rune::{El, icon, text};
use rune_kit::{
    TextInput,
    shell::{RowStatus, SidebarRow, SidebarSection},
};

const MARK_SIZE: f32 = 12.0;

pub(super) fn albums_section(s: &Gallery, look: &Look) -> SidebarSection {
    let edit = &s.albums.new_title;
    let too_long = single_line(&edit.text).chars().count() > ALBUM_TITLE_LIMIT;
    let field = TextInput::new(edit)
        .label("New album")
        .placeholder("New album")
        .width(None)
        .invalid(too_long)
        .leading_icon(&icons::PLUS)
        .on_edit(|s: &mut Gallery| &mut s.albums.new_title)
        .on_submit(|s: &mut Gallery, _| s.create_typed_album())
        .build(look)
        .key("new-album");
    let note = too_long.then(|| {
        text(format!(
            "An album title takes up to {ALBUM_TITLE_LIMIT} characters."
        ))
        .key("album-too-long")
        .role("alert")
        .font(look.ty.small)
        .color(look.muted)
        .wrap()
    });
    SidebarSection::new("Albums")
        .key("albums")
        .rows(
            s.albums
                .records
                .iter()
                .map(|album| album_row(s, look, album)),
        )
        .row(field)
        .rows(note)
}

/// A row that opens the album, with how many photos it holds and how far the server has it.
fn album_row(s: &Gallery, look: &Look, album: &AlbumRecord) -> El {
    let destination = Destination::Album(AlbumName::from(album));
    let mut row = SidebarRow::new(&album.title)
        .icon(&icons::ALBUM)
        .detail(format::number(album.photos.len()))
        .selected(s.destination == destination)
        .on_select(move |s: &mut Gallery, _| s.open_destination(destination.clone()));
    if let Some(mark) = s.is_connected().then(|| sync_mark(look, album)).flatten() {
        row = row.status(RowStatus::Other(mark));
    }
    row.build(look).key(format!("sidebar-album-{}", album.id))
}

/// A mark for an album the server doesn't have as the library does: waiting, syncing, or
/// stopped with the reason. A synced album shows none.
fn sync_mark(look: &Look, album: &AlbumRecord) -> Option<El> {
    let (glyph, color, label) = match &album.sync {
        AlbumSync::Synced => return None,
        AlbumSync::Waiting => (&icons::CLOCK, look.faint, "Waiting to sync".to_owned()),
        AlbumSync::Syncing => (&icons::SYNCING, look.muted, "Syncing".to_owned()),
        AlbumSync::Failed { reason } => (
            &icons::ALERT,
            look.warning,
            format!("Sync failed. {reason}"),
        ),
    };
    Some(
        icon(glyph, MARK_SIZE)
            .color(color)
            .role("img")
            .label(label.clone())
            .help(label)
            .key(format!("album-sync-{}", album.id)),
    )
}
