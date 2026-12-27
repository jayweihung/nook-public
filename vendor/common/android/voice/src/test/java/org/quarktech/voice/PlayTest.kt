package org.quarktech.voice

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertSame
import org.junit.Assert.assertTrue
import org.junit.Test

private const val RATE = 24_000

class PlayTest {
    private val a = Part(1, "一")
    private val b = Part(2, "二")
    private val p = Play().apply { rate = RATE }
    private val heard = ArrayList<Int>()

    /** [secs] 秒一樣大聲的聲音 */
    private fun wave(secs: Float, v: Int = 10_000) = ByteArray((RATE * secs).toInt() * 2) { i -> (if (i % 2 == 0) v else v shr 8).toByte() }
    private fun feed(part: Part, secs: Float) { val w = wave(secs); p.feed(part, w, w.size) }

    /** 喇叭拿 [secs] 秒，記下每個樣本；回最大的 */
    private fun take(secs: Float): Int {
        val from = heard.size
        repeat((secs * 50).toInt()) {
            val out = ByteArray(RATE / 50 * 2)
            p.fill(out)
            for (i in out.indices step 2) heard += (out[i + 1].toInt() shl 8) or (out[i].toInt() and 0xff)
        }
        return heard.drop(from).maxOrNull() ?: 0
    }

    // mutation：LEAD_S 改 0 → 一來就放；fill 不數 gaps、不重新 hold → 晚到的那塊一來就放
    @Test fun 先存一下才放_晚到再存一次_收完就不等() {
        feed(a, .1f)
        assertFalse(p.ready)
        assertEquals(0, take(.1f))
        feed(a, .2f)
        assertTrue(p.ready)
        assertTrue(take(.32f) > 9_000)
        // 放完了下一塊才來：不馬上放，等存夠
        assertEquals(1, p.gaps)
        feed(a, .1f)
        assertEquals(0, take(.1f))
        p.fed()
        assertTrue(take(.1f) > 9_000)
        assertEquals(1, p.gaps)
    }

    // mutation：fed 不放開 hold → 一直不放
    @Test fun 很短的一句也放得完_一個樣本都不少() {
        feed(a, .1f)
        p.fed()
        take(.2f)
        // 開頭滑上來的那 5 毫秒小一點
        assertEquals(RATE / 10 - RATE / 200, heard.count { it >= 9_990 } - 1)
        assertFalse(p.idle)
        p.heard(heard.size)
        assertTrue(p.idle)
    }

    // mutation：拿掉 rise 或 tail → 一步跳一萬
    @Test fun 開始_停住_再開始都滑過去() {
        feed(a, .3f)
        take(.4f)
        feed(a, .3f)
        take(.4f)
        val jump = heard.zipWithNext { x, y -> kotlin.math.abs(x - y) }.max()
        assertTrue("一步跳 $jump", jump < 10_000 / 20)
        assertTrue(heard.max() >= 9_990)
    }

    // mutation：feed 每句都重新 hold → 中間空一段
    @Test fun 前一句還在放時下一句就來了_中間不空() {
        feed(a, .3f)
        p.fed()
        take(.2f)
        feed(b, .05f)
        assertTrue(p.ready)
        p.fed()
        take(.14f)
        assertEquals(0, heard.subList(RATE / 100, RATE * 34 / 100).count { it < 9_990 })
        assertEquals(0, p.gaps)
    }

    // mutation：now、level 照交出去的算 → 還沒聽到就換句、嘴就張開
    @Test fun 是哪句_多大聲_照喇叭放到哪裡() {
        feed(a, .3f)
        p.fed()
        assertSame(a, p.now)
        assertEquals(0f, p.level)
        take(.1f)
        assertTrue(p.level > .2f)
        feed(b, .1f)
        p.fed()
        take(.4f)
        // 都交出去了，喇叭才放到 0.28 秒
        p.heard(RATE * 28 / 100)
        assertSame(a, p.now)
        p.heard(RATE * 30 / 100)
        assertSame(b, p.now)
        assertTrue(p.level > .2f)
        p.heard(RATE * 44 / 100)
        assertNull(p.now)
        assertEquals(0f, p.level)
        assertTrue(p.idle)
    }

    // mutation：clear 留著 more → 停掉後靜音也算斷一次；rest 不清 end → 下次一直以為還沒放完
    @Test fun 停掉就都不要了_歇著再開始從頭數() {
        feed(a, 1f)
        take(.1f)
        p.clear()
        assertTrue(p.idle)
        assertNull(p.now)
        assertEquals(0, take(.1f))
        assertEquals(0, p.gaps)
        p.rest()
        feed(b, .3f)
        take(.1f)
        p.heard(RATE / 25)
        assertSame(b, p.now)
        p.heard(RATE / 10)
        assertFalse(p.idle)
        take(.3f)
        p.heard(RATE * 35 / 100)
        p.fed()
        assertTrue(p.idle)
    }

    // mutation：rest 清掉 hold → 停一下之後一小塊就開始放
    @Test fun 念到一半歇著_還是要再存夠() {
        feed(a, .3f)
        take(.4f)
        p.heard(heard.size)
        assertTrue(p.idle)
        p.rest()
        feed(a, .2f)
        assertFalse(p.ready)
        feed(a, .1f)
        assertTrue(p.ready)
    }
}
