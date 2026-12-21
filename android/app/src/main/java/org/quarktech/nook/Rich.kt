package org.quarktech.nook

import android.graphics.Typeface
import android.graphics.drawable.GradientDrawable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextPaint
import android.text.method.LinkMovementMethod
import android.text.style.BackgroundColorSpan
import android.text.style.ClickableSpan
import android.text.style.ForegroundColorSpan
import android.text.style.MetricAffectingSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StrikethroughSpan
import android.text.style.StyleSpan
import android.text.style.TypefaceSpan
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.TableLayout
import android.widget.TableRow
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject

/** Natasha、老師的回答：nook-jni 的 rich.rs 切好一塊一塊（字、程式碼、表格），這裡照位置套字型，不經過 HTML */
internal class Rich(private val act: NookActivity, /** 老師的回答：只開 App 裡的連結，不帶到外面（同網頁） */ private val inApp: Boolean = false) {
    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)

    /** 一塊一個 View，上下排 */
    fun fill(box: LinearLayout, md: String, c: Int = col(R.color.fg)) {
        val b = JSONObject(NativeNook.natashaRich(md)).optJSONArray("blocks") ?: JSONArray()
        for (i in 0 until b.length()) {
            val x = b.getJSONObject(i)
            val v = when {
                x.has("code") -> wide(plain(x.getString("code"), 13f).apply { typeface = Typeface.MONOSPACE; setPadding(dp(10), dp(8), dp(10), dp(8)) })
                x.has("table") -> wide(table(x.getJSONArray("table")))
                else -> line(x, 15f, c).apply { maxWidth = dp(492) }
            }
            box.addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { if (i > 0) topMargin = dp(8) })
        }
    }

    /** 太寬的程式碼、表格自己左右捲，不折行 */
    private fun wide(v: View) = HorizontalScrollView(act).apply {
        setPadding(dp(1), 0, dp(1), 0) // 捲到邊的字不蓋住框線
        background = GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setColor(col(R.color.bg)) }
        addView(v)
    }

    private fun plain(s: CharSequence, size: Float, c: Int = col(R.color.fg)): TextView = act.text("", size, c).apply { text = s; setTextIsSelectable(true) }

    /** 一塊字（rich.rs 的 {"text","spans"}）；上課的黑板字也用這個 */
    fun line(x: JSONObject, size: Float, c: Int = col(R.color.fg)): TextView {
        val spans = x.optJSONArray("spans") ?: JSONArray()
        var link = false
        var low = false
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
                "a" -> { link = true; listOf(Link(p.optString(3))) }
                "sub" -> { low = true; listOf(Script(.3f)) }
                "sup" -> listOf(Script(-.32f))
                // 老師正在講的這句（#762）：強調色字＋淡底，同影音逐字稿正在念的那句
                "said" -> col(R.color.accent).let { a -> listOf(ForegroundColorSpan(a), BackgroundColorSpan((a and 0xffffff) or 0x2e000000)) }
                "h1" -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.3f))
                "h2" -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.2f))
                else -> listOf(StyleSpan(Typeface.BOLD), RelativeSizeSpan(1.07f)) // h3 以下
            }
            on.forEach { s.setSpan(it, p.getInt(0), p.getInt(1), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) }
        }
        return plain(s, size, c).apply { if (low) setPadding(0, 0, 0, dp(5)) /* 最後一行的下標不被切掉 */; if (link) { movementMethod = LinkMovementMethod.getInstance(); setLinkTextColor(col(R.color.accent)) } }
    }

    /** 上下標：縮成 .68、移本文字級的幾成（同 nook_core::lesson 的 SCRIPT_SCALE、SUB_DROP、SUP_RISE） */
    private class Script(private val down: Float) : MetricAffectingSpan() {
        override fun updateMeasureState(p: TextPaint) { p.baselineShift += (p.textSize * down).toInt(); p.textSize *= .68f }
        override fun updateDrawState(p: TextPaint) = updateMeasureState(p)
    }

    /** wiki: 開那一頁，book:／media:／chip: 回那頁、那秒、那行，https 交給瀏覽器，其他不理（同桌面 natasha_link） */
    private inner class Link(private val url: String) : ClickableSpan() {
        override fun onClick(v: View) { if (!act.openSpot(url) && !inApp) act.openLink(url) }
    }

    private fun table(rows: JSONArray) = TableLayout(act).apply {
        showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE
        dividerDrawable = GradientDrawable().apply { setSize(0, dp(1)); setColor(col(R.color.line)) }
        for (i in 0 until rows.length()) {
            val r = rows.getJSONArray(i)
            addView(TableRow(act).apply {
                for (k in 0 until r.length()) addView(line(r.getJSONObject(k), 14f).apply {
                    setPadding(dp(10), dp(6), dp(10), dp(6)); maxWidth = dp(220)
                    if (i == 0) setTypeface(null, Typeface.BOLD)
                })
            })
        }
    }
}
