//! Сведения о треке для окна «О треке»: год, жанр, лейбл, номер в альбоме.
//! В списки они не попадают, поэтому запрашиваются при открытии окна:
//! `POST /tracks` с одним идентификатором, нужное лежит в первом альбоме.

use reqwest::StatusCode;
use serde_json::Value;

use super::tracks::{clean, plausible_id, post_tracks};
use super::{ApiError, check_status};

/// Что сервис сообщил о треке. Чего нет — `None`, строку окно не показывает.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct TrackDetails {
    pub year: Option<u32>,
    /// Жанр по-русски (известные ключи) или как прислал сервис.
    pub genre: Option<String>,
    /// Лейблы через запятую.
    pub label: Option<String>,
    /// Номер в альбоме (с единицы).
    pub number: Option<u32>,
}

/// Сведения о треке `id` (до двоеточия, если пришло `id:альбом`).
pub async fn fetch_track_details(
    http: &reqwest::Client,
    token: &str,
    id: &str,
) -> Result<TrackDetails, ApiError> {
    let id = id.split(':').next().unwrap_or(id);
    if !plausible_id(id) {
        return Ok(TrackDetails::default());
    }
    // С фальшивым токеном в сеть не ходим: образец для проверки окна.
    if crate::storage::test_hooks_active() {
        return Ok(TrackDetails {
            year: Some(2024),
            genre: Some(genre_name("rusrock")),
            label: Some("Образец".to_owned()),
            number: Some(3),
        });
    }
    let (status, body) = post_tracks(http, token, &[id.to_owned()]).await?;
    parse_details(status, &body)
}

fn parse_details(status: StatusCode, body: &str) -> Result<TrackDetails, ApiError> {
    check_status(status)?;
    let envelope: Value = serde_json::from_str(body).map_err(|_| ApiError::InvalidResponse)?;
    let album = envelope
        .get("result")
        .and_then(Value::as_array)
        .and_then(|tracks| tracks.first())
        .and_then(|track| track.get("albums"))
        .and_then(Value::as_array)
        .and_then(|albums| albums.first());
    let Some(album) = album else {
        return Ok(TrackDetails::default());
    };
    let number = |value: Option<&Value>| {
        value
            .and_then(Value::as_u64)
            .and_then(|number| u32::try_from(number).ok())
            .filter(|number| *number > 0)
    };
    let labels: Vec<String> = album
        .get("labels")
        .and_then(Value::as_array)
        .map(|labels| {
            labels
                .iter()
                .filter_map(|label| {
                    // Лейбл — строка или объект `{"id":…,"name":…}`.
                    label
                        .as_str()
                        .or_else(|| label.get("name").and_then(Value::as_str))
                        .and_then(clean)
                })
                .collect()
        })
        .unwrap_or_default();
    Ok(TrackDetails {
        // Годы вне разумных границ не показываем.
        year: number(album.get("year")).filter(|year| (1000..=9999).contains(year)),
        genre: album
            .get("genre")
            .and_then(Value::as_str)
            .and_then(clean)
            .map(|genre| genre_name(&genre)),
        label: (!labels.is_empty()).then(|| labels.join(", ")),
        number: number(
            album
                .get("trackPosition")
                .and_then(|position| position.get("index")),
        ),
    })
}

/// Название жанра по ключу сервиса. Незнакомый ключ — с большой буквы как
/// есть.
fn genre_name(key: &str) -> String {
    let known = match key {
        "rock" => "Рок",
        "rusrock" => "Русский рок",
        "pop" => "Поп",
        "ruspop" => "Русский поп",
        "rap" | "foreignrap" => "Рэп и хип-хоп",
        "rusrap" => "Русский рэп",
        "electronics" => "Электроника",
        "dance" => "Танцевальная",
        "metal" => "Метал",
        "alternative" => "Альтернатива",
        "indie" => "Инди",
        "folk" | "folkmusic" => "Фолк",
        "jazz" => "Джаз",
        "blues" => "Блюз",
        "classical" => "Классическая",
        "soundtrack" => "Саундтреки",
        "relax" => "Релакс",
        "rnb" => "R&B",
        "reggae" => "Регги",
        "country" => "Кантри",
        "punk" => "Панк",
        "hardrock" => "Хард-рок",
        "estrada" => "Эстрада",
        "bard" => "Авторская песня",
        "chanson" | "shanson" => "Шансон",
        "children" | "kids" => "Детская",
        "latinfolk" => "Латиноамериканская",
        "ruspoprock" => "Русский поп-рок",
        _ => "",
    };
    if !known.is_empty() {
        return known.to_owned();
    }
    let mut chars = key.chars();
    match chars.next() {
        Some(first) => first.to_uppercase().chain(chars).collect(),
        None => String::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_album_fields() {
        let body = r#"{"result":[{"id":"1","albums":[{"id":2,"year":1996,
            "genre":"rusrock","labels":[{"id":5,"name":"Союз"},"Мелодия"],
            "trackPosition":{"volume":1,"index":13}}]}]}"#;
        assert_eq!(
            parse_details(StatusCode::OK, body).unwrap(),
            TrackDetails {
                year: Some(1996),
                genre: Some("Русский рок".to_owned()),
                label: Some("Союз, Мелодия".to_owned()),
                number: Some(13),
            }
        );
    }

    #[test]
    fn missing_fields_are_none() {
        let body = r#"{"result":[{"id":"1","albums":[{"id":2,"year":0,"labels":[]}]}]}"#;
        assert_eq!(
            parse_details(StatusCode::OK, body).unwrap(),
            TrackDetails::default()
        );
        assert_eq!(
            parse_details(StatusCode::OK, r#"{"result":[]}"#).unwrap(),
            TrackDetails::default()
        );
        assert!(parse_details(StatusCode::OK, "<html>").is_err());
        assert!(parse_details(StatusCode::SERVICE_UNAVAILABLE, "").is_err());
    }

    #[test]
    fn unknown_genre_is_capitalized() {
        assert_eq!(genre_name("vaporwave"), "Vaporwave");
        assert_eq!(genre_name(""), "");
        assert_eq!(genre_name("jazz"), "Джаз");
    }
}
