package org.quarktech.nook

import android.graphics.Typeface
import android.text.Editable
import android.text.InputType
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextWatcher
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.time.LocalDate
import java.time.ZoneId

/**
 * LLM 程式練習（#1210，同電腦版 llm/code.rs）：全圖底下一塊列題目，點一題進題目頁，
 * 題目在上（內螢幕在左）、寫 Python 的框和試跑、送出、結果在下（內螢幕在右）。
 * 題目、寫到哪、判題結果怎麼說都在 Rust（nook-jni llm_code.rs），這裡只畫；他打的字存在這台，問 Natasha 的那一次才帶。
 * 手機打 Python：換行照上一行縮排（冒號結尾多縮四格），框下面一排 Tab 和常用符號。
 * 題目有挖好的洞（填空、選行、排順序）就先出那種，上面切得到整段寫；兩份各自留著。
 */
internal class LlmCode(private val act: NookActivity) {
    /** codeView 回的 */
    private var v = JSONObject()
    private var asked: LocalDate? = null
    /** 登出一次加一；拿一次加一：晚回來的那次不管 */
    private var epoch = 0
    private var loads = 0
    /** 程式框：換題才重做，重畫時不掉字、不掉鍵盤 */
    private var edit: EditText? = null
    private var row: View? = null
    private var rowId: String? = null
    private var gutter: TextView? = null
    private var lines = 0
    /** 作答那塊：整段寫的框，或是填空、選行、排順序 */
    private var desk: LinearLayout? = null
    /** 用洞作答時組好的程式；排順序時連排好的行一起 */
    private var sheet: LinearLayout? = null
    /** 正在打的那一格：符號排打進這裡 */
    private var cell: EditText? = null
    /** 鈕和結果那塊：跑完、打字時只換這塊 */
    private var out: LinearLayout? = null
    private var was = ""
    private var flags = ""
    /** 正在一步一步叫 codeStep 的那趟；0 是沒有 */
    private var pumping = 0
    private var pumps = 0

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun str(o: JSONObject?, k: String) = if (o == null) null else act.str(o, k)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun strs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.optString(it) }
    private fun muted(s: String, size: Float = 13f) = text(s, size, col(R.color.muted))
    private fun mono(s: String, c: Int = col(R.color.fg)) = text(s, 13f, c).apply { typeface = Typeface.MONOSPACE; setTextIsSelectable(true) }
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
    private fun open() = v.optJSONObject("open")

    /** 開著一題：返回鍵回全圖 */
    val shown get() = open() != null

    /** 關掉前開著的那題：題目回來了就開 */
    var want: String? = null

    /** 開著的那題；還在等題目的也算 */
    fun at(): String? = str(JSONObject(NativeNook.codeView()).optJSONObject("open"), "id") ?: want

    fun reset() { want = null; epoch++; v = JSONObject(); asked = null; row = null; edit = null; rowId = null; desk = null; sheet = null; cell = null; pumping = 0 }

    /** LLM 頁每次畫之前：今天還沒問過就問（打勾、今天該再寫的跟著換） */
    fun tick() { if (act.signedIn && asked != day()) load() }

    private fun day() = LocalDate.now(ZoneId.of("Asia/Taipei"))

    private fun drawNow() { if (act.tab == Llm.TAB) act.refresh() }

    fun load() {
        asked = day(); act.wait(KEY)
        v = JSONObject(NativeNook.codeView())
        val (n, e) = ++loads to epoch
        act.load.execute {
            val r = JSONObject(NativeNook.codeLoad())
            act.ui.post {
                if (e != epoch || n != loads || act.isDestroyed) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                v = JSONObject(NativeNook.codeView())
                want?.takeIf { v.has("board") && !v.isNull("board") }?.let { go(it) }
                drawNow()
            }
        }
    }

    private fun go(id: String) {
        want = null
        v = JSONObject(NativeNook.codeDo("open", id))
        was = ""; act.scrolledTo.remove(PAGE_KEY)
        act.render(); act.syncBack()
    }

    /** 回全圖：寫的留著，下次點同一題接著寫 */
    fun back() {
        hideKeys()
        v = JSONObject(NativeNook.codeDo("close", ""))
        act.render(); act.syncBack()
    }

    /** 全圖底下那塊：幾題、過了幾題、今天該再寫幾題；一題一顆，過了打勾、該再寫的有箭頭。沒有題目是 null */
    fun rail(wrap: (List<View>) -> View): View? {
        val b = v.optJSONObject("board")
        val err = str(v, "error")
        if (b == null && err == null) return if (asked == null) null else stack().apply {
            put(text("程式練習", 16f, col(R.color.fg), true))
            put(act.say(KEY, "載入中…") { load(); act.refresh() }, 4)
        }
        val all = objs(b?.optJSONArray("problems"))
        if (b != null && all.isEmpty() && err == null) return null
        return stack().apply {
            put(text("程式練習", 16f, col(R.color.fg), true))
            put(muted("自己用 Python 寫出 LLM 裡的每一塊，送出去在沙箱裡跑檢查"), 2)
            b?.let { put(muted(it.optString("summary"), 12f), 4) }
            str(b, "worker")?.let { put(muted(it, 12f), 2) }
            if (err != null) put(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text((if (b != null) "沒更新成：" else "題目讀不到：") + err, 13f, col(R.color.warn)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.button("再試一次", false) { load(); act.refresh() })
            }, 6)
            if (all.isNotEmpty()) put(wrap(all.map { p ->
                val m = p.optString("mark")
                val mark = when (m) { "passed" -> "✓ "; "again" -> "↻ "; else -> "" }
                act.soft(mark + p.optString("id") + " " + p.optString("title")) { go(p.optString("id")) }.apply {
                    if (m == "again") setTextColor(col(R.color.accent))
                    contentDescription = p.optString("title") + when (m) { "passed" -> "，過了"; "again" -> "，今天該再寫一次"; "tried" -> "，寫過還沒過"; else -> "" }
                }
            }), 8)
        }
    }

    /** 題目頁；沒開著題目是 null */
    fun page(two: Boolean): View? {
        v = JSONObject(NativeNook.codeView())
        val o = open() ?: return null
        val bar = act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, "全圖", col(R.color.fg)) { back() },
            act.title(o.optString("title"), true).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END },
        )
        val task = stack().apply { setPadding(dp(16), dp(4), dp(16), dp(12)) }
        str(o, "task")?.let { task.put(text(it, 15f, col(R.color.fg)).apply { setLineSpacing(0f, 1.25f) }) }
        fun head(s: String) = task.put(text(s, 12f, col(R.color.muted), true), 14)
        str(o, "signature")?.let { head("要寫的函式"); task.put(scrollX(mono(it)), 4) }
        val ex = objs(o.optJSONArray("examples"))
        if (ex.isNotEmpty()) { head("範例"); ex.forEach { task.put(scrollX(mono("${it.optString("call")} → ${it.optString("want")}")), 2) } }
        val tests = strs(o.optJSONArray("tests"))
        if (tests.isNotEmpty()) { head("送出時會檢查"); tests.forEach { task.put(text("・$it", 14f, col(R.color.fg)), 2) } }
        str(o, "connects")?.let { task.put(muted("接到哪：$it", 14f), 14) }
        task.put(muted(o.optString("limits"), 12f), 12)
        val box = stack().apply { setPadding(dp(16), dp(8), dp(16), dp(24)) }.also { out = it }
        was = ""
        val work = stack().apply {
            addView(stack().also { desk = it; answer(o) })
            addView(box)
        }
        fill(o)
        val body: View = if (two) LinearLayout(act).apply {
            isBaselineAligned = false
            addView(ScrollView(act).apply { addView(task) }, LinearLayout.LayoutParams(0, MATCH_PARENT, 40f))
            addView(ScrollView(act).apply { addView(work) }, LinearLayout.LayoutParams(0, MATCH_PARENT, 60f))
        } else ScrollView(act).apply {
            addView(stack().apply { addView(task); addView(work) })
        }
        return stack().apply {
            addView(bar)
            addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
    }

    /** 用洞作答的那份；整段寫、題目沒有洞是 null */
    private fun holes(o: JSONObject) = o.optJSONObject("holes")?.takeIf { !it.optBoolean("whole") }

    /** 換題、換作答方式：整塊重放 */
    private fun answer(o: JSONObject) {
        val d = desk ?: return
        d.removeAllViews(); sheet = null; cell = null
        val h = holes(o)
        fun LinearLayout.pad(x: View, top: Int) = addView(x, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(top), dp(12), 0) })
        if (o.optJSONObject("holes") != null) {
            fun way(name: String, on: Boolean, to: String) = (if (on) act.button(name, true) {} else act.soft(name) { hideKeys(); v = JSONObject(NativeNook.codeDo(to, "")); open()?.let { answer(it); fill(it) } })
                .apply { isSelected = on; contentDescription = name + if (on) "，現在用這種作答" else "" }
            d.addView(act.sideRow(listOf(way(o.getJSONObject("holes").optString("way"), h != null, "holes"), way("整段寫", h == null, "whole")), 12, 8), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(6) })
        }
        if (h == null) {
            d.pad(box(o), 4)
            d.addView(keys(), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(6) })
            return
        }
        d.pad(stack().also { sheet = it; paint(o) }, 4)
        val blanks = objs(h.getJSONArray("blanks"))
        if (h.getJSONArray("lines").length() > 0) return
        val lines = objs(h.getJSONArray("pieces")).joinToString("") { p -> p.optInt("hole", -1).let { if (it < 0) p.optString("text") else num(it) } }.lines()
        // 符號排在正在打的那格上面：放下面會被鍵盤蓋住
        val bar = keys()
        blanks.forEachIndexed { i, b ->
            val opts = strs(b.optJSONArray("options"))
            d.pad(text(num(i) + " " + b.optString("hint"), 14f, col(R.color.fg)), 12)
            // 程式長、鍵盤開著時上面的程式捲出去了：這格在哪一行跟著寫
            lines.indexOfFirst { num(i) in it }.takeIf { it >= 0 }?.let { n -> d.pad(scrollX(muted("第 ${n + 1} 行  ${lines[n].trim()}").apply { typeface = Typeface.MONOSPACE }), 4) }
            if (opts.isEmpty()) {
                if (cell == null) d.addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(6) })
                d.pad(typing(i, b.optString("value")) { x ->
                    if (d.indexOfChild(bar) != d.indexOfChild(x) - 1) { d.removeView(bar); d.addView(bar, d.indexOfChild(x)) }
                }, 4)
            }
            else opts.forEach { opt ->
                val on = opt == b.optString("value")
                d.pad(choice(opt, on) { put("put:$i", if (on) "" else opt) }, 6)
            }
        }
    }

    private fun num(i: Int) = ('①' + i).toString()

    /** 一格：打的字直接進上面的程式 */
    private fun typing(i: Int, now: String, on: (View) -> Unit) = EditText(act).apply {
        typeface = Typeface.MONOSPACE; textSize = 14f; setTextColor(col(R.color.fg)); isSingleLine = true; minHeight = dp(44)
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        background = act.round(8, act.tone("panel")).apply { setStroke(dp(1), col(R.color.line)) }
        setPadding(dp(10), dp(8), dp(10), dp(8))
        contentDescription = "第 ${i + 1} 格"
        filters = arrayOf(android.text.InputFilter.LengthFilter(200))
        setText(now)
        if (cell == null) cell = this
        setOnFocusChangeListener { x, has -> if (has) { cell = x as EditText; on(x) } }
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun afterTextChanged(t: Editable?) {
                v = JSONObject(NativeNook.codeDo("put:$i", t.toString()))
                open()?.let { paint(it); fill(it) }
            }
        })
    }

    /** 選項、可以點的一行：長的左右滑，整塊都點得到（字撐滿：不然右邊空白的點擊被左右滑那層吃掉） */
    private fun choice(s: String, on: Boolean, tap: () -> Unit) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(44); setPadding(dp(10), dp(6), dp(10), dp(6))
        background = act.round(8, act.tone("panel")).apply { setStroke(dp(if (on) 2 else 1), col(if (on) R.color.accent else R.color.line)) }
        addView(scrollX(text(s, 13f, col(R.color.fg)).apply { typeface = Typeface.MONOSPACE; setOnClickListener { tap() } }).apply { isFillViewport = true }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        setOnClickListener { tap() }
        isSelected = on; contentDescription = s.trim() + if (on) "，選了" else ""
    }

    /** 選一個、排一行：整塊重放（沒有鍵盤要留） */
    private fun put(what: String, key: String) {
        v = JSONObject(NativeNook.codeDo(what, key))
        open()?.let { answer(it); fill(it) }
    }

    /** 組好的程式：填的字墊色、沒填的寫第幾格，錯的那行標紅。排順序時排好的每行都點得到，下面是還沒排的 */
    private fun paint(o: JSONObject) {
        val box = sheet ?: return
        val h = holes(o) ?: return
        val bad = o.optInt("line")
        val vals = objs(h.getJSONArray("blanks")).map { it.optString("value").trim() }
        val lines = strs(h.getJSONArray("lines"))
        val order = h.getJSONArray("order").let { a -> (0 until a.length()).map { a.getInt(it) } }
        val warn = col(R.color.warn)
        val code = SpannableStringBuilder()
        objs(h.getJSONArray("pieces")).forEach { p ->
            val at = p.optInt("hole", -1)
            if (at < 0) { code.append(p.optString("text")); return@forEach }
            val from = code.length
            if (lines.isNotEmpty()) code.append(if (order.isEmpty()) "    …" else order.joinToString("\n") { lines[it] })
            else code.append(vals[at].ifEmpty { " ${num(at)} " })
            code.setSpan(BackgroundColorSpan((col(R.color.accent) and 0xFFFFFF) or 0x33000000), from, code.length, 0)
        }
        while (code.endsWith("\n")) code.delete(code.length - 1, code.length)
        val nums = SpannableStringBuilder()
        var (n, start) = 1 to 0
        for (i in 0..code.length) if (i == code.length || code[i] == '\n') {
            val at = nums.length
            nums.append(n.toString()); if (i < code.length) nums.append('\n')
            if (n == bad) {
                nums.setSpan(ForegroundColorSpan(warn), at, nums.length, 0)
                code.setSpan(BackgroundColorSpan((warn and 0xFFFFFF) or 0x38000000), start, i, 0)
            }
            n++; start = i + 1
        }
        fun sheetText(s: CharSequence, c: Int) = text("", 13f, c).apply { typeface = Typeface.MONOSPACE; lineHeight = dp(LINE); isFallbackLineSpacing = false; setText(s) }
        box.removeAllViews()
        box.addView(LinearLayout(act).apply {
            background = act.round(8, act.tone("panel")).apply { setStroke(dp(1), col(R.color.line)) }
            addView(sheetText(nums, col(R.color.muted)).apply { gravity = Gravity.END; setPadding(dp(8), dp(10), dp(6), dp(10)) })
            addView(scrollX(sheetText(code, col(R.color.fg)).apply { setPadding(dp(4), dp(10), dp(10), dp(10)); contentDescription = "現在的程式：$code" }), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        if (lines.isEmpty()) return
        if (order.isNotEmpty()) {
            box.put(muted("排好的，點一下退回去"), 12)
            order.forEachIndexed { i, l -> box.put(choice("${i + 1}  ${lines[l]}", true) { put("tap", l.toString()) }, 6) }
        }
        val rest = lines.indices.filter { it !in order }
        if (rest.isNotEmpty()) box.put(muted("還沒排的，點一下接在後面（可能有用不到的）"), 12)
        rest.forEach { l -> box.put(choice(lines[l], false) { put("tap", l.toString()) }, 6) }
    }

    /** 錯在第幾行：標在現在用的那種作答上 */
    private fun mark(o: JSONObject) { if (holes(o) != null) paint(o) else edit?.text?.let { numbers(it, o.optInt("line")) } }

    /** 長的一行左右捲，不折行 */
    // 程式不折行；右邊淡出，看得出還有字可以滑
    private fun scrollX(x: View) = HorizontalScrollView(act).apply { isHorizontalScrollBarEnabled = false; isHorizontalFadingEdgeEnabled = true; setFadingEdgeLength(dp(28)); addView(x) }

    /** 行號＋等寬字的框：不自動校正、不自動大寫、不折行（行號才對得上） */
    private fun box(o: JSONObject): View {
        val id = o.optString("id")
        row?.takeIf { rowId == id && edit != null }?.let { (it.parent as? ViewGroup)?.removeView(it); return it }
        val nums = text("", 13f, col(R.color.muted)).apply {
            typeface = Typeface.MONOSPACE; gravity = Gravity.END; setPadding(dp(8), dp(10), dp(6), dp(10))
            // 行高寫死：有中文註解的那行不會比較高，行號才對得上
            // （光寫 lineHeight 不夠：中文換字型的那行系統會自己加高，要關掉）
            lineHeight = dp(LINE); isFallbackLineSpacing = false
        }
        val e = EditText(act).apply {
            typeface = Typeface.MONOSPACE; textSize = 13f; setTextColor(col(R.color.fg)); lineHeight = dp(LINE); isFallbackLineSpacing = false
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
            // 不折行、外面包左右捲：EditText 自己左右捲只跟著游標，手指拖不動
            setHorizontallyScrolling(false)
            gravity = Gravity.TOP or Gravity.START; minLines = 8
            background = null; setPadding(dp(4), dp(10), dp(10), dp(10))
            contentDescription = "Python 程式"
            setText(o.optString("code"))
            addTextChangedListener(Indent(this) { typed(it) })
        }
        edit = e; gutter = nums; rowId = id; lines = 0; flags = ""
        val r = LinearLayout(act).apply {
            background = act.round(8, act.tone("panel")).apply { setStroke(dp(1), col(R.color.line)) }
            addView(nums, LinearLayout.LayoutParams(WRAP_CONTENT, MATCH_PARENT))
            addView(HorizontalScrollView(act).apply {
                isFillViewport = true; isHorizontalScrollBarEnabled = false
                addView(e, android.widget.FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }
        row = r
        numbers(e.text, o.optInt("line"))
        return r
    }

    /** 換行照上一行縮排，上一行冒號結尾多縮四格；自己補的字不再算一次 */
    private class Indent(private val e: EditText, private val then: (String) -> Unit) : TextWatcher {
        private var at = -1
        private var busy = false
        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun onTextChanged(s: CharSequence?, start: Int, before: Int, count: Int) {
            at = if (!busy && before == 0 && count == 1 && s?.getOrNull(start) == '\n') start else -1
        }
        override fun afterTextChanged(t: Editable?) {
            val s = t ?: return
            if (at >= 0) {
                val i = at; at = -1
                val from = s.lastIndexOf('\n', i - 1) + 1
                val prev = s.substring(from, i)
                val lead = prev.takeWhile { it == ' ' }
                val add = lead + if (prev.trimEnd().endsWith(":")) "    " else ""
                if (add.isNotEmpty()) { busy = true; s.insert(i + 1, add); busy = false }
            }
            if (!busy) then(s.toString())
        }
    }

    /** 框下面那排：Tab 縮四格（填一格時用不到），其他放進游標那裡 */
    private fun keys(): View = act.sideRow(listOf("Tab" to "    ", ":" to ":", "(" to "(", ")" to ")", "[" to "[", "]" to "]",
        "=" to "=", "_" to "_", "\"" to "\"", "#" to "#", "+" to "+", "-" to "-", "*" to "*", "/" to "/", "." to ".", "," to ",", "<" to "<", ">" to ">").filter { sheet == null || it.first !in listOf("Tab", ":", "#") }.map { (k, s) ->
        act.soft(k) {
            val e = (if (sheet != null) cell else edit) ?: return@soft
            val (a, b) = minOf(e.selectionStart, e.selectionEnd).coerceAtLeast(0) to maxOf(e.selectionStart, e.selectionEnd).coerceAtLeast(0)
            e.text.replace(a, b, s)
            if (!e.hasFocus()) e.requestFocus()
        }.apply { typeface = Typeface.MONOSPACE; contentDescription = if (k == "Tab") "縮排四格" else "打 $k" }
    }, 12, 4)

    /** 行號（錯的那行標紅）、框裡那行墊紅 */
    private fun numbers(e: Editable, bad: Int) {
        val n = e.count { it == '\n' } + 1
        val warn = col(R.color.warn)
        gutter?.text = SpannableStringBuilder().apply {
            for (i in 1..n) {
                val at = length
                append(i.toString()); if (i < n) append('\n')
                if (i == bad) { setSpan(ForegroundColorSpan(warn), at, length, 0); setSpan(StyleSpan(Typeface.BOLD), at, length, 0) }
            }
        }
        lines = n
        e.getSpans(0, e.length, BackgroundColorSpan::class.java).forEach(e::removeSpan)
        if (bad <= 0) return
        var (line, start) = 1 to 0
        for (i in 0..e.length) {
            if (i == e.length || e[i] == '\n') {
                if (line == bad) e.setSpan(BackgroundColorSpan((warn and 0xFFFFFF) or 0x38000000), start, i, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                line++; start = i + 1
            }
        }
    }

    /** 打了字：給 Rust 記下、存在這台；行數、「重來」、舊結果那句變了才重排 */
    private fun typed(s: String) {
        val j = JSONObject(NativeNook.codeEdit(s))
        val e = edit?.text ?: return
        val n = s.count { it == '\n' } + 1
        val f = "${j.optBoolean("moved")} ${j.optBoolean("stale")} ${j.optString("say")}"
        if (f == flags && n == lines) return
        flags = f
        v = JSONObject(NativeNook.codeView())
        val o = open() ?: return
        numbers(e, o.optInt("line"))
        fill(o)
    }

    private fun hideKeys() { (if (sheet != null) cell else edit)?.let { act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(it.windowToken, 0) } }

    private fun tap(what: String) {
        v = JSONObject(NativeNook.codeDo(what, ""))
        if (what == "stop") pumping = 0
        val o = open() ?: return act.render()
        if (what == "reset") { if (holes(o) != null) answer(o) else edit?.setText(o.optString("code")) }
        if (what == "run" || what == "submit") hideKeys()
        mark(o)
        fill(o)
        if (what == "run" || what == "submit") peek()
    }

    /** 送出、跑完：那句話和前幾個檢查捲進畫面（排順序時鈕在很下面） */
    private fun peek() { out?.let { b -> b.post { b.requestRectangleOnScreen(android.graphics.Rect(0, 0, b.width, minOf(b.height, dp(260)))) } } }

    /** 試跑、送出、不等了、重來；一句結論、每個檢查、他 print 的 */
    private fun fill(o: JSONObject) {
        val box = out ?: return
        // 框裡的字不算：打字不重排這塊
        val now = JSONObject(o.toString()).apply { remove("code"); remove("holes") }.toString()
        if (now == was) return pump()
        was = now
        box.removeAllViews()
        val busy = str(o, "busy")
        val tn = o.optString("tone")
        fun key(b: TextView, on: Boolean) = b.apply { isEnabled = on; alpha = if (on) 1f else .5f }
        box.addView(act.sideRow(listOfNotNull(
            key(act.button(if (busy == "run") "在跑…" else "試跑", false) { tap("run") }, busy == null).apply { contentDescription = "試跑：只跑上面的範例" },
            key(act.button(if (busy == "submit") "在跑…" else "送出", true) { tap("submit") }, busy == null).apply { contentDescription = "送出：跑全部的檢查" },
            if (busy != null) act.soft("不等了") { tap("stop") } else null,
            key(act.soft("重來") { tap("reset") }, o.optBoolean("moved") && busy == null).apply { contentDescription = "重來：把一開始給的放回框裡" },
        ), 0, 8))
        val c = when (tn) { "good" -> R.color.ok; "bad" -> R.color.warn; else -> R.color.muted }
        box.put(text(o.optString("say"), 15f, col(c), tn == "good"), 8)
        if (o.optBoolean("stale")) box.put(muted("這是改之前那份的結果；改好再送一次", 12f), 2)
        val line = o.optInt("line")
        if (line > 0) box.put(text("錯在第 $line 行（框裡標紅的那行）", 13f, col(R.color.warn)), 4)
        objs(o.optJSONArray("checks")).forEachIndexed { i, k ->
            val ok = k.optBoolean("ok")
            box.put(LinearLayout(act).apply {
                addView(text(if (ok) "✓" else "✗", 14f, col(if (ok) R.color.ok else R.color.warn), true).apply { setPadding(0, 0, dp(8), 0) })
                addView(stack().apply {
                    put(scrollX(mono(k.optString("show"))))
                    str(k, "miss")?.let { put(text(it, 13f, col(R.color.warn)), 2) }
                    str(k, "explain")?.let { put(muted(it), 2) }
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                contentDescription = (if (ok) "過了：" else "沒過：") + k.optString("show")
            }, if (i == 0) 12 else 8)
        }
        str(o, "stdout")?.let { s ->
            box.put(muted("你 print 的", 12f), 12)
            box.put(mono(s, col(R.color.muted)).apply { setPadding(dp(8), dp(6), dp(8), dp(6)); setBackgroundColor(act.tone("panel")) }, 4)
        }
        pump()
    }

    /** 送出去、看跑到哪，一步一步到跑完；離開再回來會接著看 */
    private fun pump() {
        if (pumping != 0 || str(open(), "busy") == null) return
        val (n, e) = ++pumps to epoch
        pumping = n
        act.load.execute {
            val j = JSONObject(NativeNook.codeStep())
            act.ui.post {
                if (n != pumping || e != epoch || act.isDestroyed) return@post
                pumping = 0
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                str(j, "error")?.let { act.toast(it) }
                if (j.optBoolean("stale")) {
                    // 另一步還在路上（換外觀、字的大小重建畫面前送的）：畫現在的，還在跑就過一下再接
                    v = JSONObject(NativeNook.codeView())
                    val o = open() ?: return@post drawNow()
                    if (out?.isAttachedToWindow == true) fill(o)
                    if (str(o, "busy") != null) act.ui.postDelayed({ if (e == epoch && !act.isDestroyed) pump() }, 1000)
                    return@post
                }
                // 等的時候又打字、又看別的了：拿現在的
                v = JSONObject(NativeNook.codeView())
                val o = open() ?: return@post drawNow()
                if (out?.isAttachedToWindow != true) return@post drawNow()
                mark(o)
                fill(o)
                if (str(o, "busy") == null) peek()
            }
        }
    }

    companion object {
        /** 等多久、捲到哪記的名字 */
        private const val KEY = "llm-code"
        private const val PAGE_KEY = "llm-code-page"
        /** 程式框和行號一行多高（dp） */
        private const val LINE = 21
    }
}
