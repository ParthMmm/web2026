use photo_upload_client::{
    Album, AlbumList, AlbumPhotos, ApiError, BeginRequest, CAPTION_LIMIT, DETAIL_TEXT_LIMIT,
    Exposure, GalleryIndex, GalleryPage, PhotoDetails, PhotoPage, PhotoTags, PhotoView,
    TITLE_LIMIT, Tag, TagList,
};
use serde_json::{Value, from_value, json, to_value};

fn fixtures() -> Value {
    serde_json::from_str(include_str!("../../fixtures/contract.json")).unwrap()
}

#[test]
fn shared_views_and_requests_round_trip() {
    let fixtures = fixtures();
    for value in fixtures["views"].as_array().unwrap() {
        let view: PhotoView = from_value(value.clone()).unwrap();
        assert_eq!(to_value(view).unwrap(), *value);
    }
    let begin: BeginRequest = from_value(fixtures["begin"].clone()).unwrap();
    assert_eq!(to_value(begin).unwrap(), fixtures["begin"]);
    let publish: PhotoDetails = from_value(fixtures["publish"].clone()).unwrap();
    assert_eq!(to_value(publish).unwrap(), fixtures["publish"]);
    let page: PhotoPage = from_value(fixtures["page"].clone()).unwrap();
    assert_eq!(to_value(page).unwrap(), fixtures["page"]);
    let tags = &fixtures["tags"];
    let tag: Tag = from_value(tags["tag"].clone()).unwrap();
    assert_eq!(to_value(tag).unwrap(), tags["tag"]);
    let list: TagList = from_value(tags["list"].clone()).unwrap();
    assert_eq!(to_value(list).unwrap(), tags["list"]);
    let photo: PhotoTags = from_value(tags["photo"].clone()).unwrap();
    assert_eq!(to_value(photo).unwrap(), tags["photo"]);
    let albums = &fixtures["albums"];
    let album: Album = from_value(albums["album"].clone()).unwrap();
    assert_eq!(to_value(album).unwrap(), albums["album"]);
    let list: AlbumList = from_value(albums["list"].clone()).unwrap();
    assert_eq!(to_value(list).unwrap(), albums["list"]);
    let photos: AlbumPhotos = from_value(albums["photos"].clone()).unwrap();
    assert_eq!(to_value(photos).unwrap(), albums["photos"]);
}

#[test]
fn shared_gallery_index_and_page_round_trip() {
    let gallery: Value =
        serde_json::from_str(include_str!("../../fixtures/gallery-v2.json")).unwrap();
    let index: GalleryIndex = from_value(gallery["index"].clone()).unwrap();
    assert_eq!(index.version, 2);
    assert_eq!(index.lists.all.pages.len(), 1);
    assert!(index.lists.other.contains_key("tags/1"));
    assert!(index.lists.other.contains_key("albums/2"));
    assert_eq!(to_value(index).unwrap(), gallery["index"]);
    let page: GalleryPage = from_value(gallery["page"].clone()).unwrap();
    assert_eq!(to_value(page).unwrap(), gallery["page"]);
}

#[test]
fn installed_clients_read_an_index_with_lists_they_do_not_know() {
    let gallery: Value =
        serde_json::from_str(include_str!("../../fixtures/gallery-v2.json")).unwrap();
    let mut index = gallery["index"].clone();
    index["lists"]["tags"] = json!({"film": gallery["index"]["lists"]["all"].clone()});
    let read: GalleryIndex = from_value(index).unwrap();
    assert_eq!(read.lists.all.photo_count, 2);
}

#[test]
fn empty_details_send_an_empty_object() {
    assert_eq!(to_value(PhotoDetails::default()).unwrap(), json!({}));
}

#[test]
fn shooting_details_read_whole_numbers_and_skip_keys_outside_the_allowlist() {
    let details: PhotoDetails = from_value(json!({
        "exposure": {"denominator": 1, "numerator": 30},
        "fNumber": 8,
        "focalLengthMm": 85,
        "gps": {"latitude": 1.0},
        "iso": 3200
    }))
    .unwrap();
    assert_eq!(
        details,
        PhotoDetails {
            exposure: Some(Exposure {
                denominator: 1,
                numerator: 30
            }),
            f_number: Some(8.0),
            focal_length_mm: Some(85.0),
            iso: Some(3200),
            ..PhotoDetails::default()
        }
    );
    assert!(to_value(&details).unwrap().get("gps").is_none());
}

#[test]
fn shared_error_bodies_round_trip() {
    for fixture in fixtures()["errors"].as_array().unwrap() {
        let error: ApiError = from_value(fixture["body"].clone()).unwrap();
        assert_eq!(to_value(error).unwrap(), fixture["body"]);
    }
}

#[test]
fn installed_clients_accept_new_fields_and_reject_unknown_tags() {
    let mut view = fixtures()["views"][2].clone();
    view["publishedAt"] = json!("ignored by installed client");
    assert!(matches!(
        from_value::<PhotoView>(view).unwrap(),
        PhotoView::Draft { .. }
    ));
    assert!(from_value::<PhotoView>(json!({"_tag":"Archived"})).is_err());
}

#[test]
fn the_client_limits_match_the_api_schema() {
    let openapi: Value = serde_json::from_str(include_str!("../../openapi.json")).unwrap();
    let publish = &openapi["paths"]["/v1/photos/{photoId}/publish"]["post"]["requestBody"]["content"]
        ["application/json"]["schema"]["properties"];
    let limit = |key: &str| publish[key]["maxLength"].as_u64().unwrap();
    assert_eq!(limit("title"), TITLE_LIMIT as u64);
    assert_eq!(limit("caption"), CAPTION_LIMIT as u64);
    assert_eq!(limit("camera"), DETAIL_TEXT_LIMIT as u64);
    assert_eq!(limit("lens"), DETAIL_TEXT_LIMIT as u64);
}

#[test]
fn empty_title_and_caption_send_no_key() {
    let details = PhotoDetails {
        caption: None,
        title: None,
        alt: Some("Fog".into()),
        ..PhotoDetails::default()
    };
    assert_eq!(to_value(details).unwrap(), json!({"alt": "Fog"}));
}
