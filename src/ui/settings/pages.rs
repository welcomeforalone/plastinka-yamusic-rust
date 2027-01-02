//! Страницы настроек: каждая отдаёт список записей [`Entry`].

use std::borrow::Cow;

use iced::border::Radius;
use iced::widget::{Space, button, column, container, row, tooltip};
use iced::{Alignment, Background, Border, Color, Element, Length, Padding};

use super::controls::{self, segments, setting_row, switch, switch_if};
use super::{Category, Ctx, Entry};
use crate::api::{self, AudioQuality};
use crate::storage::config;
use crate::ui::Message as App;
use crate::ui::anim;
use crate::ui::icons::{Icon, icon};
use crate::ui::library::avatar;
use crate::ui::theme::{self, Style};
use crate::ui::updates::State as UpdateState;
use crate::ui::widgets::{self, Kind, Size};
use crate::ui::{Dialog, Prefs, Zoom, palette};
use crate::update::Manager;

/// Записи страницы раздела. `room` — ширина карточек.
pub fn entries<'a>(category: Category, ctx: &Ctx<'a>, room: f32) -> Vec<Entry<'a>> {
    match category {
        Category::Appearance => appearance(ctx.prefs, ctx.palette, room),
        Category::Sound => sound(ctx.prefs),
        Category::Equalizer => super::eq_page::entries(ctx),
        Category::Lyrics => lyrics(ctx.prefs),
        Category::Downloads => ctx.library.download_entries(),
        Category::Offline => ctx.library.offline_entries(ctx.prefs.offline),
        Category::Plugins => ctx.library.plugin_entries(),
        Category::Discord => discord(ctx.prefs),
        Category::Together => ctx.library.together_entries(),
        Category::Startup => startup(ctx),
        Category::Account => account(ctx),
        Category::WhatsNew => whats_new(),
        Category::Updates => updates(ctx.prefs, ctx.update),
        Category::About => about(),
    }
}

/// Строка с переключателем или другим управлением справа: пояснение нужно и
/// самой строке, и поиску.
pub fn item<'a>(
    title: &'a str,
    hint: String,
    keywords: &'static str,
    control: Element<'a, App>,
) -> Entry<'a> {
    Entry::new(
        title,
        hint.clone(),
        keywords,
        setting_row(title, hint, control),
    )
}

// ------------------------------------------------------------ оформление

/// Кольцо вокруг выбранной темы и выбранного акцента: зазор и толщина.
const RING: f32 = 2.0;
/// Сторона образца акцента: в покое и под мышью.
const SWATCH: f32 = 28.0;
const SWATCH_HOVER: f32 = 30.0;

/// Кольцо радиуса `radius` с зазором вокруг `content`. Место под него есть и
/// без кольца: при выборе ничего не сдвигается.
fn ringed<'a>(
    content: impl Into<Element<'a, App>>,
    ring: Option<Color>,
    radius: f32,
) -> Element<'a, App> {
    container(content)
        .padding(2.0 * RING)
        .style(move |_| container::Style {
            border: Border {
                color: ring.unwrap_or(Color::TRANSPARENT),
                width: RING,
                radius: radius.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Образец акцента в ряду: кружок, у выбранного — значок и кольцо цвета `ring`.
fn swatch<'a>(
    fill: Background,
    mark: Option<(Icon, Color)>,
    ring: Option<Color>,
    tip: impl iced::widget::text::IntoFragment<'a>,
    on_press: App,
) -> Element<'a, App> {
    let make = |side: f32| -> Element<'a, App> {
        let mark: Element<'a, App> = match mark {
            Some((name, color)) => icon(name, 16.0, color).into(),
            None => Space::new().into(),
        };
        let circle = container(
            container(mark)
                .center(side)
                .style(move |_| container::Style {
                    background: Some(fill),
                    border: Border::default().rounded(widgets::ROUND),
                    ..container::Style::default()
                }),
        )
        .center(SWATCH);
        ringed(circle, ring, widgets::ROUND)
    };
    let swatch = button(anim::swap(make(SWATCH), make(SWATCH_HOVER)))
        .padding(0)
        .style(|_, _| button::Style::default())
        .on_press(on_press);
    widgets::with_tooltip(swatch, tip, tooltip::Position::Top)
}

/// Превью темы нарисовано для этой ширины, на узкой карточке оно уменьшается
/// целиком.
const PREVIEW_WIDTH: f32 = 120.0;
const PREVIEW_HEIGHT: f32 = 72.0;
/// Высота полосы плеера в превью.
const PREVIEW_PLAYER: f32 = 14.0;
const PREVIEW_RADIUS: f32 = 9.0;
/// Промежутки в сетке тем: между картинками 12 по горизонтали и 14 по
/// вертикали, часть занимает место под кольцо.
const THEMES_GAP: f32 = 12.0 - 4.0 * RING;
const THEMES_ROW_GAP: f32 = 14.0 - 2.0 * RING;
/// Поле сетки: с местом под кольцо картинки стоят вровень с подписью «Тема».
const THEMES_SIDE: f32 = controls::CARD_PAD_X - 2.0 * RING;

/// Ширина превью темы на карточке шириной `room`: шесть в ряд, на узкой —
/// четыре или три.
fn preview_width(room: f32) -> f32 {
    let columns = if room > 560.0 {
        6.0
    } else if room > 380.0 {
        4.0
    } else {
        3.0
    };
    let free = room - 2.0 * THEMES_SIDE - THEMES_GAP * (columns - 1.0);
    (free / columns - 4.0 * RING).floor().max(40.0)
}

/// Закрашенный прямоугольник с заданными скруглениями.
fn patch<'a>(
    width: impl Into<Length>,
    height: impl Into<Length>,
    color: Color,
    radius: Radius,
) -> Element<'a, App> {
    container(Space::new())
        .width(width)
        .height(height)
        .style(move |_| container::Style {
            background: Some(color.into()),
            border: Border {
                radius,
                ..Border::default()
            },
            ..container::Style::default()
        })
        .into()
}

/// Превью темы шириной `width`: окно в миниатюре, нарисованное цветами этого
/// семейства. `outline` — рамка вокруг него.
fn theme_preview<'a>(
    family: theme::Family,
    tone: theme::Tone,
    width: f32,
    outline: Color,
) -> Element<'a, App> {
    let c = *family.colors(tone);
    let accent = theme::Shades::new(theme::current_accent().color(), &c).mark;
    // Рамка превью 1 px: внутренние области скругляются на радиус меньше.
    let corner = PREVIEW_RADIUS - 1.0;
    let round = Radius::from;
    let scale = width / PREVIEW_WIDTH;
    let px = |size: f32| size * scale;

    let menu_line = || patch(px(14.0), px(3.0), c.text_disabled, round(1.5));
    let menu = container(
        column![menu_line(), menu_line(), menu_line()]
            .spacing(px(4.0))
            .padding(px(7.0)),
    )
    .width(px(30.0))
    .height(Length::Fill)
    .style(move |_| container::Style {
        background: Some(c.surface_1.into()),
        border: Border {
            radius: Radius {
                top_left: corner,
                top_right: 0.0,
                bottom_right: 0.0,
                bottom_left: 0.0,
            },
            ..Border::default()
        },
        ..container::Style::default()
    });
    let content = column![
        row![
            patch(Length::FillPortion(45), px(6.0), c.text_primary, round(3.0)),
            Space::new().width(Length::FillPortion(55)),
        ],
        row![
            patch(
                Length::FillPortion(80),
                px(4.0),
                c.text_tertiary,
                round(2.0)
            ),
            Space::new().width(Length::FillPortion(20)),
        ],
        row![
            patch(
                Length::FillPortion(60),
                px(4.0),
                c.text_tertiary,
                round(2.0)
            ),
            Space::new().width(Length::FillPortion(40)),
        ],
    ]
    .spacing(px(5.0))
    .padding(px(8.0))
    .width(Length::Fill);
    let progress = row![
        patch(Length::FillPortion(35), 2, accent, round(1.0)),
        patch(Length::FillPortion(65), 2, c.surface_4, round(1.0)),
    ]
    .width(Length::Fill);
    let player = container(
        row![
            patch(px(6.0), px(6.0), c.text_tertiary, round(3.0)),
            progress
        ]
        .spacing(px(6.0))
        .align_y(Alignment::Center)
        .padding([0.0, px(8.0)]),
    )
    .width(Length::Fill)
    .height(px(PREVIEW_PLAYER))
    .style(move |_| container::Style {
        background: Some(c.surface_2.into()),
        border: Border {
            radius: Radius {
                top_left: 0.0,
                top_right: 0.0,
                bottom_right: corner,
                bottom_left: corner,
            },
            ..Border::default()
        },
        ..container::Style::default()
    });
    container(column![row![menu, content].height(Length::Fill), player])
        .width(width)
        .height(px(PREVIEW_HEIGHT))
        .padding(1)
        .style(move |_| container::Style {
            background: Some(c.bg.into()),
            border: Border {
                color: outline,
                width: 1.0,
                radius: PREVIEW_RADIUS.into(),
            },
            ..container::Style::default()
        })
        .into()
}

/// Карточка семейства: превью шириной `width` и название, у выбранного —
/// кольцо акцента.
fn theme_card<'a>(
    family: theme::Family,
    selected: bool,
    tone: theme::Tone,
    width: f32,
) -> Element<'a, App> {
    let (title_style, title_color) = if selected {
        (Style::CaptionStrong, theme::text_primary())
    } else {
        (Style::Caption, theme::text_secondary())
    };
    let make = |outline: Color| {
        column![
            ringed(
                theme_preview(family, tone, width, outline),
                selected.then(theme::accent),
                PREVIEW_RADIUS + 2.0 * RING,
            ),
            container(theme::line(family.title(), title_style, title_color))
                .padding([0.0, 2.0 * RING]),
        ]
        .spacing(4)
        .width(width + 4.0 * RING)
    };
    button(anim::swap(
        make(theme::surface_4()),
        make(theme::text_tertiary()),
    ))
    .padding(0)
    .style(|_, _| button::Style::default())
    .on_press(App::SetTheme(family))
    .into()
}

/// Запись «Тема»: режим тона и сетка семейств.
fn theme_entry<'a>(prefs: Prefs, room: f32) -> Entry<'a> {
    let tone = theme::current_tone();
    let hint = match prefs.theme_mode {
        theme::ThemeMode::System => {
            format!("{}, {} (по системе)", prefs.theme.title(), tone.title())
        }
        _ => format!("{}, {}", prefs.theme.title(), tone.title()),
    };
    let modes = segments(
        theme::ThemeMode::ALL.map(|mode| (mode, mode.title())),
        prefs.theme_mode,
        |mode| Some(App::SetThemeMode(mode)),
    );
    let width = preview_width(room);
    let grid = row(theme::Family::ALL
        .into_iter()
        .map(|family| theme_card(family, family == prefs.theme, tone, width)))
    .spacing(THEMES_GAP)
    .wrap()
    .vertical_spacing(THEMES_ROW_GAP);
    let view = column![
        container(setting_row("Тема", hint.clone(), modes))
            .padding([controls::CARD_PAD_Y, controls::CARD_PAD_X]),
        container(grid).padding(Padding {
            top: 0.0,
            right: THEMES_SIDE,
            bottom: 18.0,
            left: THEMES_SIDE,
        }),
    ];
    Entry::new(
        "Тема",
        hint,
        "оформление тёмная светлая белая системная ночная классика графит кофе сланец полночь океан лес матча янтарь закат сакура бархат",
        view.into(),
    )
    .bleed()
}

/// «Оформление»: тема, акцент, масштаб, визуализатор.
fn appearance<'a>(prefs: Prefs, palette: &'a palette::State, room: f32) -> Vec<Entry<'a>> {
    let current = prefs.accent;
    let check = |color: Color| Some((Icon::Check, theme::contrast_on(color)));
    let mut swatches = row(theme::Accent::PRESETS.into_iter().map(|accent| {
        let color = accent.color();
        let selected = accent == current;
        swatch(
            color.into(),
            if selected { check(color) } else { None },
            selected.then_some(color),
            accent.title(),
            App::SetAccent(accent),
        )
    }))
    .spacing(2)
    .align_y(Alignment::Center);

    // Последний образец: свой цвет. Радужный, пока выбран готовый акцент.
    let custom = matches!(current, theme::Accent::Custom(_));
    let (fill, mark, tip): (Background, _, Cow<'static, str>) = if custom {
        (
            current.color().into(),
            check(current.color()),
            current.title(),
        )
    } else {
        (
            palette::rainbow(),
            Some((Icon::Plus, Color::WHITE)),
            "Свой цвет".into(),
        )
    };
    let ring = if custom {
        Some(current.color())
    } else {
        palette.open.then(theme::text_secondary)
    };
    swatches = swatches.push(swatch(
        fill,
        mark,
        ring,
        tip,
        App::Palette(palette::Msg::Toggle),
    ));

    let hint = format!("{} — кнопки, выбранный трек, ползунки", current.title());
    let swatches = swatches.wrap().vertical_spacing(2);
    let mut accent = column![setting_row("Акцент", hint.clone(), swatches.into())].spacing(16);
    if palette.open {
        accent = accent.push(palette::view(palette));
    }

    let scale = prefs.scale;
    let zoom = row![
        widgets::icon_button(
            Icon::Minus,
            Size::S,
            false,
            (scale > config::SCALE_MIN).then_some(App::Zoom(Zoom::Out)),
        ),
        container(theme::line(
            format!("{scale} %"),
            Style::BodyStrong,
            theme::text_primary()
        ))
        .center_x(56),
        widgets::icon_button(
            Icon::Plus,
            Size::S,
            false,
            (scale < config::SCALE_MAX).then_some(App::Zoom(Zoom::In)),
        ),
        widgets::action(
            Kind::OnCard,
            None,
            "Сбросить",
            (scale != config::SCALE_DEFAULT).then_some(App::Zoom(Zoom::Reset)),
        ),
    ]
    .spacing(4)
    .align_y(Alignment::Center);

    vec![
        theme_entry(prefs, room),
        Entry::new(
            "Акцент",
            hint,
            "цвет палитра красный оранжевый жёлтый зелёный бирюзовый синий фиолетовый розовый свой",
            accent.into(),
        ),
        item(
            "Масштаб",
            "Ctrl + = и Ctrl + − меняют масштаб, Ctrl + 0 — 100 %".to_owned(),
            "размер увеличить уменьшить zoom",
            zoom.into(),
        ),
        item(
            "Визуализатор",
            "Спектр звука под плеером".to_owned(),
            "спектр анимация эквалайзер",
            switch(prefs.visualizer, |_| App::ToggleVisualizer),
        ),
        item(
            "Перемотка в плеере",
            "Под кнопками или полоской по верхнему краю плеера".to_owned(),
            "плеер таймлайн дорожка время полоса вид",
            segments(
                [(false, "Под кнопками"), (true, "Сверху")],
                prefs.timeline_top,
                |top| Some(App::SetTimelineTop(top)),
            ),
        ),
    ]
}

// ------------------------------------------------------------------ звук

/// Варианты качества звука: заголовок и описание.
const QUALITY_CHOICES: [(AudioQuality, &str, &str); 3] = [
    (
        AudioQuality::Lossless,
        "Превосходное",
        "Музыка в lossless и других высококачественных форматах для быстрого интернета \
         и хорошей акустики",
    ),
    (
        AudioQuality::Normal,
        "Оптимальное",
        "Сбалансированный звук для большинства устройств",
    ),
    (
        AudioQuality::Low,
        "Экономичное",
        "Стабильное звучание при медленном интернете",
    ),
];

const NORMALIZE_TITLE: &str = "Нормализация громкости";
const NORMALIZE_HINT: &str = "Выравнивает громкость треков";

/// Поле сбоку у варианта качества.
const QUALITY_PAD: f32 = 12.0;

/// Три уровня качества кнопками.
fn quality_list<'a>(prefs: Prefs) -> Element<'a, App> {
    let mut options = column![].spacing(2);
    for (quality, title, hint) in QUALITY_CHOICES {
        let selected = prefs.quality == quality;
        let mark: Element<'a, App> = if selected {
            icon(Icon::Check, 20.0, theme::accent_text()).into()
        } else {
            Space::new().width(20).into()
        };
        let option = button(
            row![
                column![
                    theme::line(title, Style::BodyStrong, theme::text_primary()),
                    theme::label(hint, Style::Secondary, theme::text_secondary()),
                ]
                .spacing(2)
                .width(Length::Fill),
                mark,
            ]
            .spacing(16)
            .align_y(Alignment::Center),
        )
        .width(Length::Fill)
        .padding([10.0, QUALITY_PAD])
        .style(|_, status| button::Style {
            background: match status {
                button::Status::Pressed => Some(theme::tint(widgets::TINT).into()),
                _ => None,
            },
            border: Border::default().rounded(widgets::RADIUS_M),
            ..button::Style::default()
        })
        .on_press(App::SetAudioQuality(quality));
        options = options.push(anim::hover_fill(
            option,
            theme::tint(0.0),
            theme::tint(widgets::TINT),
            widgets::RADIUS_M,
        ));
    }
    options.into()
}

/// Содержимое панели у значка качества: три уровня и нормализация.
pub fn sound_options<'a>(prefs: &Prefs) -> Element<'a, App> {
    column![
        quality_list(*prefs),
        widgets::divider(),
        container(setting_row(
            NORMALIZE_TITLE,
            NORMALIZE_HINT.to_owned(),
            switch(prefs.normalize, App::SetNormalize),
        ))
        .padding([10.0, QUALITY_PAD]),
    ]
    .spacing(8)
    .into()
}

/// «Звук»: качество потока и нормализация.
fn sound<'a>(prefs: Prefs) -> Vec<Entry<'a>> {
    let hint = "Превосходное, оптимальное или экономичное";
    vec![
        Entry::new(
            "Качество звука",
            hint,
            "поток битрейт lossless flac mp3 aac",
            column![
                container(theme::line(
                    "Качество звука",
                    Style::BodyStrong,
                    theme::text_primary()
                ))
                .padding([0.0, controls::CARD_PAD_X]),
                container(quality_list(prefs)).padding([0.0, controls::CARD_PAD_X - QUALITY_PAD]),
            ]
            .spacing(4)
            .padding(Padding::default().top(controls::CARD_PAD_Y).bottom(6))
            .into(),
        )
        .bleed(),
        item(
            NORMALIZE_TITLE,
            NORMALIZE_HINT.to_owned(),
            "громкость выравнивание",
            switch(prefs.normalize, App::SetNormalize),
        ),
    ]
}

// ----------------------------------------------------------- текст песни

/// «Текст песни»: запасные источники LRCLib и Genius.
fn lyrics<'a>(prefs: Prefs) -> Vec<Entry<'a>> {
    let genius_hint = if prefs.genius_ready {
        "Если ни у Яндекса, ни в LRCLib текста нет. Обычный текст без меток времени. В \
         genius.com уходят название и исполнитель трека"
    } else {
        "Токен Genius не задан"
    };
    vec![
        item(
            "Искать текст в LRCLib",
            "Если у Яндекса текста нет или он без меток времени. В lrclib.net уходят название и \
             исполнитель трека"
                .to_owned(),
            "тексты песен lyrics lrclib",
            switch(prefs.lyrics_lrclib, App::SetLyricsLrclib),
        ),
        item(
            "Искать текст в Genius",
            genius_hint.to_owned(),
            "тексты песен lyrics genius",
            switch_if(
                prefs.lyrics_genius && prefs.genius_ready,
                prefs.genius_ready,
                App::SetLyricsGenius,
            ),
        ),
    ]
}

// --------------------------------------------------------------- discord

/// «Discord»: статус «Слушает» с названием трека и обложкой.
fn discord<'a>(prefs: Prefs) -> Vec<Entry<'a>> {
    use crate::discord::{AppName, Lang, Settings, StatusKind};
    let settings = prefs.discord;
    let ready = prefs.discord_ready;
    // Без Application ID всё здесь приглушено и не отвечает.
    let toggle = move |on: bool, change: fn(Settings, bool) -> Settings| -> Element<'a, App> {
        switch_if(on, ready, move |value| {
            App::SetDiscord(change(settings, value))
        })
    };
    let status = segments(
        StatusKind::ALL.map(|kind| (kind, kind.title())),
        settings.status,
        |status| ready.then_some(App::SetDiscord(Settings { status, ..settings })),
    );
    let app_name = segments(
        AppName::ALL.map(|app| (app, app.title())),
        settings.app,
        |app| (ready && app.available()).then_some(App::SetDiscord(Settings { app, ..settings })),
    );
    let lang = segments(
        Lang::ALL.map(|lang| (lang, lang.title())),
        settings.lang,
        |lang| ready.then_some(App::SetDiscord(Settings { lang, ..settings })),
    );
    let mut entries = Vec::new();
    if !ready {
        entries.push(Entry::new(
            "Application ID Discord",
            "Не задан Application ID Discord",
            "",
            theme::label(
                "Не задан Application ID Discord",
                Style::Secondary,
                theme::text_secondary(),
            )
            .into(),
        ));
    }
    entries.extend([
        item(
            "Показывать статус в Discord",
            "Что вы слушаете, на странице профиля".to_owned(),
            "дискорд rpc presence",
            toggle(settings.enabled, |s, on| Settings { enabled: on, ..s }),
        ),
        item(
            "Имя в статусе",
            "Заголовок «Слушает …» в карточке профиля".to_owned(),
            "название приложения",
            app_name,
        ),
        item(
            "Что показывать в строке статуса",
            "«Слушает …» под вашим именем".to_owned(),
            "исполнитель название трека",
            status,
        ),
        item(
            "Показывать на паузе",
            "Без таймера, с пометкой «пауза». Иначе на паузе статус убирается".to_owned(),
            "пауза таймер",
            toggle(settings.on_pause, |s, on| Settings { on_pause: on, ..s }),
        ),
        item(
            "Кнопка «Слушать»",
            "Ссылка на трек в Яндекс Музыке".to_owned(),
            "ссылка",
            toggle(settings.button, |s, on| Settings { button: on, ..s }),
        ),
        item(
            "Язык статуса",
            "Подпись кнопки и пометка паузы".to_owned(),
            "русский английский",
            lang,
        ),
    ]);
    entries
}

// ------------------------------------------------------------ запуск и трей

/// «Запуск и трей»: сворачивание в трей и автозапуск. Без трея первая строка
/// неактивна; автозапуск остаётся, но окно тогда стартует видимым.
fn startup<'a>(ctx: &Ctx<'a>) -> Vec<Entry<'a>> {
    let tray = ctx.tray;
    let icon = ctx.prefs.tray_icon;
    // Значок включён, но система его не показала.
    let missing = icon && !tray;
    let close = if cfg!(target_os = "macos") {
        // Окно возвращает док, значок для этого не нужен.
        item(
            "Оставаться в доке при закрытии",
            "Крестик и ⌘W убирают окно, музыка играет дальше. Вернуть окно — щелчок по доку, выход — ⌘Q"
                .to_owned(),
            "док закрыть крестик свернуть фон трей cmd w",
            switch(ctx.prefs.close_to_tray, |_| App::ToggleCloseToTray),
        )
    } else {
        item(
            "Сворачивать в трей при закрытии",
            match (tray, icon) {
                (true, _) => {
                    "Крестик прячет окно в трей, музыка играет дальше. Выход — из меню значка в трее"
                }
                (false, true) => "Трей недоступен в этой системе",
                (false, false) => "Нужен значок: без него окно было бы неоткуда вернуть",
            }
            .to_owned(),
            "трей закрыть крестик свернуть фон значок область уведомлений",
            switch_if(ctx.prefs.close_to_tray && tray, tray, |_| {
                App::ToggleCloseToTray
            }),
        )
    };
    vec![
        item(
            if cfg!(target_os = "macos") {
                "Значок в строке меню"
            } else {
                "Значок в трее"
            },
            match (missing, icon) {
                (true, _) => "Трей недоступен в этой системе",
                (false, true) => "Показать окно, управлять плеером и выйти",
                (false, false) if cfg!(target_os = "macos") => "Окно возвращает значок в доке",
                (false, false) => "Без значка крестик закрывает программу",
            }
            .to_owned(),
            "трей значок иконка строка меню менюбар скрыть убрать",
            switch_if(icon && !missing, !missing, App::SetTrayIcon),
        ),
        close,
        item(
            "Запускать вместе с системой",
            match (tray, icon) {
                _ if cfg!(target_os = "macos") => "Plastinka стартует с открытым окном",
                (true, _) => "Plastinka стартует спрятанной в трей",
                (false, true) => "Трей недоступен в этой системе: окно стартует видимым",
                (false, false) => "Значок выключен: окно стартует видимым",
            }
            .to_owned(),
            "автозапуск запуск система старт загрузка автозагрузка",
            switch(ctx.autostart, |_| App::ToggleAutostart),
        ),
    ]
}

// ---------------------------------------------------------------- аккаунт

/// «Аккаунт»: имя, подписка, выход.
fn account<'a>(ctx: &Ctx<'a>) -> Vec<Entry<'a>> {
    let status = ctx.library.status();
    let account = status.account();
    let name = account.name();
    let initial = name
        .chars()
        .next()
        .map(|ch| ch.to_uppercase().to_string())
        .unwrap_or_default();
    let plus = match status.subscription() {
        api::Subscription::Active(details) => {
            let mut text = "Подписка Плюс активна".to_owned();
            if details.family {
                text.push_str(", семейная");
            }
            if let Some(until) = details.until {
                text.push_str(&format!(", до {until}"));
            }
            text
        }
        _ => "Подписка Плюс не подтверждена".to_owned(),
    };
    let view = row![
        avatar(initial, 44.0, ctx.library.avatar(), ctx.pixel_scale),
        column![
            theme::line(name.clone(), Style::BodyStrong, theme::text_primary()),
            theme::line(plus.clone(), Style::Secondary, theme::accent_text()),
        ]
        .spacing(2)
        .width(Length::Fill),
        widgets::action(
            Kind::Danger,
            Some(Icon::Logout),
            "Выйти",
            Some(App::OpenDialog(Dialog::ConfirmLogout)),
        ),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    vec![
        Entry::new(
            Cow::Owned(name),
            plus,
            "профиль подписка плюс выйти выход",
            view.into(),
        ),
        item(
            "История с других устройств",
            "Прослушивания с других ваших устройств в «Истории». Хранятся в базе приложения в \
             аккаунте Яндекса."
                .to_owned(),
            "история прослушивания устройства синхронизация телефон datasync",
            switch(ctx.prefs.history_sync, |_| App::ToggleHistorySync),
        ),
    ]
}

// ------------------------------------------------------------ что нового

/// Пункты списка изменений с точкой слева; перенос по словам.
pub fn changelog_items<'a>(items: &'a [String]) -> Element<'a, App> {
    column(items.iter().map(|item| {
        row![
            theme::label("•", Style::Body, theme::text_tertiary()),
            theme::label(item.as_str(), Style::Body, theme::text_secondary()).width(Length::Fill),
        ]
        .spacing(10)
        .into()
    }))
    .spacing(8)
    .into()
}

/// «Что нового»: версии от новой к старой, у каждой дата и пункты.
fn whats_new<'a>() -> Vec<Entry<'a>> {
    crate::changelog::releases()
        .iter()
        .map(|release| {
            let title = format!("Версия {}", release.version);
            let view = column![
                row![
                    theme::line(title.clone(), Style::Headline, theme::text_primary())
                        .width(Length::Fill),
                    theme::line(
                        release.date.as_str(),
                        Style::Secondary,
                        theme::text_tertiary()
                    ),
                ]
                .spacing(12)
                .align_y(Alignment::Center),
                changelog_items(&release.items),
            ]
            .spacing(12);
            Entry::new(
                title,
                release.items.join(" "),
                "что нового изменения новое обновление версия история",
                view.into(),
            )
        })
        .collect()
}

// ------------------------------------------------------------ о программе

/// Версия программы строкой для «О программе».
const VERSION: &str = concat!("Версия ", env!("CARGO_PKG_VERSION"));

/// «О программе»: версия, обязательная строка правила 4, лицензии.
fn about<'a>() -> Vec<Entry<'a>> {
    const STREAMING: &str = "Музыка воспроизводится потоком через API Яндекс Музыки по вашей \
                             подписке. Звук сохраняется на диск только когда вы сами нажимаете \
                             «Скачать», и только в выбранную вами папку.";
    let product = row![
        widgets::logo(44.0),
        column![
            theme::line(crate::APP_NAME, Style::Headline, theme::text_primary()),
            theme::line(VERSION, Style::Secondary, theme::text_tertiary()),
        ]
        .spacing(2)
        .width(Length::Fill),
        widgets::action(
            Kind::OnCard,
            None,
            "Сторонние лицензии",
            Some(App::OpenDialog(Dialog::Licenses)),
        ),
    ]
    .spacing(14)
    .align_y(Alignment::Center);
    let notice = column![
        theme::label(crate::DISCLAIMER, Style::BodyStrong, theme::text_primary()),
        theme::label(STREAMING, Style::Secondary, theme::text_secondary()),
    ]
    .spacing(10);
    vec![
        Entry::new(
            crate::APP_NAME,
            VERSION,
            "версия лицензии лицензия",
            product.into(),
        ),
        Entry::new(
            "Неофициальный клиент",
            format!("{} {STREAMING}", crate::DISCLAIMER),
            "яндекс авторство поток диск",
            notice.into(),
        ),
    ]
}

// ------------------------------------------------------------- обновления

/// «Обновления»: текущая версия, автообновление, проверка и установка.
fn updates<'a>(prefs: Prefs, update: &'a UpdateState) -> Vec<Entry<'a>> {
    vec![
        item(
            "Установленная версия",
            concat!("Установлена версия ", env!("CARGO_PKG_VERSION")).to_owned(),
            "версия обновление",
            Space::new().into(),
        ),
        auto_update_entry(prefs, crate::update::managed()),
        item(
            "Проверка обновлений",
            update.status(),
            "обновление обновить проверить версия релиз",
            update_controls(update),
        ),
    ]
}

/// Строка автообновления. В установке через менеджер пакетов переключателя
/// нет: вместо него подсказка, как обновляться.
fn auto_update_entry<'a>(prefs: Prefs, managed: Option<Manager>) -> Entry<'a> {
    const KEYWORDS: &str = "обновление обновить версия автообновление github";
    let hint = match managed {
        None => {
            return item(
                "Проверять обновления автоматически",
                "При запуске и раз в 6 часов. Файл — только из релиза проекта, подпись и SHA-256 проверяются"
                    .to_owned(),
                KEYWORDS,
                switch(prefs.auto_update, |_| App::ToggleAutoUpdate),
            );
        }
        Some(Manager::Winget) => {
            "Plastinka установлена через winget. Обновление: winget upgrade welcomeforalone.Plastinka"
        }
        Some(Manager::Scoop) => {
            "Plastinka установлена через Scoop. Обновление: scoop update plastinka"
        }
        Some(Manager::System) => {
            "Plastinka установлена пакетом системы. Обновляйте её менеджером пакетов"
        }
    };
    item(
        "Обновление через менеджер пакетов",
        hint.to_owned(),
        "обновление обновить версия автообновление winget scoop пакет aur менеджер",
        Space::new().into(),
    )
}

/// Кнопки строки «Обновления»: что доступно в текущем состоянии.
fn update_controls<'a>(update: &'a UpdateState) -> Element<'a, App> {
    const CHECK: &str = "Проверить обновления";
    let check = |enabled: bool| {
        widgets::action(
            Kind::OnCard,
            None,
            CHECK,
            enabled.then_some(App::UpdateCheck),
        )
    };
    let buttons: Vec<Element<'a, App>> = match update {
        UpdateState::Checking | UpdateState::Downloading(_) => vec![check(false)],
        UpdateState::Installed(_) => vec![widgets::action(
            Kind::Primary,
            None,
            "Перезапустить",
            Some(App::UpdateRestart),
        )],
        UpdateState::Available(found) => vec![
            if found.package.is_some() {
                widgets::action(Kind::Primary, None, "Обновить", Some(App::UpdateInstall))
            } else {
                widgets::action(
                    Kind::Primary,
                    None,
                    "Открыть страницу релиза",
                    Some(App::OpenUrl(found.page_url.clone())),
                )
            },
            check(true),
        ],
        UpdateState::Failed(_) => vec![
            widgets::action(
                Kind::OnCard,
                None,
                "Страница релизов",
                Some(App::OpenUrl(crate::update::latest_page())),
            ),
            check(true),
        ],
        _ => vec![check(true)],
    };
    row(buttons).spacing(8).align_y(Alignment::Center).into()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn theme_grid_fills_the_card() {
        for (room, columns) in [(920.0, 6.0), (676.0, 6.0), (432.0, 4.0), (312.0, 3.0)] {
            let cell = preview_width(room) + 4.0 * RING;
            let taken = cell * columns + THEMES_GAP * (columns - 1.0) + 2.0 * THEMES_SIDE;
            // Ряд помещается целиком, а лишнего меньше чем по пикселю на колонку.
            assert!(
                taken <= room && room - taken < columns,
                "{room}: занято {taken}"
            );
        }
        // Места ещё нет: превью остаётся видимым.
        assert_eq!(preview_width(0.0), 40.0);
    }
}
