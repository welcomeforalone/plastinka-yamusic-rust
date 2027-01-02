package ru.plastinka.ui

/** Разделы настроек Android. Порядок — как в списке на главном экране. */
enum class SettingsPage(val title: String) {
    Main("Настройки"),
    Appearance("Оформление"),
    Sound("Звук"),
    Offline("Офлайн"),
    Downloads("Сохранение файлами"),
    Equalizer("Эквалайзер"),
    Lyrics("Текст песни"),
    Plugins("Плагины"),
    SyncTogether("Слушать вместе"),
    WhatsNew("Что нового"),
    Updates("Обновления"),
    About("О программе"),

    /** Подэкран плагина YandexMusicTime; «назад» ведёт в «Плагины». */
    ListenStats("Статистика"),
}

/** Подпись строки «Текст песни» на главном экране настроек: порядок источников. */
internal fun lyricsSummary(lrclib: Boolean, genius: Boolean): String {
    val parts = listOfNotNull("Яндекс", "LRCLib".takeIf { lrclib }, "Genius".takeIf { genius })
    return if (parts.size == 1) "Только Яндекс" else parts.joinToString(", затем ")
}

/**
 * Запись для поиска по настройкам: одна строка настройки и то, по чему её ищут.
 * Список записей живёт здесь, без Compose, чтобы сопоставление проверялось отдельно.
 */
class SettingsEntry(
    val page: SettingsPage,
    val title: String,
    val hint: String,
    /** Дополнительные слова через пробел. */
    val keywords: String = "",
) {
    /** Подходит ли запись под запрос; название раздела тоже участвует в поиске. */
    fun foundBy(query: String): Boolean = matchesQuery(query, title, hint, keywords, page.title)
}

/** Приведение текста к виду для сравнения: без регистра, «ё» = «е». */
fun foldText(text: String): String = text.lowercase().replace('ё', 'е')

/** Ищут ли сейчас: запрос из одних пробелов — пустой запрос. */
fun isSearching(query: String): Boolean = query.isNotBlank()

/**
 * Все слова запроса входят в один из `parts` (без учёта регистра, «ё» = «е»).
 * Пустой запрос подходит всему.
 */
fun matchesQuery(query: String, vararg parts: String): Boolean {
    val haystack = parts.joinToString(" ") { foldText(it) }
    return foldText(query).split(Regex("""\s+""")).filter { it.isNotEmpty() }.all { haystack.contains(it) }
}

/** Найденные записи в порядке разделов. */
fun searchSettings(query: String): List<SettingsEntry> = SETTINGS_INDEX.filter { it.foundBy(query) }

/** Настройки, которые реально есть на Android; тексты те же, что на страницах. */
private val SETTINGS_INDEX: List<SettingsEntry> = listOf(
    SettingsEntry(
        SettingsPage.Appearance, "Акцент", "Кнопки, выбранный трек, ползунки",
        "цвет тема красный свой палитра оформление внешний вид",
    ),
    SettingsEntry(
        SettingsPage.Appearance, "Визуализатор", "Спектр звука в плеере",
        "спектр анимация эффекты плеер",
    ),
    SettingsEntry(
        SettingsPage.Appearance, "Размытая обложка в плеере", "Фон полноэкранного плеера",
        "блюр размытие фон обложка полноэкранный",
    ),
    SettingsEntry(
        SettingsPage.Appearance, "Мини-плеер при сворачивании", "Во время игры приложение уходит в «картинку в картинке»",
        "мини-плеер pip картинка в картинке сворачивание автовход",
    ),
    SettingsEntry(
        SettingsPage.Sound, "Качество звука", "Превосходное, оптимальное, экономичное",
        "lossless flac mp3 aac битрейт поток трафик интернет",
    ),
    SettingsEntry(
        SettingsPage.Sound, "Нормализация громкости", "Выравнивает громкость треков",
        "громкость уровень replaygain",
    ),
    SettingsEntry(
        SettingsPage.Offline, "Скачивать «Мне нравится»", "Лайки сами скачиваются для прослушивания без сети",
        "офлайн без сети скачать лайки избранное загрузка",
    ),
    SettingsEntry(
        SettingsPage.Offline, "Сохранять прослушанное", "Доигранные до конца треки остаются на устройстве",
        "офлайн без сети история скачать",
    ),
    SettingsEntry(
        SettingsPage.Offline, "Место для скачанного", "Предел места и сколько занято",
        "офлайн память гигабайт лимит занято удалить всё очистить",
    ),
    SettingsEntry(
        SettingsPage.Offline, "Качество копий", "Как в плеере или своё",
        "офлайн качество lossless flac aac битрейт",
    ),
    SettingsEntry(
        SettingsPage.Offline, "Скачивать только по Wi-Fi", "По мобильной сети загрузка ждёт",
        "офлайн вайфай мобильный интернет трафик",
    ),
    SettingsEntry(
        SettingsPage.Downloads, "Папка для файлов",
        "Куда сохраняются треки файлами. Выбрать папку предложат при первом «Сохранить файлом»",
        "скачать загрузка папка каталог сохранить",
    ),
    SettingsEntry(
        SettingsPage.Downloads, "Сохранение треков файлами", DOWNLOAD_HINT,
        "скачать загрузка трек альбом плейлист теги обложка flac mp3",
    ),
    SettingsEntry(
        SettingsPage.Equalizer, "Эквалайзер", "Меняет звук на лету, на качество потока не влияет",
        "эквалайзер eq полосы бас частоты звук",
    ),
    SettingsEntry(
        SettingsPage.Equalizer, "Пресет", "Готовые и свои пресеты эквалайзера",
        "пресеты рок поп классика плоский сохранить удалить",
    ),
    SettingsEntry(
        SettingsPage.Equalizer, "Полосы", "От −12 до +12 дБ, шаг 0,5 дБ",
        "десять 10 децибел усиление сброс",
    ),
    SettingsEntry(
        SettingsPage.Equalizer, "Предусилитель", "Общий уровень до полос",
        "preamp усиление",
    ),
    SettingsEntry(
        SettingsPage.Equalizer, "Автоматический предусилитель",
        "Снижает общий уровень на величину наибольшего усиления, чтобы звук не искажался",
        "искажения клиппинг preamp",
    ),
    SettingsEntry(
        SettingsPage.Lyrics, "Искать текст в LRCLib",
        "Если у Яндекса текста нет или он без меток времени. В lrclib.net уходят название и исполнитель трека",
        "текст песни слова lrclib lrc субтитры караоке запасной источник",
    ),
    SettingsEntry(
        SettingsPage.Lyrics, "Искать текст в Genius",
        "Если ни у Яндекса, ни в LRCLib текста нет. Обычный текст без меток времени. " +
            "В genius.com уходят название и исполнитель трека",
        "текст песни слова genius генус запасной источник",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "FckCensor",
        "Названия, обложки и звук без цензуры и удалённые из Яндекса треки: из списка FkCensorData, explicit-версия из каталога Яндекса или ваш файл",
        "цензура explicit замена трека название обложка плагин свой файл заменить на",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Искать версию без цензуры",
        "Если на Яндексе есть explicit-версия трека, играет она. В поиск Яндекса уходят исполнитель и название трека",
        "fckcensor fkcensor explicit цензура мат поиск версия регион скрытое плагин",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Slopless", "Метки ИИ-исполнителей и ИИ-треков по базе slopless.art",
        "ии ai нейросеть сгенерированные плагин",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Пропускать ИИ-треки", "В очереди. Трек, включённый вручную, играет",
        "автопропуск slopless ии",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Ставить «Не нравится»",
        "Пропущенным ИИ-трекам. Это запись в ваш аккаунт: включается после подтверждения",
        "дизлайк slopless согласие ии",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "CopyTrackName",
        "Свой формат для «Поделиться» → «Скопировать название» в меню трека (кнопка «…»)",
        "копировать название формат artist title album буфер обмена плагин поделиться",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "VibeColorizer", "Цвет «Моей волны» и спектра под обложку играющего трека",
        "vibecolorizer vibe colorizer вайб колорайзер моя волна цвет обложка спектр плагин",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "YandexMusicTime", "Время прослушивания по дням и серия дней подряд",
        "статистика время прослушивания серия дней огонёк рекорд неделя плагин",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Серия дней подряд",
        "Огонёк с числом дней рядом с аватаркой. Пропущенный день обнуляет серию; если скрыть огонёк, счёт не сбрасывается",
        "огонёк стрик серия дни подряд статистика yandexmusictime скрыть",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Пункт «Статистика» в меню", "Строка в «Коллекции» с временем по периодам и серией",
        "статистика меню коллекция строка yandexmusictime скрыть",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Резервные копии",
        "Каждый день, последние 30 копий. Если файл статистики пропадёт или испортится, Plastinka восстановит его сама",
        "копия копии резервная восстановить статистика файл yandexmusictime",
    ),
    SettingsEntry(
        SettingsPage.Plugins, "Синхронизировать между устройствами",
        "Через ваш аккаунт Яндекса, тем же входом",
        "yandexmusictime статистика устройства datasync синхронизация время прослушивания",
    ),
    SettingsEntry(
        SettingsPage.SyncTogether, "Слушать вместе", "Одна музыка на двух устройствах сразу, по Wi-Fi",
        "синхронно синхронизация устройства телефон компьютер вместе одновременно сопряжение код",
    ),
    SettingsEntry(
        SettingsPage.SyncTogether, "Задержка звука на этом устройстве", "Для Bluetooth-наушников, от −500 до +500 мс",
        "bluetooth блютус наушники рассинхрон сдвиг синхронизация",
    ),
    SettingsEntry(
        SettingsPage.SyncTogether, "Подключение по адресу", "Если устройства не видят друг друга",
        "ip адрес брандмауэр wi-fi сеть вручную",
    ),
    SettingsEntry(
        SettingsPage.WhatsNew, "Что нового", "Что изменилось в каждой версии",
        "что нового изменения новое обновление версия история",
    ),
    SettingsEntry(
        SettingsPage.Updates, "Проверять обновления автоматически",
        "При запуске, не чаще раза в 6 часов. Файл — только из релиза проекта, SHA-256 проверяется",
        "обновление обновить версия автообновление автопроверка github релиз apk",
    ),
    SettingsEntry(
        SettingsPage.Updates, "Проверка обновлений", "Проверить, скачать и установить новую версию",
        "обновление обновить версия установить скачать apk релиз github проверить",
    ),
    SettingsEntry(
        SettingsPage.About, "О программе", "Версия, лицензии, отчёт о сбое",
        "plastinka пластинка неофициальный клиент яндекс лицензии версия сбой отчёт ошибка краш завис",
    ),
)
