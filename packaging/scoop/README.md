# Scoop — свой bucket

Манифест `plastinka.json` — для отдельного репозитория-bucket
`welcomeforalone/scoop-plastinka` (файл кладётся в `bucket/plastinka.json`).
В общий `ScoopInstaller/Extras` подаём позже: туда берут заметные приложения,
с горсткой звёзд PR скорее закроют.

Пользователь ставит так:

```powershell
scoop bucket add plastinka https://github.com/welcomeforalone/scoop-plastinka
scoop install plastinka/plastinka
```

Что в манифесте:

- `Plastinka.exe` из версионного адреса релиза и SHA256 из `Plastinka.exe.sha256`;
- `bin` — команда `plastinka`, `shortcuts` — ярлык в меню «Пуск» (Scoop Apps);
- `suggest` — `extras/vcredist2022`: exe собран с динамическим CRT;
- `checkver: github` и `autoupdate`: новая версия и хэш берутся из релиза сами.
- `persist` не нужен: настройки лежат в `%APPDATA%\Plastinka`, токен — в
  диспетчере учётных данных Windows.

## Проверка

Схема: `https://raw.githubusercontent.com/ScoopInstaller/Scoop/master/schema.json`.
В Scoop: `scoop install .\packaging\scoop\plastinka.json`, затем
`scoop uninstall plastinka`.

## Создание bucket (после «да» пользователя)

1. `gh repo create welcomeforalone/scoop-plastinka --public --template ScoopInstaller/BucketTemplate`.
2. Положить `bucket/plastinka.json`, в README — две команды установки.
3. В шаблоне уже есть workflow Excavator: по расписанию он запускает
   `checkver` и сам обновляет манифест после нового релиза. Проверить, что
   Actions в новом репозитории включены.
