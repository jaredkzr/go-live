package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Test

class MetricTest {
    @Test
    fun healthRangesCoverEveryBand() {
        for (m in Metric.entries.filter { it.guidance != null }) {
            for (b in m.bands) assert(b.range.isNotEmpty()) { "${m.label} ${b.label} has no range" }
        }
        assertEquals(listOf("0–50", "51–100", "101–150", "151–200", "201–300", "301+"), Metric.PM25.bands.map { it.aqi })
        assertEquals(null, Metric.BATTERY.guidance)
    }

    @Test
    fun onlyPm25ShowsUsAqi() {
        assertEquals(true, Metric.PM25.showsUsAqi(Units(pmUsAqi = true)))
        assertEquals(false, Metric.PM25.showsUsAqi(Units()))
        assertEquals(false, Metric.PM10.showsUsAqi(Units(pmUsAqi = true)))
    }
}
