package ru.plastinka.download

import java.net.URI

/** Хосты обложек Яндекса (для тега берём только их). */
val COVER_HOSTS = setOf(
    "avatars.yandex.net",
    "avatars.mds.yandex.net",
    "music-avatars.music.yandex.net",
)

/** Хост разрешён для обложки. */
fun isCoverHost(host: String?): Boolean = host != null && host.lowercase() in COVER_HOSTS

/**
 * Адрес обложки из шаблона Яндекса (`%%` вместо размера) или `null`: только https, только
 * хосты [COVER_HOSTS], без логина и пароля, без пробелов и управляющих знаков (как `cover_url` на ПК).
 */
fun coverUrlOf(template: String, size: String = COVER_SIZE): String? {
    // Обложки самого списка FckCensor: один размер, адрес без шаблона.
    if (template.startsWith(ru.plastinka.data.LIST_COVERS)) return ru.plastinka.data.listCoverUrl(template)
    if (!template.contains("%%") || template.length > 1800) return null
    if (template.any { it.isWhitespace() || it.isISOControl() }) return null
    val text = "https://" + template.replace("%%", size)
    val uri = try {
        URI(text)
    } catch (_: Exception) {
        return null
    }
    if (uri.scheme != "https" || uri.userInfo != null || !isCoverHost(uri.host)) return null
    return text
}
