package sh.kizer.golive.ui

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.ArrowBack
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowLeft
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.PrimaryTabRow
import androidx.compose.material3.Tab
import androidx.compose.material3.TextButton
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import sh.kizer.golive.ServerData
import androidx.compose.material3.Card
import androidx.compose.material3.CardDefaults
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SegmentedButton
import androidx.compose.material3.SegmentedButtonDefaults
import androidx.compose.material3.SingleChoiceSegmentedButtonRow
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import sh.kizer.golive.Bucket
import sh.kizer.golive.Resampling
import sh.kizer.golive.Metric
import sh.kizer.golive.Units
import sh.kizer.golive.TrendRange
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.time.format.FormatStyle

@Composable
fun TrendScreen(vm: MainViewModel, onBack: () -> Unit) {
    val metric by vm.trendMetric.collectAsStateWithLifecycle()
    val range by vm.trendRange.collectAsStateWithLifecycle()
    val back by vm.trendBack.collectAsStateWithLifecycle()
    val receiver by vm.receiver.collectAsStateWithLifecycle()
    val trend by vm.trend.collectAsStateWithLifecycle()
    val units by vm.repo.units.collectAsStateWithLifecycle()
    val latest by vm.repo.latest.collectAsStateWithLifecycle()
    val phones by vm.phones.collectAsStateWithLifecycle()
    val sync by vm.repo.sync.state.collectAsStateWithLifecycle()
    var selected by remember { mutableStateOf<Int?>(null) }
    var tab by rememberSaveable { mutableIntStateOf(0) }
    val dark = isSystemInDarkTheme()
    val phoneIds = phones.map { it.id }
    val colorOf: (Long?) -> Color = { receiverColor(it, phoneIds, dark) }
    val bucketColor: (ServerData.Receivers) -> Color = { rx -> if (rx.size == 1) colorOf(rx[0].first) else mixedColor(dark) }

    Scaffold(
        topBar = {
            TopAppBar(
                title = { Text(metric.label) },
                navigationIcon = {
                    IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.ArrowBack, contentDescription = "Back") }
                },
            )
        },
    ) { padding ->
        Column(
            Modifier.fillMaxSize().padding(padding).verticalScroll(rememberScrollState()).padding(horizontal = 16.dp),
            verticalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                for (m in Metric.entries) {
                    FilterChip(selected = m == metric, onClick = { vm.trendMetric.value = m; selected = null }, label = { Text(m.label) })
                }
            }
            PrimaryTabRow(selectedTabIndex = tab, containerColor = Color.Transparent) {
                Tab(selected = tab == 0, onClick = { tab = 0 }, text = { Text("Trend") })
                Tab(selected = tab == 1, onClick = { tab = 1 }, text = { Text("By day") })
            }
            if (sync.pairing != null && phones.isNotEmpty()) {
                ReceiverChips(vm, receiver, phones, colorOf) { selected = null }
            }
            if (tab == 1) {
                DailyContent(vm, metric, units, colorOf, bucketColor)
                return@Column
            }
            SingleChoiceSegmentedButtonRow(Modifier.fillMaxWidth()) {
                TrendRange.entries.forEachIndexed { i, r ->
                    SegmentedButton(
                        selected = r == range,
                        onClick = { vm.trendRange.value = r; vm.trendBack.value = 0; selected = null },
                        shape = SegmentedButtonDefaults.itemShape(i, TrendRange.entries.size),
                        icon = {}, // no check mark: six labels share the row
                        label = { Text(r.label, maxLines = 1, softWrap = false) },
                    )
                }
            }

            val t = trend?.takeIf { it.metric == metric && it.range == range && it.back == back && it.receiver == receiver }
            PeriodNav(
                label = periodLabel(range, back, t?.window),
                back = back,
                onBack = { vm.trendBack.value = back + 1; selected = null },
                onForward = { vm.trendBack.value = (back - 1).coerceAtLeast(0); selected = null },
                onNow = { vm.trendBack.value = 0; selected = null },
            )
            Card(
                colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
                border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                shape = RoundedCornerShape(16.dp),
            ) {
                Column(Modifier.padding(start = 12.dp, end = 12.dp, top = 14.dp, bottom = 10.dp)) {
                    Header(metric, t, selected, units, back, vm::receiverName)
                    t?.receivers?.let { ReceiverLegend(it, colorOf, vm::receiverName, Modifier.padding(start = 4.dp, top = 6.dp)) }
                    Box(Modifier.fillMaxWidth().height(260.dp).padding(top = 8.dp), contentAlignment = Alignment.Center) {
                        when {
                            t == null -> Text("Loading…", color = MaterialTheme.colorScheme.onSurfaceVariant)
                            t.buckets.isEmpty() -> Text("No readings in this period", color = MaterialTheme.colorScheme.onSurfaceVariant)
                            else -> TrendChart(t, units, selected, { selected = it }, Modifier.fillMaxSize(), bucketColor)
                        }
                    }
                }
            }
            t?.summary?.let { s ->
                Card(
                    colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
                    border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
                    shape = RoundedCornerShape(16.dp),
                ) {
                    Row(Modifier.fillMaxWidth().padding(16.dp)) {
                        Stat("Average", metric.formatWithUnit(s.avg, units), Modifier.weight(1f))
                        Stat("Low", metric.formatWithUnit(s.min, units), Modifier.weight(1f))
                        Stat("High", metric.formatWithUnit(s.max, units), Modifier.weight(1f))
                        Stat("Readings", s.count.toString(), Modifier.weight(1f))
                    }
                }
            }
            metric.guidance?.let { HealthRanges(metric, it, latest?.value(metric), units) }
            t?.let {
                Text(
                    listOfNotNull(it.note, caption(it)).joinToString("\n\n"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.padding(bottom = 16.dp),
                )
            }
        }
    }
}

/** Everyone, the desktop, any phone, or one phone, each with its colour. */
@Composable
fun ReceiverChips(
    vm: MainViewModel,
    receiver: String,
    phones: List<ServerData.Phone>,
    colorOf: (Long?) -> Color,
    onChange: () -> Unit,
) {
    val options = buildList {
        add(Triple(ALL, "Everyone", null as Color?))
        add(Triple("desktop", "Desktop", colorOf(null)))
        if (phones.size > 1) add(Triple("phones", "Any phone", null))
        for (p in phones) add(Triple(p.id.toString(), vm.receiverName(p.id) + if (p.removed) " (removed)" else "", colorOf(p.id)))
    }
    Row(Modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(8.dp), verticalAlignment = Alignment.CenterVertically) {
        Text("Heard by", style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        for ((key, label, color) in options) {
            FilterChip(
                selected = key == receiver,
                onClick = { vm.receiver.value = key; onChange() },
                label = { Text(label) },
                leadingIcon = color?.let { c -> { Box(Modifier.size(width = 12.dp, height = 5.dp).background(c, RoundedCornerShape(2.dp))) } },
            )
        }
    }
}

/** Who heard the buckets shown, when a phone is among them; Mixed when buckets share. */
@Composable
fun ReceiverLegend(receivers: List<ServerData.Receivers>, colorOf: (Long?) -> Color, nameOf: (Long?) -> String, modifier: Modifier = Modifier) {
    val ids = receivers.flatMap { rx -> rx.map { it.first } }.distinct().sortedBy { it ?: -1L }
    if (ids.none { it != null }) return
    val mixed = receivers.any { it.size > 1 }
    val dark = isSystemInDarkTheme()
    Row(modifier.horizontalScroll(rememberScrollState()), horizontalArrangement = Arrangement.spacedBy(12.dp), verticalAlignment = Alignment.CenterVertically) {
        Text("Heard by", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
        for (id in ids) LegendItem(colorOf(id), nameOf(id))
        if (mixed) LegendItem(mixedColor(dark), "Mixed")
    }
}

@Composable
private fun LegendItem(color: Color, label: String) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Box(Modifier.size(width = 12.dp, height = 5.dp).background(color, RoundedCornerShape(2.dp)))
        Text(label, style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(start = 5.dp))
    }
}

/** ‹ the period shown › : steps whole spans back and forward; the label returns to now. */
@Composable
fun PeriodNav(label: String, back: Int, onBack: () -> Unit, onForward: () -> Unit, onNow: () -> Unit) {
    Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
        IconButton(onClick = onBack) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowLeft, contentDescription = "Earlier") }
        TextButton(onClick = onNow, enabled = back > 0, modifier = Modifier.weight(1f)) {
            Text(label, maxLines = 1, color = if (back > 0) MaterialTheme.colorScheme.primary else MaterialTheme.colorScheme.onSurfaceVariant)
        }
        IconButton(onClick = onForward, enabled = back > 0) { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, contentDescription = "Later") }
    }
}

private fun periodLabel(range: TrendRange, back: Int, window: sh.kizer.golive.Window?): String {
    if (back == 0) return "Showing ${rangeName(range)}"
    val w = window ?: return "…"
    val zone = ZoneId.systemDefault()
    val from = Instant.ofEpochMilli(w.from).atZone(zone)
    val to = Instant.ofEpochMilli(w.to - 1).atZone(zone)
    val day = DateTimeFormatter.ofPattern("MMM d")
    val time = DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)
    return when (range) {
        TrendRange.HOUR_1, TrendRange.HOURS_4 -> "${day.format(from)}, ${time.format(from)}–${time.format(Instant.ofEpochMilli(w.to).atZone(zone))}"
        TrendRange.DAY_1 -> "${day.format(from)} ${time.format(from)} – ${day.format(to)} ${time.format(Instant.ofEpochMilli(w.to).atZone(zone))}"
        TrendRange.YEAR -> "${DateTimeFormatter.ofPattern("MMM yyyy").format(from)} – ${DateTimeFormatter.ofPattern("MMM yyyy").format(to)}"
        else -> "${day.format(from)} – ${DateTimeFormatter.ofPattern("MMM d, yyyy").format(to)}"
    }
}

private fun caption(t: Trend): String =
    "Each point averages ${Resampling.describe(t.window.bucketMs)}, drawn as is; the band spans the lowest and " +
        "highest readings. Touch and drag the chart to read values."

@Composable
fun Header(metric: Metric, trend: Trend?, selectedIndex: Int?, units: Units, back: Int = 0, nameOf: (Long?) -> String = { "" }) {
    val raw = selectedIndex?.let { trend?.buckets?.getOrNull(it) }
    val heardBy = selectedIndex?.let { trend?.receivers?.getOrNull(it) }?.takeIf { rx -> rx.any { it.first != null } }?.let { rx ->
        if (rx.size == 1) (if (rx[0].first == null) " · desktop" else " · via ${nameOf(rx[0].first)}")
        else " · " + rx.joinToString(", ") { "${nameOf(it.first)} ${it.second}" }
    } ?: ""
    val (big, small) = when {
        raw != null && trend != null -> metric.formatWithUnit(raw.avg, units) to
            "${bucketTime(trend, raw)} · readings ${metric.format(raw.min, units)}–${metric.formatWithUnit(raw.max, units)}$heardBy"
        trend?.summary != null -> metric.formatWithUnit(trend.summary.avg, units) to
            (if (back == 0 && trend.window.to - trend.window.from == trend.range.spanMs) "Average over ${rangeName(trend.range)}" else "Average over this period")
        else -> "—" to " "
    }
    Column(Modifier.padding(start = 4.dp)) {
        Text(big, style = MaterialTheme.typography.headlineSmall)
        Text(small, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}

/**
 * The metric's health ranges, marking the one the latest reading falls in.
 * The first line of each range is in the unit the app shows, the second in
 * the other one (µg/m³ and US AQI for PM).
 */
@Composable
private fun HealthRanges(metric: Metric, guidance: String, latest: Double?, units: Units) {
    val current = latest?.let { metric.band(it) }
    val unit = metric.unit(Units())
    val aqiFirst = metric.showsUsAqi(units)
    Card(
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surfaceContainer),
        border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        shape = RoundedCornerShape(16.dp),
    ) {
        // Rows pad themselves so the highlight can extend past the text; the
        // title and note pad the same amount to stay aligned with the rows.
        Column(Modifier.fillMaxWidth().padding(horizontal = 8.dp, vertical = 16.dp), verticalArrangement = Arrangement.spacedBy(2.dp)) {
            Text(
                "Health ranges",
                style = MaterialTheme.typography.titleSmall,
                modifier = Modifier.padding(start = 8.dp, end = 8.dp, bottom = 6.dp),
            )
            for (band in metric.bands) {
                val now = band == current
                val weight = if (now) FontWeight.SemiBold else FontWeight.Normal
                val highlight = if (now) band.level.color().copy(alpha = HIGHLIGHT_ALPHA) else Color.Transparent
                Row(
                    Modifier.fillMaxWidth()
                        .background(highlight, RoundedCornerShape(10.dp))
                        .padding(horizontal = 8.dp, vertical = 6.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Box(Modifier.size(9.dp).background(band.level.color(), CircleShape))
                    Text(
                        if (now) "${band.label} · now" else band.label,
                        style = MaterialTheme.typography.bodyMedium,
                        fontWeight = weight,
                        modifier = Modifier.weight(1f).padding(start = 8.dp),
                    )
                    val concentration = "${band.range} $unit"
                    val (first, second) = when {
                        band.aqi == null -> concentration to null
                        aqiFirst -> "${band.aqi} US AQI" to concentration
                        else -> concentration to "AQI ${band.aqi}"
                    }
                    Column(horizontalAlignment = Alignment.End) {
                        Text(first, style = MaterialTheme.typography.bodyMedium, fontWeight = weight)
                        second?.let {
                            Text(
                                it,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                }
            }
            Text(
                guidance,
                style = MaterialTheme.typography.bodySmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.padding(start = 8.dp, end = 8.dp, top = 6.dp),
            )
        }
    }
}

/** Tint of the current range's row: its status colour, faint enough to keep text readable. */
private const val HIGHLIGHT_ALPHA = 0.18f

@Composable
private fun Stat(label: String, value: String, modifier: Modifier) {
    Column(modifier) {
        Text(label, style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
        Text(value, style = MaterialTheme.typography.titleSmall)
    }
}

private fun bucketTime(trend: Trend, b: Bucket): String {
    val zone = ZoneId.systemDefault()
    val start = Instant.ofEpochMilli(b.start).atZone(zone)
    val end = Instant.ofEpochMilli(b.start + trend.window.bucketMs).atZone(zone)
    val time = DateTimeFormatter.ofLocalizedTime(FormatStyle.SHORT)
    val day = DateTimeFormatter.ofPattern("EEE MMM d")
    return if (trend.window.bucketMs >= DAY_MS) day.format(start) else "${day.format(start)}, ${time.format(start)}–${time.format(end)}"
}

private const val DAY_MS = 24 * 60 * 60 * 1000L

private fun rangeName(range: TrendRange) = when (range) {
    TrendRange.HOUR_1 -> "the last hour"
    TrendRange.HOURS_4 -> "the last 4 hours"
    TrendRange.DAY_1 -> "the last 24 hours"
    TrendRange.WEEK -> "the last 7 days"
    TrendRange.MONTH -> "the last 30 days"
    TrendRange.YEAR -> "the last year"
}
