package org.quarktech.nook

import org.junit.Assert.*
import org.junit.Test

class PictureCacheTest {
    @Test fun failedMessageAndLatePreviewAfterPeerLogout() {
        val cache = PictureCache()
        cache.track("", 1)
        cache.track("tutor:math", 2)
        val old = cache.pending(1)!!
        val teacher = cache.pending(2)!!
        cache.loaded(old, "舊板")
        cache.loaded(teacher, "數學")
        cache.loaded(-1, "一般圖")
        cache.revoke("")
        cache.track("", 3)
        assertNull(cache.pending(1))
        assertFalse(cache.visible(old))
        assertFalse(cache.loaded(old, "晚回"))
        assertFalse(cache.seen.containsKey(old))
        assertEquals("數學", cache.seen[teacher])
        assertEquals("一般圖", cache.seen[-1])
        assertTrue(cache.loaded(cache.pending(3)!!, "新板"))
    }

    @Test fun teacherAndNatashaRetriesKeepTextAndOtherAttachments() {
        val cache = PictureCache()
        cache.track("", 4)
        cache.track("tutor:math", 5)
        val photos = arrayListOf<Pictures.Shot>()
        val retry = NookActivity.Unsent(-11, "保留這句", "wiki", Pictures.Along(photos, 4), "沒送出：斷線")
        val teacher = cache.pending(5)!!
        cache.loaded(teacher, "老師的板子")
        cache.revoke("tutor:math")
        assertFalse(cache.visible(teacher))
        assertNull(cache.seen[teacher])
        assertFalse(cache.loaded(teacher, "老師的板子晚回"))
        assertSame(retry, retry.current(cache))
        cache.revoke("")
        cache.track("", 6)
        val kept = retry.current(cache)
        assertEquals("保留這句", kept.text)
        assertEquals("wiki", kept.here)
        assertSame(photos, kept.along.shots)
        assertEquals(0L, kept.along.ink)
        assertEquals(INK - 6, cache.pending(6))
    }

    @Test fun revokedAccountKeepsDeliveredAndOrdinaryPictures() {
        val cache = PictureCache()
        cache.track("", 1)
        cache.track("tutor:math", 2)
        cache.track("tutor:math", 3)
        val sent = cache.pending(3)!!
        cache.sent(sent, 99)
        cache.loaded(-1, "相片")
        cache.revoke(null)
        assertFalse(cache.loaded(INK - 1, "晚回"))
        assertFalse(cache.loaded(INK - 2, "晚回"))
        assertTrue(cache.loaded(sent, "已送達"))
        assertEquals("已送達", cache.seen[99])
        assertEquals("相片", cache.seen[-1])
    }
}
