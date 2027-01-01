package org.quarktech.nook

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class BookQuotaTest {
    @Test fun previousImportChangesCurrentQuotaOnlyForSameSource() {
        val quota = BookQuota()
        val initial = quota.request()
        quota.search()
        assertFalse(quota.current(initial))
        quota.source = "anna"
        val bookA = quota.source
        quota.search()
        assertFalse(quota.shouldRefresh(bookA))
        quota.source = "anna"
        val beforeImport = quota.request()
        assertTrue(quota.shouldRefresh(bookA))
        val afterImport = quota.request()
        assertTrue(quota.current(afterImport) && quota.matches("anna"))
        assertFalse(quota.current(beforeImport))
        quota.search()
        quota.source = "zlib"
        assertFalse(quota.shouldRefresh(bookA))
        val latest = quota.request()
        assertFalse(quota.matches("anna"))
        assertTrue(quota.current(latest) && quota.matches("zlib"))
    }
}
