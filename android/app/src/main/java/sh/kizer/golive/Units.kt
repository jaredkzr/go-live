package sh.kizer.golive

/**
 * How readings are shown: the Go's own display units (sent in the BTHome
 * broadcast's scan response) or the user's choice in Settings. Stored readings
 * always stay in °C and µg/m³.
 */
data class Units(val fahrenheit: Boolean = false, val pmUsAqi: Boolean = false) {
    companion object {
        /** Manufacturer data company id in the scan response (no company id assigned). */
        const val COMPANY_ID = 0xFFFF
        private const val VERSION = 1
        private const val FLAG_FAHRENHEIT = 0x01
        private const val FLAG_PM_US_AQI = 0x02

        /**
         * Decodes the manufacturer data after the company id: version, flags
         * (see products/go/docs/ble_service.md, "Units Scan Response", in
         * jaredkzr/firmware-core). Null for anything else.
         */
        fun decode(bytes: ByteArray?): Units? {
            if (bytes == null || bytes.size < 2 || bytes[0].toInt() != VERSION) return null
            val flags = bytes[1].toInt() and 0xFF
            return Units(fahrenheit = flags and FLAG_FAHRENHEIT != 0, pmUsAqi = flags and FLAG_PM_US_AQI != 0)
        }
    }
}

/** US AQI from PM2.5, as the Go computes it: shared/spec.json's segments, truncated like the firmware. */
object Aqi {
    fun fromPm25(pm: Double): Int {
        if (pm.isNaN() || pm < 0) return 0
        for ((pmHigh, aqiLow, aqiHigh, pmLow, pmFrom) in Spec.AQI_PM25) {
            if (pm <= pmHigh) return ((aqiHigh - aqiLow) / (pmHigh - pmLow) * (pm - pmFrom) + aqiLow).toInt()
        }
        return 500
    }
}
