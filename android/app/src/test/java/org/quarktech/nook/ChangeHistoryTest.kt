package org.quarktech.nook

import org.junit.Assert.assertEquals
import org.junit.Assert.assertSame
import org.junit.Test

class ChangeHistoryTest {
    @Test fun searchOnlyVisibleItemsOrWholeVersion() {
        val latest = HistoryVersion("0.1.42", "2027-01-02", listOf("WiKi 連結", "新書"))
        val older = HistoryVersion("0.1.41", "2027-01-01", listOf("舊書"))
        val all = listOf(latest, older)
        assertEquals(listOf(latest.copy(items = listOf("WiKi 連結"))), all.matchingChanges("  wiki  "))
        assertEquals(listOf(latest), all.matchingChanges("0.1.42"))
        assertEquals(listOf(older), all.matchingChanges("2027-01-01"))
        assertEquals(2, all.matchingChanges("書").size)
        assertEquals(0, all.matchingChanges("找不到").size)
        assertSame(all, all.matchingChanges("  "))
    }
}
