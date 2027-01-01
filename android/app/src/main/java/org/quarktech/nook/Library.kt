package org.quarktech.nook

import android.text.Editable
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject

/**
 * 圖書館（書庫的另一頁，同桌面 catalog.rs）：策展收進來的書。搜尋、篩選、排序在後端，換一次重拿一次，
 * 一次一頁、按「再載入」拿下一頁；照分類分組、要寫的字在 nook-jni 的 catalog.rs，這裡只畫
 */
internal class Library(private val act: NookActivity) {
    /** 書庫現在看的是圖書館 */
    var shown = false
        private set
    private var j: JSONObject? = null
    private var note: String? = null
    private val pick = NookActivity.BookFilter()
    /** 每拿一次加一：篩選連點時舊的晚回來就丟掉；登出也加 */
    @Volatile private var seq = 0
    /** 登出一次加一：上一個帳號送出的「加入書架」回來就丟掉 */
    private var epoch = 0
    /** 正在加入書架的、加入失敗的原因（寫在那本下面） */
    private val adding = HashSet<Long>()
    private val errors = HashMap<Long, String>()
    /** 清單的列：分類名（String）或一排書（List<JSONObject>） */
    private var rows = emptyList<Any>()
    private var cols = 1
    /** 這份書單是用什麼字搜的；null 是還沒拿過 */
    private var asked: String? = null
    /** 正在拿下一頁 */
    private var more = false
    private var moreError: String? = null
    private var mores = 0
    /** 正在拿第一頁 */
    private var busy = false
    /** 分類拿到了（一次就好） */
    private var named = false
    /** 有書在整理進 Wiki：隔一陣子安靜重拿那幾頁，徽章才會動；沒在看圖書館就再等（同書架） */
    private var pollMs = 0L
    private val pollLater = object : Runnable {
        override fun run() {
            if (!act.signedIn) return
            if (shown && act.libraryVisible()) poll() else act.ui.postDelayed(this, pollMs)
        }
    }
    /** 打字停一下、字真的不一樣才搜（毫秒同 nook_core::shelf::LIBRARY_TYPE_MS） */
    private val typed = Runnable { if (j != null && act.signedIn && q.trim() != asked) load(true) }

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private val q get() = box.text.toString()

    private val box: EditText by lazy {
        EditText(act).apply {
            hint = "找書名、簡介或分類"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) { act.ui.removeCallbacks(typed); act.ui.postDelayed(typed, 300) }
            })
        }
    }
    private val head by lazy { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL } }
    /** 沒有書時的說明；打字時只換這塊和清單，搜尋框才不會掉焦點 */
    private val empty by lazy { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_HORIZONTAL } }
    private val foot by lazy { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_HORIZONTAL; setPadding(dp(16), 0, dp(16), dp(8)) } }
    private val list: ListView by lazy {
        ListView(act).apply {
            divider = null; clipToPadding = false; itemsCanFocus = true
            descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS
            setPadding(0, 0, 0, dp(16))
            addHeaderView(head, null, false)
            addFooterView(foot, null, false)
            adapter = books
            addOnLayoutChangeListener { _, l, _, r, _, _, _, _, _ ->
                val n = act.columns(r - l)
                if (n != cols) { cols = n; post { fill() } }
            }
        }
    }

    // 只有本人按下才送出。逾時、切回圖書館和重新整理都只讀狀態。
    private val statusBox by lazy { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL } }
    private var status: JSONObject? = null
    private var checking = false
    private var visible = false
    private val checkLater = Runnable { checkCuration() }

    fun curationVisible(on: Boolean) {
        if (visible == on) return
        visible = on
        if (on) checkCuration() else act.ui.removeCallbacks(checkLater)
    }

    private fun checkCuration(start: Boolean = false) {
        if (!visible || checking || !act.signedIn || (start && status?.optBoolean("enabled") != true)) return
        val e = epoch
        val round = status?.optLong("round", -1) ?: -1L
        checking = true
        act.ui.removeCallbacks(checkLater)
        drawCuration(start)
        act.load.execute {
            val result = JSONObject(NativeNook.libraryCuration(start, round))
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || e != epoch) return@post
                checking = false
                status = result.takeIf { it.has("words") }
                drawCuration()
                val delay = result.optLong("poll_ms")
                if (visible && delay > 0) act.ui.postDelayed(checkLater, delay)
            }
        }
    }

    private fun drawCuration(sending: Boolean = false) {
        statusBox.removeAllViews()
        val p = status ?: return
        if (p.optBoolean("show_button")) statusBox.addView(act.button(if (sending) "送出中…" else "立即找書", false) {
            checkCuration(true)
        }.apply {
            isEnabled = !checking && p.optBoolean("enabled")
            if (!isEnabled) alpha = .5f
        }, WRAP_CONTENT, WRAP_CONTENT)
        fun line(s: String, size: Float, color: Int) {
            if (s.isNotEmpty()) statusBox.addView(act.text(s, size, col(color)).apply {
                setPadding(dp(16), 0, dp(16), dp(6))
            })
        }
        if (!sending) line(p.optString("words"), 14f, R.color.fg)
        if (p.optBoolean("show_button")) line(p.optString("note"), 12f, R.color.muted)
    }

    fun show(on: Boolean) {
        shown = on; list.setSelection(0)
        if (on && j == null) load() else act.render()
    }

    /** 登出：上一個帳號看過、搜過什麼都不留 */
    fun reset() {
        curationVisible(false)
        status = null; checking = false; statusBox.removeAllViews()
        seq++; epoch++; shown = false; j = null; note = null; pick.clear(); pick.sort = null; adding.clear(); errors.clear(); rows = emptyList()
        asked = null; more = false; moreError = null; busy = false; named = false
        act.ui.removeCallbacks(pollLater)
        box.setText("")
    }

    /** typing：打字搜的，不重建整頁（重建搜尋框會掉焦點、鍵盤會收），舊的書留著等新的回來 */
    fun load(typing: Boolean = false) {
        val (n, query) = ++seq to q.trim()
        asked = query; more = false; moreError = null; busy = true; act.wait("library")
        if (typing && note == null) fill() else { note = "載入中…"; act.render() }
        val f = NookActivity.BookFilter().also { it.domain = pick.domain; it.sub = pick.sub; it.level = pick.level; it.nature = pick.nature; it.sort = pick.sort }
        if (!named) loadNames()
        act.load.execute {
            val got = JSONObject(NativeNook.library(query, f.domain, f.sub, f.level, f.nature, f.sort ?: "discovered_at"))
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || n != seq) return@post
                if (got.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                busy = false
                val quiet = typing && note == null && got.has("groups")
                if (got.has("groups")) { j = got; note = null }
                else note = "圖書館載入失敗：" + got.optString("error")
                pollNext()
                if (quiet) fill() else act.render()
            }
        }
    }

    /** 分類另外拿：慢了書先出來，到了才有篩選列和分組的名字 */
    private fun loadNames() {
        val e = epoch
        act.load.execute {
            val got = JSONObject(NativeNook.libraryDomains())
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || e != epoch || !got.has("groups")) return@post
                named = true
                if (j != null && !busy) { j = got; if (shown) act.refresh() }
            }
        }
    }

    /** 拿下一頁接在後面 */
    private fun loadMore() {
        val (n, m) = seq to ++mores
        more = true; moreError = null; act.wait("libraryMore"); fill()
        act.load.execute {
            val got = JSONObject(NativeNook.libraryMore())
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || n != seq || m != mores) return@post
                if (got.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                more = false
                if (got.has("groups")) j = got else moreError = "載入失敗：" + got.optString("error")
                pollNext()
                fill()
            }
        }
    }

    /** 手上的圖書館重拿有書在排的那幾頁；還沒拿過就不用 */
    fun poll() {
        act.ui.removeCallbacks(pollLater)
        if (j == null) return
        val n = seq
        act.load.execute {
            if (n != seq) return@execute // 又搜了別的，那次會帶新的回來
            val got = JSONObject(NativeNook.libraryPoll())
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || n != seq) return@post
                if (got.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (got.has("groups")) { j = got; fill() }
                pollNext()
            }
        }
    }

    private fun pollNext() {
        act.ui.removeCallbacks(pollLater)
        pollMs = j?.optLong("poll") ?: 0L
        if (pollMs > 0) act.ui.postDelayed(pollLater, pollMs)
    }

    /** 畫面上的書名，照分組的順序（給 Natasha 的 visible） */
    fun titles() = JSONArray().apply {
        rows.filterIsInstance<List<*>>().flatten().take(50).forEach { put((it as JSONObject).optString("title")) }
    }

    fun page() = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        head.removeAllViews()
        head.addView(act.topBar(
            act.title("館藏"),
            act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { load(); checkCuration() },
        ))
        head.addView(act.libraryHead(true, box.takeIf { j != null }))
        note?.let { head.addView(act.say("library", it) { load() }) }
        j?.let { v ->
            act.filterRows(pick, v.optJSONObject("domains"), v.optJSONArray("sorts") ?: JSONArray()) { load() }.forEach { head.addView(it) }
        }
        head.addView(statusBox)
        head.addView(empty)
        fill()
        (list.parent as? ViewGroup)?.removeView(list)
        addView(list, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }

    /** 照 j 重排清單：一組一行分類名，底下一排 cols 本 */
    private fun fill() {
        val out = ArrayList<Any>()
        val groups = j?.optJSONArray("groups") ?: JSONArray()
        for (i in 0 until groups.length()) {
            val g = groups.getJSONObject(i); val a = g.getJSONArray("books")
            g.optString("name").takeIf { it.isNotEmpty() }?.let { out.add(it) }
            out.addAll((0 until a.length()).map { a.getJSONObject(it) }.chunked(cols))
        }
        rows = out
        books.notifyDataSetChanged()
        foot.removeAllViews()
        val left = j?.optInt("left") ?: 0
        if (left > 0 && note == null) {
            foot.addView(if (more) act.say("libraryMore", "載入中…") { loadMore() } else act.button("再載入（還有 $left 本）", false) { loadMore() })
            moreError?.let { foot.addView(act.text(it, 12f, col(R.color.warn))) }
        }
        empty.removeAllViews()
        // 打字搜：舊的先看著，太久才說
        if (busy && note == null) empty.addView(act.say("library", "載入中…", quiet = true) { load() })
        if (out.isNotEmpty() || j == null || note != null) return
        val narrowed = !asked.isNullOrEmpty() || pick.domain != 0L || pick.level != null || pick.nature != null
        empty.addView(if (narrowed) act.blank(R.drawable.ic_search, "沒有符合條件的書", act = act.button("清除篩選", false) { pick.clear(); box.setText(""); load() })
            else act.blank(R.drawable.ic_library_big, "圖書館還沒有書", "下次策展執行後會放進來"))
    }

    private fun add(id: Long) {
        if (!adding.add(id)) return
        errors.remove(id); books.notifyDataSetChanged()
        val n = epoch
        act.net.execute {
            val r = JSONObject(NativeNook.libraryAdd(id))
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || n != epoch) return@post
                adding.remove(id)
                if (r.has("error")) errors[id] = r.optString("error")
                else {
                    rows.filterIsInstance<List<*>>().flatten().forEach { (it as JSONObject).let { b -> if (b.getLong("id") == id) b.put("shelf", true) } }
                    act.loadShelf(true)
                }
                fill()
            }
        }
    }

    private class Cell(val cover: Cover, val score: TextView, val title: TextView, val sub: TextView, val step: TextView, val wiki: TextView, val wikiTap: View, val add: TextView, val more: View, val error: TextView)

    val books = object : BaseAdapter() {
        override fun getCount() = rows.size
        override fun getItem(i: Int) = rows[i]
        override fun getItemId(i: Int) = i.toLong()
        override fun getViewTypeCount() = 2
        override fun getItemViewType(i: Int) = if (rows[i] is String) 0 else 1
        override fun isEnabled(i: Int) = false

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val row = rows[i]
            if (row is String) return (old as? TextView ?: act.heading("")).apply { text = row }
            val v = (old as? LinearLayout)?.takeIf { it.childCount == cols } ?: LinearLayout(act).apply {
                setPadding(dp(16), 0, dp(16), dp(20))
                repeat(cols) { k -> addView(cell(), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { if (k > 0) leftMargin = dp(12) }) }
            }
            @Suppress("UNCHECKED_CAST") val books = row as List<JSONObject>
            for (k in 0 until cols) bind(v.getChildAt(k), books.getOrNull(k))
            return v
        }
    }

    private fun cell() = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val cover = Cover(act)
        val score = act.coverTag()
        val title = act.text("", 14f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(8), 0, 0) }
        val sub = act.text("", 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
        val step = act.text("", 12f, col(R.color.muted)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
        val wiki = act.coverTag()
        // 徽章很小：外面多包一圈才點得到（同書架）
        val tap = FrameLayout(act).apply { setPadding(dp(6), dp(16), dp(16), dp(6)); addView(wiki) }
        val more = act.iconButton(R.drawable.ic_ellipsis, "更多", size = 20) {}
        val add = act.text("", 13f, col(R.color.accent), true).apply { gravity = Gravity.CENTER_VERTICAL; minHeight = dp(48) }
        val error = act.text("", 12f, col(R.color.warn))
        addView(FrameLayout(context).apply {
            addView(cover)
            addView(score, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.END or Gravity.BOTTOM).apply { setMargins(0, 0, dp(6), dp(6)) }) // 字封面的書名在上面
            addView(tap, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.START or Gravity.BOTTOM))
        })
        addView(title); addView(sub); addView(step)
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(add, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(more)
        })
        addView(error)
        foreground = act.bookFeedback(IN_R)
        tag = Cell(cover, score, title, sub, step, wiki, tap, add, more, error)
    }

    private fun bind(v: View, b: JSONObject?) {
        v.setOnClickListener(null); v.isClickable = false
        if (b == null) { v.visibility = View.INVISIBLE; return }
        v.visibility = View.VISIBLE
        val c = v.tag as Cell
        val id = b.getLong("id")
        c.title.text = b.optString("title")
        c.sub.text = b.optString("sub")
        val score = act.str(b, "score")
        c.score.visibility = if (score == null) View.GONE else View.VISIBLE
        c.score.text = score
        c.step.text = act.str(b, "step") ?: ""; c.step.visibility = if (c.step.text.isEmpty()) View.GONE else View.VISIBLE
        // Wiki 徽章：整理好的點了開 wiki 那一頁（同書架）
        val badge = act.str(b, "wiki"); val page = act.str(b, "page")
        c.wikiTap.visibility = if (badge == null) View.GONE else View.VISIBLE
        c.wiki.text = badge?.let(act::wikiWords)
        c.wiki.alpha = if (page != null) 1f else .75f
        c.wikiTap.setOnClickListener(page?.let { p -> View.OnClickListener { act.openWikiTab(p) } })
        c.wikiTap.isClickable = page != null
        c.wikiTap.contentDescription = if (page != null) "開 Wiki 頁" else badge
        // 不用先加進書架：整理到 Wiki、下載、開 Wiki 頁都在這
        c.more.visibility = if (act.str(b, "save") != null || b.optBoolean("ingest") || page != null || act.str(b, "routed") != null) View.VISIBLE else View.GONE
        c.more.setOnClickListener { act.bookMenu(it, b) }
        val on = b.optBoolean("shelf")
        c.add.text = if (on) "已在書架" else if (id in adding) "加入中…" else "加入書架"
        c.add.setTextColor(col(if (on) R.color.muted else R.color.accent))
        c.add.setOnClickListener(if (on) null else View.OnClickListener { add(id) })
        c.add.isClickable = !on
        c.error.visibility = if (id in errors) View.VISIBLE else View.GONE
        c.error.text = errors[id]
        act.showCover(c.cover, b, b.optBoolean("cover"))
        v.contentDescription = c.title.text
        // 沒有書檔、格式不認得的開不了（同桌面、網頁）
        if (!b.isNull("kind")) v.setOnClickListener { act.openBook(b) }
    }
}
