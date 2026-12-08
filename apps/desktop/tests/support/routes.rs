//! The fake photo API's wire: which route a request names, what the album routes do, the
//! views it answers with, and reading requests and writing responses.

use super::*;

/// What the Worker's album routes do. Titles match as tag labels do.
pub(super) fn album_call(state: &mut State, route: Route, path: &str, body: &[u8]) -> (u16, Value) {
    let request: Value = serde_json::from_slice(body).unwrap_or(Value::Null);
    let title = || {
        let title = request["title"].as_str().unwrap_or_default();
        title.split_whitespace().collect::<Vec<_>>().join(" ")
    };
    if route == Route::CreateAlbum {
        let title = title();
        let key = album_key(&title);
        let found = state.albums.iter().position(|album| {
            album
                .as_ref()
                .is_some_and(|album| album_key(&album.title) == key)
        });
        let index = found.unwrap_or_else(|| {
            state.albums.push(Some(Album {
                title,
                photos: Vec::new(),
            }));
            state.albums.len() - 1
        });
        return (200, album_view(state, index, false));
    }
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    let id: u64 = parts.get(2).and_then(|id| id.parse().ok()).unwrap_or(0);
    let index = (id as usize).wrapping_sub(1);
    if route == Route::DeleteAlbum {
        if let Some(album) = state.albums.get_mut(index) {
            *album = None;
        }
        return (204, Value::Null);
    }
    if state.albums.get(index).and_then(Option::as_ref).is_none() {
        return (404, json!({"_tag": "AlbumNotFound", "albumId": id}));
    }
    match route {
        Route::GetAlbum => {}
        Route::RenameAlbum => {
            let title = title();
            let key = album_key(&title);
            let taken = state.albums.iter().enumerate().find_map(|(other, album)| {
                album
                    .as_ref()
                    .filter(|album| other != index && album_key(&album.title) == key)
                    .map(|_| other as u64 + 1)
            });
            if let Some(taken) = taken {
                return (409, json!({"_tag": "AlbumTitleTaken", "albumId": taken}));
            }
            state.albums[index].as_mut().unwrap().title = title;
        }
        Route::AddAlbumPhoto => {
            let photo = request["photoId"].as_str().unwrap_or_default().to_owned();
            if !state.photos.contains_key(&photo) {
                return (404, json!({"_tag": "PhotoNotFound", "photoId": photo}));
            }
            let album = state.albums[index].as_mut().unwrap();
            if album.photos.contains(&photo) {
                return (
                    409,
                    json!({"_tag": "AlbumPhotoAlreadyMember", "albumId": id, "photoId": photo}),
                );
            }
            album.photos.push(photo);
        }
        Route::RemoveAlbumPhoto => {
            let photo = parts.get(4).copied().unwrap_or_default();
            state.albums[index]
                .as_mut()
                .unwrap()
                .photos
                .retain(|member| member != photo);
        }
        Route::OrderAlbum => {
            let order: Vec<String> =
                serde_json::from_value(request["photoIds"].clone()).unwrap_or_default();
            let album = state.albums[index].as_mut().unwrap();
            let mut sorted = order.clone();
            sorted.sort();
            sorted.dedup();
            let mut held = album.photos.clone();
            held.sort();
            if sorted.len() != order.len() || sorted != held {
                let missing: Vec<&String> = held.iter().filter(|id| !order.contains(id)).collect();
                let extra: Vec<&String> = order.iter().filter(|id| !held.contains(id)).collect();
                return (
                    422,
                    json!({"_tag": "AlbumOrderMismatch", "albumId": id, "duplicate": [], "extra": extra, "missing": missing}),
                );
            }
            album.photos = order;
        }
        _ => unreachable!("an album call"),
    }
    let photos = !matches!(route, Route::RenameAlbum);
    (200, album_view(state, index, photos))
}

/// An album as the API answers it: with its photos, or with their count.
pub(super) fn album_view(state: &State, index: usize, photos: bool) -> Value {
    let album = state.albums[index].as_ref().unwrap();
    let id = index as u64 + 1;
    if photos {
        json!({"id": id, "photoIds": album.photos, "title": album.title})
    } else {
        json!({"id": id, "photoCount": album.photos.len(), "title": album.title})
    }
}

/// The photo's tags as the API answers them.
pub(super) fn photo_tags_of(state: &State, id: &str) -> Vec<Value> {
    state
        .photo_tags
        .get(id)
        .into_iter()
        .flatten()
        .map(|tag| json!({"id": tag, "label": state.tags[usize::try_from(*tag).unwrap() - 1]}))
        .collect()
}

/// The photo identity in a path such as `/v1/photos/<id>/publish`.
pub(super) fn photo_id(path: &str) -> &str {
    let path = path.split('?').next().unwrap_or_default();
    path.split('/').nth(3).unwrap_or_default()
}

/// One page of `list`, in identity order, after `after`, at most `limit` long.
pub(super) fn list(photos: &HashMap<String, Photo>, path: &str) -> (u16, Value) {
    let query = path.split_once('?').map_or("", |(_, query)| query);
    let parameter = |name: &str| {
        query
            .split('&')
            .find_map(|pair| pair.strip_prefix(&format!("{name}=")))
            .map(str::to_owned)
    };
    let after = parameter("after");
    let limit: usize = parameter("limit")
        .and_then(|limit| limit.parse().ok())
        .unwrap_or(100);
    let mut ids: Vec<&String> = photos
        .keys()
        .filter(|id| {
            after
                .as_ref()
                .is_none_or(|after| id.as_str() > after.as_str())
        })
        .collect();
    ids.sort();
    let next = (ids.len() > limit).then(|| ids[limit - 1].clone());
    let page: Vec<Value> = ids
        .into_iter()
        .take(limit)
        .map(|id| view(id, &photos[id]))
        .collect();
    (200, json!({"next": next, "photos": page}))
}

pub(super) fn missing(photo: &Photo) -> Vec<ObjectKind> {
    ObjectKind::ALL
        .into_iter()
        .filter(|kind| !photo.stored.contains(kind))
        .collect()
}

pub(super) const FINALIZED_AT: &str = "2026-11-12T00:00:00.000Z";

pub(super) fn view(id: &str, photo: &Photo) -> Value {
    let manifest = &photo.manifest;
    match &photo.stage {
        Stage::Uploading => {
            json!({"_tag": "Uploading", "manifest": manifest, "missing": missing(photo), "photoId": id})
        }
        Stage::Draft => {
            json!({"_tag": "Draft", "finalizedAt": FINALIZED_AT, "manifest": manifest, "photoId": id})
        }
        Stage::Published { details } => json!({
            "_tag": "Published", "details": details, "finalizedAt": FINALIZED_AT,
            "manifest": manifest, "photoId": id, "publishedAt": FINALIZED_AT,
        }),
        Stage::Unpublishing { details } => json!({
            "_tag": "Unpublishing", "details": details, "finalizedAt": FINALIZED_AT,
            "manifest": manifest, "photoId": id,
        }),
    }
}

pub(super) fn route(method: &str, path: &str) -> Option<Route> {
    let path = path.split('?').next().unwrap_or_default();
    let parts: Vec<&str> = path.trim_start_matches('/').split('/').collect();
    Some(match (method, parts.as_slice()) {
        ("POST", ["v1", "photos"]) => Route::Begin,
        ("GET", ["v1", "photos", _]) => Route::Get,
        ("POST", ["v1", "photos", _, "finalize"]) => Route::Finalize,
        ("POST", ["v1", "photos", _, "original", "upload-url"]) => Route::OriginalUpload,
        ("PUT", ["r2", "photos", _, "original"]) => Route::Put(ObjectKind::Original),
        // The desktop sends the original straight to storage, never through the API.
        ("PUT", ["v1", "photos", _, "original"]) => return None,
        ("POST", ["v1", "photos", _, "publish"]) => Route::Publish,
        ("POST", ["v1", "photos", _, "unpublish"]) => Route::Unpublish,
        ("GET", ["v1", "photos"]) => Route::List,
        ("POST", ["v1", "tags"]) => Route::CreateTag,
        ("PUT", ["v1", "photos", _, "tags"]) => Route::SetTags,
        ("POST", ["v1", "albums"]) => Route::CreateAlbum,
        ("GET", ["v1", "albums", _]) => Route::GetAlbum,
        ("PATCH", ["v1", "albums", _]) => Route::RenameAlbum,
        ("DELETE", ["v1", "albums", _]) => Route::DeleteAlbum,
        ("POST", ["v1", "albums", _, "photos"]) => Route::AddAlbumPhoto,
        ("DELETE", ["v1", "albums", _, "photos", _]) => Route::RemoveAlbumPhoto,
        ("PUT", ["v1", "albums", _, "order"]) => Route::OrderAlbum,
        ("PUT", ["v1", "photos", _, kind]) => Route::Put(
            ObjectKind::ALL
                .into_iter()
                .find(|known| known.as_str() == *kind)?,
        ),
        _ => return None,
    })
}

type Request = (String, String, HashMap<String, String>, Vec<u8>);

pub(super) fn read_request(stream: &TcpStream) -> Option<Request> {
    let mut reader = BufReader::new(stream);
    let mut line = String::new();
    reader.read_line(&mut line).ok()?;
    let mut parts = line.split_whitespace();
    let method = parts.next()?.to_owned();
    let path = parts.next()?.to_owned();
    let mut headers = HashMap::new();
    loop {
        let mut header = String::new();
        reader.read_line(&mut header).ok()?;
        let header = header.trim_end();
        if header.is_empty() {
            break;
        }
        let (name, value) = header.split_once(':')?;
        headers.insert(name.trim().to_ascii_lowercase(), value.trim().to_owned());
    }
    let length = headers
        .get("content-length")
        .and_then(|length| length.parse().ok())
        .unwrap_or(0);
    let mut body = vec![0; length];
    reader.read_exact(&mut body).ok()?;
    Some((method, path, headers, body))
}

pub(super) fn respond(stream: &mut TcpStream, status: u16, body: &Value) {
    let body = if body.is_null() {
        String::new()
    } else {
        body.to_string()
    };
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}

/// An S3 error, as storage answers a refused presigned PUT.
pub(super) fn respond_xml(stream: &mut TcpStream, status: u16, code: &str) {
    let body =
        format!("<?xml version=\"1.0\" encoding=\"UTF-8\"?><Error><Code>{code}</Code></Error>");
    let _ = write!(
        stream,
        "HTTP/1.1 {status} X\r\nContent-Type: application/xml\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
        body.len()
    );
    let _ = stream.flush();
}
