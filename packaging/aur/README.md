# AUR — пакеты `plastinka-bin` и `plastinka` (Arch / CachyOS)

Оба имени (`plastinka-bin` и `plastinka`) проверены через AUR RPC `v5` и сейчас свободны.

- **`packaging/aur/plastinka-bin/`** — бинарный пакет из готового архива релиза `plastinka-linux-x86_64.tar.gz` (ставит `/usr/bin/Plastinka`, `plastinka.desktop`, иконки `256×256` PNG и `scalable` SVG). Встроенное автообновление такую установку не трогает: оно меняет файл, только если программа запущена из `~/.local/bin`.
- **`packaging/aur/plastinka/`** — сборка из исходников (`cargo build --release --locked --offline` по тегу `v1.0.0`, `makedepends=('rust' 'pkgconf' 'cmake')`, `options=('!lto')` для `aws-lc-sys`).

---

## Проверка на CachyOS (перед публикацией)

На Windows `makepkg` и `namcap` недоступны, поэтому проверьте на ноутбуке с CachyOS:

```sh
sudo pacman -S --needed base-devel namcap pacman-contrib
```

### 1. Проверка `plastinka-bin`

```sh
mkdir -p /tmp/aur-test && cp -r /путь/к/репозиторию/packaging/aur/plastinka-bin /tmp/aur-test/
cd /tmp/aur-test/plastinka-bin
# На случай CRLF после git-чекаута на Windows:
sed -i 's/\r$//' PKGBUILD .SRCINFO

# Пересборка .SRCINFO и проверка линтером
makepkg --printsrcinfo > .SRCINFO
namcap PKGBUILD

# Сборка и установка (с проверкой запуска установленного /usr/bin/Plastinka)
makepkg -si
namcap *.pkg.tar.zst
Plastinka --version
```

> **Примечание по `namcap`:** у `Plastinka` в `DT_NEEDED` только `libasound.so.2`, `libgcc_s.so.1`, `libm.so.6`, `libc.so.6`. Если `namcap` предупредит, что зависимости не нужны (`dbus`, `libxkbcommon`, `libxkbcommon-x11`, `libx11`, `libxcursor`, `libxi`, `libxrandr`), это ожидаемо: окно (winit) подгружает библиотеки X11 и xkbcommon через `dlopen`, а `zbus` общается с D-Bus напрямую через сокет. Без `libxkbcommon` окно не откроется — такие же зависимости у `alacritty` в `extra`.

### 2. Проверка `plastinka` (по желанию — сборка из исходников)

```sh
cp -r /путь/к/репозиторию/packaging/aur/plastinka /tmp/aur-test/
cd /tmp/aur-test/plastinka
sed -i 's/\r$//' PKGBUILD .SRCINFO

makepkg --printsrcinfo > .SRCINFO
namcap PKGBUILD
makepkg -si
namcap *.pkg.tar.zst
Plastinka --version
```

---

## Публикация в AUR (делает пользователь)

1. Создайте или войдите в аккаунт на [https://aur.archlinux.org/](https://aur.archlinux.org/) и добавьте свой публичный SSH-ключ в настройках профиля ([https://aur.archlinux.org/account/](https://aur.archlinux.org/account/)).
2. Проверьте доступ по SSH:
   ```sh
   ssh -T aur@aur.archlinux.org
   ```
3. Клонируйте пустой репозиторий `plastinka-bin` (AUR сам создаст пакет при первом `git clone` пустого имени), скопируйте проверенные файлы, перегенерируйте `.SRCINFO` и отправьте:
   ```sh
   git clone ssh://aur@aur.archlinux.org/plastinka-bin.git
   cd plastinka-bin
   cp /tmp/aur-test/plastinka-bin/PKGBUILD /tmp/aur-test/plastinka-bin/.SRCINFO .
   makepkg --printsrcinfo > .SRCINFO
   git add PKGBUILD .SRCINFO
   git commit -m "Initial import: plastinka-bin 1.0.0"
   git push -u origin master
   ```
4. Аналогично для второго пакета `plastinka` (если решите публиковать сборку из исходников):
   ```sh
   git clone ssh://aur@aur.archlinux.org/plastinka.git
   cd plastinka
   cp /tmp/aur-test/plastinka/PKGBUILD /tmp/aur-test/plastinka/.SRCINFO .
   makepkg --printsrcinfo > .SRCINFO
   git add PKGBUILD .SRCINFO
   git commit -m "Initial import: plastinka 1.0.0"
   git push -u origin master
   ```

*(В AUR основная ветка называется `master` — проверяйте `git branch` в клонированном репозитории.)*
