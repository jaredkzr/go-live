package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import java.time.LocalDate
import java.time.ZoneOffset

class ServerDataTest {
    @Test
    fun readsSeriesWithReceivers() {
        // As golive-server's /api/series sends it.
        val json = """{"metric":"co2","window":{"bucket":300000,"from":1000,"offset":-28800000,"to":601000},
            "points":[[1000,650.0,600.0,700.0,2,[[null,1],[3,1]]],[301000,640.0,640.0,640.0,1,[[3,1]]]]}"""
        val s = ServerData.series(json)
        assertEquals(Window(1000, 601000, 300000, -28800000), s.window)
        assertEquals(Bucket(1000, 650.0, 600.0, 700.0, 2), s.buckets[0])
        assertEquals(listOf(listOf(null to 1, 3L to 1), listOf(3L to 1)), s.receivers)
        // The window's summary weights each bucket's average by its readings.
        assertEquals(Bucket(1000, 646.6666666666666, 600.0, 700.0, 3), ServerData.summary(s.window, s.buckets))
    }

    @Test
    fun readsPhonesDailyAndLatest() {
        val phones = ServerData.phones(
            """[{"id":2,"last_push":null,"name":"Tablet","paired_at":5,"readings":0,"revoked_at":9},
               {"id":1,"last_push":7,"name":"Pixel","paired_at":4,"readings":3,"revoked_at":null}]""",
        )
        assertEquals(listOf(ServerData.Phone(1, "Pixel", 7, false), ServerData.Phone(2, "Tablet", null, true)), phones)

        val days = ServerData.daily(
            """{"metric":"co2","from":"2026-11-28","to":"2026-11-29","days":[{"date":"2026-11-29","start":10,"end":20,
               "count":3,"avg":650.0,"min":600.0,"max":700.0,"measured_ms":180000,"band_ms":[120000,60000,0,0],
               "receiver_ms":[[null,120000],[1,60000]]}]}""",
        )
        assertEquals(LocalDate.of(2026, 11, 29), days[0].date)
        assertEquals(listOf(120000L, 60000L, 0L, 0L), days[0].bandMs)
        assertEquals(listOf(null to 120000L, 1L to 60000L), days[0].receiverMs)

        val latest = ServerData.latest(
            """[{"device":{"address":"A","name":"AirGradient Go 1018"},"reading":{"time":5,"device":"A","packet_id":7,
                "pm25":4.0,"co2":640.0,"temperature":null,"rssi":-60,"phone_id":null}},
               {"device":{"address":"B","name":null},"reading":{"time":9,"device":"B","packet_id":1,"co2":500.0,"phone_id":1}}]""",
        )!!
        assertEquals(9L, latest.reading.time)
        assertEquals(1L, latest.phoneId)
        assertNull(latest.deviceName)
        assertNull(ServerData.latest("[]"))
    }

    @Test
    fun readsAPageOfChanges() {
        val c = ServerData.changes(
            """{"readings":[{"time":5,"device":"A","packet_id":7,"co2":640.0,"phone_id":null,"seq":3},
                {"time":9,"device":"A","packet_id":8,"pm25":4.0,"phone_id":2,"seq":4}],
               "next":4,"remaining":10,"phones":[{"id":2,"name":"Tablet","last_push":null,"revoked_at":null}]}""".trimIndent(),
        )
        assertEquals(listOf(7 to null, 8 to 2L), c.rows.map { it.first.packetId to it.second })
        assertEquals(640.0, c.rows[0].first.co2!!, 0.0)
        assertEquals(4L to 10L, c.next to c.remaining)
        assertEquals("Tablet", c.phones.single().name)
    }

    @Test
    fun summarizesDaysLikeTheServer() {
        // golive-server's daily.rs test: three readings a minute apart, then a long gap, all on day one.
        val zone = ZoneOffset.UTC
        val days = Daily.days(zone, LocalDate.of(2026, 1, 1), LocalDate.of(2026, 1, 3))
        val start = days[0].second
        val minute = 60_000L
        // The last two from phone 4, the first two from the desktop.
        val values = listOf(
            Triple(start, 700.0, null), Triple(start + minute, 900.0, null),
            Triple(start + 2 * minute, 1200.0, 4L), Triple(start + 3 * 3_600_000, 2000.0, 4L),
        )
        val out = Daily.summarize(Metric.CO2, values, days)
        assertEquals(1, out.size)
        val d = out[0]
        assertEquals(LocalDate.of(2026, 1, 1), d.date)
        assertEquals(listOf(minute, minute, Daily.MAX_WEIGHT, Daily.MAX_WEIGHT), d.bandMs)
        assertEquals(2 * minute + 2 * Daily.MAX_WEIGHT, d.measuredMs)
        assertEquals(1200.0, d.avg, 1e-9)
        assertEquals(listOf(null to 2 * minute, 4L to 2 * Daily.MAX_WEIGHT), d.receiverMs)
    }
}
