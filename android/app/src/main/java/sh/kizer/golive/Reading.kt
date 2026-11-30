package sh.kizer.golive

import java.math.BigDecimal
import java.math.RoundingMode
import java.util.Locale

/** One stored measurement. Missing fields were not in the broadcast. */
data class Reading(
    val time: Long,
    val device: String,
    val packetId: Int,
    val pm1: Double? = null,
    val pm25: Double? = null,
    val pm10: Double? = null,
    val co2: Double? = null,
    val temperature: Double? = null,
    val humidity: Double? = null,
    val battery: Double? = null,
    val rssi: Int? = null,
) {
    fun value(metric: Metric): Double? = when (metric) {
        Metric.PM1 -> pm1
        Metric.PM25 -> pm25
        Metric.PM10 -> pm10
        Metric.CO2 -> co2
        Metric.TEMPERATURE -> temperature
        Metric.HUMIDITY -> humidity
        Metric.BATTERY -> battery
    }

    companion object {
        fun from(packet: Bthome.Packet, device: String, time: Long, rssi: Int?) = Reading(
            time = time,
            device = device,
            packetId = packet.packetId ?: 0,
            pm1 = packet.pm1,
            pm25 = packet.pm25,
            pm10 = packet.pm10,
            co2 = packet.co2,
            temperature = packet.temperature,
            humidity = packet.humidity,
            battery = packet.battery,
            rssi = rssi,
        )
    }
}

/** Status levels, in the order of the US EPA AQI colours (green to maroon), and of shared/spec.json's levels. */
enum class Level { GOOD, MODERATE, POOR, BAD, VERY_BAD, HAZARDOUS }

/**
 * A band covers values up to and including [upTo]. [range] is how it reads in
 * the health-ranges card (in the metric's unit), and [aqi] its US AQI span
 * where the band is an AQI category.
 */
data class Band(
    val upTo: Double,
    val level: Level,
    val label: String,
    val range: String = "",
    val aqi: String? = null,
)

/**
 * What the app shows, in display order. The labels, units, bands and
 * guidance come from shared/spec.json (as golive-server's do), in this
 * order. [column] is the readings table column and the server's key;
 * [guidance] explains the health ranges, and is null for metrics without them.
 */
enum class Metric(val column: String) {
    PM25("pm25"),
    PM1("pm1"),
    PM10("pm10"),
    CO2("co2"),
    TEMPERATURE("temperature"),
    HUMIDITY("humidity"),
    BATTERY("battery"),
    ;

    private val spec: Spec.MetricSpec get() = Spec.METRICS[ordinal]
    val label: String get() = spec.label
    val bands: List<Band> get() = spec.bands
    val guidance: String? get() = spec.guidance
    private val unit: String get() = spec.unit
    private val decimals: Int get() = spec.decimals

    fun band(value: Double): Band? = bands.firstOrNull { value <= it.upTo }

    /** True when values show as US AQI instead of µg/m³ (PM2.5 when the Go is set to US AQI). */
    fun showsUsAqi(units: Units): Boolean = this == PM25 && units.pmUsAqi

    fun unit(units: Units): String = when {
        this == TEMPERATURE && units.fahrenheit -> "°F"
        showsUsAqi(units) -> "US AQI"
        else -> unit
    }

    /** Converts a stored value (°C, µg/m³) to the unit shown. */
    fun display(value: Double, units: Units): Double = when {
        this == TEMPERATURE && units.fahrenheit -> value * 9 / 5 + 32
        showsUsAqi(units) -> Aqi.fromPm25(value).toDouble()
        else -> value
    }

    /** The number as shown, without the unit; halves round away from zero, as on the server. */
    fun format(value: Double, units: Units, locale: Locale = Locale.getDefault()): String {
        val v = display(value, units)
        if (!v.isFinite()) return v.toString()
        return String.format(locale, "%.${decimals}f", BigDecimal(v.toString()).setScale(decimals, RoundingMode.HALF_UP))
    }

    /** The number and unit, for one-line summaries. */
    fun formatWithUnit(value: Double, units: Units, locale: Locale = Locale.getDefault()): String {
        val u = unit(units)
        return when {
            u.isEmpty() -> format(value, units, locale)
            u.startsWith("°") || u == "%" -> format(value, units, locale) + u
            else -> format(value, units, locale) + " " + u
        }
    }
}
