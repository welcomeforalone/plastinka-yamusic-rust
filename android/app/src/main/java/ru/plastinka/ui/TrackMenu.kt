package ru.plastinka.ui

import ru.plastinka.data.Track
import ru.plastinka.data.YandexApi
import ru.plastinka.data.ownTrack

/** Плитка верхнего ряда меню трека. */
internal enum class MenuTile { Like, Dislike, Share, Download }

/** Строка списка меню трека. */
internal enum class MenuAction {
    PlayNext,
    AddToQueue,
    WaveByTrack,
    AddToPlaylist,
    SaveFile,
    RemoveDownloaded,
    ShowLyrics,
    GoAlbum,
    GoArtist,
    GoArtists,
    About,
    ReplaceWith,
    PickFile,
    ClearReplacement,
    Report,
}

/** Строка меню: что делает и подпись (у «К исполнителю» и «Убрать замену» она зависит от данных). */
internal class MenuEntry(val action: MenuAction, val title: String)

/**
 * Всё, от чего зависит состав меню; чистые данные, без Compose и без чтения настроек, чтобы состав
 * проверялся тестами.
 */
internal class MenuInput(
    val track: Track,
    /** Задан `LocalOpenRoute`: переходы к альбому и исполнителю возможны. */
    val canNavigate: Boolean,
    /** Плюс подтверждён (`AccountHolder.uid`): запись в аккаунт и скачивание разрешены. */
    val signedIn: Boolean,
    /** Трек можно поставить в очередь ([isQueueable]). */
    val queueable: Boolean,
    /** FckCensor включён. */
    val fckCensor: Boolean,
    /** Подпись текущей замены FckCensor у трека; `null` — замены нет. */
    val replacementLabel: String?,
    /** У трека есть офлайн-копия. */
    val stored: Boolean = false,
    /** Копия лежит только как прослушанное. */
    val playedOnly: Boolean = false,
) {
    /**
     * Плитка «Скачать» превращается в «Удалить из скачанного». Прослушанное сначала предлагаем
     * закрепить: иначе его молча вытеснит предел; удаление такой копии — строкой в списке.
     */
    val tileRemoves: Boolean get() = stored && !(playedOnly && signedIn)

    /** Номер, который знает Яндекс: у своих файлов и треков из списка FckCensor действий аккаунта нет. */
    val inCatalog: Boolean get() = YandexApi.isNumericId(track.id) && !ownTrack(track.id)
}

/**
 * Плитки верхнего ряда: «Скачать» — только с подтверждённым Плюсом («Удалить из скачанного» есть и
 * без сети), «Не нравится» — только для трека с номером.
 */
internal fun menuTiles(input: MenuInput): List<MenuTile> = buildList {
    add(MenuTile.Like)
    if (input.signedIn && input.inCatalog) add(MenuTile.Dislike)
    add(MenuTile.Share)
    if (input.signedIn || input.stored) add(MenuTile.Download)
}

/**
 * Строки списка меню по порядку. Очередь и «Моя волна по треку» скрыты у недоступного трека;
 * «В плейлист» — только для трека с настоящим номером и при подтверждённом Плюсе; переходы — если
 * есть куда идти. Пункты FckCensor — только при включённом плагине.
 */
internal fun menuEntries(input: MenuInput): List<MenuEntry> = buildList {
    val track = input.track
    if (input.queueable) {
        add(MenuEntry(MenuAction.PlayNext, "Играть следующим"))
        add(MenuEntry(MenuAction.AddToQueue, "Добавить в конец очереди"))
    }
    if (input.queueable && input.inCatalog) {
        add(MenuEntry(MenuAction.WaveByTrack, "Моя волна по треку"))
    }
    if (input.signedIn && input.inCatalog) {
        add(MenuEntry(MenuAction.AddToPlaylist, "Добавить в плейлист"))
    }
    if (input.signedIn) add(MenuEntry(MenuAction.SaveFile, "Сохранить файлом"))
    if (input.stored && !input.tileRemoves) {
        add(MenuEntry(MenuAction.RemoveDownloaded, "Удалить из скачанного"))
    }
    add(MenuEntry(MenuAction.ShowLyrics, "Показать текст песни"))
    if (input.canNavigate) {
        if (albumRouteOf(track) != null) add(MenuEntry(MenuAction.GoAlbum, "Перейти к альбому"))
        when (val entry = artistMenuEntry(track)) {
            ArtistMenuEntry.None -> Unit
            is ArtistMenuEntry.Single -> add(MenuEntry(MenuAction.GoArtist, "К исполнителю: ${entry.artist.name}"))
            ArtistMenuEntry.Many -> add(MenuEntry(MenuAction.GoArtists, "К исполнителю…"))
        }
    }
    add(MenuEntry(MenuAction.About, "О треке"))
    // FckCensor: ручные замены звука (как в меню трека на десктопе).
    if (input.fckCensor) {
        add(MenuEntry(MenuAction.ReplaceWith, "Заменить на…"))
        add(MenuEntry(MenuAction.PickFile, "Свой файл…"))
        input.replacementLabel?.let { add(MenuEntry(MenuAction.ClearReplacement, "Убрать замену ($it)")) }
    }
    add(MenuEntry(MenuAction.Report, "Сообщить о проблеме"))
}
