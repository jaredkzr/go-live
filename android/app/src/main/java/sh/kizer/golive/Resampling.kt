package sh.kizer.golive

import kotlin.math.max

private const val MINUTE = 60_000L
private const val HOUR = 60 * MINUTE
private const val DAY = 24 * HOUR

/** Bucket sizes for a span, from shared/spec.json as golive-server uses them. */
object Resampling {
    /** About how many points a chart has; sets the bucket size. */
    const val TARGET_POINTS = Spec.TARGET_POINTS

    /** The smallest nice bucket (one that divides a day) giving at most [targetPoints] over [spanMs]; one day at most. */
    fun bucketFor(spanMs: Long, targetPoints: Int = TARGET_POINTS): Long =
        Spec.NICE_BUCKETS_MS.firstOrNull { it * targetPoints >= spanMs } ?: DAY

    /** "5 minutes", "an hour", "a day", for the chart's caption. */
    fun describe(bucketMs: Long): String = when {
        bucketMs == DAY -> "a day"
        bucketMs >= HOUR -> plural(bucketMs / HOUR, "hour")
        else -> plural(bucketMs / MINUTE, "minute")
    }

    private fun plural(n: Long, unit: String) = if (n == 1L) (if (unit == "hour") "an hour" else "a $unit") else "$n ${unit}s"
}

/** Where a chart's line breaks: gaps long enough to be an outage rather than a missed reading. */
object Gaps {
    /**
     * Longest step between bucket starts drawn as one line, as the dashboard
     * draws it too: a missed bucket or two is not an outage; ten minutes
     * without a reading is.
     */
    fun gapMs(bucketMs: Long): Long = max(Spec.GAP_BUCKETS * bucketMs, Spec.GAP_MIN_MS)

    /** Splits buckets into runs without gaps longer than [gapMs]. */
    fun runs(buckets: List<Bucket>, gapMs: Long): List<List<Bucket>> {
        val out = mutableListOf<MutableList<Bucket>>()
        for (b in buckets) {
            val run = out.lastOrNull()
            if (run == null || b.start - run.last().start > gapMs) out += mutableListOf(b) else run += b
        }
        return out
    }
}
