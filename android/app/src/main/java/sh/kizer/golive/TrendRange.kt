package sh.kizer.golive

import java.util.TimeZone

/** A chart span, in the order of shared/spec.json's ranges; the bucket size comes from Resampling. */
enum class TrendRange(val key: String) {
    HOUR_1("1h"),
    HOURS_4("4h"),
    DAY_1("24h"),
    WEEK("7d"),
    MONTH("30d"),
    YEAR("1y"),
    ;

    val label: String get() = Spec.RANGES[ordinal].second
    val spanMs: Long get() = Spec.RANGES[ordinal].third

    /** The window ending at [now], in Resampling's bucket size for this span. */
    fun window(now: Long, zone: TimeZone = TimeZone.getDefault()): Window = window(now, Resampling.bucketFor(spanMs), zone)

    /**
     * The window ending at [now] in buckets of [bucketMs], aligned to local
     * time so daily buckets start at local midnight.
     */
    fun window(now: Long, bucketMs: Long, zone: TimeZone = TimeZone.getDefault()): Window {
        val offset = zone.getOffset(now).toLong()
        val end = Buckets.start(now, bucketMs, offset) + bucketMs
        return Window(from = end - spanMs, to = end, bucketMs = bucketMs, offsetMs = offset)
    }
}

/** [from, to) in epoch ms, split into buckets of [bucketMs] shifted by [offsetMs]. */
data class Window(val from: Long, val to: Long, val bucketMs: Long, val offsetMs: Long)

object Buckets {
    /** The start of the bucket holding [time]; matches the SQL in ReadingStore.series. */
    fun start(time: Long, bucketMs: Long, offsetMs: Long): Long =
        Math.floorDiv(time + offsetMs, bucketMs) * bucketMs - offsetMs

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

/** Aggregates for one bucket, or for a whole window. */
data class Bucket(val start: Long, val avg: Double, val min: Double, val max: Double, val count: Int)
