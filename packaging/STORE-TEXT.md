# Общие материалы Plastinka для каталогов и магазинов

Единая справочная база описаний, функций, отличий, тегов, ссылок, скриншотов и иконок для публикации **Plastinka** в каталогах программ.

---

## Обязательные правила именования и дисклеймер

- **Название приложения:** `Plastinka` (никогда не называть приложение «Яндекс Музыка»; упоминание «клиент Яндекс Музыки» допустимо только в описании).
- **Исполняемые файлы:** `Plastinka.exe` (Windows), `Plastinka` (Linux, macOS).
- **Идентификатор Android:** `ru.plastinka`.
- **Лицензия:** `GPL-3.0-or-later`.
- **Подписка:** для воспроизведения требуется активная подписка Яндекс Плюс пользователя.
- **Язык интерфейса:** русский (стоит явно указывать в англоязычных каталогах).
- **Обязательная строка во всех описаниях:**
  - RU: `Неофициальный клиент, не связан с ООО «Яндекс».`
  - EN: `Unofficial client, not affiliated with Yandex LLC.`

---

## Короткое описание (до 80 символов)

### С обязательной строкой про Яндекс (для полей вроде winget `ShortDescription`, Fastlane `short_description.txt`)

- **RU (десктоп / общее, 76 символов):**
  ```text
  Нативный плеер Яндекс Музыки. Неофициальный клиент, не связан с ООО «Яндекс»
  ```
- **RU (Android, 77 символов):**
  ```text
  Плеер Яндекс Музыки (Android). Неофициальный клиент, не связан с ООО «Яндекс»
  ```
- **EN (десктоп / общее, 78 символов):**
  ```text
  Native Yandex Music player. Unofficial client, not affiliated with Yandex LLC.
  ```
- **EN (Android, 79 символов):**
  ```text
  Yandex Music Android player. Unofficial client, not affiliated with Yandex LLC.
  ```

### Заголовочный вариант (если дисклеймер вынесен в полное описание рядом)

- **RU (58 символов):**
  ```text
  Быстрый нативный клиент Яндекс Музыки на Rust без Electron
  ```
- **EN (56 символов):**
  ```text
  Fast native Yandex Music client in Rust without Electron
  ```

---

## Длинное описание

### Русский (RU)

**Plastinka** — быстрый нативный клиент Яндекс Музыки для Windows, Linux, macOS и Android с открытым исходным кодом.

Десктопная версия написана на Rust с интерфейсом на `iced` + `wgpu`, без Electron и встроенного браузера: один исполняемый файл около 20 МБ (архив для Linux — ~10 МБ), запуск за полсекунды и в несколько раз меньший расход памяти и процессора по сравнению с официальным клиентом. Приложение для Android написано на Kotlin с использованием Jetpack Compose и Media3.

**Основные возможности:**
- **«Моя волна»:** бесконечный поток с настройками занятия, характера, настроения и языка, живой спектр звука вокруг обложки.
- **Коллекция и поиск:** «Мне нравится» с мгновенной локальной фильтрацией, плейлисты, альбомы, исполнители (включая «Ваш топ месяца» и «Встречали в Моей волне»), история прослушиваний и поиск по всему каталогу.
- **Плеер и тексты песен:** качество звука до FLAC без потерь, поток воспроизводится только в памяти без кэширования аудио на диск; полноэкранный плеер и боковая панель с синхронным текстом (Яндекс и запасной поиск в LRCLib, перемотка по клику на строку).
- **10-полосный эквалайзер:** от 32 Гц до 16 кГц (±12 дБ), 13 встроенных пресетов и пользовательские пресеты, автоматический предусилитель против перегрузки, нормализация громкости.
- **Темы и оформление:** 12 цветовых семейств в тёмном и светлом вариантах, следование системной теме, 8 акцентов и выбор произвольного цвета `#RRGGBB`, масштаб интерфейса 75–200 %.
- **Встроенные плагины без перезапуска:**
  - *FckCensor* — названия, обложки, исполнители и звук без цензуры по открытому списку FckCensorData, поиск explicit-версий и ручная замена на трек Яндекса или локальный файл;
  - *Slopless* — метки ИИ-треков по базе slopless.art и автопропуск;
  - *VibeColorizer* — окраска экрана «Моей волны» и спектра в цвет обложки;
  - *CopyTrackName* — копирование названия трека в настраиваемом формате;
  - *YandexMusicTime* — статистика времени прослушивания и серии дней на десктопе.
- **«Слушать вместе»:** синхронное воспроизведение между ПК и телефоном в одной локальной сети со сквозным шифрованием (ECDH P-256 + AES-256-GCM) и поправкой задержки для Bluetooth.
- **Копии недоступных треков:** автоматический поиск того же трека в другом релизе, если оригинал недоступен в регионе или убран.
- **Системная интеграция:** мини-плеер поверх окон (на Android — режим «картинка в картинке»), статус в Discord (на десктопе), медиаклавиши, SMTC (Windows), MPRIS (Linux), Now Playing (macOS), системный трей и автозапуск.
- **Скачивание по запросу:** сохранение выбранных треков, альбомов и плейлистов в папку пользователя с тегами и обложкой (FLAC без перекодирования, MP3, M4A) — только по явному нажатию и при активной подписке.
- **Приватность и безопасность:** вход через Яндекс ID по коду устройства (программа не видит пароль), токен хранится только в системном хранилище секретов (Windows Credential Manager, Secret Service, Keychain, Android Keystore) и отправляется только на серверы Яндекса; телеметрии и аналитики нет.

Для воспроизведения требуется активная подписка Яндекс Плюс пользователя. Интерфейс на русском языке.

Неофициальный клиент, не связан с ООО «Яндекс».

### English (EN)

**Plastinka** is a fast, native, open-source client for Yandex Music on Windows, Linux, macOS, and Android.

The desktop app is written in Rust using `iced` and `wgpu`, with no Electron or bundled browser: a single ~20 MB binary (~10 MB compressed archive on Linux), sub-second startup, and significantly lower memory and CPU usage compared to the official Electron client. The Android app is written natively in Kotlin with Jetpack Compose and Media3.

**Key features:**
- **My Wave:** endless personalized radio with activity, character, mood, and language settings, plus a live audio spectrum around the cover art.
- **Library & Search:** Liked tracks with instant local filtering, playlists, albums, artists (including Monthly Top and artists discovered in My Wave), listening history, and full catalog search.
- **Playback & Synced Lyrics:** audio streaming up to lossless FLAC kept strictly in memory with no audio disk cache; full-screen player and side panel with time-synced lyrics (Yandex + LRCLib fallback, click a line to seek).
- **10-Band Equalizer:** 32 Hz to 16 kHz (±12 dB), 13 built-in presets plus custom user presets, automatic anti-clipping preamp, and loudness normalization.
- **Themes & Customization:** 12 color families in both dark and light modes, system theme tracking, 8 accent presets plus custom `#RRGGBB` color picker, and 75–200% UI scaling.
- **Built-in Plugins (no restart required):**
  - *FckCensor* — uncensored track titles, covers, artists, and audio via FckCensorData, automatic explicit-version lookup, or manual replacement with a Yandex track or local audio file;
  - *Slopless* — AI-music labels via slopless.art and automatic skipping in queues;
  - *VibeColorizer* — dynamically tints My Wave and the spectrum visualizer to match the album cover;
  - *CopyTrackName* — customizable track name copying (`{artist}`, `{title}`, `{album}`);
  - *YandexMusicTime* — desktop listening time statistics and daily streaks.
- **Listen Together:** synchronized playback between desktop and Android over the local network with end-to-end encryption (ECDH P-256 + AES-256-GCM) and Bluetooth latency compensation.
- **Copies of Unavailable Tracks:** automatically finds and plays the same track from an alternate release when the original is unavailable in your region.
- **System Integration:** always-on-top mini player (Picture-in-Picture on Android), Discord Rich Presence (desktop), media keys, Windows SMTC, Linux MPRIS, macOS Now Playing, system tray, and autostart.
- **Explicit Downloads:** user-triggered download of tracks, albums, and playlists to a chosen folder with tags and cover art (lossless FLAC without re-encoding, MP3, M4A) — only on explicit user action and with an active subscription.
- **Privacy & Security:** device-code sign-in via Yandex ID (the app never sees your password); token is stored solely in the OS keychain (Windows Credential Manager, Secret Service, Keychain, Android Keystore) and sent only to Yandex servers; zero telemetry or analytics.

Requires your own active Yandex Plus subscription. Currently, the app interface is in Russian.

Unofficial client, not affiliated with Yandex LLC.

---

## Полный список функций (по README, `docs/FEATURES.md`, `docs/ANDROID.md`)

1. **Воспроизведение и звук**
   - Потоковая загрузка и воспроизведение исключительно в памяти (`symphonia` + `rodio` на десктопе, `Media3` + буфер в памяти на Android), без записи аудиокэша на диск.
   - Выбор качества: «Превосходное» (FLAC без потерь), «Оптимальное» (по умолчанию), «Экономичное».
   - 10-полосный эквалайзер (32 Гц – 16 кГц, ±12 дБ), 13 встроенных пресетов, до 32 пользовательских пресетов, автоматический предусилитель, нормализация громкости (`r128`, -14 LUFS).
   - Устойчивость к обрывам сети: до 5 повторов с того же места (HTTP Range), перемотка вперёд за пределы загруженного буфера, автоматический пропуск сломанных треков, замена недоступных треков копиями из других релизов.
2. **«Моя волна» и тексты песен**
   - Настройки волны: занятие, характер, настроение, язык; обратная связь и дизлайки.
   - Живой круговой спектр звука и полосовой спектр под плеером (отключаемый).
   - Полноэкранный плеер с размытой обложкой и синхронным текстом песен (Яндекс + LRCLib), перемоткой по щелчку на строку.
   - Панели «Текст песни» и «Очередь» (на десктопе — выдвижная панель 360 px, на Android — нижний лист).
3. **Каталог и коллекция**
   - «Мне нравится» с мгновенным локальным поиском по названию и исполнителю.
   - «Плейлисты» (персональные подборки «Собираем для вас», созданные и понравившиеся), «Альбомы» («Новые релизы» и понравившиеся), «Исполнители» («Ваш топ месяца» с изменением позиций и временем прослушивания, «Встречали в Моей волне», «Вам понравились»).
   - Страницы альбомов, плейлистов и исполнителей (популярные треки, все треки с постраничной подгрузкой, дискография, лайк исполнителя).
   - «История» прослушиваний с группировкой по дням и источникам.
   - Глобальный поиск с вкладками: треки, альбомы, исполнители, плейлисты.
4. **Интерфейс и настройка**
   - 12 тем оформления (Классика, Графит, Кофе, Сланец, Полночь, Океан, Лес, Матча, Янтарь, Закат, Сакура, Бархат), каждая в тёмном и светлом вариантах + режим «Как в системе».
   - 8 встроенных акцентов + палитра произвольного цвета `#RRGGBB` с адаптацией контраста в светлой теме.
   - Масштаб интерфейса 75–200 % на десктопе, поиск по всем разделам настроек, кнопка «Сбросить всё».
   - Нативное управление жестами и свайпами в Android-версии.
5. **Встроенные плагины**
   - `FckCensor` (на десктопе включён по умолчанию, на Android включается в настройках): названия, обложки и звук без цензуры, поиск explicit-версий, ручная замена на другой трек или локальный файл.
   - `Slopless`: метки ИИ-музыки и автопропуск, опциональное «Не нравится» (только после явного подтверждения пользователем).
   - `VibeColorizer`: адаптивный цвет «Моей волны» и спектра под обложку.
   - `CopyTrackName`: копирование названия с настраиваемым шаблоном.
   - `YandexMusicTime` (десктоп): учёт времени реального воспроизведения, серия дней, таймер в заголовке окна, экран «Статистика», экспорт/импорт JSON.
6. **Синхронизация, система и безопасность**
   - «Слушать вместе»: совместное управление воспроизведением между своими устройствами в локальной сети (mDNS `_plastinka._tcp`, порт 47800, ECDH P-256 + AES-256-GCM, компенсация задержки −500…+500 мс).
   - Мини-плеер поверх всех окон (320×440 или 420×132 на десктопе; режим PiP 16:9 на Android).
   - Discord Rich Presence (локальный IPC без сторонних крейтов, только десктоп).
   - Системный плеер и медиаклавиши: SMTC (Windows), MPRIS через `zbus` (Linux), Now Playing (macOS), Media3-уведомление (Android).
   - Системный трей (`tray-icon`), флаг `--tray`, автозапуск, добровольное автообновление из GitHub Releases (на десктопе).
   - Хранение токена строго в системном хранилище (Windows Credential Manager, Secret Service, macOS Keychain, Android Keystore), проверка подписки Яндекс Плюс до запуска плеера, локальный отчёт о сбое в Android.

---

## Отличия от аналогов

1. **Без Electron — нативная скорость и размер:**
   - Написана на Rust (`iced` + `wgpu` на видеокарте) для десктопа и Kotlin + Jetpack Compose + Media3 для Android.
   - Предварительный замер на Windows 11 (Ryzen 5 7500F, 60-секундный сценарий) против официального Electron-клиента Яндекс Музыки:
     - размер на диске: **19 МБ** против 504 МБ (`Plastinka.exe` — 20,8 МБ, Linux-архив — 10,0 МБ);
     - процессов: **1** против 6;
     - память в Диспетчере задач: **132 МБ** против 736 МБ;
     - средняя нагрузка на CPU: **0,65 %** против 4,7 %;
     - время появления окна: **0,55 с** против 1,0 с.
2. **Все четыре платформы:** единый проект для **Windows, Linux, macOS и Android** с синхронизацией «Слушать вместе» между компьютером и телефоном.
3. **Нативный Linux из коробки:** одна сборка (`glibc 2.35+`) работает под Wayland и X11 на Arch/CachyOS, Fedora, openSUSE, Ubuntu, Debian, с поддержкой MPRIS и Secret Service.
4. **Функции, которых нет в официальном клиенте:** встроенные плагины (*FckCensor*, *Slopless*, *VibeColorizer*, *CopyTrackName*, *YandexMusicTime*), 10-полосный эквалайзер с авто-предусилителем, 12 тем в светлом и тёмном вариантах + свой акцент, запасной поиск синхронных текстов в LRCLib, автоподбор копий недоступных треков, мини-плеер, Discord Rich Presence, явное скачивание в выбранную папку в оригинальном FLAC/MP3/M4A.
5. **Прозрачность и открытый код:** GPL-3.0-or-later, токен не покидает системное хранилище и серверы Яндекса, звук не кэшируется на диск, в приложении нет телеметрии.

---

## Теги и категории

- **Категории (для каталогов):** Music Player, Music Streaming, Audio Player, Multimedia (`AudioVideo;Audio;Player;`).
- **Теги (EN):** `yandex-music`, `music-player`, `music-streaming`, `rust`, `iced`, `wgpu`, `android`, `jetpack-compose`, `linux`, `windows`, `macos`, `open-source`, `gplv3`, `equalizer`, `synced-lyrics`, `flac`, `discord-rpc`, `mpris`, `no-electron`.
- **Теги (RU):** `яндекс-музыка`, `музыкальный-плеер`, `аудиоплеер`, `стриминг`, `rust`, `linux`, `windows`, `macos`, `android`, `открытый-код`, `эквалайзер`, `тексты-песен`, `без-electron`.

---

## Ссылки

- **Репозиторий (GitHub):** https://github.com/welcomeforalone/plastinka-yamusic-rust
- **Сайт (RU):** https://welcomeforalone.github.io/plastinka-yamusic-rust/
- **Сайт (EN):** https://welcomeforalone.github.io/plastinka-yamusic-rust/en/
- **Все релизы:** https://github.com/welcomeforalone/plastinka-yamusic-rust/releases
- **Последний релиз (latest):** https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest
- **Текущий релиз v1.0.0:** https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/tag/v1.0.0
- **Прямые ссылки на файлы последнего релиза:**
  - Windows (portable): https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest/download/Plastinka.exe
  - Linux x86_64: https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest/download/plastinka-linux-x86_64.tar.gz
  - macOS (Universal): https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest/download/plastinka-macos.zip
  - Android: https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest/download/plastinka-android.apk
  - Контрольные суммы: https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/latest/download/SHA256SUMS.txt
- **Issues (баги и предложения):** https://github.com/welcomeforalone/plastinka-yamusic-rust/issues
- **Безопасность:** https://github.com/welcomeforalone/plastinka-yamusic-rust/blob/main/SECURITY.md
- **Лицензия:** https://github.com/welcomeforalone/plastinka-yamusic-rust/blob/main/LICENSE
- **Подробности о функциях:** https://github.com/welcomeforalone/plastinka-yamusic-rust/blob/main/docs/FEATURES.md
- **Установка в Linux:** https://github.com/welcomeforalone/plastinka-yamusic-rust/blob/main/docs/INSTALL-LINUX.md

---

## Скриншоты (из `docs/screenshots/`)

Подобраны **5 основных скриншотов** (плюс запасные), показывающих ключевые возможности интерфейса:

1. `docs/screenshots/wave-vibe.webp` (`1600×1000`, WebP) — **«Моя волна» с живым спектром и VibeColorizer** (подстройка цвета экрана под обложку, таймер прослушивания в заголовке, нижний плеер).
2. `docs/screenshots/fullscreen.webp` (`1600×1000`, WebP) — **Полноэкранный плеер с синхронным текстом песни** (размытая обложка на фоне, выделение текущей строки, источник текста).
3. `docs/screenshots/equalizer.webp` (`1600×1000`, WebP) — **10-полосный эквалайзер** (пресеты, предусилитель, поиск по настройкам).
4. `docs/screenshots/themes.webp` (`1600×1000`, WebP) — **12 тем, светлый/тёмный режим, акценты и масштаб**.
5. `docs/screenshots/plugins.webp` (`1600×1000`, WebP) — **Встроенные плагины** (*FckCensor*, *Slopless*, *CopyTrackName*, *VibeColorizer*, *YandexMusicTime*).

*Дополнительно в запасе:*
- `docs/screenshots/wave.webp` (`1600×1000`, WebP) — «Моя волна» в фирменной классической чёрно-красной теме;
- `docs/screenshots/liked-light.webp` (`1600×1000`, WebP) — список «Мне нравится» в светлой теме;
- `docs/screenshots/social-preview.png` (`1280×640`, PNG) — промо-баннер для превью и обложек карточек.

### Проверка форматов и размеров для каталогов

- **Десктоп:** все перечисленные 5 скриншотов в `docs/screenshots/` имеют размер `1600×1000` (соотношение `16:10`) и формат `.webp`. Многие каталоги (включая **AlternativeTo** и **Flathub / AppStream**) требуют или ожидают формат **PNG/JPEG** (а Flathub также предпочитает `16:9` или точный снимок окна в PNG). Нужна конвертация выбранных скриншотов в `.png` (и при желании подгонка под `16:9` для площадок, где это требуется).
- **Android:** мобильных скриншотов телефона (для **IzzyOnDroid** и **F-Droid**, `fastlane/metadata/android/*/images/phoneScreenshots/`) в `docs/screenshots/` и `android/` сейчас **нет**.

---

## Иконки PNG (256×256 и 512×512)

Проверка репозитория и опубликованного релиза `v1.0.0` (`https://github.com/welcomeforalone/plastinka-yamusic-rust/releases/tag/v1.0.0`):

- **В ассетах релиза `v1.0.0` на GitHub** отдельные PNG-файлы иконок (`256×256` и `512×512`) **отсутствуют** (там только `Plastinka.exe`, `plastinka-linux-x86_64.tar.gz`, `plastinka-macos.zip`, `plastinka-android.apk`, их `.sha256` и `SHA256SUMS.txt`).
- **В репозитории и внутри `plastinka-linux-x86_64.tar.gz`:**
  - `assets/app/plastinka.png` — есть, `256×256` RGBA PNG;
  - `assets/app/plastinka.svg` — векторный исходник (`viewBox="0 0 256 256"`);
  - `assets/app/plastinka.ico` — набор `16..256` px;
  - `assets/app/make_icon.py` — скрипт генерации на Pillow (рисует в `2048×2048` и уменьшает до `256×256` через `Image.LANCZOS`);
  - отдельного файла PNG **`512×512` нет ни в релизе, ни в репозитории**.
