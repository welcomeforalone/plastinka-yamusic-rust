package ru.plastinka.playback

import androidx.media3.common.Player
import java.lang.reflect.Proxy
import kotlin.test.Test
import kotlin.test.assertEquals
import kotlin.test.assertFalse
import kotlin.test.assertNotEquals
import kotlin.test.assertTrue

class SyncForwardingPlayerTest {

    /** Значение по умолчанию для аргумента типа [type]. */
    private fun defaultOf(type: Class<*>): Any? = when (type) {
        java.lang.Boolean.TYPE -> false
        java.lang.Integer.TYPE -> 0
        java.lang.Long.TYPE -> 0L
        java.lang.Float.TYPE -> 0f
        java.lang.Double.TYPE -> 0.0
        Player.Commands::class.java -> Player.Commands.EMPTY
        else -> null
    }

    /**
     * Обёртка слушателя передаёт каждое событие [Player.Listener] — все они методы Java-интерфейса
     * с реализацией по умолчанию, их и терять было бы легче всего. Набор команд (`Player.Commands`)
     * держится на `SparseBooleanArray` из Android; в тестах его заменяет настоящая реализация
     * (`src/test/java/android/util/SparseBooleanArray.kt`), поэтому набор здесь собирается и
     * проходит обёртку как есть. Подмену набора проверяют тесты ниже.
     */
    @Test
    fun listenerForwardsEveryEvent() {
        val calls = mutableListOf<String>()
        val inner = Proxy.newProxyInstance(
            Player.Listener::class.java.classLoader,
            arrayOf(Player.Listener::class.java),
        ) { _, method, _ ->
            calls.add(method.name + method.parameterTypes.joinToString(",", "(", ")") { it.simpleName })
            null
        } as Player.Listener
        val wrapper = SyncForwardingPlayer.commandsListener(inner) { it }

        val methods = Player.Listener::class.java.methods.filter { it.declaringClass == Player.Listener::class.java }
        assertTrue(methods.size > 20, "методов слушателя: ${methods.size}")
        for (method in methods) {
            method.invoke(wrapper, *method.parameterTypes.map(::defaultOf).toTypedArray())
        }
        val expected = methods.map { m -> m.name + m.parameterTypes.joinToString(",", "(", ")") { it.simpleName } }
        assertEquals(expected.sorted(), calls.sorted())
    }

    @Test
    fun listenerEqualityIsByReference() {
        val inner = object : Player.Listener {}
        val a = SyncForwardingPlayer.commandsListener(inner) { it }
        val b = SyncForwardingPlayer.commandsListener(inner) { it }
        assertTrue(a == a)
        assertFalse(a == b)
        assertEquals(a.hashCode(), a.hashCode())
        assertNotEquals(a.toString(), "")
    }

    private val always = SyncForwardingPlayer.ALWAYS.toList()

    /** Набор из одной команды, которой в [SyncForwardingPlayer.ALWAYS] нет. */
    private fun playPauseOnly(): Player.Commands =
        Player.Commands.Builder().add(Player.COMMAND_PLAY_PAUSE).build()

    /**
     * «Следующий» и «Предыдущий» добавляются всегда, остальные команды остаются как были, а чужие не
     * появляются. Само `Player.Commands` — по-настоящему (см. замену `SparseBooleanArray`), поэтому
     * `contains` способен ответить и «да», и «нет»: проверяем оба.
     */
    @Test
    fun withAlwaysAddsSeekCommandsAndKeepsTheRest() {
        val source = playPauseOnly()
        for (command in always) assertFalse(source.contains(command), "исходный набор уже содержит $command")

        val result = SyncForwardingPlayer.withAlways(source)

        for (command in always) assertTrue(result.contains(command), "нет команды $command")
        assertTrue(result.contains(Player.COMMAND_PLAY_PAUSE))
        assertFalse(result.contains(Player.COMMAND_STOP))
        // Исходный набор неизменяемый: подмена возвращает новый.
        for (command in always) assertFalse(source.contains(command), "исходный набор изменился: $command")
    }

    /** `onAvailableCommandsChanged` приходит к слушателю уже с добавленными командами, остальные события — как есть. */
    @Test
    fun listenerWrapperTransformsAvailableCommands() {
        val received = mutableListOf<Player.Commands>()
        val inner = object : Player.Listener {
            override fun onAvailableCommandsChanged(availableCommands: Player.Commands) {
                received.add(availableCommands)
            }
        }
        val wrapper = SyncForwardingPlayer.commandsListener(inner) { SyncForwardingPlayer.withAlways(it) }

        wrapper.onAvailableCommandsChanged(playPauseOnly())

        val commands = received.single()
        for (command in always) assertTrue(commands.contains(command), "слушатель не получил команду $command")
        assertTrue(commands.contains(Player.COMMAND_PLAY_PAUSE))
        assertFalse(commands.contains(Player.COMMAND_STOP))
    }
}
