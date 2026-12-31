package org.quarktech.nook

import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.Spannable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextPaint
import android.text.method.LinkMovementMethod
import android.text.style.BackgroundColorSpan
import android.text.style.CharacterStyle
import android.text.style.ClickableSpan
import android.text.style.ForegroundColorSpan
import android.text.style.MetricAffectingSpan
import android.text.style.RelativeSizeSpan
import android.text.style.ReplacementSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import android.text.style.UpdateAppearance
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TableLayout
import android.widget.TableRow
import android.widget.TextView
import android.util.LruCache
import org.json.JSONArray
import org.json.JSONObject

/** Natasha、老師的回答：nook-jni 的 rich.rs 切好一塊一塊（字、程式碼、表格），這裡照位置套字型，不經過 HTML */
internal class Rich(private val act: NookActivity, /** 回答的出處（lines、asks 帶的 sources）：外面的網址只有這些做成連結 */ private val sources: JSONArray? = null, /** 還在寫：連結先不能點，等存好、出處核過；寫到一半的公式先不出來。存好了還在補字時也算 */ private val live: Boolean = false, /** 排好的每塊字再加什麼（點英文字出單字小卡） */ private val also: (TextView) -> Unit = {}) {
    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)

    /** 排出來的每一塊字（表格是每一格），順序同 blocks；[mark] 照它標 */
    private val lines = mutableListOf<TextView>()

    private fun blocks(md: String, from: Int = 0, to: Int = 0) = JSONObject(NativeNook.natashaRich(md, from, to, (sources ?: JSONArray()).toString(), live)).optJSONArray("blocks") ?: JSONArray()

    /** 正在念的那句（md 的 byte 範圍）在排好的字上換底色，from＝to 是拿掉；回第一個標到的字和位置 */
    fun mark(md: String, from: Int, to: Int): Pair<TextView, Int>? {
        for (v in lines) (v.text as? Spannable)?.let { t -> t.getSpans(0, t.length, Said::class.java).forEach(t::removeSpan) }
        if (from >= to) return null
        val b = blocks(md, from, to)
        val texts = (0 until b.length()).map { b.getJSONObject(it) }.flatMap { x ->
            x.optJSONArray("table")?.let { t -> (0 until t.length()).flatMap { r -> t.getJSONArray(r).let { row -> (0 until row.length()).map(row::getJSONObject) } } }
                ?: if (x.has("code")) emptyList() else listOf(x)
        }
        var first: Pair<TextView, Int>? = null
        texts.zip(lines).forEach { (x, v) ->
            val t = v.text as? Spannable ?: return@forEach
            val spans = x.optJSONArray("spans") ?: return@forEach
            for (i in 0 until spans.length()) {
                val p = spans.getJSONArray(i)
                if (p.getString(2) != "said" || p.getInt(1) > t.length) continue
                t.setSpan(Said(col(R.color.accent)), p.getInt(0), p.getInt(1), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                if (first == null) first = v to p.getInt(0)
            }
        }
        return first
    }

    /** 畫好的每一塊（原樣 JSON）和它有幾塊字：字變長時只換後面不一樣的 */
    private val drawn = mutableListOf<Pair<String, Int>>()

    /** 一塊一個 View，上下排；box 只放這個。再叫一次（字變長了）前面一樣的留著不動 */
    fun fill(box: LinearLayout, md: String, c: Int = col(R.color.fg)) {
        if (box.width > 0) room = box.width - box.paddingLeft - box.paddingRight
        val b = blocks(md)
        var same = 0
        while (same < drawn.size && same < b.length() && drawn[same].first == b.getJSONObject(same).toString()) same++
        while (drawn.size > same) repeat(drawn.removeAt(drawn.size - 1).second) { lines.removeAt(lines.size - 1) }
        box.removeViews(same, box.childCount - same)
        for (i in same until b.length()) {
            val x = b.getJSONObject(i)
            val had = lines.size
            val v = when {
                x.has("code") -> wide(plain(x.getString("code"), 13f).apply { typeface = Typeface.MONOSPACE; setPadding(dp(10), dp(8), dp(10), dp(8)) })
                x.has("table") -> wide(table(x.getJSONArray("table")))
                else -> line(x, 15f, c).apply { maxWidth = dp(640); lines += this; also(this) }
            }
            box.addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { if (i > 0) topMargin = dp(8) })
            drawn += x.toString() to lines.size - had
        }
    }

    /** 一條公式最寬幾像素：再寬就整條縮小。還沒排過版時先照螢幕扣掉泡泡的邊 */
    private var room = minOf(act.resources.displayMetrics.widthPixels - dp(96), dp(640))

    /** 太寬的程式碼、表格自己左右捲，不折行 */
    private fun wide(v: View) = HorizontalScrollView(act).apply {
        setPadding(dp(1), 0, dp(1), 0) // 捲到邊的字不蓋住框線
        background = GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(col(R.color.bg)) }
        addView(v)
    }

    private fun plain(s: CharSequence, size: Float, c: Int = col(R.color.fg)): TextView = act.text("", size, c).apply { text = s; setTextIsSelectable(true) }

    /** 一塊字（rich.rs 的 {"text","spans"}）；上課的黑板字也用這個。said：正在講的那句要不要標 */
    fun line(x: JSONObject, size: Float, c: Int = col(R.color.fg), said: Boolean = true): TextView {
        val s = spanned(x, said)
        val low = s.getSpans(0, s.length, Script::class.java).any { it.low }
        val link = s.getSpans(0, s.length, Link::class.java).isNotEmpty()
        return plain(s, size, c).apply { if (low) setPadding(0, 0, 0, dp(5)) /* 最後一行的下標不被切掉 */; if (link) { movementMethod = LinkMovementMethod.getInstance(); setLinkTextColor(col(R.color.accent)) } }
    }

    /** 同 [line]，只套字型，放進哪個 TextView 由呼叫的決定 */
    fun spanned(x: JSONObject, said: Boolean = true): SpannableStringBuilder {
        val spans = x.optJSONArray("spans") ?: JSONArray()
        val s = SpannableStringBuilder(x.optString("text"))
        for (i in 0 until spans.length()) {
            val p = spans.getJSONArray(i)
            val kind = p.getString(2)
            val on = when (kind) {
                "b" -> listOf(StyleSpan(Typeface.BOLD))
                "i" -> listOf(StyleSpan(Typeface.ITALIC))
                "s" -> listOf(StrikethroughSpan())
                "c" -> listOf(TypefaceSpan("monospace"), BackgroundColorSpan(col(R.color.line)), RelativeSizeSpan(.92f))
                "q" -> listOf(ForegroundColorSpan(col(R.color.muted)))
                "a" -> if (live) listOf(ForegroundColorSpan(col(R.color.accent))) else listOf(Link(p.optString(3)))
                "sub" -> listOf(Script(.3f))
                "sup" -> listOf(Script(-.32f))
                "m" -> listOf(Formula(p.optString(4), p.optInt(3) == 1, room))
                // 老師正在講的這句（#762）：強調色字＋淡底，同影音逐字稿正在念的那句
                "said" -> if (said) listOf(Said(col(R.color.accent))) else emptyList()
                "h1" -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.3f))
                "h2" -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.2f))
                else -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.07f)) // h3 以下
            }
            on.forEach { s.setSpan(it, p.getInt(0), p.getInt(1), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) }
        }
        return s
    }

    /** 正在念的字：強調色＋淡底 */
    private class Said(private val c: Int) : CharacterStyle(), UpdateAppearance {
        val wash get() = (c and 0xffffff) or 0x2e000000
        override fun updateDrawState(p: TextPaint) { p.color = c; p.bgColor = wash }
    }

    companion object {
        /** 放進窄的地方（表格的一格）：知道多寬以後，太寬的公式縮到放得下 */
        fun fit(v: TextView) = v.addOnLayoutChangeListener { _, l, _, r, _, _, _, _, _ ->
            val w = r - l - v.paddingLeft - v.paddingRight
            val s = v.text as? Spanned ?: return@addOnLayoutChangeListener
            val on = s.getSpans(0, s.length, Formula::class.java).filter { it.room != w }
            if (w <= 0 || on.isEmpty()) return@addOnLayoutChangeListener
            on.forEach { it.room = w }
            v.post { v.text = v.text }
        }
    }

    /** 一條數學公式：底下的字還是 `$原文$`（複製、唸給螢幕報讀用），畫面上換成排好的圖、對齊基線。排不出來就照原文寫 */
    internal class Formula(private val tex: String, private val own: Boolean, internal var room: Int) : ReplacementSpan() {
        private class Pic(val map: Bitmap, val down: Int)

        private fun pic(p: Paint): Pic? {
            val key = "$own ${p.textSize} ${p.color} $tex"
            kept.get(key)?.let { return it as? Pic }
            val got = NativeNook.formulaPng(tex, own, p.textSize, p.color)?.let { b ->
                BitmapFactory.decodeByteArray(b, 4, b.size - 4)?.let { Pic(it, java.nio.ByteBuffer.wrap(b).int) }
            }
            kept.put(key, got ?: NONE)
            return got
        }

        private fun scale(m: Pic) = if (m.map.width > room) room.toFloat() / m.map.width else 1f

        override fun getSize(p: Paint, s: CharSequence, from: Int, to: Int, fm: Paint.FontMetricsInt?): Int {
            val m = pic(p) ?: return p.measureText(s, from, to).toInt()
            val k = scale(m)
            if (fm != null) {
                p.getFontMetricsInt(fm)
                val down = kotlin.math.ceil(m.down * k).toInt()
                val up = kotlin.math.ceil(m.map.height * k).toInt() - down
                fm.ascent = minOf(fm.ascent, -up); fm.top = minOf(fm.top, -up)
                fm.descent = maxOf(fm.descent, down); fm.bottom = maxOf(fm.bottom, down)
            }
            return kotlin.math.ceil(m.map.width * k).toInt()
        }

        override fun draw(c: Canvas, s: CharSequence, from: Int, to: Int, x: Float, top: Int, y: Int, bottom: Int, p: Paint) {
            val m = pic(p) ?: return c.drawText(s, from, to, x, y.toFloat(), p)
            val k = scale(m)
            val low = y + m.down * k
            val at = RectF(x, low - m.map.height * k, x + m.map.width * k, low)
            // 正在念的那句：字有淡底，公式也要有
            (s as? Spanned)?.getSpans(from, to, Said::class.java)?.firstOrNull()?.let { c.drawRect(at, Paint().apply { color = it.wash }) }
            c.drawBitmap(m.map, null as Rect?, at, Paint(Paint.FILTER_BITMAP_FLAG or Paint.ANTI_ALIAS_FLAG))
        }

        private companion object {
            val NONE = Any()
            /** 排過的留著：邊寫邊出時每次只多排新的那條 */
            val kept = LruCache<String, Any>(200)
        }
    }

    /** 上下標：縮成 .68、移本文字級的幾成（同 nook_core::lesson 的 SCRIPT_SCALE、SUB_DROP、SUP_RISE） */
    private class Script(private val down: Float) : MetricAffectingSpan() {
        val low get() = down > 0
        override fun updateMeasureState(p: TextPaint) { p.baselineShift += (p.textSize * down).toInt(); p.textSize *= .68f }
        override fun updateDrawState(p: TextPaint) = updateMeasureState(p)
    }

    /** wiki: 開那一頁，book:／media:／chip: 回那頁、那秒、那行，出處裡的 https 交給瀏覽器，其他不理（同桌面 natasha_link） */
    private inner class Link(private val url: String) : ClickableSpan() {
        override fun onClick(v: View) { if (!act.openSpot(url)) act.openLink(url) }
    }

    private fun table(rows: JSONArray) = TableLayout(act).apply {
        showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
        dividerDrawable = GradientDrawable().apply { setSize(0, dp(1)); setColor(col(R.color.line)) }
        for (i in 0 until rows.length()) {
            val r = rows.getJSONArray(i)
            addView(TableRow(act).apply {
                for (k in 0 until r.length()) addView(line(r.getJSONObject(k), 14f).apply {
                    setPadding(dp(10), dp(6), dp(10), dp(6)); maxWidth = dp(220); lines += this
                    if (i == 0) setTypeface(null, Typeface.BOLD)
                    also(this)
                })
            })
        }
    }
}
