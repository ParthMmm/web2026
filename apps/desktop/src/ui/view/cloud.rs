//! A photo's place in the cloud: the inspector's section with its action (Upload, Cancel,
//! Publish, Unpublish or Retry), whether the public can see it, and its title, description and
//! caption; and the mark a grid tile carries. Each state has its own icon and words, so no state is told by colour
//! alone.

use super::super::{
    format,
    gallery::{Field, Gallery, GalleryPhoto, failure_of},
    icons,
    look::Look,
};
use crate::{
    api::Connection,
    cloud::{CloudState, CloudStep, ObjectKind},
};
use rune::{Color, El, Icon, TextEdit, TextStyle, col, icon, row, text};
use rune_kit::{Button, ButtonVariant, ControlSize, Progress, TextArea, TextInput};

const MARK_SIZE: f32 = 20.0;
const MARK_INSET: f32 = 6.0;

fn state_icon(state: &CloudState) -> &'static Icon {
    match state {
        CloudState::Local => &icons::CLOUD_OFF,
        CloudState::Queued | CloudState::Publishing { .. } | CloudState::Unpublishing { .. } => {
            &icons::CLOCK
        }
        CloudState::Uploading { .. } => &icons::CLOUD_UPLOAD,
        CloudState::Draft { .. } => &icons::CLOUD_CHECK,
        CloudState::Published { .. } => &icons::GLOBE,
        CloudState::Failed { .. } => &icons::ALERT,
    }
}

fn state_color(state: &CloudState, look: &Look) -> Color {
    match state {
        CloudState::Failed { .. } => look.warning,
        CloudState::Published { .. } => look.fg,
        _ => look.muted,
    }
}

/// The mark in a tile's top-right corner. A photo only in the library carries none. A published
/// photo's globe differs in shape from a draft's cloud, and the label names each state.
pub(super) fn tile_mark(photo: &GalleryPhoto, look: &Look, tile_width: f32) -> Option<El> {
    let state = &photo.record.cloud;
    if *state == CloudState::Local {
        return None;
    }
    let color = if matches!(state, CloudState::Failed { .. }) {
        look.warning
    } else {
        Color::WHITE.mix(Color::BLACK, 0.07)
    };
    Some(
        row()
            .key("cloud-mark")
            .role("img")
            .label(format::cloud_state(state))
            .absolute(tile_width - MARK_SIZE - MARK_INSET, MARK_INSET)
            .size(MARK_SIZE, MARK_SIZE)
            .center()
            .radius(5.0)
            .fill(Color::BLACK.mix(Color::WHITE, 0.04).alpha(0.62))
            .inert()
            .child(icon(state_icon(state), 12.0).color(color)),
    )
}

/// The one action the inspector offers for a state.
struct Action {
    label: &'static str,
    key: &'static str,
    help: &'static str,
    icon: &'static Icon,
    press: fn(&mut Gallery),
    /// Off while the photo API is not connected. A cancel makes no call.
    calls: bool,
}

fn action(state: &CloudState) -> Option<Action> {
    let retry = |key, help| Action {
        label: "Retry",
        key,
        help,
        icon: &icons::CLOUD_UPLOAD,
        press: Gallery::retry_selected,
        calls: true,
    };
    Some(match state {
        CloudState::Local => Action {
            label: "Upload",
            key: "upload-photo",
            help: "Upload as a private draft (⌘U)",
            icon: &icons::CLOUD_UPLOAD,
            press: Gallery::upload_selected,
            calls: true,
        },
        CloudState::Queued | CloudState::Uploading { .. } => Action {
            label: "Cancel",
            key: "cancel-upload",
            help: "Stop the upload and keep the photo only in this library",
            icon: &icons::X,
            press: Gallery::cancel_selected,
            calls: false,
        },
        CloudState::Draft { .. } => Action {
            label: "Publish",
            key: "publish-photo",
            help: "Add it to the public gallery (⌘P)",
            icon: &icons::GLOBE,
            press: Gallery::publish_selected,
            calls: true,
        },
        CloudState::Published { .. } => Action {
            label: "Unpublish",
            key: "unpublish-photo",
            help: "Take it out of the public gallery (⇧⌘P)",
            icon: &icons::CLOUD_CHECK,
            press: Gallery::unpublish_selected,
            calls: true,
        },
        CloudState::Failed { .. } => match state.retry()? {
            CloudStep::Upload => retry("retry-upload", "Try the upload again (⌘U)"),
            CloudStep::Publish => retry("retry-publish", "Try publishing again (⌘P)"),
            CloudStep::Unpublish => retry("retry-unpublish", "Try unpublishing again (⇧⌘P)"),
        },
        _ => return None,
    })
}

/// One cloud action on several photos: how many it would send, and its button.
struct SelectionAction {
    count: usize,
    singular: &'static str,
    plural: &'static str,
    label: &'static str,
    key: &'static str,
    help: &'static str,
    icon: &'static Icon,
    press: fn(&mut Gallery),
    /// Off while the photo API is not connected. A cancel makes no call.
    calls: bool,
}

/// The cloud actions for several selected photos: each step any of them can take, with how
/// many it sends. A photo that can't take a step is skipped.
pub(super) fn selection_actions(s: &Gallery, look: &Look) -> El {
    let actions = [
        SelectionAction {
            count: s.selected_for(CloudStep::Upload),
            singular: "photo to upload",
            plural: "photos to upload",
            label: "Upload",
            key: "upload-selected",
            help: "Upload as private drafts (⌘U)",
            icon: &icons::CLOUD_UPLOAD,
            press: Gallery::upload_selected,
            calls: true,
        },
        SelectionAction {
            count: s.selected_for(CloudStep::Publish),
            singular: "draft to publish",
            plural: "drafts to publish",
            label: "Publish",
            key: "publish-selected",
            help: "Add them to the public gallery (⌘P)",
            icon: &icons::GLOBE,
            press: Gallery::publish_selected,
            calls: true,
        },
        SelectionAction {
            count: s.selected_for(CloudStep::Unpublish),
            singular: "photo to unpublish",
            plural: "photos to unpublish",
            label: "Unpublish",
            key: "unpublish-selected",
            help: "Take them out of the public gallery (⇧⌘P)",
            icon: &icons::CLOUD_CHECK,
            press: Gallery::unpublish_selected,
            calls: true,
        },
        SelectionAction {
            count: s.selected_retries(),
            singular: "photo to retry",
            plural: "photos to retry",
            label: "Retry",
            key: "retry-selected",
            help: "Try each stopped step again",
            icon: &icons::CLOUD_UPLOAD,
            press: Gallery::retry_selected,
            calls: true,
        },
        SelectionAction {
            count: s.selected_uploads(),
            singular: "upload to cancel",
            plural: "uploads to cancel",
            label: "Cancel",
            key: "cancel-selected",
            help: "Stop the uploads and keep the photos only in this library",
            icon: &icons::X,
            press: Gallery::cancel_selected,
            calls: false,
        },
    ];
    let connected = s.is_connected();
    let rows: Vec<El> = actions
        .into_iter()
        .filter(|action| action.count > 0)
        .map(|action| {
            let press = action.press;
            row()
                .w_full()
                .gap(8.0)
                .center_y()
                .child(
                    text(format::count(action.count, action.singular, action.plural))
                        .font(look.ty.ui)
                        .color(look.fg)
                        .truncate()
                        .grow(1.0),
                )
                .child(
                    Button::new(action.label)
                        .icon(action.icon)
                        .control_size(ControlSize::Small)
                        .disabled(action.calls && !connected)
                        .help(action.help)
                        .on_press(move |s: &mut Gallery| press(s))
                        .build(look)
                        .key(action.key),
                )
        })
        .collect();
    let none = rows.is_empty().then(|| {
        text("No cloud step can start for these photos now.")
            .font(look.ty.small)
            .color(look.muted)
            .wrap()
    });
    let not_connected = match &s.cloud.connection {
        Connection::NotConnected { reason } if !rows.is_empty() => Some(
            text(format!("Not connected to the photo API. {reason}."))
                .key("not-connected")
                .font(look.ty.small)
                .color(look.faint)
                .wrap(),
        ),
        _ => None,
    };
    col()
        .key("cloud")
        .w_full()
        .gap(8.0)
        .padding(10.0)
        .radius(look.radius.lg)
        .border(1.0, look.rule)
        .children(rows)
        .children(none)
        .children(not_connected)
}

/// Who can see the photo, in words, while the cloud holds it.
fn audience(state: &CloudState) -> Option<&'static str> {
    Some(match state {
        CloudState::Draft { .. } => "Private. Only you can see it.",
        CloudState::Publishing { .. } => "Adding it to the public gallery.",
        CloudState::Published { .. } => "Public. Anyone can see it in the gallery.",
        CloudState::Unpublishing { .. } => {
            "Taking it out of the public gallery. Visitors may see it until this finishes."
        }
        CloudState::Failed {
            step: CloudStep::Unpublish,
            ..
        } => "It may still be public.",
        _ => return None,
    })
}

/// The selected photo's cloud state, what to do about it, who can see it, its description,
/// and why something can't happen yet.
pub(super) fn cloud_section(s: &Gallery, photo: &GalleryPhoto, look: &Look) -> El {
    let state = &photo.record.cloud;
    let connected = s.is_connected();
    let heading = row()
        .key("cloud-state")
        .w_full()
        .gap(8.0)
        .center_y()
        .child(icon(state_icon(state), 14.0).color(state_color(state, look)))
        .child(
            text(format::cloud_state(state))
                .font(look.ty.ui_medium)
                .color(look.fg)
                .truncate()
                .grow(1.0),
        )
        .children(action(state).map(|action| {
            let press = action.press;
            Button::new(action.label)
                .icon(action.icon)
                .control_size(ControlSize::Small)
                .disabled(action.calls && !connected)
                .help(action.help)
                .on_press(move |s: &mut Gallery| press(s))
                .build(look)
                .key(action.key)
        }));
    let audience = audience(state).map(|words| {
        text(words)
            .key("public-state")
            .font(look.ty.small)
            .color(look.muted)
            .wrap()
    });
    let progress = match state {
        CloudState::Uploading { missing, .. } => {
            #[allow(clippy::cast_precision_loss)]
            let value =
                (ObjectKind::ALL.len() - missing.len()) as f32 / ObjectKind::ALL.len() as f32;
            Some(Progress::new(Some(value)))
        }
        CloudState::Queued | CloudState::Publishing { .. } | CloudState::Unpublishing { .. } => {
            Some(Progress::new(None))
        }
        _ => None,
    }
    .map(|progress| {
        progress
            .build(&progress_kit(look))
            .key("photo-cloud-progress")
    });
    let failure = failure_of(state).map(|(failure, _)| {
        text(failure.message())
            .key("cloud-failure")
            .role("alert")
            .font(look.ty.small)
            .color(look.muted)
            .wrap()
    });
    let waiting = state.is_busy()
        || CloudStep::ALL
            .into_iter()
            .any(|step| state.start(step).is_some());
    let not_connected = match &s.cloud.connection {
        Connection::NotConnected { reason } if waiting => Some(
            text(format!("Not connected to the photo API. {reason}."))
                .key("not-connected")
                .font(look.ty.small)
                .color(look.faint)
                .wrap(),
        ),
        _ => None,
    };
    col()
        .key("cloud")
        .w_full()
        .gap(6.0)
        .padding(10.0)
        .radius(look.radius.lg)
        .border(1.0, look.rule)
        .child(heading)
        .children(audience)
        .children(progress)
        .children(failure)
        .children(not_connected)
        .child(words(s, photo, look))
}

/// The words a visitor reads with the photo: a title, the description their screen reader
/// says, and a caption. Each field shows how much of its limit it uses; one Save keeps all
/// three while any differs from what is kept.
fn words(s: &Gallery, photo: &GalleryPhoto, look: &Look) -> El {
    let fields: Vec<(Field, TextEdit)> = Field::ALL
        .into_iter()
        .map(|field| (field, s.words_edit(photo, field)))
        .collect();
    let too_long = fields
        .iter()
        .any(|(field, edit)| field.length(&edit.text) > field.limit());
    let published = matches!(photo.record.cloud, CloudState::Published { .. });
    let save_help = if published {
        "Save, and publish again with the new words (⌘↩)"
    } else {
        "Save the title, description and caption (⌘↩)"
    };
    let save = s.words_changed(photo).then(|| {
        row().w_full().justify_end().child(
            Button::new("Save")
                .variant(ButtonVariant::Ghost)
                .control_size(ControlSize::Small)
                .disabled(too_long)
                .help(save_help)
                .on_press(|s: &mut Gallery| s.save_words())
                .build(look)
                .key("save-words"),
        )
    });
    col()
        .key("words-section")
        .w_full()
        .gap(8.0)
        .pt(6.0)
        .children(
            fields
                .into_iter()
                .map(|(field, edit)| word_field(field, &edit, look)),
        )
        .children(save)
}

/// One field: its name, how much of its limit it uses, the field, and a note when it is over.
fn word_field(field: Field, edit: &TextEdit, look: &Look) -> El {
    let (name, key, placeholder) = match field {
        Field::Title => ("Title", "photo-title", "Shown above the photo"),
        Field::Description => (
            "Description",
            "description",
            "What a visitor who can't see the photo should hear",
        ),
        Field::Caption => ("Caption", "photo-caption", "Shown below the photo"),
    };
    let length = field.length(&edit.text);
    let limit = field.limit();
    let too_long = length > limit;
    let header = row()
        .w_full()
        .center_y()
        .child(
            text(name)
                .font(look.ty.small_medium)
                .color(look.muted)
                .grow(1.0),
        )
        .child(
            text(format!("{length} / {limit}"))
                .key(format!("{key}-count"))
                .font(TextStyle {
                    features: "'tnum' 1",
                    ..look.ty.small
                })
                .color(if too_long { look.warning } else { look.faint }),
        );
    let input = match field {
        Field::Title => TextInput::new(edit)
            .label(name)
            .placeholder(placeholder)
            .width(None)
            .invalid(too_long)
            .on_edit(|s: &mut Gallery| s.words_mut(Field::Title))
            .on_submit(|s: &mut Gallery, _| s.save_words())
            .build(look),
        Field::Description | Field::Caption => {
            let (rows, most) = if field == Field::Caption {
                (3, 10)
            } else {
                (2, 6)
            };
            TextArea::new(edit)
                .label(name)
                .placeholder(placeholder)
                .width(None)
                .auto_grow(rows, most)
                .invalid(too_long)
                .on_edit(move |s: &mut Gallery| s.words_mut(field))
                .on_submit(|s: &mut Gallery, _| s.save_words())
                .build(look)
        }
    };
    let note = too_long.then(|| {
        text(format!(
            "The public gallery takes up to {limit} characters."
        ))
        .key(format!("{key}-too-long"))
        .role("alert")
        .font(look.ty.small)
        .color(look.muted)
        .wrap()
    });
    col()
        .w_full()
        .gap(4.0)
        .child(header)
        .child(input.key(key))
        .children(note)
}

/// The kit fills a progress bar with its active border; the design fills it with the accent.
pub(super) fn progress_kit(look: &Look) -> rune_kit::Kit {
    let mut kit = look.k.clone();
    kit.c.border_active = look.primary;
    kit
}
