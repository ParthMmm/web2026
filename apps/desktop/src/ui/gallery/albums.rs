//! The owner's albums: the sidebar lists each with its count and how far the server has it, and
//! opens one to show its photos in album order. The "New album" field makes one from the
//! selected photos; the Album menu and the tile menu add the selection to an album, take it out,
//! and move a photo, and a tile dragged in an album's grid moves there. With a library open, a
//! change shows when the catalog has it (`Event::AlbumsChanged`); the demo library changes its
//! albums in memory.

use super::{Destination, Gallery, MenuState};
use crate::{
    AlbumEdit, Edit, PhotoId,
    albums::{
        AlbumRecord, AlbumSync, album_key, append_photos, clean_album_title, move_photo,
        move_photo_to,
    },
};
use rune::{MenuItem, TextEdit};
use std::collections::HashSet;

/// The albums the sidebar lists, by title without case, and the "New album" field.
#[derive(Default)]
pub(in crate::ui) struct Albums {
    pub(in crate::ui) records: Vec<AlbumRecord>,
    pub(in crate::ui) new_title: TextEdit,
    /// The tile being dragged in an album's grid, and how far it moved.
    pub(in crate::ui) dragging: Option<(PhotoId, f32, f32)>,
}

/// An album as the sidebar and the title bar name it. Two names are equal when their IDs are,
/// so a rename keeps the album open.
#[derive(Clone, Debug, Eq)]
pub(in crate::ui) struct AlbumName {
    pub(in crate::ui) id: i64,
    pub(in crate::ui) title: String,
}

impl PartialEq for AlbumName {
    fn eq(&self, other: &Self) -> bool {
        self.id == other.id
    }
}

impl From<&AlbumRecord> for AlbumName {
    fn from(album: &AlbumRecord) -> Self {
        Self {
            id: album.id,
            title: album.title.clone(),
        }
    }
}

impl Gallery {
    /// Albums whose last sync stopped, with the reason.
    pub(in crate::ui) fn failed_albums(&self) -> impl Iterator<Item = (&AlbumRecord, &str)> {
        self.albums
            .records
            .iter()
            .filter_map(|album| match &album.sync {
                AlbumSync::Failed { reason } => Some((album, reason.as_str())),
                _ => None,
            })
    }

    pub(in crate::ui) fn album(&self, id: i64) -> Option<&AlbumRecord> {
        self.albums.records.iter().find(|album| album.id == id)
    }

    /// The album the grid shows, if it shows one.
    pub(in crate::ui) fn open_album(&self) -> Option<&AlbumRecord> {
        match &self.destination {
            Destination::Album(name) => self.album(name.id),
            _ => None,
        }
    }

    /// Makes the album the field names from the selected photos, or adds them to the album
    /// that has the title, and empties the field. A blank or too long title stays in the field.
    pub(in crate::ui) fn create_typed_album(&mut self) {
        let Some(title) = clean_album_title(&self.albums.new_title.text) else {
            return;
        };
        self.albums.new_title = TextEdit::default();
        let photos = self.selected_ids();
        if let Some(library) = self.backend.library() {
            library.create_album(title, photos);
            return;
        }
        let key = album_key(&title);
        let id = match self
            .albums
            .records
            .iter()
            .find(|album| album_key(&album.title) == key)
        {
            Some(album) => album.id,
            None => {
                let id = self.albums.records.iter().map(|album| album.id).max();
                let id = id.unwrap_or(0) + 1;
                self.albums.records.push(AlbumRecord {
                    id,
                    title,
                    photos: Vec::new(),
                    sync: AlbumSync::Waiting,
                });
                self.albums
                    .records
                    .sort_by_key(|album| album_key(&album.title));
                id
            }
        };
        self.change_album(id, |order| append_photos(order, photos));
    }

    /// Puts each selected photo the album lacks last.
    pub(in crate::ui) fn add_selected_to_album(&mut self, album: i64) {
        let photos = self.selected_ids();
        if photos.is_empty() {
            return;
        }
        if let Some(library) = self.backend.library() {
            library.add_to_album(album, photos);
            return;
        }
        self.change_album(album, |order| append_photos(order, photos));
    }

    /// Takes the selected photos out of the open album.
    pub(in crate::ui) fn remove_selected_from_album(&mut self) {
        let Some(album) = self.open_album().map(|album| album.id) else {
            return;
        };
        let photos = self.selected_ids();
        if let Some(library) = self.backend.library() {
            library.remove_from_album(album, photos);
            return;
        }
        self.change_album(album, |order| order.retain(|id| !photos.contains(id)));
    }

    /// Move Up and Move Down: the focused photo `delta` places in the open album. Asking again
    /// for a move that failed takes its failure out of the status bar.
    pub(in crate::ui) fn move_focus_in_album(&mut self, delta: isize) {
        let (Some(album), Some(photo)) = (
            self.open_album().map(|album| album.id),
            self.focus().cloned(),
        ) else {
            return;
        };
        if let Some(library) = self.backend.library() {
            let edit = Edit::Album(AlbumEdit::Move {
                album,
                photo: photo.clone(),
                delta,
            });
            if let Some(at) = self.unsaved.iter().position(|unsaved| unsaved.edit == edit) {
                self.unsaved.remove(at);
            }
            library.move_in_album(album, photo, delta);
            return;
        }
        self.change_album(album, |order| move_photo(order, &photo, delta));
    }

    /// Follows a tile dragged in the open album's grid. A drop moves the photo to the place
    /// under the pointer; Escape puts it back.
    pub(in crate::ui) fn drag_tile(&mut self, photo: &PhotoId, drag: &rune::Drag) {
        match drag.phase {
            rune::Phase::Down => self.albums.dragging = None,
            rune::Phase::Move => self.albums.dragging = Some((photo.clone(), drag.dx, drag.dy)),
            rune::Phase::Up => {
                self.albums.dragging = None;
                if !drag.cancelled() {
                    self.drop_tile(photo, drag.dx, drag.dy);
                }
            }
        }
    }

    fn drop_tile(&mut self, photo: &PhotoId, dx: f32, dy: f32) {
        let Some(album) = self.open_album().map(|album| album.id) else {
            return;
        };
        let Some(from) = self.shown_position(photo) else {
            return;
        };
        let layout = self.layout();
        let columns = layout.columns.max(1) as f32;
        let rows = (dy / layout.row_height()).round();
        let steps = (dx / (layout.tile_width + super::GRID_GAP)).round();
        let target = from as f32 + rows * columns + steps;
        let last = self.shown_len().saturating_sub(1) as f32;
        let index = target.clamp(0.0, last) as usize;
        if index == from {
            return;
        }
        if let Some(library) = self.backend.library() {
            library.move_in_album_to(album, photo.clone(), index);
            return;
        }
        self.change_album(album, |order| move_photo_to(order, photo, index));
    }

    /// The library's albums now: the sidebar, the open album's title and its grid follow. An
    /// open album that was deleted gives way to every photo.
    pub(super) fn albums_changed(&mut self, albums: Vec<AlbumRecord>) {
        self.albums.records = albums;
        if let Destination::Album(name) = &self.destination {
            match self.album(name.id).map(AlbumName::from) {
                Some(name) => self.destination = Destination::Album(name),
                None => {
                    self.open_destination(Destination::All);
                    return;
                }
            }
        }
        self.refilter();
    }

    /// Changes a demo album's photos in memory.
    fn change_album(&mut self, album: i64, change: impl FnOnce(&mut Vec<PhotoId>)) {
        let mut albums = std::mem::take(&mut self.albums.records);
        if let Some(record) = albums.iter_mut().find(|record| record.id == album) {
            change(&mut record.photos);
        }
        self.albums_changed(albums);
    }
}

/// The Album menu lists Add to for this many albums at most, as each item's action is a plain
/// function; the tile menu lists every album.
const MENU_ALBUMS: usize = 12;

fn add_to<const SLOT: usize>(gallery: &mut Gallery, _: &mut rune::Tx) {
    if let Some(album) = gallery.albums.records.get(SLOT).map(|album| album.id) {
        gallery.add_selected_to_album(album);
    }
}

const ADD_TO: [fn(&mut Gallery, &mut rune::Tx); MENU_ALBUMS] = [
    add_to::<0>,
    add_to::<1>,
    add_to::<2>,
    add_to::<3>,
    add_to::<4>,
    add_to::<5>,
    add_to::<6>,
    add_to::<7>,
    add_to::<8>,
    add_to::<9>,
    add_to::<10>,
    add_to::<11>,
];

impl Gallery {
    /// Add to's titles for the menu bar, and whether each has a selected photo to add.
    pub(super) fn album_menu_state(&self) -> Vec<(String, bool)> {
        // `poll` asks before every frame: one pass over each album and the selection.
        self.albums
            .records
            .iter()
            .take(MENU_ALBUMS)
            .map(|album| {
                let members: HashSet<&PhotoId> = album.photos.iter().collect();
                let adds = self
                    .selected_photos()
                    .any(|photo| !members.contains(&photo.record.id));
                (album.title.clone(), adds)
            })
            .collect()
    }
}

/// The Album menu: Add to for each album, then, in an album's grid, Remove from it and the
/// focused photo's moves.
pub(in crate::ui) fn album_menu(state: &MenuState) -> Vec<MenuItem<Gallery>> {
    let shortcut = |chord: &str| chord.parse().expect("menu shortcut parses");
    let mut items: Vec<MenuItem<Gallery>> = state
        .albums
        .iter()
        .zip(ADD_TO)
        .enumerate()
        .map(|(slot, ((title, adds), action))| {
            MenuItem::new(format!("Add to {title}"), action)
                .id(format!("add-to-album-{slot}"))
                .enabled(*adds)
                .menu("Album")
        })
        .collect();
    let Some(title) = &state.album else {
        return items;
    };
    if !items.is_empty() {
        items.push(MenuItem::separator().menu("Album"));
    }
    items.extend([
        MenuItem::new(
            format!("Remove from {title}"),
            |gallery: &mut Gallery, _| {
                gallery.remove_selected_from_album();
            },
        )
        .id("remove-from-album")
        .menu("Album"),
        MenuItem::new("Move Up", |gallery: &mut Gallery, _| {
            gallery.move_focus_in_album(-1);
        })
        .id("move-up-in-album")
        .menu("Album")
        .key_equivalent(shortcut("alt+cmd+up")),
        MenuItem::new("Move Down", |gallery: &mut Gallery, _| {
            gallery.move_focus_in_album(1);
        })
        .id("move-down-in-album")
        .menu("Album")
        .key_equivalent(shortcut("alt+cmd+down")),
    ]);
    items
}
