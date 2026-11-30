package sh.kizer.golive

import org.json.JSONArray
import org.json.JSONObject
import java.time.LocalDate

/**
 * golive-server's answers, read into the app's types: its series and daily
 * summaries cover every receiver (the desktop's scanner and paired phones),
 * so charts can show more than this phone heard. Receivers are a phone id,
 * or null for the desktop.
 */
object ServerData {
    /** Readings each receiver contributed: (phone id or null for the desktop, count). */
    typealias Receivers = List<Pair<Long?, Int>>

    data class Series(val window: Window, val buckets: List<Bucket>, val receivers: List<Receivers>)

    data class Phone(val id: Long, val name: String, val lastPush: Long?, val removed: Boolean)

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
        /** Time covered by each receiver's readings; empty for this phone's own data. */
        val receiverMs: List<Pair<Long?, Long>>,
    )

    /** The newest reading the server has, and who heard it. */
    data class Latest(val reading: Reading, val phoneId: Long?, val deviceName: String?)

    private fun JSONObject.longOrNull(key: String): Long? = if (isNull(key) || !has(key)) null else getLong(key)
    private fun JSONObject.doubleOrNull(key: String): Double? = if (isNull(key) || !has(key)) null else getDouble(key)
    private fun JSONArray.longOrNull(i: Int): Long? = if (isNull(i)) null else getLong(i)

    /** `/api/series`: `{window, points: [[start, avg, min, max, count, [[phone, n], …]], …]}`. */
    fun series(json: String): Series {
        val o = JSONObject(json)
        val w = o.getJSONObject("window")
        val window = Window(w.getLong("from"), w.getLong("to"), w.getLong("bucket"), w.getLong("offset"))
        val points = o.getJSONArray("points")
        val buckets = ArrayList<Bucket>(points.length())
        val receivers = ArrayList<Receivers>(points.length())
        for (i in 0 until points.length()) {
            val p = points.getJSONArray(i)
            buckets += Bucket(p.getLong(0), p.getDouble(1), p.getDouble(2), p.getDouble(3), p.getInt(4))
            val rx = p.optJSONArray(5) ?: JSONArray()
            receivers += (0 until rx.length()).map { j -> rx.getJSONArray(j).let { it.longOrNull(0) to it.getInt(1) } }
        }
        return Series(window, buckets, receivers)
    }

    /** `/api/phones`, in pairing order. */
    fun phones(json: String): List<Phone> {
        val a = JSONArray(json)
        return (0 until a.length()).map { i ->
            val p = a.getJSONObject(i)
            Phone(p.getLong("id"), p.getString("name"), p.longOrNull("last_push"), p.longOrNull("revoked_at") != null)
        }.sortedBy { it.id }
    }

    /** `/api/daily`'s days. */
    fun daily(json: String): List<Day> {
        val days = JSONObject(json).getJSONArray("days")
        return (0 until days.length()).map { i ->
            val d = days.getJSONObject(i)
            val bands = d.getJSONArray("band_ms")
            val rx = d.optJSONArray("receiver_ms") ?: JSONArray()
            Day(
                date = LocalDate.parse(d.getString("date")),
                start = d.getLong("start"),
                end = d.getLong("end"),
                count = d.getInt("count"),
                avg = d.getDouble("avg"),
                min = d.getDouble("min"),
                max = d.getDouble("max"),
                measuredMs = d.getLong("measured_ms"),
                bandMs = (0 until bands.length()).map { bands.getLong(it) },
                receiverMs = (0 until rx.length()).map { j -> rx.getJSONArray(j).let { it.longOrNull(0) to it.getLong(1) } },
            )
        }
    }

    private fun reading(r: JSONObject) = Reading(
        time = r.getLong("time"),
        device = r.getString("device"),
        packetId = r.getInt("packet_id"),
        pm1 = r.doubleOrNull("pm1"),
        pm25 = r.doubleOrNull("pm25"),
        pm10 = r.doubleOrNull("pm10"),
        co2 = r.doubleOrNull("co2"),
        temperature = r.doubleOrNull("temperature"),
        humidity = r.doubleOrNull("humidity"),
        battery = r.doubleOrNull("battery"),
        rssi = r.longOrNull("rssi")?.toInt(),
    )

    /** `/api/latest`: the newest reading across the server's Gos, or null with none. */
    fun latest(json: String): Latest? {
        val a = JSONArray(json)
        return (0 until a.length()).mapNotNull { i ->
            val item = a.getJSONObject(i)
            val r = item.optJSONObject("reading") ?: return@mapNotNull null
            val device = item.optJSONObject("device")
            Latest(reading(r), r.longOrNull("phone_id"), device?.optString("name")?.takeIf { it.isNotEmpty() && !device.isNull("name") })
        }.maxByOrNull { it.reading.time }
    }

    /** One page of `/api/changes`: readings with their receivers, where the next page starts, what's left, and the phones. */
    data class Changes(val rows: List<Pair<Reading, Long?>>, val next: Long, val remaining: Long, val phones: List<Phone>)

    fun changes(json: String): Changes {
        val o = JSONObject(json)
        val a = o.getJSONArray("readings")
        val rows = (0 until a.length()).map { i -> a.getJSONObject(i).let { reading(it) to it.longOrNull("phone_id") } }
        return Changes(rows, o.getLong("next"), o.getLong("remaining"), phones(o.getJSONArray("phones").toString()))
    }

    /** Aggregates over a window's buckets, weighting each average by its count. */
    fun summary(window: Window, buckets: List<Bucket>): Bucket? {
        val n = buckets.sumOf { it.count }
        if (n == 0) return null
        return Bucket(
            start = window.from,
            avg = buckets.sumOf { it.avg * it.count } / n,
            min = buckets.minOf { it.min },
            max = buckets.maxOf { it.max },
            count = n,
        )
    }
}

/**
 * Per-day statistics over local calendar days, as golive-server's daily.rs
 * computes them, for when the server can't be reached: each reading stands
 * for the time until the next one, at most ten minutes.
 */
object Daily {
    private const val MINUTE = 60_000L
    const val MAX_WEIGHT = 10 * MINUTE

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
    fun summarize(metric: Metric, values: List<Triple<Long, Double, Long?>>, days: List<Triple<LocalDate, Long, Long>>): List<ServerData.Day> {
        val out = mutableListOf<ServerData.Day>()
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
            out += ServerData.Day(date, start, end, i - first, sum / (i - first), lo, hi, measured, bandMs.toList(), receiverMs)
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
