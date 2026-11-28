# AlternativeTo — подготовка карточки Plastinka

Материалы для добавления **Plastinka** в каталог [AlternativeTo](https://alternativeto.net/).

> **Статус имени в каталоге:** по поиску на `alternativeto.net` приложения **Plastinka** нет (имя свободно).

---

## Данные для формы

### Основные поля

- **Name (Название):** `Plastinka`
  *(Не добавлять «Yandex Music» в название — только в описании.)*
- **Website (Официальный сайт):** `https://welcomeforalone.github.io/plastinka-yamusic-rust/`
- **Source Code / Repository (GitHub):** `https://github.com/welcomeforalone/plastinka-yamusic-rust`
- **Download / Releases:** `https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest`
- **License / Pricing (Лицензия):** `Open Source` (`GPL-3.0-or-later` / `GNU GPLv3`) — `Free`
- **Platforms (Платформы):**
  - `Windows`
  - `Linux`
  - `Mac` (macOS — Apple Silicon и Intel)
  - `Android`
- **Category / Application Type (Категория):**
  - Основная категория каталога: `Audio & Music`
  - Типы / подкатегории: `Audio Player`, `Music Streaming Service` (в форме — `Music Player` / `Music Streaming`)
- **App Language (Язык интерфейса):** Russian (`Русский`)

### Короткое описание / Tagline (EN, 78 символов)

```text
Native Yandex Music player. Unofficial client, not affiliated with Yandex LLC.
```

### Полное описание для формы (EN)

*В AlternativeTo описания пишутся нейтрально, по делу, без рекламных лозунгов. Обязательный дисклеймер включён.*

```text
Plastinka is a fast, native, open-source client for Yandex Music on Windows, Linux, macOS, and Android.

The desktop application is written in Rust with a GPU-accelerated interface (iced + wgpu) and no Electron or bundled browser, shipping as a single ~20 MB executable (~10 MB archive on Linux) with sub-second startup and low memory usage. The Android client is built natively in Kotlin using Jetpack Compose and Media3.

Key features:
- My Wave personalized radio with activity, character, mood, and language settings, plus a live audio spectrum visualizer.
- Full library access: Liked tracks with instant local search, playlists, albums, artists (including Monthly Top), listening history, and catalog search.
- Lossless FLAC, AAC, and MP3 streaming kept strictly in memory with no audio disk cache.
- 10-band equalizer (32 Hz – 16 kHz) with 13 built-in presets, custom user presets, automatic anti-clipping preamp, and loudness normalization.
- Full-screen player and side panel with time-synced lyrics from Yandex Music and LRCLib fallback.
- 12 themes in dark and light variants, system theme tracking, custom accent colors, and 75–200% UI scaling.
- Built-in plugins (no restart required): FckCensor (uncensored titles, covers, and explicit audio/manual track replacement), Slopless (AI-music labels and skipping), VibeColorizer (cover-tinted UI), CopyTrackName, and YandexMusicTime (listening statistics).
- Listen Together: end-to-end encrypted synchronized playback between PC and phone on the local network (ECDH P-256 + AES-256-GCM).
- Automatic fallback copies for tracks unavailable in your region, always-on-top mini player (Picture-in-Picture on Android), Discord Rich Presence, media keys, Windows SMTC, Linux MPRIS, and explicit user-triggered downloads with tags.
- Privacy-focused: device-code login via Yandex ID (the app never sees your password); tokens are stored only in the OS keychain (Windows Credential Manager, Secret Service, macOS Keychain, Android Keystore) with zero telemetry or analytics.

Requires your own active Yandex Plus subscription. Currently, the app interface is in Russian.

Unofficial client, not affiliated with Yandex LLC.
```

### Features / Tags (Теги и ключевые функции)

В форме AlternativeTo теги и особенности добавляются по одному:

- `yandex-music`
- `music-player`
- `music-streaming`
- `audio-player`
- `rust`
- `no-electron`
- `open-source`
- `equalizer`
- `synced-lyrics`
- `flac`
- `discord-rich-presence`
- `mpris`
- `lightweight`
- `cross-platform`

### Alternative to (Альтернатива для)

Обязательно привязать **Plastinka** как альтернативу к следующим программам:

1. **Yandex Music** (`https://alternativeto.net/software/yandex-music/`) — официальный сервис и клиент Яндекс Музыки.
2. **Spotube** (`https://alternativeto.net/software/spotube/`) — открытый кроссплатформенный стриминг-клиент без официальной оболочки.
3. **Cassette** (*Cassette - Yandex Music Client* в каталоге AlternativeTo) — открытый GTK/Adwaita-клиент Яндекс Музыки для Linux.
4. *(Опционально)* **YaYmp** — ещё один неофициальный десктопный клиент Яндекс Музыки в каталоге AlternativeTo.

### Иконка и скриншоты для загрузки

- **Иконка / Логотип:** `assets/app/plastinka.png` (`256×256` PNG; при необходимости можно экспортировать `512×512` PNG через `assets/app/make_icon.py`).
- **Скриншоты:** в `docs/screenshots/` лежат файлы `1600×1000` в формате `.webp`. Веб-форма AlternativeTo обычно требует **PNG** или **JPEG**, поэтому перед загрузкой выбранные 3–5 скриншотов (`wave-vibe`, `fullscreen`, `equalizer`, `themes`, `plugins`) нужно пересохранить в PNG/JPG (или также добавить `docs/screenshots/social-preview.png` `1280×640` PNG).

---

## Пошаговая инструкция для отправки (делает пользователь)

> **Проверка ссылки `https://alternativeto.net/software/new/`:** при прямом запросе `alternativeto.net` защищён Cloudflare (требует браузерную проверку). По справке AlternativeTo прямая ссылка `/software/new/` в актуальной версии сайта заменена на пункт меню профиля или `/manage-item` (иногда `/software/add`), поэтому надёжнее открывать форму из личного кабинета после входа.

1. Откройте [https://alternativeto.net/](https://alternativeto.net/) в браузере и войдите в свой аккаунт (либо зарегистрируйтесь и **подтвердите email** — без этого форма добавления недоступна; для совсем новых аккаунтов на сайте может действовать антиспам-задержка ~7 дней).
2. Нажмите на **значок вашего профиля** в правом верхнем углу и выберите **«Suggest new application»** (если хотите проверить старую прямую ссылку, попробуйте `https://alternativeto.net/software/new/` или `https://alternativeto.net/manage-item` уже будучи авторизованным).
   - *Запасной способ:* откройте страницу [Yandex Music на AlternativeTo](https://alternativeto.net/software/yandex-music/), нажмите **«Contribute to this page» → «Suggest Alternatives»** и выберите добавление нового приложения, которого ещё нет в каталоге.
3. Заполните поля из раздела **«Данные для формы»** выше:
   - название: `Plastinka`;
   - сайт: `https://welcomeforalone.github.io/plastinka-yamusic-rust/`;
   - платформы: `Windows`, `Linux`, `Mac`, `Android`;
   - лицензия: `Open Source` (`GPL-3.0`), `Free`;
   - категория: `Audio & Music` / `Music Streaming` / `Audio Player`;
   - описание (английский текст со строкой `Unofficial client, not affiliated with Yandex LLC.`);
   - теги и логотип/скриншоты (PNG/JPG).
4. В разделе **«Alternative to»** добавьте: `Yandex Music`, `Spotube`, `Cassette` (и по желанию `YaYmp`).
5. Отправьте форму (**Submit**) и дождитесь проверки модераторами (обычная очередь может занимать от нескольких дней до нескольких недель).
6. **После одобрения карточки:**
   - откройте страницы [Yandex Music](https://alternativeto.net/software/yandex-music/), [Spotube](https://alternativeto.net/software/spotube/) и страницу `Cassette` — проверьте через «Suggest Alternatives», что **Plastinka** связана со всеми тремя;
   - на странице самой **Plastinka** при желании запросите **Developer access** (права официального разработчика), чтобы обновлять описание и скриншоты без долгого ожидания модерации.
