package ru.plastinka.playback

import java.util.concurrent.ConcurrentHashMap

/**
 * Ссылки на звук, закреплённые за треками очереди (только память). Пока трек играет, каждое
 * открытие потока (перемотка, повтор после обрыва) берёт одну и ту же ссылку: заново решённая
 * ссылка может вести на другой файл (другой кодек и размер), и байтовые смещения карты перемотки
 * ему не подойдут. Закрепляются только успешные ссылки; сами ссылки и токен никуда не пишутся.
 * Потокобезопасен: [get] и [put] зовёт поток загрузчика, остальное — главный.
 */
class StreamLinks {
    private val links = ConcurrentHashMap<String, ResolvedSound.Url>()

    /** Закреплённая ссылка трека [trackId] или `null`. */
    fun get(trackId: String): ResolvedSound.Url? = links[trackId]

    /** Закрепляет ссылку трека [trackId]. */
    fun put(trackId: String, url: ResolvedSound.Url) {
        links[trackId] = url
    }

    /** Трек откроется с новым решением ссылки. */
    fun drop(trackId: String) {
        links.remove(trackId)
    }

    /** Сброс всех закреплений (смена качества, повторный вход). */
    fun clear() {
        links.clear()
    }

    /** Оставляет закрепления только для треков из [ids]. */
    fun retainOnly(ids: Set<String>) {
        links.keys.retainAll(ids)
    }

    /** Сколько ссылок закреплено (для тестов). */
    val size: Int get() = links.size
}
