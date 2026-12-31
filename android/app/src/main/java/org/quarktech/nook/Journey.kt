package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Rect
import android.graphics.Typeface
import android.os.SystemClock
import android.text.InputType
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.ForegroundColorSpan
import android.text.style.LeadingMarginSpan
import android.text.style.StyleSpan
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
import java.time.LocalDate
import java.time.ZoneId
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * 一顆晶片的旅程（#1148，同電腦版 chip/journey.rs）：晶片清單上面一塊「今天這一站」，點進去一站一頁：這站做什麼、動手玩、
 * 題目、去 Wiki 看，最後找 Natasha 討論。內容、對錯、進度都在 nook-jni journey.rs 和後端，這裡只畫。
 * 範例的動手題（#1147）也用這裡的 lab() 畫、從這裡送：openLabs 開哪個範例的哪一題，openNote 是那句「打開中、打不開」，answered 是有一題判好了。
 * LLM 頁的 LLM 學習路六站（#1195）也是這個，line 是哪一條（兩條的進度、開著哪站各記各的）；動手玩、後段流程、範例的動手題只有晶片那條有。
 * desk 畫 LLM 那條「看設計台這裡」那塊（Llm.look）。
 */
internal class Journey(
    private val act: NookActivity,
    private val line: Line,
    private val openLabs: (String, String) -> Unit = { _, _ -> },
    private val openNote: () -> View? = { null },
    private val desk: ((JSONObject) -> View?)? = null,
    private val answered: () -> Unit = {},
) {
    /** 哪一條：範例 id（NativeNook.journey* 帶的 ex）、叫什麼、在哪一頁、左上角回去的字；key 是等多久、捲到哪記的名字 */
    internal class Line(val ex: String, val name: String, val tab: Int, val home: String, val key: String)

    private val ex get() = line.ex
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-journey-draw") }
    /** journeyView 回的；null 是還沒問過，後端沒有這塊是空的 */
    private var j: JSONObject? = null
    /** 哪一天問過後端：開著過夜，隔天要再考的題才會出來 */
    private var asked: LocalDate? = null
    private var loading = false
    /** 讀不到的原因 */
    private var note: String? = null
    /** 全圖點了一站、站還沒讀到：讀到（或讀不到）就叫一次 */
    private var ready: (() -> Unit)? = null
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
    /** 答過的題：要再考時提示和填的字從頭來 */
    private val done = HashSet<String>()
    /** 填數字的框：重排時搬過去，打的字不掉 */
    private val boxes = HashMap<String, EditText>()
    /** 動手的圖：重排時先放上次畫的，不閃 */
    private val last = HashMap<String, Bitmap>()
    /** 後段流程：正在讀一輪（從什麼時候開始）、排好等下一輪；讀一次、開一次版圖加一，晚回來的不管 */
    private var reading = false
    private var armed = false
    private var readAt = 0L
    private var reads = 0
    private var opens = 0
    /** 正在拿第幾份版圖，-1 是沒有；拿不到的原因 */
    private var opening = -1
    private var noLayout: String? = null
    /** 剛按了看版圖：那塊在畫面外就捲進來，捲一次就好 */
    private var look = false
    private var told: View? = null
    private var card: FlowCard? = null

    private fun day() = LocalDate.now(ZoneId.of("Asia/Taipei"))
    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.said(s, size, c, bold)
    private fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }

    /** 開著十二站那頁 */
    val shown get() = j?.optBoolean("open") == true

    fun reset() {
        epoch++; j = null; asked = null; loading = false; note = null; ready = null; sending = null; last.clear()
        reading = false; armed = false; opening = -1; noLayout = null; card = null
        failed.clear(); hints.clear(); done.clear(); boxes.clear()
    }

    /** 動手題做完回來：上次答錯的可能少了 */
    fun sync() { if (shown) j = JSONObject(NativeNook.journeyView(ex)) }

    fun back() { j = JSONObject(NativeNook.journeyDo(ex, "close", 0.0, 0.0, 0.0)); act.render(); act.syncBack() }

    private fun drawNow() { if (act.tab == line.tab) act.refresh() }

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
        asked = day(); loading = true; note = null; act.wait(line.key)
        val n = ++loads
        ask({ n == loads }, { NativeNook.journeyLoad(ex) }) { r ->
            loading = false
            if (r.has("error")) note = line.name + "讀不到：" + r.optString("error") else j = r
            ready?.let { ready = null; it() }
        }
    }

    /** 換去開別的課：等著開的那一站不開了 */
    fun forget() { ready = null }

    /** 從全圖開一站：[at] 問是第幾站（null 是還沒讀到），沒讀到先讀一次；還是沒有就把原因給 [fail] */
    fun openStation(at: () -> Int?, fail: (String) -> Unit) {
        at()?.let { return open(it) }
        ready = { at()?.let(::open) ?: fail(note ?: "這一站還沒準備好") }
        if (!loading) load()
    }

    /** 開第幾站；後端記下看到這裡，下次從這站接（沒記成不吵） */
    private fun open(at: Int) {
        j = JSONObject(NativeNook.journeyDo(ex, "open", at.toDouble(), 0.0, 0.0))
        last.clear(); opens++; opening = -1; noLayout = null
        act.scrolledTo.remove(line.key)
        act.render(); act.syncBack()
        ask({ true }, { NativeNook.journeyMark(ex) }) { r -> if (!r.has("error") && shown) j = JSONObject(NativeNook.journeyView(ex)) }
    }

    private fun answer(lab: String, pick: Int, fill: String?) {
        failed.remove(lab); sending = lab; act.wait(line.key + "-lab")
        again = { answer(lab, pick, fill) }
        val n = ++sends
        act.refresh()
        ask({ n == sends }, { NativeNook.journeyAnswer(ex, lab, pick, fill) }) { r ->
            sending = null
            if (r.has("error")) failed[lab] = r.optString("error") else { j = JSONObject(NativeNook.journeyView(ex)); if (r.has("right")) act.avAnswered(r.optBoolean("right")); answered() }
        }
    }

    // ---- 晶片清單（LLM 頁）最上面那塊 ----

    /** 今天接著哪一站；後端還沒有這塊就不出現 */
    fun today(): View? {
        if (asked != day()) load()
        val t = j?.optJSONObject("today")
        if (t == null) return when {
            note != null -> act.say(line.key, note!!) { load(); act.render() }
            // 8 秒內不出聲，清單先看
            loading -> act.say(line.key, "讀取中…", true) { load(); act.render() }
            else -> null
        }
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(8))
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
        // 放得下就兩欄：左邊講解，右邊動手、跑出來的結果、題目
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
        val due = objs(v.optJSONArray("due")).map { d -> act.soft(d.optString("label")) { open(d.optInt("at")) } } +
            listOfNotNull(v.optJSONObject("own")).map { o -> act.soft(o.optString("label")) { openLabs(o.optString("ex"), o.optString("lab")) } }
        if (due.isNotEmpty()) {
            put(text("上次答錯，今天再考", 13f, col(R.color.muted)), 4)
            put(act.sideRow(due, 0, 6))
            // 打開中、打不開寫在按的這排底下
            openNote()?.let { put(it) }
        }
        put(text(st.optString("title"), 20f, col(R.color.fg), true), 8)
        put(text(st.optString("one"), 15f, col(R.color.fg)), 4)
        part("學完要會", str(st, "goal"))
        part("常聽到、但不對的說法", str(st, "myth"))
        part("先知道", str(st, "note"))
        body = right
        // LLM 那條：設計台已經擺成這站的起點，這站要看的那塊數字
        st.optJSONObject("look")?.let { l -> desk?.invoke(l) }?.let { box ->
            head("看設計台這裡")
            put(text("設計台照這站的起點擺好了；回設計台撥一撥，這裡的數字跟著變，撥過的再進來還在", 13f, col(R.color.muted)), 4)
            put(box, 8)
            put(act.soft("回設計台撥撥看") { back() }, 6, WRAP_CONTENT)
        }
        st.optJSONObject("flow")?.let { f -> FlowCard(f).let { card = it; put(it, 16) }; result(f, ::put) }
        st.optJSONObject("game")?.let { g ->
            head(g.optString("head"))
            put(play(g), 4)
        }
        body = left
        st.optJSONObject("break")?.let { b ->
            head("故意弄壞一次")
            part("做什麼", str(b, "do"), 6); part("會看到", str(b, "see")); part("怎麼修", str(b, "fix"))
        }
        // 有後段流程的站右邊已經很長，題目和鈕放左邊
        val rest = if (st.isNull("flow")) right else left
        body = rest
        val labs = objs(st.optJSONArray("labs"))
        if (labs.isNotEmpty()) head("題目")
        labs.forEach { put(lab(it), 10) }
        body = left
        val read = objs(st.optJSONArray("read"))
        if (read.isNotEmpty()) head("去 Wiki 看")
        read.forEach { r ->
            put(text(r.optString("title"), 15f, col(R.color.accent)).apply {
                gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(IN_R)
                setOnClickListener { act.openWikiTab(r.optString("slug")) }
            })
        }
        part("還沒有的內容", str(st, "missing"), 20)
        body = rest
        put(act.button("跟 Natasha 討論今天的", true) { NativeNook.journeyAsk(ex)?.let { act.natGo(); act.natAsk(it) } }, 24, WRAP_CONTENT)
        str(v, "next")?.let { n -> put(act.soft(n) { open(v.optInt("at") + 1) }, 6, WRAP_CONTENT) }
        val bar = act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, line.home, col(R.color.fg)) { back() },
            act.title(line.name, true),
            text(v.optString("progress"), 13f, col(R.color.muted)).apply { setPadding(0, 0, dp(8), 0) },
        )
        return act.keepPage(line.key, bar, stations(v), if (!two) act.narrow(left) else LinearLayout(act).apply {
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
    fun lab(l: JSONObject): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14))
        val id = l.optString("id")
        val told = l.optJSONObject("told")
        if (told != null) done += id else if (done.remove(id)) { hints -= id; boxes.remove(id) }
        val right = told?.optBoolean("ok") == true
        fun put(x: View, top: Int, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
        put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            if (l.optBoolean("did")) addView(act.icon(R.drawable.ic_check, col(R.color.ok), 16), LinearLayout.LayoutParams(dp(16), dp(16)).apply { marginEnd = dp(4) })
            addView(text(l.optString("kind"), 13f, col(R.color.muted)))
        }, 0)
        put(text(l.optString("q"), 16f, col(R.color.fg), true), 4)
        str(l, "code")?.let { put(code(it), 8) }
        val options = objs(l.optJSONArray("options"))
        options.forEachIndexed { i, o ->
            val ok = if (o.isNull("mark")) null else o.optBoolean("mark")
            val edge = ok?.let { col(if (it) R.color.ok else R.color.bad) }
            put(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48); setPadding(dp(14), dp(8), dp(14), dp(8))
                background = act.ripple(ROW_R, act.round(ROW_R, if (edge != null) (edge and 0xFFFFFF) or 0x26000000 else act.tone("sel")))
                addView(text(('A' + i % 26).toString(), 15f, col(R.color.muted)), LinearLayout.LayoutParams(dp(24), WRAP_CONTENT))
                addView(text(o.optString("text"), 15f, col(if (right && ok == null) R.color.muted else R.color.fg)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (edge != null) addView(act.icon(if (ok == true) R.drawable.ic_check else R.drawable.ic_x, edge, 18))
                contentDescription = act.aloud(o.optString("text")) + when (ok) { true -> "，答對了"; false -> "，不對"; null -> "" }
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
            sending == id -> put(act.say(line.key + "-lab", "對答案中…") { again?.invoke() }.apply { (this as ViewGroup).getChildAt(0).setPadding(0, 0, 0, 0) }, 10)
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

    /** 找錯題的那段程式：有行號；長行換行、接在程式下面（錯的那段常在行尾，切掉就答不了） */
    private fun code(s: String) = text("", 13f, col(R.color.fg)).apply {
        background = act.round(ROW_R, act.tone("sel"))
        typeface = Typeface.MONOSPACE; setPadding(dp(12), dp(10), dp(12), dp(10))
        val lines = s.lines()
        val w = lines.size.toString().length
        val indent = paint.measureText("0".repeat(w + 2)).toInt()
        text = SpannableStringBuilder().apply {
            lines.forEachIndexed { i, x ->
                append("${(i + 1).toString().padStart(w)}  $x${if (i < lines.lastIndex) "\n" else ""}", LeadingMarginSpan.Standard(0, indent), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            }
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

    // ---- 後段流程（同電腦版 chip/flow.rs）：放什麼、怎麼比、停在哪都在 nook_core::flow ----

    private fun flow() = j?.optJSONObject("st")?.optJSONObject("flow")

    /** 連網的一步；回來時同一個帳號、mine 才算。登入過期的登出，其他的錯交給 then */
    private fun net(what: String, i: Int, mine: () -> Boolean, then: (String?) -> Unit) {
        val e = epoch
        act.load.execute {
            val r = JSONObject(NativeNook.journeyFlow(what, i))
            act.ui.post {
                if (e != epoch || act.isDestroyed || !mine()) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                then(str(r, "error"))
            }
        }
    }

    /** 該讀一輪了沒：還沒讀過馬上讀，有在跑隔幾秒讀；看不到這塊（別頁、App 在背景）就停，回來再接 */
    private fun prepare() {
        val f = flow() ?: return
        if (reading || armed || !f.optBoolean("stale") || card?.seen() != true) return
        if (f.isNull("every")) return read()
        armed = true
        val e = epoch
        act.ui.postDelayed({ if (e == epoch) { armed = false; if (card?.seen() == true) read() } }, f.optLong("every") * 1000)
    }

    private fun read() {
        reading = true; readAt = SystemClock.elapsedRealtime()
        val n = ++reads
        act.ui.postDelayed({ if (n == reads) card?.late() }, SLOW)
        net("read", 0, { n == reads }) { bad ->
            reading = false; card?.late()
            if (bad != null) return@net
            val was = flow().toString()
            j = JSONObject(NativeNook.journeyView(ex))
            // 沒變就不重排；重排後新的那塊自己接著排下一輪
            if (flow().toString() == was) prepare() else drawNow()
        }
    }

    private fun turn(what: String, v: Double) { j = JSONObject(NativeNook.journeyDo(ex, what, v, 0.0, 0.0)); act.refresh() }

    private fun again() { reads++; reading = false; turn("again", 0.0); prepare() }

    /** run、stop：先在這台記下來（畫面馬上變），再送 */
    private fun push(what: String) {
        turn(what, 0.0); act.wait("flow-run")
        net(what, 0, { true }) { j = JSONObject(NativeNook.journeyView(ex)); drawNow() }
    }

    private fun layout(i: Int) {
        opening = i; noLayout = null; look = true; act.wait("flow-layout")
        val n = ++opens
        act.refresh()
        net("shape", i, { n == opens }) { bad ->
            opening = -1; noLayout = bad
            // 等的時候自己捲去看別的，就不拉回來
            look = told?.getGlobalVisibleRect(Rect()) == true
            last.remove("layout"); j = JSONObject(NativeNook.journeyView(ex))
            drawNow()
        }
    }

    /** 旋鈕、跑、做到哪站 */
    @SuppressLint("ViewConstructor")
    private inner class FlowCard(f: JSONObject) : LinearLayout(act) {
        private val slow = act.button("比平常久，再試一次", false) { again() }.apply { setPadding(0, 0, dp(14), 0); visibility = GONE }

        fun seen() = isAttachedToWindow && windowVisibility == VISIBLE
        fun late() { slow.visibility = if (reading && SystemClock.elapsedRealtime() - readAt >= SLOW) VISIBLE else GONE }

        override fun onWindowVisibilityChanged(v: Int) { super.onWindowVisibilityChanged(v); if (v == VISIBLE) post { prepare() } }

        private fun put(x: View, top: Int, w: Int = MATCH_PARENT) = addView(x, LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })

        private fun knob(name: String, what: String, all: JSONArray?) = put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text(name, 13f, col(R.color.muted)), LayoutParams(dp(60), WRAP_CONTENT))
            addView(act.sideRow(objs(all).map { p -> act.chip(p.optString("label"), p.optBoolean("on")) { turn(what, p.optDouble("value")) } }, 0),
                LayoutParams(0, WRAP_CONTENT, 1f))
        }, 0)

        init {
            orientation = VERTICAL
            background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14))
            put(text("真的跑一次後段流程", 16f, col(R.color.fg), true), 0)
            put(text(f.optString("how"), 13f, col(R.color.muted)).apply { setPadding(0, 0, 0, dp(6)) }, 4)
            knob("時脈週期", "clock", f.optJSONArray("clocks"))
            knob("塞多滿", "util", f.optJSONArray("utils"))
            val busy = f.optJSONObject("busy")
            when {
                busy != null -> {
                    put(act.soft("取消") { push("stop") }.apply { if (busy.optBoolean("stopping")) { isEnabled = false; alpha = .5f } }, 6, WRAP_CONTENT)
                    put(text(busy.optString("line"), 15f, col(R.color.fg)), 6)
                    put(text("", 14f, col(R.color.muted)).apply { text = steps(objs(busy.optJSONArray("steps"))) }, 4)
                }
                f.optBoolean("sending") -> put(act.say("flow-run", "送出中…") { again() }.apply { (this as ViewGroup).getChildAt(0).setPadding(0, 0, 0, 0) }, 10)
                else -> put(act.button("跑一次", true) { push("run") }.apply { if (!f.optBoolean("can")) { isEnabled = false; alpha = .5f } }, 6, WRAP_CONTENT)
            }
            put(slow, 4, WRAP_CONTENT); late()
            str(f, "bad")?.let { put(text(it, 14f, col(R.color.warn)), 8) }
            if (f.optBoolean("again")) put(act.soft("再試一次") { again() }, 4, WRAP_CONTENT)
        }

        /** 做完的打勾、正在做的上色 */
        private fun steps(all: List<JSONObject>) = SpannableStringBuilder().apply {
            all.forEachIndexed { i, s ->
                if (i > 0) append("   ")
                val at = length
                append((if (s.optString("state") == "done") "✓\u00a0" else "") + s.optString("name"))
                if (s.optString("state") == "now") {
                    setSpan(ForegroundColorSpan(col(R.color.accent)), at, length, 0); setSpan(StyleSpan(Typeface.BOLD), at, length, 0)
                }
            }
        }
    }

    private fun View.show() { if (look) post { look = false; requestRectangleOnScreen(Rect(0, 0, width, height + dp(72))) } }

    /** 這一站跑出來的：停在哪、跟上一次比、圖、版圖 */
    private fun result(f: JSONObject, put: (View, Int, Int) -> Unit) {
        fun line(s: String?, size: Float, c: Int, top: Int) { if (s != null) put(text(s, size, col(c)), top, MATCH_PARENT) }
        fun strs(k: String) = f.optJSONArray(k).let { a -> (0 until (a?.length() ?: 0)).map { a!!.getString(it) } }
        val was = str(f, "was")
        put(text(f.optString("now") + (was?.let { "，跟${it}比" } ?: ""), 16f, col(R.color.fg), true), 20, MATCH_PARENT)
        line(str(f, "stopped"), 15f, R.color.warn, 8)
        strs("tip").forEach { line(it, 15f, R.color.fg, 8) }
        line(str(f, "here"), 14f, R.color.muted, 8)
        val rows = objs(f.optJSONArray("rows"))
        if (rows.isNotEmpty()) put(act.flowTable(rows, was != null), 10, MATCH_PARENT)
        str(f, "pic")?.let { put(picture(it), 12, MATCH_PARENT) }
        strs("notes").forEach { line(it, 14f, R.color.muted, 10) }
        val shapes = objs(f.optJSONArray("shapes")).mapIndexed { i, s -> act.soft(s.optString("label")) { layout(i) } }
        if (shapes.isNotEmpty()) put(act.sideRow(shapes, 0, 6), 8, MATCH_PARENT)
        told = when {
            opening >= 0 -> act.say("flow-layout", "打開中…") { layout(opening) }.apply { (this as ViewGroup).getChildAt(0).setPadding(0, 0, 0, 0) }
            noLayout != null -> text(noLayout!!, 14f, col(R.color.warn))
            else -> null
        }?.also { put(it, 6, MATCH_PARENT); it.show() }
        str(f, "layout")?.let { t ->
            line(t, 13f, R.color.muted, 8)
            put(picture("layout").apply { contentDescription = t }, 4, MATCH_PARENT)
        }
    }

    // ---- 動手的兩塊 ----

    /** 怎麼玩、圖、鈕；會變的那句放最下面，按的時候鈕不會跳位置。動了只換這塊，不重排整頁 */
    private fun play(g0: JSONObject): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val kind = g0.optString("kind")
        addView(text(g0.optString("how"), 14f, col(R.color.muted)).apply { setPadding(0, 0, 0, dp(8)) })
        val pic = picture(kind)
        val now = text("", 15f, col(R.color.fg))
        val keys = LinearLayout(act)
        fun fill(g: JSONObject) {
            keys.removeAllViews()
            fun key(s: String, on: Boolean, a: Double, what: String) = keys.addView(act.button(s, false) {
                j = JSONObject(NativeNook.journeyDo(ex, what, a, 0.0, 0.0))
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
            j = JSONObject(NativeNook.journeyDo(ex, "tap", x, y, w))
            j!!.optJSONObject("st")?.optJSONObject("game")?.let(::fill); pic.redraw()
        }
        addView(pic, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(keys); addView(now)
    }

    private fun picture(kind: String) = FlowPic(act, kind, last, draw, { epoch }, NativeNook::journeyPicture) { if (kind == "layout") it.show() }

    companion object {
        /** 晶片頁的十二站、LLM 頁的六站 */
        val CHIP = Line("counter-4bit", "一顆晶片的旅程", Chip.TAB, "回晶片", "journey")
        val LLM = Line("llm-from-scratch", "LLM 學習路", Llm.TAB, "回 LLM", "llm-journey")
        /** 讀一輪多久算久（同 act.say） */
        private const val SLOW = 8000L
    }
}

/** 這次、之前、差多少 */
internal fun NookActivity.flowTable(rows: List<JSONObject>, two: Boolean): View = LinearLayout(this).apply {
    val act = this@flowTable
    fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k)
    orientation = LinearLayout.VERTICAL
    fun row(name: String, cells: List<Pair<String, Int>>, size: Float, bold: Boolean) = addView(LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(6), 0, dp(6))
        addView(act.text(name, size, act.col(if (bold) R.color.fg else R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        cells.forEachIndexed { i, (s, c) ->
            addView(act.text(s, size, act.col(c), bold && i == 0).apply { gravity = Gravity.END }, LinearLayout.LayoutParams(dp(if (i == 2) 60 else 84), WRAP_CONTENT))
        }
    })
    if (two) row("", listOf("這次", "之前", "差").map { it to R.color.muted }, 13f, false)
    rows.forEach { r ->
        addView(View(act).apply { setBackgroundColor(act.tone("sel")) }, LinearLayout.LayoutParams(MATCH_PARENT, 1))
        val old = if (two) listOf((str(r, "was") ?: "") to R.color.muted, (str(r, "diff") ?: "") to R.color.fg) else listOf()
        row(r.optString("name"), listOf(r.optString("now") to R.color.fg) + old, 14f, true)
    }
}

/** 後段流程的圖（Rust 畫）：寬是整欄、高照圖；擺元件那張點了把座標（dp）傳回去。[last] 是上次畫好的，重排時先放著 */
@SuppressLint("ViewConstructor", "ClickableViewAccessibility")
internal class FlowPic(
    private val act: NookActivity, private val kind: String, private val last: MutableMap<String, Bitmap>, private val draw: Executor,
    private val epoch: () -> Int, private val get: (String, Double, Double) -> ByteArray?, private val done: (View) -> Unit,
) : ImageView(act) {
    var onTap: ((Double, Double, Double) -> Unit)? = null
    private var asks = 0

    init {
        adjustViewBounds = true; minimumHeight = act.dp(120)
        setBackgroundColor(Chip.BG)
        contentDescription = when (kind) { "path" -> "最慢的一條路"; "clock" -> "時脈樹"; "jam" -> "擁擠圖"; "layout" -> "版圖"; else -> "找路的圖" }
        last[kind]?.let { setImageBitmap(it) }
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
        val (e, n, w) = Triple(epoch(), ++asks, width / d)
        draw.execute {
            if (n != asks) return@execute
            val b = get(kind, w, d)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) } ?: return@execute
            act.ui.post { if (e == epoch() && n == asks && !act.isDestroyed) { last[kind] = b; setImageBitmap(b); done(this) } }
        }
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        super.onSizeChanged(w, h, ow, oh)
        if (w != ow) post { redraw() }
    }
}
