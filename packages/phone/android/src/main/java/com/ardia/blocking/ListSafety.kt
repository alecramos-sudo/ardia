package com.ardia.blocking

data class ListBudget(
    val maxRulesPerList: Int = 250_000,
    val maxCharsPerList: Long = 16_000_000,
    val maxRulesTotal: Int = 500_000,
    val maxCharsTotal: Long = 40_000_000,
)

class FilterListTooLargeException(val listId: String) : Exception("filter list $listId is over its budget")

internal object ListRegex {
    const val MAX_SOURCE_LENGTH = 8_192
    const val MAX_PROGRAM_SIZE = 4_096
    const val MAX_INPUT_LENGTH = 8_192
    const val BASE_STEPS = 500_000
    const val STEPS_PER_CHARACTER = 256

    const val STEPS_PER_RULE_CHECK = 64
    const val MAX_UNINDEXED_PER_LIST = 128
    const val MAX_UNINDEXED_TOTAL = 256

    fun isUnindexed(filter: NetworkFilter): Boolean =
        filter.isRegex && filter.includeDomains.isEmpty() && Tokens.regexCandidates(filter.pattern).isEmpty()

    fun stepsFor(length: Int): Int = BASE_STEPS + STEPS_PER_CHARACTER * minOf(length, MAX_INPUT_LENGTH)
    const val MAX_TREE_DEPTH = 1_536L
    const val MAX_EXPANSION = 16_384L
    private const val CHECK_VERSION = 2L
    val POLICY: Int = listOf(CHECK_VERSION, MAX_SOURCE_LENGTH.toLong(), MAX_PROGRAM_SIZE.toLong(), MAX_TREE_DEPTH, MAX_EXPANSION).hashCode()
    private val budgetSkips = java.util.concurrent.atomic.AtomicLong()

    val rulesSkippedForBudget: Long get() = budgetSkips.get()

    internal fun countBudgetSkip() {
        budgetSkips.incrementAndGet()
    }

    sealed interface Checked {
        class Ready(val pattern: com.google.re2j.Pattern) : Checked

        data object Unsupported : Checked

        data object OverBudget : Checked
    }

    fun compile(source: String, matchCase: Boolean): com.google.re2j.Pattern? = (check(source, matchCase) as? Checked.Ready)?.pattern

    fun check(source: String, matchCase: Boolean): Checked {
        if (source.isEmpty() || source.length > MAX_SOURCE_LENGTH || usesQuoting(source)) return Checked.Unsupported
        val expression = withoutCaptures(source)
        return try {
            val cost = com.google.re2j.ArdiaRegexCosts.of(if (matchCase) expression else "(?i)$expression") ?: return Checked.Unsupported
            if (cost.depth > MAX_TREE_DEPTH || cost.expansion > MAX_EXPANSION) return Checked.OverBudget
            val pattern = com.google.re2j.Pattern.compile(expression, if (matchCase) 0 else com.google.re2j.Pattern.CASE_INSENSITIVE)
            if (pattern.programSize() <= MAX_PROGRAM_SIZE) Checked.Ready(pattern) else Checked.Unsupported
        } catch (error: com.google.re2j.PatternSyntaxException) {
            Checked.Unsupported
        } catch (error: RuntimeException) {
            Checked.Unsupported
        } catch (overflow: StackOverflowError) {
            Checked.OverBudget
        }
    }

    internal fun usesQuoting(source: String): Boolean {
        var index = 0
        while (index < source.length - 1) {
            if (source[index] == '\\') {
                if (source[index + 1] == 'Q' || source[index + 1] == 'E') return true
                index += 2
            } else {
                index++
            }
        }
        return false
    }

    internal fun classEnd(source: String, open: Int, to: Int = source.length): Int {
        var index = open + 1
        if (index < to && source[index] == '^') index++
        if (index < to && source[index] == ']') index++
        while (index < to) {
            when {
                source[index] == '\\' -> index += 2
                source.startsWith("[:", index) -> {
                    val close = source.indexOf(":]", index + 2)
                    index = if (close in 0 until to) close + 2 else index + 1
                }
                source[index] == ']' -> return index
                else -> index++
            }
        }
        return -1
    }

    internal fun dependsOnInputEnd(source: String): Boolean {
        var index = 0
        while (index < source.length) {
            when (source[index]) {
                '\\' -> {
                    if (index + 1 < source.length && source[index + 1] in "zbB") return true
                    index++
                }
                '[' -> {
                    val end = classEnd(source, index)
                    if (end < 0) return true
                    index = end
                }
                '$' -> return true
            }
            index++
        }
        return false
    }

    internal fun withoutCaptures(source: String): String {
        val out = StringBuilder(source.length + 16)
        var index = 0
        while (index < source.length) {
            val char = source[index]
            when {
                char == '\\' && index + 1 < source.length -> {
                    out.append(char).append(source[index + 1])
                    index += 2
                    continue
                }
                char == '[' -> {
                    val end = classEnd(source, index).let { if (it < 0) source.length - 1 else it }
                    out.append(source, index, end + 1)
                    index = end + 1
                    continue
                }
                char == '(' && !source.startsWith("(?", index) -> {
                    out.append("(?:")
                    index++
                    continue
                }
                char == '(' && (source.startsWith("(?P<", index) || (source.startsWith("(?<", index) && index + 3 < source.length && source[index + 3].isLetter())) -> {
                    val close = source.indexOf('>', index)
                    if (close > 0) {
                        out.append("(?:")
                        index = close + 1
                        continue
                    }
                }
            }
            out.append(char)
            index++
        }
        return out.toString()
    }
}
