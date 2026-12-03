# Перепаковка готового бинарника из архива релиза в rpm, без сборки из
# исходников. Версию задаёт CI: rpmbuild --define "pkgver X.Y.Z".
# Не используем символ процента в комментариях: rpm раскрывает его как макрос.

# Бинарник уже собран со strip, отладочный пакет и повторный strip не нужны.
%global debug_package %{nil}
%global __os_install_post %{nil}
%global _build_id_links none
%undefine _missing_build_ids_terminate_build

%{!?pkgver:%{error:Задайте версию: rpmbuild --define "pkgver X.Y.Z"}}

Name:           plastinka
Version:        %{pkgver}
Release:        1
Summary:        Native Yandex Music player (unofficial client)
License:        GPL-3.0-or-later
URL:            https://github.com/welcomeforalone/plastinka-yamusic-rust
Source0:        plastinka-linux-x86_64.tar.gz
ExclusiveArch:  x86_64

Requires:       alsa-lib
Requires:       dbus
Requires:       hicolor-icon-theme
Requires:       libX11
Requires:       libXcursor
Requires:       libXi
Requires:       libXrandr
Requires:       libxkbcommon
Requires:       libxkbcommon-x11
Recommends:     vulkan-loader

%description
Fast native desktop client for Yandex Music, written in Rust.
Listening requires your own Yandex Plus subscription.

Unofficial client, not affiliated with Yandex LLC.

%prep
%setup -q -n plastinka-linux-x86_64

%build
# Нечего собирать: бинарник готов.

%install
install -Dm755 Plastinka %{buildroot}%{_bindir}/Plastinka
install -Dm644 plastinka.desktop %{buildroot}%{_datadir}/applications/plastinka.desktop
install -Dm644 plastinka.png %{buildroot}%{_datadir}/icons/hicolor/256x256/apps/plastinka.png
install -Dm644 plastinka.svg %{buildroot}%{_datadir}/icons/hicolor/scalable/apps/plastinka.svg

%files
%{_bindir}/Plastinka
%{_datadir}/applications/plastinka.desktop
%{_datadir}/icons/hicolor/256x256/apps/plastinka.png
%{_datadir}/icons/hicolor/scalable/apps/plastinka.svg

%changelog
* Thu Dec 03 2026 welcomeforalone <170097101+welcomeforalone@users.noreply.github.com> - %{version}-1
- Пакет из готового бинарника релиза
