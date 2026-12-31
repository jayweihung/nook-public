package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.drawable.GradientDrawable
import android.os.Handler
import android.os.Looper
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 實驗桌（#1452，同電腦版 chip/lab.rs）：麵包板上放零件、接線、撥開關，看電流和電壓。
 * 桌上的事、圖、字都在 Rust（nook-jni lab.rs），算在後端；這裡只把手指交過去、停手一下就送去算。
 * 動桌子時只換變的那幾塊，不重排整頁（滑桿正在拖）。
 */
internal class Lab(private val act: NookActivity, private val redraw: () -> Unit) {
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-lab-draw") }
    private val math = LlmMath(act)
    private val rest = Handler(Looper.getMainLooper())
    private var j = JSONObject()
    private var asked = false
    private var epoch = 0
    /** 送去算第幾次；晚回來的舊的不管 */
    private var runs = 0
    private var sending = false
    private var last: Bitmap? = null
    /** 圖橫著捲到哪：整頁重建時接回去 */
    private var scrolled = 0
    /** 選著的零件的立體圖：畫在哪、是哪個零件、什麼樣子；樣子變了換一個，角度留著 */
    private var partView: SpinView? = null
    private var part: Spin? = null
    private var partOf = "" to ""
    @Volatile private var partNo = 0
    /** 開著的那頁：收新樣子的 */
    private var fill: (() -> Unit)? = null

    val shown get() = j.optBoolean("on")
    /** 從哪一課來的；自己的桌子是 null */
    private val course get() = j.optJSONObject("course")

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })

    fun reset() { epoch++; runs++; j = JSONObject(); asked = false; sending = false; last = null; scrolled = 0; fill = null; dropPart(); rest.removeCallbacksAndMessages(null) }

    /** 全圖底下的入口；後端還沒有實驗桌就不出現 */
    fun door(): View? {
        if (!asked && act.signedIn) load()
        if (!act.signedIn || j.optString("at") in listOf("", "gone")) return null
        return LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(8), 0, 0)
            addView(act.soft("實驗桌") { open() })
            addView(act.text("自己放零件、接線，看電流和電壓", 14f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(12) })
        }
    }

    private fun load() {
        asked = true; act.wait(KEY)
        val e = epoch
        if (shown) { j.put("at", "wait"); redraw() }
        act.load.execute {
            val r = JSONObject(NativeNook.labLoad())
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (r.has("error") && !r.has("at")) { asked = false; return@post }
                j = r; redraw()
                if (shown) run(0)
            }
        }
    }

    fun open() {
        if (!asked && act.signedIn) load()
        j = JSONObject(NativeNook.labDo("open", "", 0.0, 0.0, 0.0))
        act.render(); act.syncBack(); run(0)
    }

    /** 課頁按「打開實驗桌」：開著的那課擺好的桌子，他自己的收著 */
    fun lesson() {
        if (!asked && act.signedIn) load()
        j = JSONObject(NativeNook.labDo("lesson", "", 0.0, 0.0, 0.0)); last = null; scrolled = 0
        act.goTab(Chip.TAB); act.syncBack(); run(0)
    }

    /** 選著東西、手上拿著零件：先放下；都沒有才離開 */
    fun back() {
        val from = course
        j = JSONObject(NativeNook.labDo("back", "", 0.0, 0.0, 0.0))
        if (shown) fill?.invoke() else left(from)
    }

    /** 收新樣子；接法、旋鈕變了才送去算 */
    private fun got(r: JSONObject) {
        val was = j.optJSONObject("desk")?.optLong("rev")
        j = r
        if (r.optJSONObject("desk")?.optLong("rev") != was) run(REST_MS)
        fill?.invoke()
    }

    private fun go(what: String, key: String = "", w: Double = 0.0, x: Double = 0.0, y: Double = 0.0) = got(JSONObject(NativeNook.labDo(what, key, w, x, y)))

    private fun run(wait: Long) {
        if (j.optJSONObject("desk") == null) return
        val (e, n) = epoch to ++runs
        sending = true
        rest.removeCallbacksAndMessages(null)
        rest.postDelayed({
            act.load.execute {
                val r = JSONObject(NativeNook.labRun())
                act.ui.post {
                    if (e != epoch || n != runs || act.isDestroyed) return@post
                    if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                    if (r.optBoolean("busy")) return@post run(BUSY_MS)
                    sending = false
                    if (r.has("at")) j = r
                    fill?.invoke()
                }
            }
        }, wait)
        fill?.invoke()
    }

    fun page(): View {
        val undo = act.button("復原", false) { go("undo") }
        val clear = act.button("清空", false) { go("clear") }
        val restart = act.button("從頭", false) { go("again") }.apply { contentDescription = "回到這課的起點"; if (course == null) visibility = View.GONE }
        val bar = act.topBar(act.iconButton(R.drawable.ic_chevron_left, "返回", col(R.color.fg)) { leave() }, act.title(course?.optString("title") ?: "實驗桌", true), undo, restart, clear)
        if (j.optJSONObject("desk") == null) {
            undo.visibility = View.GONE; clear.visibility = View.GONE; restart.visibility = View.GONE; fill = null
            if (course?.optBoolean("bad") == true) return act.keepPage(KEY, bar, act.text(BAD, 15f, act.tone("warn")).apply { setPadding(dp(16), dp(16), dp(16), 0) })
            val s = if (j.optString("at") == "gone") "後端還沒有實驗桌" else if (j.optString("at") == "fail") "無法載入零件表：" + j.optString("error") else "載入中…"
            return act.keepPage(KEY, bar, act.say(KEY, s) { load() })
        }
        val hint = act.text("", 15f, col(R.color.fg))
        val busy = act.text("算…", 14f, col(R.color.muted)).apply { gravity = Gravity.END }
        val again = act.button("再試一次", false) { run(0) }
        val say = LinearLayout(act).apply {
            // 兩行高先留著：提示長短變了，底下的桌子不跳
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48); setPadding(dp(16), 0, dp(16), dp(4))
            addView(hint, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(again)
            addView(busy, LinearLayout.LayoutParams(dp(36), WRAP_CONTENT))
        }
        val goals = stack().apply { setPadding(dp(16), 0, dp(16), dp(4)) }
        var ticks = ""
        val tray = LlmMap.Wrap(act, dp(2)).apply { setPadding(dp(12), 0, dp(12), 0) }
        val pic = Picture(MIN_W, true, NativeNook::labPng)
        // 示波器的大波形圖：貼著旋鈕，撥的時候看得到它變
        val wave = Picture(0, false, NativeNook::labScopePng).apply { visibility = View.GONE }
        val desk = HorizontalScrollView(act).apply {
            isFillViewport = true; setBackgroundColor(Chip.BG)
            addView(pic)
            post { scrollTo(scrolled, 0); setOnScrollChangeListener { _, x, _, _, _ -> scrolled = x } }
        }
        val info = stack().apply { setPadding(dp(16), dp(12), dp(16), dp(24)) }
        // 一欄時旋鈕在很下面，看不到上面打勾：剛做到的和現在這件在旋鈕旁邊再寫一次
        val near = stack().apply { setPadding(dp(16), dp(8), dp(16), 0) }
        val two = act.roomW >= 840
        var held: String? = null
        var shape = ""
        var put: (JSONObject) -> Unit = {}
        fill = {
            j.optJSONObject("desk")?.let { d ->
                hint.text = brief(d).takeIf { !two } ?: d.optString("hint"); hint.setTextColor(if (d.optBoolean("warn")) act.tone("warn") else col(R.color.fg))
                again.visibility = if (d.optBoolean("retry") && !sending) View.VISIBLE else View.GONE
                busy.visibility = if (sending) View.VISIBLE else View.INVISIBLE
                for ((b, k) in listOf(undo to "undo", clear to "clear")) { b.isEnabled = d.optBoolean(k); b.alpha = if (b.isEnabled) 1f else .38f }
                val all = d.optJSONArray("tasks")
                if (all.toString() != ticks) {
                    ticks = all.toString(); goals.removeAllViews(); tasks(act, goals, all)
                    val n = objs(all).count { it.optBoolean("done") }
                    near.removeAllViews(); tasks(act, near, JSONArray(objs(all).filterIndexed { i, _ -> i == n - 1 || i == n }))
                }
                val kinds = objs(d.optJSONArray("tray"))
                val now = kinds.joinToString("|") { it.optString("kind") + it.optBoolean("held") }
                if (now != held) {
                    held = now; tray.removeAllViews()
                    kinds.forEach { k -> tray.addView(act.chip(k.optString("title"), k.optBoolean("held")) { go("take", k.optString("kind")) }) }
                }
                val i = d.getJSONObject("info")
                val sort = i.optString("id") + objs(i.optJSONArray("knobs")).joinToString { k -> k.optString("key") } + act.str(i, "title")
                if (sort != shape) { shape = sort; info.removeAllViews(); put = info(info, i) }
                put(i)
                pic.contentDescription = "麵包板。" + objs(i.optJSONArray("lines")).joinToString("，") { l -> l.optString("label") + " " + l.optString("value") }
                pic.redraw()
                wave.visibility = if (d.optBoolean("scope")) View.VISIBLE else View.GONE
                if (d.optBoolean("scope")) { wave.contentDescription = "示波器的波形"; wave.redraw() }
            }
        }
        fill?.invoke()
        val body: Array<View> = if (!two) arrayOf(desk, act.narrow(near), act.narrow(wave), act.narrow(info)) else arrayOf(LinearLayout(act).apply {
            addView(desk, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(stack().apply { put(wave); put(info) }, LinearLayout.LayoutParams(dp(320), WRAP_CONTENT))
        })
        return act.keepPage(KEY, bar, goals, say, tray, *body)
    }

    /** 一欄時旋鈕和讀數在桌子底下、要捲才看得到：點了零件先在上面寫一句 */
    private fun brief(d: JSONObject): String? {
        val i = d.getJSONObject("info")
        val rows = objs(i.optJSONArray("lines")).take(2)
        if (i.optJSONArray("knobs")?.length() == 0 || rows.isEmpty() || d.optBoolean("warn")) return null
        return act.str(i, "title") + "：" + rows.joinToString("，") { it.optString("label") + " " + it.optString("value") } + "。往下捲可以調"
    }

    private fun model(id: String, look: String) {
        val v = partView ?: return
        if (partOf == id to look) { if (v.spin !== part) v.spin = part; return }
        val was = part?.takeIf { partOf.first == id }
        partOf = id to look
        if (was == null) part = null
        val (e, side) = epoch to dp(PART)
        val no = NativeNook.partNext().also { partNo = it }
        Deep.DRAW.execute {
            // 旋鈕撥得快：只開最後那個
            if (no != partNo) return@execute
            val ok = NativeNook.partOpen(no, side)
            act.ui.post {
                if (act.isDestroyed || e != epoch || no != partNo) return@post
                part = if (ok) Spin(no, side, NativeNook::partDraw).also { s -> was?.let { s.yaw = it.yaw; s.pitch = it.pitch } } else null
                partView?.let { it.spin = part; it.visibility = if (ok) View.VISIBLE else View.GONE }
            }
        }
    }

    private fun leave() { val from = course; j = JSONObject(NativeNook.labDo("close", "", 0.0, 0.0, 0.0)); left(from) }

    /** 離開了（返回、關掉都走這裡）：Rust 那邊的模型已經放掉，舊的編號畫不出來，再進來要重拿 */
    private fun left(from: JSONObject?) {
        dropPart(); fill = null; last = null
        if (from != null) act.llm.backTo(from.optString("key")) else { act.render(); act.syncBack() }
    }
    private fun dropPart() { part = null; partOf = "" to ""; partView = null }

    /** 桌子底下那塊：選著的零件（旋鈕、讀數、說明、對調、拿掉）或全部的讀數；回的是換新值的 */
    private fun info(box: LinearLayout, i: JSONObject): (JSONObject) -> Unit {
        val name = act.str(i, "title")?.let { act.text(it, 16f, col(R.color.fg), true) }
        val say = act.text("", 14f, col(R.color.muted))
        val solid = i.optJSONObject("part") != null
        partView = if (solid) SpinView(act).apply { background = act.round(ROW_R, NativeNook.propPaper()); contentDescription = "${act.str(i, "title")}的立體圖，拖著可以轉" } else null
        if (solid) box.put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(partView, LinearLayout.LayoutParams(dp(PART), dp(PART)).apply { marginEnd = dp(16) })
            addView(stack().apply { name?.let { put(it) }; put(say, 4) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }) else name?.let { box.put(it) }
        val knobs = objs(i.optJSONArray("knobs")).map { math.knob(it, box, { k, x -> JSONObject(NativeNook.labDo("set", k, 0.0, x, 0.0)) }, ::got) }
        val warns = act.text("", 14f, act.tone("warn")); box.put(warns, 4)
        val lines = stack(); box.put(lines, 4)
        act.str(i, "about")?.let { box.put(act.text(it, 14f, col(R.color.muted)), 8) }
        if (i.optBoolean("remove")) box.put(LinearLayout(act).apply {
            if (i.optBoolean("swap")) addView(act.soft("左右對調") { go("swap") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginEnd = dp(4) })
            addView(act.soft("拿掉") { go("remove") })
        }, 8)
        return { n ->
            n.optJSONObject("part")?.let { p -> say.text = p.optString("say"); model(n.optString("id"), p.optString("look")) }
            objs(n.optJSONArray("knobs")).forEachIndexed { at, k -> knobs.getOrNull(at)?.invoke(k) }
            val w = n.optJSONArray("warns").let { a -> (0 until (a?.length() ?: 0)).joinToString("\n") { a!!.optString(it) } }
            warns.text = w; warns.visibility = if (w.isEmpty()) View.GONE else View.VISIBLE
            math.say(lines, objs(n.optJSONArray("lines")))
        }
    }

    /** 一張圖（整張桌子、示波器的波形）：螢幕窄時桌子至少 [MIN_W] 寬，橫著捲；孔才點得準 */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class Picture(private val min: Int, private val desk: Boolean, private val make: (Double, Double) -> ByteArray?) : ImageView(act) {
        private var busy = false
        private var more = false

        init {
            adjustViewBounds = true; minimumWidth = dp(min); minimumHeight = dp(240)
            if (desk) last?.let { setImageBitmap(it) }
            val d = resources.displayMetrics.density.toDouble()
            val tap = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
                override fun onDown(e: MotionEvent) = true
                override fun onSingleTapUp(e: MotionEvent): Boolean { go("tap", "", width / d, e.x / d, e.y / d); return true }
            })
            if (desk) setOnTouchListener { _, e -> tap.onTouchEvent(e) }
        }

        override fun onMeasure(w: Int, h: Int) {
            val room = MeasureSpec.getSize(w).takeIf { MeasureSpec.getMode(w) != MeasureSpec.UNSPECIFIED } ?: (parent as View).measuredWidth
            super.onMeasure(MeasureSpec.makeMeasureSpec(maxOf(room, dp(min)), MeasureSpec.EXACTLY), h)
        }

        fun redraw() {
            if (width <= 0) return
            if (busy) { more = true; return }
            busy = true; more = false
            val d = resources.displayMetrics.density.toDouble()
            val (w, e) = width / d to epoch
            draw.execute {
                val b = make(w, d)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                act.ui.post {
                    busy = false
                    if (act.isDestroyed || e != epoch) return@post
                    if (b != null) { if (desk) last = b; setImageBitmap(b) }
                    if (more) redraw()
                }
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w != ow) post { redraw() }
        }
    }

    companion object {
        /** 要做到的幾件事，做到的打勾，還沒輪到的字淡一點（課頁和桌子上同一份） */
        fun tasks(act: NookActivity, box: LinearLayout, all: JSONArray?) = (0 until (all?.length() ?: 0)).map { all!!.getJSONObject(it) }.let { list ->
            val now = list.indexOfFirst { !it.optBoolean("done") }
            list.forEachIndexed { n, t ->
                val done = t.optBoolean("done")
                box.addView(LinearLayout(act).apply {
                    setPadding(0, act.dp(4), 0, act.dp(4)); contentDescription = t.optString("say") + if (done) "，做到了" else "，還沒做到"
                    val mark = if (done) act.icon(R.drawable.ic_check, act.col(R.color.ok), 18) else View(act).apply {
                        background = GradientDrawable().apply { cornerRadius = act.dp(4).toFloat(); setStroke(act.dp(1), act.col(R.color.muted)) }
                    }
                    addView(mark, LinearLayout.LayoutParams(act.dp(18), act.dp(18)).apply { topMargin = act.dp(2); marginEnd = act.dp(10) })
                    addView(act.said(t.optString("say"), 15f, act.col(if (now in 0 until n) R.color.muted else R.color.fg)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                })
            }
        }

        /** 同電腦版 chip/lab.rs 的 BAD */
        private const val BAD = "這課的桌子這版 Nook 還擺不出來，更新 Nook 再試"
        private const val KEY = "chip-lab"
        /** 連續撥旋鈕時停手這麼久才送；後端說太多次了隔這麼久再送（同電腦版 chip/lab.rs） */
        private const val REST_MS = 150L
        private const val BUSY_MS = 1500L
        private const val MIN_W = 640
        private const val PART = 136
    }
}
