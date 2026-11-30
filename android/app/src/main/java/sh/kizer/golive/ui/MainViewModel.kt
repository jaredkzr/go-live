package sh.kizer.golive.ui

import android.app.Application
import android.net.Uri
import androidx.lifecycle.AndroidViewModel
import androidx.lifecycle.viewModelScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.ExperimentalCoroutinesApi
import kotlinx.coroutines.Job
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.SharingStarted
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.combine
import kotlinx.coroutines.flow.distinctUntilChanged
import kotlinx.coroutines.flow.map
import kotlinx.coroutines.flow.flow
import kotlinx.coroutines.flow.flowOn
import kotlinx.coroutines.flow.mapLatest
import kotlinx.coroutines.flow.stateIn
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import sh.kizer.golive.Bucket
import sh.kizer.golive.Buckets
import sh.kizer.golive.Reading
import sh.kizer.golive.Cbor
import sh.kizer.golive.GoConfig
import sh.kizer.golive.LinearCorrection
import sh.kizer.golive.Csv
import sh.kizer.golive.Metric
import sh.kizer.golive.Daily
import sh.kizer.golive.ReadingStore
import sh.kizer.golive.ServerData
import java.time.LocalDate
import java.time.YearMonth
import java.time.ZoneId
import sh.kizer.golive.TrendRange
import sh.kizer.golive.Window
import sh.kizer.golive.repository
import kotlin.math.abs

/**
 * A trend chart's data, from this phone's store: bucket averages over a
 * window, drawn as they are (neither the app nor the dashboard smooths them),
 * and the window's aggregates. When paired, [receivers] says who heard each
 * bucket (index for index); [note] says when the store is still filling.
 */
data class Trend(
    val metric: Metric,
    val range: TrendRange,
    val window: Window,
    val buckets: List<Bucket>,
    val summary: Bucket?,
    val back: Int = 0,
    val receiver: String = ALL,
    val receivers: List<ServerData.Receivers>? = null,
    val note: String? = null,
)

/** A month of daily summaries for the calendar. */
data class Month(
    val metric: Metric,
    val month: YearMonth,
    val receiver: String,
    val days: List<Daily.Day>,
    val note: String? = null,
)

/** A reading and who heard it: a phone's server id, or null for the desktop. */
data class Heard(val reading: Reading, val phoneId: Long?)

/** Every receiver; else "desktop", "phones" or a phone's id. */
const val ALL = "all"

private const val FIVE_MINUTES = 5 * 60_000L

/** A tile's last 24 hours, smoothed like the trend charts. */
data class Spark(val window: Window, val buckets: List<Bucket>)

@OptIn(ExperimentalCoroutinesApi::class)
class MainViewModel(app: Application) : AndroidViewModel(app) {
    val repo = app.repository
    private val store = repo.store

    /** Ticks every second for "updated 12 s ago". */
    val now: StateFlow<Long> = flow {
        while (true) {
            emit(System.currentTimeMillis())
            delay(1000)
        }
    }.stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), System.currentTimeMillis())

    /** The last 24 h of each metric, for the tiles. */
    val sparklines: StateFlow<Map<Metric, Spark>> = repo.dataVersion
        .mapLatest {
            val w = TrendRange.DAY_1.window(System.currentTimeMillis())
            Metric.entries.associateWith { Spark(w, store.series(it, w, ALL, me()).first) }
        }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), emptyMap())

    val trendMetric = MutableStateFlow(Metric.PM25)
    val trendRange = MutableStateFlow(TrendRange.DAY_1)

    /** Whole spans back from now (0: the last 24 h, 1: the 24 h before…). */
    val trendBack = MutableStateFlow(0)

    /** Whose readings history shows. */
    val receiver = MutableStateFlow(ALL)

    /** The server's paired phones, for names and colours, as of the last pull. */
    val phones: StateFlow<List<ServerData.Phone>> = repo.sync.state.map { it.phones }.distinctUntilChanged()
        .stateIn(viewModelScope, SharingStarted.Eagerly, repo.sync.state.value.phones)

    /** This phone's id at the server, if paired. */
    private fun me(): Long? = repo.sync.state.value.pairing?.id

    /** Paired, and how far the first pull of the server's history has got: charts follow it as it fills the store. */
    private val syncing = repo.sync.state.map { Triple(it.pairing != null, it.pulled, it.progress) }.distinctUntilChanged()

    /** While the first pull is still filling the store: what the charts are missing. */
    private fun pullNote(): String? = repo.sync.state.value.let { s ->
        if (s.pairing == null || s.pulled) return null
        val progress = s.progress?.takeIf { s.phase == "Receiving" }
            ?.let { (done, total) -> ": %,d of %,d readings".format(done, total) } ?: "…"
        "Downloading history from golive-server$progress Until it finishes, this shows what's here so far."
    }

    /**
     * A window's buckets from this phone's store, which holds every receiver's
     * readings once synced. Lines are not smoothed, here or on the dashboard.
     */
    private fun loadTrend(metric: Metric, range: TrendRange, w: Window, back: Int, receiver: String): Trend {
        val (buckets, receivers) = store.series(metric, w, receiver, me())
        val paired = repo.sync.state.value.pairing != null
        return Trend(metric, range, w, buckets, Buckets.summary(w, buckets), back, receiver, receivers.takeIf { paired }, pullNote())
    }

    private data class TrendQuery(val metric: Metric, val range: TrendRange, val back: Int, val receiver: String)

    val trend: StateFlow<Trend?> = combine(
        combine(trendMetric, trendRange, trendBack, receiver) { m, r, b, rx -> TrendQuery(m, r, b, rx) },
        repo.dataVersion,
        syncing,
    ) { q, _, _ -> q }
        .mapLatest { q ->
            val now = System.currentTimeMillis()
            val w = q.range.window(now - q.back * q.range.spanMs)
            loadTrend(q.metric, q.range, w, q.back, q.receiver)
        }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    /** The calendar's month and the day picked in it. */
    val month = MutableStateFlow(YearMonth.now())
    val selectedDay = MutableStateFlow<LocalDate?>(null)

    val monthData: StateFlow<Month?> = combine(
        combine(trendMetric, month, receiver) { m, mo, rx -> Triple(m, mo, rx) },
        repo.dataVersion,
        syncing,
    ) { q, _, _ -> q }
        .mapLatest { (metric, mo, rx) ->
            val zone = ZoneId.systemDefault()
            val bounds = Daily.days(zone, mo.atDay(1), mo.atEndOfMonth())
            val values = store.values(metric, bounds.first().second, bounds.last().third, rx, me())
            val paired = repo.sync.state.value.pairing != null
            val days = Daily.summarize(metric, values, bounds).map { if (paired) it else it.copy(receiverMs = emptyList()) }
            Month(metric, mo, rx, days, note = pullNote())
        }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    /** The picked day through the day, in 5-minute buckets. */
    val dayTrend: StateFlow<Trend?> = combine(
        combine(trendMetric, selectedDay, receiver) { m, d, rx -> Triple(m, d, rx) },
        repo.dataVersion,
        syncing,
    ) { q, _, _ -> q }
        .mapLatest { (metric, day, rx) ->
            day ?: return@mapLatest null
            val zone = ZoneId.systemDefault()
            val from = Daily.midnight(zone, day)
            val w = Window(from, Daily.midnight(zone, day.plusDays(1)), FIVE_MINUTES, zone.rules.getOffset(java.time.Instant.ofEpochMilli(from)).totalSeconds * 1000L)
            loadTrend(metric, TrendRange.DAY_1, w, 0, rx)
        }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    /** The newest reading any receiver heard (pulled from the server), for the home screen while this phone can't hear the Go. */
    val remoteLatest: StateFlow<Heard?> = combine(syncing, repo.dataVersion) { s, _ -> s.first }
        .mapLatest { paired ->
            if (!paired) return@mapLatest null
            store.latestAny(me())?.let { (r, rx) -> Heard(r, rx) }
        }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    /** "Desktop", "This phone" or a phone's name, for a receiver. */
    fun receiverName(id: Long?): String = when {
        id == null -> "Desktop"
        id == repo.sync.state.value.pairing?.id || id == ReadingStore.THIS_PHONE -> "This phone"
        else -> phones.value.firstOrNull { it.id == id }?.name ?: "Phone $id"
    }

    val stats: StateFlow<ReadingStore.Stats?> = repo.dataVersion
        .mapLatest { store.stats(getApplication()) }
        .flowOn(Dispatchers.IO)
        .stateIn(viewModelScope, SharingStarted.WhileSubscribed(5000), null)

    /** Status of the last export, shown in Settings. */
    val exportMessage = MutableStateFlow<String?>(null)

    /** A pairing link waiting for the user to confirm (scanned, or opened from the server's dashboard). */
    val pendingPairing = MutableStateFlow<sh.kizer.golive.Sync.Pairing?>(null)

    /** Why the last scan didn't give a pairing. */
    val pairMessage = MutableStateFlow<String?>(null)

    fun export(uri: Uri) {
        viewModelScope.launch {
            exportMessage.value = "Exporting…"
            exportMessage.value = try {
                val rows = withContext(Dispatchers.IO) {
                    var n = 0
                    getApplication<Application>().contentResolver.openOutputStream(uri)!!.bufferedWriter().use { out ->
                        out.appendLine(Csv.HEADER)
                        store.forEach {
                            out.appendLine(Csv.row(it))
                            n++
                        }
                    }
                    n
                }
                "Exported $rows readings."
            } catch (e: Exception) {
                "Export failed: ${e.message}"
            }
        }
    }

    fun clearData() = repo.clearData()

    // ---- The Go's temperature correction (Settings) ----

    sealed interface CorrectionState {
        data object Idle : CorrectionState
        data class Working(val message: String) : CorrectionState
        data class Loaded(val correction: LinearCorrection) : CorrectionState
        data class Saved(val correction: LinearCorrection) : CorrectionState
        data class Failed(val message: String) : CorrectionState
    }

    val correction = MutableStateFlow<CorrectionState>(CorrectionState.Idle)
    private var correctionJob: Job? = null

    /** Connects to the Go and reads its temperature correction. */
    fun readCorrection() = goConfig("Connecting to the Go…") { config ->
        val c = config.readTemperatureCorrection()
        repo.setTemperatureCorrection(c, System.currentTimeMillis())
        CorrectionState.Loaded(c)
    }

    /** Sets the intercept (°C), keeping the Go's scale; zero with scale 1 turns the correction off. */
    fun saveCorrection(current: LinearCorrection, interceptC: Double) = goConfig("Saving…") { config ->
        val scale = if (current.custom) current.scale else 1.0
        val wanted = if (abs(interceptC) < 0.005 && abs(scale - 1.0) < 1e-6) {
            LinearCorrection.NONE
        } else {
            LinearCorrection(custom = true, scale = scale, intercept = interceptC)
        }
        val result = config.writeTemperatureCorrection(wanted)
        repo.setTemperatureCorrection(result, System.currentTimeMillis())
        if (result.custom != wanted.custom || abs(result.intercept - wanted.intercept) > 0.01) {
            CorrectionState.Failed("The Go didn't accept the change.")
        } else {
            CorrectionState.Saved(result)
        }
    }

    fun closeCorrection() {
        correctionJob?.cancel()
        correction.value = CorrectionState.Idle
    }

    private fun goConfig(message: String, block: suspend (GoConfig) -> CorrectionState) {
        val address = repo.device.value
        if (address == null) {
            correction.value = CorrectionState.Failed("Go Live hasn't found your Go yet.")
            return
        }
        correctionJob?.cancel()
        correctionJob = viewModelScope.launch {
            correction.value = CorrectionState.Working(message)
            correction.value = try {
                block(GoConfig(getApplication(), address))
            } catch (e: GoConfig.GoConfigException) {
                CorrectionState.Failed(e.message ?: "Something went wrong.")
            } catch (e: SecurityException) {
                CorrectionState.Failed("Go Live needs the Nearby devices permission to change the Go's settings.")
            } catch (e: Cbor.FormatException) {
                CorrectionState.Failed("The Go's reply didn't make sense (${e.message}).")
            }
        }
    }
}
