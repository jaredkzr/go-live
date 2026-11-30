package sh.kizer.golive

import java.net.URI
import java.net.URLDecoder

/**
 * Sending readings to golive-server: the pure parts, with JVM tests. Pairing
 * comes as a link (scanned from a QR code, or opened from the server's
 * dashboard on this phone); [ServerSync] keeps it and does the I/O.
 */
object Sync {
    /** Readings per request: about 150 kB of JSON, well under the server's 2 MB. */
    const val BATCH = 1000

    /** Who this phone is at the server, from the pairing link. */
    data class Pairing(val url: String, val id: Long, val name: String, val token: String)

    private val TOKEN = Regex("^${Regex.escape(Spec.TOKEN_PREFIX)}[0-9a-f]{${Spec.TOKEN_HEX_DIGITS}}$")
    private val LINK = URI(Spec.PAIR_LINK)

    /**
     * Parses `golive://pair?v=1&url=…&id=…&name=…&token=…`. Null for anything
     * else: another version, a server that isn't https, or a malformed token.
     */
    fun parsePairLink(link: String): Pairing? {
        val uri = try {
            URI(link.trim())
        } catch (_: Exception) {
            return null
        }
        if (uri.scheme != LINK.scheme || uri.host != LINK.host) return null
        val query = uri.rawQuery ?: return null
        val params = query.split('&').mapNotNull { part ->
            val i = part.indexOf('=')
            if (i <= 0) null else part.substring(0, i) to URLDecoder.decode(part.substring(i + 1), "UTF-8")
        }.toMap()
        if (params["v"] != Spec.PAIR_VERSION.toString()) return null
        val url = params["url"]?.trimEnd('/') ?: return null
        val server = try {
            URI(url)
        } catch (_: Exception) {
            return null
        }
        if (server.scheme != "https" || server.host.isNullOrEmpty()) return null
        val id = params["id"]?.toLongOrNull() ?: return null
        val name = params["name"]?.trim()?.takeIf { it.isNotEmpty() && it.length <= Spec.NAME_MAX } ?: return null
        val token = params["token"]?.takeIf { TOKEN.matches(it) } ?: return null
        return Pairing(url, id, name, token)
    }

    /** A batch as the server's JSON: °C and µg/m³, missing fields left out. */
    fun encode(batch: List<Reading>): String = buildString {
        append('[')
        batch.forEachIndexed { i, r ->
            if (i > 0) append(',')
            append("{\"time\":").append(r.time)
            append(",\"device\":").append(jsonString(r.device))
            append(",\"packet_id\":").append(r.packetId)
            for (m in Metric.entries) {
                val v = r.value(m) ?: continue
                if (v.isNaN() || v.isInfinite()) continue
                append(",\"").append(m.column).append("\":").append(number(v))
            }
            r.rssi?.let { append(",\"rssi\":").append(it) }
            append('}')
        }
        append(']')
    }

    private fun number(v: Double): String =
        if (v == Math.floor(v) && kotlin.math.abs(v) < 1e15) v.toLong().toString() else v.toString()

    private fun jsonString(s: String): String = buildString {
        append('"')
        for (c in s) {
            when {
                c == '"' -> append("\\\"")
                c == '\\' -> append("\\\\")
                c < ' ' -> append("\\u%04x".format(c.code))
                else -> append(c)
            }
        }
        append('"')
    }

    /** What a push's response means for the cursor. */
    sealed interface Outcome {
        /** Stored (or already there): move the cursor past the batch. */
        data class Sent(val accepted: Int, val duplicates: Int, val rejected: Int) : Outcome

        /** The server doesn't know this token: removed, or paired again elsewhere. */
        data object Unpaired : Outcome

        /** The server refused the batch itself; sending it again won't help. */
        data class Refused(val message: String) : Outcome

        /** Try again later: the server or the network is having trouble. */
        data class Retry(val message: String) : Outcome
    }

    fun outcome(code: Int, body: String): Outcome = when (code) {
        in 200..299 -> Outcome.Sent(
            accepted = field(body, "accepted") ?: 0,
            duplicates = field(body, "duplicates") ?: 0,
            rejected = Regex("\"index\"").findAll(body).count(),
        )
        401, 403 -> Outcome.Unpaired
        400, 413, 422 -> Outcome.Refused(error(body) ?: "HTTP $code")
        else -> Outcome.Retry(error(body) ?: "HTTP $code")
    }

    private fun field(body: String, name: String): Int? =
        Regex("\"$name\"\\s*:\\s*(\\d+)").find(body)?.groupValues?.get(1)?.toIntOrNull()

    private fun error(body: String): String? =
        Regex("\"error\"\\s*:\\s*\"((?:[^\"\\\\]|\\\\.)*)\"").find(body)?.groupValues?.get(1)

    /** The rowid to send after: back to the start when the store was emptied since. */
    fun cursor(saved: Long, maxRowid: Long): Long = if (saved > maxRowid) 0 else saved
}
