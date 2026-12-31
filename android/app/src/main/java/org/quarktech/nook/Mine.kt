package org.quarktech.nook

import android.graphics.Bitmap
import android.graphics.Typeface
import android.os.Handler
import android.os.Looper
import android.text.Editable
import android.text.InputType
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 我的晶片（#1452，同電腦版 chip/mine.rs）：自己寫一顆，從程式、模擬、合成一路做到版圖。
 * 該送什麼、狀態、字、圖都在 Rust（nook-jni mychip.rs）；這裡只排版，隔 next 說的那麼久叫下一步。
 * 打字、跑到哪只換變的那幾塊，不重排整頁（游標、鍵盤不會掉）。
 */
internal class Mine(private val act: NookActivity, private val redraw: () -> Unit, private val open: (String) -> Unit, private val opening: () -> View?) {
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-mine-draw") }
    private val clock = Handler(Looper.getMainLooper())
    /** 摺疊換螢幕重建時，開著哪顆 Rust 還記得 */
    private var made: JSONObject? = null
    private var j: JSONObject
        get() = made ?: JSONObject(NativeNook.mineView()).also { made = it }
        set(v) { made = v }
    private var epoch = 0
    private val last = HashMap<String, Bitmap>()
    /** 清單上問「真的要刪」的那顆 */
    private var drop: String? = null
    /** 排第幾拍時選的那支腳 */
    private var pin: String? = null
    /** 正在打開哪一站的版圖；打不開的原因 */
    private var shape: String? = null
    private var noShape: String? = null
    private var shapes = 0

    /** 開著那顆的框：重排時搬過去 */
    private class Boxes(val name: EditText, val top: EditText, val clock: EditText, val beat: EditText, val value: EditText, val code: CodeBox)
    private var boxes: Boxes? = null
    /** 是我們自己把字放進框裡，不是他打的 */
    private var filling = false
    private var fill: (() -> Unit)? = null
    /** 畫著的是哪一種：清單、讀取中、哪一段 */
    private var drawn = ""

    val shown get() = j.optBoolean("on")

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun strs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.optString(it) }
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
    private fun small(s: String, c: Int = col(R.color.muted)) = act.text(s, 14f, c)
    private fun row(vararg v: View) = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; v.forEach { addView(it) } }

    fun reset() {
        epoch++; made = null; drop = null; pin = null; shape = null; noShape = null; boxes = null; fill = null; drawn = ""
        last.clear(); clock.removeCallbacksAndMessages(null)
    }

    /** 全圖底下的入口；後端還沒有就不出現 */
    fun door(): View? {
        val n = j.optJSONArray("chips")?.length() ?: 0
        if (j.optString("at") == "idle" && act.signedIn) pump()
        if (j.optString("at").let { it == "gone" || it == "idle" && n == 0 }) return null
        return LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(8), 0, 0)
            addView(act.soft("我的晶片") { open() })
            addView(small(if (n == 0) "自己寫一顆，從程式一路做到版圖" else "自己設計的 $n 顆，從程式一路做到版圖"), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(12) })
        }
    }

    fun open() = go("open")

    /** 課頁按「在我的晶片打開」：開過的那顆，沒有就從課說的範例開一顆 */
    fun lesson() { act.goTab(Chip.TAB); go("lesson") }

    fun back() {
        if (drop != null) { drop = null; redraw(); return }
        val from = act.str(j, "course")
        go("back")
        if (from != null) act.llm.backTo(from)
    }

    private fun kind() = when {
        !shown -> "out"
        !j.optBoolean("in") -> "list"
        else -> j.optJSONObject("chip")?.let { c -> objs(c.optJSONArray("tabs")).first { it.optBoolean("on") }.optString("key") } ?: "wait"
    }

    /** 收新樣子：換了一段就重排，不然只換變的那幾塊 */
    private fun got(r: JSONObject) {
        val (was, on) = kind() to shown
        j = r
        pump()
        val now = kind()
        if (now != was) { last.clear(); noShape = null; shape = null; shapes++ }
        if (now == "out" || now == "list" || now == "wait") boxes = null
        when {
            shown != on || now != was -> { act.render(); act.syncBack() }
            now == "list" || now == "wait" || now != drawn -> redraw()
            else -> fill?.invoke()
        }
    }

    private fun go(what: String, key: String = "", a: Double = 0.0) {
        if (what == "run") boxes?.code?.hideKeys()
        got(JSONObject(NativeNook.mineDo(what, key, a)))
    }

    /** 排下一步 */
    private fun pump() {
        clock.removeCallbacksAndMessages(null)
        val n = j.optJSONObject("next") ?: return
        if (!act.signedIn) return
        val (e, beat) = epoch to n.optLong("beat")
        clock.postDelayed({
            act.wait(KEY)
            act.load.execute {
                val r = JSONObject(NativeNook.mineStep(beat))
                act.ui.post {
                    if (e != epoch || act.isDestroyed) return@post
                    if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                    // 送的這段時間他可能又打了字：照現在的樣子畫，不照送出那刻的
                    got(JSONObject(NativeNook.mineView()))
                }
            }
        }, n.optLong("ms"))
    }

    fun page(): View {
        drawn = kind()
        fill = null
        val name = if (drawn == "list") "我的晶片" else j.optJSONObject("chip")?.optString("name")?.trim()?.ifEmpty { null } ?: "我的晶片"
        val title = act.title(name, true)
        val saved = small("").apply { setPadding(dp(8), 0, dp(12), 0) }
        val bar = act.topBar(act.iconButton(R.drawable.ic_chevron_left, "返回", col(R.color.fg)) { back() }, title, saved)
        if (drawn == "list") { saved.visibility = View.GONE; return act.keepPage("$KEY-list", bar, *listOfNotNull(bad()).toTypedArray(), act.narrow(list(), 720)) }
        val c = j.optJSONObject("chip") ?: run {
            saved.visibility = View.GONE
            return act.keepPage(KEY, bar, bad() ?: act.say(KEY, "載入中…") { go("again") })
        }
        val b = boxes ?: boxes(c).also { boxes = it }
        val tabs = Block { t -> act.sideRow(objs(t.optJSONArray("tabs")).map(::tab)) }
        val note = Block { x -> stack().apply { if (x.optBoolean("clash")) put(clash(), 8); bad()?.let { put(it) } } }
        val parts = mutableListOf<() -> Unit>()
        val body = if (drawn == "code") code(b, parts) else stage(b, parts)
        fill = {
            j.optJSONObject("chip")?.let { n ->
                title.text = n.optString("name").trim().ifEmpty { "我的晶片" }
                val s = act.str(n, "saved")?.takeIf { !n.optBoolean("clash") } ?: ""
                saved.text = s; saved.setTextColor(if (s.isEmpty() || s == "存好了" || s == "存檔中…") col(R.color.muted) else act.tone("warn"))
                tabs.set(JSONObject().put("tabs", n.optJSONArray("tabs")))
                note.set(JSONObject().put("clash", n.optBoolean("clash")).put("bad", j.opt("bad")))
                sync(b, n); parts.forEach { it() }
            }
        }
        fill?.invoke()
        return act.keepPage("$KEY-$drawn", bar, tabs, note, body)
    }

    /** 內容一樣就不動的一塊 */
    private inner class Block(private val make: (JSONObject) -> View?) : LinearLayout(act) {
        private var was: String? = null

        init { orientation = VERTICAL }

        fun set(v: JSONObject) {
            val s = v.toString()
            if (s == was) return
            was = s; removeAllViews()
            make(v)?.let { addView(it, LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
        }
    }

    private fun tab(t: JSONObject): View {
        val mark = act.str(t, "mark")
        return act.chip(t.optString("name"), t.optBoolean("on")) { go("tab", t.optString("key")) }.apply {
            if (mark != null) text = android.text.SpannableStringBuilder(text).apply {
                val at = length
                append("  $mark")
                setSpan(android.text.style.ForegroundColorSpan(act.tone(t.optString("tone"))), at, length, 0)
                setSpan(android.text.style.RelativeSizeSpan(.86f), at, length, 0)
            }
        }
    }

    /** 上一步沒成：為什麼、再試一次 */
    private fun bad(): View? {
        val list = j.optString("error").takeIf { !j.optBoolean("in") && j.optString("at") == "fail" }?.let { "清單讀不到：$it" }
        val why = act.str(j, "bad") ?: list ?: return null
        return stack().apply {
            setPadding(dp(16), dp(8), dp(16), 0)
            put(small(why, act.tone("warn")))
            put(act.button("再試一次", false) { go("again") }.apply { setPadding(0, 0, dp(14), 0) }, 0, WRAP_CONTENT)
        }
    }

    /** 別台也改過：留哪一份 */
    private fun clash() = stack().apply {
        setPadding(dp(16), 0, dp(16), dp(4))
        put(act.text("這顆在別的地方也改過了。選一份留下來，另一份會不見", 15f, col(R.color.fg)))
        put(act.sideRow(listOf(act.soft("用那邊的") { go("theirs") }, act.soft("用這台的") { go("ours") }), 0, 8), 4)
    }

    // ---- 清單 ----

    private fun list(): View = stack().apply {
        setPadding(dp(16), 0, dp(16), dp(24))
        val chips = objs(j.optJSONArray("chips"))
        if (chips.isEmpty() && j.optString("at") in listOf("idle", "wait")) {
            put(act.say(KEY, "載入中…") { go("again") }.apply { setPadding(0, dp(8), 0, 0) })
            return@apply
        }
        chips.forEach { c -> put(one(c)) }
        put(act.text("開一顆新的", 16f, col(R.color.fg), true), if (chips.isEmpty()) 8 else 24)
        val full = j.optBoolean("full")
        put(small(if (full) "最多 ${chips.size} 顆，要再開先刪掉一顆" else "從範例開始會先複製一份，怎麼改都不會動到範例"), 4)
        val new = listOf("" to "空白") + objs(j.optJSONArray("from")).map { it.optString("key") to it.optString("name") }
        put(LlmMap.Wrap(act, dp(8)).apply {
            new.forEach { (k, s) -> addView(act.soft(s) { go("new", k) }.apply { if (full) { isEnabled = false; alpha = .4f } }) }
        }, 8)
    }

    private fun one(c: JSONObject): View {
        val id = c.optString("id")
        val ask = drop == id
        val words = stack().apply {
            put(act.text(c.optString("name"), 16f, col(R.color.fg), true))
            put(if (ask) small("刪掉就找不回來", act.tone("warn")) else small(c.optString("line")), 2)
        }
        return LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(64); background = act.ripple(8)
            addView(words, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (ask) {
                addView(act.button("刪掉", false) { drop = null; go("drop", id) }.apply { setTextColor(act.tone("warn")) })
                addView(act.button("留著", false) { drop = null; redraw() }.apply { setTextColor(col(R.color.fg)) })
            } else addView(act.iconButton(R.drawable.ic_x, "刪除「${c.optString("name")}」", size = 18) { drop = id; redraw() })
            setOnClickListener { drop = null; go("enter", id) }
        }
    }

    // ---- 一顆 ----

    private fun line(hint: String, what: String, value: String) = EditText(act).apply {
        this.hint = hint; isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
        background = act.round(8, act.tone("panel")); setPadding(dp(12), 0, dp(12), 0); minHeight = dp(44)
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setText(value)
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun afterTextChanged(e: Editable?) { if (!filling) go(what, e.toString()) }
        })
    }

    private fun number(label: String, value: String) = EditText(act).apply {
        isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); gravity = Gravity.CENTER; contentDescription = label
        background = act.round(8, act.tone("panel")); setPadding(dp(8), 0, dp(8), 0); minHeight = dp(44); minWidth = dp(64)
        inputType = InputType.TYPE_CLASS_NUMBER; imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setText(value); setSelectAllOnFocus(true)
    }

    private fun boxes(c: JSONObject) = Boxes(
        line("名字", "name", c.optString("name")), line("例如 counter", "top", c.optString("top")), line("沒有就留空", "clock", act.str(c, "clock") ?: ""),
        number("第幾拍", "0"), number("撥成多少", "1"), CodeBox(act, c.optString("code")) { if (!filling) go("code", it) },
    )

    /** 草稿從外面換掉了（用那邊的、接回上次沒存的）：框跟著換 */
    private fun sync(b: Boxes, c: JSONObject) {
        filling = true
        for ((e, v) in listOf(b.name to c.optString("name"), b.top to c.optString("top"), b.clock to (act.str(c, "clock") ?: ""), b.code.edit to c.optString("code")))
            if (e.text.toString() != v) e.setText(v)
        filling = false
        b.code.numbers(c.optJSONArray("marks"))
    }

    private fun View.free() = apply { (parent as? ViewGroup)?.removeView(this) }

    /** 寫程式：程式、錯在哪、設定和接腳；寬的時候設定放右邊 */
    private fun code(b: Boxes, parts: MutableList<() -> Unit>): View {
        fun field(name: String, e: EditText) = stack().apply { put(small(name)); put(e.free(), 4) }
        val faults = Block { v -> strs(v.optJSONArray("faults")).takeIf { it.isNotEmpty() }?.let(::faults) }
        val ports = Block { v ->
            stack().apply {
                val all = v.optJSONArray("ports") ?: return@apply put(small("接腳跑過一次模擬或合成就會列在這裡"))
                put(small(if (v.optBoolean("ports_old")) "接腳（改之前的）" else "接腳"))
                for (i in 0 until all.length()) put(port(strs(all.optJSONArray(i))), 4)
            }
        }
        parts += { j.optJSONObject("chip")?.let { c ->
            faults.set(JSONObject().put("faults", c.opt("faults")))
            ports.set(JSONObject().put("ports", c.opt("ports")).put("ports_old", c.optBoolean("ports_old")))
        } }
        val left = stack().apply {
            put(b.code.view.free()); put(faults, 8)
            put(small("Verilog，最多 ${j.optJSONObject("chip")?.optInt("limit")} 行。改了自己會存；換一台打開是同一顆"), 8)
        }
        val right = stack().apply { put(field("名字", b.name)); put(field("最外層模組", b.top), 16); put(field("時脈那支腳", b.clock), 16); put(ports, 16) }
        if (act.roomW >= 840) return LinearLayout(act).apply {
            setPadding(dp(16), dp(12), dp(16), dp(24)); isBaselineAligned = false
            addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(right, LinearLayout.LayoutParams(dp(260), WRAP_CONTENT).apply { marginStart = dp(24) })
        }
        return stack().apply { setPadding(dp(16), dp(12), dp(16), dp(24)); put(left); put(right, 24) }
    }

    private fun port(c: List<String>) = LinearLayout(act).apply {
        c.forEachIndexed { i, s ->
            addView(act.text(s, 14f, col(if (i == 1) R.color.muted else R.color.fg)).apply { if (i == 0) typeface = Typeface.MONOSPACE; if (i == 2) gravity = Gravity.END },
                LinearLayout.LayoutParams(if (i == 0) 0 else dp(72), WRAP_CONTENT, if (i == 0) 1f else 0f))
        }
    }

    private fun mono(s: String, c: Int): TextView = act.text(s, 13f, c).apply { typeface = Typeface.MONOSPACE; setTextIsSelectable(true) }

    /** 哪一行錯什麼 */
    private fun faults(v: List<String>) = stack().apply {
        background = act.round(8, 0).apply { setStroke(dp(1), act.tone("warn")) }; setPadding(dp(12), dp(8), dp(12), dp(8))
        v.forEach { put(mono(it, col(R.color.fg)), 2) }
    }

    /** 模擬、合成、版圖：說明、設定、跑、結果 */
    private fun stage(b: Boxes, parts: MutableList<() -> Unit>): View {
        val set = Block { s -> if (s.optString("key") == "sim") pokes(b, s) else knobs(s) }
        val run = Block(::run)
        val out = Block(::result)
        parts += { j.optJSONObject("chip")?.optJSONObject("stage")?.let { s ->
            fun some(vararg k: String) = JSONObject().apply { k.forEach { put(it, s.opt(it)) } }
            set.set(some("key", "about", "pins", "pokes", "oops", "knobs").put("pin", pin))
            run.set(some("key", "say", "tone", "busy", "can", "why", "again", "errors", "log"))
            out.set(some("old", "open", "parts").put("shape", shape).put("no", noShape).put("opening", opening() != null))
        } }
        return act.narrow(stack().apply { setPadding(dp(16), dp(8), dp(16), dp(24)); put(set); put(run, 12); put(out, 8) }, 720)
    }

    private fun run(s: JSONObject): View = stack().apply {
        val key = s.optString("key")
        val go = if (s.optBoolean("busy")) act.soft("取消") { go("stop", key) }
        else act.button(if (s.optBoolean("again")) "再跑一次" else "跑一次", true) { go("run", key) }.apply { if (!s.optBoolean("can")) { isEnabled = false; alpha = .5f } }
        put(row(go), 0, WRAP_CONTENT)
        act.str(s, "say")?.let { put(act.text(it, 15f, act.tone(s.optString("tone"))), 6) }
        act.str(s, "why")?.let { put(small(it, act.tone("warn")), 4) }
        val errors = strs(s.optJSONArray("errors"))
        if (errors.isNotEmpty()) { put(faults(errors), 8); put(act.button("去改程式", false) { go("tab", "code") }.apply { setPadding(0, 0, dp(14), 0) }, 0, WRAP_CONTENT) }
        val log = strs(s.optJSONArray("log"))
        if (log.isNotEmpty()) put(mono(log.joinToString("\n"), col(R.color.muted)).apply { background = act.round(8, act.tone("panel")); setPadding(dp(12), dp(10), dp(12), dp(10)) }, 8)
    }

    /** 第幾拍把哪支輸入撥成多少 */
    private fun pokes(b: Boxes, s: JSONObject): View = stack().apply {
        put(small(s.optString("about")))
        val pins = strs(s.optJSONArray("pins"))
        put(small("輸入一開始都是 0，在這裡排第幾拍撥成多少"), 12)
        val beats = objs(s.optJSONArray("beats"))
        if (pins.isEmpty()) {
            if (beats.isNotEmpty()) put(beats(beats, s.optInt("few")), 4)
            return@apply put(small(if (beats.isEmpty()) "先照現在的跑一次，讀出接腳後就能排" else "先照這些跑一次，讀出接腳後就能再加"), 4)
        }
        val on = pin.takeIf { it in pins } ?: pins[0]
        if (pins.size > 1) put(act.sideRow(pins.map { p -> act.chip(p, p == on) { pin = p; fill?.invoke() } }, 0), 4)
        else put(act.text(on, 15f, col(R.color.fg)), 4)
        fun gap(x: View) = x.apply { layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8); marginEnd = dp(8) } }
        // 寬的接腳常打 16 進位，換成有字母的鍵盤
        val keys = if (on in strs(s.optJSONArray("wide"))) InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS else InputType.TYPE_CLASS_NUMBER
        if (b.value.inputType != keys) b.value.inputType = keys
        put(row(small("第"), gap(b.beat.free()), small("拍，撥成"), gap(b.value.free()), act.soft("加上去") {
            allBeats = true
            go("poke", "${b.beat.text.trim()} $on ${b.value.text.trim()}")
        }), 8)
        act.str(s, "oops")?.let { put(small(it, act.tone("warn")), 4) }
        if (beats.isNotEmpty()) put(beats(beats, s.optInt("few")), 8)
    }

    /** 排好的撥動很多拍時，展開看全部 */
    private var allBeats = false

    /** 排好的撥動：一拍一行，太多拍先列前幾拍 */
    private fun beats(all: List<JSONObject>, few: Int): View = stack().apply {
        (if (allBeats) all else all.take(few)).forEach { x ->
            val at = "第 ${x.optInt("at")} 拍"
            put(LinearLayout(act).apply {
                addView(small(at).apply { minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL }, LinearLayout.LayoutParams(dp(64), WRAP_CONTENT))
                addView(LlmMap.Wrap(act, dp(8)).apply {
                    objs(x.optJSONArray("sets")).forEach { p ->
                        val say = p.optString("say")
                        addView(act.chip("$say　✕", false) { go("unpoke", a = p.optDouble("i")) }.apply { contentDescription = "拿掉：$at $say" })
                    }
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            }, 4)
        }
        if (all.size > few) put(act.button(if (allBeats) "收起來" else "還有 ${all.size - few} 拍", false) { allBeats = !allBeats; fill?.invoke() }.apply { setPadding(0, 0, dp(14), 0) }, 0, WRAP_CONTENT)
    }

    /** 時脈週期、塞多滿 */
    private fun knobs(s: JSONObject): View = stack().apply {
        put(small(s.optString("about")))
        objs(s.optJSONArray("knobs")).forEach { k ->
            put(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(small(k.optString("name")), LinearLayout.LayoutParams(dp(64), WRAP_CONTENT))
                addView(act.sideRow(objs(k.optJSONArray("all")).map { p -> act.chip(p.optString("label"), p.optBoolean("on")) { go(k.optString("what"), a = p.optDouble("value")) } }, 0),
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            }, 4)
        }
    }

    /** 跑成的那次：打開的鈕、每一站的數字和圖 */
    private fun result(s: JSONObject): View? {
        val parts = objs(s.optJSONArray("parts"))
        val see = act.str(s, "open")
        if (s.isNull("old") || parts.isEmpty() && see == null) return null
        return stack().apply {
            put(act.text(if (s.optBoolean("old")) "結果（這是改之前的）" else "結果", 16f, col(R.color.fg), true), 16)
            if (see != null) {
                put(act.soft(see) { open(if (see == "看波形") "sim" else "synth") }, 8, WRAP_CONTENT)
                opening()?.let { put(it.apply { setPadding(0, dp(4), 0, 0) }) }
            }
            parts.forEach { p ->
                val key = p.optString("key")
                act.str(p, "title")?.let { put(act.text(it, 15f, col(R.color.fg), true), 24) }
                put(act.flowTable(objs(p.optJSONArray("rows")), false), 8)
                act.str(p, "pic")?.let { put(pic(it), 12) }
                strs(p.optJSONArray("notes")).forEach { put(small(it), 8) }
                val gds = act.str(p, "gds")
                if (gds != null && !p.optBoolean("shape")) put(act.soft(gds) { look(key) }, 8, WRAP_CONTENT)
                if (shape == key) put(if (noShape == null) act.say(SHAPE, "打開中…") { look(key) } else small(noShape!!, act.tone("warn")), 4)
                if (p.optBoolean("shape")) put(pic("layout"), 12)
            }
        }
    }

    private fun pic(kind: String) = FlowPic(act, kind, last, draw, { epoch }, NativeNook::minePng) {}

    /** 版圖開在那一站底下 */
    private fun look(key: String) {
        val (e, n) = epoch to ++shapes
        shape = key; noShape = null; last.remove("layout"); act.wait(SHAPE); fill?.invoke()
        act.load.execute {
            val r = JSONObject(NativeNook.mineOpen(key))
            act.ui.post {
                if (e != epoch || n != shapes || act.isDestroyed) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (r.has("chips")) shape = null else noShape = r.optString("error")
                got(JSONObject(NativeNook.mineView()))
            }
        }
    }

    private companion object {
        const val KEY = "chip-mine"
        const val SHAPE = "chip-mine-layout"
    }
}
