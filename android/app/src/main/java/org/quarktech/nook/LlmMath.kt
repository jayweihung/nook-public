package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.text.SpannableStringBuilder
import android.text.style.RelativeSizeSpan
import android.text.style.SubscriptSpan
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.SeekBar
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/** 互動圖播放時一步多久 */
private const val TICK = 400L

/** 小工具圖的顏色：底、字、淡字、線、強調、紅、藍 */
internal fun palette(act: NookActivity) = intArrayOf(act.tone("card"), act.col(R.color.fg), act.col(R.color.muted), act.col(R.color.line), act.col(R.color.accent), act.col(R.color.bad), act.col(R.color.blue))

/**
 * 數學課的互動（#1210，同電腦版 llm/math.rs）：先猜一句，每一段一張圖、幾支旋鈕、幾行數字，最下面是式子。
 * 圖、算式、字都在 Rust（nook-jni llm_math.rs），這裡只畫旋鈕、把手指交過去。撥的時候只換這塊，不重排整頁。
 */
internal class LlmMath(private val act: NookActivity) {
    private val draw = Executors.newSingleThreadExecutor()
    /** 每張圖上次畫好的：整頁重建時先放著，不會閃一下空白 */
    private val last = HashMap<Int, Bitmap>()
    private var key = ""

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.said(s, size, c, bold)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun strs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.optString(it) }
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })

    fun view(lesson: String, m: JSONObject): View = stack().apply {
        if (lesson != key) { key = lesson; last.clear() }
        act.str(m, "guess")?.let {
            put(text("先猜", 14f, col(R.color.fg), true)); put(text(it, 15f, col(R.color.fg)), 2)
        }
        val steps = strs(m.optJSONArray("steps"))
        val parts = objs(m.optJSONArray("parts"))
        val fills = ArrayList<(JSONObject) -> Unit>()
        /** Rust 回的新樣子：每一段的旋鈕、數字、圖一起換（一段撥了，別段可能跟著變） */
        // 會播的圖（換迴圈順序）：Rust 說在播，就隔一下叫它走一步；離開這一頁就停
        var tick: Runnable? = null
        var got: (JSONObject) -> Unit = {}
        got = { r: JSONObject ->
            objs(r.optJSONArray("parts")).forEachIndexed { i, p -> fills.getOrNull(i)?.invoke(p) }
            tick?.let { removeCallbacks(it) }
            if (r.optBoolean("playing")) {
                tick = Runnable { if (isAttachedToWindow) got(set("tick", 0.0)) }
                postDelayed(tick, TICK)
            }
        }
        // 還不會畫這種：說明照寫，不留空框
        for (i in 0 until maxOf(steps.size, parts.size)) {
            put(text(steps.getOrElse(i) { "" }, 14f, col(R.color.muted)), if (i == 0) 12 else 24)
            parts.getOrNull(i)?.let { put(part(i, it, got, fills), 8) }
        }
        val formula = m.optJSONArray("formula") ?: JSONArray()
        if (formula.length() > 0) put(text("式子", 14f, col(R.color.fg), true), 20)
        for (i in 0 until formula.length()) put(text("", 15f, col(R.color.fg)).apply { val r = formula.getJSONArray(i); text = line(r); contentDescription = aloud(r); Rich.fit(this) }, 4)
        // 播到一半離開再回來：停下來，按鈕回到「播放」（離開時計時已經斷了）
        if (parts.isNotEmpty()) got(set("pause", 0.0))
        if (parts.isNotEmpty()) put(act.soft("回到一開始") { got(JSONObject(NativeNook.mathDo("reset", "", 0, 0.0, 0.0, 0.0))) }, 8, WRAP_CONTENT)
    }

    /** 念給看不見的人聽的那一行 */
    private fun aloud(runs: JSONArray) = (0 until runs.length()).joinToString("") { act.aloud(runs.getJSONArray(it).getString(0)) }

    /** 一行式子：[[字,是不是下標]…]，下標縮小、往下放 */
    private fun line(runs: JSONArray) = SpannableStringBuilder().apply {
        for (i in 0 until runs.length()) {
            val r = runs.getJSONArray(i)
            val at = length
            append(act.said(r.getString(0)))
            if (r.getBoolean(1)) { setSpan(SubscriptSpan(), at, length, 0); setSpan(RelativeSizeSpan(.7f), at, length, 0) }
        }
    }

    private fun part(i: Int, p0: JSONObject, got: (JSONObject) -> Unit, fills: ArrayList<(JSONObject) -> Unit>) = stack().apply {
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(12), dp(12), dp(12), dp(12))
        val pic = Picture(i, got)
        val knobs = stack(); val lines = stack()
        put(pic); put(lines, 8); put(knobs, 4)
        var shape = ""
        var puts = listOf<(JSONObject) -> Unit>()
        val fill = { p: JSONObject ->
            val ks = objs(p.optJSONArray("knobs"))
            // 旋鈕換了一批（例如按了「旋轉」才有角度）才重建；正在拖的那支不能被換掉
            val now = ks.joinToString("|") { it.optString("t") + it.optString("key") }
            if (now != shape) { shape = now; knobs.removeAllViews(); puts = ks.map { k -> knob(k, knobs, ::set, got) } }
            ks.forEachIndexed { n, k -> puts[n](k) }
            say(lines, objs(p.optJSONArray("lines")))
            pic.contentDescription = objs(p.optJSONArray("lines")).joinToString("，") { it.optString("label") + " " + it.optString("value") }
            pic.redraw()
        }
        fills.add(fill); fill(p0)
    }

    /** 數字：名字在左、值在右；行數一樣就只換字 */
    internal fun say(box: LinearLayout, all: List<JSONObject>) {
        if (box.childCount != all.size) {
            box.removeAllViews()
            all.forEach { _ ->
                box.addView(LinearLayout(act).apply {
                    gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(28)
                    addView(text("", 14f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(text("", 15f, col(R.color.fg), true).apply { gravity = Gravity.END; fontFeatureSettings = "tnum"; setPadding(dp(8), 0, 0, 0) })
                })
            }
        }
        all.forEachIndexed { n, l ->
            val row = box.getChildAt(n) as LinearLayout
            (row.getChildAt(0) as android.widget.TextView).text = l.optString("label")
            (row.getChildAt(1) as android.widget.TextView).apply {
                text = l.optString("value")
                // 值是一整句時改由值占剩下的寬度折行，名字才不會被擠不見
                val long = text.length > 16
                row.getChildAt(0).layoutParams = LinearLayout.LayoutParams(if (long) WRAP_CONTENT else 0, WRAP_CONTENT, if (long) 0f else 1f)
                layoutParams = LinearLayout.LayoutParams(if (long) 0 else WRAP_CONTENT, WRAP_CONTENT, if (long) 1f else 0f)
                setTextColor(when (l.optString("tone")) { "good" -> act.tone("ok"); "bad" -> act.tone("warn"); else -> col(R.color.fg) })
            }
        }
    }

    private fun set(key: String, x: Double) = JSONObject(NativeNook.mathDo("set", key, 0, 0.0, x, 0.0))

    /** 一支旋鈕（實驗桌也用）：[set] 送出去、[got] 收新樣子；回的是換新值的那支。滑桿有 fine 的兩邊多 −＋，一格一格走 */
    internal fun knob(k: JSONObject, box: LinearLayout, set: (String, Double) -> JSONObject, got: (JSONObject) -> Unit): (JSONObject) -> Unit {
        val key = k.optString("key"); val label = k.optString("label")
        when (k.optString("t")) {
            "slide" -> {
                // 名字會跟著選到的換（softmax 拖到哪個字就是哪個字的分數）
                val name = text(label, 14f, col(R.color.fg))
                val value = text("", 14f, col(R.color.fg), true).apply { fontFeatureSettings = "tnum" }
                box.put(LinearLayout(act).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(name, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(value)
                }, 8)
                var held = false
                val lo = k.optDouble("lo"); val step = k.optDouble("step")
                val bar = act.slider().apply {
                    minimumHeight = dp(44)
                    setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                        override fun onProgressChanged(b: SeekBar, n: Int, user: Boolean) { if (user) got(set(key, lo + n * step)) }
                        override fun onStartTrackingTouch(b: SeekBar) { held = true }
                        override fun onStopTrackingTouch(b: SeekBar) { held = false }
                    })
                }
                val less = act.iconButton(R.drawable.ic_minus, "$label 小一格") { got(set(key, lo + (bar.progress - 1) * step)) }
                val more = act.iconButton(R.drawable.ic_plus, "$label 大一格") { got(set(key, lo + (bar.progress + 1) * step)) }
                if (k.optBoolean("fine")) box.put(LinearLayout(act).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(less); addView(bar, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(more)
                }) else box.put(bar)
                return { j ->
                    name.text = j.optString("label"); bar.contentDescription = name.text
                    value.text = j.optString("text"); bar.stateDescription = value.text
                    bar.max = maxOf(1, j.optInt("last"))
                    if (!held && bar.progress != j.optInt("at")) bar.progress = j.optInt("at")
                    less.isEnabled = bar.progress > 0; more.isEnabled = bar.progress < bar.max
                    less.alpha = if (less.isEnabled) 1f else .38f; more.alpha = if (more.isEnabled) 1f else .38f
                }
            }
            "pick" -> {
                val row = LlmMap.Wrap(act, act.dp(2)); val name = text(label, 14f, col(R.color.fg))
                // 名字和選項都短就排同一行，圖和旋鈕才看得到一起
                if (label.length in 1..8 && strs(k.optJSONArray("options")).sumOf { it.length } <= 12) box.put(LinearLayout(act).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(name); addView(row, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(12) })
                }, 4) else {
                    if (label.isNotEmpty()) box.put(name, 8)
                    box.put(row, 4)
                }
                // 選項也會跟著別的旋鈕換（雜湊能拆流、分散時不能），只看選了第幾個會留下舊的那批
                var had: Pair<Int, List<String>>? = null
                return { j ->
                    val now = j.optInt("at") to strs(j.optJSONArray("options"))
                    if (now != had) {
                        had = now; row.removeAllViews()
                        now.second.forEachIndexed { n, s -> row.addView(act.chip(s, n == now.first) { got(set(key, n.toDouble())) }) }
                    }
                }
            }
            else -> { // 連著的按鈕排同一行，放不下才換行；一顆一行會把圖擠出畫面
                val row = (box.getChildAt(box.childCount - 1) as? LlmMap.Wrap)?.takeIf { it.tag == "press" }
                    ?: LlmMap.Wrap(act, act.dp(8)).also { it.tag = "press"; box.put(it, 4) }
                // 按鈕的字會變（播放／停）：建一次，之後跟著換
                val button = act.soft(label) { got(set(key, 0.0)) }
                row.addView(button); return { j -> button.text = j.optString("label") }
            }
        }
    }

    /** Rust 畫的圖：寬是整欄、高照圖。按到抓得動的東西才擋住頁面的捲動 */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class Picture(private val at: Int, private val got: (JSONObject) -> Unit) : ImageView(act) {
        private var busy = false
        private var more = false
        private var held = false

        init {
            adjustViewBounds = true; minimumHeight = dp(120)
            last[at]?.let { setImageBitmap(it) }
            val d = act.resources.displayMetrics.density.toDouble()
            fun go(what: String, e: MotionEvent) = JSONObject(NativeNook.mathDo(what, "", at, width / d, e.x / d, e.y / d))
            val tap = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
                override fun onDown(e: MotionEvent) = true
                override fun onSingleTapUp(e: MotionEvent): Boolean { got(go("tap", e)); return true }
            })
            setOnTouchListener { _, e ->
                when (e.actionMasked) {
                    MotionEvent.ACTION_DOWN -> {
                        val r = go("down", e); held = r.optBoolean("grab")
                        if (held) { parent.requestDisallowInterceptTouchEvent(true); got(r) }
                    }
                    MotionEvent.ACTION_MOVE -> if (held) got(go("drag", e))
                    MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> if (held) { held = false; got(go("up", e)) }
                }
                tap.onTouchEvent(e)
                true
            }
        }

        fun redraw() {
            if (width <= 0) return
            if (busy) { more = true; return }
            busy = true; more = false
            val d = act.resources.displayMetrics.density.toDouble()
            val (w, mine) = width / d to key
            val colors = palette(act)
            draw.execute {
                val b = NativeNook.mathPng(at, w, d, colors)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                act.ui.post {
                    busy = false
                    if (act.isDestroyed || mine != key) return@post
                    if (b != null) { last[at] = b; setImageBitmap(b) }
                    if (more) redraw()
                }
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w != ow) post { redraw() }
        }
    }
}
