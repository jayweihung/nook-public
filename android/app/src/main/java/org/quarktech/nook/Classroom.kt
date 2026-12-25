package org.quarktech.nook

import android.annotation.SuppressLint
import android.app.AlertDialog
import android.content.Context
import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.Paint
import android.graphics.Path
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.text.Editable
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.ViewTreeObserver
import android.view.inputmethod.EditorInfo
import android.widget.CheckBox
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executor
import java.util.concurrent.Executors
import kotlin.math.roundToInt

/** 整頁出來之後才補的幾塊（NativeNook.classroomExtras） */
private val EXTRAS = listOf("needs", "talks", "suggest")

/**
 * 教室頁（#553，同桌面 classroom.rs）：進行中、各學院的老師、選一位看他的主題線和課程地圖（只讀）；按「上課」進 [Lesson]。
 * 要寫的字、顏色、地圖座標都在 nook-jni 的 classroom.rs，這裡只畫
 */
internal class Classroom(private val act: NookActivity) {
    // 三支一起拿要好幾秒：自己一條，不擋書的那條 net
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-class") }
    /** 整頁拿到第幾次：同 [extras]；late＝這次等超過 8 秒，給「再試一次」 */
    private var loads = 0
    private var late = false
    /** 書單拿到第幾次：按了書的按鈕之後，先前那份晚到就不要 */
    private var bookAsk = 0
    /** [EXTRAS] 拿到第幾次：只收最後一次的；登出也加一 */
    private var extras = 0
    private var j: JSONObject? = null
    private var note: String? = null
    private var loading = false
    /** 放著的是上次存的那份，新的還沒到 */
    private var old = false
    private var tutor: String? = null
    /** 這位老師的課程地圖，照 mapW（dp）排的 */
    private var map: JSONObject? = null
    private var mapNote: String? = null
    private var mapW = 0
    /** 放著的地圖是上次存的那份，新的還沒到 */
    private var mapOld = false
    /** 地圖上點開的那一章（第幾格）；章不會因為換寬而換位置 */
    private var open: Int? = null
    /** 圖例點的那一種（色的名字）：只亮有這種的章，再點取消 */
    private var kind: String? = null
    /** 說明裡按開的那一節（key）：底下是「上這一節」的鈕 */
    private var section: String? = null
    private var picking = false
    /** 選課之後要說的：哪一節、說什麼、顏色 */
    private var said: Triple<String, String, Int>? = null
    /** 看的是草稿；按了「核可」的那一份（id），還要再按一次確定，途中換了一份就要重新看過；核可之後要說的、顏色 */
    private var seeDraft = false
    private var approveAsk: Long? = null
    private var approved: Pair<String, Int>? = null
    /** 「全部核可」：攤開的名單、取消勾選的（老師 id）；在做什麼（非 null＝在等，鈕先不能按）；送完每科怎樣（字、顏色） */
    private var bulk: JSONObject? = null
    private val bulkOff = mutableSetOf<String>()
    private var bulkBusy: String? = null
    private var bulkSaid: List<Pair<String, Int>> = emptyList()
    /** 「全部開始找檔」：在送；送完怎樣（字、顏色）；名單攤開全部 */
    private var findBusy = false
    private var findSaid: List<Pair<String, Int>> = emptyList()
    private var findAll = false
    /** 這位老師想加的書（NativeNook.classroomBooks 的 books；拿不到就不畫）、是誰的；送出去還沒回來的那一本和動作；
     *  沒成功的那一本和原因；下載失敗後按了「換一個檔」攤開候選的那一本；「不用的書」攤開 */
    private var books: JSONObject? = null
    private var booksFor: String? = null
    private var bookBusy: Pair<Long, String>? = null
    private var bookErr: Pair<Long, String>? = null
    private var bookPick: Long? = null
    /** 找不到檔、按了「改書名作者再找」的那一本和兩格現在的字（畫面重畫時照這個填回去） */
    private var bookWords: Triple<Long, String, String>? = null
    private var skippedOpen = false
    /** 按了「請老師重排…」：寫的意見（null＝收著） */
    private var redo: String? = null
    /** 找不到教材的節按了「我指定一本書」：那一張單、書名、作者 */
    private var gapBook: Triple<Long, String, String>? = null
    /** 按了「請老師重備這一堂」、這一堂已經開始上了：先問一次的那一節 */
    private var rebuildAsk: String? = null
    /** 「拿掉的節」攤開 */
    private var droppedOpen = false
    /** 跳級小考（按「從這一節開始往下」會跳 2 節以上時）：那一節、問的那一句（classroomSkip plan）、考試（test）、每題選第幾個（-1＝還沒選）、在送、沒成功的那一句 */
    private var skipKey: String? = null
    private var skipPlan: JSONObject? = null
    private var skipTest: JSONObject? = null
    private var skipPicks = IntArray(0)
    private var skipBusy = false
    /** 出題中自己收了幾次（上限照 core 給的 poll_max） */
    private var skipPolls = 0
    private var skipErr: String? = null
    /** 遊戲老師的隊伍、收集（classroomGame 回的）；畫面上那四列（還沒存的改動在這）；拿不到的原因；在存；存完那一句和顏色；只看這附近 */
    private var game: JSONObject? = null
    private var gameRows: JSONArray? = null
    private var gameErr: String? = null
    private var gameAsked = false
    private var gameAsk = 0
    private var gameBusy = false
    private var gameSaid: Pair<String, Int>? = null
    private var gameNear: Boolean? = null
    /** 想學的、討論結論攤開全部；點開的那一則討論 */
    private var needsAll = false
    private var talksAll = false
    private var talk: Int? = null
    /** 正在拿的那張（老師、寬） */
    private var want: Pair<String, Int>? = null
    /** 地圖第幾次拿：選了節、核可過就加一，先前那張晚到不算 */
    private var mapAsk = 0
    private fun mapStale() { mapAsk++; want = null }
    /** 登出一次加一：上一個帳號的回來就丟掉 */
    private var epoch = 0
    private var box: LinearLayout? = null
    /** 整頁的捲動區：頁首和 box 都在裡面 */
    private var page: ScrollView? = null
    /** 在教室裡上課：開著時這一頁換成它 */
    val lesson = Lesson(act)

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun px(n: Double) = (n * act.resources.displayMetrics.density).roundToInt()
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun tone(k: String): Int = if (k.endsWith("/2")) tone(k.dropLast(2)) and 0x70FFFFFF else act.tone(k)
    private fun round(r: Int, c: Int) = GradientDrawable().apply { cornerRadius = dp(r).toFloat(); setColor(c) }
    private fun objs(a: JSONArray?): List<JSONObject> = a?.let { (0 until it.length()).map(it::getJSONObject) } ?: emptyList()
    private fun arrs(a: JSONArray): List<JSONArray> = (0 until a.length()).map(a::getJSONArray)

    fun reset() { epoch++; extras++; loads++; j = null; old = false; note = null; loading = false; late = false; tutor = null; map = null; mapNote = null; want = null; open = null; kind = null; section = null; picking = false; said = null; noDraft(); noBulk(); findBusy = false; findSaid = emptyList(); findAll = false; noBooks(); noSkip(); noGame(); bookBusy = null; needsAll = false; talksAll = false; talk = null; lesson.reset() }
    fun destroy() { net.shutdown(); lesson.destroy() }

    private fun ask(id: String?, width: Int, done: (JSONObject) -> Unit) = call({ NativeNook.classroom(id, width.toFloat()) }, act.load, done)

    private fun call(get: () -> String, on: Executor = net, done: (JSONObject) -> Unit) {
        val e = epoch
        on.execute {
            val got = JSONObject(get())
            act.ui.post {
                if (act.isDestroyed || e != epoch || !act.signedIn) return@post
                if (got.optBoolean("login")) act.signOut("登入過期了，請重新登入") else { done(got); fill() }
            }
        }
    }

    /** again：等太久按了「再試一次」，不等上一次了（它晚到就丟掉） */
    private fun load(again: Boolean = false) {
        if (loading && !again) return
        val n = ++loads
        loading = true; late = false; note = null; booksFor = null; fill()
        act.ui.postDelayed({ if (n == loads && loading && !act.isDestroyed) { late = true; fill() } }, 8_000)
        if (j == null) call({ NativeNook.last("classroom", null, 0f) }, act.load) {
            if (n != loads || j != null || it.has("error")) return@call
            j = it; old = true
            if (tutor == null) tutor = act.str(it, "first")
        }
        call({ NativeNook.classroom(null, 0f) }, act.load) {
            if (n != loads) return@call
            loading = false; late = false
            if (it.has("error")) { note = it.optString("error") + if (j != null) "，先看上次的內容" else ""; return@call }
            val was = old
            put(it)
            // 放著上次的那段時間，地圖已經另外去拿新的了；那次沒拿成的跟著這次再拿
            if (!was) { map = null; open = null } else if (mapOld && want == null) { mapNote = null; mapW = 0 }
            if (tutor == null) tutor = act.str(it, "first")
        }
    }

    /** 換上新的整頁。想學的、討論結論、建議的書另外拿，慢了也不擋這一頁；還沒到就留著原本的。
     *  先前按的重新整理還沒回來就不等了：那份比這份舊，晚到會蓋回去（剛核可的又變成等你核可） */
    private fun put(p: JSONObject) {
        loads++; loading = false; late = false; old = false
        j?.let { old -> for (k in EXTRAS) if (!p.has(k) && old.has(k)) p.put(k, old.get(k)) }
        j = p
        val n = ++extras
        act.load.execute {
            val got = JSONObject(NativeNook.classroomExtras())
            act.ui.post {
                val now = j
                if (act.isDestroyed || n != extras || now == null) return@post
                val new = EXTRAS.filter { got.has(it) && "${got.get(it)}" != "${now.opt(it)}" }
                if (new.isEmpty()) return@post
                new.forEach { now.put(it, got.get(it)) }
                still { fill() }
            }
        }
    }

    /** 上面多出一塊時，正在看的那段不要被推走（在最上面就不動，新的那塊看得到） */
    private fun still(draw: () -> Unit) {
        val p = page; val b = box
        fun top() = b?.findViewWithTag<View>("tutor")?.top
        val was = top()
        draw()
        if (p == null || b == null || was == null || p.scrollY == 0) return
        b.addOnLayoutChangeListener(object : View.OnLayoutChangeListener {
            override fun onLayoutChange(v: View, l: Int, t: Int, r: Int, o: Int, ol: Int, ot: Int, or: Int, oo: Int) {
                b.removeOnLayoutChangeListener(this)
                top()?.let { p.scrollBy(0, it - was) }
            }
        })
    }

    private fun pick(id: String) {
        if (tutor == id) return
        tutor = id; map = null; mapNote = null; open = null; kind = null; noDraft(); noBooks(); noSkip(); noGame(); fill()
    }

    private fun noDraft() { seeDraft = false; approveAsk = null; approved = null; redo = null; gapBook = null; rebuildAsk = null; droppedOpen = false }
    private fun noSkip() { skipPolls = 0; skipKey = null; skipPlan = null; skipTest = null; skipPicks = IntArray(0); skipBusy = false; skipErr = null }
    private fun noGame() { gameAsk++; game = null; gameRows = null; gameErr = null; gameAsked = false; gameBusy = false; gameSaid = null; gameNear = null }
    private fun noBooks() { books = null; booksFor = null; bookErr = null; bookPick = null; bookWords = null; skippedOpen = false }

    /** 還沒拿過這位老師的書單：拿一次（重新整理會再拿） */
    private fun loadBooks(id: String) {
        if (booksFor == id) return
        booksFor = id
        val n = ++bookAsk
        call({ NativeNook.classroomBooks(id) }, act.load) { if (tutor == id && n == bookAsk) books = it.optJSONObject("books") }
    }

    /** 對一本書送一個動作（index 是挑第幾個檔，其他 -1），再換上重拿的書單；沒成功的原因寫在那一本底下 */
    private fun bookAct(id: String, sid: Long, what: String, index: Int = -1, send: () -> String = { NativeNook.classroomBook(id, sid, what, index) }) {
        if (bookBusy != null) return
        bookBusy = sid to what; bookErr = null; fill()
        call(send) {
            bookBusy = null
            // 等的時候換了別位老師：他的書單不動
            if (tutor != id) return@call
            it.optJSONObject("books")?.let { s -> bookAsk++; books = s }
            val e = act.str(it, "error")
            if (e != null) bookErr = sid to e else { bookPick = null; bookWords = null }
        }
    }

    /** 找不到檔：先一顆「改書名作者再找」，按了攤開書名、作者兩格（同網頁 BookSearchForm） */
    private fun bookWordsForm(b: LinearLayout, k: JSONObject, id: String, sid: Long, idle: Boolean) {
        val w = k.optJSONObject("words") ?: return
        val now = bookWords?.takeIf { it.first == sid }
        if (now == null) {
            b.addView(side(gapped(act.button("改書名作者再找", false) {
                bookWords = Triple(sid, w.optString("title"), w.optString("author")); fill()
            }.apply { setTextColor(col(R.color.muted)); isEnabled = idle; if (!idle) alpha = .5f })))
            return
        }
        lateinit var go: View
        fun field(v: String, hint: String, set: (String) -> Unit) = EditText(act).apply {
            this.hint = hint; isSingleLine = true; setText(v); imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) {
                    set(e.toString())
                    go.isEnabled = idle && bookWords?.second?.isNotBlank() == true; go.alpha = if (go.isEnabled) 1f else .5f
                }
            })
        }
        val pad = { v: View -> v.apply { setPadding(dp(16), dp(4), dp(16), dp(4)) } }
        b.addView(pad(field(now.second, "書名") { bookWords = bookWords?.copy(second = it) }))
        b.addView(pad(field(now.third, "作者（可以留空）") { bookWords = bookWords?.copy(third = it) }))
        go = act.button("用這組關鍵詞搜尋", true) {
            val (_, t, a) = bookWords ?: return@button
            bookAct(id, sid, "search") { NativeNook.classroomBookSearch(id, sid, t, a) }
        }.apply { isEnabled = idle && now.second.isNotBlank(); if (!isEnabled) alpha = .5f }
        b.addView(side(gapped(go)))
        b.addView(line("書名、作者都可以改，換成原文書名常常比較找得到"))
    }

    /** 換了老師，那一段在螢幕外：捲過去才看得到 */
    private fun toTutor() {
        val p = page ?: return
        p.post { p.findViewWithTag<View>("tutor")?.let { v -> p.smoothScrollTo(0, Rect().also { p.offsetDescendantRectToMyCoords(v, it) }.top) } }
    }

    /** 還沒有這位老師的地圖、或摺開摺合換了寬：拿一張（舊的先留著） */
    private fun loadMap(id: String, width: Int) {
        if (width <= 0 || mapNote != null || want == id to width || (map != null && mapW == width)) return
        want = id to width; act.wait("map")
        val n = ++mapAsk
        if (map == null) call({ NativeNook.last("classroom", id, width.toFloat()) }, act.load) {
            if (n == mapAsk && tutor == id && map == null && !it.has("error")) { map = it; mapW = width; mapOld = true }
        }
        ask(id, width) {
            if (n != mapAsk || tutor != id) return@ask
            want = null
            if (it.has("error")) { if (map == null || mapOld) mapNote = it.optString("error") else mapW = width } else { map = it; mapW = width; mapOld = false }
        }
    }

    /** 選一節來上：寫進帳號，老師的進度和地圖跟著換新的 */
    private fun take(id: String, key: String, fromHere: Boolean) {
        if (picking) return
        picking = true; said = null; fill()
        call({ NativeNook.classroomPick(id, key, fromHere) }) { took(key, it) }
    }

    private fun took(key: String, it: JSONObject) {
        picking = false
        if (it.has("error")) { said = Triple(key, it.optString("error"), R.color.warn); return }
        section = null; said = Triple(key, it.optString("said"), R.color.accent)
        // 重拿失敗就留著舊的，課已經選好了
        it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p) }
        mapStale(); mapW = 0 // 地圖照新的進度再拿一張，舊的先留著
    }

    /** 「從這裡開始往下」：先問後端會跳過幾節；跳 2 節以上又考得到就先問要不要考，不然 native 那邊直接跳 */
    private fun fromHere(id: String, key: String) {
        if (picking) return
        picking = true; said = null; noSkip(); fill()
        call({ NativeNook.classroomSkip(id, "plan", key, 0, "") }) {
            if (tutor != id) { picking = false; return@call }
            if (it.has("plan")) { picking = false; skipKey = key; skipPlan = it } else took(key, it)
        }
    }

    /** 跳級小考送一次：start、poll（出題中每 3 秒一次）、submit；交完卷整頁和地圖重拿（過關的節變色） */
    private fun skipSend(what: String, sid: Long = 0, picks: String = "") {
        val id = tutor ?: return
        val key = skipKey ?: return
        if (skipBusy) return
        if (what == "start") skipPolls = 0
        skipBusy = true; skipErr = null; fill()
        call({ NativeNook.classroomSkip(id, what, key, sid, picks) }) {
            // 收起來了、換了一節或換了老師：丟掉，也不再收
            if (tutor != id || skipKey != key) return@call
            skipBusy = false
            val e = act.str(it, "error")
            if (e != null) { skipErr = e; return@call }
            val n = it.optJSONArray("questions")?.length() ?: 0
            if (skipPicks.size != n) skipPicks = IntArray(n) { -1 }
            skipTest = it
            it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p); mapW = 0 }
            if (it.optBoolean("wait") && skipPolls >= it.optInt("poll_max")) skipErr = act.str(it, "poll_stopped")
            else if (it.optBoolean("wait")) {
                skipPolls++
                val (t, ep) = it.getLong("id") to epoch
                skipBusy = true
                act.ui.postDelayed({ if (ep == epoch && tutor == id && skipKey == key) { skipBusy = false; skipSend("poll", t) } }, 3000)
            }
        }
    }

    /** 跳級小考那一塊（在按了「從這裡開始往下」的那一節底下）：要不要考 → 出題中 → 題目 → 交卷的結果與建議從哪一節開始 */
    private fun skipView(card: LinearLayout, key: String) {
        if (skipKey != key) return
        val p = skipPlan ?: return
        val busy = skipBusy || picking
        fun say(s: String, c: Int, bold: Boolean = false) = card.addView(text(s, 13f, c, bold).apply { setPadding(dp(17), dp(4), dp(8), dp(4)) })
        fun btn(s: String, main: Boolean, then: () -> Unit) = gapped(act.button(s, main, then).apply { isEnabled = !busy; if (busy) alpha = .5f })
        fun jump(k: String, label: String, main: Boolean) = btn(label, main) { val id = tutor ?: return@btn; noSkip(); take(id, k, true) }
        fun keys(vs: List<View>) = card.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(17), dp(3), dp(8), dp(3)); vs.forEach(::addView) })
        })
        val close = gapped(act.button("收起", false) { noSkip(); fill() })
        val t = skipTest
        if (t == null) {
            say(p.getString("plan"), col(R.color.fg))
            keys(listOf(btn(p.getString("test"), true) { skipSend("start") }, jump(key, p.getString("jump"), false), close))
        } else {
            val phase = t.optString("phase")
            val (ready, done) = (phase == "ready") to (phase == "done")
            say(t.optString("text"), col(if (done) R.color.accent else R.color.muted))
            objs(t.optJSONArray("questions")).forEachIndexed { qi, q ->
                say(q.getString("q"), col(R.color.fg), true)
                val mine = if (done) q.optInt("picked", -1) else skipPicks.getOrElse(qi) { -1 }
                val cs = q.getJSONArray("choices")
                for (ci in 0 until cs.length()) card.addView(text(cs.getString(ci), 13f, col(R.color.fg)).apply {
                    val edge = col(when { done && q.optInt("answer", -1) == ci -> R.color.ok; mine == ci -> R.color.accent; else -> R.color.line })
                    background = GradientDrawable().apply { cornerRadius = dp(6).toFloat(); setStroke(dp(1), edge) }
                    setPadding(dp(10), dp(8), dp(10), dp(8)); minimumHeight = dp(40); gravity = Gravity.CENTER_VERTICAL
                    layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(17), dp(2), dp(8), dp(2)) }
                    if (ready && !busy) setOnClickListener { skipPicks[qi] = ci; fill() }
                })
                act.str(q, "verdict")?.let { say(it, col(if (q.optBoolean("ok")) R.color.ok else R.color.warn)) }
            }
            val bs = mutableListOf<View>()
            if (ready) bs += btn(t.getString("submit"), true) { skipSend("submit", t.getLong("id"), skipPicks.joinToString(",")) }.apply {
                if (skipPicks.isEmpty() || skipPicks.any { it < 0 }) { isEnabled = false; alpha = .5f }
            }
            t.optJSONArray("start")?.let { s -> bs += jump(s.getString(0), s.getString(1), true) }
            if (phase == "failed") { bs += btn(t.getString("again"), true) { skipSend("start") }; bs += jump(key, t.getString("jump"), false) }
            // 收的時候斷線：輪詢停了，按一下再收
            if (t.optBoolean("wait") && !skipBusy) bs += gapped(act.button("再看一次", false) { skipPolls = 0; skipSend("poll", t.getLong("id")) })
            keys(bs + close)
        }
        skipErr?.let { say(it, col(R.color.warn)) }
    }

    /** 教室裡其他會寫進帳號的鈕（排課綱、缺口、重讀、重備）：送出，成了重拿地圖（含缺口）和書單；
     *  要說的寫在 at（節的 key、"draft"、"gaps"），後端沒回那一句就用鈕自己帶的 fallback */
    private fun send(at: String, what: String, fallback: String? = null, key: String = "", sid: Long = 0, t: String = "", author: String = "") {
        val id = tutor ?: return
        if (picking) return
        picking = true; said = null; fill()
        val waiting = j?.optJSONObject("tutors")?.optJSONObject(id)?.let { act.str(it, "wait") } != null
        call({ NativeNook.classroomSend(id, what, key, sid, t, author, waiting) }) {
            picking = false
            // 等的時候換了別位老師：說的話不寫在他底下
            if (tutor != id) return@call
            val e = act.str(it, "error")
            if (e != null) { said = Triple(at, e, R.color.warn); return@call }
            said = Triple(at, act.str(it, "said") ?: fallback ?: "送出了", R.color.accent)
            redo = null; gapBook = null; rebuildAsk = null
            // 主題線的進度跟著換；重拿失敗就留著舊的
            it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p) }
            mapW = 0; booksFor = null // 地圖（含缺口）和書單照新的再拿，舊的先留著
        }
    }

    private fun watch(set: (String) -> Unit) = object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun afterTextChanged(e: Editable?) = set(e.toString())
    }

    private fun field(v: String, hint: String, set: (String) -> Unit) = EditText(act).apply {
        this.hint = hint; setText(v); imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
        addTextChangedListener(watch(set))
    }

    /** 地圖上面排課綱那一列（同網頁 SyllabusStatus）：排到哪、停了；請老師排、接著排、附一句意見重排 */
    private fun syllabusBar(b: LinearLayout, o: JSONObject) {
        act.str(o, "text")?.let { b.addView(line(it)) }
        val keys = arrs(o.getJSONArray("keys"))
        if (keys.isNotEmpty()) b.addView(side(*keys.map { k ->
            val what = k.getString(0)
            gapped(act.button(k.getString(1), what != "redo") {
                when (what) {
                    "redo" -> { redo = if (redo == null) "" else null; fill() }
                    "resume" -> send("draft", "draft", t = act.str(o, "resume") ?: "")
                    else -> send("draft", "draft")
                }
            }.apply { isEnabled = !picking; if (picking) alpha = .5f })
        }.toTypedArray()))
        val now = redo?.takeIf { keys.any { it.getString(0) == "redo" } }
        if (now != null) {
            val max = o.getInt("max")
            lateinit var go: TextView
            val count = text("${now.length}／$max", 12f, col(R.color.muted))
            b.addView(field(now, o.getString("hint")) {
                redo = it; count.text = "${it.length}／$max"
                go.isEnabled = !picking && it.length <= max; go.alpha = if (go.isEnabled) 1f else .5f
            }.apply { minLines = 2; setPadding(dp(16), dp(4), dp(16), dp(4)) })
            go = act.button(o.getString("send"), true) { send("draft", "draft", t = redo ?: "") }.apply { isEnabled = !picking && now.length <= max; if (!isEnabled) alpha = .5f }
            b.addView(side(gapped(go), count))
        }
        said?.takeIf { it.first == "draft" }?.let { (_, t, c) -> b.addView(line(t, col(c))) }
    }

    /** 老師的說明（為什麼先學、章介紹）寫到哪（同網頁 WhyStatus）；還有沒寫的、又沒在寫才有「請老師寫」 */
    private fun teacherBlock(b: LinearLayout, w: JSONObject) {
        w.optJSONArray("lines")?.let { l -> for (i in 0 until l.length()) b.addView(line(l.getString(i))) }
        act.str(w, "ask")?.let { s ->
            b.addView(side(gapped(act.button(s, false) { send("write", w.getString("what")) }.apply { isEnabled = !picking; if (picking) alpha = .5f })))
        }
        said?.takeIf { it.first == "write" }?.let { (_, t, c) -> b.addView(line(t, col(c))) }
    }

    /** 遊戲資料：party、collected 都 null 是拿（第一次拿不重畫，在 fill 裡叫的）；給了先存再拿 */
    private fun gameSend(party: String? = null, collected: String? = null) {
        if (gameBusy) return
        val first = party == null && collected == null
        gameBusy = true; gameSaid = null; gameAsked = true
        val n = ++gameAsk
        if (first) act.wait("game")
        if (!first) fill()
        call({ NativeNook.classroomGame(party, collected) }, if (first) act.load else net) {
            if (n != gameAsk) return@call
            gameBusy = false
            val e = act.str(it, "error")
            if (e != null) { if (game == null) gameErr = "遊戲資料讀不到：$e" else gameSaid = e to R.color.warn; return@call }
            game = it
            // 只存收集時，畫面上還沒存的隊伍留著（照它重算）
            if (party != null || gameRows == null) gameRows = it.optJSONArray("rows") else regame(-1, null)
            if (gameNear == null) gameNear = it.optBoolean("near")
            act.str(it, "said")?.let { s -> gameSaid = s to R.color.accent }
        }
    }

    /** 畫面上的隊伍改了一列：每列可選的人、頭目打不打得到交給 core 重算（不連網）；who 不是 null 就把第 i 列換成這個人 */
    private fun regame(i: Int, who: String?) {
        val (g, rows) = (game ?: return) to (gameRows ?: return)
        val v = JSONObject(NativeNook.classroomGameRows(g.getJSONObject("data").toString(), rows.toString(), i, who))
        if (v.has("error")) { gameSaid = v.optString("error") to R.color.warn; return }
        game = v; gameRows = v.getJSONArray("rows")
    }

    /** 遊戲老師地圖下面的隊伍、收集兩塊（同網頁 GamePanels） */
    private fun gameBlock(b: LinearLayout) {
        if (!gameAsked) gameSend()
        gameErr?.let {
            b.addView(line(it, col(R.color.warn)))
            b.addView(side(gapped(act.button("再試一次", false) { gameErr = null; gameAsked = false; fill() })))
            return
        }
        val g = game ?: return b.addView(act.say("game", "讀取中…") { gameBusy = false; gameSend(); fill() })
        val rows = gameRows
        if (!g.optBoolean("ready") || rows == null) b.addView(line(g.getString("note"))) else {
            b.addView(head(g.getString("head")))
            b.addView(line(g.getString("help")))
            val who = arrs(g.getJSONArray("who"))
            val jobs = g.getJSONArray("jobs").let { a -> (0 until a.length()).map(a::getString) }
            val noSub = g.getString("noSub")
            fun menu(now: String?, none: String, opts: List<String>, set: (String) -> Unit) = gapped(act.button(now ?: none, false) {
                AlertDialog.Builder(act).setItems(opts.toTypedArray()) { _, k -> set(opts[k]); fill() }.show()
            }.apply { isEnabled = !gameBusy && opts.isNotEmpty(); if (!isEnabled) alpha = .5f })
            for (i in 0 until rows.length()) {
                val m = rows.getJSONObject(i)
                b.addView(side(text("${i + 1}", 12f, col(R.color.muted)).apply { minWidth = dp(16) },
                    menu(act.str(m, "who"), "選人", who.getOrNull(i)?.let { a -> (0 until a.length()).map(a::getString) } ?: emptyList()) { v -> regame(i, v) },
                    menu(act.str(m, "job"), "主職業", jobs) { v -> m.put("job", v); regame(-1, null) },
                    menu(act.str(m, "sub"), "副職業", listOf(noSub) + jobs) { v -> m.put("sub", if (v == noSub) JSONObject.NULL else v); regame(-1, null) }))
            }
            val ok = g.optBoolean("ok")
            b.addView(side(gapped(act.button(g.getString("save"), true) { gameSend(party = rows.toString()) }.apply { if (gameBusy || !ok) { isEnabled = false; alpha = .5f } })))
            gameSaid?.let { (s, c) -> b.addView(line(s, col(c))) }
            // 頭目打不打得到照畫面上那四列算（含還沒存的）
            val boss = g.getJSONObject("boss")
            val bn = act.str(boss, "note")
            if (bn != null) b.addView(line(bn)) else {
                b.addView(line(boss.getString("head"), col(R.color.fg)))
                b.addView(side(*arrs(boss.getJSONArray("weak")).map { w ->
                    val c = col(if (w.getBoolean(1)) R.color.accent else R.color.warn)
                    gapped(text("${w.getString(0)} ${if (w.getBoolean(1)) "打得到" else "打不到"}", 12f, c).apply {
                        background = GradientDrawable().apply { cornerRadius = dp(4).toFloat(); setStroke(dp(1), c) }
                        setPadding(dp(6), dp(2), dp(6), dp(2))
                    })
                }.toTypedArray()))
                boss.getJSONArray("fix").let { f -> for (k in 0 until f.length()) b.addView(line(f.getString(k))) }
            }
        }
        val items = objs(g.optJSONArray("items"))
        if (items.isEmpty()) return
        val near = gameNear == true
        b.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, 0, dp(16), 0)
            addView(head(g.getString("collect")), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.chip(g.getString("nearLabel"), near) { gameNear = !near; fill() })
        })
        val shown = items.filter { !near || it.optBoolean("near") }
        if (shown.isEmpty()) b.addView(line(g.getJSONArray("empty").getString(if (near) 0 else 1)))
        val have = g.getJSONArray("collected").let { a -> (0 until a.length()).map(a::getString) }
        for (x in shown) b.addView(CheckBox(act).apply {
            val name = x.getString("name")
            text = act.str(x, "info")?.let { i -> "$name\n$i" } ?: name
            setTextColor(col(if (x.optBoolean("has")) R.color.muted else R.color.fg)); textSize = 14f
            isChecked = x.optBoolean("has"); isEnabled = !gameBusy; minimumHeight = dp(48)
            setPadding(dp(4), dp(4), dp(16), dp(4))
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { leftMargin = dp(12) }
            // 勾或取消一樣就存整份
            setOnClickListener { gameSend(collected = JSONArray(if (name in have) have - name else have + name).toString()) }
        })
    }

    /** 地圖上面缺口那一塊（同網頁 GapSummary）：幾節沒教材、要你按幾件；書庫已有的一次全排；這週；拿掉的節可以放回來 */
    private fun gapsBlock(b: LinearLayout, g: JSONObject) {
        act.str(g, "line")?.let {
            b.addView(line(it, col(R.color.warn)))
            b.addView(line(g.getString("hint")))
            g.optJSONObject("approve")?.let { a ->
                b.addView(side(gapped(act.button(a.getString("label"), true) { send("gaps", "approve", t = a.getString("ids")) }.apply { isEnabled = !picking; if (picking) alpha = .5f })))
                b.addView(line(a.getString("help")))
            }
            b.addView(line(g.getString("week")))
        }
        val dropped = objs(g.optJSONArray("dropped"))
        if (dropped.isNotEmpty()) {
            b.addView(side(gapped(act.button(g.getString("droppedHead"), false) { droppedOpen = !droppedOpen; fill() }.apply { setTextColor(col(R.color.muted)) })))
            if (droppedOpen) for (d in dropped) {
                b.addView(line(d.getString("text"), col(R.color.fg)))
                b.addView(side(gapped(act.button(g.getString("restore"), false) { send("gaps", "restore", sid = d.getLong("id")) }.apply { isEnabled = !picking; if (picking) alpha = .5f })))
            }
        }
        said?.takeIf { it.first == "gaps" }?.let { (_, t, c) -> b.addView(line(t, col(c))) }
    }

    /** 攤開的一節底下（同電腦版 section_more）：太淺卡在哪（淺在哪、開始、現在就請編纂重讀）、請老師重備這一堂、
     *  找不到教材的三選一、補這一節的書和替代書 */
    private fun sectionMore(card: LinearLayout, key: String, m: JSONObject) {
        val muted = col(R.color.muted)
        fun say(s: String, c: Int = muted) = card.addView(text(s, 13f, c).apply { setPadding(dp(17), dp(2), 0, dp(4)) })
        fun btn(s: String, main: Boolean, quiet: Boolean = false, then: () -> Unit) = gapped(act.button(s, main, then).apply {
            isEnabled = !picking; if (picking) alpha = .5f
            if (quiet) setTextColor(muted)
        })
        fun keys(vs: List<View>) { if (vs.isNotEmpty()) card.addView(LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(17), dp(3), 0, dp(3)); vs.forEach(::addView) }) }
        m.optJSONObject("thin")?.let { t ->
            say(t.getString("line"))
            val needs = t.optJSONArray("needs")
            if (needs != null && needs.length() > 0) {
                say("淺在哪：")
                for (i in 0 until needs.length()) say("${i + 1}. ${needs.getString(i)}", col(R.color.fg))
            }
            keys(listOfNotNull(
                t.optJSONObject("start")?.let { x -> btn(x.getString("label"), true) { send(key, "start", x.getString("said"), sid = x.getLong("id")) } },
                t.optJSONObject("refill")?.let { x -> btn(x.getString("label"), false) { send(key, "refill", x.getString("said"), key = key) } },
            ))
        }
        m.optJSONObject("rebuild")?.let { r ->
            val held = act.str(r, "held")
            val ask = act.str(r, "ask")
            when {
                held != null -> say(held)
                ask != null && rebuildAsk == key -> {
                    say(ask, col(R.color.warn))
                    keys(listOf(btn("確定重備", true) { send(key, "rebuild", key = key) }, btn("不要", false, true) { rebuildAsk = null; fill() }))
                }
                else -> {
                    keys(listOf(btn(r.getString("label"), false) { if (ask != null) { rebuildAsk = key; fill() } else send(key, "rebuild", key = key) }))
                    say(r.getString("help"))
                }
            }
        }
        m.optJSONObject("stuck")?.let { st ->
            val sid = st.getLong("id")
            say(st.getString("head"), col(R.color.warn))
            act.str(st, "tried")?.let { say(it) }
            say(st.getString("help"))
            val form = gapBook?.takeIf { it.first == sid }
            if (form == null) keys(arrs(st.getJSONArray("keys")).map { k ->
                val what = k.getString(0)
                // 網頁也沒先問：拿掉的節在地圖上面「拿掉的節」放得回來
                btn(k.getString(1), what == "own", what == "drop") { if (what == "book") { gapBook = Triple(sid, "", ""); fill() } else send(key, what, sid = sid) }
            }) else {
                lateinit var go: TextView
                fun ok() = gapBook?.second?.isNotBlank() == true && !picking
                val pad = { v: View -> v.apply { setPadding(dp(17), dp(4), dp(16), dp(4)) } }
                card.addView(pad(field(form.second, "書名") { gapBook = gapBook?.copy(second = it); go.isEnabled = ok(); go.alpha = if (go.isEnabled) 1f else .5f }.apply { isSingleLine = true }))
                card.addView(pad(field(form.third, "作者（可以留空）") { gapBook = gapBook?.copy(third = it) }.apply { isSingleLine = true }))
                go = act.button("用這本書補", true) {
                    val (_, t, a) = gapBook ?: return@button
                    send(key, "book", sid = sid, t = t, author = a)
                }.apply { isEnabled = ok(); if (!isEnabled) alpha = .5f }
                keys(listOf(gapped(go), btn("取消", false, true) { gapBook = null; fill() }))
            }
        }
        m.optJSONObject("gap")?.let { g ->
            val id = tutor ?: return
            say(g.getString("head"))
            // 書單那一筆比缺口帳新（按了書的鈕只重拿書單）
            fun fresh(k: JSONObject) = objs(books?.optJSONArray("active")).find { it.getLong("id") == k.getLong("id") } ?: k
            val busy = books?.optJSONObject("busy")
            val book = g.optJSONObject("book")
            if (book != null) bookRow(card, fresh(book), id, busy) else say(g.getString("text"), col(R.color.fg))
            val alts = objs(g.optJSONArray("alts"))
            if (alts.isNotEmpty()) say(g.getString("altsHead"))
            for (k in alts) bookRow(card, fresh(k), id, busy)
        }
    }

    /** 站長核可畫面上這一份草稿（NativeNook 送它的 id）。換了一份就拿新的請他再看，不自己重送 */
    private fun approve(id: String, draft: Long) {
        if (picking) return
        picking = true; approved = null; fill()
        call({ NativeNook.classroomApprove(id, draft) }) {
            picking = false; approveAsk = null
            it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p) }
            // 等的時候換了別位老師：說的話不寫在他底下，他的地圖也不動
            if (tutor != id) return@call
            val ok = it.optBoolean("ok")
            if (ok) seeDraft = false
            approved = (act.str(it, "said") ?: it.optString("error")) to if (ok) tone("ok") else col(R.color.warn)
            mapStale(); map = null; open = null; section = null; said = null
        }
    }

    private fun noBulk() { bulk = null; bulkOff.clear(); bulkBusy = null; bulkSaid = emptyList() }

    /** 首頁「N 科課綱等你核可」：先列名單（要核可的就是列出來那幾份），能取消，再按一次確定才送；送完每科怎樣留到按「知道了」 */
    private fun bulkBar(b: LinearLayout, o: JSONObject) {
        val head = act.str(o, "drafts")
        val got = bulk
        if (head == null && got == null && bulkSaid.isEmpty() && bulkBusy == null) return
        head?.let { b.addView(head(it)) }
        for ((s, c) in bulkSaid) b.addView(line(s, c))
        val busy = bulkBusy
        fun key(s: String, main: Boolean, on: Boolean = busy == null, then: () -> Unit) = gapped(act.button(s, main, then).apply { isEnabled = on; if (!on) alpha = .5f })
        if (got == null) {
            busy?.let { b.addView(line(it)) }
            val keys = listOfNotNull(
                head?.let { key("全部核可", true) { askBulk() } },
                bulkSaid.takeIf { it.isNotEmpty() }?.let { key("知道了", false) { bulkSaid = emptyList(); fill() } },
            )
            if (keys.isNotEmpty()) b.addView(side(*keys.toTypedArray()))
            return
        }
        val l = objs(got.getJSONArray("list"))
        // 確定鈕在名單上面：九科的名單長，放底下會落在畫面外
        val go = l.filter { !it.isNull("id") && it.getString("tutor") !in bulkOff }
        b.addView(line(busy ?: got.getString("ask"), col(R.color.fg)))
        b.addView(side(
            key("確定核可 ${go.size} 科", true, busy == null && go.isNotEmpty()) { sendBulk(go) },
            key("先不要", false) { noBulk(); fill() },
        ))
        for (d in l) {
            val id = d.getString("tutor")
            val can = !d.isNull("id")
            b.addView(CheckBox(act).apply {
                text = listOfNotNull(d.getString("name"), act.str(d, "note")).joinToString("\n")
                setTextColor(col(if (can) R.color.fg else R.color.muted)); textSize = 14f
                isChecked = can && id !in bulkOff; isEnabled = can && busy == null; minimumHeight = dp(48)
                setPadding(dp(4), dp(4), dp(16), dp(4))
                layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { leftMargin = dp(12) }
                setOnClickListener { if (!bulkOff.remove(id)) bulkOff += id; fill() }
            })
        }
    }

    /** 首頁「老師建議的 N 本書還沒找檔」：一張卡，書名收著（這些不急，不擋住要上的課）；全部開始找檔只列候選、不下載，不用再確認一次 */
    private fun findBar(b: LinearLayout, s: JSONObject?) {
        if (s == null && findSaid.isEmpty()) return
        val l = objs(s?.optJSONArray("list"))
        val card = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; background = round(CARD_R, tone("card")); setPadding(0, dp(12), 0, dp(4)) }
        b.addView(card, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), dp(4)) })
        card.addView(text(s?.getString("head") ?: "老師建議的書", 15f, col(R.color.fg), true).apply { setPadding(dp(16), 0, dp(16), 0) })
        for ((t, c) in findSaid) card.addView(line(t, c))
        s?.let { card.addView(line(if (findBusy) "一本一本送出中…" else it.getString("hint"))) }
        if (findAll) for (k in l) card.addView(line("${k.getString("title")} · ${k.getString("who")}", col(R.color.fg)))
        fun key(t: String, main: Boolean, then: () -> Unit) = gapped(act.button(t, main, then).apply { isEnabled = !findBusy; if (findBusy) alpha = .5f })
        card.addView(side(*listOfNotNull(
            s?.let { gapped(act.soft("全部開始找檔") { searchAll(it.getJSONArray("list")) }.apply { isEnabled = !findBusy; if (findBusy) alpha = .5f }) },
            if (l.isNotEmpty()) key(if (findAll) "收起名單" else "看名單", false) { findAll = !findAll; fill() } else null,
            if (findSaid.isNotEmpty()) key("知道了", false) { findSaid = emptyList(); fill() } else null,
        ).toTypedArray()))
    }

    private fun searchAll(l: JSONArray) {
        if (findBusy) return
        findBusy = true; findSaid = emptyList(); fill()
        call({ NativeNook.classroomSearchAll(l.toString()) }) {
            findBusy = false
            findSaid = said(it)
            // 送出去的先從名單拿掉；真的還剩的，慢的那幾塊回來就補上
            if (!it.has("error")) j?.remove("suggest")
            it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p) }
            booksFor = null // 選著的那位的書單重拿
        }
    }

    /** 送完要列的：每一行和顏色，連不上就是那一句 */
    private fun said(o: JSONObject): List<Pair<String, Int>> = act.str(o, "error")?.let { listOf(it to col(R.color.warn)) }
        ?: arrs(o.getJSONArray("lines")).map { l -> l.getString(0) to tone(l.getString(1)) }

    private fun askBulk() {
        if (bulkBusy != null) return
        noBulk(); bulkBusy = "讀取各科的草稿…"; fill()
        call({ NativeNook.classroomDrafts() }) {
            bulkBusy = null
            val e = act.str(it, "error")
            if (e != null) bulkSaid = listOf(e to col(R.color.warn)) else bulk = it
        }
    }

    private fun sendBulk(go: List<JSONObject>) {
        if (bulkBusy != null) return
        bulkBusy = "核可中，一科一科送…"; fill()
        call({ NativeNook.classroomApproveAll(JSONArray(go).toString()) }) {
            noBulk()
            bulkSaid = said(it)
            it.optJSONObject("page")?.takeIf { p -> !p.has("error") }?.let { p -> put(p) }
            // 選著的那位可能剛核可：他的地圖重拿
            seeDraft = false; approveAsk = null; approved = null
            mapStale(); map = null; open = null; section = null; said = null
        }
    }

    fun page(): View = if (lesson.shown) lesson.page() else list()

    private fun list(): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val y = page?.scrollY ?: 0
        val inner = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(24)) }
        box = inner
        addView(act.scrollPage(act.topBar(act.title("教室"), act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { mapNote = null; if (mapOld) mapW = 0; load() }), inner).apply {
            page = this
            post { scrollTo(0, y) }
            // 地圖照這一頁多寬排
            addOnLayoutChangeListener { _, l, _, r, _, ol, _, or, _ -> if (r - l != or - ol) post { fill() } }
        }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        if (j == null && note == null) load() else fill()
    }

    private fun head(s: String) = act.heading(s)
    private fun line(s: String, c: Int = col(R.color.muted)) = text(s, 13f, c).apply { setPadding(dp(16), dp(4), dp(16), dp(4)) }
    private fun side(vararg vs: View) = HorizontalScrollView(act).apply {
        isHorizontalScrollBarEnabled = false
        addView(LinearLayout(context).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(3), dp(16), dp(3)); vs.forEach(::addView) })
    }
    private fun gapped(v: View, w: Int = WRAP_CONTENT, h: Int = WRAP_CONTENT) = v.apply { layoutParams = LinearLayout.LayoutParams(w, h).apply { rightMargin = dp(8) } }

    private fun fill() {
        val b = box ?: return
        val o = j
        // 橫向捲到哪（老師那幾排、地圖）重畫後留著
        val xs = (0 until b.childCount).associate { i -> b.getChildAt(i).let { (it.tag ?: i) to ((it as? HorizontalScrollView)?.scrollX ?: 0) } }
        b.removeAllViews()
        note?.let {
            b.addView(line(it))
            b.addView(act.button("再試一次", false) { load() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            if (o == null) return // 重新整理時斷線：原本的內容留著，只在上面多這一句
        }
        if (late) {
            b.addView(line("比平常久，還在讀取…"))
            b.addView(act.button("再試一次", false) { load(true) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            if (o == null) return
        }
        if (o == null) return b.addView(act.bones("讀取中…"))
        // 要你動手的放最上面：放在老師那裡要往下捲才看得到
        val todo = List(2) { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL } }
        bulkBar(todo[0], o)
        findBar(todo[1], o.optJSONObject("suggest"))
        // 內螢幕兩件並排，不留右半邊空白；只有一件或外螢幕照舊從上往下
        if (act.wide && todo.all { it.childCount > 0 }) b.addView(LinearLayout(act).apply { todo.forEach { addView(it, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) } })
        else todo.filter { it.childCount > 0 }.forEach(b::addView)
        val mine = objs(o.optJSONArray("mine"))
        if (mine.isNotEmpty()) {
            b.addView(head("進行中"))
            val lead = leadCard(mine[0])
            val rest = mine.drop(1).takeIf { it.isNotEmpty() }?.let { side(*it.map(::mineCard).toTypedArray()).apply { tag = "mine" } }
            // 內螢幕：主角在左、其他在右邊橫著捲；外螢幕上下排
            if (act.wide && rest != null) b.addView(LinearLayout(act).apply {
                addView(lead, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f).apply { leftMargin = dp(16) })
                addView(rest.apply { isFillViewport = true; getChildAt(0).setPadding(dp(8), 0, dp(16), 0) }, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            }) else {
                b.addView(lead, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) })
                rest?.let(b::addView)
            }
        }
        records(b, "想學的", objs(o.optJSONArray("needs")), needsAll, ::needRow) { needsAll = !needsAll }
        records(b, "討論結論", objs(o.optJSONArray("talks")), talksAll, ::talkRow) { talksAll = !talksAll }
        b.addView(head("老師"))
        for (c in objs(o.optJSONArray("colleges"))) {
            val chips = objs(c.optJSONArray("tutors")).map { t ->
                val id = t.optString("id")
                gapped(act.chip(t.optString("name"), id == tutor) { pick(id) }.apply {
                    if (t.optBoolean("draft")) { append(" ·"); contentDescription = "${t.optString("name")}，新課綱等你核可" } else if (!t.optBoolean("has")) alpha = .5f
                })
            }
            val name = text(c.optString("name"), 12f, col(R.color.muted)).apply { minWidth = dp(76) }
            b.addView(side(name, *chips.toTypedArray()).apply { tag = c.optString("name") })
        }
        tutor?.let { fillTutor(b, o, it) }
        b.post { for (i in 0 until b.childCount) b.getChildAt(i).let { v -> (v as? HorizontalScrollView)?.scrollX = xs[v.tag ?: i] ?: 0 } }
    }

    /** 一段紀錄：先放 3 筆，底下「全部 N 筆」；沒有就整段不畫 */
    private fun records(b: LinearLayout, title: String, l: List<JSONObject>, all: Boolean, row: (JSONObject) -> View, flip: () -> Unit) {
        if (l.isEmpty()) return
        b.addView(head(title))
        for (o in if (all) l else l.take(3)) b.addView(row(o))
        if (l.size > 3) b.addView(act.button(if (all) "收起" else "全部 ${l.size} 筆", false) { flip(); fill() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(2) })
    }

    /** 說過想學的：做到哪，做好的課、頁、影片點了就開 */
    private fun needRow(n: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, dp(8), 0, dp(8))
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(16), 0)
            addView(text(n.getString("topic"), 15f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { rightMargin = dp(12) })
            addView(View(context).apply { background = round(4, tone(n.getString("tone"))) }, LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(6) })
            addView(text(n.getString("status"), 12f, col(R.color.muted)))
        })
        act.str(n, "said")?.let { addView(line(it)) }
        val links = objs(n.getJSONArray("links"))
        if (links.isNotEmpty()) addView(side(*links.map { l ->
            val at = l.getString("ref")
            gapped(act.soft(l.getString("label")) {
                when (l.getString("kind")) {
                    "course" -> { pick(at); toTutor() }
                    "video" -> act.openVideo(at, n.getString("topic"))
                    else -> act.openWikiTab(at)
                }
            })
        }.toTypedArray()))
    }

    /** 一則討論：結論前兩行；點開看全文、不同意見、還沒有答案的 */
    private fun talkRow(k: JSONObject) = LinearLayout(act).apply {
        val id = k.getInt("id")
        val on = talk == id
        orientation = LinearLayout.VERTICAL
        background = act.ripple(0)
        setPadding(dp(16), dp(8), dp(16), dp(8))
        addView(text(k.getString("topic"), 15f, col(R.color.fg), true))
        act.str(k, "meta")?.let { addView(text(it, 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, 0) }) }
        addView(text(k.getString("text"), 14f, col(if (on) R.color.fg else R.color.muted)).apply {
            setLineSpacing(0f, 1.2f); setPadding(0, dp(4), 0, 0)
            if (!on) { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
        })
        if (on) for (l in arrs(k.getJSONArray("more"))) addView(text(l.getString(0), 13f, tone(l.getString(1))).apply { setPadding(0, dp(6), 0, 0) })
        setOnClickListener { talk = id.takeIf { !on }; fill() }
    }

    /** 進度：一條線、右邊幾節 */
    private fun bar(t: JSONObject, n: String) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL
        addView(act.progress(t.optDouble("frac", 0.0)), LinearLayout.LayoutParams(0, dp(4), 1f).apply { rightMargin = dp(10) })
        addView(text(n, 12f, col(R.color.muted)))
    }
    private fun due(m: JSONObject) = m.optInt("due").takeIf { it > 0 }?.let { text("今天有 $it 張複習卡", 12f, col(R.color.warn)) }
    private fun oneLine(s: String, size: Float, c: Int, bold: Boolean = false) = text(s, size, c, bold).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }

    /** 最近在上的那條：接著上哪一節、上課鈕 */
    private fun leadCard(m: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val id = m.optString("id")
        background = act.ripple(CARD_R, round(CARD_R, tone("card")))
        setPadding(dp(20), dp(18), dp(20), dp(18))
        addView(oneLine(m.optString("who"), 13f, col(R.color.muted)))
        addView(oneLine(m.optString("track"), 22f, col(R.color.fg), true).apply { setPadding(0, dp(2), 0, 0) })
        act.str(m, "next")?.let { addView(text(it, 14f, col(R.color.fg)).apply { setPadding(0, dp(8), 0, 0) }) }
        act.str(m, "n")?.let { addView(bar(m, it), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(14) }) }
        addView(View(context), LinearLayout.LayoutParams(1, 0, 1f))
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(due(m) ?: View(context), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button("上課", true) { lesson.open(id) }.apply { contentDescription = "上課：${m.optString("who")}" })
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) })
        setOnClickListener { pick(id) }
    }

    private fun mineCard(m: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.ripple(CARD_R, round(CARD_R, tone("card")))
        setPadding(dp(16), dp(14), dp(16), dp(14))
        addView(oneLine(m.optString("who"), 12f, col(R.color.muted)))
        addView(oneLine(m.optString("track"), 16f, col(R.color.fg), true))
        act.str(m, "next")?.let { addView(text(it, 13f, col(R.color.muted)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) }) }
        due(m)?.let { addView(it.apply { setPadding(0, dp(4), 0, 0) }) }
        addView(View(context), LinearLayout.LayoutParams(1, 0, 1f))
        act.str(m, "n")?.let { addView(bar(m, it), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(10) }) }
        setOnClickListener { pick(m.optString("id")) }
        gapped(this, dp(232), MATCH_PARENT)
    }

    private fun fillTutor(b: LinearLayout, o: JSONObject, id: String) {
        val name = objs(o.optJSONArray("colleges")).flatMap { objs(it.optJSONArray("tutors")) }.find { it.optString("id") == id }?.optString("name") ?: id
        val t = o.optJSONObject("tutors")?.optJSONObject(id)
        // 還沒有核可的課綱就沒有課可以上
        if (t == null) b.addView(head(name).apply { tag = "tutor" }) else b.addView(LinearLayout(act).apply {
            tag = "tutor"; gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(8), dp(16), 0)
            addView(head(name), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            // 上面主角那張就是這位時，主色留給它
            addView(act.button("上課", objs(o.optJSONArray("mine")).firstOrNull()?.optString("id") != id) { lesson.open(id) }.apply { contentDescription = "上課：$name" })
        })
        t?.let { act.str(it, "wait") }?.let { b.addView(line(it, col(R.color.warn))) }
        val width = ((b.parent as View).width / act.resources.displayMetrics.density).toInt()
        for (two in objs(t?.optJSONArray("tracks")).chunked(if (width >= 600) 2 else 1)) b.addView(LinearLayout(act).apply {
            setPadding(dp(12), 0, dp(12), 0)
            two.forEach { addView(trackCard(it), LinearLayout.LayoutParams(0, if (two.size == 1) WRAP_CONTENT else MATCH_PARENT, 1f).apply { setMargins(dp(4), dp(4), dp(4), dp(4)) }) }
            if (two.size == 1 && width >= 600) addView(View(context), LinearLayout.LayoutParams(0, 1, 1f).apply { setMargins(dp(4), 0, dp(4), 0) })
        })
        b.addView(head("課程地圖"))
        mapNote?.let {
            b.addView(line(if (map == null) it else "沒更新成（$it），先看上次的內容"))
            b.addView(side(gapped(act.button("再試一次", false) { mapNote = null; mapW = 0; fill() })))
        }
        val d = map?.optJSONObject("draft")
        val viewing = d != null && (seeDraft || map!!.has("note"))
        val m = if (viewing) d!!.getJSONObject("map") else map
        map?.optJSONObject("bar")?.let { syllabusBar(b, it) }
        d?.let { draftBar(b, it, viewing, id) }
        approved?.let { (s, c) -> b.addView(line(s, c)) }
        map?.optJSONObject("gaps")?.let { gapsBlock(b, it) }
        map?.optJSONObject("teacher")?.let { teacherBlock(b, it) }
        when {
            m == null -> if (mapNote == null) b.addView(act.say("map", "讀取中…") { want = null; fill() })
            m.has("note") -> b.addView(line(m.optString("note")))
            else -> {
                b.addView(side(*arrs(m.getJSONArray("legend")).flatMap { l ->
                    val on = kind == l.getString(1)
                    listOf(gapped(View(act).apply { setBackgroundColor(tone(l.getString(1))) }).apply { layoutParams = LinearLayout.LayoutParams(dp(12), dp(6)).apply { rightMargin = dp(5) } },
                        gapped(text("${l.getString(0)} ${l.getInt(2)}", 12f, col(if (on) R.color.fg else R.color.muted)).apply {
                            contentDescription = "${l.getString(0)}，${l.getInt(2)} 節，點一下只看這種"
                            setOnClickListener { kind = if (on) null else l.getString(1); fill() }
                        }))
                }.toTypedArray(), text("虛線：跨主題線的先修", 12f, col(R.color.muted))).apply { tag = "legend" })
                b.addView(side().apply {
                    tag = "map $id"
                    val (v, card) = mapView(m, width - 32)
                    (getChildAt(0) as LinearLayout).addView(v)
                    // 說明留在看得到的地方，不跟著地圖橫向捲走
                    card?.let { c -> setOnScrollChangeListener { _, x, _, _, _ -> c.translationX = x.toFloat() } }
                })
            }
        }
        // 看草稿時，檢查沒過的、提醒的全部列在地圖下面
        val notes = d?.getJSONArray("notes")
        if (viewing && notes!!.length() > 0) {
            b.addView(head("檢查時標的"))
            for (i in 0 until notes.length()) b.addView(line("· " + notes.getString(i)))
        }
        if (map?.optBoolean("game") == true) gameBlock(b)
        books?.let { bookList(b, it, id) }
        loadMap(id, width - 32)
        loadBooks(id)
    }

    /** 老師想加的書（同網頁教室的書單）：每一本走到哪、這一步能按的；整理完的收在「最近處理的」，說過不用的收在最下面可以反悔 */
    private fun bookList(b: LinearLayout, s: JSONObject, id: String) {
        // 已經列在節底下的書（地圖點開那一節看得到）不再列一次
        val listed = map?.optJSONArray("listed")?.let { a -> (0 until a.length()).map(a::getLong).toSet() } ?: emptySet()
        val active = objs(s.optJSONArray("active")).filter { it.getLong("id") !in listed }
        val recent = s.optJSONArray("recent")?.let { a -> (0 until a.length()).map(a::getString) } ?: emptyList()
        val skipped = objs(s.optJSONArray("skipped"))
        if (active.isEmpty() && recent.isEmpty() && skipped.isEmpty()) return
        b.addView(head("老師想加的書"))
        act.str(s, "sub")?.let { b.addView(line(it, tone(s.getString("subTone")))) }
        for (k in active) bookRow(b, k, id, s.optJSONObject("busy"))
        if (recent.isNotEmpty()) {
            b.addView(line("最近處理的").apply { setPadding(dp(16), dp(12), dp(16), dp(2)) })
            for (r in recent) b.addView(line(r))
        }
        if (skipped.isEmpty()) return
        b.addView(side(gapped(act.button(s.getString("skippedHead"), false) { skippedOpen = !skippedOpen; fill() }.apply { setTextColor(col(R.color.muted)) })))
        if (!skippedOpen) return
        for (k in skipped) {
            val sid = k.getLong("id")
            val mine = bookBusy?.takeIf { it.first == sid }
            b.addView(line(k.getString("text"), col(R.color.fg)))
            b.addView(side(gapped(act.button(mine?.let { s.optJSONObject("busy")?.optString(it.second) } ?: s.getString("unskip"), false) { bookAct(id, sid, "unskip") }.apply {
                isEnabled = bookBusy == null; if (bookBusy != null) alpha = .5f
            })))
            bookErr?.takeIf { it.first == sid }?.let { b.addView(line(it.second, col(R.color.warn))) }
        }
    }

    /** 一本：書名；作者 · 哪來的；理由；現在怎樣（第一句照語氣上色）；找到的檔；這一步的鈕 */
    private fun bookRow(b: LinearLayout, k: JSONObject, id: String, busy: JSONObject?) {
        val sid = k.getLong("id")
        val mine = bookBusy?.takeIf { it.first == sid }
        val idle = bookBusy == null
        b.addView(text(k.getString("title"), 15f, col(R.color.fg), true).apply { setPadding(dp(16), dp(12), dp(16), dp(2)) })
        act.str(k, "meta")?.let { b.addView(line(it).apply { setPadding(dp(16), 0, dp(16), dp(2)) }) }
        act.str(k, "exact")?.let { b.addView(line(it, col(R.color.fg))) }
        act.str(k, "reason")?.let { b.addView(line(it, col(R.color.fg))) }
        // 送出去還沒回來：只寫在做什麼，鈕收起來
        if (mine != null) return b.addView(line(busy?.optString(mine.second) ?: "送出中…", tone("accent")))
        val lines = k.getJSONArray("lines")
        for (i in 0 until lines.length()) b.addView(line(lines.getString(i), if (i == 0) tone(k.getString("tone")) else col(R.color.muted)))
        val blocked = act.str(k, "blocked")
        blocked?.let { b.addView(line(it, col(R.color.warn))) }
        val cands = objs(k.optJSONArray("cands"))
        if (cands.isNotEmpty() && (k.optBoolean("open") || bookPick == sid)) cands.forEachIndexed { i, c ->
            b.addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(28), dp(4), dp(16), dp(4))
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text(c.getString("title"), 13f, col(R.color.fg)))
                    addView(text(c.getString("detail"), 12f, col(R.color.muted)))
                    act.str(c, "why")?.let { addView(text(it, 12f, col(R.color.fg))) }
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { rightMargin = dp(8) })
                addView(act.button("下載這個", false) { bookAct(id, sid, "choose", i) }.apply {
                    contentDescription = "下載第 ${i + 1} 個檔：${c.getString("title")}"
                    isEnabled = idle && blocked == null; if (!isEnabled) alpha = .5f
                })
            })
        }
        bookWordsForm(b, k, id, sid, idle)
        val keys = objs(k.optJSONArray("keys")).map { x ->
            val what = x.getString("act")
            gapped(act.button(x.getString("label"), false) { if (what == "pick") { bookPick = sid.takeIf { bookPick != sid }; fill() } else bookAct(id, sid, what) }.apply {
                isEnabled = idle; if (!idle) alpha = .5f
                if (x.optBoolean("quiet")) setTextColor(col(R.color.muted))
            })
        }
        if (keys.isNotEmpty()) b.addView(side(*keys.toTypedArray()))
        bookErr?.takeIf { it.first == sid }?.let { b.addView(line(it.second, col(R.color.warn))) }
    }

    /** 地圖上面：有草稿在等就說，想看按一下；看草稿時在這裡核可（先說清楚會怎樣，再按一次才送） */
    private fun draftBar(b: LinearLayout, d: JSONObject, viewing: Boolean, id: String) {
        val draft = if (d.isNull("id")) null else d.getLong("id")
        val ask = viewing && draft != null && approveAsk == draft
        b.addView(line(d.getString(if (ask) "ask" else "head"), col(R.color.fg)))
        val keys = mutableListOf<View>()
        fun key(s: String, main: Boolean, then: () -> Unit) { keys += gapped(act.button(s, main, then).apply { isEnabled = !picking; if (picking) alpha = .5f }) }
        if (viewing && draft != null) {
            if (ask) {
                key("確定核可", true) { approve(id, draft) }
                key("先不要", false) { approveAsk = null; fill() }
            } else key("核可這一份", true) { approveAsk = draft; approved = null; fill() }
        }
        if (!ask && map?.has("note") == false) key(if (viewing) "看現行課綱" else "看草稿", false) {
            seeDraft = !viewing; approveAsk = null; approved = null; open = null; section = null; said = null; fill()
        }
        if (keys.isNotEmpty()) b.addView(side(*keys.toTypedArray()))
    }

    /** 一條主題線：過關幾節、狀態、下一節、要你動手的 */
    private fun trackCard(t: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = round(CARD_R, tone("card"))
        setPadding(dp(16), dp(14), dp(16), dp(14))
        addView(text(t.optString("title"), 16f, col(R.color.fg), true))
        addView(bar(t, listOfNotNull(act.str(t, "level"), t.optString("n")).joinToString(" · ")), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(6) })
        for (l in arrs(t.getJSONArray("lines"))) addView(text(l.getString(0), 13f, tone(l.getString(1))).apply { setPadding(0, dp(4), 0, 0) })
    }

    /** 點開一章（再點一次收起來）。上面的排收合會讓整頁跳動，所以點的那一格（從說明跳去別章時是說明）留在原地 */
    private fun openChapter(i: Int, fromCard: Boolean) {
        val b = box ?: return
        val key = if (fromCard) "card" else "node $i"
        fun top() = b.findViewWithTag<View>(key)?.let { v -> IntArray(2).also(v::getLocationInWindow)[1] }
        val was = top()
        open = i.takeIf { open != i }; section = null; said = null
        fill()
        val page = page ?: return
        page.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                page.viewTreeObserver.removeOnPreDrawListener(this)
                val now = top()
                if (was == null || now == null || now == was) return true
                page.scrollBy(0, now - was)
                return false
            }
        })
    }

    /** 課程地圖：照 nook-core 排好的座標，一格一章（TextView，報讀念得到），線在底下。點開一章：說明在那一排下面（寬 width dp），後面的排往下推 */
    private fun mapView(m: JSONObject, width: Int): Pair<View, View?> {
        val nodes = objs(m.getJSONArray("nodes"))
        val sel = open?.takeIf { it in nodes.indices }
        val row = sel?.let { nodes[it].getInt("row") } ?: -1
        val card = sel?.let { chapterCard(nodes[it].getJSONObject("card"), m.getJSONArray("picks")) }
        val cardW = minOf(dp(width), px(m.getDouble("w")))
        card?.measure(View.MeasureSpec.makeMeasureSpec(cardW, View.MeasureSpec.EXACTLY), View.MeasureSpec.UNSPECIFIED)
        val gap = if (card == null) 0 else card.measuredHeight + dp(24)
        fun down(r: Int) = if (sel != null && r > row) gap else 0
        val near = if (sel == null) null else arrs(m.getJSONArray("edges")).map { it.getInt(2) to it.getInt(3) }.filter { it.first == sel || it.second == sel }.flatMap { listOf(it.first, it.second) }.toSet() + sel
        val v = FrameLayout(act).apply {
            fun put(v: View, x: Double, y: Double, r: Int, w: Int = WRAP_CONTENT, h: Int = WRAP_CONTENT) =
                addView(v, FrameLayout.LayoutParams(w, h).apply { leftMargin = px(x); topMargin = px(y) + down(r) })
            val (w, h) = px(m.getDouble("w")) to px(m.getDouble("h")) + gap
            minimumWidth = w; minimumHeight = h
            val rows = objs(m.getJSONArray("rows"))
            // 一排深一排淺，分得出主題線
            rows.forEachIndexed { i, r -> if (i % 2 == 0) put(View(context).apply { background = round(ROW_R, col(R.color.fg) and 0x08FFFFFF) }, 0.0, r.getDouble("y"), i, w, px(r.getDouble("h"))) }
            addView(Lines(context, m, nodes.map { down(it.getInt("row")) }, sel), ViewGroup.LayoutParams(w, h))
            rows.forEachIndexed { i, r ->
                put(text(r.getString("title"), 13f, col(R.color.fg), true).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END }, 12.0, r.getDouble("labelY"), i, px(m.getDouble("labelW")) - dp(20))
                for (l in arrs(r.getJSONArray("levels"))) put(text(l.getString(2), 12f, col(R.color.muted)).apply { includeFontPadding = false }, l.getDouble(0), l.getDouble(1), i)
            }
            nodes.forEachIndexed { i, n ->
                val tones = n.getJSONArray("segs").let { a -> (0 until a.length()).map(a::getString) }
                val faint = if (kind != null) (if (kind in tones) 1f else .35f) else if (near == null || i in near) 1f else .6f // 聚焦時太淡會像沒有教材
                val (x, y, r) = Triple(n.getDouble("x"), n.getDouble("y"), n.getInt("row"))
                put(Chapter(context, n, i == sel).apply {
                    alpha = faint; tag = "node $i"
                    setOnClickListener { openChapter(i, false) }
                }, x, y, r, px(m.getDouble("nodeW")), px(m.getDouble("nodeH")))
                if (n.getBoolean("here")) put(nextTag(faint), x + m.getDouble("nodeW") - 58, y - 9, r)
            }
            if (card != null) {
                val r = rows[row]
                addView(card, FrameLayout.LayoutParams(cardW, card.measuredHeight).apply { topMargin = px(r.getDouble("y") + r.getDouble("h")) + dp(8) })
                card.tag = "card"
            }
        }
        return v to card
    }

    /** 變淡時跟底色混，不用透明：不然後面那一格的框線會透出來 */
    private fun nextTag(k: Float) = text("下一堂", 12f, tone("on_accent")).apply {
        includeFontPadding = false; background = round(9, androidx.core.graphics.ColorUtils.blendARGB(col(R.color.bg), col(R.color.accent), k)); setPadding(dp(8), dp(2), dp(8), dp(2))
        importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_NO // 那一格自己會念
    }

    /** 點開一章的說明：位置、老師的介紹、每一節的狀態、要先學和學完可以接的章（點了跳過去） */
    private fun chapterCard(c: JSONObject, picks: JSONArray) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = round(CARD_R, tone("card"))
        setPadding(dp(16), dp(14), dp(16), dp(10))
        isClickable = true // 點說明的空白不要點到底下的地圖
        val muted = col(R.color.muted)
        fun dot(t: String) = View(act).apply { background = round(4, tone(t)) }
        fun label(s: String) = addView(text(s, 12f, muted).apply { setPadding(0, dp(14), 0, dp(2)) })
        addView(text(c.getString("place"), 12f, muted))
        addView(text(c.getString("title"), 18f, col(R.color.fg), true).apply { setPadding(0, dp(2), 0, 0) })
        addView(text(c.getString("focus"), 12f, muted).apply { setPadding(0, dp(2), 0, 0) })
        act.str(c, "intro")?.let { addView(text(it, 14f, col(R.color.fg)).apply { setLineSpacing(0f, 1.25f); setPadding(0, dp(8), 0, 0) }) }
        val sections = objs(c.getJSONArray("sections"))
        if (sections.isNotEmpty()) label("這一章的節")
        for (s in sections) sectionRow(this, s, picks)
        for ((k, title) in listOf("before" to "要先學", "after" to "學完可以接")) {
            val l = objs(c.getJSONArray(k))
            if (l.isNotEmpty()) label(title)
            for (n in l) addView(LinearLayout(context).apply {
                minimumHeight = dp(48); setPadding(0, dp(6), 0, dp(6)); background = act.ripple(IN_R, round(IN_R, 0))
                addView(dot(n.getString("tone")), LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(10); topMargin = dp(7) })
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text(n.getString("name"), 14f, col(R.color.fg)))
                    addView(text(n.getString("why"), 12f, muted).apply { setPadding(0, dp(2), 0, 0) })
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                setOnClickListener { openChapter(n.getInt("to"), true) }
            })
        }
    }

    /** 說明裡的一節：能選的、底下有東西要你按的點開；能選的底下兩顆鈕說清楚按了會怎樣 */
    private fun sectionRow(card: LinearLayout, s: JSONObject, picks: JSONArray) {
        val (key, can) = s.getString("key") to s.getBoolean("pick")
        val opens = s.optBoolean("open", can)
        val muted = col(R.color.muted)
        card.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(6), 0, dp(6))
            addView(View(act).apply { background = round(4, tone(s.getString("tone"))) }, LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(10) })
            addView(text(s.getString("text"), 14f, col(R.color.fg)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (s.getBoolean("next")) addView(nextTag(1f), LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
            addView(text(s.getString("say"), 12f, muted).apply { setPadding(dp(10), 0, 0, 0) })
            if (opens) {
                minimumHeight = dp(48); background = act.ripple(IN_R, round(IN_R, 0))
                setOnClickListener { section = key.takeIf { section != key }; said = null; fill() }
            }
        })
        // 先修沒過：點了跳到要先上的那一節、攤開它
        s.optJSONObject("wait")?.let { w ->
            card.addView(text(w.getString("name"), 13f, col(R.color.accent)).apply {
                setPadding(dp(17), dp(2), 0, dp(6)); minimumHeight = dp(40); gravity = Gravity.CENTER_VERTICAL
                background = act.ripple(IN_R, round(IN_R, 0))
                setOnClickListener {
                    val to = w.getInt("to")
                    if (open != to) openChapter(to, true)
                    section = w.getString("key"); fill()
                }
            })
        }
        if (can && section == key) for (p in arrs(picks)) card.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(17), dp(4), 0, dp(4))
            addView(act.button(p.getString(1), !p.getBoolean(0)) { if (p.getBoolean(0)) fromHere(tutor!!, key) else take(tutor!!, key, false) }.apply { isEnabled = !picking; if (picking) alpha = .5f })
            addView(text(p.getString(2), 12f, muted).apply { setPadding(dp(10), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        skipView(card, key)
        if (opens && section == key) s.optJSONObject("more")?.let { sectionMore(card, key, it) }
        said?.takeIf { it.first == key }?.let { (_, t, c) -> card.addView(text(t, 13f, col(c)).apply { setPadding(dp(17), dp(2), 0, dp(8)) }) }
    }

    /** 要先學的線；跨主題線的是虛線。點開一章時連到它的線有箭頭，其他的淡到快看不見 */
    @SuppressLint("ViewConstructor")
    private inner class Lines(c: Context, m: JSONObject, down: List<Int>, sel: Int?) : View(c) {
        private inner class One(val line: Path, val head: Path, val cross: Boolean, val on: Boolean)
        private val all = arrs(m.getJSONArray("edges")).mapNotNull { e ->
            val (from, to) = e.getInt(2) to e.getInt(3)
            val on = sel != null && (from == sel || to == sel)
            if (!on && e.getBoolean(4)) return@mapNotNull null
            val p = arrs(e.getJSONArray(0)).mapIndexed { i, a -> px(a.getDouble(0)).toFloat() to (px(a.getDouble(1)) + down[if (i < 2) from else to]).toFloat() }
            val (x, y) = p[3]
            val back = if (p[2].first < x) -dp(7) else dp(7)
            One(
                Path().apply { moveTo(p[0].first, p[0].second); cubicTo(p[1].first, p[1].second, p[2].first, p[2].second, x, y) },
                Path().apply { moveTo(x, y); lineTo(x + back, y - dp(4)); lineTo(x + back, y + dp(4)); close() },
                e.getBoolean(1), on,
            )
        }.sortedBy { it.on }
        private val dash = DashPathEffect(floatArrayOf(dp(4).toFloat(), dp(3).toFloat()), 0f)
        private val p = Paint(Paint.ANTI_ALIAS_FLAG)
        private val accent = col(R.color.accent)
        private val faint = col(R.color.muted) and if (sel == null) 0x80FFFFFF.toInt() else 0x20FFFFFF
        override fun onDraw(c: Canvas) = all.forEach {
            p.style = Paint.Style.STROKE; p.strokeWidth = dp(1) * if (it.on) 1.8f else 1.4f
            p.color = if (it.on) accent else faint; p.pathEffect = if (it.cross) dash else null
            c.drawPath(it.line, p)
            if (it.on) { p.style = Paint.Style.FILL; p.pathEffect = null; c.drawPath(it.head, p) }
        }
    }

    /** 一章：章號和章名，底下一條色帶（一段一節）。教材還沒到的只有虛線框，看得出還是空的 */
    @SuppressLint("ViewConstructor", "AppCompatCustomView")
    private inner class Chapter(c: Context, n: JSONObject, sel: Boolean) : TextView(c) {
        private val segs = n.getJSONArray("segs").let { a -> IntArray(a.length()) { tone(a.getString(it)) } }
        private val p = Paint(Paint.ANTI_ALIAS_FLAG)
        init {
            val wait = n.getBoolean("wait")
            text = n.getString("text"); textSize = 12f; maxLines = 2; ellipsize = TextUtils.TruncateAt.END; includeFontPadding = false
            setTextColor(col(if (wait) R.color.muted else R.color.fg))
            setPadding(dp(10), dp(6), dp(10), dp(12))
            contentDescription = n.getString("say")
            isSelected = sel
            background = act.ripple(IN_R, round(IN_R, if (wait) col(R.color.bg) else tone("card")).apply {
                // 過關的底淡淡一層綠；底要是實的，線才不會透過來
                if (n.getBoolean("done")) setColor(androidx.core.graphics.ColorUtils.compositeColors(tone("ok") and 0x24FFFFFF, tone("card")))
                if (sel || n.getBoolean("here")) setStroke(dp(2), col(R.color.accent))
                else if (wait) setStroke(dp(1), col(R.color.muted) and 0x70FFFFFF, dp(3).toFloat(), dp(3).toFloat())
            })
        }
        override fun onDraw(c: Canvas) {
            super.onDraw(c)
            val (l, gap) = dp(10).toFloat() to dp(2).toFloat()
            val w = (width - l * 2 + gap) / segs.size.coerceAtLeast(1)
            val y = (height - dp(11)).toFloat()
            segs.forEachIndexed { i, s -> p.color = s; c.drawRoundRect(l + i * w, y, l + (i + 1) * w - gap, y + dp(6), dp(3).toFloat(), dp(3).toFloat(), p) }
        }
    }
}
