package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Test

class SmoothingTest {
    private val minute = 60_000L

    @Test
    fun bucketSizesSnapToNiceDurations() {
        assertEquals(minute, Resampling.bucketFor(60 * minute))
        assertEquals(minute, Resampling.bucketFor(240 * minute))
        assertEquals(5 * minute, Resampling.bucketFor(24 * 60 * minute))
        assertEquals(60 * minute, Resampling.bucketFor(7 * 24 * 60 * minute))
        assertEquals(3 * 60 * minute, Resampling.bucketFor(30 * 24 * 60 * minute))
        assertEquals(24 * 60 * minute, Resampling.bucketFor(365L * 24 * 60 * minute))
        assertEquals("2 minutes", Resampling.describe(2 * minute))
        assertEquals("an hour", Resampling.describe(60 * minute))
        assertEquals("a day", Resampling.describe(24 * 60 * minute))
    }

    @Test
    fun aMissedMinuteIsNotAGapButTenMinutesIs() {
        val buckets = listOf(0L, 1, 3, 4, 20, 21).map { Bucket(it * minute, 1.0, 1.0, 1.0, 1) }
        val runs = Smoothing.runs(buckets, Smoothing.gapMs(minute))
        assertEquals(listOf(4, 2), runs.map { it.size })
    }

}
