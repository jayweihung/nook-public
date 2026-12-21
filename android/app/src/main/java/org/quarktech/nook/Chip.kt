package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Typeface
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextUtils
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.CheckBox
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 晶片頁（#757，同電腦版 chip.rs）：範例清單 → 打開看波形或原始碼。範例、波形、原始碼上色都在 nook-jni chip.rs，
 * 波形在 Rust 畫成 PNG，這裡只放圖、把手勢換成 dp 傳回去：捏合縮放、左右拖平移、上下拖捲列、點名字欄選列、點波形放游標。
 * 窄螢幕（外螢幕、一般手機）訊號清單收進「訊號」對話框；寬的（內螢幕、平板）放左邊一欄。
 */
internal class Chip(private val act: NookActivity) {
    /** 下載、開檔照順序跑；畫波形另一條（畫的時候拖動照樣收） */
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-chip") }
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-chip-draw") }
    private var examples: JSONArray? = null
    private var note: String? = null
    /** chipView／chipDo 回的；kind 是 none 就是看清單 */
    private var doc: JSONObject? = null
    private var busy: String? = null
    /** 原始碼要亮、捲到的那行（從 1 起），0 是沒有 */
    private var goto = 0
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    private var wave: WaveImg? = null
    /** 原始碼那塊字（seenLines 量看到哪） */
    private var code: TextView? = null
    private var info: LinearLayout? = null
    private var side: LinearLayout? = null
    /** 畫的時候又動了：畫完再畫一次 */
    private var drawing = false
    private var again = false

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)

    val shown get() = doc?.optString("kind")?.let { it != "none" } == true

    fun reset() {
        epoch++; examples = null; note = null; doc = null; busy = null; wave = null; code = null
    }

    fun back() = got(NativeNook.chipDo("close", 0.0, 0.0))

    fun page(): View = if (shown) docView() else list()

    // ---- 範例清單 ----

    private fun load() {
        if (!act.signedIn) return
        val e = epoch
        note = null; busy = "讀取中…"
        net.execute {
            val j = JSONObject(NativeNook.chipExamples())
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                busy = null
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("error")) note = "讀不到範例：" + j.optString("error") else examples = j.optJSONArray("examples")
                if (act.tab == TAB) act.render()
            }
        }
    }

    private fun list(): View {
        if (examples == null && note == null && busy == null) load()
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(24)) }
        val head = act.topBar(act.title("晶片"), act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { examples = null; note = null; load(); act.render() })
        box.addView(text("先從範例開始：每個範例分五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖，點了下載到這支手機再打開。", 14f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(8)) })
        when {
            busy != null -> box.addView(line(busy!!))
            note != null -> {
                box.addView(line(note!!))
                box.addView(act.button("再試一次", false) { note = null; load(); act.render() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            }
            examples?.length() == 0 -> box.addView(act.blank(R.drawable.ic_cpu, "還沒有範例"))
            else -> examples?.let { l ->
                // 依難度分段（入門、基礎、進階），照後端給的順序
                var level: String? = null
                for (i in 0 until l.length()) {
                    val x = l.getJSONObject(i)
                    val lv = x.optString("level")
                    if (lv != level) { level = lv; if (lv.isNotEmpty()) box.addView(act.heading(lv)) }
                    box.addView(card(i, x), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), dp(4)) })
                }
            }
        }
        return act.keepPage("晶片", head, act.narrow(box, 760))
    }

    /** JSON 的字串欄位；null 或空的是 null（org.json 的 optString 會把 null 寫成 "null"） */
    private fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }

    private fun line(s: String) = text(s, 14f, col(R.color.muted)).apply { setPadding(dp(16), dp(8), dp(16), dp(8)) }

    private fun card(i: Int, x: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.ripple(14, act.round(14, act.tone("card")))
        setPadding(dp(16), dp(12), dp(16), dp(12))
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text(x.optString("title"), 16f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(text(KIND[x.optString("kind")] ?: "", 12f, col(R.color.accent)))
        })
        str(x, "story")?.let { addView(text(it, 14f, col(R.color.muted)).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) }) }
        // 固定五步：點了直接開那一步，缺的說原因
        x.optJSONArray("steps")?.let { addView(steps(i, it, null, 0)) }
        contentDescription = x.optString("title")
        setOnClickListener { open(i, -1) }
    }

    /** 五步一排：有檔的點了開（cur 是現在開的檔索引，null 是在清單上），缺的灰掉、點了說原因 */
    private fun steps(i: Int, st: JSONArray, cur: Int?, x0: Int) = act.sideRow((0 until st.length()).map { k ->
        val s = st.getJSONObject(k)
        val f = s.optInt("file", -1)
        val label = "${k + 1} ${s.optString("label")}"
        if (f >= 0) act.chip(label, f == cur) { if (f != cur) open(i, f) }
        else act.chip(label, false) { act.toast(s.optString("label") + "：" + s.optString("why")) }.apply {
            alpha = 0.45f; contentDescription = label + "，" + s.optString("why")
        }
    }, x0)

    private fun open(i: Int, file: Int) = open(0) { NativeNook.chipOpen(i, file) }

    /** 從 Natasha 的連結來：哪個設計的哪個檔、亮第幾行（0 是沒說） */
    fun openAt(design: String, file: String, line: Int) = open(line) { NativeNook.chipOpenAt(design, file) }

    private fun open(line: Int, what: () -> String) {
        val e = epoch
        busy = OPEN_NOTE; act.render()
        net.execute {
            val j = JSONObject(what())
            act.ui.post {
                if (e != epoch || act.isDestroyed || j.optBoolean("stale")) return@post
                busy = null
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("error")) { act.toast("打不開：" + j.optString("error")); act.render(); return@post }
                doc = j
                goto = line
                act.render()
                act.syncBack()
            }
        }
    }

    /** 收到 chipDo／chipView 回的：關掉了回清單，換了檔重排，波形只重畫 */
    private fun got(s: String) {
        val j = JSONObject(s)
        val was = doc?.optString("kind")
        doc = j
        str(j, "note")?.let(act::toast)
        // 勾選框自己已經變了，清單不用重排
        if (j.optString("kind") == "wave" && was == "wave" && wave != null) { fillInfo(); redraw() }
        else { act.render(); act.syncBack() }
    }

    // ---- 開著的檔 ----

    private fun docView(): View {
        val d = doc!!
        val root = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        root.addView(act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, "回範例", col(R.color.fg)) { back() },
            act.title(str(d, "title") ?: d.optString("file"), true),
        ))
        // 範例的五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖：點了換那一步的檔
        val ex = d.optInt("example", -1)
        val fs = d.optJSONArray("files")
        if (ex >= 0) d.optJSONArray("steps")?.let { st ->
            val cur = (0 until (fs?.length() ?: 0)).firstOrNull { fs!!.getJSONObject(it).optString("name") == d.optString("file") } ?: -1
            root.addView(steps(ex, st, cur, 8))
        }
        str(d, "look_at")?.let { s ->
            root.addView(text("看哪裡：$s", 13f, col(R.color.muted)).apply {
                maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(16), dp(2), dp(16), dp(6))
                setOnClickListener { maxLines = if (maxLines == 2) 40 else 2 } // 點一下看全文
            })
        }
        busy?.let { root.addView(line(it)) }
        val body: View = when (d.optString("kind")) {
            "wave" -> waveView()
            "src" -> srcView(d.optJSONArray("lines") ?: JSONArray())
            else -> act.blank(R.drawable.ic_cpu, str(d, "later") ?: "這個檔這版還不能看")
        }
        root.addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return root
    }

    private fun wideNow() = act.wide

    private fun waveView(): View {
        val bar = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(8), 0) }
        info = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(8), 0, dp(8), 0) }
        bar.addView(info, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        bar.addView(act.iconButton(R.drawable.ic_chevron_left, "上一個變化") { got(NativeNook.chipDo("edge", 0.0, 0.0)) })
        bar.addView(act.iconButton(R.drawable.ic_chevron_right, "下一個變化") { got(NativeNook.chipDo("edge", 1.0, 0.0)) })
        bar.addView(act.soft("全部") { got(NativeNook.chipDo("full", 0.0, 0.0)) })
        if (!wideNow()) bar.addView(act.soft("訊號") { pickDialog() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(4) })
        fillInfo()
        val img = WaveImg().also { wave = it }
        val body = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        body.addView(bar)
        if (wideNow()) {
            // 內螢幕、平板：左邊一欄勾訊號
            val list = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(8), 0, dp(8), dp(16)) }
            side = list
            fillSide()
            body.addView(LinearLayout(act).apply {
                addView(ScrollView(act).apply { addView(list) }, LinearLayout.LayoutParams(dp(260), MATCH_PARENT))
                addView(img, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        } else {
            side = null
            body.addView(img, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        body.addView(text("兩指捏合縮放・左右拖移動・上下拖捲列・點名字選列・點波形放游標", 12f, col(R.color.muted)).apply {
            setPadding(dp(16), dp(4), dp(16), dp(4)); maxLines = 2
        })
        return body
    }

    /** 上面那排：時間窗、游標、幾條 */
    private fun fillInfo() {
        val b = info ?: return
        val w = doc?.optJSONObject("wave") ?: return
        b.removeAllViews()
        b.addView(text("${w.optString("from")} – ${w.optString("to")}", 13f, col(R.color.fg)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
        val cur = str(w, "cursor")
        b.addView(text((cur?.let { "游標 $it・" } ?: "") + "${w.optInt("rows")} 條訊號", 12f, col(R.color.muted)).apply { maxLines = 1 })
    }

    /** 訊號清單（模組 → 訊號，勾了就加進波形） */
    private fun signalList(into: LinearLayout) {
        into.removeAllViews()
        val mods = doc?.optJSONObject("wave")?.optJSONArray("modules") ?: return
        for (i in 0 until mods.length()) {
            val m = mods.getJSONObject(i)
            into.addView(text(m.optString("path"), 12f, col(R.color.accent)).apply { setPadding(dp(4), dp(10), dp(4), dp(2)) })
            val sigs = m.optJSONArray("signals") ?: continue
            for (k in 0 until sigs.length()) {
                val s = sigs.getJSONObject(k)
                val w = s.optInt("width")
                into.addView(CheckBox(act).apply {
                    text = s.optString("name") + if (w > 1) " [${w - 1}:0]" else ""
                    setTextColor(col(R.color.fg)); textSize = 14f; minHeight = dp(44)
                    buttonTintList = android.content.res.ColorStateList.valueOf(col(R.color.accent))
                    isChecked = s.optBoolean("on")
                    setOnCheckedChangeListener { _, _ -> got(NativeNook.chipDo("toggle", s.optInt("id").toDouble(), 0.0)) }
                })
            }
        }
    }

    private fun fillSide() { side?.let(::signalList) }

    private fun pickDialog() {
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(8)) }
        signalList(box)
        android.app.AlertDialog.Builder(act).setTitle("勾要看的訊號").setView(ScrollView(act).apply { addView(box) })
            .setPositiveButton("好", null).show()
    }

    /** 原始碼畫面上看得到第幾行到第幾行（從 0 起，不含尾），給 Natasha；開著的不是原始碼是 null */
    fun seenLines(): Pair<Int, Int>? {
        val tv = code?.takeIf { shown && doc?.optString("kind") == "src" } ?: return null
        val l = tv.layout ?: return null
        val sv = tv.parent?.parent as? ScrollView ?: return null
        val top = sv.scrollY - tv.top - tv.paddingTop
        return l.getLineForVertical(top.coerceAtLeast(0)) to l.getLineForVertical((top + sv.height).coerceAtLeast(0)) + 1
    }

    private fun srcView(lines: JSONArray): View {
        val sb = SpannableStringBuilder()
        val tone = mapOf("kw" to col(R.color.accent), "dir" to col(R.color.accent), "cmt" to col(R.color.muted),
            "num" to col(R.color.warn), "str" to col(R.color.warn))
        val width = lines.length().toString().length
        for (i in 0 until lines.length()) {
            val n = sb.length
            sb.append((i + 1).toString().padStart(width)).append("  ")
            sb.setSpan(ForegroundColorSpan(col(R.color.muted) and 0xFFFFFF or 0x80000000.toInt()), n, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            val segs = lines.getJSONArray(i)
            for (k in 0 until segs.length()) {
                val seg = segs.getJSONArray(k)
                val a = sb.length
                sb.append(seg.getString(0))
                val kind = seg.getString(1)
                tone[kind]?.let { sb.setSpan(ForegroundColorSpan(it), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) }
                if (kind == "kw") sb.setSpan(StyleSpan(Typeface.BOLD), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                if (kind == "cmt") sb.setSpan(StyleSpan(Typeface.ITALIC), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            }
            if (i + 1 == goto) sb.setSpan(BackgroundColorSpan((col(R.color.accent) and 0xffffff) or 0x2e000000), n, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            if (i + 1 < lines.length()) sb.append('\n')
        }
        val tv = text("", 13f, col(R.color.fg)).apply {
            typeface = Typeface.MONOSPACE; setText(sb); setTextIsSelectable(true)
            setPadding(dp(12), dp(8), dp(16), dp(24))
        }
        // 長行不折：左右捲（原始碼折行對不齊）
        code = tv
        return ScrollView(act).apply {
            addView(HorizontalScrollView(act).apply { addView(tv) })
            // 不折行，第幾行就是版面的第幾行；捲到畫面上三分之一
            if (goto in 1..lines.length()) post { tv.layout?.let { l -> scrollTo(0, (tv.top + tv.paddingTop + l.getLineTop(goto - 1) - height / 3).coerceAtLeast(0)) } }
        }
    }

    // ---- 波形圖 ----

    private fun redraw() {
        val v = wave ?: return
        if (v.width <= 0 || v.height <= 0) return
        if (drawing) { again = true; return }
        drawing = true; again = false
        val d = act.resources.displayMetrics.density.toDouble()
        val (w, h, e) = Triple(v.width / d, v.height / d, epoch)
        draw.execute {
            val png = NativeNook.chipWave(w, h, d)
            val bmp: Bitmap? = png?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            act.ui.post {
                drawing = false
                if (e != epoch || act.isDestroyed) return@post
                if (bmp != null && wave === v) v.setImageBitmap(bmp)
                // 畫的時候游標、時間窗動了（拖、捏）：上面那排跟著換
                if (wave === v) fillInfo()
                if (again) redraw()
            }
        }
    }

    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class WaveImg : ImageView(act) {
        private val d get() = act.resources.displayMetrics.density.toDouble()
        /** 上下拖還沒滿一列的那段（dp） */
        private var rowAcc = 0.0
        private val scale = ScaleGestureDetector(act, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(g: ScaleGestureDetector): Boolean {
                got(NativeNook.chipDo("zoom", g.focusX / d, g.scaleFactor.toDouble()))
                return true
            }
        })
        private val gest = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true
            override fun onSingleTapUp(e: MotionEvent): Boolean {
                got(NativeNook.chipDo("tap", e.x / d, e.y / d)); return true
            }
            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
                if (scale.isInProgress) return true
                if (kotlin.math.abs(dx) >= kotlin.math.abs(dy)) {
                    // 手指往右（dx<0）＝往前看
                    got(NativeNook.chipDo("pan", -dx / d, 0.0))
                } else {
                    rowAcc += dy / d
                    val rows = (rowAcc / ROW_DP).toInt()
                    if (rows != 0) { rowAcc -= rows * ROW_DP; got(NativeNook.chipDo("scroll", rows.toDouble(), 0.0)) }
                }
                return true
            }
        })

        init {
            scaleType = ScaleType.FIT_XY
            setBackgroundColor(BG)
            contentDescription = "波形"
            setOnTouchListener { v, e ->
                // 在波形上拖動時，外層不要搶走（橫向捲動、返回手勢以外）
                v.parent?.requestDisallowInterceptTouchEvent(true)
                scale.onTouchEvent(e); gest.onTouchEvent(e); true
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w > 0 && h > 0) post { redraw() }
        }
    }

    companion object {
        /** NookActivity.TABS 裡的號碼 */
        const val TAB = 7
        const val OPEN_NOTE = "下載、打開中…"
        /** nook-draw wave.rs 的 ROW_H（一列多高，dp） */
        const val ROW_DP = 28.0
        /** nook-draw chip_theme 的底色（還沒畫好時先塗這個，不閃白） */
        const val BG = 0xFF14171C.toInt()
        val KIND = mapOf("wave" to "波形", "src" to "原始碼", "gds" to "版圖", "sch" to "電路圖")
    }
}
