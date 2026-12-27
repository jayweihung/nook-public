// 念稿等著放的聲音：先存一小段才開始、停和接的地方滑過去、放到哪裡（電腦版 voice-cpal 的 Play 同一套規則）。
// 不碰 Android，照 android/voice/src/test 測
package org.quarktech.voice

/** 一句：畫面標的號碼、念的字 */
internal class Part(val tag: Int, val words: String)

/** 不分執行緒，叫的人（[Speaker]）自己拿鎖 */
internal class Play {
    /** 喇叭的取樣率 */
    var rate = 48_000
    /** 念到一半沒聲音可放幾次 */
    var gaps = 0; private set
    private val parts = ArrayDeque<Pair<Part, ByteArray>>()
    /** 第一塊放到哪個 byte、總共還有幾個樣本 */
    private var at = 0
    private var have = 0
    /** 最後那句還在收；先存著，還沒開始放（[LEAD_S]） */
    private var more = false
    private var hold = false
    /** 上一個放出去的樣本、停的地方還沒滑完的、開頭滑上來滑到幾成 */
    private var last = 0f
    private var tail = 0f
    private var rise = 0f

    /** 交給喇叭、還沒聽到的每一塊：到第幾個樣本為止、是哪句、多大聲、有沒有聲音 */
    private class Mark(val end: Int, val part: Part?, val level: Float, val sound: Boolean)
    private val marks = ArrayDeque<Mark>()
    private var end = 0

    /** 還在收的那句又來一塊（s16le，[n] 是雙數） */
    fun feed(p: Part, b: ByteArray, n: Int) {
        if (!more) { more = true; hold = have == 0 }
        if (n > 0) { parts.addLast(p to b.copyOf(n)); have += n / 2 }
    }

    /** 那句收完了（或不收了）：不用再等 */
    fun fed() { more = false; hold = false }

    /** 還存著幾秒沒交給喇叭 */
    val secs get() = have.toFloat() / rate

    /** 有得放、也存夠了 */
    val ready: Boolean get() {
        if (hold && have >= (rate * LEAD_S).toInt()) hold = false
        return have > 0 && !hold
    }

    /** 下一塊要給喇叭的，沒得放的地方是靜音 */
    fun fill(out: ByteArray) {
        val step = 1f / (rate * EDGE_S)
        var part: Part? = null
        var sound = false
        for (i in out.indices step 2) {
            val got = ready
            val s = if (got) {
                val (p, b) = parts.first()
                part = part ?: p
                val v = ((b[at + 1].toInt() shl 8) or (b[at].toInt() and 0xff)) / 32768f
                at += 2; have--
                if (at >= b.size) { parts.removeFirst(); at = 0 }
                v
            } else {
                if (more && !hold) { hold = true; gaps++ }
                if (rise > 0f) { tail = last; rise = 0f }
                0f
            }
            tail *= 1f - step * 4f
            if (kotlin.math.abs(tail) < 1e-4f) tail = 0f
            if (got) rise = minOf(rise + step, 1f)
            last = (tail + s * rise).coerceIn(-1f, 1f)
            sound = sound || got || tail != 0f
            val v = (last * 32768f).toInt().coerceIn(-32768, 32767)
            out[i] = v.toByte(); out[i + 1] = (v shr 8).toByte()
        }
        end += out.size / 2
        marks.addLast(Mark(end, part, level(out, out.size), sound))
    }

    /** 喇叭放到第幾個樣本了 */
    fun heard(head: Int) { while (marks.isNotEmpty() && marks.first().end - head <= 0) marks.removeFirst() }

    /** 正在放（暫停時是停在）哪句；還在存的是第一句 */
    val now get() = marks.firstOrNull { it.part != null }?.part ?: parts.firstOrNull()?.first
    /** 正在放的多大聲 */
    val level get() = marks.firstOrNull()?.level ?: 0f
    /** 給過的都放完了 */
    val idle get() = have == 0 && marks.none { it.sound }

    /** 喇叭歇著、從頭數；還在收的那句照收 */
    fun rest() { marks.clear(); end = 0; last = 0f; tail = 0f; rise = 0f }

    /** 都不要了 */
    fun clear() { parts.clear(); at = 0; have = 0; fed(); rest() }

    companion object {
        /** 一句剛開始、念到一半聲音晚到了：先存這麼久再放，不會一個字一個字斷；整句收完了就不等 */
        const val LEAD_S = 0.3f
        /** 停住和再開始的地方用這麼久滑過去 */
        const val EDGE_S = 0.005f
    }
}
