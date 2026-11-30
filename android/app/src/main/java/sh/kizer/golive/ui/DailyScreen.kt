package sh.kizer.golive.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import sh.kizer.golive.Metric
import sh.kizer.golive.Daily
import sh.kizer.golive.ServerData
import sh.kizer.golive.Units
import java.time.LocalDate
import java.time.YearMonth
import java.time.format.DateTimeFormatter
import java.time.format.TextStyle
import java.time.temporal.ChronoUnit
import java.time.temporal.WeekFields

/**
 * History by day: a month calendar coloured by each day's average (its health
 * band, or a one-hue ramp for metrics without bands), and the picked day's
 * average, range, time in each band, who heard it, and its chart.
 */
@Composable
fun DailyContent(
    vm: MainViewModel,
    metric: Metric,
    units: Units,
    colorOf: (Long?) -> Color,
    bucketColor: (ServerData.Receivers) -> Color,
) {
    val month by vm.month.collectAsStateWithLifecycle()
    val data by vm.monthData.collectAsStateWithLifecycle()
    val selectedDay by vm.selectedDay.collectAsStateWithLifecycle()
    val receiver by vm.receiver.collectAsStateWithLifecycle()
    val d = data?.takeIf { it.metric == metric && it.month == month && it.receiver == receiver }
    val thisMonth = YearMonth.now()

    // Pick the month's latest day with readings unless a day in it is picked already.
    LaunchedEffect(d) {
        if (d != null) {
            val day = selectedDay
            if (day == null || YearMonth.from(day) != month || d.days.none { it.date == day }) {
                vm.selectedDay.value = d.days.lastOrNull()?.date
            }
        }
    }

    PeriodNav(
        label = DateTimeFormatter.ofPattern("MMMM yyyy").format(month),
        back = ChronoUnit.MONTHS.between(month, thisMonth).toInt(),
        onBack = { vm.month.value = month.minusMonths(1) },
        onForward = { if (month < thisMonth) vm.month.value = month.plusMonths(1) },
        onNow = { vm.month.value = thisMonth },
    )
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        shape = RoundedCornerShape(16.dp),
    ) {
        Column(Modifier.padding(12.dp)) {
            if (d == null) {
                Box(Modifier.fillMaxWidth().height(220.dp), contentAlignment = Alignment.Center) {
                    Text("Loading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                }
            } else {
                Calendar(metric, units, d, selectedDay) { vm.selectedDay.value = it }
                DayLegend(metric, units, d.days)
            }
        }
    }
    val day = d?.days?.firstOrNull { it.date == selectedDay }
    if (day != null) DayDetail(vm, metric, units, day, colorOf, bucketColor)
    else if (d != null && d.days.isEmpty()) {
        Text("No readings this month.", color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(4.dp))
    }
    Text(
        listOfNotNull(
            d?.note,
            "Each day is coloured by its average. A reading counts for the time until the next one, at most ten minutes.",
        ).joinToString("\n\n"),
        style = MaterialTheme.typography.bodySmall,
        color = MaterialTheme.colorScheme.onSurfaceVariant,
        modifier = Modifier.padding(bottom = 16.dp),
    )
}

/** The fill for a day: its average's band, or its step on the month's ramp. */
private fun dayFill(metric: Metric, day: Daily.Day, days: List<Daily.Day>, ramp: List<Color>): Color {
    if (metric.bands.isNotEmpty()) metric.band(day.avg)?.let { return it.level.color() }
    val lo = days.minOf { it.avg }
    val hi = days.maxOf { it.avg }
    if (hi - lo < 1e-9) return ramp[ramp.size / 2]
    val step = ((day.avg - lo) / (hi - lo) * ramp.size).toInt()
    return ramp[step.coerceIn(0, ramp.size - 1)]
}

@Composable
private fun Calendar(metric: Metric, units: Units, month: Month, selected: LocalDate?, onSelect: (LocalDate) -> Unit) {
    val dark = isSystemInDarkTheme()
    val ramp = sequentialRamp(dark)
    val byDate = month.days.associateBy { it.date }
    val locale = LocalConfiguration.current.locales[0]
    val firstDay = WeekFields.of(locale).firstDayOfWeek
    val first = month.month.atDay(1)
    val lead = (first.dayOfWeek.value - firstDay.value + 7) % 7
    val cells = lead + month.month.lengthOfMonth()
    val today = LocalDate.now()
    val empty = MaterialTheme.colorScheme.surfaceContainerHighest
    val dayFormat = DateTimeFormatter.ofPattern("EEEE, MMMM d")

    Row(Modifier.fillMaxWidth()) {
        for (i in 0 until 7) {
            Text(
                firstDay.plus(i.toLong()).getDisplayName(TextStyle.NARROW, locale),
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                textAlign = TextAlign.Center,
                modifier = Modifier.weight(1f).padding(bottom = 4.dp),
            )
        }
    }
    for (week in 0 until (cells + 6) / 7) {
        Row(Modifier.fillMaxWidth()) {
            for (col in 0 until 7) {
                val n = week * 7 + col - lead + 1
                if (n < 1 || n > month.month.lengthOfMonth()) {
                    Spacer(Modifier.weight(1f).aspectRatio(1f))
                    continue
                }
                val date = month.month.atDay(n)
                val day = byDate[date]
                val fill = day?.let { dayFill(metric, it, month.days, ramp) } ?: empty
                val isSelected = date == selected
                Box(
                    Modifier.weight(1f).aspectRatio(1f).padding(2.dp)
                        .clip(RoundedCornerShape(8.dp))
                        .background(fill)
                        .then(if (isSelected) Modifier.border(2.dp, MaterialTheme.colorScheme.onSurface, RoundedCornerShape(8.dp)) else Modifier)
                        .clickable(enabled = day != null) { onSelect(date) }
                        .semantics {
                            contentDescription = dayFormat.format(date) +
                                (day?.let { ": average ${metric.formatWithUnit(it.avg, units)}" + (metric.band(it.avg)?.let { b -> ", ${b.label}" } ?: "") } ?: ": no readings")
                        },
                    contentAlignment = Alignment.Center,
                ) {
                    Text(
                        n.toString(),
                        style = MaterialTheme.typography.labelMedium,
                        color = when {
                            day != null -> inkOn(fill)
                            date.isAfter(today) -> MaterialTheme.colorScheme.onSurfaceVariant.copy(alpha = 0.4f)
                            else -> MaterialTheme.colorScheme.onSurfaceVariant
                        },
                    )
                }
            }
        }
    }
}

/** What the colours mean: the bands, or the ramp's range. */
@Composable
private fun DayLegend(metric: Metric, units: Units, days: List<Daily.Day>) {
    val dark = isSystemInDarkTheme()
    Column(Modifier.padding(top = 10.dp, start = 2.dp), verticalArrangement = Arrangement.spacedBy(4.dp)) {
        if (metric.bands.isNotEmpty()) {
            for (b in metric.bands) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Box(Modifier.size(10.dp).background(b.level.color(), RoundedCornerShape(3.dp)))
                    Text(b.label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 6.dp))
                }
            }
        } else if (days.isNotEmpty()) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Text(metric.formatWithUnit(days.minOf { it.avg }, units), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                for (c in sequentialRamp(dark)) Box(Modifier.padding(horizontal = 1.dp).size(width = 14.dp, height = 10.dp).background(c, RoundedCornerShape(2.dp)))
                Text(metric.formatWithUnit(days.maxOf { it.avg }, units), style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

@Composable
private fun DayDetail(
    vm: MainViewModel,
    metric: Metric,
    units: Units,
    day: Daily.Day,
    colorOf: (Long?) -> Color,
    bucketColor: (ServerData.Receivers) -> Color,
) {
    val trend by vm.dayTrend.collectAsStateWithLifecycle()
    var selected by remember(day.date) { mutableStateOf<Int?>(null) }
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        shape = RoundedCornerShape(16.dp),
    ) {
        Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(10.dp)) {
            Column {
                Text(DateTimeFormatter.ofPattern("EEEE, MMMM d").format(day.date), style = MaterialTheme.typography.titleMedium)
                Text(
                    "${duration(day.measuredMs)} measured · ${"%,d".format(day.count)} readings",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            Row(Modifier.fillMaxWidth()) {
                DayStat("Average", metric.formatWithUnit(day.avg, units), Modifier.weight(1f))
                DayStat("Low", metric.formatWithUnit(day.min, units), Modifier.weight(1f))
                DayStat("High", metric.formatWithUnit(day.max, units), Modifier.weight(1f))
            }
            if (metric.bands.isNotEmpty() && day.measuredMs > 0) BandTime(metric, day)
            if (day.receiverMs.any { it.first != null }) {
                Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                    Text("Heard by", style = MaterialTheme.typography.labelLarge)
                    for ((id, ms) in day.receiverMs.sortedBy { it.first ?: -1L }) {
                        Row(verticalAlignment = Alignment.CenterVertically) {
                            Box(Modifier.size(width = 12.dp, height = 5.dp).background(colorOf(id), RoundedCornerShape(2.dp)))
                            Text("${vm.receiverName(id)} · ${duration(ms)}", style = MaterialTheme.typography.bodySmall, modifier = Modifier.padding(start = 6.dp))
                        }
                    }
                }
            }
            Text("Through the day", style = MaterialTheme.typography.labelLarge)
            val t = trend?.takeIf { it.window.from == day.start && it.metric == metric }
            Header(metric, t, selected, units, back = 1, nameOf = vm::receiverName)
            Box(Modifier.fillMaxWidth().height(220.dp), contentAlignment = Alignment.Center) {
                when {
                    t == null -> Text("Loading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    t.buckets.isEmpty() -> Text("No readings", color = MaterialTheme.colorScheme.onSurfaceVariant)
                    else -> TrendChart(t, units, selected, { selected = it }, Modifier.fillMaxSize(), bucketColor)
                }
            }
        }
    }
}

/** A bar of the day's time in each band, with each band named beside its share. */
@Composable
private fun BandTime(metric: Metric, day: Daily.Day) {
    val parts = metric.bands.mapIndexedNotNull { i, b -> day.bandMs.getOrNull(i)?.takeIf { it > 0 }?.let { b to it } }
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        Text("Time in each band", style = MaterialTheme.typography.labelLarge)
        Row(Modifier.fillMaxWidth().height(14.dp).clip(RoundedCornerShape(4.dp)), horizontalArrangement = Arrangement.spacedBy(2.dp)) {
            for ((b, ms) in parts) Box(Modifier.weight(ms.toFloat()).fillMaxSize().background(b.level.color()))
        }
        for ((b, ms) in parts) {
            Row(verticalAlignment = Alignment.CenterVertically) {
                Box(Modifier.size(9.dp).background(b.level.color(), CircleShape))
                Text(
                    "${b.label} · ${duration(ms)} (${(ms * 100.0 / day.measuredMs).toInt()}%)",
                    style = MaterialTheme.typography.bodySmall,
                    modifier = Modifier.padding(start = 6.dp),
                )
            }
        }
    }
}

@Composable
private fun DayStat(label: String, value: String, modifier: Modifier) {
    Column(modifier) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.titleSmall)
    }
}

private fun duration(ms: Long): String {
    val m = (ms + 30_000) / 60_000
    if (m < 60) return "$m min"
    val h = m / 60
    val r = m % 60
    return if (r == 0L) "$h h" else "$h h $r min"
}
