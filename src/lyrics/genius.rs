//! Genius (`genius.com`): последний источник обычного текста, когда его нет
//! ни у Яндекса, ни в LRCLib. Поиск — официальный `api.genius.com/search` с
//! токеном приложения (публичное значение, не секрет пользователя; в логи,
//! `Debug` и ошибки не попадает). Текст API Genius не отдаёт: его берём
//! разбором HTML страницы песни. Публичный `genius.com/api/*` не используем
//! (его запрещает robots.txt). Спека — `docs/api/lyrics-genius.md`.
//!
//! Запросы честные: общий User-Agent приложения, без чужих кук и маскировки.
//! Не чаще одного запроса в 2 секунды на процесс, страницы только с
//! `genius.com` по https, редиректы только в его пределах.

use std::collections::BTreeSet;
use std::time::Duration;

use reqwest::{StatusCode, Url};
use serde_json::Value;
use tokio::sync::Mutex;
use tokio::time::Instant;

use super::{Lyrics, LyricsError, Outcome, Request, Source};
use crate::net::{self, NetError};

/// Токен приложения Genius (Client Access Token). Публичное значение
/// открытого приложения проекта. Пусто — Genius не вызывается. Подменить
/// можно `genius_token` в `config.toml`.
pub const DEFAULT_GENIUS_TOKEN: &str =
    "pNbjeiZgOP0vWf6enaiARsqOjuTafUkbQS1MuGwhG8FzB0UZ1pxidhtvU1K8lxJF";

const SEARCH_URL: &str = "https://api.genius.com/search";
/// Сколько результатов поиска смотреть: нужная песня бывает не в первой десятке.
const SEARCH_PAGE: &str = "20";
const HOST: &str = "genius.com";
/// Предел ответа поиска.
const MAX_SEARCH_BYTES: usize = 1024 * 1024;
/// Предел страницы: сжатия нет, страница весит 300–600 КБ.
const MAX_PAGE_BYTES: usize = 2 * 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(20);
/// Не больше пяти переходов по редиректам.
const MAX_REDIRECTS: usize = 5;
/// Минимальный промежуток между любыми двумя запросами к Genius.
const MIN_GAP: Duration = Duration::from_secs(2);

/// Когда был последний запрос. Общий на процесс: запросы идут по очереди.
static LAST_REQUEST: Mutex<Option<Instant>> = Mutex::const_new(None);

/// Токен: из настроек, а если его там нет или он пуст — встроенный.
pub fn token(configured: Option<&str>) -> String {
    configured
        .map(str::trim)
        .filter(|token| !token.is_empty())
        .unwrap_or(DEFAULT_GENIUS_TOKEN)
        .to_owned()
}

/// Ищет текст: поиск, выбор песни, разбор страницы.
pub async fn fetch(
    http: &reqwest::Client,
    token: &str,
    request: &Request,
) -> Result<Outcome, LyricsError> {
    let query = search_query(request);
    if token.trim().is_empty() || query.is_empty() {
        return Ok(Outcome::Missing);
    }
    let hits = search(http, token, &query).await?;
    let Some(hit) = pick(&hits, request) else {
        return Ok(Outcome::Missing);
    };
    if hit.instrumental {
        return Ok(Outcome::Instrumental);
    }
    let Some(url) = page_url(&hit.url) else {
        return Ok(Outcome::Missing);
    };
    let Some(html) = fetch_page(http, url).await? else {
        return Ok(Outcome::Missing);
    };
    Ok(match extract_lyrics(&html) {
        Some(plain) => Outcome::Found(Lyrics {
            source: Source::Genius,
            synced: None,
            plain: Some(plain),
            url: Some(hit.url.clone()),
        }),
        None => Outcome::Missing,
    })
}

/// Выдерживает паузу между запросами к Genius.
async fn throttle() {
    let mut last = LAST_REQUEST.lock().await;
    if let Some(at) = *last {
        let wait = MIN_GAP.saturating_sub(at.elapsed());
        if !wait.is_zero() {
            tokio::time::sleep(wait).await;
        }
    }
    *last = Some(Instant::now());
}

async fn search(http: &reqwest::Client, token: &str, query: &str) -> Result<Vec<Hit>, LyricsError> {
    let url = Url::parse_with_params(SEARCH_URL, [("q", query), ("per_page", SEARCH_PAGE)])
        .map_err(|_| LyricsError::bad_answer())?;
    throttle().await;
    let response = http
        .get(url)
        .bearer_auth(token)
        .timeout(TIMEOUT)
        .send()
        .await
        .map_err(|err| LyricsError::from(NetError::from(err)))?;
    let status = response.status();
    if matches!(status, StatusCode::UNAUTHORIZED | StatusCode::FORBIDDEN) {
        return Err(LyricsError::Unavailable(
            "Genius не принял токен приложения".to_owned(),
        ));
    }
    if !status.is_success() {
        return Err(status_error(status));
    }
    let body = net::read_limited(response, MAX_SEARCH_BYTES).await?;
    parse_hits(&String::from_utf8_lossy(&body))
}

/// Страница песни. Редиректы разбираем сами: только `genius.com` по https.
/// `None` — страницы нет (404).
async fn fetch_page(http: &reqwest::Client, first: Url) -> Result<Option<String>, LyricsError> {
    let mut url = first;
    for _ in 0..=MAX_REDIRECTS {
        throttle().await;
        let response = http
            .get(url.clone())
            .timeout(TIMEOUT)
            .send()
            .await
            .map_err(|err| LyricsError::from(NetError::from(err)))?;
        let status = response.status();
        if status.is_redirection() {
            let next = response
                .headers()
                .get(reqwest::header::LOCATION)
                .and_then(|value| value.to_str().ok())
                .and_then(|location| url.join(location).ok())
                .filter(is_genius_page)
                .ok_or_else(LyricsError::bad_answer)?;
            url = next;
            continue;
        }
        if status == StatusCode::NOT_FOUND {
            return Ok(None);
        }
        if !status.is_success() {
            return Err(status_error(status));
        }
        let body = net::read_limited(response, MAX_PAGE_BYTES).await?;
        return Ok(Some(String::from_utf8_lossy(&body).into_owned()));
    }
    Err(LyricsError::bad_answer())
}

fn status_error(status: StatusCode) -> LyricsError {
    if status == StatusCode::TOO_MANY_REQUESTS {
        LyricsError::Unavailable("Genius временно ограничил запросы. Повторите позже".to_owned())
    } else if status.is_server_error() {
        LyricsError::Unavailable("Genius временно недоступен".to_owned())
    } else {
        LyricsError::Unavailable(format!(
            "Genius ответил неожиданно (код {})",
            status.as_u16()
        ))
    }
}

/// Адрес страницы песни: только `https://genius.com/...` без логина и порта.
fn is_genius_page(url: &Url) -> bool {
    url.scheme() == "https"
        && url.host_str() == Some(HOST)
        && url.username().is_empty()
        && url.password().is_none()
        && url.port().is_none()
}

fn page_url(text: &str) -> Option<Url> {
    Url::parse(text).ok().filter(is_genius_page)
}

/// Можно ли показывать и открывать этот адрес как ссылку на песню.
pub fn is_page_url(text: &str) -> bool {
    page_url(text).is_some()
}

// ------------------------------------------------------------------ поиск

/// Песня из ответа поиска.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Hit {
    title: String,
    url: String,
    /// Основные исполнители (`primary_artist`, `primary_artists`).
    primary: Vec<String>,
    featured: Vec<String>,
    instrumental: bool,
    /// Текст есть и запись не скрыта.
    complete: bool,
}

fn parse_hits(body: &str) -> Result<Vec<Hit>, LyricsError> {
    let value: Value = serde_json::from_str(body).map_err(|_| LyricsError::bad_answer())?;
    let hits = value
        .get("response")
        .and_then(|response| response.get("hits"))
        .and_then(Value::as_array)
        .ok_or_else(LyricsError::bad_answer)?;
    Ok(hits.iter().filter_map(parse_hit).collect())
}

fn parse_hit(value: &Value) -> Option<Hit> {
    if value
        .get("type")
        .and_then(Value::as_str)
        .is_some_and(|kind| kind != "song")
    {
        return None;
    }
    let result = value.get("result")?;
    let text = |key: &str| result.get(key).and_then(Value::as_str).map(str::to_owned);
    let names = |key: &str| -> Vec<String> {
        result
            .get(key)
            .and_then(Value::as_array)
            .map(|items| {
                items
                    .iter()
                    .filter_map(|item| item.get("name").and_then(Value::as_str))
                    .map(str::to_owned)
                    .collect()
            })
            .unwrap_or_default()
    };
    let mut primary = names("primary_artists");
    if let Some(name) = result
        .get("primary_artist")
        .and_then(|artist| artist.get("name"))
        .and_then(Value::as_str)
    {
        primary.push(name.to_owned());
    }
    let flag = |key: &str| result.get(key).and_then(Value::as_bool) == Some(true);
    let complete = result
        .get("lyrics_state")
        .and_then(Value::as_str)
        .is_none_or(|state| state == "complete");
    Some(Hit {
        title: text("title")?,
        url: text("url")?,
        primary,
        featured: names("featured_artists"),
        instrumental: flag("instrumental"),
        complete: complete && !flag("hidden"),
    })
}

/// Слова, по которым название — другая версия песни.
const VERSION_WORDS: &[&str] = &[
    "remix",
    "rmx",
    "live",
    "acoustic",
    "clean",
    "demo",
    "edit",
    "version",
    "remake",
    "cover",
    "extended",
    "slowed",
    "sped",
    "instrumental",
    "karaoke",
    "tribute",
    "ost",
];

/// Пометки, которые на текст не влияют.
const HARMLESS_WORDS: &[&str] = &[
    "remaster",
    "remastered",
    "mono",
    "stereo",
    "deluxe",
    "bonus",
];

/// Разобранное название или имя: части до скобок и в скобках.
#[derive(Debug, Default, PartialEq, Eq)]
struct Name {
    /// Нормализованные варианты: до скобок и скобки без пометок версии.
    variants: BTreeSet<String>,
    /// Всё вместе, без скобок.
    full: String,
    /// Пометки версии из скобок.
    versions: BTreeSet<&'static str>,
}

/// Нормализация: нижний регистр, `ё` как `е`, `&` как `and`, только буквы и
/// цифры через один пробел.
fn norm(text: &str) -> String {
    let mut out = String::new();
    let mut gap = false;
    for ch in text
        .replace('&', " and ")
        .chars()
        .flat_map(char::to_lowercase)
    {
        let ch = if ch == 'ё' { 'е' } else { ch };
        if ch.is_alphanumeric() {
            if gap && !out.is_empty() {
                out.push(' ');
            }
            gap = false;
            out.push(ch);
        } else {
            gap = true;
        }
    }
    out
}

/// Режет строку в нижнем регистре на первой пометке «feat.», «ft.» и т. п.
fn cut_feat(lower: &str) -> String {
    let padded = format!(" {lower} ");
    let end = [" feat.", " feat ", " ft.", " ft ", " featuring ", " при уч"]
        .iter()
        .filter_map(|mark| padded.find(mark))
        .min()
        .unwrap_or(padded.len());
    padded.get(..end).unwrap_or_default().trim().to_owned()
}

/// Делит строку на текст вне скобок и сегменты в скобках `()` и `[]`.
fn split_brackets(raw: &str) -> (String, Vec<String>) {
    let mut outside = String::new();
    let mut inside = Vec::new();
    let mut depth = 0usize;
    for ch in raw.chars() {
        match ch {
            '(' | '[' => {
                if depth == 0 {
                    inside.push(String::new());
                    outside.push(' ');
                }
                depth += 1;
            }
            ')' | ']' if depth > 0 => {
                depth -= 1;
                if depth == 0 {
                    outside.push(' ');
                }
            }
            _ if depth == 0 => outside.push(ch),
            _ => {
                if let Some(segment) = inside.last_mut() {
                    segment.push(ch);
                }
            }
        }
    }
    (outside, inside)
}

/// Текст до скобок и пометки «feat.», в нижнем регистре, с пунктуацией.
fn plain_part(raw: &str) -> String {
    let (outside, _) = split_brackets(raw);
    cut_feat(&outside.to_lowercase())
}

fn parse_name(raw: &str) -> Name {
    let (outside, inside) = split_brackets(raw);
    let base = norm(&cut_feat(&outside.to_lowercase()));
    let mut name = Name::default();
    let mut full = vec![base.clone()];
    if !base.is_empty() {
        name.variants.insert(base);
    }
    for segment in inside {
        let text = norm(&segment);
        let words: Vec<&str> = text.split(' ').filter(|word| !word.is_empty()).collect();
        let is_feat = matches!(words.first().copied(), Some("feat" | "ft" | "featuring"))
            || text.starts_with("при уч");
        if words.is_empty() || is_feat || words.iter().any(|word| HARMLESS_WORDS.contains(word)) {
            continue;
        }
        full.push(text.clone());
        let marks: Vec<&'static str> = VERSION_WORDS
            .iter()
            .copied()
            .filter(|mark| words.contains(mark))
            .collect();
        if !marks.is_empty() {
            name.versions.extend(marks);
        } else if words
            .iter()
            .all(|word| word.chars().all(|ch| ch.is_ascii_digit()))
        {
            // Одни цифры в скобках — год издания.
            name.versions.insert("year");
        } else {
            name.variants.insert(text);
        }
    }
    full.retain(|part| !part.is_empty());
    name.full = full.join(" ");
    name
}

fn names_match(ours: &[Name], theirs: &[String]) -> bool {
    theirs.iter().map(|name| parse_name(name)).any(|their| {
        ours.iter().any(|our| {
            !our.variants.is_disjoint(&their.variants)
                || (!our.full.is_empty() && our.full == their.full)
        })
    })
}

/// Переводы и романизации Genius лежат под «исполнителем» `Genius …`.
fn is_genius_meta(name: &str) -> bool {
    let lower = name.trim().to_lowercase();
    lower == "genius" || lower.starts_with("genius ")
}

/// Исполнители из запроса: вся строка и части через запятую.
fn artists_of(request: &Request) -> Vec<Name> {
    std::iter::once(request.artist.as_str())
        .chain(request.artist.split(','))
        .filter(|part| !part.trim().is_empty())
        .map(parse_name)
        .collect()
}

/// Запрос поиска: первый исполнитель и название без скобок и «feat.».
fn search_query(request: &Request) -> String {
    let artist = request.artist.split(',').next().unwrap_or_default();
    // Название впереди: так поиск Genius ставит нужную песню выше (проверено
    // на русских треках).
    let query = format!("{} {}", plain_part(&request.title), plain_part(artist));
    query.split_whitespace().collect::<Vec<_>>().join(" ")
}

/// Выбор песни: исполнитель, название и версия совпадают, текст есть.
fn pick<'a>(hits: &'a [Hit], request: &Request) -> Option<&'a Hit> {
    let title = parse_name(&request.title);
    let artists = artists_of(request);
    hits.iter()
        .filter(|hit| hit.complete)
        .filter(|hit| !hit.primary.iter().any(|name| is_genius_meta(name)))
        .filter(|hit| names_match(&artists, &hit.primary) || names_match(&artists, &hit.featured))
        .filter(|hit| {
            let theirs = parse_name(&hit.title);
            theirs.versions == title.versions
                && (!title.variants.is_disjoint(&theirs.variants)
                    || (!title.full.is_empty() && title.full == theirs.full))
        })
        // Первый по выдаче; среди равных по совпадению — с коротким названием.
        .min_by_key(|hit| hit.title.chars().count())
}

// ----------------------------------------------------------------- страница

const CONTAINER_MARK: &str = "data-lyrics-container=\"true\"";
const EXCLUDE_MARK: &str = "data-exclude-from-selection=\"true\"";

/// Текст песни из HTML страницы: блоки `data-lyrics-container`. `None` —
/// текста на странице нет.
fn extract_lyrics(html: &str) -> Option<String> {
    let mut raw = String::new();
    let mut rest = html;
    while let Some(pos) = rest.find(CONTAINER_MARK) {
        let Some(after) = rest.get(pos + CONTAINER_MARK.len()..) else {
            break;
        };
        // Конец открывающего тега контейнера.
        let Some(body) = after.find('>').and_then(|end| after.get(end + 1..)) else {
            break;
        };
        let used = read_container(body, &mut raw);
        raw.push('\n');
        rest = body.get(used..).unwrap_or_default();
    }
    let text = decode_entities(&raw);
    let mut lines: Vec<&str> = Vec::new();
    for line in text.lines().map(str::trim) {
        // Служебные строки `[Текст песни «…»]` и метки частей `[Verse 1]`.
        if line.starts_with('[') && line.ends_with(']') {
            continue;
        }
        if line.is_empty() && lines.last().is_none_or(|last| last.is_empty()) {
            continue;
        }
        lines.push(line);
    }
    while lines.last().is_some_and(|last| last.is_empty()) {
        lines.pop();
    }
    (!lines.is_empty()).then(|| lines.join("\n"))
}

/// Читает содержимое контейнера до его закрывающего `</div>`; текст кладёт в
/// `out`. Возвращает, сколько байт `body` прочитано.
fn read_container(body: &str, out: &mut String) -> usize {
    // Глубина `<div>`: внутри контейнера она 1.
    let mut depth = 1usize;
    // Глубина открытого блока `data-exclude-from-selection`: пока он открыт,
    // текст и `<br>` пропускаются.
    let mut skip: Option<usize> = None;
    let mut pos = 0usize;
    while let Some(rest) = body.get(pos..) {
        let Some(lt) = rest.find('<') else {
            // Тегов больше нет: остаток — текст.
            if skip.is_none() {
                push_text(out, rest);
            }
            return body.len();
        };
        if skip.is_none() {
            push_text(out, rest.get(..lt).unwrap_or_default());
        }
        let Some(gt) = rest.get(lt..).and_then(|tag| tag.find('>')) else {
            return body.len();
        };
        let tag = rest.get(lt + 1..lt + gt).unwrap_or_default();
        pos += lt + gt + 1;
        let closing = tag.starts_with('/');
        let name: String = tag
            .trim_start_matches('/')
            .chars()
            .take_while(|ch| ch.is_ascii_alphanumeric())
            .map(|ch| ch.to_ascii_lowercase())
            .collect();
        match (name.as_str(), closing) {
            ("br", false) => {
                if skip.is_none() {
                    out.push('\n');
                }
            }
            ("div", false) => {
                depth += 1;
                if skip.is_none() && tag.contains(EXCLUDE_MARK) {
                    skip = Some(depth);
                }
            }
            ("div", true) => {
                depth = depth.saturating_sub(1);
                if skip.is_some_and(|opened| depth < opened) {
                    skip = None;
                }
                if depth == 0 {
                    return pos;
                }
            }
            _ => {}
        }
    }
    body.len()
}

/// Текст между тегами: переводы строк в исходнике HTML — обычные пробелы.
fn push_text(out: &mut String, text: &str) {
    out.extend(text.chars().map(|ch| match ch {
        '\n' | '\r' | '\t' => ' ',
        ch => ch,
    }));
}

/// Сущности HTML за один проход (без двойного раскодирования).
fn decode_entities(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut rest = text;
    while let Some(amp) = rest.find('&') {
        out.push_str(rest.get(..amp).unwrap_or_default());
        let tail = rest.get(amp..).unwrap_or_default();
        match entity(tail) {
            Some((ch, len)) => {
                out.push(ch);
                rest = tail.get(len..).unwrap_or_default();
            }
            None => {
                out.push('&');
                rest = tail.get(1..).unwrap_or_default();
            }
        }
    }
    out.push_str(rest);
    out
}

/// Сущность в начале `tail` (она начинается с `&`): символ и длина в байтах.
fn entity(tail: &str) -> Option<(char, usize)> {
    let (semi, _) = tail.char_indices().take(12).find(|(_, ch)| *ch == ';')?;
    let name = tail.get(1..semi)?;
    let ch = match name {
        "amp" => '&',
        "lt" => '<',
        "gt" => '>',
        "quot" => '"',
        "apos" => '\'',
        "nbsp" => ' ',
        _ => {
            let number = name.strip_prefix('#')?;
            let code = match number.strip_prefix(['x', 'X']) {
                Some(hex) => u32::from_str_radix(hex, 16).ok()?,
                None => number.parse().ok()?,
            };
            char::from_u32(code)?
        }
    };
    Some((ch, semi + 1))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn request(artist: &str, title: &str) -> Request {
        Request {
            track_id: "1".to_owned(),
            title: title.to_owned(),
            artist: artist.to_owned(),
            album: None,
            duration: None,
            hint: None,
        }
    }

    fn hit(title: &str, primary: &[&str]) -> Hit {
        Hit {
            title: title.to_owned(),
            url: format!("https://genius.com/{}-lyrics", title.replace(' ', "-")),
            primary: primary.iter().map(|name| (*name).to_owned()).collect(),
            featured: Vec::new(),
            instrumental: false,
            complete: true,
        }
    }

    #[test]
    fn search_response_is_parsed() {
        let body = r#"{"meta":{"status":200},"response":{"hits":[
            {"type":"song","index":"song","result":{"title":"Song A","url":"https://genius.com/a-lyrics",
             "lyrics_state":"complete","instrumental":false,
             "primary_artist":{"name":"Artist"},"primary_artists":[{"name":"Artist"}],
             "featured_artists":[{"name":"Guest"}]}},
            {"type":"artist","result":{"title":"x","url":"https://genius.com/x"}},
            {"type":"song","result":{"title":"Song B","url":"https://genius.com/b-lyrics",
             "lyrics_state":"unreleased","primary_artist":{"name":"Artist"}}},
            {"type":"song","result":{"url":"https://genius.com/no-title"}}
        ]}}"#;
        let hits = parse_hits(body).unwrap();
        assert_eq!(hits.len(), 2);
        assert_eq!(hits[0].title, "Song A");
        assert_eq!(hits[0].featured, vec!["Guest".to_owned()]);
        assert!(hits[0].complete);
        assert!(!hits[1].complete);
        assert!(parse_hits("не json").is_err());
        assert!(parse_hits(r#"{"response":{}}"#).is_err());
    }

    #[test]
    fn english_hit_is_picked() {
        let hits = vec![
            hit("Other Song", &["Artist"]),
            hit("Song", &["Someone Else"]),
            hit("Song", &["Artist"]),
        ];
        let picked = pick(&hits, &request("Artist", "Song")).unwrap();
        assert_eq!(picked.primary, vec!["Artist".to_owned()]);
        assert_eq!(picked.title, "Song");
    }

    #[test]
    fn russian_title_with_latin_in_brackets() {
        let hits = vec![hit("Название (Name)", &["Исполнитель (Artist)"])];
        assert!(pick(&hits, &request("Исполнитель", "Название")).is_some());
        // Нормализация: регистр, «ё», знаки препинания.
        let hits = vec![hit("ЕЩЁ? (More)", &["АРТИСТ"])];
        assert!(pick(&hits, &request("артист", "Еще")).is_some());
        assert!(pick(&hits, &request("артист", "ещё?")).is_some());
        // Латинское название из скобок совпадает с нашим латинским.
        let hits = vec![hit("Название (Name)", &["Исполнитель (Artist)"])];
        assert!(pick(&hits, &request("Artist", "Name")).is_some());
    }

    #[test]
    fn translations_are_dropped() {
        let hits = vec![
            hit(
                "Artist - Song (English Translation)",
                &["Genius English Translations"],
            ),
            hit("Song", &["Genius Romanizations"]),
        ];
        assert!(pick(&hits, &request("Artist", "Song")).is_none());
        // Оригинал после переводов берётся.
        let mut all = hits;
        all.push(hit("Song", &["Artist"]));
        assert_eq!(
            pick(&all, &request("Artist", "Song")).map(|hit| hit.primary.clone()),
            Some(vec!["Artist".to_owned()])
        );
    }

    #[test]
    fn other_versions_are_dropped() {
        let hits = vec![
            hit("Song (Remix)", &["Artist"]),
            hit("Song (Live)", &["Artist"]),
            hit("Song (2011)", &["Artist"]),
        ];
        assert!(pick(&hits, &request("Artist", "Song")).is_none());
        // Нашей версии с пометкой версия без пометки не подходит.
        let hits = vec![hit("Song", &["Artist"])];
        assert!(pick(&hits, &request("Artist", "Song (Remix)")).is_none());
        let hits = vec![hit("Song (Remix)", &["Artist"])];
        assert!(pick(&hits, &request("Artist", "Song (Remix)")).is_some());
        // Безвредные пометки не мешают.
        let hits = vec![hit("Song", &["Artist"])];
        assert!(pick(&hits, &request("Artist", "Song (Remastered 2011)")).is_some());
        assert!(pick(&hits, &request("Artist", "Song (feat. Guest)")).is_some());
    }

    #[test]
    fn nothing_suitable_is_none() {
        let hits = vec![hit("Song", &["Artist"])];
        assert!(pick(&hits, &request("Artist", "Another")).is_none());
        assert!(pick(&hits, &request("Nobody", "Song")).is_none());
        assert!(pick(&[], &request("Artist", "Song")).is_none());
        let mut unreleased = hit("Song", &["Artist"]);
        unreleased.complete = false;
        assert!(pick(&[unreleased], &request("Artist", "Song")).is_none());
    }

    #[test]
    fn featured_artist_matches() {
        let mut feat = hit("Song", &["Main"]);
        feat.featured = vec!["Guest".to_owned()];
        assert!(pick(&[feat], &request("Guest", "Song")).is_some());
    }

    #[test]
    fn query_has_no_brackets_or_feat() {
        let query = search_query(&request("Artist, Other", "Song (Remix) feat. Guest"));
        assert_eq!(query, "song artist");
        assert_eq!(search_query(&request("", "")), "");
    }

    #[test]
    fn page_urls_are_checked() {
        assert!(is_page_url("https://genius.com/Artist-song-lyrics"));
        assert!(!is_page_url("http://genius.com/Artist-song-lyrics"));
        assert!(!is_page_url("https://evil.example/genius.com"));
        assert!(!is_page_url("https://genius.com.evil.example/x"));
        assert!(!is_page_url("https://user@genius.com/x"));
        assert!(!is_page_url("https://genius.com:8443/x"));
        assert!(!is_page_url("не адрес"));
    }

    #[test]
    fn token_prefers_config() {
        assert_eq!(token(Some("  abc  ")), "abc");
        assert_eq!(token(Some("   ")), DEFAULT_GENIUS_TOKEN);
        assert_eq!(token(None), DEFAULT_GENIUS_TOKEN);
    }

    #[test]
    fn extract_from_synthetic_page() {
        let html = concat!(
            "<html><body><div class=\"top\">не текст</div>",
            "<div data-lyrics-container=\"true\" class=\"c\">",
            "<div data-exclude-from-selection=\"true\"><div>Contributors</div><svg></svg></div>",
            "[Текст песни «Заглушка»]<br/>",
            "[Verse 1]<br>",
            "Первая <b>строка</b> &amp; слово<br/>",
            "<a href=\"/x\" data-ignore-on-click-outside=\"true\"><span class=\"s\">Вторая <i>строка</i></span></a>",
            "<span tabindex=\"0\" style=\"opacity:0\"></span><br/><br/><br/>",
            "<div class=\"inner\">Третья &#39;строка&#x27; &lt;3</div><br />",
            "</div>",
            "<div data-lyrics-container=\"true\"><div data-exclude-from-selection=\"true\">реклама</div></div>",
            "<div data-lyrics-container=\"true\">[Chorus]<BR>Четвёртая строка&nbsp;тут&#9731;</div>",
            "<footer>не текст</footer></body></html>",
        );
        let text = extract_lyrics(html).unwrap();
        assert_eq!(
            text,
            "Первая строка & слово\nВторая строка\n\nТретья 'строка' <3\n\nЧетвёртая строка тут\u{2603}"
        );
    }

    #[test]
    fn extract_handles_empty_and_broken_pages() {
        assert_eq!(extract_lyrics(""), None);
        assert_eq!(
            extract_lyrics("<html><body>This song is an instrumental</body></html>"),
            None
        );
        // Только шапка и метки.
        let only_marks = "<div data-lyrics-container=\"true\"><div data-exclude-from-selection=\"true\">x</div>[Intro]<br/>[Текст песни «x»]</div>";
        assert_eq!(extract_lyrics(only_marks), None);
        // Оборванная страница не роняет разбор.
        assert_eq!(
            extract_lyrics("<div data-lyrics-container=\"true\">Строка<br/>Ещё"),
            Some("Строка\nЕщё".to_owned())
        );
        assert_eq!(extract_lyrics("<div data-lyrics-container=\"true\""), None);
        assert_eq!(
            extract_lyrics("<div data-lyrics-container=\"true\">A<div"),
            Some("A".to_owned())
        );
    }

    #[test]
    fn entities_are_decoded_once() {
        assert_eq!(
            decode_entities("a &amp; b &lt; c &gt; d &quot;e&quot; &#39;f&#x27; &#1076;&#x44F;"),
            "a & b < c > d \"e\" 'f' дя"
        );
        // Двойное экранирование раскрывается только на один уровень.
        assert_eq!(decode_entities("&amp;lt;"), "&lt;");
        // Незнакомое и битое остаётся как есть.
        assert_eq!(
            decode_entities("&unknown; & &#xZZ; &#99999999999; AT&T; &"),
            "&unknown; & &#xZZ; &#99999999999; AT&T; &"
        );
    }

    #[test]
    fn status_errors_are_russian() {
        let LyricsError::Unavailable(text) = status_error(StatusCode::TOO_MANY_REQUESTS) else {
            return;
        };
        assert!(text.contains("ограничил"));
        let LyricsError::Unavailable(text) = status_error(StatusCode::BAD_GATEWAY) else {
            return;
        };
        assert!(text.contains("недоступен"));
        // Токена в тексте ошибок нет по построению: функция его не получает.
    }
}
