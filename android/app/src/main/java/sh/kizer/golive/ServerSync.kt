package sh.kizer.golive

import android.content.Context
import androidx.core.content.edit
import androidx.work.BackoffPolicy
import androidx.work.Constraints
import androidx.work.CoroutineWorker
import androidx.work.ExistingPeriodicWorkPolicy
import androidx.work.ExistingWorkPolicy
import androidx.work.NetworkType
import androidx.work.OneTimeWorkRequestBuilder
import androidx.work.OutOfQuotaPolicy
import androidx.work.PeriodicWorkRequestBuilder
import androidx.work.WorkManager
import androidx.work.WorkerParameters
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.withContext
import java.io.IOException
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.TimeUnit

/**
 * Two-way sync with golive-server, as the phone it was paired as. Each run:
 *
 * 1. pushes this phone's own new readings (gzip-compressed batches); a cursor
 *    (the last rowid sent) moves on after each batch the server takes;
 * 2. pulls everything else the server has stored since the last pull (the
 *    desktop's readings, other phones', and the desktop's claims on readings
 *    this phone sent), from `/api/changes` (gzip-compressed responses), into
 *    the same store, deduplicated as the server does it;
 * 3. reports the Go's temperature correction if it changed.
 *
 * The first run carries the whole history both ways; an interrupted one
 * picks up where it stopped. WorkManager runs it every 15 minutes with a
 * network connection; Sync now runs it at once. The pairing, token included,
 * lives in its own preferences file that backups leave out.
 */
class ServerSync(context: Context, private val store: ReadingStore) {
    private val app = context.applicationContext
    private val prefs = app.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
    private val lock = Any()

    data class State(
        val pairing: Sync.Pairing?,
        val enabled: Boolean,
        /** When the server last answered, epoch ms. */
        val lastSync: Long?,
        /** Readings the server took as new, since pairing. */
        val sent: Long,
        val running: Boolean,
        /** While sending or receiving a lot: (done, total) this run. */
        val progress: Pair<Long, Long>?,
        /** "Sending" or "Receiving" while [progress] is set. */
        val phase: String?,
        /** The first pull of the server's history has finished. */
        val pulled: Boolean,
        /** The server's paired phones, as of the last pull: names and colours. */
        val phones: List<ServerData.Phone>,
        /** What went wrong last time, until a sync succeeds. */
        val problem: String?,
        /** The server no longer knows this phone's token. */
        val unpaired: Boolean,
    )

    private val _state = MutableStateFlow(load(running = false, progress = null, phase = null))
    val state: StateFlow<State> = _state.asStateFlow()

    private fun pairing(): Sync.Pairing? {
        val url = prefs.getString(KEY_URL, null) ?: return null
        val token = prefs.getString(KEY_TOKEN, null) ?: return null
        return Sync.Pairing(url, prefs.getLong(KEY_ID, 0), prefs.getString(KEY_NAME, "") ?: "", token)
    }

    private fun load(running: Boolean, progress: Pair<Long, Long>?, phase: String?) = State(
        pairing = pairing(),
        enabled = prefs.getBoolean(KEY_ENABLED, true),
        lastSync = prefs.getLong(KEY_LAST_SYNC, 0).takeIf { it > 0 },
        sent = prefs.getLong(KEY_SENT, 0),
        running = running,
        progress = progress,
        phase = phase,
        pulled = prefs.getBoolean(KEY_PULLED, false),
        phones = prefs.getString(KEY_PHONES, null)?.let { runCatching { ServerData.phones(it) }.getOrNull() } ?: emptyList(),
        problem = prefs.getString(KEY_PROBLEM, null),
        unpaired = prefs.getBoolean(KEY_UNPAIRED, false),
    )

    private fun publish(
        running: Boolean = _state.value.running,
        progress: Pair<Long, Long>? = _state.value.progress,
        phase: String? = _state.value.phase,
    ) {
        _state.value = load(running, progress, phase)
    }

    /** Pairs with a server, starting over from the first reading when it's a different server or phone. */
    fun pair(p: Sync.Pairing) {
        val before = pairing()
        prefs.edit {
            putString(KEY_URL, p.url)
            putLong(KEY_ID, p.id)
            putString(KEY_NAME, p.name)
            putString(KEY_TOKEN, p.token)
            putBoolean(KEY_ENABLED, true)
            remove(KEY_PROBLEM)
            remove(KEY_UNPAIRED)
            if (before?.url != p.url || before.id != p.id) {
                putLong(KEY_CURSOR, 0)
                putLong(KEY_SENT, 0)
                putLong(KEY_PULL_SEQ, 0)
                putBoolean(KEY_PULLED, false)
                remove(KEY_LAST_SYNC)
                if (correctionKnown()) putBoolean(KEY_CORR_DIRTY, true)
            }
        }
        publish()
        schedule()
        syncNow()
    }

    /** Remembers the Go's temperature correction, to report on the next sync. */
    fun noteCorrection(address: String, c: LinearCorrection, checkedAt: Long) {
        prefs.edit {
            putString(KEY_CORR_ADDRESS, address)
            putBoolean(KEY_CORR_CUSTOM, c.custom)
            putFloat(KEY_CORR_SCALE, c.scale.toFloat())
            putFloat(KEY_CORR_INTERCEPT, c.intercept.toFloat())
            putLong(KEY_CORR_AT, checkedAt)
            putBoolean(KEY_CORR_DIRTY, true)
        }
    }

    /** After the store was emptied: the next sync pulls the whole history again. */
    fun forgetPulled() {
        prefs.edit {
            putLong(KEY_PULL_SEQ, 0)
            putBoolean(KEY_PULLED, false)
            putLong(KEY_CURSOR, 0)
        }
        publish()
    }

    private fun correctionKnown() = prefs.contains(KEY_CORR_ADDRESS)

    /** Forgets the server here. Remove the phone on the dashboard to revoke its token there. */
    fun unpair() {
        cancel()
        // Keep the correction to report to whichever server is paired next.
        val keep = listOf(KEY_CORR_ADDRESS, KEY_CORR_CUSTOM, KEY_CORR_SCALE, KEY_CORR_INTERCEPT, KEY_CORR_AT)
        prefs.edit { prefs.all.keys.filter { it !in keep }.forEach { remove(it) } }
        publish()
    }

    /** After the server refused the token: check again, in case it was the server's fault. */
    fun retry() {
        prefs.edit {
            remove(KEY_UNPAIRED)
            remove(KEY_PROBLEM)
            putBoolean(KEY_ENABLED, true)
        }
        publish()
        schedule()
        syncNow()
    }

    fun setEnabled(on: Boolean) {
        prefs.edit { putBoolean(KEY_ENABLED, on) }
        publish()
        if (on) {
            schedule()
            syncNow()
        } else {
            cancel()
        }
    }

    /** Runs a sync as soon as there's a network, unless one is waiting already. */
    fun syncNow() {
        if (pairing() == null) return
        val request = OneTimeWorkRequestBuilder<SyncWorker>()
            .setConstraints(networkConstraint())
            .setExpedited(OutOfQuotaPolicy.RUN_AS_NON_EXPEDITED_WORK_REQUEST)
            .build()
        WorkManager.getInstance(app).enqueueUniqueWork(NOW, ExistingWorkPolicy.KEEP, request)
    }

    /** At app start: keeps the periodic sync in place while paired. */
    fun ensureScheduled() {
        val s = _state.value
        if (s.pairing != null && s.enabled && !s.unpaired) schedule()
    }

    private fun schedule() {
        val request = PeriodicWorkRequestBuilder<SyncWorker>(15, TimeUnit.MINUTES)
            .setConstraints(networkConstraint())
            .setBackoffCriteria(BackoffPolicy.EXPONENTIAL, 1, TimeUnit.MINUTES)
            .build()
        WorkManager.getInstance(app).enqueueUniquePeriodicWork(PERIODIC, ExistingPeriodicWorkPolicy.KEEP, request)
    }

    private fun cancel() {
        WorkManager.getInstance(app).apply {
            cancelUniqueWork(PERIODIC)
            cancelUniqueWork(NOW)
        }
    }

    private fun networkConstraint() = Constraints.Builder().setRequiredNetworkType(NetworkType.CONNECTED).build()

    enum class Result { DONE, RETRY, STOP }

    /** One sync: everything stored after the cursor, in batches. Blocks; runs on a worker thread. */
    fun runOnce(): Result = synchronized(lock) { runLocked() }

    private fun runLocked(): Result {
        val p = pairing() ?: return Result.DONE
        if (!prefs.getBoolean(KEY_ENABLED, true) || prefs.getBoolean(KEY_UNPAIRED, false)) return Result.DONE
        publish(running = true, progress = null, phase = null)
        try {
            push(p)?.let { return it }
            pull(p)?.let { return it }
            reportCorrection(p)
            return Result.DONE
        } catch (_: IOException) {
            return failed("Can't reach the server. Is Tailscale on?", Result.RETRY)
        } finally {
            publish(running = false, progress = null, phase = null)
        }
    }

    /** Sends this phone's own new readings; null when done, else how the run ends. */
    private fun push(p: Sync.Pairing): Result? {
        var cursor = Sync.cursor(prefs.getLong(KEY_CURSOR, 0), store.maxRowid())
        val total = store.countAfter(cursor)
        if (total == 0L) {
            // Nothing new: still check in, so the status shows the server is there and knows us.
            val (code, body) = request(p, "GET", "/api/me", null)
            return when {
                code == 200 && !body.contains("\"phone\":null") -> { succeeded(0); null }
                code in 200..499 -> unpaired()
                else -> failed("The server answered HTTP $code", Result.RETRY)
            }
        }
        var done = 0L
        if (total > Sync.BATCH) publish(progress = 0L to total, phase = "Sending")
        var batch = store.afterRowid(cursor, Sync.BATCH)
        while (batch.isNotEmpty()) {
            val (code, body) = request(p, "POST", "/api/readings", Sync.encode(batch.map { it.second }))
            when (val o = Sync.outcome(code, body)) {
                is Sync.Outcome.Sent -> {
                    cursor = batch.last().first
                    done += batch.size
                    prefs.edit { putLong(KEY_CURSOR, cursor) }
                    succeeded(o.accepted.toLong())
                    if (total > Sync.BATCH) publish(progress = done to total, phase = "Sending")
                }
                Sync.Outcome.Unpaired -> return unpaired()
                is Sync.Outcome.Refused -> return failed("The server refused readings: ${o.message}", Result.STOP)
                is Sync.Outcome.Retry -> return failed("The server had trouble: ${o.message}", Result.RETRY)
            }
            batch = store.afterRowid(cursor, Sync.BATCH)
        }
        return null
    }

    /** Takes in everything the server stored since the last pull; null when done. */
    private fun pull(p: Sync.Pairing): Result? {
        var after = prefs.getLong(KEY_PULL_SEQ, 0)
        var done = 0L
        while (true) {
            val (code, body) = request(p, "GET", "/api/changes?after=$after&limit=$PULL_PAGE", null)
            if (code != 200) return failed("The server answered HTTP $code", Result.RETRY)
            val page = ServerData.changes(body)
            // Its own readings come back too: duplicates normally, but after
            // Delete all they restore this phone's history (stored under its
            // server id, so they're never pushed again).
            store.insertPulled(page.rows)
            after = page.next
            done += page.rows.size
            prefs.edit {
                putLong(KEY_PULL_SEQ, after)
                putString(KEY_PHONES, JSONArrayOf(page.phones))
            }
            store.notifyChanged()
            if (page.remaining == 0L || page.rows.isEmpty()) break
            publish(progress = done to done + page.remaining, phase = "Receiving")
        }
        prefs.edit { putBoolean(KEY_PULLED, true) }
        succeeded(0)
        return null
    }

    /** Sends the Go's temperature correction once after it changes. */
    private fun reportCorrection(p: Sync.Pairing) {
        if (!prefs.getBoolean(KEY_CORR_DIRTY, false)) return
        val address = prefs.getString(KEY_CORR_ADDRESS, null) ?: return
        val json = "{\"custom\":${prefs.getBoolean(KEY_CORR_CUSTOM, false)}," +
            "\"scale\":${prefs.getFloat(KEY_CORR_SCALE, 1f).toDouble()}," +
            "\"intercept\":${prefs.getFloat(KEY_CORR_INTERCEPT, 0f).toDouble()}," +
            "\"checked_at\":${prefs.getLong(KEY_CORR_AT, 0)}}"
        val (code, _) = request(p, "POST", "/api/devices/${java.net.URLEncoder.encode(address, "UTF-8")}/correction", json)
        if (code == 200) prefs.edit { putBoolean(KEY_CORR_DIRTY, false) }
    }

    @Suppress("FunctionName")
    private fun JSONArrayOf(phones: List<ServerData.Phone>): String = org.json.JSONArray(
        phones.map { ph ->
            org.json.JSONObject().put("id", ph.id).put("name", ph.name).put("last_push", ph.lastPush ?: org.json.JSONObject.NULL)
                .put("revoked_at", if (ph.removed) 1 else org.json.JSONObject.NULL)
        },
    ).toString()

    private fun succeeded(accepted: Long): Result {
        prefs.edit {
            putLong(KEY_LAST_SYNC, System.currentTimeMillis())
            putLong(KEY_SENT, prefs.getLong(KEY_SENT, 0) + accepted)
            remove(KEY_PROBLEM)
        }
        publish()
        return Result.DONE
    }

    private fun failed(problem: String, result: Result): Result {
        prefs.edit { putString(KEY_PROBLEM, problem) }
        publish()
        return result
    }

    private fun unpaired(): Result {
        cancel()
        prefs.edit {
            putBoolean(KEY_UNPAIRED, true)
            putString(KEY_PROBLEM, "The server no longer knows this phone. Scan a new pairing code to send again.")
        }
        publish()
        return Result.STOP
    }

    /**
     * A read from the paired server (its series, daily summaries, phones,
     * latest reading). Throws when not paired, unreachable, or not 200.
     */
    fun get(path: String): String {
        val p = pairing() ?: throw IOException("Not paired with a server")
        val (code, body) = request(p, "GET", path, null, timeoutMs = 8_000)
        if (code != 200) throw IOException("The server answered HTTP $code")
        return body
    }

    /** One HTTPS request as the paired phone: (status, body). */
    private fun request(p: Sync.Pairing, method: String, path: String, json: String?, timeoutMs: Int = 60_000): Pair<Int, String> {
        val conn = URL(p.url + path).openConnection() as HttpURLConnection
        try {
            conn.requestMethod = method
            conn.connectTimeout = minOf(15_000, timeoutMs)
            conn.readTimeout = timeoutMs
            conn.setRequestProperty("Authorization", "Bearer ${p.token}")
            conn.setRequestProperty("Accept", "application/json")
            if (json != null) {
                // Batches compress about tenfold; the server takes gzip bodies.
                val bytes = java.io.ByteArrayOutputStream().also { out ->
                    java.util.zip.GZIPOutputStream(out).use { it.write(json.toByteArray()) }
                }.toByteArray()
                conn.doOutput = true
                conn.setRequestProperty("Content-Type", "application/json")
                conn.setRequestProperty("Content-Encoding", "gzip")
                conn.setFixedLengthStreamingMode(bytes.size)
                conn.outputStream.use { it.write(bytes) }
            }
            val code = conn.responseCode
            val body = (if (code >= 400) conn.errorStream else conn.inputStream)?.bufferedReader()?.use { it.readText() } ?: ""
            return code to body
        } finally {
            conn.disconnect()
        }
    }

    companion object {
        /** Excluded from backups in data_extraction_rules.xml: it holds the token. */
        const val PREFS = "server_sync"
        private const val PERIODIC = "server-sync"
        private const val NOW = "server-sync-now"
        private const val KEY_URL = "url"
        private const val KEY_ID = "phone_id"
        private const val KEY_NAME = "name"
        private const val KEY_TOKEN = "token"
        private const val KEY_ENABLED = "enabled"
        private const val KEY_CURSOR = "cursor"
        private const val KEY_SENT = "sent"
        private const val KEY_LAST_SYNC = "last_sync"
        private const val KEY_PROBLEM = "problem"
        private const val KEY_UNPAIRED = "unpaired"
        private const val KEY_PULL_SEQ = "pull_seq"
        private const val KEY_PULLED = "pulled"
        private const val KEY_PHONES = "phones"
        private const val KEY_CORR_ADDRESS = "corr_address"
        private const val KEY_CORR_CUSTOM = "corr_custom"
        private const val KEY_CORR_SCALE = "corr_scale"
        private const val KEY_CORR_INTERCEPT = "corr_intercept"
        private const val KEY_CORR_AT = "corr_at"
        private const val KEY_CORR_DIRTY = "corr_dirty"

        /** Readings per pull page; gzip makes 5,000 about 100 kB. */
        private const val PULL_PAGE = 5000
    }
}

/** WorkManager's handle on [ServerSync.runOnce]. */
class SyncWorker(context: Context, params: WorkerParameters) : CoroutineWorker(context, params) {
    override suspend fun doWork(): Result = withContext(Dispatchers.IO) {
        when (applicationContext.repository.sync.runOnce()) {
            ServerSync.Result.DONE, ServerSync.Result.STOP -> Result.success()
            ServerSync.Result.RETRY -> Result.retry()
        }
    }
}
