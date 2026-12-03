# winget — пакет `welcomeforalone.Plastinka`

Манифесты для [microsoft/winget-pkgs](https://github.com/microsoft/winget-pkgs)
лежат в `manifests/w/welcomeforalone/Plastinka/<версия>/` — по тому же пути,
что и в самом репозитории winget-pkgs:

- `welcomeforalone.Plastinka.yaml` — версия;
- `….installer.yaml` — `portable`, файл `Plastinka.exe` из релиза и его SHA256,
  команда `plastinka`, зависимость `Microsoft.VCRedist.2015+.x64`
  (exe собран с динамическим CRT и без неё на чистой Windows не запустится);
- `….locale.en-US.yaml` и `….locale.ru-RU.yaml` — описания на двух языках.

Пользователь ставит так:

```powershell
winget install welcomeforalone.Plastinka
```

`winget search yandex` находит пакет по тегам `yandex-music`, `yandex`.

## Проверка

```powershell
winget validate --manifest packaging\winget\manifests\w\welcomeforalone\Plastinka\1.0.0
```

Хэш берётся из `Plastinka.exe.sha256` релиза, в манифесте — заглавными буквами.

## Публикация (первая версия — вручную)

1. Форк `microsoft/winget-pkgs` в аккаунт `welcomeforalone`
   (`gh repo fork microsoft/winget-pkgs --clone=false`).
2. Лёгкий клон форка без всей истории:
   `git clone --filter=blob:none --sparse --depth 1 <форк>` и
   `git sparse-checkout set manifests/w/welcomeforalone`.
3. Ветка `welcomeforalone.Plastinka-1.0.0`, скопировать папку версии, коммит
   «New package: welcomeforalone.Plastinka version 1.0.0», push.
4. PR в `microsoft/winget-pkgs` по их шаблону.
5. **Пользователь сам** подписывает Microsoft CLA: бот попросит в PR ответить
   `@microsoft-github-policy-service agree`.
6. Дальше автоматическая проверка (установка в виртуальной машине, антивирус)
   и ревью модератора — обычно от нескольких часов до нескольких дней.
   Метка `Needs-Author-Feedback` — значит, ждут ответа в PR.

## Следующие версии

Новую версию winget сам не подхватывает. Варианты:

- вручную: новая папка версии с новым URL и SHA256, PR как выше;
- автоматически: шаг в `release.yml` с `vedantmgoyal9/winget-releaser` после
  публикации релиза. Ему нужен секрет с токеном GitHub (classic, `public_repo`)
  от владельца форка — задаёт пользователь.
