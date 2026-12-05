//! The inspector's tags: one chip per tag with a button that takes it off, and a field that
//! adds the typed tag on Enter. Each remove button and the field take keyboard focus in turn.

use super::super::{
    gallery::{Gallery, GalleryPhoto},
    icons,
    look::Look,
};
use crate::{
    PhotoId,
    cloud::CloudState,
    single_line,
    tags::{TAG_LABEL_LIMIT, tag_key},
};
use rune::{El, col, row, text};
use rune_kit::{ControlSize, IconButton, IconButtonVariant, TextInput};

const CHIP_HEIGHT: f32 = 22.0;

pub(super) fn tags_section(s: &Gallery, photo: &GalleryPhoto, look: &Look) -> El {
    let record = &photo.record;
    let edit = s.tag_input(&record.id);
    let too_long = single_line(&edit.text).chars().count() > TAG_LABEL_LIMIT;
    let field = TextInput::new(&edit)
        .label("Add a tag")
        .placeholder("Add a tag")
        .width(None)
        .invalid(too_long)
        .leading_icon(&icons::TAG)
        .on_edit(|s: &mut Gallery| s.tag_input_mut())
        .on_submit(|s: &mut Gallery, _| s.add_typed_tag())
        .build(look)
        .key("tag-input");
    let published = matches!(record.cloud, CloudState::Published { .. });
    let chips = (!record.tags.is_empty()).then(|| {
        row()
            .key("tag-chips")
            .w_full()
            .flex_wrap()
            .gap(6.0)
            .children(
                record
                    .tags
                    .iter()
                    .map(|label| chip(look, &record.id, label, published)),
            )
    });
    let note = too_long.then(|| {
        text(format!("A tag takes up to {TAG_LABEL_LIMIT} characters."))
            .key("tag-too-long")
            .role("alert")
            .font(look.ty.small)
            .color(look.muted)
            .wrap()
    });
    col()
        .key("photo-tags")
        .w_full()
        .gap(8.0)
        .px(4.0)
        .child(text("Tags").font(look.ty.small_medium).color(look.muted))
        .children(chips)
        .child(field)
        .children(note)
}

/// One tag, with a button that takes it off the photo.
fn chip(look: &Look, id: &PhotoId, label: &str, published: bool) -> El {
    let help = if published {
        format!("Remove {label}, and publish again without it")
    } else {
        format!("Remove {label}")
    };
    let (id, owned) = (id.clone(), label.to_owned());
    row()
        .key(format!("tag-chip-{}", tag_key(label)))
        .h(CHIP_HEIGHT)
        .pl(8.0)
        .pr(2.0)
        .gap(2.0)
        .center_y()
        .radius(CHIP_HEIGHT / 2.0)
        .border(1.0, look.rule_strong)
        .child(text(label).font(look.ty.small).color(look.fg).truncate())
        .child(
            IconButton::new(&icons::X)
                .variant(IconButtonVariant::GhostMuted)
                .control_size(ControlSize::Mini)
                .label(format!("Remove {label}"))
                .help(help)
                .on_press(move |s: &mut Gallery| s.remove_tag(&id, &owned))
                .build(look)
                .key(format!("remove-tag-{}", tag_key(label))),
        )
}
