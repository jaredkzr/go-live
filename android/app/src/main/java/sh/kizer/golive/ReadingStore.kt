package sh.kizer.golive

import android.content.ContentValues
import android.content.Context
import android.database.Cursor
import android.database.sqlite.SQLiteDatabase
import android.database.sqlite.SQLiteOpenHelper
import androidx.core.database.sqlite.transaction

/**
 * Every measurement, in one SQLite table. About one row a minute while the Go
 * is in range: roughly 525k rows and 30 MB a year, which aggregates fast
 * enough on the time index that no roll-up tables are needed.
 *
 * With server sync the table also holds what other receivers heard, pulled
 * from golive-server. [RECEIVER] codes: NULL is this phone, 0 the desktop's
 * scanner, n the server's phone n. A measurement is stored once, as the
 * server does it (golive-server's db::insert): the same Go and packet id
 * within ±2 min is the same measurement, and the desktop's copy wins.
 */
class ReadingStore(context: Context) : SQLiteOpenHelper(context, NAME, null, VERSION) {

    init {
        setWriteAheadLoggingEnabled(true)
    }

    override fun onCreate(db: SQLiteDatabase) {
        db.execSQL(
            """
            CREATE TABLE readings (
                time INTEGER NOT NULL,
                device TEXT NOT NULL,
                packet_id INTEGER NOT NULL,
                pm25 REAL, co2 REAL, temperature REAL, humidity REAL,
                pm1 REAL, pm10 REAL, battery REAL, rssi INTEGER,
                receiver INTEGER
            )
            """.trimIndent(),
        )
        db.execSQL("CREATE INDEX readings_time ON readings(time)")
        db.execSQL("CREATE INDEX readings_device_time ON readings(device, time)")
    }

    override fun onUpgrade(db: SQLiteDatabase, oldVersion: Int, newVersion: Int) {
        // Version 2: PM10 replaced NOx; version 3: PM1.0 replaced TVOC. The
        // retired nox and tvoc columns keep their history unread.
        if (oldVersion < 2) db.execSQL("ALTER TABLE readings ADD COLUMN pm10 REAL")
        if (oldVersion < 3) db.execSQL("ALTER TABLE readings ADD COLUMN pm1 REAL")
        // Version 4: other receivers' readings, pulled from golive-server.
        if (oldVersion < 4) {
            db.execSQL("ALTER TABLE readings ADD COLUMN receiver INTEGER")
            db.execSQL("CREATE INDEX readings_device_time ON readings(device, time)")
        }
    }

    /** Called after readings arrive from elsewhere (a pull), so views reload. */
    var onChanged: (() -> Unit)? = null

    fun notifyChanged() {
        onChanged?.invoke()
    }

    /** What storing a reading did. */
    enum class Stored { NEW, CLAIMED, DUPLICATE }

    /** Stores a reading this phone heard, unless another receiver's copy is here already. */
    fun insert(r: Reading): Stored = store(writableDatabase, r, null)

    /** Inserts many of this phone's readings in one transaction (restoring a backup). */
    fun insertAll(readings: List<Reading>) {
        writableDatabase.transaction { readings.forEach { store(this, it, null) } }
    }

    /**
     * Stores readings pulled from the server in one transaction: (reading,
     * its server phone id or null for the desktop). This phone's own readings
     * keep its server id as their receiver (not NULL), so they're never pushed
     * back. Returns how many were new or claimed.
     */
    fun insertPulled(rows: List<Pair<Reading, Long?>>): Int {
        var changed = 0
        writableDatabase.transaction {
            for ((r, phoneId) in rows) {
                if (store(this, r, phoneId ?: DESKTOP) != Stored.DUPLICATE) changed++
            }
        }
        return changed
    }

    private fun store(db: SQLiteDatabase, r: Reading, receiver: Long?): Stored {
        val existing = db.rawQuery(
            "SELECT rowid, receiver FROM readings WHERE device = ? AND packet_id = ? AND time BETWEEN ? AND ? LIMIT 1",
            arrayOf(r.device, r.packetId.toString(), (r.time - DUPLICATE_WINDOW_MS).toString(), (r.time + DUPLICATE_WINDOW_MS).toString()),
        ).use { if (it.moveToFirst()) it.getLong(0) to (if (it.isNull(1)) null else it.getLong(1)) else null }
        val outcome = decide(existing?.let { Present(it.second) }, receiver)
        if (outcome == Stored.NEW) {
            val values = ContentValues().apply {
                put("time", r.time)
                put("device", r.device)
                put("packet_id", r.packetId)
                for (m in Metric.entries) put(m.column, r.value(m))
                put("rssi", r.rssi)
                put(RECEIVER, receiver)
            }
            db.insertOrThrow("readings", null, values)
            return Stored.NEW
        }
        if (outcome == Stored.CLAIMED && existing != null) {
            db.execSQL(
                "UPDATE readings SET receiver = $DESKTOP, time = ?, rssi = ? WHERE rowid = ?",
                arrayOf<Any?>(r.time, r.rssi, existing.first),
            )
        }
        return outcome
    }

    fun isEmpty(): Boolean =
        readableDatabase.rawQuery("SELECT 1 FROM readings LIMIT 1", null).use { !it.moveToFirst() }

    /** The latest reading this phone heard itself. */
    fun latest(): Reading? =
        readableDatabase.rawQuery("SELECT $COLUMNS FROM readings WHERE $RECEIVER IS NULL ORDER BY time DESC LIMIT 1", null).use {
            if (it.moveToFirst()) it.toReading() else null
        }

    /** The latest reading any receiver heard, with its receiver as a server id ([me] for this phone, null for the desktop). */
    fun latestAny(me: Long?): Pair<Reading, Long?>? =
        readableDatabase.rawQuery("SELECT $COLUMNS, ${rxExpr(me)} FROM readings ORDER BY time DESC LIMIT 1", null).use {
            if (it.moveToFirst()) it.toReading() to (if (it.isNull(11)) null else it.getLong(11)) else null
        }

    /**
     * Average, minimum and maximum of [metric] per bucket, skipping empty
     * buckets, for the readings [filter] picks (see [where]); with, per
     * bucket, how many readings each receiver contributed, as server ids
     * (this phone as [me], the desktop as null).
     */
    fun series(metric: Metric, w: Window, filter: String = "all", me: Long? = null): Pair<List<Bucket>, List<List<Pair<Long?, Int>>>> {
        // Numbers are inlined (all Longs) so SQLite does integer division.
        val c = metric.column
        val sql = """
            SELECT ((time + ${w.offsetMs}) / ${w.bucketMs}) * ${w.bucketMs} - ${w.offsetMs} AS b, ${rxExpr(me)} AS rx,
                AVG($c), MIN($c), MAX($c), COUNT($c)
            FROM readings WHERE time >= ${w.from} AND time < ${w.to} AND $c IS NOT NULL AND ${where(filter, me)}
            GROUP BY b, rx ORDER BY b, rx
        """.trimIndent()
        val buckets = mutableListOf<Bucket>()
        val receivers = mutableListOf<MutableList<Pair<Long?, Int>>>()
        readableDatabase.rawQuery(sql, null).use { cur ->
            while (cur.moveToNext()) {
                val start = cur.getLong(0)
                val rx = if (cur.isNull(1)) null else cur.getLong(1)
                val b = Bucket(start, cur.getDouble(2), cur.getDouble(3), cur.getDouble(4), cur.getInt(5))
                val last = buckets.lastOrNull()
                if (last != null && last.start == start) {
                    val n = last.count + b.count
                    buckets[buckets.size - 1] = Bucket(
                        start, (last.avg * last.count + b.avg * b.count) / n, minOf(last.min, b.min), maxOf(last.max, b.max), n,
                    )
                    receivers.last() += rx to b.count
                } else {
                    buckets += b
                    receivers += mutableListOf(rx to b.count)
                }
            }
        }
        return buckets to receivers
    }

    data class Stats(val count: Long, val first: Long?, val last: Long?, val bytes: Long)

    fun stats(context: Context): Stats =
        readableDatabase.rawQuery("SELECT COUNT(*), MIN(time), MAX(time) FROM readings", null).use { cur ->
            cur.moveToFirst()
            val file = context.getDatabasePath(NAME)
            val wal = java.io.File(file.path + "-wal")
            Stats(
                count = cur.getLong(0),
                first = if (cur.isNull(1)) null else cur.getLong(1),
                last = if (cur.isNull(2)) null else cur.getLong(2),
                bytes = file.length() + wal.length(),
            )
        }

    /** (time, value, receiver as a server id) of [metric] in [from, to), oldest first, for daily summaries. */
    fun values(metric: Metric, from: Long, to: Long, filter: String = "all", me: Long? = null): List<Triple<Long, Double, Long?>> {
        val c = metric.column
        return readableDatabase.rawQuery(
            "SELECT time, $c, ${rxExpr(me)} FROM readings WHERE time >= $from AND time < $to AND $c IS NOT NULL AND ${where(filter, me)} ORDER BY time",
            null,
        ).use { cur ->
            buildList { while (cur.moveToNext()) add(Triple(cur.getLong(0), cur.getDouble(1), if (cur.isNull(2)) null else cur.getLong(2))) }
        }
    }

    /** Up to [limit] of this phone's own readings stored after [rowid], in storage order, with their rowids (to push). */
    fun afterRowid(rowid: Long, limit: Int): List<Pair<Long, Reading>> =
        readableDatabase.rawQuery(
            "SELECT $COLUMNS, rowid FROM readings WHERE rowid > ? AND $RECEIVER IS NULL ORDER BY rowid LIMIT ?",
            arrayOf(rowid.toString(), limit.toString()),
        ).use { cur ->
            buildList { while (cur.moveToNext()) add(cur.getLong(11) to cur.toReading()) }
        }

    fun maxRowid(): Long =
        readableDatabase.rawQuery("SELECT coalesce(MAX(rowid), 0) FROM readings", null).use { it.moveToFirst(); it.getLong(0) }

    /** This phone's own readings after [rowid], still to push. */
    fun countAfter(rowid: Long): Long =
        readableDatabase.rawQuery("SELECT COUNT(*) FROM readings WHERE rowid > ? AND $RECEIVER IS NULL", arrayOf(rowid.toString())).use {
            it.moveToFirst(); it.getLong(0)
        }

    /**
     * Every reading, oldest first; or with [ownOnly] only this phone's (for
     * its backup), including its own readings pulled back under its server id [me].
     */
    fun forEach(ownOnly: Boolean = false, me: Long? = null, block: (Reading) -> Unit) {
        val where = if (ownOnly) "WHERE ${where(me?.toString() ?: THIS_PHONE.toString(), me)}" else ""
        readableDatabase.rawQuery("SELECT $COLUMNS FROM readings $where ORDER BY time", null).use { cur ->
            while (cur.moveToNext()) block(cur.toReading())
        }
    }

    fun clear() {
        writableDatabase.execSQL("DELETE FROM readings")
        writableDatabase.execSQL("VACUUM")
    }

    private fun Cursor.toReading(): Reading {
        fun d(i: Int) = if (isNull(i)) null else getDouble(i)
        return Reading(
            time = getLong(0),
            device = getString(1),
            packetId = getInt(2),
            pm25 = d(3), co2 = d(4), temperature = d(5), humidity = d(6),
            pm1 = d(7), pm10 = d(8), battery = d(9),
            rssi = if (isNull(10)) null else getInt(10),
        )
    }

    companion object {
        private const val NAME = "readings.db"
        private const val VERSION = 4
        private const val COLUMNS = "time, device, packet_id, pm25, co2, temperature, humidity, pm1, pm10, battery, rssi"
        private const val RECEIVER = "receiver"

        /** The receiver code for golive-server's own scanner. */
        const val DESKTOP = 0L

        /** Readings this close with the same Go and packet id are one measurement (as golive-server). */
        const val DUPLICATE_WINDOW_MS = Spec.DUPLICATE_WINDOW_MS

        /** The match [store]'s query makes: the same Go and packet id, within [DUPLICATE_WINDOW_MS] either way. */
        fun sameMeasurement(a: Reading, b: Reading): Boolean =
            a.device == b.device && a.packetId == b.packetId && kotlin.math.abs(a.time - b.time) <= DUPLICATE_WINDOW_MS

        /** This phone when it has no server id yet. */
        const val THIS_PHONE = -1L

        /** A stored copy of the measurement, heard by [receiver] (a code, as in the table). */
        data class Present(val receiver: Long?)

        /**
         * The duplicate rule, as golive-server's db::insert: a measurement not
         * stored yet is new; the desktop's copy takes over any other
         * receiver's; anything else is a duplicate.
         */
        fun decide(existing: Present?, incoming: Long?): Stored = when {
            existing == null -> Stored.NEW
            incoming == DESKTOP && existing.receiver != DESKTOP -> Stored.CLAIMED
            else -> Stored.DUPLICATE
        }

        /** The receiver as a server id: this phone as [me], the desktop as NULL. */
        private fun rxExpr(me: Long?) = "CASE WHEN $RECEIVER IS NULL THEN ${me ?: THIS_PHONE} WHEN $RECEIVER = $DESKTOP THEN NULL ELSE $RECEIVER END"

        /** A filter: "all", "desktop", "phones" (this one and others), or a server phone id. */
        fun where(filter: String, me: Long?): String = when (filter) {
            "all" -> "1"
            "desktop" -> "$RECEIVER = $DESKTOP"
            "phones" -> "($RECEIVER IS NULL OR $RECEIVER > 0)"
            else -> filter.toLongOrNull()?.let { id ->
                if (id == me || id == THIS_PHONE) "($RECEIVER IS NULL OR $RECEIVER = $id)" else "$RECEIVER = $id"
            } ?: "1"
        }
    }
}
