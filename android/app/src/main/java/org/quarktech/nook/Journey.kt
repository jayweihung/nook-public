package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.text.InputType
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 一顆晶片的旅程（#1148，同電腦版 chip/journey.rs）：晶片清單上面一塊「今天這一站」，點進去一站一頁：這站做什麼、動手玩、
 * 題目、去 Wiki 看，最後找 Natasha 討論。內容、對錯、進度都在 nook-jni journey.rs 和後端，這裡只畫。
 */
internal class Journey(private val act: NookActivity) {
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-journey-draw") }
    /** journeyView 回的；null 是還沒問過，後端沒有這塊是空的 */
    private var j: JSONObject? = null
    private var asked = false
    private var loading = false
    /** 讀不到的原因 */
    private var note: String? = null
    /** 登出一次加一；拿一次、答一次加一：晚回來的那次不管 */
    private var epoch = 0
    private var loads = 0
    private var sends = 0
    /** 正在送的那題；等太久就把同一個答案再送一次 */
    private var sending: String? = null
    private var again: (() -> Unit)? = null
    /** 沒送成的題、填的不是數字：寫在那題底下 */
    private val failed = HashMap<String, String>()
    private val hints = HashSet<String>()
    /** 填數字的框：重排時搬過去，打的字不掉 */
    private val boxes = HashMap<String, EditText>()
    /** 動手的圖：重排時先放上次畫的，不閃 */
    private var last: Pair<String, Bitmap>? = null

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }

    /** 開著十二站那頁 */
    val shown get() = j?.optBoolean("open") == true

    fun reset() {
        epoch++; j = null; asked = false; loading = false; note = null; sending = null; last = null
        failed.clear(); hints.clear(); boxes.clear()
    }

    fun back() { j = JSONObject(NativeNook.journeyDo("close", 0.0, 0.0, 0.0)); act.render(); act.syncBack() }

    private fun drawNow() { if (act.tab == Chip.TAB) act.refresh() }

    /** 連網的那幾個：回來時同一個帳號、還是最後一次才算 */
    private fun ask(mine: () -> Boolean, what: () -> String, then: (JSONObject) -> Unit) {
        val e = epoch
        act.load.execute {
            val r = JSONObject(what())
            act.ui.post {
                if (e != epoch || act.isDestroyed || !mine()) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                then(r)
                drawNow()
            }
        }
    }

    fun load() {
        if (!act.signedIn) return
        asked = true; loading = true; note = null; act.wait("journey")
        val n = ++loads
        ask({ n == loads }, NativeNook::journeyLoad) { r ->
            loading = false
            if (r.has("error")) note = "晶片設計十二站讀不到：" + r.optString("error") else j = r
        }
    }

    /** 開第幾站；後端記下看到這裡，下次從這站接（沒記成不吵） */
    private fun open(at: Int) {
        j = JSONObject(NativeNook.journeyDo("open", at.toDouble(), 0.0, 0.0))
        last = null
        act.scrolledTo.remove(KEY)
        act.render(); act.syncBack()
        ask({ true }, NativeNook::journeyMark) { r -> if (!r.has("error") && shown) j = JSONObject(NativeNook.journeyView()) }
    }

    private fun answer(lab: String, pick: Int, fill: String?) {
        failed.remove(lab); sending = lab; act.wait("journey-lab")
        again = { answer(lab, pick, fill) }
        val n = ++sends
        act.refresh()
        ask({ n == sends }, { NativeNook.journeyAnswer(lab, pick, fill) }) { r ->
            sending = null
            if (r.has("error")) failed[lab] = r.optString("error") else j = JSONObject(NativeNook.journeyView())
        }
    }

    // ---- 晶片清單最上面那塊 ----

    /** 今天接著哪一站；後端還沒有這塊就不出現 */
    fun today(): View? {
        if (!asked) load()
        val t = j?.optJSONObject("today")
        if (t == null) return when {
            note != null -> act.say("journey", note!!) { load(); act.render() }
            // 8 秒內不出聲，清單先看
            loading -> act.say("journey", "讀取中…", true) { load(); act.render() }
            else -> null
        }
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            background = act.round(14, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(8))
            addView(text(t.optString("line"), 12f, col(R.color.muted)))
            addView(text(t.optString("title"), 17f, col(R.color.fg), true).apply { setPadding(0, dp(4), 0, 0) })
            addView(text(t.optString("one"), 14f, col(R.color.fg)).apply { setPadding(0, dp(4), 0, dp(4)) })
            addView(act.button("接著學", true) { open(-1) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), dp(8)) }
        }
    }

    // ---- 一站一頁 ----

    fun page(): View {
        val v = j!!
        val st = v.optJSONObject("st") ?: JSONObject()
        // 放得下就兩欄：左邊講解、右邊動手和題目
        val two = act.roomW >= 760
        fun column() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(32)) }
        val left = column()
        val right = if (two) column() else left
        var body = left
        fun put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = body.addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
        fun head(s: String) = put(text(s, 16f, col(R.color.fg), true), 24)
        fun part(name: String, s: String?, top: Int = 14) {
            if (s == null) return
            put(text(name, 13f, col(R.color.muted)), top)
            put(text(s, 15f, col(R.color.fg)), 2)
        }
        val due = objs(v.optJSONArray("due"))
        if (due.isNotEmpty()) {
            put(text("上次答錯，今天再考", 13f, col(R.color.muted)), 4)
            put(act.sideRow(due.map { d -> act.soft(d.optString("label")) { open(d.optInt("at")) } }, 0, 6))
        }
        put(text(st.optString("title"), 20f, col(R.color.fg), true), 8)
        put(text(st.optString("one"), 15f, col(R.color.fg)), 4)
        part("學完要會", str(st, "goal"))
        part("常聽到、但不對的說法", str(st, "myth"))
        part("先知道", str(st, "note"))
        body = right
        st.optJSONObject("game")?.let { g ->
            head(g.optString("head"))
            put(play(g), 4)
        }
        body = left
        st.optJSONObject("break")?.let { b ->
            head("故意弄壞一次")
            part("做什麼", str(b, "do"), 6); part("會看到", str(b, "see")); part("怎麼修", str(b, "fix"))
        }
        body = right
        val labs = objs(st.optJSONArray("labs"))
        if (labs.isNotEmpty()) head("題目")
        labs.forEach { put(lab(it), 10) }
        body = left
        val read = objs(st.optJSONArray("read"))
        if (read.isNotEmpty()) head("去 Wiki 看")
        read.forEach { r ->
            put(text(r.optString("title"), 15f, col(R.color.accent)).apply {
                gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(8)
                setOnClickListener { act.openWikiTab(r.optString("slug")) }
            })
        }
        part("還沒有的內容", str(st, "missing"), 20)
        body = right
        put(act.button("跟 Natasha 討論今天的", true) { NativeNook.journeyAsk()?.let { act.natGo(); act.natSay(it) } }, 24, WRAP_CONTENT)
        str(v, "next")?.let { n -> put(act.soft(n) { open(v.optInt("at") + 1) }, 6, WRAP_CONTENT) }
        val bar = act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, "回晶片", col(R.color.fg)) { back() },
            act.title("一顆晶片的旅程", true),
            text(v.optString("progress"), 13f, col(R.color.muted)).apply { setPadding(0, 0, dp(8), 0) },
        )
        return act.keepPage(KEY, bar, stations(v), if (!two) act.narrow(left) else LinearLayout(act).apply {
            isBaselineAligned = false; setPadding(dp(8), 0, dp(8), 0)
            addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(right, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
    }

    /** 十二站一排，橫著捲，開著的那站捲到看得到；做完的打勾 */
    private fun stations(v: JSONObject): View {
        val at = v.optInt("at")
        val all = objs(v.optJSONArray("stations")).mapIndexed { i, s ->
            val done = s.optBoolean("done")
            act.chip((if (done) "✓ " else "") + s.optString("label"), i == at) { if (i != at) open(i) }.apply {
                contentDescription = "第 ${s.optString("label")}" + (if (done) "，做完了" else "") + if (i == at) "，開著" else ""
            }
        }
        return act.sideRow(all, 8).apply { all.getOrNull(at)?.let { c -> post { scrollTo(c.left - (width - c.width) / 2, 0) } } }
    }

    /** 一題：選了（填了）就送後端判，對錯和為什麼寫在底下；答錯可以再答 */
    private fun lab(l: JSONObject): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.round(14, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14))
        val id = l.optString("id")
        val told = l.optJSONObject("told")
        val right = told?.optBoolean("ok") == true
        fun put(x: View, top: Int, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
        put(text(l.optString("kind"), 13f, col(R.color.muted)), 0)
        put(text(l.optString("q"), 16f, col(R.color.fg), true), 4)
        val options = objs(l.optJSONArray("options"))
        options.forEachIndexed { i, o ->
            val ok = if (o.isNull("mark")) null else o.optBoolean("mark")
            val edge = ok?.let { col(if (it) R.color.ok else R.color.bad) }
            put(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48); setPadding(dp(14), dp(8), dp(14), dp(8))
                background = act.ripple(10, act.round(10, if (edge != null) (edge and 0xFFFFFF) or 0x26000000 else act.tone("sel")))
                addView(text(('A' + i % 26).toString(), 15f, col(R.color.muted)), LinearLayout.LayoutParams(dp(24), WRAP_CONTENT))
                addView(text(o.optString("text"), 15f, col(if (right && ok == null) R.color.muted else R.color.fg)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (edge != null) addView(act.icon(if (ok == true) R.drawable.ic_check else R.drawable.ic_x, edge, 18))
                contentDescription = o.optString("text") + when (ok) { true -> "，答對了"; false -> "，不對"; null -> "" }
                if (!right && sending == null) setOnClickListener { answer(id, i, null) }
            }, 8)
        }
        if (options.isEmpty()) put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            val b = boxes.getOrPut(id) { number(id) }
            (b.parent as? ViewGroup)?.removeView(b)
            addView(b, LinearLayout.LayoutParams(dp(140), WRAP_CONTENT))
            str(l, "unit")?.let { addView(text(it, 14f, col(R.color.fg)).apply { setPadding(dp(8), 0, 0, 0) }) }
            addView(act.soft("對答案") { fill(id) }.apply { if (sending != null) { isEnabled = false; alpha = .5f } },
                LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
        }, 8)
        val bad = failed[id]
        when {
            sending == id -> put(act.say("journey-lab", "對答案中…") { again?.invoke() }.apply { (this as ViewGroup).getChildAt(0).setPadding(0, 0, 0, 0) }, 10)
            bad != null -> put(text(bad, 14f, col(R.color.warn)), 10)
            told != null -> {
                put(text(told.optString("head"), 14f, col(if (right) R.color.ok else R.color.bad), true), 10)
                str(told, "why")?.let { put(text(it, 15f, col(R.color.fg)), 2) }
            }
        }
        str(l, "hint")?.let { h ->
            if (id in hints) { put(text("提示", 13f, col(R.color.muted)), 10); put(text(h, 15f, col(R.color.fg)), 2) }
            else put(act.button("給我提示", false) { hints += id; act.refresh() }.apply { setPadding(0, 0, dp(14), 0) }, 4, WRAP_CONTENT)
        }
    }

    private fun number(id: String) = EditText(act).apply {
        hint = "填數字"; isSingleLine = true; textSize = 16f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
        inputType = InputType.TYPE_CLASS_NUMBER or InputType.TYPE_NUMBER_FLAG_DECIMAL or InputType.TYPE_NUMBER_FLAG_SIGNED
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setOnEditorActionListener { _, _, _ -> fill(id); true }
    }

    private fun fill(id: String) {
        val b = boxes[id] ?: return
        if (sending != null) return
        b.clearFocus()
        act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(b.windowToken, 0)
        answer(id, 0, b.text.toString())
    }

    // ---- 動手的兩塊 ----

    /** 怎麼玩、圖、鈕；會變的那句放最下面，按的時候鈕不會跳位置。動了只換這塊，不重排整頁 */
    private fun play(g0: JSONObject): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val kind = g0.optString("kind")
        addView(text(g0.optString("how"), 14f, col(R.color.muted)).apply { setPadding(0, 0, 0, dp(8)) })
        val pic = Picture(kind)
        val now = text("", 15f, col(R.color.fg))
        val keys = LinearLayout(act)
        fun fill(g: JSONObject) {
            keys.removeAllViews()
            fun key(s: String, on: Boolean, a: Double, what: String) = keys.addView(act.button(s, false) {
                j = JSONObject(NativeNook.journeyDo(what, a, 0.0, 0.0))
                j!!.optJSONObject("st")?.optJSONObject("game")?.let(::fill); pic.redraw()
            }.apply { if (!on) { isEnabled = false; alpha = .4f } })
            if (kind == "maze") {
                val (step, all) = g.optInt("step") to g.optInt("all")
                key("上一步", step > 0, step - 1.0, "maze"); key("下一步", step < all, step + 1.0, "maze")
                key("走到底", step < all, all.toDouble(), "maze"); key("重來", step > 0, 0.0, "maze")
            } else key("重來", g.optBoolean("moved"), 0.0, "place-new")
            now.text = str(g, "now") ?: ""
            if (kind == "place") pic.contentDescription = "棋盤，總線長 ${g.optInt("length")}"
        }
        fill(g0)
        pic.onTap = { x, y, w ->
            j = JSONObject(NativeNook.journeyDo("tap", x, y, w))
            j!!.optJSONObject("st")?.optJSONObject("game")?.let(::fill); pic.redraw()
        }
        addView(pic, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(keys); addView(now)
    }

    /** Rust 畫的圖：寬是整欄、高照圖；擺元件那張點了把座標（dp）傳回去 */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class Picture(private val kind: String) : ImageView(act) {
        var onTap: ((Double, Double, Double) -> Unit)? = null
        private var asks = 0

        init {
            adjustViewBounds = true; minimumHeight = dp(120)
            setBackgroundColor(Chip.BG)
            contentDescription = "找路的圖"
            last?.takeIf { it.first == kind }?.let { setImageBitmap(it.second) }
            val d = act.resources.displayMetrics.density.toDouble()
            val tap = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
                override fun onDown(e: MotionEvent) = true
                override fun onSingleTapUp(e: MotionEvent): Boolean { onTap?.invoke(e.x / d, e.y / d, width / d); return true }
            })
            if (kind == "place") setOnTouchListener { _, e -> tap.onTouchEvent(e) }
        }

        fun redraw() {
            if (width <= 0) return
            val d = act.resources.displayMetrics.density.toDouble()
            val (e, n, w) = Triple(epoch, ++asks, width / d)
            draw.execute {
                if (n != asks) return@execute
                val b = NativeNook.journeyPicture(kind, w, d)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) } ?: return@execute
                act.ui.post { if (e == epoch && n == asks && !act.isDestroyed) { last = kind to b; setImageBitmap(b) } }
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w != ow) post { redraw() }
        }
    }

    private companion object { const val KEY = "旅程" }
}
