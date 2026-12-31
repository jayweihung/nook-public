package org.quarktech.nook

import android.graphics.Rect
import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject
import java.time.LocalDate
import java.time.ZoneId

/**
 * LLM 全圖和課頁（#1195，同電腦版 llm/map.rs）：LLM 頁打開先是全圖，我的模型到哪、下一課、今天再考，下面每個主題一條軌；
 * 點一課進課頁，四步由上往下（問題、自己做、真的工具、留下的），下面題目、名詞、去 Wiki 看、上一課下一課。
 * 全圖、課、每課撥過的設計台都在 Rust（nook-jni llm_map.rs），這裡只畫。題目用學習路的 [Journey.lab] 畫、從那裡送。
 * 後端還沒有全圖就照舊畫設計台和六站；設計台從全圖、課頁都進得去，回來的鈕在設計台最上面。
 * 內螢幕兩欄、外螢幕一欄。
 */
internal class LlmMap(
    private val act: NookActivity,
    private val journey: Journey,
    /** 設計台要看的那塊（Llm.look） */
    private val desk: (JSONObject) -> View?,
) {
    /** mapView 回的 */
    private var v = JSONObject()
    /** 從「今天再考」點進來的那題：課畫出來時捲到它，捲過就清掉 */
    private var due: String? = null
    /** 打開了哪一課的「常見的誤會」 */
    private var myth: String? = null
    /** 哪一天問過：開著過夜，隔天要再考的題才會出來 */
    private var asked: LocalDate? = null
    /** 從全圖（課頁）切到設計台那頁 */
    var deskOn = false
        private set
    /** 登出一次加一；拿一次加一：晚回來的那次不管 */
    private var epoch = 0
    private var loads = 0
    private var lessons = 0
    /** 這課是從晶片全圖點進來的：返回回那裡 */
    private var fromChip = false
    /** 全圖底下的程式練習（#1210） */
    private val code = LlmCode(act)
    /** 數學課的互動（#1210） */
    private val math = LlmMath(act)
    private val course = Course(act)

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.said(s, size, c, bold)
    private fun str(o: JSONObject?, k: String) = if (o == null) null else act.str(o, k)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun strs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.optString(it) }
    private fun muted(s: String, size: Float = 13f) = text(s, size, col(R.color.muted))
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })

    /** 有開著的課，或從全圖切到設計台：返回鍵回全圖 */
    val shown get() = code.shown || (v.has("map") && (!v.isNull("open") || (deskOn && !v.isNull("map"))))

    /** 開著哪題、哪課：關掉再開照這份回來；在全圖是 null */
    fun at(): String? = code.at()?.let { "code:$it" }
        ?: JSONObject(NativeNook.mapView()).takeIf { !deskOn && !it.isNull("open") }?.let { (if (fromChip) "chip:" else "lesson:") + it.optString("open") }

    /** 回到 [at] 記的。畫面重建時核心還開著同一課：不重拿，但從哪一頁點進來是畫面自己記的，要接回來 */
    fun restore(s: String) {
        if (s == at()) return
        val key = s.substringAfter(':')
        if (s.startsWith("code:")) { code.want = key; return }
        val now = JSONObject(NativeNook.mapView())
        if (str(now, "open") == key) { v = now; fromChip = now.optBoolean("chip") } else {
            val y = act.scrolledTo[LESSON_KEY]
            open(key, seen = false)
            y?.let { act.scrolledTo[LESSON_KEY] = it } // 同一課，捲到哪也接回來
        }
        if (s.startsWith("chip:")) fromChip = true
        act.render(); act.syncBack() // 導覽列在接回來之前就畫了
    }

    /** 晶片全圖點了這裡的一課；[lab] 是「今天再考」的那題 */
    fun openLesson(key: String, lab: String? = null) {
        if (lab != null) NativeNook.mapDo("redo", lab, 0)
        open(key, lab); fromChip = true
    }

    /** 從那課的實驗桌回來：課還開著就不重拿 */
    fun backTo(key: String) {
        if (str(JSONObject(NativeNook.mapView()), "open") != key) open(key, seen = false) // 算不算晶片的課看課本身，不看剛才在哪
        deskOn = false; act.goTab(Llm.TAB); act.syncBack()
    }

    fun reset() { epoch++; leafPage.drop(); v = JSONObject(); asked = null; deskOn = false; fromChip = false; code.reset() }

    /** 返回：課頁回全圖、設計台回全圖（課頁） */
    fun back() {
        if (code.shown) return code.back()
        if (deskOn) deskOn = false else if (v.optBoolean("leaf")) { v = JSONObject(NativeNook.mapDo("leaf", "", 0)) } else {
            close()
            if (fromChip) { fromChip = false; return act.chip.fromLlm() }
        }
        act.render(); act.syncBack()
    }

    /** 開著的課是從晶片全圖點進來的：導覽列亮「晶片」 */
    val chipOpen get() = fromChip && !deskOn && !code.shown && !v.isNull("open")

    /** 收起晶片的課，留在 LLM 自己的全圖 */
    fun leave() { close(); fromChip = false }

    private val leafPage = LeafPage(act)

    private fun drawNow() { if (act.tab == Llm.TAB) act.refresh() }

    /** 連網的那幾個：回來時同一個帳號、還是最後一次才算 */
    private fun ask(mine: () -> Boolean, what: () -> String) {
        val e = epoch
        act.load.execute {
            val r = JSONObject(what())
            act.ui.post {
                if (e != epoch || act.isDestroyed || !mine()) return@post
                if (r.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                v = if (r.has("error")) JSONObject(NativeNook.mapView()) else r
                drawNow()
            }
        }
    }

    /** LLM 頁每次畫之前：今天還沒問過全圖就問 */
    fun tick() { if (act.signedIn && asked != day()) load(); code.tick() }

    private fun day() = LocalDate.now(ZoneId.of("Asia/Taipei"))

    fun load() {
        asked = day(); act.wait(KEY)
        v = JSONObject(NativeNook.mapView())
        val n = ++loads
        ask({ n == loads }) { NativeNook.mapLoad() }
    }

    /** 開一課：拿內容，後端記下看到這課。[lab]：從「今天再考」來，直接捲到那題。[seen] 是 false（再考、關掉再開接回來）：「下一課」不動 */
    private fun open(key: String, lab: String? = null, seen: Boolean = lab == null) {
        code.want = null
        if (lab != null || str(v, "open") != key) due = lab
        if (str(v, "open") != key) myth = null
        v = JSONObject(NativeNook.mapDo(if (seen) "open" else "review", key, 0))
        deskOn = false; fromChip = v.optBoolean("chip")
        act.scrolledTo.remove(LESSON_KEY); act.wait(LESSON_KEY)
        act.render(); act.syncBack()
        val n = ++lessons
        ask({ n == lessons }) { NativeNook.mapLesson() }
    }

    /** 回全圖：這課撥過的設計台留著；答過題就再拿一次全圖 */
    private fun close() {
        v = JSONObject(NativeNook.mapDo("close", "", 0))
        lessons++
        if (v.optBoolean("stale")) load()
    }

    /** 答了一題（Journey 判好了）：回全圖時再拿一次 */
    fun answered() { v = JSONObject(NativeNook.mapDo("answered", "", 0)) }

    /** 全圖或課頁；後端沒有全圖、切到設計台那頁是 null（照舊畫設計台） */
    fun page(): View? {
        if (deskOn) return null
        code.page(two())?.let { return it }
        v = JSONObject(NativeNook.mapView())
        if (!v.isNull("open")) return lessonPage()
        val m = v.optJSONObject("map")
        if (m != null) return whole(m)
        if (v.optString("map_at") == "wait") return waiting()
        return null
    }

    /** 設計台那頁最上面：回全圖（回課頁）；全圖讀不到寫原因、再試 */
    fun bar(): View? {
        if (v.isNull("map")) {
            val e = str(v, "map_error") ?: return null
            return LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(8), dp(4))
                addView(muted("LLM 全圖讀不到：$e"), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.button("再試一次", false) { load(); act.refresh() })
            }
        }
        val label = if (v.isNull("open")) "回全圖" else "回" + v.optString("title")
        return act.sideRow(listOf(act.soft("‹ $label") { deskOn = false; act.render(); act.syncBack() }), 12)
    }

    /** 標題列：右邊打開設計台 */
    private fun head() = act.topBar(act.title("LLM"), View(act).apply { layoutParams = LinearLayout.LayoutParams(0, 1, 1f) },
        act.soft("打開設計台") { deskOn = true; act.render(); act.syncBack() })

    /** 第一次拿全圖還沒回來：先說在讀，等太久給再試；設計台照樣可以先用 */
    private fun waiting() = act.scrollPage(head(), act.say(KEY, "載入中…") { load(); act.refresh() })

    private fun column() = stack().apply { setPadding(dp(16), 0, dp(16), dp(24)) }

    /** 內螢幕兩欄、外螢幕一欄（摺疊機內螢幕約 700dp，外螢幕約 400dp） */
    private fun two() = act.wide

    private fun sides(left: View, right: View) = LinearLayout(act).apply {
        isBaselineAligned = false; setPadding(dp(8), 0, dp(8), 0)
        addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(right, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
    }

    /** 全圖：最上面我的模型、下一課、再考；下面一個主題一條軌 */
    private fun whole(m: JSONObject): View {
        val card = course.card(m, "接著上", v, { open(it) }, { d -> v = JSONObject(NativeNook.mapDo("redo", d.optString("lab"), 0)); open(d.optString("lesson"), d.optString("lab")) }) { load(); act.refresh() }
        val practice = code.rail { all -> Wrap(act, dp(4)).apply { all.forEach { addView(it) } } }
        return act.keepPage(KEY, head(), *course.lay(m, card, listOfNotNull(practice, credits(m.optJSONArray("credits")))) { open(it) }.toTypedArray())
    }

    /** 出處和授權：有網址的點了開瀏覽器 */
    private fun credits(a: JSONArray?): View? {
        val all = objs(a)
        if (all.isEmpty()) return null
        return stack().apply {
            put(text("出處和授權", 15f, col(R.color.fg), true))
            all.forEach { c ->
                val url = str(c, "url")
                put(text(c.optString("line"), 13f, col(if (url != null) R.color.accent else R.color.muted)).apply {
                    minHeight = dp(if (url != null) 40 else 0); gravity = Gravity.CENTER_VERTICAL
                    if (url != null) { background = act.ripple(IN_R); setOnClickListener { act.browse(url) } }
                }, 2)
            }
        }
    }

    // ---- 課頁 ----

    private fun lessonPage(): View {
        val key = v.optString("open")
        val bar = act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, if (v.optBoolean("leaf")) "回這課" else "全圖", col(R.color.fg)) { back() },
            act.title(v.optString("title"), true).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END },
        )
        val l = v.optJSONObject("lesson")
        val state: View? = when (v.optString("lesson_at")) {
            "wait" -> if (l == null) act.say(LESSON_KEY, "載入中…") { open(key) } else null
            "gone" -> muted("這課還在準備，先上別課", 15f).apply { setPadding(dp(16), dp(8), dp(16), dp(8)) }
            "fail" -> LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(8), dp(8))
                addView(text((if (l != null) "沒更新成：" else "這課讀不到：") + v.optString("lesson_error"), 14f, col(R.color.warn)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.button("再試一次", false) { open(key) })
            }
            else -> null
        }
        if (v.optBoolean("leaf")) return stack().apply {
            addView(bar)
            addView(leafPage.view(key, { NativeNook.mapLeaf() }, { back() }, ::drawNow), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        if (l == null) return act.keepPage(LESSON_KEY, *listOfNotNull(bar, state).toTypedArray())
        val two = two()
        val left = column()
        val right = if (two) column() else left
        fun head(on: LinearLayout, s: String) = on.put(text(s, 16f, col(R.color.fg), true), 24)
        var n = 0
        fun step(on: LinearLayout, name: String, body: View) {
            n++
            on.put(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text(n.toString(), 12f, col(R.color.fg), true).apply {
                    gravity = Gravity.CENTER; background = act.round(11, act.tone("sel"))
                }, LinearLayout.LayoutParams(dp(22), dp(22)))
                addView(text(name, 16f, col(R.color.fg), true).apply { setPadding(dp(8), 0, 0, 0) })
            }, 24)
            on.put(body, 8)
        }
        left.put(text(l.optString("title"), 20f, col(R.color.fg), true), 4)
        str(l, "goal")?.let { left.put(text(it, 15f, col(R.color.fg)), 8) }
        str(l, "needs")?.let { left.put(muted(it), 4) }
        step(left, "問題", text(l.optString("problem"), 15f, col(R.color.fg)))
        step(left, "自己做", build(l.optString("key"), l.optJSONObject("build") ?: JSONObject()))
        l.optJSONObject("note")?.let { x ->
            val all = x.optJSONArray("paras")
            step(left, x.optString("name"), stack().apply {
                for (i in 0 until (all?.length() ?: 0)) put(text(all!!.optString(i), 15f, col(R.color.fg)), if (i == 0) 0 else 10)
            })
        }
        str(l, "derive")?.let { t ->
            step(left, "從原理推", stack().apply {
                put(text(t, 15f, col(R.color.fg)))
                put(act.soft("一步一步推") { v = JSONObject(NativeNook.mapDo("leaf", "derive", 0)); act.render(); act.syncBack() }, 8, WRAP_CONTENT)
            })
        }
        l.optJSONObject("real")?.let { step(left, it.optString("name"), real(it)) }
        str(l, "keep")?.let { step(left, "留下的", text(it, 15f, col(R.color.fg))) }
        val labs = objs(l.optJSONArray("labs"))
        if (labs.isNotEmpty()) head(right, "題目")
        labs.forEach { right.put(journey.lab(it).apply { tag = "lab-" + it.optString("id") }, 10) }
        // 會先講出猜題的答案：收著，按了才看；換一課又收起來
        l.optJSONObject("myth")?.let { x ->
            head(right, x.optString("name"))
            if (myth == key) right.put(text(x.optString("text"), 15f, col(R.color.fg)), 8)
            else right.put(act.soft(x.optString("open")) { myth = key; act.render() }, 8, WRAP_CONTENT)
        }
        val terms = objs(l.optJSONArray("terms"))
        if (terms.isNotEmpty()) head(right, "名詞")
        terms.forEach { t ->
            right.put(LinearLayout(act).apply {
                orientation = LinearLayout.VERTICAL
                addView(text(t.optString("term"), 14f, col(R.color.fg), true))
                addView(muted(t.optString("one"), 14f))
            }, 6)
        }
        val read = objs(l.optJSONArray("read"))
        if (read.isNotEmpty()) head(right, "去 Wiki 看")
        read.forEach { r ->
            right.put(text(r.optString("title"), 15f, col(R.color.accent)).apply {
                gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(IN_R)
                setOnClickListener { act.openWikiTab(r.optString("slug")) }
            })
        }
        credits(l.optJSONArray("credits"))?.let { right.put(it, 24) }
        fun near(key: String) = if (v.optBoolean("chip")) act.chip.openKey(key) else open(key)
        val nav = listOfNotNull(
            l.optJSONObject("prev")?.let { p -> act.soft("上一課：" + p.optString("title")) { near(p.optString("key")) } },
            l.optJSONObject("next")?.let { n -> act.button("下一課：" + n.optString("title"), true) { near(n.optString("key")) } },
        )
        // 兩欄一起捲、長短不一：這排放兩欄底下，讀到哪一欄的底都看得到
        val foot = if (two) column().apply { setPadding(dp(24), 0, dp(24), dp(24)) } else left
        nav.forEach { foot.put(it, 10, WRAP_CONTENT) }
        foot.put(act.soft("請 Natasha 講這課") { NativeNook.mapAsk()?.let { act.natGo(); act.natAsk(it) } }, 10, WRAP_CONTENT)
        val body = if (two) act.narrow(stack().apply { put(sides(left, right)); put(foot) }, 1100) else act.narrow(left)
        return act.keepPage(LESSON_KEY, *listOfNotNull(bar, state, body).toTypedArray()).apply {
            val to = due?.let { findViewWithTag<View>("lab-$it") } ?: return@apply
            post { if (due != null) { due = null; scrollTo(0, Rect().also { offsetDescendantRectToMyCoords(to, it) }.top - dp(12)) } }
        }
    }

    /** 自己做：設計台照這課擺好（撥過的留著）、BPE 一步一步合、注意力看設計台推論那組；別的只有說明 */
    private fun build(key: String, b: JSONObject) = stack().apply {
        str(b, "say")?.let { put(text(it, 15f, col(R.color.fg))) }
        val look = b.optJSONObject("look")?.let(desk)
        when (b.optString("kind")) {
            "desk" -> {
                put(muted(b.optString("desk")), 8)
                look?.let { put(it, 8) }
                put(act.sideRow(listOf(
                    act.button("到設計台撥撥看", true) { deskOn = true; act.render(); act.syncBack() },
                    act.button("回到這課的起點", false) { NativeNook.mapDo("reset-desk", "", 0); act.refresh() },
                ), 0, 8), 6)
            }
            "bpe" -> b.optJSONObject("bpe")?.let { put(bpe(it), 8) }
            "math" -> b.optJSONObject("math")?.let { m ->
                put(math.view(key, m), 12)
                m.optJSONObject("table")?.let { put(real(it), 16) }
            }
            "bench" -> {
                b.optJSONObject("math")?.let { put(math.view(key, it), 12) }
                put(stack().also { Lab.tasks(act, it, b.optJSONArray("tasks")) }, 12)
                put(act.button("打開實驗桌", true) { act.chip.lesson() }, 8, WRAP_CONTENT)
            }
            "chip" -> put(act.button("在我的晶片打開", true) { act.chip.lessonChip() }, 8, WRAP_CONTENT)
            "attn" -> {
                put(muted("先看設計台現在這個模型：每多看一個字，KV 快取就多存一份"), 8)
                look?.let { put(it, 8) }
                put(act.button("打開設計台", false) { deskOn = true; act.render(); act.syncBack() }, 6, WRAP_CONTENT)
            }
            else -> if (str(b, "say") == null) put(muted("這課不用動手，看完直接做題"))
        }
    }

    /** BPE：一步一步合，每個詞切成幾塊；新合的那塊上色 */
    private fun bpe(x: JSONObject) = stack().apply {
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14))
        put(muted(x.optString("text")))
        val words = Wrap(act, dp(12), dp(6))
        x.optJSONArray("words")?.let { all ->
            for (i in 0 until all.length()) words.addView(LinearLayout(act).apply {
                objs(all.getJSONArray(i)).forEach { p ->
                    val new = p.optBoolean("new")
                    addView(text(p.optString("t"), 14f, col(R.color.fg)).apply {
                        typeface = Typeface.MONOSPACE; setPadding(dp(6), dp(2), dp(6), dp(2))
                        background = act.round(4, if (new) (col(R.color.accent) and 0xFFFFFF) or 0x40000000 else act.tone("sel"))
                    }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { rightMargin = dp(2) })
                }
            })
        }
        put(words, 10)
        put(text(x.optString("line"), 14f, col(R.color.fg)), 10)
        val at = x.optInt("at"); val last = x.optInt("last")
        fun go(s: String, to: Int, off: Boolean) = act.soft(s) { NativeNook.mapDo("bpe", "", to); act.refresh() }.apply { if (off) { isEnabled = false; alpha = .4f } }
        put(act.sideRow(listOf(go("上一步", maxOf(0, at - 1), at == 0), go("合下一步", at + 1, at >= last), go("從頭", 0, at == 0)), 0, 6), 8)
    }

    /** 真的工具：一張表，下面寫出處 */
    private fun real(x: JSONObject) = stack().apply {
        str(x, "title")?.let { put(text(it, 15f, col(R.color.fg))) }
        val cols = strs(x.optJSONArray("cols"))
        val wide = cols.size > 4 // 平分的話一個數字會斷成兩行：每欄留夠寬，左右滑
        val grid = stack()
        fun row(cells: List<String>, head: Boolean) = grid.put(LinearLayout(act).apply {
            setPadding(0, dp(6), 0, dp(6))
            cells.forEachIndexed { i, c ->
                val lp = if (wide) LinearLayout.LayoutParams(dp(if (i == 0) 104 else 84), WRAP_CONTENT) else LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
                addView(text(c, 13f, col(if (head) R.color.muted else R.color.fg)), lp.apply { rightMargin = dp(8) })
            }
        }, 2)
        if (cols.isNotEmpty()) row(cols, true)
        x.optJSONArray("rows")?.let { rs -> for (i in 0 until rs.length()) row(strs(rs.optJSONArray(i)), false) }
        put(if (wide) HorizontalScrollView(act).apply { addView(grid); isHorizontalFadingEdgeEnabled = true; setFadingEdgeLength(dp(32)) } else grid) // 右邊淡出：看得出還有
        str(x, "note")?.let { put(muted(it), 6) }
        str(x, "link")?.let { u ->
            put(text("出處：$u", 13f, col(R.color.accent)).apply {
                minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL; background = act.ripple(IN_R)
                setOnClickListener { act.browse(u) }
            }, 4)
        }
    }

    /** 一排放不下就換行（課、BPE 的詞） */
    internal class Wrap(ctx: android.content.Context, private val gap: Int, private val lineGap: Int = gap) : ViewGroup(ctx) {
        override fun onMeasure(ws: Int, hs: Int) {
            val w = MeasureSpec.getSize(ws) - paddingLeft - paddingRight
            var x = 0; var y = 0; var line = 0
            for (i in 0 until childCount) {
                val c = getChildAt(i)
                c.measure(MeasureSpec.makeMeasureSpec(w, MeasureSpec.AT_MOST), MeasureSpec.makeMeasureSpec(0, MeasureSpec.UNSPECIFIED))
                if (x > 0 && x + c.measuredWidth > w) { x = 0; y += line + lineGap; line = 0 }
                x += c.measuredWidth + gap; line = maxOf(line, c.measuredHeight)
            }
            setMeasuredDimension(MeasureSpec.getSize(ws), y + line + paddingTop + paddingBottom)
        }

        override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
            val w = r - l - paddingLeft - paddingRight
            var x = 0; var y = 0; var line = 0
            for (i in 0 until childCount) {
                val c = getChildAt(i)
                if (x > 0 && x + c.measuredWidth > w) { x = 0; y += line + lineGap; line = 0 }
                c.layout(paddingLeft + x, paddingTop + y, paddingLeft + x + c.measuredWidth, paddingTop + y + c.measuredHeight)
                x += c.measuredWidth + gap; line = maxOf(line, c.measuredHeight)
            }
        }
    }

    companion object {
        /** 等多久、捲到哪記的名字 */
        private const val KEY = "llm-map"
        private const val LESSON_KEY = "llm-lesson"
    }
}
