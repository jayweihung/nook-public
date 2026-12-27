package org.quarktech.nook

import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.content.res.ColorStateList
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.os.Build
import android.os.Message
import android.text.TextUtils
import android.util.LruCache
import android.view.DragEvent
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.inputmethod.EditorInfo
import android.webkit.WebChromeClient
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.Space
import android.widget.TextView
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.util.concurrent.Executors

/**
 * 熱門（熱門、影片、報告、在 App 裡播影片、聽歌）：狀態、規則、要寫的字都在 nook-jni 的 trend.rs（[NativeNook.trendDo]），
 * 這裡只畫、只轉達按了什麼。清單的 View 留著（換內容不會跳回頂）；播影片的 WebView 掛在 [NookActivity] 的根上，
 * 換頁不重掛，離開影片頁就縮成右下角的小播放器繼續播
 */
internal class Hot(private val act: NookActivity) {
    private companion object {
        const val REPORT_URL = "https://appassets.androidplatform.net/report"
        /** 影片頁掛的來源（nook_core::trend::YT_APP_ORIGIN）：YouTube 要 Referer；不會真的連出去 */
        const val YT = "https://org.quarktech.nook"
        val EMBED = Regex("https://www\\.youtube-nocookie\\.com/embed/[A-Za-z0-9_-]{11}(\\?.*)?")
        /** 到瀏覽器看、問 Natasha 時先停這邊的（回來不自動接著播，跟退到背景的 hold 不同） */
        const val PAUSE = """document.getElementById('v')?.contentWindow.postMessage('{"event":"command","func":"pauseVideo","args":[],"id":1,"channel":"widget"}','https://www.youtube-nocookie.com')"""
        val TABS = listOf("hot" to "熱門", "videos" to "影片", "reports" to "報告")
    }

    // 拿快照、送改動、問 YouTube 各要好幾秒：自己一條，不擋書的那條 net
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-hot") }
    /** 整頁要畫的（trend.rs 的 view）；null 是還沒開過 */
    private var v: JSONObject? = null
    private var loading = false
    /** 登出一次加一：上一個帳號的回來就丟掉 */
    private var epoch = 0
    /** 展開「更多」的卡（標題） */
    private val more = HashSet<String>()
    /** 在看影片頁（false 而還在播：小播放器） */
    var watching = false
        private set

    private val tab get() = v?.optString("tab") ?: "hot"
    private val player get() = v?.optJSONObject("player")
    private val openReport get() = v?.takeIf { tab == "reports" }?.optJSONObject("open")

    private fun arr(o: JSONObject?, k: String): List<JSONObject> = o?.optJSONArray(k)?.let { a -> (0 until a.length()).mapNotNull { a.optJSONObject(it) } } ?: emptyList()
    private fun str(o: JSONObject, k: String) = act.str(o, k)
    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun tone(k: String) = act.tone(k)

    // ---- 跟 Rust 說 ----

    private fun op(name: String, vararg kv: Pair<String, Any>) = JSONObject().put("op", name).put("tz", act.tz()).also { o -> kv.forEach { (k, x) -> o.put(k, x) } }.toString()

    /** 回的收下：過期就登出、錯誤跳一行、整頁的換上、有改動就排去送 */
    private fun take(j: JSONObject): JSONObject? {
        if (j.optBoolean("login")) { act.signOut("登入過期了，請重新登入"); return null }
        if (j.has("error")) { act.toast(j.optString("error")); return null }
        if (j.has("tab")) v = j
        else if (j.has("player")) v?.put("player", j.get("player"))
        if (j.optBoolean("push")) { act.ui.removeCallbacks(flushSoon); act.ui.postDelayed(flushSoon, 800) }
        str(j, "eval")?.let { web?.evaluateJavascript(it, null) }
        str(j, "toast")?.let(act::toast)
        return j
    }

    /** 不連網的動作：馬上做、重畫 */
    private fun go(name: String, vararg kv: Pair<String, Any>) = take(JSONObject(NativeNook.trendDo(op(name, *kv)))).also { fill(); act.hotBadge() }

    private fun online(name: String, vararg kv: Pair<String, Any>, on: java.util.concurrent.Executor = net, done: (JSONObject) -> Unit = {}) {
        val (o, e) = op(name, *kv) to epoch
        on.execute {
            val j = JSONObject(NativeNook.trendDo(o))
            act.ui.post {
                if (act.isDestroyed || e != epoch || !act.signedIn) return@post
                done(j)
                if (take(j) != null) { fill(); act.hotBadge() }
            }
        }
    }

    private val flushSoon = Runnable { online("flush") }

    private var loads = 0

    /** again：使用者按的，前面那次卡著也重拿，不排在它後面 */
    private fun load(again: Boolean = false) {
        if (loading && !again) return
        val n = ++loads
        loading = true; act.wait("hot"); fill()
        online("load", "here" to (act.tab == 3 && tab == "hot"), on = if (again) act.load else net) {
            if (n == loads) loading = false
            asked.removeAll(noPic); noPic.clear()
        }
    }

    /** 打開熱門頁：之前看過的畫淡、側欄數字歸零；太久沒拿就重拿 */
    fun opened() {
        go("opened")
        due()
    }

    private fun due() {
        val j = JSONObject(NativeNook.trendDo(op("due")))
        val old = deep()?.optString("text")
        v?.put("status", j.optJSONObject("status"))
        if (j.optBoolean("due")) load() else if (act.tab == 3) if (deep()?.optString("text") == old) fillStatus() else fill()
    }

    /** 深入查那一行：`{"text","red","mine"}` */
    private fun deep() = v?.optJSONObject("status")?.optJSONObject("deep")

    /** 深入查一題：先畫成查詢中，再送 */
    private fun ask(topic: String) {
        if (topic.isBlank()) return
        online("ask", "topic" to topic) { deep()?.let { d -> if (d.optBoolean("mine") && !d.optBoolean("red")) act.toast(d.optString("text")) } }
    }

    /** 在前景時每 30 秒看一次要不要重拿（各狀態多久拿一次在 trend.rs），狀態行的「5 分前」也跟著更新 */
    private val tick = object : Runnable {
        override fun run() { if (act.signedIn) due(); act.ui.postDelayed(this, 30_000) }
    }

    fun resume() { act.ui.removeCallbacks(tick); act.ui.post(tick) }
    fun pause() {
        act.ui.removeCallbacks(tick)
        if (web != null) take(JSONObject(NativeNook.trendDo(op("pause")))) // 影片看到哪先記
        if (act.signedIn) { act.ui.removeCallbacks(flushSoon); online("flush") }
    }

    /** 退到背景：影片先停（位置 pause 記了）；回來接著播。聽歌也一樣（站長在 Herdr 手機版說過先不要背景播） */
    /** 影片正在出聲（頁面回報的） */
    var loud = false; private set

    fun background(on: Boolean) {
        val w = web ?: return
        w.evaluateJavascript("window.nookSet && window.nookSet({hold: $on})", null)
    }

    /** 問 Natasha 時影片先停，不跟她搶聲音 */
    fun still() { web?.evaluateJavascript(PAUSE, null) }

    /** 登出、金鑰失效：Rust 那邊的狀態和檔由 sign_out、set_token(None) 清 */
    fun reset() {
        epoch++; v = null; loading = false; more.clear(); watching = false; rep = null
        act.ui.removeCallbacks(flushSoon)
        dropWeb()
        reportWeb?.loadUrl("about:blank")
        thumbs.evictAll(); asked.clear(); noPic.clear()
        lists.clear(); askBox = null
    }

    fun destroy() { dropWeb(); reportWeb?.destroy(); net.shutdown() }

    /** 側欄、選單的「熱門」後面：沒看過的幾筆、有沒有提示（報告好了、Reddit 被擋） */
    fun badge() = v?.optInt("badge") ?: 0
    fun alert() = v?.optBoolean("alert") ?: false

    // ---- 返回：影片 → 清單、報告 → 報告清單、影片和報告清單 → 熱門 ----

    fun canBack() = full != null || watching || (v != null && tab != "hot")

    fun back() {
        when {
            full != null -> chrome.onHideCustomView()
            watching -> { watching = false; act.render() }
            openReport != null -> closeReport()
            else -> { go("tab", "tab" to "hot"); act.render() }
        }
    }

    /** 給 Natasha 的「看得到什麼」：在哪個分頁、哪份報告、開著的影片（播到哪和字幕由 Rust 補） */
    fun here(j: JSONObject, notes: Boolean) {
        j.put("screen", "trend").put("tab", tab)
        openReport?.let { j.put("report", it.optString("name")) }
        if (notes || watching && player != null) j.put("video", true).put("notes", notes)
    }

    // ---- 畫面 ----

    /** 整頁：在看影片、開著報告、或清單 */
    fun page(): View {
        if (v == null) go("view")
        status = null; head = null
        return when {
            watching && player != null -> videoPage()
            openReport != null -> reportPage()
            else -> listPage()
        }
    }

    private var titles = emptyList<TextView>()
    private var status: LinearLayout? = null
    private var head: LinearLayout? = null
    private var notices: LinearLayout? = null
    /** 每個分頁一個清單，留著：捲到哪都還在 */
    private val lists = HashMap<String, Pair<ListView, Rows>>()
    private val heads = HashMap<String, LinearLayout>()
    private val tops = HashMap<String, LinearLayout>()

    private fun bare(s: String, c: Int = col(R.color.accent), onClick: () -> Unit) = text(s, 13f, c).apply {
        gravity = Gravity.CENTER; minHeight = dp(44); minWidth = dp(44); setPadding(dp(10), 0, dp(10), 0)
        background = act.ripple(22)
        setOnClickListener { onClick() }
    }

    private fun round(r: Int, c: Int) = GradientDrawable().apply { cornerRadius = dp(r).toFloat(); setColor(c) }

    private fun listPage() = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val tabs = TABS.map { (k, name) ->
            val on = k == tab
            text(name, if (on) 24f else 17f, col(if (on) R.color.fg else R.color.muted), on).apply {
                gravity = Gravity.CENTER_VERTICAL; minHeight = dp(48); setPadding(0, 0, dp(20), 0)
                setOnClickListener { lists[k]?.first?.setSelection(0); if (!on) { go("tab", "tab" to k); act.render() } }
            }
        }
        titles = tabs
        val pad = View(context).apply { layoutParams = LinearLayout.LayoutParams(0, 1, 1f) }
        val (list, _) = lists.getOrPut(tab) {
            val h = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(4)) }.also { heads[tab] = it }
            val rows = Rows()
            val top = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }.also { tops[tab] = it }
            ListView(act).apply {
                divider = null; clipToPadding = false; itemsCanFocus = true
                setPadding(0, 0, 0, dp(16))
                selector = ColorDrawable(Color.TRANSPARENT)
                descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS // 頁首的輸入框要拿得到焦點
                addHeaderView(top, null, false); addHeaderView(h, null, false); adapter = rows
            } to rows
        }
        // 分頁、狀態、提示、深入查都在清單最上面，跟著捲
        tops[tab]!!.apply {
            removeAllViews()
            addView(act.topBar(*tabs.toTypedArray(), pad, act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { load(true) }))
            status = LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(40); setPadding(dp(16), 0, dp(6), 0) }.also { x -> addView(x) }
            notices = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(12), 0, dp(12), 0) }.also { x -> addView(x) }
            if (tab == "reports") addView(askRow())
        }
        head = heads[tab]
        (list.parent as? ViewGroup)?.removeView(list)
        addView(list, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        fill()
    }

    /** 報告分頁最上面：打一題深入查。輸入框留著，打到一半切走再回來還在 */
    private var askBox: EditText? = null
    private var askGo: TextView? = null
    private fun askRow() = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL
        background = round(26, tone("card")); setPadding(dp(16), 0, dp(4), 0)
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), 0, dp(12), dp(6)) }
        val box = askBox ?: EditText(act).apply {
            hint = "想查清楚的一題"; isSingleLine = true; imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_EXTRACT_UI; background = null
            filters = arrayOf(android.text.InputFilter.LengthFilter(100)) // 後端最多收 100 字
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            setOnEditorActionListener { _, _, _ -> askSend(); true }
        }.also { askBox = it }
        (box.parent as? ViewGroup)?.removeView(box)
        addView(box, LinearLayout.LayoutParams(0, dp(48), 1f))
        addView(bare("深入查") { askSend() }.also { askGo = it })
    }

    private fun askSend() {
        val box = askBox ?: return
        if (askGo?.isEnabled == false || box.text.isBlank()) return
        ask(box.text.toString())
        box.setText(""); box.clearFocus()
        act.getSystemService(android.view.inputmethod.InputMethodManager::class.java).hideSoftInputFromWindow(box.windowToken, 0)
    }

    /** 深入查的按鈕：有一題在查就停用，正在查的那題寫「查詢中」 */
    private fun busy(b: TextView, busy: Boolean, name: String) = b.apply { text = name; isEnabled = !busy; alpha = if (busy) .5f else 1f }

    /** 重填清單頁的內容（View 留著，捲到哪不動） */
    private fun fill() {
        if (head == null || act.tab != 3) return
        val o = v ?: return
        fillStatus()
        lists[tab]?.first?.setPadding(0, 0, 0, dp(if (player == null) 16 else 208)) // 最後一項捲得到小播放器上面
        val n = o.optJSONObject("n")
        TABS.forEachIndexed { i, (k, name) -> titles.getOrNull(i)?.text = name + (n?.optInt(k)?.takeIf { it > 0 }?.let { " $it" } ?: "") }
        notices!!.apply {
            removeAllViews()
            for (x in arr(o, "notices")) addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL; background = round(ROW_R, col(R.color.panel)); setPadding(dp(14), 0, 0, 0)
                addView(View(context).apply { background = round(4, col(if (x.optString("key") == "reports") R.color.accent else R.color.warn)) }, LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(10) })
                val key = x.optString("key")
                addView(text(x.optString("text"), 13f, col(R.color.fg)).apply {
                    setPadding(0, dp(8), 0, dp(8))
                    if (key == "reports") setOnClickListener { go("tab", "tab" to "reports"); act.render() } else setTextIsSelectable(true)
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.iconButton(R.drawable.ic_x, "收起提示", size = 16) { go("done", "key" to key) })
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(6) })
        }
        fillHead(head!!, o)
        lists[tab]?.second?.set(rows(o))
    }

    private fun fillStatus() {
        val box = status ?: return
        val s = v?.optJSONObject("status") ?: return
        box.removeAllViews()
        val busy = loading || s.optBoolean("running")
        if (busy) box.addView(ProgressBar(act).apply { indeterminateTintList = ColorStateList.valueOf(col(R.color.accent)) }, LinearLayout.LayoutParams(dp(14), dp(14)).apply { rightMargin = dp(8) })
        box.addView(text(s.optString("text"), 12f, col(if (s.optBoolean("red")) R.color.bad else R.color.muted)).apply {
            val src = arr(v!!, "sources")
            if (src.isEmpty()) setTextIsSelectable(true) else {
                minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL
                setOnClickListener { AlertDialog.Builder(act).setTitle("各來源").setMessage(src.joinToString("\n") { x -> x.optString("text") + (str(x, "why")?.let { "：$it" } ?: "") }).setPositiveButton("好", null).show() }
            }
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        // 有問題的來源：一個寫名字，多個寫幾個；點左邊那句看全部和原因
        val off = arr(v!!, "sources").filter { it.optString("level") in setOf("stale", "bad") }
        if (tab == "hot" && off.isNotEmpty()) box.addView(dotText(
            off.singleOrNull()?.optString("text") ?: "${off.size} 個來源沒更新",
            col(if (off.any { it.optString("level") == "bad" }) R.color.bad else R.color.warn), 12f,
        ))
        // 叫家裡的 Mac 現在抓；↻ 只是重拿網站上的
        if (!s.optBoolean("running")) box.addView(bare("現在更新") { loading = true; act.wait("hot"); fillStatus(); online("run") { loading = false } })
    }

    /** 橫著捲的一排；重填時捲到哪留著 */
    private val rowX = HashMap<String, Int>()
    private fun strip(key: String, items: List<View>) = HorizontalScrollView(act).apply {
        isHorizontalScrollBarEnabled = false; clipToPadding = false; setPadding(dp(if (items.firstOrNull()?.background == null) 16 else 8), 0, dp(16), 0)
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(3), 0, dp(3))
            items.forEach { addView(it, (it.layoutParams as? LinearLayout.LayoutParams ?: LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)).apply { rightMargin = dp(2) }) }
        })
        val k = "$tab/$key"; val x = rowX[k] ?: 0
        post { scrollTo(x, 0); setOnScrollChangeListener { _, n, _, _, _ -> rowX[k] = n } }
    }

    private fun pill(c: JSONObject, name: String = "pick") = act.chip(c.optString("label") + if (c.optBoolean("busy")) " …" else "", c.optBoolean("on")) {
        go(name, "key" to c.optString("key")); lists[tab]?.first?.setSelection(0)
    }

    private fun fillHead(h: LinearLayout, o: JSONObject) {
        h.removeAllViews()
        val note = { s: String, c: Int -> h.addView(text(s, 13f, c).apply { setTextIsSelectable(true); setPadding(dp(16), dp(2), dp(16), dp(4)) }) }
        if (loading) h.addView(act.say("hot", "載入中…", quiet = true) { load(true) }) // 狀態列已經寫「載入中」，等久了才出聲
        else str(o, "note")?.let { h.addView(act.say("hot", it) { load(true) }) }
        val d = deep()?.takeIf { tab == "reports" || tab == "hot" && it.optBoolean("mine") }
        d?.let { note(it.optString("text"), col(if (it.optBoolean("red")) R.color.warn else R.color.muted)) }
        if (tab == "reports") askGo?.let { busy(it, d != null && !d.optBoolean("red"), if (d != null && !d.optBoolean("red")) "查詢中" else "深入查") }
        if (tab == "reports") return
        h.addView(strip("pick", arr(o, "chips").map { pill(it) }))
        arr(o, "subs").takeIf { it.isNotEmpty() }?.let { s -> h.addView(strip("sub", s.map { pill(it) })) }
        val mine = arr(o, "mine")
        // 我的主題和可能想看的排同一排：一個點進去篩、一個加進來
        val sug = arr(o, "suggest")
        fun label(x: String) = text(x, 12f, col(R.color.muted)).apply { setPadding(0, 0, dp(6), 0) }
        val mineRow = strip("mine", listOf(label("我的主題")) + mine.map { pill(it) } + act.iconButton(R.drawable.ic_plus, "加主題", size = 18) { addTopic() } +
            (if (sug.isEmpty()) emptyList() else listOf(label("可能想看")) + sug.map { x -> act.soft(x.optString("q")) { suggest(x) }.apply { contentDescription = "可能想看：" + x.optString("q") } }))
        val line = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(6), 0) }
        val menu = { items: List<JSONObject>, name: String -> items.firstOrNull { it.optBoolean("on") }?.let { on ->
            line.addView(act.dropdown(items[0].optString("label"), items.map { it.optString("key") to it.optString("label") }, on.optString("key")) { k -> go(name, "key" to k); lists[tab]?.first?.setSelection(0) })
        } }
        menu(arr(o, "sites"), "site"); menu(arr(o, "sorts"), "sort")
        if (!act.wide) line.addView(View(act), LinearLayout.LayoutParams(0, 1, 1f)) // 內螢幕跟主題同一排，不撐開
        o.optJSONArray("mutes")?.takeIf { it.length() > 0 }?.let { m -> line.addView(bare("不想看的 ${m.length()}", col(R.color.muted)) { mutes(m) }) }
        if (o.optBoolean("again") && player == null) line.addView(bare("接著上次聽", col(R.color.fg)) { play("", false, true) })
        if (o.optBoolean("listen")) line.addView(bare("連續播", col(R.color.fg)) { play("", true) })
        mine.firstOrNull { it.optBoolean("on") }?.optString("q")?.let { q ->
            line.addView(bare("拿掉這個主題", col(R.color.muted)) {
                AlertDialog.Builder(act).setMessage("拿掉主題「$q」？其他裝置上的也會拿掉").setPositiveButton("拿掉") { _, _ -> go("word", "q" to q, "on" to false) }.setNegativeButton("取消", null).show()
            })
        }
        // 內螢幕放得下：主題和排序同一排
        if (act.wide) h.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(mineRow, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(line)
        }) else { h.addView(mineRow); h.addView(line) }
        arr(o, "notes").forEach { note(it.optString("text"), col(if (it.optBoolean("red")) R.color.bad else R.color.muted)) }
    }

    private fun dotText(s: String, c: Int, size: Float, textColor: Int = col(R.color.muted)) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(View(context).apply { background = round(4, c) }, LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(6) })
        addView(text(s, size, textColor))
    }

    private fun copy(s: String) {
        act.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Nook", s))
        if (Build.VERSION.SDK_INT < 33) act.toast("已複製") // 13 起系統自己會說
    }

    private fun tell(title: String, s: String) {
        AlertDialog.Builder(act).setTitle(title).setMessage(s).setPositiveButton("好", null).setNeutralButton("複製") { _, _ -> copy("$title：$s") }.show()
    }

    private fun addTopic() {
        val video = tab == "videos"
        val box = EditText(act).apply {
            hint = if (video) "YouTube 搜尋的字" else "要追的題目"
            isSingleLine = true; imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
        }
        val add = { box.text.toString().trim().takeIf { it.isNotEmpty() }?.let { go("word", "q" to it, "on" to true) } }
        val d = AlertDialog.Builder(act).setTitle("加主題").setView(FrameLayout(act).apply { setPadding(dp(20), dp(8), dp(20), 0); addView(box) })
            .setPositiveButton("加") { _, _ -> add() }.setNegativeButton("取消", null).create()
        box.setOnEditorActionListener { _, _, _ -> add(); d.dismiss(); true }
        d.window?.setSoftInputMode(android.view.WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE)
        d.show(); box.requestFocus()
    }

    private fun suggest(x: JSONObject) {
        val q = x.optString("q")
        AlertDialog.Builder(act).setTitle(q).setMessage(x.optString("why"))
            .setPositiveButton("加主題") { _, _ -> go("word", "q" to q, "on" to true) }
            .setNegativeButton("不想看") { _, _ -> go("word", "q" to q, "on" to true, "mute" to true) }.show()
    }

    private fun mutes(m: JSONArray) {
        val qs = Array(m.length()) { m.getString(it) }
        AlertDialog.Builder(act).setTitle("不想看的（點一個拿回來）").setItems(qs) { _, i -> go("word", "q" to qs[i], "on" to false, "mute" to true) }.setNegativeButton("關", null).show()
    }

    // ---- 清單 ----

    /** 一列：種類和內容 */
    private fun rows(o: JSONObject): List<Pair<String, Any>> = buildList {
        arr(o, "reports").forEach { add("report" to it) }
        for (g in arr(o, "groups")) {
            str(g, "title")?.let { add("title" to it) }
            arr(g, "notes").forEach { add("note" to it) }
            // 內螢幕一半就有手機那麼寬：熱門卡片一排兩張，左右左右照順序
            if (tab != "videos" && act.roomW >= 680) arr(g, "rows").chunked(2).forEach { add("pair" to it) }
            else arr(g, "rows").forEach { add((if (tab == "videos") "video" else "card") to it) }
        }
        str(o, "empty")?.let { add("empty" to it) }
    }

    /** shortcut: 每列都現做、不回收舊的（卡片長短差很多，回收要一個個重填）；清單上千筆、捲動卡了再做回收 */
    private inner class Rows : BaseAdapter() {
        private var items: List<Pair<String, Any>> = emptyList()
        fun set(x: List<Pair<String, Any>>) { items = x; notifyDataSetChanged() }
        override fun getCount() = items.size
        override fun getItem(i: Int) = items[i]
        override fun getItemId(i: Int) = i.toLong()
        override fun getItemViewType(i: Int) = IGNORE_ITEM_VIEW_TYPE
        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val (k, x) = items[i]
            return when (k) {
                "title" -> act.heading(x as String)
                "note" -> (x as JSONObject).let { text(it.optString("text"), 12f, col(if (it.optBoolean("red")) R.color.bad else R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(6)) } }
                "empty" -> act.blank(if (tab == "reports") R.drawable.ic_notebook_pen else R.drawable.ic_flame, x as String)
                "pair" -> LinearLayout(act).apply {
                    isBaselineAligned = false
                    setPadding(dp(12), dp(5), dp(12), dp(5))
                    val cards = (x as List<*>).map { card(it as JSONObject) }
                    // 最後只剩一張：右邊空著，跟上面的對齊。空的那格也要 MATCH_PARENT：寫死高度的話整列照它，那張就看不到
                    for (n in 0..1) addView(cards.getOrNull(n) ?: Space(act), LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { if (n == 1) leftMargin = dp(10) })
                }
                // 卡片之間留白：外面包一層（ListView 的列不吃 margin）
                else -> FrameLayout(act).apply {
                    setPadding(dp(12), dp(5), dp(12), dp(5))
                    addView(when (k) { "video" -> video(x as JSONObject); "report" -> reportRow(x as JSONObject); else -> card(x as JSONObject) })
                }
            }
        }
    }

    private fun plate() = act.ripple(CARD_R, round(CARD_R, tone("card")))

    private fun star(on: Boolean, onClick: () -> Unit) =
        act.iconButton(if (on) R.drawable.ic_star_fill else R.drawable.ic_star, if (on) "取消收藏" else "收藏", col(if (on) R.color.accent else R.color.muted), 18, onClick)

    /** 站的色點：Rust 照後端的站清單給顏色名（series1–6），沒給的淡色 */
    private fun feedColor(c: String?) = c?.let { runCatching { tone(it) }.getOrNull() } ?: col(R.color.muted)

    private fun card(r: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = plate(); setPadding(dp(16), dp(2), 0, dp(4))
        val topic = r.optString("topic")
        fun line(view: View, top: Int) = addView(view, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top); rightMargin = dp(14) })
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(dotText(r.optString("line"), feedColor(str(r, "color")), 12f).apply { (getChildAt(1) as TextView).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END } }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(star(r.optBoolean("star")) { go("star", "topic" to topic) })
        })
        // 看過的標題變灰；整張變淡連按鈕都看不清楚
        line(text(topic, 17f, col(if (r.optBoolean("seen")) R.color.muted else R.color.fg), true).apply { setLineSpacing(0f, 1.12f) }, 0)
        val tags = listOfNotNull(str(r, "rise"), if (r.optBoolean("new")) "新進榜" else null, str(r, "momentum"), str(r, "sites"))
        if (tags.isNotEmpty()) line(text(tags.joinToString("　"), 12f, col(if (r.optBoolean("rising")) R.color.warn else R.color.accent), true), 5)
        val full = str(r, "full"); val comment = str(r, "comment"); val links = arr(r, "links")
        val opened = topic in more
        str(r, "why")?.let { line(text(it, 13f, col(R.color.muted)).apply { if (!opened) { maxLines = 3; ellipsize = TextUtils.TruncateAt.END } }, 5) }
        if (opened) {
            full?.let { line(text(it, 14f, col(R.color.fg)).apply { setLineSpacing(0f, 1.15f); setTextIsSelectable(true) }, 8) }
            // 熱門留言：左邊一條色線
            comment?.let {
                line(text(it, 13f, col(R.color.muted)).apply {
                    setPadding(dp(12), dp(2), 0, dp(2)); setTextIsSelectable(true)
                    background = LayerDrawable(arrayOf(ColorDrawable(col(R.color.accent)))).apply { setLayerWidth(0, dp(2)); setLayerGravity(0, Gravity.START or Gravity.FILL_VERTICAL) }
                }, 8)
            }
        } else str(r, "excerpt")?.let { line(text(it, 13f, col(R.color.muted)).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END }, 5) }
        for (a in arr(r, "also")) {
            line(dotText(a.optString("topic") + " · " + a.optString("line"), feedColor(str(a, "color")), 13f).apply {
                minimumHeight = dp(40)
                (getChildAt(1) as TextView).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
                str(a, "url")?.let { u -> setOnClickListener { act.openLink(u) } }
            }, 2)
        }
        if (opened) for (l in links) line(text(l.optString("label"), 14f, col(R.color.accent)).apply {
            maxLines = 1; ellipsize = TextUtils.TruncateAt.END; minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL
            setOnClickListener { act.openLink(l.optString("url")) }
        }, 0)
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text(str(r, "when") ?: "", 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            val n = str(r, "report"); val deep = r.optJSONObject("deep")
            if (n != null) addView(bare("看報告") { go("report", "name" to n); act.render() })
            else if (deep != null) addView(busy(bare("深入查", col(R.color.fg)) { ask(topic) }, deep.optBoolean("busy"), if (deep.optBoolean("this")) "查詢中" else "深入查"))
            // 問 Natasha 用三句話說明；那張卡的內容當資料帶過去（nook-core three_ask）
            r.optJSONObject("three")?.let { q -> addView(bare("三句話", col(R.color.fg)) { act.natGo(); act.natAsk(q.optString("ask"), q.optJSONArray("visible")) }) }
            if (full != null || comment != null || links.isNotEmpty()) addView(bare(if (opened) "收起" else "更多", col(R.color.muted)) { if (!more.remove(topic)) more.add(topic); fill() })
        })
        val u = str(r, "url")
        setOnClickListener { if (u != null) { act.openLink(u); if (!r.optBoolean("seen")) go("seen", "topic" to topic) } }
        setOnLongClickListener { copy(listOfNotNull(topic, u).joinToString("\n")); true }
        contentDescription = topic
    }

    private fun video(x: JSONObject) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL
        background = plate(); setPadding(dp(10), dp(10), 0, dp(10))
        val id = x.optString("id")
        val wide = act.wide
        addView(ImageView(context).apply {
            scaleType = ImageView.ScaleType.CENTER_CROP; clipToOutline = true; background = round(ROW_R, tone("hover"))
            setImageBitmap(thumb(id))
        }, if (wide) LinearLayout.LayoutParams(dp(176), dp(99)) else LinearLayout.LayoutParams(dp(128), dp(72)))
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL; setPadding(dp(12), 0, 0, 0)
            addView(text(x.optString("title"), 15f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
            str(x, "meta")?.let { addView(text(it, 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) }) }
            str(x, "found")?.let { addView(text(it, 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(2), 0, 0) }) }
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(star(x.optBoolean("star")) { go("star_video", "id" to id) })
        if (x.optBoolean("ok")) setOnClickListener { play(id, false) }
        contentDescription = x.optString("title")
    }

    private val thumbs = object : LruCache<String, Bitmap>(100) {
        override fun entryRemoved(evicted: Boolean, k: String, old: Bitmap, new: Bitmap?) { asked.remove(k) }
    }
    /** 拿過或正在拿的縮圖 */
    private val asked = HashSet<String>()
    /** 拿不到的縮圖：重新整理後再試（捲動時不一直打） */
    private val noPic = HashSet<String>()

    private fun thumb(id: String): Bitmap? {
        thumbs.get(id)?.let { return it }
        if (!asked.add(id)) return null
        val e = epoch
        act.pics.execute {
            val b = NativeNook.ytThumb(id)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            act.ui.post {
                if (act.isDestroyed || e != epoch) return@post
                if (b == null) noPic.add(id) else { thumbs.put(id, b); lists["videos"]?.second?.notifyDataSetChanged() }
            }
        }
        return null
    }

    // ---- 報告：agent 寫的 HTML。自己一個 WebView（沒有 bridge），關掉 JS，回應 header 帶 nook-core 的 REPORT_CSP；
    // 只回這一頁和 https 的圖，其他一律 404；連結交給系統瀏覽器 ----

    private var rep: JSONObject? = null
    private var reportWeb: WebView? = null

    private fun reportRow(r: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        minimumHeight = dp(60); gravity = Gravity.CENTER_VERTICAL; background = plate(); setPadding(dp(16), dp(10), dp(16), dp(10))
        addView(text(r.optString("title"), 16f, col(R.color.fg), true))
        str(r, "when")?.let { addView(text(it, 12f, col(R.color.muted)).apply { setPadding(0, dp(3), 0, 0) }) }
        setOnClickListener { go("report", "name" to r.optString("name")); act.render() }
    }

    private fun closeReport() {
        rep = null; reportWeb?.loadUrl("about:blank")
        go("report", "name" to ""); act.render()
    }

    /** 拿報告；拿過的不再拿（重載先把 rep 清掉） */
    private fun loadReport(name: String) {
        if (rep?.optString("name") == name) return
        val mine = JSONObject().put("name", name)
        rep = mine; act.wait("report")
        val e = epoch
        act.load.execute {
            val j = JSONObject(NativeNook.trendReport(name))
            act.ui.post {
                if (act.isDestroyed || e != epoch || rep !== mine) return@post
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                rep = j.put("name", name)
                if (act.tab == 3) act.render()
                if (j.has("html")) reportWeb?.loadUrl(REPORT_URL)
            }
        }
    }

    @Volatile private var reportTop = ""
    private fun reportPage(): View {
        val r = openReport!!
        val name = r.optString("name")
        loadReport(name)
        val head = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        head.addView(act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, "回報告清單", col(R.color.fg)) { closeReport() },
            act.title(r.optString("title"), true),
            act.iconButton(R.drawable.ic_refresh_cw, "重載報告") { rep = null; act.render() },
        ))
        reportTop = act.headCss(head)
        val j = rep!!
        if (!j.has("html")) head.addView(act.say("report", str(j, "error")?.let { "打不開報告：$it" } ?: "載入中…") { rep = null; act.render() })
        val w = reportWeb ?: WebView(act).apply {
            act.run { scaleText() }
            settings.javaScriptEnabled = false
            settings.allowFileAccess = false
            settings.allowContentAccess = false
            webViewClient = object : WebViewClient() {
                override fun shouldInterceptRequest(v: WebView, req: WebResourceRequest): WebResourceResponse? {
                    val u = req.url
                    if (req.isForMainFrame && u.toString() == REPORT_URL) {
                        val x = rep?.takeIf { it.has("html") } ?: return act.notFound()
                        return WebResourceResponse("text/html", "utf-8", 200, "OK",
                            mapOf("Content-Security-Policy" to x.optString("csp"), "Cache-Control" to "no-store"), ByteArrayInputStream((x.optString("html") + reportTop).toByteArray()))
                    }
                    // 圖照 CSP 的 img-src 讓 WebView 自己拿；其他都不給
                    return if (!req.isForMainFrame && u.scheme == "https") null else act.notFound()
                }
                // 網頁程序死了（記憶體不夠）：沒接的話整個 App 跟著閃退。重開這份報告
                override fun onRenderProcessGone(v: WebView, d: android.webkit.RenderProcessGoneDetail): Boolean {
                    if (reportWeb === v) { reportWeb = null; rep = null; act.render() }
                    act.drop(v)
                    return true
                }
                override fun shouldOverrideUrlLoading(v: WebView, req: WebResourceRequest): Boolean {
                    if (req.isForMainFrame && req.hasGesture()) act.openLink(req.url.toString())
                    return true
                }
            }
        }.also { reportWeb = it }
        return act.webPage(w, head)
    }

    // ---- 影片頁 ----

    /** 播一支；list：從這支（空的是第一支）開始把看著的收藏連續播；again：接著上次聽的那一串 */
    private fun play(id: String, list: Boolean, again: Boolean = false) {
        val j = take(JSONObject(NativeNook.trendDo(op("play", "id" to id, "listen" to list, "again" to again)))) ?: return
        watching = true
        show(j)
        act.render()
    }

    /** 上一首、下一首、跳到第幾首 */
    private fun step(to: Int, abs: Boolean = false) {
        val j = take(JSONObject(NativeNook.trendDo(op("step", "to" to to, "abs" to abs)))) ?: return
        if (j.has("html")) { show(j); repaint() }
    }

    /** 播放清單第 from 首搬到第 to 首；to 是 null 就拿掉 */
    private fun edit(from: Int, to: Int?) {
        val j = take(JSONObject(NativeNook.trendDo(if (to == null) op("queue", "from" to from) else op("queue", "from" to from, "to" to to)))) ?: return
        if (j.has("html")) show(j)
        repaint()
    }

    /** 載一支：頁面（Rust 填好的 yt.html）換掉，再去問 YouTube 字幕和預覽小圖 */
    private fun show(j: JSONObject) {
        val id = j.optString("id")
        (web ?: newWeb()).loadDataWithBaseURL("$YT/", j.optString("html"), "text/html", "utf-8", null)
        go("view")
        online("extra", "id" to id) { act.ui.post { repaint() } }
    }

    /** 畫面重建（換深淺色、字大小）、關掉再開：開著的影片記下來，建好後從同一秒接回；cold 是關掉再開，一律停著 */
    fun save(out: android.os.Bundle) { if (web != null) out.putBoolean("video", watching) }
    fun reopen(big: Boolean, cold: Boolean) {
        val j = take(JSONObject(NativeNook.trendDo(op("reopen", "cold" to cold)))) ?: return
        if (!j.has("html")) return // 沒有那支了
        watching = big; show(j); act.render()
    }

    private fun closeVideo() {
        watching = false
        go("close"); dropWeb(); act.render()
    }

    /** 影片頁下面那塊、小播放器的標題：只重填，不動 WebView */
    private fun repaint() { under?.let { fillUnder(it) }; fillMini() }

    /** 影片要蓋的那塊空位，和它下面那塊 */
    private var hole: View? = null
    private var under: LinearLayout? = null
    private var side: FrameLayout? = null
    private var titleLine: LinearLayout? = null

    private fun videoPage() = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        titleLine = act.topBar().also { addView(it) }
        hole = View(context).apply { addOnLayoutChangeListener { _, _, _, _, _, _, _, _, _ -> post { place() } } }
        // 寬的：重點和清單放影片右邊，影片才不會被擠小
        side = if (act.wide) FrameLayout(context) else null
        addView(LinearLayout(context).apply {
            addView(hole, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            side?.let { addView(it, LinearLayout.LayoutParams(dp(290), MATCH_PARENT)) }
        }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        under = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }.also { addView(it) }
        fillUnder(under!!)
    }

    private fun fillUnder(box: LinearLayout) {
        val p = player ?: return
        titleLine!!.apply {
            removeAllViews()
            addView(act.iconButton(R.drawable.ic_chevron_left, "回影片清單（縮小繼續播）", col(R.color.fg)) { back() })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(text(p.optString("title"), 16f, col(R.color.fg), true).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
                str(p, "channel")?.let { addView(text(it, 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }) }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(star(p.optBoolean("star")) { go("star_video", "id" to p.optString("id")); repaint() })
            addView(act.iconButton(R.drawable.ic_x, "關掉影片", size = 20) { closeVideo() })
        }
        box.removeAllViews()
        if (p.optBoolean("blocked")) box.addView(text("這支影片的主人不讓它在別的 App 裡播，用瀏覽器開來看", 13f, col(R.color.warn)).apply { setPadding(dp(16), dp(8), dp(16), 0) })
        val queue = arr(p, "queue")
        if (queue.isNotEmpty()) box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER
            addView(act.iconButton(R.drawable.ic_skip_back, "上一首", col(R.color.fg)) { step(-1) })
            addView(text("聽歌 ${p.optInt("at") + 1} / ${queue.size}", 13f, col(R.color.muted)))
            addView(act.iconButton(R.drawable.ic_skip_forward, "下一首", col(R.color.fg)) { step(1) })
            addView(text("音量", 12f, col(R.color.muted)).apply { setPadding(dp(12), 0, 0, 0) })
            addView(act.slider().apply {
                max = 100; progress = p.optInt("vol", 100); contentDescription = "音量"
                setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                    override fun onProgressChanged(b: SeekBar, n: Int, user: Boolean) { if (user) web?.evaluateJavascript("window.nookSet && window.nookSet({vol: $n})", null) }
                    override fun onStartTrackingTouch(b: SeekBar) {}
                    override fun onStopTrackingTouch(b: SeekBar) { take(JSONObject(NativeNook.trendDo(op("vol", "to" to b.progress)))) }
                })
            }, LinearLayout.LayoutParams(dp(120), dp(44)))
        })
        val id = p.optString("id")
        val busy = act.natNotes == id
        val glow = p.optBoolean("glow")
        box.addView(strip("video", listOf(
            act.soft("問這支影片") { act.natAskBox() },
            act.soft(if (busy) "整理中…" else p.optString("notes_label")) {
                val why = str(p, "notes_why")
                when { busy -> act.toast("Natasha 正在整理，好了會放在下面"); why != null -> act.toast(why); else -> askNotes() }
            }.apply { if (!p.isNull("notes_why") || busy) alpha = .55f },
            act.chip("背光", glow) { panel("glow", !glow) },
            act.iconButton(R.drawable.ic_external_link, "用瀏覽器開", size = 18) { still(); act.openLink(player?.optString("url") ?: p.optString("url")) },
        )))
        val note = str(p, "note")
        val open = p.optBoolean("notes_open")
        if (note != null && !act.natSheet) box.addView(bare(if (open) "收起重點" else "看重點", col(R.color.fg)) { panel("notesOpen", !open) }.apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(16), 0) }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        // 重點和接著播的：自己捲
        val body = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(12)) }
        if (note != null && open) body.addView(text(note, 14f, col(R.color.fg)).apply { setLineSpacing(0f, 1.25f); setTextIsSelectable(true); setPadding(0, 0, 0, dp(8)) })
        queue.forEachIndexed { i, q ->
            val on = i == p.optInt("at")
            val name = q.optString("title")
            val row = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL }
            if (queue.size > 1) row.addView(text("≡", 18f, col(R.color.muted)).apply {
                gravity = Gravity.CENTER; contentDescription = "拖著換順序：$name"
                // 按住把手就開始拖；放在哪一列就搬到那裡
                setOnTouchListener { _, e -> if (e.actionMasked == MotionEvent.ACTION_DOWN) row.startDragAndDrop(null, View.DragShadowBuilder(row), i, 0); true }
            }, LinearLayout.LayoutParams(dp(44), dp(44)))
            row.addView(text("${i + 1}. $name", 14f, col(if (on) R.color.accent else R.color.fg), on).apply {
                maxLines = 1; ellipsize = TextUtils.TruncateAt.END; gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44)
                setOnClickListener { if (!on) step(i, true) }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (queue.size > 1) row.addView(act.iconButton(R.drawable.ic_x, "從清單拿掉：$name", size = 16) { edit(i, null) })
            row.setOnDragListener { r, e ->
                val from = e.localState as? Int ?: return@setOnDragListener false
                when (e.action) {
                    DragEvent.ACTION_DRAG_ENTERED -> r.setBackgroundColor(col(R.color.line))
                    DragEvent.ACTION_DRAG_EXITED, DragEvent.ACTION_DRAG_ENDED -> r.background = null
                    DragEvent.ACTION_DROP -> { if (from != i) act.ui.post { edit(from, i) } }
                }
                true
            }
            body.addView(row)
        }
        val scroll = ScrollView(act).apply { addView(body) }
        side?.let { it.removeAllViews(); it.visibility = if (body.childCount > 0) View.VISIBLE else View.GONE; it.addView(scroll); return }
        // 她浮在下面時只剩上半：重點和清單先不放，影片才不會被擠沒
        if (body.childCount > 0 && !act.natSheet) box.addView(scroll, LinearLayout.LayoutParams(MATCH_PARENT, dp((act.resources.configuration.screenHeightDp * if (note != null && open) .34f else .22f).toInt())))
    }

    private fun panel(name: String, on: Boolean) { take(JSONObject(NativeNook.trendDo(op("panel", "name" to name, "on" to on)))); repaint() }

    /** 整理重點：整份字幕給 Natasha，寫好存成重點（Herdr 面板也看得到）；留在影片頁等 */
    private fun askNotes() {
        val j = take(JSONObject(NativeNook.trendDo(op("notes_ask")))) ?: return
        act.natNotesAsk(j.optString("id"), j.optString("ask"))
        repaint()
    }

    /** 她寫完了（null 是沒寫完、出錯、被打斷） */
    fun notesDone(id: String, s: String?) {
        val j = s?.let { take(JSONObject(NativeNook.trendDo(op("note_save", "id" to id, "text" to it)))) }
        act.toast(if (j?.optBoolean("saved") == true) "重點整理好了" else "這次沒整理出重點，沒有存")
        repaint()
    }

    // ---- 影片層：掛在 Activity 的根上，換頁不重掛 ----

    private var web: WebView? = null
    private var layer: LinearLayout? = null
    private var bar: LinearLayout? = null
    private var full: View? = null

    /** 影片頁時蓋在空位上；其他時候縮在右下角（Natasha 頁往上讓開輸入列） */
    fun place() {
        val l = layer ?: return
        val big = watching && act.tab == 3 && act.signedIn && !act.inBook
        val h = hole
        bar!!.visibility = if (big) View.GONE else View.VISIBLE
        val root = act.root
        val want = if (big) {
            if (h == null || !h.isAttachedToWindow || h.width == 0) return
            val (a, b) = IntArray(2).also { h.getLocationInWindow(it) } to IntArray(2).also { root.getLocationInWindow(it) }
            FrameLayout.LayoutParams(h.width, h.height, Gravity.TOP or Gravity.START).apply { leftMargin = a[0] - b[0] - root.paddingLeft; topMargin = a[1] - b[1] - root.paddingTop }
        } else if (act.natSheet || !act.inBook && (act.tab == 4 || act.tab == 6 && act.classroom.lesson.shown)) {
            // 下面是人物、念稿和輸入：放右上，最後幾句才看得到（上課也是）
            FrameLayout.LayoutParams(dp(180), dp(101 + 44), Gravity.TOP or Gravity.END).apply { rightMargin = dp(12); topMargin = dp(64) }
        } else FrameLayout.LayoutParams(dp(240), dp(135 + 44), Gravity.BOTTOM or Gravity.END).apply {
            rightMargin = dp(12 + act.natW)
            bottomMargin = act.bottomInset + dp(if (act.inBook) 84 else 12)
        }
        l.elevation = if (big) 0f else dp(8).toFloat()
        l.background = round(if (big) 0 else 14, if (big) Color.BLACK else col(R.color.panel))
        val now = l.layoutParams as? FrameLayout.LayoutParams
        if (now == null || now.width != want.width || now.height != want.height || now.gravity != want.gravity ||
            now.leftMargin != want.leftMargin || now.topMargin != want.topMargin || now.bottomMargin != want.bottomMargin) l.layoutParams = want
    }

    private fun fillMini() {
        val p = player ?: return
        bar?.apply {
            removeAllViews()
            addView(text(p.optString("title"), 12f, col(R.color.fg)).apply {
                maxLines = 2; ellipsize = TextUtils.TruncateAt.END; gravity = Gravity.CENTER_VERTICAL; setPadding(dp(10), 0, 0, 0)
                contentDescription = "回影片頁：" + p.optString("title")
                setOnClickListener { act.toVideo() }
            }, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            if (arr(p, "queue").isNotEmpty()) {
                addView(act.iconButton(R.drawable.ic_skip_back, "上一首", col(R.color.fg), 18) { step(-1) }, LinearLayout.LayoutParams(dp(44), dp(44)))
                addView(act.iconButton(R.drawable.ic_skip_forward, "下一首", col(R.color.fg), 18) { step(1) }, LinearLayout.LayoutParams(dp(44), dp(44)))
            }
            addView(act.iconButton(R.drawable.ic_x, "關掉影片", size = 20) { closeVideo() })
        }
    }

    /** 小播放器點回影片頁 */
    fun watch() { if (player != null) watching = true }

    @SuppressLint("SetJavaScriptEnabled")
    private fun newWeb(): WebView {
        val js = act.assets.open("yt.js").use { it.readBytes().toString(Charsets.UTF_8) }
        val early = WebViewFeature.isFeatureSupported(WebViewFeature.DOCUMENT_START_SCRIPT)
        val w = WebView(act).apply {
            setBackgroundColor(Color.BLACK)
            settings.apply {
                javaScriptEnabled = true
                allowFileAccess = false
                allowContentAccess = false
                setGeolocationEnabled(false)
                mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                mediaPlaybackRequiresUserGesture = false // 點了影片才會到這裡；聽歌要自己接下一首
                setSupportMultipleWindows(true)
                useWideViewPort = true // 照 yt.html 的 viewport：小播放器拉大時整頁不會跟著放大
            }
            // yt.js 由 App 注入：頁面自己的 CSP 不准任何腳本
            if (early) WebViewCompat.addDocumentStartJavaScript(this, js, setOf(YT))
            if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER))
                WebViewCompat.addWebMessageListener(this, "ipc", setOf(YT)) { _, msg, _, main, _ -> if (main) msg.data?.let(::heard) }
            webViewClient = object : WebViewClient() {
                // 頁面是 App 自己放的，不會經過這裡；主框架要去哪都擋，子框架只准播放器
                override fun shouldOverrideUrlLoading(v: WebView, r: WebResourceRequest) = r.isForMainFrame || !EMBED.matches(r.url.toString())
                override fun onPageFinished(v: WebView, url: String) { if (!early) v.evaluateJavascript(js, null) }
                override fun onRenderProcessGone(v: WebView, d: android.webkit.RenderProcessGoneDetail): Boolean { closeVideo(); act.toast("播放器當掉了，再點一次"); return true }
            }
            webChromeClient = chrome
        }
        bar = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL }
        layer = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL; clipToOutline = true; isClickable = true
            addView(w, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, dp(44)))
        }
        web = w
        act.root.addView(layer, 1, FrameLayout.LayoutParams(1, 1)) // 在頁面上面、選單把手下面；大小由 place 定
        return w
    }

    /** 影片頁送來的（白名單在 Rust）；播完、放不出來時接下一首 */
    private fun heard(body: String) {
        if (web == null) return
        // url 帶著播到第幾秒，每 5 秒就變：不算，免得拖到一半整塊重畫
        val face = { player?.let { JSONObject(it.toString()).apply { remove("url") }.toString() } }
        val was = face()
        val j = take(JSONObject(NativeNook.trendDo(op("ytmsg", "body" to body)))) ?: return
        if (j.has("loud")) loud = j.optBoolean("loud")
        j.optJSONObject("next")?.let { show(it) }
        if (face() != was) repaint()
    }

    private val chrome = object : WebChromeClient() {
        private var done: CustomViewCallback? = null
        override fun onShowCustomView(x: View, cb: CustomViewCallback) {
            if (full != null) return cb.onCustomViewHidden()
            done = cb
            full = FrameLayout(act).apply { setBackgroundColor(Color.BLACK); isClickable = true; addView(x, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)) }
            // 加在 root 上面一層：root 會避開相機孔，全螢幕要蓋滿
            (act.window.decorView as ViewGroup).addView(full, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            act.window.insetsController?.hide(WindowInsets.Type.systemBars())
            act.syncBack()
        }
        override fun onHideCustomView() {
            val f = full ?: return
            full = null
            (f as ViewGroup).removeAllViews()
            (act.window.decorView as ViewGroup).removeView(f)
            act.window.insetsController?.show(WindowInsets.Type.systemBars())
            done?.onCustomViewHidden(); done = null
            act.syncBack()
        }
        // 播放器要開新視窗（看原片）：不開，改用瀏覽器開 App 自己組的網址
        override fun onCreateWindow(v: WebView, dialog: Boolean, gesture: Boolean, msg: Message): Boolean {
            if (gesture) str(JSONObject(NativeNook.trendDo(op("newwindow"))), "url")?.let(act::openLink)
            return false
        }
    }

    /** 關掉影片：WebView 丟掉，播放器放的 cookie、快取也不留 */
    private fun dropWeb() {
        chrome.onHideCustomView()
        val w = web ?: return
        web = null; loud = false
        act.root.removeView(layer); layer = null; bar = null; hole = null; under = null; side = null; titleLine = null
        (w.parent as? ViewGroup)?.removeView(w)
        w.clearCache(true)
        w.destroy()
        android.webkit.CookieManager.getInstance().removeAllCookies(null)
    }
}
