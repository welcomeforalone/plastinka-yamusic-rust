package android.util

import java.util.TreeMap

/**
 * Настоящая (не заглушечная) замена `android.util.SparseBooleanArray` для JVM-тестов.
 *
 * Media3 1.9+ в статическом инициализаторе `Player.Commands.Builder` и во всех наборах команд
 * (`FlagSet`) работает с этим классом. В `android.jar` для unit-тестов он — заглушка, которая
 * бросает «not mocked», так что `Player.Commands` (а с ним и любой `Proxy` на `Player.Listener`)
 * на JVM не загружался. Флаг `unitTests.isReturnDefaultValues` здесь не годится: он молча
 * превратил бы все заглушки Android в проекте в «0, false, null», и проверки команд проходили бы
 * при любом коде. Эта замена хранит значения по-настоящему, поэтому `Commands.contains` отвечает
 * верно и тесты видят и наличие, и отсутствие команды.
 *
 * Лежит в тестовых исходниках, в сборку приложения не попадает; на классовом пути тестов стоит
 * раньше `android.jar`. Реализованы только методы, которые вызывает Media3 (проверено по байткоду
 * `FlagSet` и `Player.Commands`), плюс несколько очевидных соседей.
 */
class SparseBooleanArray {
    // Ключи отсортированы, как в настоящем классе: `keyAt(i)` — i-й по возрастанию.
    private val values = TreeMap<Int, Boolean>()

    fun get(key: Int): Boolean = values[key] ?: false

    fun get(key: Int, valueIfKeyNotFound: Boolean): Boolean = values[key] ?: valueIfKeyNotFound

    fun put(key: Int, value: Boolean) {
        values[key] = value
    }

    fun append(key: Int, value: Boolean) {
        values[key] = value
    }

    fun delete(key: Int) {
        values.remove(key)
    }

    fun clear() {
        values.clear()
    }

    fun size(): Int = values.size

    fun keyAt(index: Int): Int {
        if (index < 0 || index >= values.size) throw ArrayIndexOutOfBoundsException(index)
        return values.keys.elementAt(index)
    }

    fun valueAt(index: Int): Boolean {
        if (index < 0 || index >= values.size) throw ArrayIndexOutOfBoundsException(index)
        return values.values.elementAt(index)
    }

    fun indexOfKey(key: Int): Int = values.keys.indexOf(key).let { if (it < 0) it.inv() else it }

    override fun equals(other: Any?): Boolean =
        other is SparseBooleanArray && values == other.values

    override fun hashCode(): Int = values.hashCode()

    override fun toString(): String = values.toString()
}
