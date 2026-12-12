//! Запись в плейлисты пользователя: вставить трек и создать плейлист.
//!
//! Это запись в аккаунт, окно зовёт её только по явному нажатию в меню
//! трека. С фальшивым токеном (отладочный хук) в сеть ничего не уходит.
//!
//! Вставка идёт в два запроса: `GET /users/{uid}/playlists/{kind}` даёт
//! `revision` (и состав плейлиста: по нему видно, что трек уже есть, и дубль
//! не вставляется), затем `POST .../change` с полями `kind`, `revision` и
//! `diff` (JSON-список операций). Ответ 412 — ревизия устарела: плейлист
//! читается заново и запрос повторяется один раз.

use reqwest::StatusCode;
use reqwest::header::AUTHORIZATION;
use serde_json::{Value, json};

use super::catalog::{PlaylistCard, playlist_card};
use super::tracks::{Track, id_text, plausible_id};
use super::{API_BASE, ApiError, MUSIC_CLIENT, auth_header, check_status};
use crate::net::NetError;

/// Чем кончилась вставка трека.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Added {
    /// Трек вставлен. `track_count` — сколько стало в плейлисте, если
    /// сервис сообщил.
    Inserted { track_count: Option<u32> },
    /// Трек уже был в плейлисте: ничего не меняли.
    Duplicate,
}

/// Состав плейлиста для вставки: ревизия и идентификаторы треков.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Head {
    revision: u64,
    ids: Vec<String>,
}

/// Идентификатор трека для запроса: часть до двоеточия, только настоящий.
fn base_id(track: &Track) -> Option<&str> {
    let id = track.id.split(':').next()?;
    plausible_id(id).then_some(id)
}

/// Значение поля `diff`: вставка трека в начало плейлиста.
fn change_diff(track: &Track) -> Option<String> {
    let id = base_id(track)?;
    let album = track
        .album_id
        .as_deref()
        .map(|album| album.split(':').next().unwrap_or(album))
        .filter(|album| plausible_id(album));
    let item = match album {
        Some(album) => json!({ "id": id, "albumId": album }),
        None => json!({ "id": id }),
    };
    Some(json!([{ "op": "insert", "at": 0, "tracks": [item] }]).to_string())
}

/// Идентификатор плейлиста (`kind`): только число, он попадает в адрес.
fn checked_kind(kind: &str) -> Result<&str, ApiError> {
    let digits = (1..=20).contains(&kind.len()) && kind.bytes().all(|byte| byte.is_ascii_digit());
    if digits {
        Ok(kind)
    } else {
        Err(ApiError::NotFound)
    }
}

/// Вставляет `track` в плейлист `kind` пользователя `uid`. Трек уже в
/// плейлисте — [`Added::Duplicate`], запись не делается.
pub async fn add_to_playlist(
    http: &reqwest::Client,
    token: &str,
    uid: u64,
    kind: &str,
    track: &Track,
) -> Result<Added, ApiError> {
    let kind = checked_kind(kind)?;
    let diff = change_diff(track).ok_or(ApiError::InvalidResponse)?;
    #[cfg(debug_assertions)]
    if crate::storage::test_hooks_active() {
        // С фальшивым токеном в аккаунт ничего не пишем.
        return Ok(Added::Inserted { track_count: None });
    }
    let mut head = fetch_head(http, token, uid, kind).await?;
    // Два захода: второй — после 412 (кто-то изменил плейлист между запросами).
    for attempt in 0..2 {
        let id = base_id(track).unwrap_or_default();
        if head
            .ids
            .iter()
            .any(|known| known.split(':').next() == Some(id))
        {
            return Ok(Added::Duplicate);
        }
        let response = http
            .post(format!("{API_BASE}/users/{uid}/playlists/{kind}/change"))
            .header(AUTHORIZATION, auth_header(token)?)
            .header("X-Yandex-Music-Client", MUSIC_CLIENT)
            .form(&[
                ("kind", kind.to_owned()),
                ("revision", head.revision.to_string()),
                ("diff", diff.clone()),
            ])
            .send()
            .await
            .map_err(NetError::from)?;
        let status = response.status();
        let body = response.text().await.map_err(NetError::from)?;
        if status == StatusCode::PRECONDITION_FAILED && attempt == 0 {
            head = fetch_head(http, token, uid, kind).await?;
            continue;
        }
        return parse_change(status, &body);
    }
    Err(ApiError::UnexpectedStatus(
        StatusCode::PRECONDITION_FAILED.as_u16(),
    ))
}

/// Создаёт закрытый плейлист `title` и возвращает его карточку.
pub async fn create_playlist(
    http: &reqwest::Client,
    token: &str,
    uid: u64,
    title: &str,
) -> Result<PlaylistCard, ApiError> {
    let title = title.trim();
    if title.is_empty() {
        return Err(ApiError::InvalidResponse);
    }
    #[cfg(debug_assertions)]
    if crate::storage::test_hooks_active() {
        // С фальшивым токеном в аккаунт ничего не пишем: карточка условная.
        return Ok(PlaylistCard {
            owner: uid.to_string(),
            kind: "999001".to_owned(),
            title: title.to_owned(),
            owner_name: None,
            track_count: Some(0),
            cover_uri: None,
            note: None,
        });
    }
    let response = http
        .post(format!("{API_BASE}/users/{uid}/playlists/create"))
        .header(AUTHORIZATION, auth_header(token)?)
        .header("X-Yandex-Music-Client", MUSIC_CLIENT)
        .form(&[("title", title), ("visibility", "private")])
        .send()
        .await
        .map_err(NetError::from)?;
    let status = response.status();
    let body = response.text().await.map_err(NetError::from)?;
    parse_created(status, &body)
}

async fn fetch_head(
    http: &reqwest::Client,
    token: &str,
    uid: u64,
    kind: &str,
) -> Result<Head, ApiError> {
    let response = http
        .get(format!("{API_BASE}/users/{uid}/playlists/{kind}"))
        .header(AUTHORIZATION, auth_header(token)?)
        .header("X-Yandex-Music-Client", MUSIC_CLIENT)
        .send()
        .await
        .map_err(NetError::from)?;
    let status = response.status();
    let body = response.text().await.map_err(NetError::from)?;
    parse_head(status, &body)
}

/// Код ответа и поле `result`.
fn result_of(status: StatusCode, body: &str) -> Result<Value, ApiError> {
    if status == StatusCode::NOT_FOUND || status == StatusCode::GONE {
        return Err(ApiError::NotFound);
    }
    check_status(status)?;
    let mut value: Value = serde_json::from_str(body).map_err(|_| ApiError::InvalidResponse)?;
    value
        .get_mut("result")
        .map(Value::take)
        .ok_or(ApiError::InvalidResponse)
}

fn parse_head(status: StatusCode, body: &str) -> Result<Head, ApiError> {
    let result = result_of(status, body)?;
    let revision = result
        .get("revision")
        .and_then(Value::as_u64)
        .ok_or(ApiError::InvalidResponse)?;
    let ids = result
        .get("tracks")
        .and_then(Value::as_array)
        .map(|items| {
            items
                .iter()
                .filter_map(|item| {
                    item.get("id")
                        .or_else(|| item.get("track").and_then(|track| track.get("id")))
                        .and_then(id_text)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(Head { revision, ids })
}

fn parse_change(status: StatusCode, body: &str) -> Result<Added, ApiError> {
    let result = result_of(status, body)?;
    let track_count = result
        .get("trackCount")
        .and_then(Value::as_u64)
        .and_then(|count| u32::try_from(count).ok());
    Ok(Added::Inserted { track_count })
}

fn parse_created(status: StatusCode, body: &str) -> Result<PlaylistCard, ApiError> {
    let result = result_of(status, body)?;
    playlist_card(&result).ok_or(ApiError::InvalidResponse)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn track(id: &str, album: Option<&str>) -> Track {
        Track {
            album_id: album.map(str::to_owned),
            ..Track::missing(id)
        }
    }

    #[test]
    fn diff_inserts_at_the_start_with_album() {
        let diff = change_diff(&track("123:456", Some("456"))).unwrap();
        let value: Value = serde_json::from_str(&diff).unwrap();
        assert_eq!(
            value,
            json!([{ "op": "insert", "at": 0,
                     "tracks": [{ "id": "123", "albumId": "456" }] }])
        );
        // Без альбома — только идентификатор.
        let diff = change_diff(&track("7", None)).unwrap();
        let value: Value = serde_json::from_str(&diff).unwrap();
        assert_eq!(value[0]["tracks"], json!([{ "id": "7" }]));
    }

    #[test]
    fn own_uploads_and_garbage_are_not_inserted() {
        assert!(change_diff(&track("abc", None)).is_none());
        assert!(change_diff(&track("", None)).is_none());
        // Непохожий на идентификатор альбом отбрасывается, трек остаётся.
        let diff = change_diff(&track("5", Some("x y"))).unwrap();
        assert!(!diff.contains("albumId"));
    }

    #[test]
    fn kind_goes_into_the_address_only_as_a_number() {
        assert!(checked_kind("1003").is_ok());
        assert!(checked_kind("").is_err());
        assert!(checked_kind("3/../x").is_err());
        assert!(checked_kind("12a").is_err());
    }

    #[test]
    fn head_has_revision_and_known_ids() {
        let body = r#"{"result":{"kind":1003,"revision":7,"trackCount":2,
            "tracks":[{"id":10,"albumId":1},{"track":{"id":"11"}},{"x":1}]}}"#;
        let head = parse_head(StatusCode::OK, body).unwrap();
        assert_eq!(head.revision, 7);
        assert_eq!(head.ids, vec!["10", "11"]);
        assert!(parse_head(StatusCode::OK, r#"{"result":{}}"#).is_err());
        assert!(parse_head(StatusCode::OK, "<html>").is_err());
        assert!(matches!(
            parse_head(StatusCode::NOT_FOUND, ""),
            Err(ApiError::NotFound)
        ));
        assert!(matches!(
            parse_head(StatusCode::UNAUTHORIZED, ""),
            Err(ApiError::Unauthorized)
        ));
    }

    #[test]
    fn change_and_create_answers() {
        let changed = parse_change(
            StatusCode::OK,
            r#"{"result":{"kind":1003,"revision":8,"trackCount":3}}"#,
        )
        .unwrap();
        assert_eq!(
            changed,
            Added::Inserted {
                track_count: Some(3)
            }
        );
        assert_eq!(
            parse_change(StatusCode::OK, r#"{"result":{"revision":8}}"#).unwrap(),
            Added::Inserted { track_count: None }
        );
        assert!(matches!(
            parse_change(StatusCode::SERVICE_UNAVAILABLE, ""),
            Err(ApiError::Server(503))
        ));
        let card = parse_created(
            StatusCode::OK,
            r#"{"result":{"uid":5,"kind":1004,"title":"Новый","trackCount":0,"revision":1}}"#,
        )
        .unwrap();
        assert_eq!((card.owner.as_str(), card.kind.as_str()), ("5", "1004"));
        assert_eq!(card.title, "Новый");
        assert!(parse_created(StatusCode::OK, r#"{"result":{"title":"x"}}"#).is_err());
    }
}
