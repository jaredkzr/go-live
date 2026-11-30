package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class SyncTest {
    private val token = "glp_" + "0123456789abcdef".repeat(3)

    @Test
    fun parsesThePairingLink() {
        // As golive-server's pairing::pair_url makes it.
        val link = "golive://pair?v=1&url=https%3A%2F%2Fhost.ts.net&id=3&name=Jo%27s%20Pixel%208&token=$token"
        assertEquals(Sync.Pairing("https://host.ts.net", 3, "Jo's Pixel 8", token), Sync.parsePairLink(link))
    }

    @Test
    fun refusesOtherLinks() {
        val ok = "golive://pair?v=1&url=https%3A%2F%2Fhost.ts.net&id=3&name=P&token=$token"
        assertNull(Sync.parsePairLink(ok.replace("v=1", "v=2")))
        assertNull(Sync.parsePairLink(ok.replace("https%3A", "http%3A")))
        assertNull(Sync.parsePairLink(ok.replace("golive://", "https://")))
        assertNull(Sync.parsePairLink(ok.replace(token, "secret")))
        assertNull(Sync.parsePairLink(ok.replace("id=3", "id=x")))
        assertNull(Sync.parsePairLink(ok.replace("name=P", "name=")))
        assertNull(Sync.parsePairLink("not a link"))
    }

    @Test
    fun encodesBatchesAsTheServerReadsThem() {
        val r = Reading(
            time = 1_791_763_200_000, device = "10:BD:A3:E5:10:1A", packetId = 7,
            pm25 = 13.0, co2 = 615.0, temperature = 23.46, humidity = null, battery = 87.0, rssi = -61,
        )
        assertEquals(
            "[{\"time\":1791763200000,\"device\":\"10:BD:A3:E5:10:1A\",\"packet_id\":7," +
                "\"pm25\":13,\"co2\":615,\"temperature\":23.46,\"battery\":87,\"rssi\":-61}," +
                "{\"time\":1,\"device\":\"a\\\"b\",\"packet_id\":0}]",
            Sync.encode(listOf(r, Reading(time = 1, device = "a\"b", packetId = 0))),
        )
        assertEquals("[]", Sync.encode(emptyList()))
    }

    @Test
    fun readsTheServersAnswers() {
        assertEquals(
            Sync.Outcome.Sent(2, 1, 1),
            Sync.outcome(200, """{"accepted":2,"duplicates":1,"rejected":[{"index":3,"error":"time 1 is out of range"}]}"""),
        )
        assertEquals(Sync.Outcome.Unpaired, Sync.outcome(401, """{"error":"a paired phone's token is required"}"""))
        assertEquals(Sync.Outcome.Refused("bad JSON: x"), Sync.outcome(400, """{"error":"bad JSON: x"}"""))
        assertEquals(Sync.Outcome.Retry("HTTP 502"), Sync.outcome(502, "Bad Gateway"))
    }

    @Test
    fun cursorStartsOverAfterTheStoreEmpties() {
        assertEquals(40L, Sync.cursor(40, 100))
        assertEquals(0L, Sync.cursor(400, 100))
    }
}
