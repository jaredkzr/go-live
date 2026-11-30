package sh.kizer.golive

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

/** CSV export: one row per reading, in the units the Go measures in. */
object Csv {
    const val HEADER = Spec.CSV_HEADER

    /** RFC 3339 to the second, with the offset always as ±hh:mm (golive-server writes UTC as +00:00, not Z). */
    private val ISO = DateTimeFormatter.ofPattern("uuuu-MM-dd'T'HH:mm:ssxxx")

    fun row(r: Reading, zone: ZoneId = ZoneId.systemDefault()): String {
        fun n(v: Double?) = when {
            v == null -> ""
            v == Math.floor(v) && !v.isInfinite() -> v.toLong().toString()
            else -> v.toString()
        }
        val time = ISO.format(Instant.ofEpochMilli(r.time).atZone(zone).withNano(0))
        return listOf(
            time, r.time.toString(), r.device, r.packetId.toString(),
            n(r.pm25), n(r.co2), n(r.temperature), n(r.humidity), n(r.pm1), n(r.pm10), n(r.battery),
            r.rssi?.toString() ?: "",
        ).joinToString(",")
    }
}
