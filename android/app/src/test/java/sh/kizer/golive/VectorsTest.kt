package sh.kizer.golive

import org.json.JSONArray
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test
import sh.kizer.golive.ReadingStore.Companion.DESKTOP
import sh.kizer.golive.ReadingStore.Companion.Present
import sh.kizer.golive.ReadingStore.Companion.decide
import sh.kizer.golive.ReadingStore.Companion.sameMeasurement
import java.io.File
import java.time.LocalDate
import java.time.ZoneOffset
import java.util.Locale
import java.util.TimeZone

/**
 * The shared cases in shared/vectors, which golive-server's `vectors.rs`
 * and API tests run too: the two receivers can't drift apart without
 * failing a build. Gradle passes the folder as the `vectors` property.
 */
class VectorsTest {
    private fun load(name: String): JSONObject {
        val dir = System.getProperty("vectors") ?: error("run through Gradle: the vectors property names shared/vectors")
        return JSONObject(File(dir, name).readText())
    }

    private fun JSONArray.objects() = (0 until length()).map { getJSONObject(it) }
    private fun JSONArray.arrays() = (0 until length()).map { getJSONArray(it) }
    private fun JSONObject.doubleOrNull(key: String): Double? = if (isNull(key) || !has(key)) null else getDouble(key)
    private fun JSONObject.longOrNull(key: String): Long? = if (isNull(key) || !has(key)) null else getLong(key)
    private fun JSONArray.longOrNull(i: Int): Long? = if (isNull(i)) null else getLong(i)
    private fun JSONObject.stringOrNull(key: String): String? = if (isNull(key) || !has(key)) null else getString(key)

    /** JSON objects as maps, numbers as doubles, to compare by value. */
    private fun plain(a: JSONArray): List<Map<String, Any>> = a.objects().map { o ->
        o.keys().asSequence().associateWith { k -> o.get(k).let { if (it is Number) it.toDouble() else it } }
    }

    private fun hex(s: String) = ByteArray(s.length / 2) { s.substring(2 * it, 2 * it + 2).toInt(16).toByte() }

    private fun units(o: JSONObject) = Units(fahrenheit = o.getBoolean("fahrenheit"), pmUsAqi = o.getBoolean("pm_us_aqi"))

    private fun metric(key: String) = Metric.entries.single { it.column == key }

    private fun reading(o: JSONObject) = Reading(
        time = o.getLong("time"),
        device = o.getString("device"),
        packetId = o.getInt("packet_id"),
        pm1 = o.doubleOrNull("pm1"),
        pm25 = o.doubleOrNull("pm25"),
        pm10 = o.doubleOrNull("pm10"),
        co2 = o.doubleOrNull("co2"),
        temperature = o.doubleOrNull("temperature"),
        humidity = o.doubleOrNull("humidity"),
        battery = o.doubleOrNull("battery"),
        rssi = o.longOrNull("rssi")?.toInt(),
    )

    @Test
    fun specMatchesTheEnums() {
        assertEquals(Spec.LEVEL_KEYS.map { it.uppercase() }, Level.entries.map { it.name })
        assertEquals(Spec.METRICS.map { it.key }, Metric.entries.map { it.column })
        assertEquals(Spec.RANGES.map { it.first }, TrendRange.entries.map { it.key })
    }

    @Test
    fun bthome() {
        val v = load("bthome.json")
        for (c in v.getJSONArray("packets").objects()) {
            val name = c.getString("name")
            val got = Bthome.decode(hex(c.getString("hex")))
            if (c.isNull("packet")) {
                assertNull(name, got)
                continue
            }
            val p = c.getJSONObject("packet")
            val want = Bthome.Packet(
                packetId = p.longOrNull("packet_id")?.toInt(),
                battery = p.doubleOrNull("battery"),
                temperature = p.doubleOrNull("temperature"),
                humidity = p.doubleOrNull("humidity"),
                pm1 = p.doubleOrNull("pm1"),
                pm25 = p.doubleOrNull("pm25"),
                pm10 = p.doubleOrNull("pm10"),
                co2 = p.doubleOrNull("co2"),
                trigger = p.getBoolean("trigger"),
                truncated = p.getBoolean("truncated"),
            )
            assertEquals(name, want, got)
            assertEquals(name, c.getBoolean("looks_like_go"), got!!.looksLikeGo)
        }
        for (c in v.getJSONArray("units").objects()) {
            val want = if (c.isNull("units")) null else units(c.getJSONObject("units"))
            assertEquals(c.getString("hex"), want, Units.decode(hex(c.getString("hex"))))
        }
    }

    @Test
    fun metrics() {
        val v = load("metrics.json")
        for (c in v.getJSONArray("bands").objects()) {
            val band = metric(c.getString("metric")).band(c.getDouble("value"))
            assertEquals(c.toString(), c.stringOrNull("level"), band?.level?.name?.lowercase())
            assertEquals(c.toString(), c.stringOrNull("label"), band?.label)
        }
        for (c in v.getJSONArray("aqi_pm25").arrays()) {
            assertEquals(c.toString(), c.getInt(1), Aqi.fromPm25(c.getDouble(0)))
        }
        for (c in v.getJSONArray("format").objects()) {
            val m = metric(c.getString("metric"))
            val (value, u) = c.getDouble("value") to units(c.getJSONObject("units"))
            assertEquals(c.toString(), c.getString("text"), m.format(value, u, Locale.ROOT))
            assertEquals(c.toString(), c.getString("with_unit"), m.formatWithUnit(value, u, Locale.ROOT))
        }
    }

    @Test
    fun buckets() {
        val v = load("buckets.json")
        for (c in v.getJSONArray("bucket_for").arrays()) assertEquals(c.toString(), c.getLong(1), Resampling.bucketFor(c.getLong(0)))
        for (c in v.getJSONArray("bucket_start").arrays()) {
            assertEquals(c.toString(), c.getLong(3), Buckets.start(c.getLong(0), c.getLong(1), c.getLong(2)))
        }
        for (c in v.getJSONArray("windows").objects()) {
            val zone = TimeZone.getTimeZone(ZoneOffset.ofTotalSeconds((c.getLong("offset") / 1000).toInt()))
            val range = TrendRange.entries.single { it.spanMs == c.getLong("span") }
            val w = range.window(c.getLong("now"), c.getLong("bucket"), zone)
            assertEquals(c.toString(), c.getLong("from") to c.getLong("to"), w.from to w.to)
        }
        for (c in v.getJSONArray("gap").arrays()) assertEquals(c.toString(), c.getLong(1), Gaps.gapMs(c.getLong(0)))
        for (c in v.getJSONArray("runs").objects()) {
            val starts = c.getJSONArray("starts").let { a -> (0 until a.length()).map { a.getLong(it) } }
            val runs = Gaps.runs(starts.map { Bucket(it, 1.0, 1.0, 1.0, 1) }, Gaps.gapMs(c.getLong("bucket")))
            val want = c.getJSONArray("runs").arrays().map { r -> (0 until r.length()).map { r.getLong(it) } }
            assertEquals(c.toString(), want, runs.map { run -> run.map { it.start } })
        }
    }

    @Test
    fun filter() {
        for (seq in load("filter.json").getJSONArray("sequences").arrays()) {
            val f = ReadingFilter()
            for (step in seq.arrays()) {
                assertEquals("$seq at $step", step.getBoolean(2), f.accept("10:BD:A3:E5:10:1A", step.getInt(0), step.getLong(1)))
            }
        }
    }

    /**
     * The phone's store applies the same rule in SQL ([ReadingStore.store]);
     * here its match ([sameMeasurement]) and decision ([decide]) run on the
     * cases. Receivers are server ids; the phone keeps the desktop as [DESKTOP].
     */
    @Test
    fun dedup() {
        fun rx(o: JSONObject): Long = if (o.get("receiver") == "desktop") DESKTOP else o.getLong("receiver")
        fun row(o: JSONObject) = Reading(time = o.getLong("time"), device = o.getString("device"), packetId = o.getInt("packet_id")) to rx(o)
        for (c in load("dedup.json").getJSONArray("cases").objects()) {
            val name = c.getString("name")
            val stored = c.getJSONArray("existing").objects().map(::row).toMutableList()
            val (incoming, receiver) = row(c.getJSONObject("incoming"))
            val match = stored.indexOfFirst { sameMeasurement(it.first, incoming) }
            val outcome = decide(stored.getOrNull(match)?.let { Present(it.second) }, receiver)
            assertEquals(name, c.getString("outcome"), outcome.name.lowercase())
            when (outcome) {
                ReadingStore.Stored.NEW -> stored += incoming to receiver
                ReadingStore.Stored.CLAIMED -> stored[match] = stored[match].first.copy(time = incoming.time) to DESKTOP
                ReadingStore.Stored.DUPLICATE -> {}
            }
            val want = c.getJSONArray("stored").objects().map(::row)
            assertEquals(name, want, stored.sortedWith(compareBy({ it.first.time }, { it.first.device })))
        }
    }

    @Test
    fun daily() {
        for (c in load("daily.json").getJSONArray("cases").objects()) {
            val zone = ZoneOffset.ofTotalSeconds((c.getLong("offset_ms") / 1000).toInt())
            val days = Daily.days(zone, LocalDate.parse(c.getString("first")), LocalDate.parse(c.getString("last")))
            val values = c.getJSONArray("values").arrays().map { Triple(it.getLong(0), it.getDouble(1), it.longOrNull(2)) }
            val got = Daily.summarize(metric(c.getString("metric")), values, days)
            val want = c.getJSONArray("days").objects().map { d ->
                Daily.Day(
                    date = LocalDate.parse(d.getString("date")),
                    start = d.getLong("start"),
                    end = d.getLong("end"),
                    count = d.getInt("count"),
                    avg = d.getDouble("avg"),
                    min = d.getDouble("min"),
                    max = d.getDouble("max"),
                    measuredMs = d.getLong("measured_ms"),
                    bandMs = d.getJSONArray("band_ms").let { a -> (0 until a.length()).map { a.getLong(it) } },
                    receiverMs = d.getJSONArray("receiver_ms").arrays().map { it.longOrNull(0) to it.getLong(1) },
                )
            }
            assertEquals(c.getString("name"), want, got)
        }
    }

    @Test
    fun csv() {
        for (c in load("csv.json").getJSONArray("rows").objects()) {
            val r = reading(c.getJSONObject("reading"))
            assertEquals(c.getString("line"), Csv.row(r, ZoneOffset.of(c.getString("offset"))))
        }
        assertEquals(Spec.CSV_HEADER, Csv.HEADER)
    }

    @Test
    fun pairing() {
        val v = load("pairing.json")
        for (c in v.getJSONArray("links").objects()) {
            assertEquals(
                Sync.Pairing(c.getString("url"), c.getLong("id"), c.getString("name"), c.getString("token")),
                Sync.parsePairLink(c.getString("link")),
            )
        }
        val refused = v.getJSONArray("refused")
        for (i in 0 until refused.length()) assertNull(refused.getString(i), Sync.parsePairLink(refused.getString(i)))
    }

    @Test
    fun push() {
        val v = load("api/push.json")
        val request = v.getJSONArray("request")
        // What Sync.encode sends is what the server answered in its test.
        val sent = JSONArray(Sync.encode(request.objects().map(::reading)))
        assertEquals(plain(request), plain(sent))
        val r = v.getJSONObject("response")
        assertEquals(
            Sync.Outcome.Sent(r.getInt("accepted"), r.getInt("duplicates"), r.getJSONArray("rejected").length()),
            Sync.outcome(200, r.toString()),
        )
    }

    @Test
    fun changes() {
        val v = load("api/changes.json")
        val page = ServerData.changes(v.getJSONObject("response").toString())
        val rows = v.getJSONArray("rows").objects()
        // The first page holds the first rows, in the order they were stored.
        val want = rows.take(page.rows.size).map { reading(it.getJSONObject("reading")) to it.longOrNull("receiver") }
        assertEquals(want, page.rows)
        assertEquals(rows.size.toLong(), page.next + page.remaining)
        assertEquals(v.getJSONArray("phones").objects().map { it.getString("name") }, page.phones.map { it.name })
    }
}
