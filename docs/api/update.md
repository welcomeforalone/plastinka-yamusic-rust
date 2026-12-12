# Автообновление десктопа: спецификация запросов

Источник — релизы GitHub-репозитория `UPDATE_REPO` (`src/update.rs`). Все запросы
без токена (ни Яндекса, ни GitHub). Код других проектов не переносился; факты об
API GitHub — из официальной документации REST API.

## `GET https://api.github.com/repos/{UPDATE_REPO}/releases/latest`

- Заголовки: `Accept: application/vnd.github+json`,
  `X-GitHub-Api-Version: 2022-11-28`, `User-Agent: Plastinka/<версия>`.
- Нужные поля ответа (остальные игнорируются):

```json
{
  "tag_name": "v0.0.6",
  "html_url": "https://github.com/<repo>/releases/tag/v0.0.6",
  "name": "Версия 0.0.6",
  "draft": false,
  "prerelease": false,
  "assets": [
    {"name": "Plastinka.exe", "size": 36000000,
     "browser_download_url": "https://github.com/<repo>/releases/download/v0.0.6/Plastinka.exe"}
  ]
}
```

- `tag_name` — `v0.0.6` или `0.0.6`; сравнивается с `CARGO_PKG_VERSION`
  по числовым частям (`0.0.10 > 0.0.9`). Суффикс `-…` (пререлиз) и неразобранная
  версия — «обновления нет». `draft` и `prerelease` игнорируются
  (`releases/latest` их и так не отдаёт).
- Ошибки: `404` — релиза нет или репозиторий закрыт (без авторизации приватный
  репозиторий отвечает 404): «Релиз не найден…»; `403`/`429` — лимит GitHub
  (60 запросов в час на адрес без токена): «GitHub временно ограничил число
  проверок»; прочие коды — «GitHub ответил ошибкой N»; не JSON или нет
  `tag_name` — «Не удалось разобрать ответ GitHub». Сетевые ошибки — `NetError`.
- Размер ответа ограничен 1 МБ.

## Запасные адреса

Часть адресов GitHub у российских провайдеров не отвечает. Нет ответа 4 с
(`BACKUP_AFTER`) или сетевая ошибка — параллельно спрашивается следующий адрес,
берётся первый удачный ответ:

1. `api.github.com` (выше);
2. `GET https://github.com/{UPDATE_REPO}/releases/latest` — редирект на
   `…/releases/tag/<тег>`, тег берётся из адреса;
3. `GET https://welcomeforalone.github.io/plastinka-yamusic-rust/latest.json` —
   `{"tag_name":"v1.0.2"}`.

По одному тегу адреса файлов известны: имена в релизе постоянны. Тег, не похожий
на версию, отбрасывается. Каждый файл релиза (`.sha256`, `.sig`, сам файл) при
молчании GitHub берётся с `https://welcomeforalone.github.io/plastinka-yamusic-rust/dl/<тег>/<файл>`.
Проверки подписи и суммы те же. `latest.json` и `dl/` кладёт на сайт `pages.yml`
после выхода релиза. Не ответил ни один адрес — «GitHub не отвечает. Если другие
сайты открываются, его замедляет провайдер: включите VPN или повторите позже».
При хуке `PLASTINKA_TEST_UPDATE_URL` запасных адресов нет.

## Файлы релиза

| Платформа | Файл | Контрольная сумма | Подпись |
|---|---|---|---|
| Windows | `Plastinka.exe` | `Plastinka.exe.sha256` | `Plastinka.exe.sig` |
| Linux x86_64 | `plastinka-linux-x86_64.tar.gz` (внутри `plastinka-linux-x86_64/Plastinka`) | `<файл>.sha256` | `<файл>.sig` |
| macOS | не качаем, только ссылка `html_url` | — | — |

`.sha256` — формат `sha256sum`: `<64 hex>  <имя>`. Берётся первое слово, нужны
ровно 64 hex-символа; сравнение без учёта регистра. Нет файла, его `.sha256` или
`.sig` в релизе — только уведомление со ссылкой.

`.sig` — подпись Ed25519, ровно 64 байта, строки
`plastinka-update
<tag_name>
<имя файла>
<sha256 из .sha256, нижний регистр>
`.
Проверяется открытым ключом `UPDATE_PUBLIC_KEY` из `src/update.rs`. Подписывает
шаг «Sign files» в `release.yml` (`openssl pkeyutl -sign -rawin`), закрытый
ключ — секрет CI `UPDATE_SIGNING_KEY`, подробности в `docs/RELEASING.md`. Тег в
строке не даёт выдать старую подписанную сборку за новую версию, имя — файл
другой платформы. Подпись не сошлась (или не 64 байта) — «Подпись обновления не
подтвердилась…», большой файл не скачивается, на диск ничего не пишется.

## Скачивание

- `GET browser_download_url` (редирект на `*.githubusercontent.com`). Редиректы:
  только `https` и хосты `github.com`, `api.github.com`, `*.githubusercontent.com`,
  `welcomeforalone.github.io`, не больше 5; иное — ошибка. `browser_download_url` и `html_url` из ответа тоже
  проверяются на хост; чужой `html_url` заменяется ссылкой на `/releases/latest`.
- `connect_timeout` 10 с, `read_timeout` 30 с, общего таймаута нет. Размер файла
  ограничен 300 МБ, `.sha256` — 4 КБ, `.sig` — 1 КБ.
- Порядок: `.sha256`, `.sig` и проверка подписи, затем сам файл.
- Файл держится в памяти; SHA-256 проверяется до записи на диск. Не совпало —
  «Файл обновления повреждён (контрольная сумма не совпала). Обновление не
  установлено», на диск ничего не пишется.

## Замена файла

- Windows: `Plastinka.exe.new` (запись, `sync_all`) → запущенный exe
  переименовывается в `Plastinka.exe.old` → `.new` на место. Ошибка — откат.
  `.old` удаляется при следующем запуске.
- Linux (только бинарник из `${XDG_BIN_HOME:-$HOME/.local/bin}/Plastinka`):
  `tar -xzOf - plastinka-linux-x86_64/Plastinka` (архив в stdin, файл из stdout,
  без временных файлов), запись `Plastinka.new` с правами 755, `rename` поверх.
- macOS и прочие установки: только уведомление.
- Перезапуск: новая копия с `--after-update` (скрытый флаг, пока ничего не
  делает).

## Отладочные хуки (только `debug_assertions`)

`PLASTINKA_TEST_UPDATE_URL` (адрес вместо API; разрешены http и любые хосты),
`PLASTINKA_TEST_UPDATE_VERSION` (версия этой сборки),
`PLASTINKA_TEST_UPDATE_TARGET` (что заменять; без неё при хуке замены нет),
`PLASTINKA_TEST_UPDATE_KEY` (64 hex: открытый ключ вместо вшитого, только вместе
с `PLASTINKA_TEST_UPDATE_URL`).
Сценарии — в `docs/BUILDING.md`, «Тестовые сценарии».

## Что проверить вживую

- Ответ настоящего `releases/latest`, когда репозиторий станет публичным
  (имена файлов в `release.yml`, формат `.sha256`).
- Редирект скачивания на `*.githubusercontent.com` (включая `release-assets`).
