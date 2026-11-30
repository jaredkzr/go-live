package sh.kizer.golive

import org.junit.Assert.assertEquals
import org.junit.Test
import sh.kizer.golive.ReadingStore.Companion.DESKTOP
import sh.kizer.golive.ReadingStore.Companion.decide
import sh.kizer.golive.ReadingStore.Companion.Present
import sh.kizer.golive.ReadingStore.Stored

/** The same cases as golive-server's db tests: one row per measurement, the desktop's copy wins. */
class DedupTest {
    private val thisPhone: Long? = null
    private val otherPhone = 3L

    @Test
    fun aNewMeasurementIsStored() {
        assertEquals(Stored.NEW, decide(null, thisPhone))
        assertEquals(Stored.NEW, decide(null, DESKTOP))
    }

    @Test
    fun theDesktopClaimsAnyPhonesCopy() {
        assertEquals(Stored.CLAIMED, decide(Present(thisPhone), DESKTOP))
        assertEquals(Stored.CLAIMED, decide(Present(otherPhone), DESKTOP))
        assertEquals(Stored.DUPLICATE, decide(Present(DESKTOP), DESKTOP))
    }

    @Test
    fun phonesNeverReplaceAStoredCopy() {
        assertEquals(Stored.DUPLICATE, decide(Present(DESKTOP), thisPhone))
        assertEquals(Stored.DUPLICATE, decide(Present(otherPhone), thisPhone))
        assertEquals(Stored.DUPLICATE, decide(Present(thisPhone), otherPhone))
    }
}
