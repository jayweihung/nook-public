package org.quarktech.nook

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Rect
import android.os.ParcelFileDescriptor
import android.provider.OpenableColumns
import android.text.InputType
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ScrollView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * LLM 頁的「跑自己的模型」：選訓練程式存的三個檔，在這支手機上寫字，看每一步的機率和注意力。
 * 讀檔、算、字和數字都在 Rust（nook-core llm/own.rs，電腦版同一份），這裡只畫。
 * 一欄往下排：模型、開頭和生成、寫出來的（多快、佔多少記憶體）、每一步（點一步展開）。內螢幕置中不拉太寬。
 */
internal class LlmRun(private val act: NookActivity) {
    /** NativeNook.llmOwnView */
    private var v = JSONObject()
    /** 讀檔、寫字都在這條執行緒（會算一陣子） */
    private val work = Executors.newSingleThreadExecutor()
    private var loading = false
    /** 上次選的檔讀不進來的原因（原本的模型還在） */
    private var loadErr: String? = null
    /** 寫字中：定時拿進度 */
    private var going = false
    /** 展開的那幾步 */
    private val open = HashSet<Int>()
    /** 每一步先列幾步：500 步一次全畫在手機上要好幾秒 */
    private var more = PAGE
    /** 注意力看第幾層、第幾頭（-1 是平均）；換一步也照用 */
    private var layer = 0
    private var head = -1
    private var n = 50
    private var temp = 80
    /** 開頭的輸入框留著重用：重畫不掉字 */
    private var box: EditText? = null
    private var modelBox: LinearLayout? = null
    private var askBox: LinearLayout? = null
    private var talkBox: LinearLayout? = null
    private var stepsBox: LinearLayout? = null

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold).apply { fontFeatureSettings = "tnum" }
    private fun JSONArray.each() = (0 until length()).map(::getJSONObject)
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun card() = stack().apply { background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14)) }
    private fun cardParams() = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(12), dp(16), 0) }
    private fun line() = View(act).apply { setBackgroundColor(col(R.color.line)) }
    private fun opt(o: JSONObject?, k: String) = if (o == null || o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }

    /** 登出：模型、寫的都丟掉 */
    fun reset() {
        NativeNook.llmOwnDo("stop", 0, 0, 0); NativeNook.llmOwnDo("close", 0, 0, 0)
        open.clear(); more = PAGE; loadErr = null; layer = 0; head = -1; box?.setText("")
    }

    /** 整塊（頁首以下）：一欄往下排 */
    fun page(top: View): View {
        v = JSONObject(NativeNook.llmOwnView())
        val col = stack().apply { setPadding(0, 0, 0, dp(24)) }
        col.addView(card().also { modelBox = it }, cardParams())
        col.addView(card().also { askBox = it }, cardParams())
        col.addView(stack().also { talkBox = it }, cardParams())
        col.addView(stack().also { stepsBox = it }, cardParams())
        fillModel(); fillAsk(); fillTalk(); fillSteps()
        if (running()) ticking(0)
        return act.keepPage(KEY, top, if (act.wide) act.narrow(col, 720) else col)
    }

    private fun info() = v.optJSONObject("info")
    private fun talk() = v.optJSONObject("talk")
    private fun running() = talk()?.optBoolean("running") == true || going

    // ---- 模型 ----

    private fun fillModel() {
        val b = modelBox ?: return
        b.removeAllViews()
        val info = info()
        b.addView(text("跑自己的模型", 15f, col(R.color.fg), true))
        if (info == null) b.addView(text("選訓練程式存的三個檔：設定 config.json（設計台「複製 JSON」那份）、模型 model.safetensors、詞表 vocab.json，一次一起選。只在這支手機上算，不連網。", 13f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, 0) })
        loadErr?.let { b.addView(text(it, 14f, col(R.color.bad)).apply { setPadding(0, dp(8), 0, 0); setTextIsSelectable(true) }) }
        b.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(6), 0, 0)
            if (loading) addView(text("讀檔中…", 14f, col(R.color.muted)))
            else addView(act.button(if (info == null) "選檔" else "換一個模型", info == null) { pick() }.apply { isEnabled = !running(); alpha = if (running()) .4f else 1f })
        })
        if (info == null) return
        b.addView(text(info.getString("files"), 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, dp(8)) })
        b.addView(text(info.getString("params"), 28f, col(R.color.fg), true))
        b.addView(text("個參數 · ${info.getString("vocab")}", 13f, col(R.color.muted)).apply { setPadding(0, 0, 0, dp(6)) })
        fun rows(title: String, list: JSONArray) {
            b.addView(text(title, 14f, col(R.color.fg), true).apply { setPadding(0, dp(12), 0, dp(2)) })
            list.each().forEachIndexed { i, r ->
                if (i > 0) b.addView(line(), LinearLayout.LayoutParams(MATCH_PARENT, 1))
                b.addView(LinearLayout(act).apply {
                    gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(40); isBaselineAligned = false
                    addView(stack().apply {
                        addView(text(r.getString("name"), 14f, col(R.color.fg)))
                        opt(r, "plain")?.let { addView(text(it, 12f, col(R.color.muted))) }
                    }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(text(r.getString("value"), 14f, col(R.color.fg), true).apply { gravity = Gravity.END; setPadding(dp(8), 0, 0, 0) })
                })
            }
        }
        rows("設定", info.getJSONArray("settings"))
        rows("記憶體", info.getJSONArray("memory"))
    }

    /** 系統的檔案選擇器，可以一次選好幾個（不用權限，只拿得到選的那幾個） */
    private fun pick() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true)
        try {
            @Suppress("DEPRECATION") act.startActivityForResult(i, REQ_PICK)
        } catch (e: ActivityNotFoundException) { act.toast("這支手機沒有可以選檔的地方") }
    }

    /** 選檔回來（onActivityResult 轉過來）：fd 交給 Rust 讀、Rust 關 */
    fun back(code: Int, data: Intent?) {
        if (code != Activity.RESULT_OK) return
        val clip = data?.clipData
        val uris = if (clip != null) (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } else listOfNotNull(data?.data)
        // 只收別的 App 給的：file:// 可以指到自己的私人檔
        val list = uris.filter { it.scheme == "content" }.take(MAX_FILES)
        if (list.isEmpty()) return
        loading = true; loadErr = null; redraw()
        work.execute {
            val fds = ArrayList<Int>()
            val j = try {
                val files = JSONArray()
                for (u in list) {
                    var name = "?"; var size = 0L
                    act.contentResolver.query(u, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                        if (c.moveToFirst()) { name = c.getString(0) ?: "?"; if (!c.isNull(1)) size = c.getLong(1) }
                    }
                    val fd = act.contentResolver.openFileDescriptor(u, "r")?.detachFd() ?: throw java.io.IOException("開不了 $name")
                    fds.add(fd)
                    files.put(JSONObject().put("name", name).put("fd", fd).put("size", size))
                }
                fds.clear() // 交出去了，Rust 關
                JSONObject(NativeNook.llmOwnOpen(files.toString()))
            } catch (e: Exception) {
                fds.forEach { runCatching { ParcelFileDescriptor.adoptFd(it).close() } }
                JSONObject().put("error", "讀不到選的檔：${e.message}")
            }
            act.ui.post {
                loading = false
                loadErr = if (j.has("error")) j.getString("error") else null
                if (!j.has("error")) { v = j; open.clear(); more = PAGE; layer = 0; head = -1 }
                // 讀模型檔前已經放掉原本的（不兩份同時佔著）：畫面也拿掉
                else if (j.optBoolean("dropped")) { v = JSONObject(); open.clear(); head = -1 }
                redraw()
            }
        }
    }

    // ---- 開頭和生成 ----

    private fun fillAsk() {
        val b = askBox ?: return
        b.removeAllViews()
        val info = info()
        b.visibility = if (info == null) View.GONE else View.VISIBLE
        if (info == null) return
        val most = info.getInt("most")
        b.addView(text("開頭", 14f, col(R.color.fg), true))
        val e = box ?: EditText(act).apply {
            inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI; maxLines = 4; textSize = 16f
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            contentDescription = "開頭"
            // 鍵盤出來後把框和「生成」捲到鍵盤上面（鍵盤動畫跑完才量得準，量兩次）
            setOnFocusChangeListener { f, has -> if (has) for (ms in longArrayOf(350, 750)) f.postDelayed({ aboveKeyboard(f) }, ms) }
            setOnClickListener { f -> f.postDelayed({ aboveKeyboard(f) }, 350) }
        }.also { box = it }
        (e.parent as? ViewGroup)?.removeView(e)
        e.hint = "從這裡接著寫，例如「${info.optString("start")}」"
        e.background = act.round(ROW_R, col(R.color.panel)); e.setPadding(dp(12), dp(10), dp(12), dp(10))
        b.addView(e, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(6) })
        b.addView(text("寫幾個 token", 13f, col(R.color.muted)).apply { setPadding(0, dp(10), 0, 0) })
        val lens = listOf(20, 50, 100, 200, 500).filter { it <= most }.ifEmpty { listOf(most) }
        if (n !in lens) n = lens.last()
        b.addView(act.sideRow(lens.map { k -> act.chip("$k", k == n) { n = k; fillAsk() } }, 0))
        b.addView(text("溫度", 13f, col(R.color.muted)).apply { setPadding(0, dp(6), 0, dp(4)) })
        b.addView(act.sideRow(listOf(act.segments(TEMPS.map { (k, s) -> k.toString() to s }, temp.toString()) { temp = it.toInt(); fillAsk() }), 0))
        val busy = running()
        b.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(10), 0, 0)
            addView(act.button(if (busy) "停" else "生成", true) { if (busy) NativeNook.llmOwnDo("stop", 0, 0, 0) else go() })
        })
    }

    /** 頁面墊了鍵盤高的底部留白，ScrollView 自己的 requestRectangleOnScreen 不算留白，所以自己捲 */
    private fun aboveKeyboard(f: View) {
        if (!f.hasFocus()) return
        var p = f.parent
        while (p != null && p !is ScrollView) p = p.parent
        val sv = p as? ScrollView ?: return
        val r = Rect(0, 0, f.width, f.height + dp(96))
        sv.offsetDescendantRectToMyCoords(f, r)
        val shown = sv.scrollY + sv.height - sv.paddingBottom
        if (r.bottom > shown) sv.smoothScrollBy(0, r.bottom - shown)
    }

    private fun go() {
        val prompt = box?.text?.toString() ?: ""
        box?.clearFocus()
        (act.getSystemService(android.view.inputmethod.InputMethodManager::class.java))?.hideSoftInputFromWindow(box?.windowToken, 0)
        going = true; open.clear(); more = PAGE
        val (want, t) = n to temp
        work.execute {
            val j = JSONObject(NativeNook.llmOwnGo(prompt, want, t))
            act.ui.post {
                going = false
                if (j.has("error")) act.toast(j.getString("error")) else v = j
                if (shown()) { fillAll() }
            }
        }
        ticking(60)
        fillAsk()
    }

    /** 寫字中每 150 毫秒拿一次進度，只換寫出來那塊。畫面重建（改字級）時 Rust 可能還在寫：照它說的 running 一直看到寫完 */
    private val tick = object : Runnable {
        override fun run() {
            if (!shown()) { if (going) act.ui.postDelayed(this, 150); return }
            v = JSONObject(NativeNook.llmOwnView())
            if (going || talk()?.optBoolean("running") == true) { fillTalk(); act.ui.postDelayed(this, 150) }
            else fillAll()
        }
    }

    /** 只留一條在跑 */
    private fun ticking(delay: Long) { act.ui.removeCallbacks(tick); act.ui.postDelayed(tick, delay) }

    private fun shown() = act.tab == Llm.TAB && talkBox?.isAttachedToWindow == true

    private fun fillAll() { fillModel(); fillAsk(); fillTalk(); fillSteps() }

    private fun redraw() { if (shown() || modelBox?.isAttachedToWindow == true) fillAll() }

    // ---- 寫出來的 ----

    private fun fillTalk() {
        val b = talkBox ?: return
        b.removeAllViews()
        val t = talk() ?: return
        val c = card()
        b.addView(c, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        val busy = t.optBoolean("running")
        c.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text("寫出來的", 15f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(text(if (busy) "寫了 ${t.getInt("count")} / ${t.getInt("want")}" else t.getString("how"), 12f, col(R.color.muted)).apply { gravity = Gravity.END })
        })
        opt(t, "error")?.let { c.addView(text(it, 14f, col(R.color.bad)).apply { setPadding(0, dp(8), 0, 0) }) }
        val prompt = t.optString("prompt"); val made = t.optString("made")
        if (prompt.isNotEmpty() || made.isNotEmpty()) c.addView(text("", 16f, col(R.color.fg)).apply {
            setPadding(0, dp(8), 0, dp(4)); setTextIsSelectable(!busy); setLineSpacing(0f, 1.15f)
            text = SpannableStringBuilder().apply {
                append(prompt); setSpan(ForegroundColorSpan(col(R.color.muted)), 0, length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                append(made)
                if (busy) append("▍")
            }
        })
        // 多快、佔多少：一行一個
        val facts = listOfNotNull(
            t.optJSONObject("speed")?.let { "${it.getString("rate")}（${it.getString("each")}）" },
            opt(t, "read"), opt(t, "kv"), opt(t, "end"))
        if (facts.isNotEmpty()) c.addView(line(), LinearLayout.LayoutParams(MATCH_PARENT, 1).apply { topMargin = dp(6); bottomMargin = dp(6) })
        facts.forEachIndexed { i, s -> c.addView(text(s, if (i == 0) 14f else 13f, col(if (i == 0 && t.has("speed") && !t.isNull("speed")) R.color.fg else R.color.muted), i == 0 && !t.isNull("speed")).apply { setPadding(0, dp(2), 0, dp(2)) }) }
        // 寫字中：最新一步的前幾名
        if (busy) t.optJSONObject("last")?.let { s ->
            c.addView(text("剛寫的「${s.getString("token")}」，原本的前幾名", 12f, col(R.color.muted)).apply { setPadding(0, dp(8), 0, dp(2)) })
            s.getJSONArray("top").each().forEach { c.addView(bar(it)) }
        }
        if (busy) stepsBox?.removeAllViews()
    }

    /** 一個候選：字、長條（跟第一名比）、機率；選到的用主色 */
    private fun bar(o: JSONObject) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(28)
        val on = o.optBoolean("picked")
        addView(text(o.getString("token"), 15f, col(if (on) R.color.accent else R.color.fg), on).apply { minWidth = dp(40); maxLines = 1 })
        addView(LinearLayout(act).apply {
            val w = o.getDouble("bar").toFloat().coerceIn(0f, 1f)
            addView(View(act).apply { background = act.round(3, if (on) col(R.color.accent) else act.tone("series1")); alpha = if (on) 1f else .55f }, LinearLayout.LayoutParams(0, dp(10), maxOf(w, .005f)))
            addView(View(act), LinearLayout.LayoutParams(0, 1, 1f - w))
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(text(o.getString("p"), 13f, col(R.color.muted)).apply { gravity = Gravity.END; minWidth = dp(56) })
    }

    // ---- 每一步 ----

    private fun fillSteps() {
        val b = stepsBox ?: return
        b.removeAllViews()
        val steps = talk()?.optJSONArray("steps") ?: return
        if (steps.length() == 0) return
        val c = card()
        b.addView(c, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        c.addView(text("每一步", 15f, col(R.color.fg), true))
        c.addView(text("寫每個字時，模型原本給的機率；點一步看前 10 名和注意力", 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, dp(6)) })
        val n = minOf(more, steps.length())
        for (i in 0 until n) {
            if (i > 0) c.addView(line(), LinearLayout.LayoutParams(MATCH_PARENT, 1))
            c.addView(step(steps.getJSONObject(i)))
        }
        val left = steps.length() - n
        if (left > 0) c.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(10), 0, 0)
            addView(act.button("再看 ${minOf(PAGE, left)} 步", false) { more += PAGE; fillSteps() })
            addView(text("還有 $left 步", 12f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) })
        })
    }

    /** 收起來：第幾步、寫的字、它的機率（長條）、其他前幾名；點一下在下面展開 */
    private fun step(s: JSONObject): View = stack().apply {
        val row = this
        val i = s.getInt("i")
        val on = i in open
        addView(stack().apply {
            minimumHeight = dp(48); background = act.ripple(ROW_R); setPadding(0, dp(6), 0, dp(6))
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text("${i + 1}", 12f, col(R.color.muted)).apply { minWidth = dp(32) })
                addView(text("「${s.getString("token")}」", 15f, col(R.color.fg), true).apply { maxLines = 1 })
                addView(LinearLayout(act).apply {
                    setPadding(dp(8), 0, dp(8), 0)
                    val w = s.getDouble("share").toFloat().coerceIn(0f, 1f)
                    addView(View(act).apply { background = act.round(3, col(R.color.accent)) }, LinearLayout.LayoutParams(0, dp(8), maxOf(w, .005f)))
                    addView(View(act), LinearLayout.LayoutParams(0, 1, 1f - w))
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(text(s.getString("p"), 13f, col(R.color.fg)).apply { gravity = Gravity.END; minWidth = dp(52) })
                addView(act.icon(if (on) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, col(R.color.muted), 16).apply { (layoutParams as? LinearLayout.LayoutParams)?.marginStart = dp(6) })
            })
            val others = s.getJSONArray("top").each().filter { !it.optBoolean("picked") }.joinToString(" · ") { "${it.getString("token")} ${it.getString("p")}" }
            if (others.isNotEmpty()) addView(text("其他：$others", 12f, col(R.color.muted)).apply { setPadding(dp(32), dp(2), 0, 0) })
            stateDescription = if (on) "已展開" else "點一下看前 10 名和注意力"
            // 只換這一步，不整串重畫
            setOnClickListener {
                if (!open.remove(i)) open.add(i)
                val p = row.parent as? ViewGroup ?: return@setOnClickListener
                val k = p.indexOfChild(row)
                p.removeViewAt(k); p.addView(step(s), k)
            }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        if (on) addView(detail(i), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(12) })
    }

    /** 展開：前 10 名原本的機率、抽的機率（有溫度才有）、注意力 */
    private fun detail(i: Int): View = stack().apply {
        val d = NativeNook.llmOwnDo("step", i, 0, 0)?.let(::JSONObject) ?: return@apply
        setPadding(dp(12), dp(4), 0, 0)
        addView(text("吃進「${d.getString("from")}」（第 ${d.getInt("pos") + 1} 個字）後，下一個字原本的機率（這一步 ${d.getString("took")}）", 12f, col(R.color.muted)))
        d.getJSONArray("before").each().forEach { addView(bar(it)) }
        d.optJSONArray("after")?.let { a ->
            addView(text(d.getString("how"), 12f, col(R.color.muted)).apply { setPadding(0, dp(8), 0, dp(2)) })
            a.each().forEach { addView(bar(it)) }
        } ?: addView(text(d.getString("how"), 12f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, 0) })
        addView(attention(i, d.getInt("layers"), d.getInt("heads")))
    }

    /** 注意力：選層、選頭（或平均），前面每個字照被看多少塗深淺 */
    private fun attention(i: Int, layers: Int, heads: Int): View = stack().apply {
        if (layer >= layers) layer = 0
        if (head >= heads) head = -1
        addView(text("注意力", 14f, col(R.color.fg), true).apply { setPadding(0, dp(10), 0, dp(2)) })
        addView(act.sideRow((0 until layers).map { l -> act.chip("第 ${l + 1} 層", l == layer) { layer = l; fillSteps() } }, 0))
        addView(act.sideRow((-1 until heads).map { h -> act.chip(if (h < 0) "平均" else "頭 ${h + 1}", h == head) { head = h; fillSteps() } }, 0))
        val a = NativeNook.llmOwnDo("look", i, layer, head)?.let(::JSONObject) ?: return@apply
        val tint = col(R.color.accent) and 0xFFFFFF
        addView(text("", 16f, col(R.color.fg)).apply {
            setPadding(0, dp(6), 0, dp(4)); setLineSpacing(dp(4).toFloat(), 1f); letterSpacing = .04f
            text = SpannableStringBuilder().apply {
                a.getJSONArray("cells").each().forEach { cell ->
                    val from = length
                    append(cell.getString("t"))
                    val k = (cell.getDouble("bar") * 0xCC).toInt().coerceIn(0, 0xCC)
                    if (k > 8) setSpan(BackgroundColorSpan(tint or (k shl 24)), from, length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                    append("\u2009")
                }
            }
            contentDescription = a.optString("say")
        })
        addView(text(a.optString("say"), 12f, col(R.color.muted)))
        val top = a.getJSONArray("top").each().joinToString(" · ") { "第 ${it.getInt("at")} 個「${it.getString("t")}」${it.getString("p")}" }
        if (top.isNotEmpty()) addView(text("看最多的：$top", 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, 0) })
    }

    companion object {
        /** 選模型檔回來（NookActivity.onActivityResult） */
        const val REQ_PICK = 45
        /** 一次最多收幾個檔（要的是三個） */
        private const val MAX_FILES = 8
        /** 捲到哪記在這個名字底下（NookActivity.scrolledTo） */
        private const val KEY = "llm-run"
        /** 每一步一次多列幾步 */
        private const val PAGE = 50
        /** 溫度 ×100、寫在按鈕上的字 */
        private val TEMPS = listOf(0 to "0（選最高）", 80 to "0.8", 120 to "1.2")
    }
}
