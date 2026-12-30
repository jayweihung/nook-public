package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.ImageView.ScaleType
import android.widget.LinearLayout
import java.util.concurrent.Executors
import org.json.JSONArray
import org.json.JSONObject

/**
 * 影音頁的「統計」（同電腦版 stats.rs）：近 30 天每天聽看多久、這一年的年曆格，點一天看那天多久。
 * 日期和時間的字都在 nook-jni media.rs（規則 nook_core::media），這裡只畫、記選了哪天。
 */
internal class MediaStats(private val act: NookActivity) {
    /** mediaDaily 回的；null 是還沒拿 */
    private var doc: JSONObject? = null
    /** 選的那天（YYYY-MM-DD）；null 是今天 */
    private var picked: String? = null
    private var busy = false
    private var note: String? = null
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    /** 拿一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    private var asks = 0
    /** 年曆橫著捲到哪（像素）：點一天重畫後停在原地；null 是最右邊 */
    private var yearAt: Int? = null
    /** 上次畫的長條、年曆和它用的內容：整頁重建（播放中、切回來）內容沒變就不重畫 */
    private val drawn = arrayOfNulls<Pair<String, Bitmap>>(2)
    /** 畫圖的執行緒：一次畫兩張要一兩百毫秒，在 UI 執行緒畫點一天會頓一下 */
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-stats-draw") }

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)

    fun reset() { epoch++; doc = null; picked = null; busy = false; note = null; yearAt = null; drawn.fill(null) }

    fun destroy() { draw.shutdownNow() }

    /** 切到這頁、按重新整理：每次重拿（剛聽的也算進來），舊的先留著看 */
    fun load(again: Boolean = false) {
        if ((busy && !again) || !act.signedIn) return
        val (e, n) = epoch to ++asks
        busy = true; note = null; act.wait("stats")
        act.render()
        act.load.execute {
            val j = JSONObject(NativeNook.mediaDaily())
            act.ui.post {
                if (e != epoch || n != asks || act.isDestroyed) return@post
                busy = false
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("days")) doc = j else note = "拿不到統計：" + j.optString("error")
                act.render()
            }
        }
    }

    /** 點了一天；再點一次回今天 */
    private fun pick(day: String) { picked = if (picked == day) null else day; act.render() }

    /** 上面那行是第幾天：選的那天，沒選是今天 */
    private fun at(days: JSONArray) = (0 until days.length()).firstOrNull { days.getJSONObject(it).optString("day") == picked } ?: (days.length() - 1)

    /** 給 Natasha 看的（同電腦版 stats_seen）：圖上沒有字，近 30 天有聽的那幾天要另外給 */
    fun seen() = JSONArray().put("統計").apply {
        val d = doc ?: return@apply
        d.optJSONArray("days")?.let { days -> days.optJSONObject(at(days))?.let { put("${it.optString("label")}：${it.optString("time")}") } }
        d.optJSONArray("seen")?.let { for (i in 0 until it.length()) put(it.optString(i)) }
    }

    /** top 是影音的標題列和分頁，跟著一起捲 */
    fun view(top: LinearLayout): View {
        (note ?: if (busy) "載入中…" else null)?.let { top.addView(act.say("stats", it, quiet = doc != null) { load(true) }) }
        val days = doc?.optJSONArray("days") ?: return act.scrollPage(top)
        val at = at(days)
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(32)) }
        days.optJSONObject(at)?.let { d ->
            box.addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(8), dp(16), 0)
                addView(act.text(d.optString("label"), 15f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.text(d.optString("time"), 20f, col(R.color.fg), true))
            })
        }
        box.addView(act.heading("近 30 天"))
        val json = days.toString()
        box.addView(Chart(json, false), LinearLayout.LayoutParams(MATCH_PARENT, dp(160)).apply { setMargins(dp(16), dp(4), dp(16), 0) })
        box.addView(act.heading("這一年"))
        // 一年 53 週、一週 20 dp：比手機寬，橫著捲，打開停在最右邊（今天）
        box.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(Chart(json, true), FrameLayout.LayoutParams(dp(YEAR_W), dp(YEAR_H)))
            post { scrollTo(yearAt ?: dp(YEAR_W), 0); setOnScrollChangeListener { _, x, _, _, _ -> yearAt = x } }
        }, LinearLayout.LayoutParams(MATCH_PARENT, dp(YEAR_H)).apply { setMargins(dp(16), dp(4), dp(16), 0) })
        box.addView(act.text(doc!!.optString("since"), 13f, col(R.color.muted)).apply { setPadding(dp(16), dp(12), dp(16), 0) })
        return act.keepPage("media-stats", top, act.narrow(box, 720))
    }

    /** 一張圖（nook-draw 在 Rust 畫成 PNG）；量到大小才畫，點一下換那天 */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class Chart(private val days: String, private val year: Boolean) : ImageView(act) {
        private val d get() = resources.displayMetrics.density.toDouble()
        private val tap = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true
            override fun onSingleTapUp(e: MotionEvent): Boolean {
                val day = NativeNook.statsHit(days, year, wide(width), tall(height), e.x / d, e.y / d)
                if (day.isNotEmpty()) pick(day)
                return true
            }
        })

        /** 幾 dp：年曆是定好的大小，用像素換回來會差一點、少一週 */
        private fun wide(px: Int) = if (year) YEAR_W.toDouble() else px / d
        private fun tall(px: Int) = if (year) YEAR_H.toDouble() else px / d

        init {
            scaleType = ScaleType.FIT_XY
            contentDescription = if (year) "這一年每天聽看多久" else "近 30 天每天聽看多久"
            setOnTouchListener { _, e -> tap.onTouchEvent(e) }
        }

        /** HorizontalScrollView 量孩子不看 LayoutParams 的寬：年曆自己報 */
        override fun onMeasure(w: Int, h: Int) =
            if (year) setMeasuredDimension(dp(YEAR_W), dp(YEAR_H)) else super.onMeasure(w, h)

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            if (w <= 0 || h <= 0) return
            val on = picked ?: ""
            val colors = intArrayOf(col(R.color.bg), col(R.color.fg), col(R.color.muted), col(R.color.line), col(R.color.accent))
            val kind = if (year) 1 else 0
            val size = "$w $h "
            val key = "$size$on ${colors.contentToString()} $days"
            // 同樣大小的舊圖先放著，畫好再換：點一天整頁重建，不放會閃一下空白
            val old = drawn[kind]?.takeIf { it.first.startsWith(size) }
            setImageBitmap(old?.second)
            if (old?.first == key) return
            val e = epoch
            val k = d; val dw = wide(w); val dh = tall(h)
            draw.execute {
                if (!isAttachedToWindow) return@execute // 又重建了：新的那張自己會畫
                val bmp = NativeNook.statsPng(days, year, dw, dh, k, on, colors)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) } ?: return@execute
                act.ui.post { if (e == epoch) { drawn[kind] = key to bmp; if (width == w && height == h) setImageBitmap(bmp) } }
            }
        }
    }

    private companion object {
        /** 年曆 53 週、一週 20 dp，右邊多 10 dp 標星期幾 */
        const val YEAR_W = 1070
        const val YEAR_H = 154
    }
}
