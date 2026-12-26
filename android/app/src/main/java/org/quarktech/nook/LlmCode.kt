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

    fun reset() { want = null; epoch++; v = JSONObject(); asked = null; row = null; edit = null; rowId = null; pumping = 0 }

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
            addView(box(o), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(4), dp(12), 0) })
            addView(keys(), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(6) })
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

    /** 框下面那排：Tab 縮四格，其他放進游標那裡 */
    private fun keys(): View = act.sideRow(listOf("Tab" to "    ", ":" to ":", "(" to "(", ")" to ")", "[" to "[", "]" to "]",
        "=" to "=", "_" to "_", "\"" to "\"", "#" to "#", "+" to "+", "*" to "*").map { (k, s) ->
        act.soft(k) {
            val e = edit ?: return@soft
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

    private fun hideKeys() { edit?.let { act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(it.windowToken, 0) } }

    private fun tap(what: String) {
        v = JSONObject(NativeNook.codeDo(what, ""))
        if (what == "stop") pumping = 0
        val o = open() ?: return act.render()
        if (what == "reset") edit?.setText(o.optString("code"))
        if (what == "run" || what == "submit") hideKeys()
        edit?.text?.let { numbers(it, o.optInt("line")) }
        fill(o)
    }

    /** 試跑、送出、不等了、重來；一句結論、每個檢查、他 print 的 */
    private fun fill(o: JSONObject) {
        val box = out ?: return
        // 框裡的字不算：打字不重排這塊
        val now = JSONObject(o.toString()).apply { remove("code") }.toString()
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
                edit?.text?.let { numbers(it, o.optInt("line")) }
                fill(o)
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
