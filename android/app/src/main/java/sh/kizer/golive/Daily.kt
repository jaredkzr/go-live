package sh.kizer.golive

import java.time.LocalDate

/**
 * Per-day statistics over local calendar days, as golive-server's daily.rs
 * computes them (shared/vectors/daily.json holds both to the same results):
 * each reading stands for the time until the next one, at most the spec's
 * daily_max_weight_ms.
 */
object Daily {
    private const val MINUTE = 60_000L
    const val MAX_WEIGHT = Spec.DAILY_MAX_WEIGHT_MS

    data class Day(
        val date: LocalDate,
        val start: Long,
        val end: Long,
        val count: Int,
        val avg: Double,
        val min: Double,
        val max: Double,
        /** Time covered by readings. */
        val measuredMs: Long,
        /** Time in each of the metric's bands, in its order. */
        val bandMs: List<Long>,
        /** Time covered by each receiver's readings (server ids; null: the desktop); empty when not paired. */
        val receiverMs: List<Pair<Long?, Long>>,
    )

    /** Local midnight starting [date]; where it doesn't exist (DST at 00:00), the day's first instant. */
    fun midnight(zone: java.time.ZoneId, date: LocalDate): Long = date.atStartOfDay(zone).toInstant().toEpochMilli()

    /** [first]..[last] inclusive, as (date, start, end). */
    fun days(zone: java.time.ZoneId, first: LocalDate, last: LocalDate): List<Triple<LocalDate, Long, Long>> =
        generateSequence(first) { it.plusDays(1) }.takeWhile { !it.isAfter(last) }
            .map { Triple(it, midnight(zone, it), midnight(zone, it.plusDays(1))) }.toList()

    /**
     * Summarizes (time, value, receiver) readings, oldest first, per day; days
     * without readings are left out. Receivers are server ids (null: the desktop).
     */
    fun summarize(metric: Metric, values: List<Triple<Long, Double, Long?>>, days: List<Triple<LocalDate, Long, Long>>): List<Day> {
        val out = mutableListOf<Day>()
        var i = 0
        for ((date, start, end) in days) {
            while (i < values.size && values[i].first < start) i++
            val first = i
            while (i < values.size && values[i].first < end) i++
            if (i == first) continue
            val bandMs = LongArray(metric.bands.size)
            val receiverMs = mutableListOf<Pair<Long?, Long>>()
            var measured = 0L
            var sum = 0.0
            var lo = Double.POSITIVE_INFINITY
            var hi = Double.NEGATIVE_INFINITY
            for (k in first until i) {
                val (t, v, rx) = values[k]
                sum += v
                lo = minOf(lo, v)
                hi = maxOf(hi, v)
                val w = weight(values, k, t)
                measured += w
                val at = receiverMs.indexOfFirst { it.first == rx }
                if (at < 0) receiverMs += rx to w else receiverMs[at] = rx to receiverMs[at].second + w
                val b = metric.bands.indexOfFirst { v <= it.upTo }
                if (b >= 0) bandMs[b] += w
            }
            out += Day(date, start, end, i - first, sum / (i - first), lo, hi, measured, bandMs.toList(), receiverMs)
        }
        return out
    }

    private fun weight(values: List<Triple<Long, Double, Long?>>, i: Int, t: Long): Long {
        val gap = when {
            i + 1 < values.size -> values[i + 1].first - t
            i > 0 -> t - values[i - 1].first
            else -> MINUTE
        }
        return gap.coerceIn(0, MAX_WEIGHT)
    }
}
