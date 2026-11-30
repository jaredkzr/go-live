package sh.kizer.golive

import org.json.JSONArray
import org.json.JSONObject

/**
 * golive-server's answers that the phone reads while syncing: pages of
 * `/api/changes` and the paired phones. Receivers are a phone's server id,
 * or null for the desktop. shared/vectors/api holds the server's answers,
 * which both test suites check.
 */
object ServerData {
    /** Readings each receiver contributed to a bucket: (phone id or null for the desktop, count). */
    typealias Receivers = List<Pair<Long?, Int>>

    data class Phone(val id: Long, val name: String, val lastPush: Long?, val removed: Boolean)

    private fun JSONObject.longOrNull(key: String): Long? = if (isNull(key) || !has(key)) null else getLong(key)
    private fun JSONObject.doubleOrNull(key: String): Double? = if (isNull(key) || !has(key)) null else getDouble(key)

    /** `/api/phones` (or a page's phones), in pairing order. */
    fun phones(json: String): List<Phone> = phones(JSONArray(json))

    private fun phones(a: JSONArray): List<Phone> = (0 until a.length()).map { i ->
        val p = a.getJSONObject(i)
        Phone(p.getLong("id"), p.getString("name"), p.longOrNull("last_push"), p.longOrNull("revoked_at") != null)
    }.sortedBy { it.id }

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

    /** One page of `/api/changes`: readings with their receivers, where the next page starts, what's left, and the phones. */
    data class Changes(val rows: List<Pair<Reading, Long?>>, val next: Long, val remaining: Long, val phones: List<Phone>)

    fun changes(json: String): Changes {
        val o = JSONObject(json)
        val a = o.getJSONArray("readings")
        val rows = (0 until a.length()).map { i -> a.getJSONObject(i).let { reading(it) to it.longOrNull("phone_id") } }
        return Changes(rows, o.getLong("next"), o.getLong("remaining"), phones(o.getJSONArray("phones")))
    }
}
