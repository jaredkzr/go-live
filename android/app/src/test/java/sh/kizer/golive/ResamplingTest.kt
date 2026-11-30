package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Test

class ResamplingTest {
    private val minute = 60_000L

    @Test
    fun describesBucketSizes() {
        assertEquals("2 minutes", Resampling.describe(2 * minute))
        assertEquals("an hour", Resampling.describe(60 * minute))
        assertEquals("3 hours", Resampling.describe(180 * minute))
        assertEquals("a day", Resampling.describe(24 * 60 * minute))
    }

    @Test
    fun summaryWeightsEachBucketByItsReadings() {
        val w = Window(1000, 601000, 300000, 0)
        val buckets = listOf(Bucket(1000, 650.0, 600.0, 700.0, 2), Bucket(301000, 640.0, 640.0, 640.0, 1))
        assertEquals(Bucket(1000, 646.6666666666666, 600.0, 700.0, 3), Buckets.summary(w, buckets))
        assertEquals(null, Buckets.summary(w, emptyList()))
    }

    @Test
    fun readsPhones() {
        val phones = ServerData.phones(
            """[{"id":2,"last_push":null,"name":"Tablet","paired_at":5,"readings":0,"revoked_at":9},
               {"id":1,"last_push":7,"name":"Pixel","paired_at":4,"readings":3,"revoked_at":null}]""",
        )
        assertEquals(listOf(ServerData.Phone(1, "Pixel", 7, false), ServerData.Phone(2, "Tablet", null, true)), phones)
    }
}
