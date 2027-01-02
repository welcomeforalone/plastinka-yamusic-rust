# Выпуск релиза

Один тег `vX.Y.Z` — один релиз. Обычно он общий для Windows, Linux, macOS и
Android, но бывает [релиз только для ПК](#релиз-только-для-пк), без APK.

## Что выходит в релизе

| Файл | Платформа |
|---|---|
| `Plastinka.exe` | Windows, без архива |
| `plastinka-linux-x86_64.tar.gz` | Linux x86_64, любой дистрибутив |
| `plastinka-linux-x86_64.pkg.tar.zst` | Arch, CachyOS, Manjaro (pacman) |
| `plastinka-linux-x86_64.deb` | Ubuntu, Debian и производные |
| `plastinka-linux-x86_64.rpm` | Fedora |
| `plastinka-steam-deck.zip` | Steam Deck, плагин для Decky Loader ([STEAM-DECK.md](STEAM-DECK.md)) |
| `plastinka-macos.zip` | macOS (Apple Silicon и Intel), внутри `Plastinka.app` |
| `plastinka-android.apk` | Android |
| `<файл>.sha256` у каждого файла | контрольная сумма файла |
| `<файл>.sig` у каждого файла | подпись Ed25519 для автообновления (см. «Подпись обновлений») |
| `SHA256SUMS.txt` | контрольные суммы всех файлов |

Имена файлов неизменны: по ним ищет встроенное автообновление и ссылки
`releases/latest/download/…` из документации. Менять их можно только вместе с
кодом автообновления и документацией.

Пакеты pacman, deb, rpm и плагин Steam Deck собирает `build-linux.yml` из готового бинарника
(см. `docs/BUILDING.md`): версию берёт из `Cargo.toml`, PKGBUILD — из
`packaging/aur/plastinka-bin`. Job `arch-package` падает, если закоммиченный
`.SRCINFO` не соответствует своему PKGBUILD.

После публикации релиза обновить манифесты, которые ссылаются на файлы
конкретной версии: `pkgver` и `sha256sums` в `packaging/aur/*/PKGBUILD` и
`.SRCINFO` (по ним ставят через `makepkg`), папку версии в
`packaging/winget` и PR в `microsoft/winget-pkgs`. Bucket Scoop
(`welcomeforalone/scoop-plastinka`) обновляется сам через Excavator.

## Подготовка версии

Версия одна на все платформы (исключение — релиз только для ПК, ниже):

- `version` в `Cargo.toml` и тот же номер в `Cargo.lock` (после правки
  `cargo update -p plastinka --offline` или любая сборка; CI собирает с
  `--locked`);
- `versionName` (тот же номер) и `versionCode` (+1 на каждый релиз) в
  `android/app/build.gradle.kts`;
- запись версии первой в `assets/changelog/changelog.json`: дата и
  короткие пункты для людей. `all` — общие, `pc` — только ПК, `android` —
  только телефон. Из этого файла берутся «Настройки → Что нового» и окно
  после обновления на ПК и Android, а также раздел «Что нового» в заметках
  релиза.

`release.yml` сверяет эти значения с тегом и останавливается при расхождении.

## Релиз только для ПК

Когда в телефоне ничего не менялось, APK не выпускают. Признак такого релиза:
в первой записи `changelog.json` есть только `pc` (нет `all` и `android`).

- `versionName` и `versionCode` не меняются. `release.yml` проверяет, что
  `versionName` отличается от версии тега и совпадает с одной из прежних
  записей `changelog.json`.
- Job `android` пропускается, APK не собирается, в заметках релиза — ссылка на
  последнюю версию для Android.
- Сайт сам берёт APK из последнего релиза, где он есть.
- Ссылки `releases/latest/download/plastinka-android.apk` перестают работать.
  В `README.md` и `packaging/STORE-TEXT.md` поставить ссылку на APK конкретной
  версии (`releases/download/vX.Y.Z/…`), а при следующем общем релизе вернуть
  `releases/latest/download/…`.
- Установленный Android-клиент всё равно увидит новую версию, но файла для
  него в релизе нет.

## Бета

Тот же тег `vX.Y.Z` и тот же черновик, но публикуется как pre-release:
`gh release edit vX.Y.Z --draft=false --prerelease --latest=false`. Бету не
предлагает автообновление, её не берут сайт с зеркалом и Scoop. Всё хорошо —
снять пометку (`--prerelease=false --latest`), те же файлы станут обычным
релизом. Нужны исправления — следующий номер: у тех, кто поставил бету, версия
уже X.Y.Z, и другая сборка с тем же номером им не предложится.

## Выпуск

1. Закоммитить изменения в `main`. В `main` пушат и другие участники: перед
   тегом `git fetch` и сверить `git log main..origin/main`.
2. Поставить тег: `git tag -a vX.Y.Z -m "Plastinka X.Y.Z"`.
3. Отправить ветку и тег: `git push origin main` и `git push origin vX.Y.Z`.
4. Workflow `release.yml` проверит версии, соберёт платформы и создаст
   черновик релиза «Plastinka X.Y.Z».
5. Проверить черновик: все файлы на месте, `SHA256SUMS.txt` и файлы `.sig`
   есть, отпечаток APK виден в логе job `android` (шаг «Verify signature»;
   в релизе только для ПК этого job нет).
6. Раздел «Что нового» в черновике уже собран из `changelog.json`:
   проверить текст и опубликовать релиз вручную.
7. После публикации workflow `pages.yml` сам пересоберёт сайт: версия на
   нём — последний опубликованный релиз. Туда же он положит зеркало релиза:
   `latest.json` и `dl/<тег>/` с файлами, их суммами и подписями (APK — в папке
   релиза, где он есть). Оттуда
   приложение обновляется, когда GitHub не отвечает. Проверить:
   `curl https://welcomeforalone.github.io/plastinka-yamusic-rust/latest.json`
   показывает новый тег.

## Сайт

Страницы лежат в `site/` (`index.html` — русская, `en/index.html` —
английская), скриншоты берутся из `docs/screenshots`. Сайт публикуется на
GitHub Pages workflow `pages.yml` при изменении этих файлов в `main`, после
выхода релиза и вручную (`gh workflow run pages.yml`). Окружение
`github-pages` пускает публикацию только из `main`. Поэтому на событии
релиза (оно идёт на теге) workflow ничего не собирает, а перезапускает
себя на `main`. Собрать локально:
`sh site/build.sh _site http://localhost:8000 1.0.4 1.0.3` (последнее — версия
Android), затем открыть `_site` любым статическим сервером. Счётчиков и аналитики на сайте нет.

## Повторная сборка

`gh workflow run release.yml -f tag=vX.Y.Z` — черновик обновится (файлы
заменятся, заметки останутся). Опубликованный релиз workflow не трогает и
завершается ошибкой.

## Сборки по push в main

Каждый push в `main` собирает платформы по отдельным workflow
(`build-*.yml`). Результат — артефакты на 30 дней, в релиз они не попадают.

## Безопасность CI

- Все actions закреплены хешем коммита, рядом в комментарии версия
  (`actions/checkout@<40 hex> # v4.4.0`). Так перезапись тега в чужом
  репозитории не подменит код сборки, которая подписывает релиз. Обновлять
  так: `gh api repos/<владелец>/<репо>/git/ref/tags/<тег>`. Если там
  `"type": "tag"`, нужен ещё запрос `gh api repos/<владелец>/<репо>/git/tags/<sha>`,
  из него берётся `object.sha`. Этот хеш ставим в `uses:`, тег пишем в
  комментарий. У `dtolnay/rust-toolchain` версия Rust берётся из ссылки,
  поэтому при хеше нужен `with: toolchain: stable`.
- `audit.yml` проверяет `Cargo.lock` по базе RustSec (`cargo audit`): при
  изменении зависимостей и раз в неделю. Найденная уязвимость роняет
  проверку. Обновить крейт: `cargo update -p <крейт>`. Если исправления ещё
  нет, решение и причину записать в `.cargo/audit.toml` (`ignore`).

## Подпись обновлений (ПК)

Автообновление Windows и Linux ставит файл, только если его подпись Ed25519
сходится с открытым ключом, вшитым в программу (`UPDATE_PUBLIC_KEY` в
`src/update.rs`). Сумма `.sha256` из того же релиза защищает только от битого
файла; подпись защищает от подмены файлов в релизе, если кто-то получит доступ
к аккаунту GitHub, но не к ключу.

Что подписывается: строка `plastinka-update\n<тег>\n<имя файла>\n<sha256>\n`
(тег как в релизе, например `v1.2.3`; хеш — 64 hex в нижнем регистре). Тег в
подписи не даёт выдать старую подписанную сборку за новую версию. Подпись —
64 байта в файле `<имя файла>.sig`. Подписывает шаг «Sign files» в
`release.yml`. Без секрета или с ключом, который не совпадает с вшитым, он
останавливает релиз.

Секрет GitHub Actions `UPDATE_SIGNING_KEY` — закрытый ключ Ed25519 в PEM.
Ключ хранит владелец проекта, в репозитории его нет. Резервная копия
обязательна: без ключа установленные программы не примут обновление
автоматически, только по ссылке на страницу релиза.

Создать ключ и задать секрет (OpenSSL 3, например из Git Bash):

```sh
openssl genpkey -algorithm ed25519 -out plastinka-update.pem
gh secret set UPDATE_SIGNING_KEY < plastinka-update.pem
# открытый ключ (64 hex) — в UPDATE_PUBLIC_KEY в src/update.rs
openssl pkey -in plastinka-update.pem -pubout -outform DER | tail -c 32 | od -An -tx1 | tr -d ' \n'
```

Проверить файл релиза вручную (`<тег>` и `<файл>` подставить):

```sh
# открытый ключ из src/update.rs → PEM (префикс — заголовок DER для Ed25519)
printf '302a300506032b6570032100%s' <UPDATE_PUBLIC_KEY> | xxd -r -p > update.pub.der
openssl pkey -pubin -inform DER -in update.pub.der -out update.pub.pem
hash="$(sha256sum <файл> | cut -d' ' -f1)"
printf 'plastinka-update\n%s\n%s\n%s\n' <тег> <файл> "$hash" > msg
openssl pkeyutl -verify -rawin -pubin -inkey update.pub.pem -in msg -sigfile <файл>.sig
```

Смена ключа: новый открытый ключ — в `src/update.rs`, новый секрет — в
GitHub. Программы со старым ключом новый релиз сами не поставят: покажут
ссылку на страницу релиза, и пользователь скачает его вручную. Дальше
обновления пойдут уже с новым ключом.

## Подпись Android

Ключ подписи хранит владелец проекта, в репозитории его нет. Резервная копия
обязательна: без этого ключа обновления APK не встанут поверх установленного.

Секреты GitHub Actions:

- `ANDROID_KEYSTORE_BASE64` — keystore в base64;
- `ANDROID_KEYSTORE_PASSWORD` — пароль хранилища;
- `ANDROID_KEY_ALIAS` — имя ключа;
- `ANDROID_KEY_PASSWORD` — пароль ключа.

Как задать:

```sh
base64 -w0 plastinka-release.jks | gh secret set ANDROID_KEYSTORE_BASE64
gh secret set ANDROID_KEYSTORE_PASSWORD
gh secret set ANDROID_KEY_ALIAS
gh secret set ANDROID_KEY_PASSWORD
```

Для паролей `gh secret set ИМЯ` без `--body` спросит значение из stdin, так оно
не попадёт в историю командной строки.

Отпечаток SHA-256 сертификата подписи:

```
ef5e8c87698a9fe5533dcda15789227ce6e42acd6c55e1f9c65d3caad1c576fa
EF:5E:8C:87:69:8A:9F:E5:53:3D:CD:A1:57:89:22:7C:E6:E4:2A:CD:6C:55:E1:F9:C6:5D:3C:AA:D1:C5:76:FA
```

Проверить у скачанного APK (`apksigner` входит в Android SDK build-tools):

```sh
apksigner verify --print-certs plastinka-android.apk
```

Значение в строке `certificate SHA-256 digest` (в зависимости от версии
`apksigner` она начинается с `Signer #1` или `V2 Signer:`) должно совпасть с
отпечатком выше.
Тот же отпечаток workflow `build-android.yml` сверяет при каждой сборке.

При смене ключа поменять отпечаток в `build-android.yml` (переменная
`ANDROID_CERT_SHA256`) и в этом файле. Пользователям придётся переустановить
приложение: обновление поверх APK с другой подписью Android не примет.

## Локальная release-сборка APK

Подпись задаётся файлом `android/keystore.properties` (по образцу
`android/keystore.properties.example`) или переменными окружения
`ANDROID_KEYSTORE_PATH`, `ANDROID_KEYSTORE_PASSWORD`, `ANDROID_KEY_ALIAS`,
`ANDROID_KEY_PASSWORD`. Без них release-сборка получится неподписанной
(`app-release-unsigned.apk`). Debug-сборке ключ не нужен.

## macOS

Бандл `Plastinka.app` подписан ad-hoc, без нотаризации, поэтому при первом
запуске Gatekeeper предупредит о неизвестном разработчике. Открыть можно так:
«Системные настройки → Конфиденциальность и безопасность → Всё равно
открыть», либо в терминале:

```sh
xattr -dr com.apple.quarantine Plastinka.app
```
