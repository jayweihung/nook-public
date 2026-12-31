package org.quarktech.nook

import android.content.ClipData
import android.content.ClipboardManager
import android.graphics.drawable.GradientDrawable
import android.os.Build
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import kotlin.concurrent.thread

/**
 * LLM 頁：模型設計台（同電腦版 llm.rs）。撥旋鈕，參數、記憶體、運算、速度馬上跟著變。
 * 算式和字都在 Rust（nook-jni llm.rs），這裡只畫。名字是技術名詞，旁邊淡一點的是白話；進階和訓練那兩組
 * 旋鈕預設收起。內螢幕左旋鈕右結果，各捲各的；外螢幕一欄，
 * 捲到看不到總參數時，最上面浮一條寫著它，撥下面的旋鈕也看得到數字在動。
 * 最上面一塊是 LLM 學習路（#1195，跟晶片頁的十二站同一套 Journey）：開一站時設計台擺成那站的起點，站頁的「看設計台這裡」用 [look] 畫。
 * 「送去訓練」那塊（#1195）：旋鈕這份送到家裡的訓練機，排隊、練到哪、取消、練好拿來寫字；每一步怎麼說在 Rust（nook_core::llm::train）。
 * 後端有 LLM 全圖時先畫全圖（LlmMap），設計台從全圖、課頁進來。
 */
internal class Llm(private val act: NookActivity) {
    private var v = JSONObject()
    /** 展開看式子的那幾列 */
    private val open = HashSet<String>()
    /** 預設收起的幾組旋鈕，打開了哪幾組 */
    private val unfold = HashSet<String>()
    /** 每次撥都重填的幾塊：起點下面那句、總參數、其他數字、說明不行的那塊 */
    private var top: LinearLayout? = null
    private var total: LinearLayout? = null
    private var facts: LinearLayout? = null
    private var alert: LinearLayout? = null
    private var knobs: LinearLayout? = null
    /** 浮在最上面那條（外螢幕才有） */
    private var strip: LinearLayout? = null
    /** 照捲到哪、行不行，決定那條要不要出來 */
    private var float: () -> Unit = {}
    /** 拖拉桿時只換這些字，拉桿本身不重做（手還按著） */
    private var words = emptyList<(JSONObject) -> Unit>()
    /** 正按著拉桿 */
    private var held = false
    private val run by lazy { LlmRun(act) }
    /** 送去訓練那塊、上次拿到的樣子（NativeNook.llmTrain） */
    private var train: LinearLayout? = null
    private var tv = JSONObject()
    /** 正在連網的那一步是第幾次（0 是沒有）；按了送出、取消就換一次，晚回來的丟掉 */
    private var trainPumping = 0
    private var trainPumps = 0
    /** 每秒重畫在跑（正在停、等 429 倒數） */
    private var ticking = false
    /** 拿來寫字：下載中；沒拿成的原因 */
    private var using = false
    private var trainNote: String? = null
    /** LLM 學習路六站 */
    private val journey: Journey = Journey(act, Journey.LLM, desk = ::look, answered = { map.answered() })
    /** 最上面是全圖和課頁（#1195，LlmMap）；後端還沒有全圖就照舊 */
    private val map: LlmMap = LlmMap(act, journey, ::look)

    /** 開著學習路的一站、全圖的一課，或從全圖切到設計台 */
    val shown get() = journey.shown || map.shown
    val deskOn get() = map.deskOn

    /** 關掉再開要回哪一課、哪一題 */
    fun at() = map.at()
    fun restore(s: String) = map.restore(s)

    /** 從晶片全圖點過來的一課 */
    fun openLesson(key: String, lab: String? = null) = map.openLesson(key, lab)
    fun backTo(key: String) = map.backTo(key)
    val chipOpen get() = map.chipOpen
    fun leaveChip() = map.leave()

    /** 返回：學習路的站頁回設計台；課頁、設計台回全圖 */
    fun close() = if (journey.shown) journey.back() else map.back()

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold).apply { fontFeatureSettings = "tnum" }
    private fun str(o: JSONObject, k: String) = act.str(o, k)
    private fun JSONArray.each() = (0 until length()).map(::getJSONObject)
    private fun JSONArray.words() = (0 until length()).map(::getString)
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    /** 選項裡的數字是名字的一部分（「Llama 3」「· 14,336」），不要被畫淡 */
    private fun whole(s: String) = s.replace(' ', '\u00a0')

    /** 登出：設計的那份、讀進來的模型都從頭 */
    fun reset() { NativeNook.llmDo("new", 0, 0); open.clear(); unfold.clear(); run.reset(); journey.reset(); map.reset(); mode = DESK; tv = JSONObject(); trainPumping = 0; using = false; trainNote = null }

    /** 選模型檔回來（NookActivity.onActivityResult 轉過來） */
    fun back(code: Int, data: android.content.Intent?) = run.back(code, data)

    /** 標題列：右邊切設計台、跑模型 */
    private fun head() = act.topBar(act.title("LLM"), View(act).apply { layoutParams = LinearLayout.LayoutParams(0, 1, 1f) },
        act.segments(listOf(DESK to "設計台", RUN to "跑模型"), mode) { mode = it; act.render() })

    fun page(): View {
        // 學習路的一站：設計台已經擺成那站的起點，站頁裡看那塊數字
        if (journey.shown) { strip = null; float = {}; top = null; total = null; facts = null; alert = null; knobs = null; train = null; return journey.page() }
        // 全圖、課頁；後端沒有全圖、切到設計台那頁才往下畫設計台
        map.tick()
        map.page()?.let { strip = null; float = {}; top = null; total = null; facts = null; alert = null; knobs = null; train = null; return it }
        if (mode == RUN) { strip = null; float = {}; train = null; return run.page(head()) }
        v = JSONObject(NativeNook.llmView())
        held = false; strip = null; float = {}
        val head = head()
        // 回全圖（回課頁）；全圖讀不到寫原因
        val back = map.bar()
        // 今天接著哪一站；後端還沒有這塊就沒有
        val today = journey.today()
        val at = v.getInt("start")
        val starts = act.chipRow(v.getJSONArray("starts").each().mapIndexed { i, s -> i.toString() to whole(s.getString("name")) }, at.toString()) {
            act.scrolledTo.remove(KEY); act.scrolledTo.remove(KEY + "2")
            NativeNook.llmDo("begin", it.toInt(), 0); act.render()
        }
        // 選到的那個在右邊看不到的地方：捲到中間
        starts.post { (starts.getChildAt(0) as LinearLayout).getChildAt(at)?.let { starts.scrollTo(it.left + it.width / 2 - starts.width / 2, 0) } }
        val top = stack().also { top = it }
        val total = stack().also { total = it }
        val facts = stack().also { facts = it }
        val alert = stack().also { alert = it }
        val knobs = stack().also { knobs = it }
        val train = stack().also { train = it }
        train.background = act.round(CARD_R, act.tone("card")); train.setPadding(dp(16), dp(14), dp(16), dp(14))
        tv = JSONObject(NativeNook.llmTrain())
        trainPump(); trainTick()
        total.background = act.round(CARD_R, act.tone("card")); total.setPadding(dp(16), dp(14), dp(16), dp(10))
        if (act.wide) {
            knobs.setPadding(dp(16), 0, dp(16), dp(24))
            val right = act.keepPage(KEY + "2", alert, train, total, facts)
            train.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(8), 0, dp(16), dp(12)) }
            total.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(8), 0, dp(16), 0) }
            alert.setPadding(dp(8), 0, dp(16), 0)
            facts.setPadding(dp(8), 0, dp(16), dp(24))
            fill()
            return stack().apply {
                addView(head); back?.let(::addView); today?.let(::addView); addView(starts); addView(top)
                addView(LinearLayout(act).apply {
                    isBaselineAligned = false
                    addView(act.keepPage(KEY, knobs), LinearLayout.LayoutParams(0, MATCH_PARENT, 44f))
                    addView(right, LinearLayout.LayoutParams(0, MATCH_PARENT, 56f))
                }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            }
        }
        knobs.setPadding(dp(16), 0, dp(16), 0)
        facts.setPadding(dp(16), 0, dp(16), dp(24))
        total.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), 0) }
        train.layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(12), dp(16), 0) }
        val page = act.scrollPage(*listOfNotNull(head, back, today, starts, top, total, train, knobs, facts).toTypedArray())
        val bar = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; isClickable = true
            background = GradientDrawable().apply { setColor(col(R.color.bg)); setStroke(1, col(R.color.line)) }
            setPadding(dp(16), dp(8), dp(16), dp(8)); visibility = View.GONE
        }.also { strip = it }
        float = {
            bar.visibility = if (v.isNull("bad") && page.scrollY < total.top + dp(56)) View.GONE else View.VISIBLE
            // 標題列（和它的選單鈕）還看得到時排在它下面，不蓋住；捲上去了才貼到最上面
            bar.translationY = maxOf(0, head.bottom - page.scrollY).toFloat()
        }
        fill()
        // 拖的時候上面那幾行變長變短，旋鈕不能從手指底下跑掉
        knobs.addOnLayoutChangeListener { _, _, t, _, _, _, was, _, _ -> if (held && t != was) page.scrollBy(0, t - was) }
        val y = act.scrolledTo[KEY] ?: 0
        page.post { page.scrollTo(0, y); float(); page.setOnScrollChangeListener { _, _, n, _, _ -> act.scrolledTo[KEY] = n; float() } }
        return FrameLayout(act).apply {
            addView(page, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(bar, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.TOP))
        }
    }

    /** 撥一格：旋鈕也重排（有的旋鈕能選幾格跟著別的變），捲到哪留著 */
    private fun turn(what: String, a: Int = 0, b: Int = 0) { v = JSONObject(NativeNook.llmDo(what, a, b)); fill() }

    /** 拖著拉桿：拉桿不重做，只換字和結果 */
    private fun drag(k: Int, i: Int) {
        v = JSONObject(NativeNook.llmDo("set", k, i))
        val ks = v.getJSONArray("knobs").each()
        words.forEachIndexed { n, f -> f(ks[n]) }
        fillResult()
    }

    private fun fill() { fillKnobs(); fillResult() }

    private fun fillResult() { fillTop(); fillTotal(); fillAlert(); fillFacts(); fillTrain(); float() }

    // ---- 送去訓練 ----

    /** 一句現在怎樣、送出和取消（取消一直擺著，沒在練時按不下去）、練完的數字、拿來寫字。設定是旋鈕那份，這裡沒有可以打字的地方 */
    private fun fillTrain() {
        val box = train ?: return
        box.removeAllViews()
        // 撥了旋鈕：能不能送、提醒那句跟著換
        val t = JSONObject(NativeNook.llmTrain()).also { tv = it }
        fun lp(top: Int) = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) }
        box.addView(text("送去訓練", 16f, col(R.color.fg), true))
        val good = t.optString("tone") == "good"
        val c = when (t.optString("tone")) { "good" -> R.color.ok; "bad" -> R.color.warn; else -> R.color.fg }
        box.addView(text(t.optString("say"), 14f, col(c), good).apply { setLineSpacing(0f, 1.2f) }, lp(6))
        val facts = t.optJSONArray("facts") ?: JSONArray()
        if (facts.length() > 0) box.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(act).apply {
                for (i in 0 until facts.length()) {
                    val f = facts.optJSONArray(i) ?: continue
                    addView(stack().apply {
                        addView(text(f.optString(0), 12f, col(R.color.muted)))
                        addView(text(f.optString(1), 15f, col(R.color.fg), true))
                    }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginEnd = dp(20) })
                }
            })
        }, lp(8))
        val busy = t.optBoolean("busy")
        str(t, "unusable")?.let { box.addView(text(it, 12f, col(R.color.muted)), lp(6)) }
        // 在跑、等 429 的時候上面那句已經講了
        if (!busy && t.optString("tone") != "bad") str(t, "why_not")?.let { box.addView(text(it, 12f, col(R.color.warn)), lp(6)) }
        if (t.optBoolean("send")) str(t, "hint")?.let { box.addView(text(it, 12f, col(R.color.muted)), lp(6)) }
        box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            val gap = { LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) } }
            val send = t.optBoolean("send")
            addView(act.button("送去訓練", true) { if (send) trainDo("send") }.apply { isEnabled = send; alpha = if (send) 1f else .4f })
            addView(act.button(t.optString("cancel", "取消訓練"), false) { if (busy) trainDo("stop") }.apply { isEnabled = busy; alpha = if (busy) 1f else .4f }, gap())
            if (t.optBoolean("usable")) addView(act.button(if (using) "下載中…" else "拿來寫字", false) { trainUse() }.apply { isEnabled = !using }, gap())
        }, lp(10))
        trainNote?.let { box.addView(text(it, 12f, col(R.color.warn)), lp(6)) }
    }

    private fun trainDo(what: String) {
        trainNote = null
        tv = JSONObject(NativeNook.llmTrainDo(what))
        trainPumping = 0 // 送出、取消要馬上送，不等正在等的那步
        fillTrain(); trainPump(); trainTick()
    }

    /** 送出去、讀進度、取消，一步一步到結束；人在別頁也接著看 */
    private fun trainPump() {
        if (trainPumping != 0 || !tv.optBoolean("pump")) return
        val n = ++trainPumps
        trainPumping = n
        act.load.execute {
            val j = JSONObject(NativeNook.llmTrainStep())
            act.ui.post {
                if (n != trainPumping || act.isDestroyed) return@post
                trainPumping = 0
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                str(j, "error")?.let { return@post act.toast(it) }
                if (j.optBoolean("stale")) {
                    // 另一步還在路上（畫面重建前送的）：過一下再接
                    tv = JSONObject(NativeNook.llmTrain())
                    if (tv.optBoolean("pump")) act.ui.postDelayed({ if (!act.isDestroyed) trainPump() }, 1000)
                    return@post
                }
                tv = j
                if (train?.isAttachedToWindow == true) fillTrain()
                trainPump(); trainTick()
            }
        }
    }

    /** 正在停、等 429 倒數：每秒重畫那句 */
    private fun trainTick() {
        if (ticking || !tv.optBoolean("ticking")) return
        ticking = true
        act.ui.postDelayed({
            ticking = false
            if (act.isDestroyed) return@postDelayed
            tv = JSONObject(NativeNook.llmTrain())
            if (train?.isAttachedToWindow == true) fillTrain()
            trainTick()
        }, 1000)
    }

    /** 拿來寫字：三個檔下載核過、交給「跑模型」，切過去 */
    private fun trainUse() {
        if (using) return
        using = true; trainNote = null; fillTrain()
        act.load.execute {
            val j = JSONObject(NativeNook.llmTrainUse())
            act.ui.post {
                using = false
                if (act.isDestroyed) return@post
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                str(j, "error")?.let { trainNote = it; return@post fillTrain() }
                mode = RUN; act.render()
            }
        }
    }

    /** 是什麼模型、改了什麼（一行，點了看全部）；回到起點、問 Natasha */
    private fun fillTop() {
        val box = top ?: return
        box.removeAllViews()
        val line = v.getString("line")
        box.addView(text(line, 13f, col(R.color.muted)).apply {
            // 固定幾行：改得多也不會把下面推走
            val n = if (act.wide) 1 else 2
            setPadding(dp(16), dp(4), dp(16), dp(4)); setLines(n); ellipsize = TextUtils.TruncateAt.END
            setOnClickListener { minLines = n; maxLines = if (maxLines == n) 99 else n }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        val pinned = v.optBoolean("pinned")
        // 外螢幕擺不下四顆：橫著捲
        box.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(16), dp(8))
                addView(act.soft("請 Natasha 講") { act.natGo(); act.natAsk(v.getString("ask")) })
                val gap = { LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(4) } }
                if (v.getJSONArray("changes").length() > 0) addView(act.button("回到起點", false) { turn("reset") }, gap())
                // 釘住這份，之後撥的跟它並排比；只在記憶體裡，不存檔
                addView(act.button(if (pinned) "取消比較" else "釘住比較", false) { turn(if (pinned) "unpin" else "pin") }, gap())
                // 欄位就是訓練程式收的那幾個旋鈕
                addView(act.button("複製 JSON", false) {
                    act.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("nook-llm", v.getString("export")))
                    if (Build.VERSION.SDK_INT < 33) act.toast("已複製") // 13 起系統自己會說
                }, gap())
            })
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    }

    /** 這樣設不行：為什麼、按一下改好。外螢幕寫在浮著那條，下面不會被推走 */
    private fun fillAlert() {
        val bad = v.optJSONObject("bad")
        val now = v.getJSONObject("total")
        alert?.removeAllViews()
        val why = bad?.let {
            stack().apply {
                addView(text(it.getString("why"), 14f, col(R.color.warn)))
                addView(act.button(it.getString("fix"), true) { turn("fix") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(4) })
            }
        }
        for (b in listOf(total, facts)) b?.alpha = if (bad == null) 1f else .4f
        val bar = strip
        if (bar == null) {
            why?.let { alert?.addView(it.apply { background = act.round(ROW_R, act.tone("card")); setPadding(dp(16), dp(12), dp(16), dp(8)) }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(12) }) }
            return
        }
        bar.removeAllViews()
        if (why != null) return bar.addView(why, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        bar.addView(text(now.getString("value"), 18f, col(R.color.fg), true))
        bar.addView(text(now.getString("note"), 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(8), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
    }

    /** 主角：總參數、一條分段長條、六塊各多少、換到和賠掉什麼 */
    private fun fillTotal() {
        val box = total ?: return
        box.removeAllViews()
        total(box, v.getJSONObject("total"), v.getJSONArray("parts").each()) { fillTotal(); fillFacts() }
        box.addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1).apply { topMargin = dp(6); bottomMargin = dp(10) })
        fun small(s: String) = box.addView(text(s, 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, dp(4)) })
        if (v.getJSONArray("changes").length() == 0) return small("動一個旋鈕，這裡會說換到什麼、賠掉什麼。")
        for ((name, key, c) in listOf(Triple("換到", "gain", R.color.ok), Triple("賠掉", "cost", R.color.warn))) box.addView(LinearLayout(act).apply {
            isBaselineAligned = false; setPadding(0, 0, 0, dp(4))
            addView(text(name, 14f, col(c), true))
            addView(text(v.getJSONArray(key).words().joinToString("、").ifEmpty { "沒有算得出來的" }, 14f, col(R.color.fg)).apply { setPadding(dp(8), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        small(v.getString("honest"))
    }

    /** 總參數、分段長條、六塊各多少（設計台和學習路「看設計台這裡」共用）；redo 是點開一列看式子後重畫 */
    private fun total(box: LinearLayout, now: JSONObject, parts: List<JSONObject>, redo: () -> Unit) {
        box.addView(text(now.getString("value"), 34f, col(R.color.fg), true).apply { maxLines = 1; setAutoSizeTextTypeUniformWithConfiguration(20, 34, 1, android.util.TypedValue.COMPLEX_UNIT_SP) }, LinearLayout.LayoutParams(MATCH_PARENT, dp(46)))
        box.addView(text(now.getString("note"), 13f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
        box.addView(LinearLayout(act).apply {
            importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO // 下面的清單念得到
            background = act.round(IN_R, act.tone("card")); clipToOutline = true
            parts.zip(TONES).filter { it.first.getDouble("share") > 0 }.forEachIndexed { i, (p, c) ->
                addView(View(act).apply { setBackgroundColor(act.tone(c)) }, LinearLayout.LayoutParams(dp(2), MATCH_PARENT, p.getDouble("share").toFloat()).apply { if (i > 0) marginStart = dp(2) })
            }
        }, LinearLayout.LayoutParams(MATCH_PARENT, dp(28)).apply { topMargin = dp(12); bottomMargin = dp(6) })
        for ((p, c) in parts.zip(TONES)) {
            val name = p.getString("name")
            box.addView(row(name, listOf(p.getString("formula"), p.getString("sub")), "", redo) {
                addView(View(act).apply { background = act.round(3, act.tone(c)); if (p.getDouble("share") == 0.0) alpha = .35f }, LinearLayout.LayoutParams(dp(10), dp(10)).apply { marginEnd = dp(8) })
                addView(named(name, p.getString("plain")), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(text(p.getString("percent"), 13f, col(R.color.muted)))
                addView(text(p.getString("value"), 14f, col(R.color.fg)).apply { gravity = Gravity.END; minWidth = dp(116) })
            })
        }
    }

    /** LLM 學習路這站要看設計台的哪一塊（同電腦版 llm_look）：總參數、FLOPs 拆開，推論那組（KV 快取在裡面），或瓶頸那組。
     *  數字照設計台現在的（nook-jni llm.rs 的 look）；設定不行時畫淡，數字是上一份可以用的 */
    private fun look(l: JSONObject): View? {
        val redo = { act.refresh() }
        val box = when (l.optString("kind")) {
            "params" -> card().also { total(it, l.getJSONObject("total"), l.getJSONArray("parts").each(), redo) }
            "flops" -> flops(l.getJSONObject("flops"), redo)
            "kv" -> card().also { facts(it, l.getJSONArray("facts").each(), redo) }
            "roof" -> card().also { it.addView(Roof(), LinearLayout.LayoutParams(MATCH_PARENT, act.dp(240))); facts(it, l.getJSONArray("facts").each(), redo) }
            else -> return null
        }
        if (l.optBoolean("bad")) box.alpha = .4f
        return box
    }

    /** 屋頂線圖：讀提示、寫一個字兩點，照設計台現在的設定（Rust 畫） */
    private inner class Roof : android.widget.ImageView(act) {
        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w == ow) return
            val d = act.resources.displayMetrics.density.toDouble()
            val colors = palette(act)
            thread(name = "roof") {
                val png = NativeNook.roofPng(w / d, d, colors) ?: return@thread
                val b = android.graphics.BitmapFactory.decodeByteArray(png, 0, png.size)
                act.ui.post { if (!act.isDestroyed) setImageBitmap(b) }
            }
        }
    }

    /** 技術名詞，下面一行淡一點的白話 */
    private fun named(name: String, plain: String) = stack().apply {
        addView(text(name, 14f, col(R.color.fg)))
        if (plain.isNotEmpty()) addView(text(plain, 12f, col(R.color.muted)))
    }

    private fun card() = stack().apply { background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(12)) }

    private fun cardParams() = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(16) }

    /** 一格靠右的數字 */
    private fun cell(s: String, w: Int, c: Int = col(R.color.fg), bold: Boolean = false, size: Float = 13f) =
        text(s, size, c, bold).apply { gravity = Gravity.END; maxLines = 1; ellipsize = TextUtils.TruncateAt.END; layoutParams = LinearLayout.LayoutParams(dp(w), WRAP_CONTENT).apply { marginStart = dp(6) } }

    /** 並排比（有釘住一份才有）、FLOPs 拆開，再來用的時候、訓練、瓶頸、多卡：一列一個數字 */
    private fun fillFacts() {
        val box = facts ?: return
        box.removeAllViews()
        v.optJSONObject("compare")?.let { box.addView(compare(it), cardParams()) }
        val redo = { fillTotal(); fillFacts() }
        box.addView(flops(v.getJSONObject("flops"), redo), cardParams())
        for (g in v.getJSONArray("groups").each()) {
            box.addView(text(g.getString("name"), 15f, col(R.color.fg), true).apply { setPadding(0, dp(20), 0, dp(4)) })
            facts(box, g.getJSONArray("facts").each(), redo)
        }
    }

    /** 一組的數字，一列一個，中間隔一條線 */
    private fun facts(box: LinearLayout, all: List<JSONObject>, redo: () -> Unit) = all.forEachIndexed { i, f ->
        if (i > 0) box.addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1))
        box.addView(row(f.getString("key"), listOf(f.getString("formula"), f.getString("sub")), f.getString("note"), redo) {
            addView(named(f.getString("name"), f.getString("plain")), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            str(f, "versus")?.let { addView(text(it, 12f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) }) }
            addView(text(f.getString("value"), 14f, col(R.color.fg), true).apply { setPadding(dp(8), 0, 0, 0); gravity = Gravity.END })
        })
    }

    /** 釘住的 A 跟現在的 B 一列一列比；下面寫旋鈕哪裡不一樣 */
    private fun compare(c: JSONObject) = card().apply {
        addView(text("並排比", 15f, col(R.color.fg), true))
        addView(text("${c.getString("a")}　${c.getString("b")}（只在這次打開時記著，不存檔）", 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, dp(6)) })
        fun line(name: String, a: String, b: String, r: String, head: Boolean) = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(4), 0, dp(4))
            val m = col(R.color.muted)
            addView(text(name, 13f, if (head) m else col(R.color.fg)).apply { maxLines = 2 }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(cell(a, 76, m, size = if (head) 12f else 13f))
            addView(cell(b, 76, if (head) m else col(R.color.fg), !head, if (head) 12f else 13f))
            addView(cell(r, 48, m, size = 12f))
        }
        addView(line("", "A", "B", "B ÷ A", true))
        addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1))
        for (r in c.getJSONArray("rows").each()) addView(line(r.getString("name"), r.getString("a"), r.getString("b"), r.getString("versus"), false))
        val diffs = c.getJSONArray("diffs").words()
        addView(text(if (diffs.isEmpty()) "旋鈕跟 A 一模一樣" else "改了：" + diffs.joinToString("、"), 12f, col(R.color.muted)).apply { setPadding(0, dp(8), 0, 0) })
    }

    /** FLOPs 拆成七塊：佔幾成、每 token、整段（外螢幕放不下整段那欄，合計寫在下面）；點一列看式子 */
    private fun flops(f: JSONObject, redo: () -> Unit) = card().apply {
        val whole = act.wide
        val m = col(R.color.muted)
        addView(text("FLOPs 拆開", 15f, col(R.color.fg), true).apply { setPadding(0, 0, 0, dp(6)) })
        addView(LinearLayout(act).apply {
            addView(View(act), LinearLayout.LayoutParams(0, 1, 1f))
            addView(cell("佔", 64, m, size = 12f)); addView(cell("每 token", 80, m, size = 12f))
            if (whole) addView(cell("整段", 80, m, size = 12f))
            addView(View(act), LinearLayout.LayoutParams(dp(22), 1))
        })
        val rows = f.getJSONArray("rows").each()
        rows.forEachIndexed { i, r ->
            if (i > 0) addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1))
            addView(row(r.getString("key"), listOf(r.getString("formula"), r.getString("sub")), "", redo) {
                addView(named(r.getString("name"), r.getString("plain")), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(cell(r.getString("percent"), 64, m))
                addView(cell(r.getString("token"), 80, bold = true))
                if (whole) addView(cell(r.getString("whole"), 80))
            })
        }
        addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1))
        addView(LinearLayout(act).apply {
            setPadding(0, dp(6), 0, 0)
            addView(text("合計", 14f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(cell(f.getString("token"), 80, bold = true, size = 14f))
            if (whole) addView(cell(f.getString("whole"), 80, bold = true, size = 14f))
            addView(View(act), LinearLayout.LayoutParams(dp(22), 1))
        })
        val note = f.getString("note")
        addView(text(if (whole) note else "$note。整段合計 ${f.getString("whole")}", 12f, m).apply { setPadding(0, dp(8), 0, 0) })
    }

    /** 一列，點一下在下面展開：式子、代進去的數、前提；redo 是展開收起後重畫那幾塊 */
    private fun row(key: String, sums: List<String>, note: String, redo: () -> Unit, fill: LinearLayout.() -> Unit) = stack().apply {
        val on = key in open
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(44); background = act.ripple(ROW_R)
            fill()
            addView(act.icon(if (on) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, col(R.color.muted), 16).apply { (layoutParams as LinearLayout.LayoutParams).marginStart = dp(6) })
            stateDescription = if (on) "已展開式子" else "點一下看式子"
            setOnClickListener { if (!open.remove(key)) open.add(key); redo() }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        if (!on) return@apply
        for (s in sums) if (s.isNotEmpty()) addView(text(s, 13f, col(R.color.fg)).apply { setTextIsSelectable(true) })
        if (note.isNotEmpty()) addView(text(note, 13f, col(R.color.muted)))
        addView(View(act), LinearLayout.LayoutParams(MATCH_PARENT, dp(10)))
    }

    private fun fillKnobs() {
        val box = knobs ?: return
        box.removeAllViews()
        var group = ""
        val folded = v.getJSONArray("folded").words()
        val ks = v.getJSONArray("knobs").each()
        words = ks.mapIndexed { k, knob ->
            val g = knob.getString("group")
            val folds = g in folded
            if (g != group) {
                group = g
                val title = text(g, 15f, col(R.color.fg), true)
                if (!folds) box.addView(title.apply { setPadding(0, dp(if (k == 0 && act.wide) 4 else 20), 0, dp(4)) })
                else {
                    // 收起的組：點標題打開；改過的也看得出來
                    val on = g in unfold
                    val moved = ks.count { it.getString("group") == g && !it.isNull("was") }
                    box.addView(LinearLayout(act).apply {
                        gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48); background = act.ripple(ROW_R)
                        addView(act.icon(if (on) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, col(R.color.muted), 16).apply { (layoutParams as LinearLayout.LayoutParams).marginEnd = dp(6) })
                        addView(title)
                        if (moved > 0) addView(text("改了 $moved 個", 12f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) })
                        stateDescription = if (on) "已打開" else "收起來了，點一下打開"
                        setOnClickListener { if (!unfold.remove(g)) unfold.add(g); fillKnobs() }
                    }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) })
                }
            }
            if (folds && g !in unfold) { _: JSONObject -> } else knob(box, k, knob)
        }
    }

    /** 畫一個旋鈕，回「換字」：拖別的旋鈕時照新的改名字旁邊那幾個字 */
    private fun knob(box: LinearLayout, k: Int, knob: JSONObject): (JSONObject) -> Unit {
        val name = knob.getString("name"); val kind = knob.getString("kind")
        val was = text("", 12f, col(R.color.muted)); val value = text("", 15f, col(R.color.fg), true).apply { setPadding(dp(6), 0, 0, 0) }
        val hint = text("", 12f, col(R.color.muted))
        var bar: SeekBar? = null; var menu: FrameLayout? = null
        val dropdown = { opts: List<String>, at: Int ->
            act.dropdown(whole(opts[at]), opts.mapIndexed { i, s -> i.toString() to whole(s) }, at.toString()) { turn("set", k, it.toInt()) }.apply {
                background = act.ripple(ROW_R, act.round(ROW_R, col(R.color.panel))); setTextColor(col(R.color.fg)); setPadding(dp(14), 0, dp(12), 0)
                gravity = Gravity.CENTER_VERTICAL or Gravity.START; contentDescription = "$name：${opts[at]}"
            }
        }
        var had = ""
        val put = { j: JSONObject ->
            val old = str(j, "was"); val opts = j.getJSONArray("options")
            was.text = if (old == null) "" else if (kind == "slide") "$old →" else "起點 $old"
            if (kind == "slide") value.text = opts.getString(j.getInt("at"))
            hint.text = j.getString("hint"); hint.visibility = if (hint.text.isEmpty()) View.GONE else View.VISIBLE
            // KV 頭數能選幾個、停在哪跟著頭數變；自己正在拖的那支已經在對的地方
            bar?.let { b -> b.max = maxOf(1, opts.length() - 1); b.isEnabled = opts.length() > 1; if (b.progress != j.getInt("at")) b.progress = j.getInt("at"); b.stateDescription = value.text }
            // 前饋寬度的選項寫著算出來的寬度，跟著寬度變
            menu?.takeIf { had != opts.toString() }?.let { had = opts.toString(); it.removeAllViews(); it.addView(dropdown(opts.words(), j.getInt("at"))) }
            Unit
        }
        val head = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(if (kind == "switch") 48 else 32); setPadding(0, dp(if (kind == "switch") 0 else 6), 0, 0)
            // 技術名詞，旁邊淡一點的白話
            addView(text(name, 14f, col(R.color.fg)))
            addView(text(knob.getString("plain"), 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(6), 0, dp(4), 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(was); if (kind == "slide") addView(value)
            // 這個旋鈕是什麼：點名字那行看
            tooltipText = knob.getString("why"); setOnClickListener { performLongClick() }
        }
        box.addView(head)
        val opts = knob.getJSONArray("options").words(); val at = knob.getInt("at")
        when (kind) {
            "slide" -> box.addView(act.slider().apply {
                bar = this; contentDescription = name; minimumHeight = dp(44)
                setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                    override fun onProgressChanged(b: SeekBar, p: Int, user: Boolean) { if (user) drag(k, p) }
                    override fun onStartTrackingTouch(b: SeekBar) { held = true }
                    override fun onStopTrackingTouch(b: SeekBar) { held = false }
                })
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            "pick" -> box.addView(act.sideRow(listOf(act.segments(opts.mapIndexed { i, s -> i.toString() to s }, at.toString()) { turn("set", k, it.toInt()) }), 0))
            "menu" -> box.addView(FrameLayout(act).also { menu = it }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(4) })
            else -> head.addView(android.widget.Switch(act).apply {
                isChecked = at == 1; contentDescription = name; minHeight = dp(48); setPadding(dp(8), 0, 0, 0)
                setOnCheckedChangeListener { _, on -> turn("set", k, if (on) 1 else 0) }
            })
        }
        box.addView(hint)
        put(knob)
        return put
    }

    companion object {
        /** NookActivity.TABS 裡的號碼 */
        const val TAB = 8
        /** 捲到哪記在這個名字底下（NookActivity.scrolledTo） */
        private const val KEY = "llm"
        private const val DESK = "desk"
        private const val RUN = "run"
        /** 「設計台」或「跑模型」（跑自己訓練的模型，LlmRun）。跟 Rust 讀進來的模型一樣跟著行程走：改字級重建畫面後還在同一邊 */
        private var mode = DESK
        /** 六塊的顏色（同電腦版 llm.rs） */
        private val TONES = listOf("series1", "series6", "series2", "series3", "series5", "series4")
    }
}
