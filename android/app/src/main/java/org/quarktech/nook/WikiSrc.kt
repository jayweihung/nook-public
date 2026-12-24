package org.quarktech.nook

import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.LinearLayout
import java.util.concurrent.Executors
import org.json.JSONObject

/**
 * 館藏的「原始碼」「網站」分頁（#765、#769，同桌面 wiki_src.rs；站長 12/20「不要放在設定，坐在館藏多一點 tab」）：
 * 站長登記 GitHub repo、網站，後端每小時比對、有改就交給編纂整理；每列有還沒整理／整理中／整理完的標記（#825）、
 * 「看 Wiki」和整理出的 Wiki 頁，點了開那頁。
 * 只有站長的帳號看得到（不是就寫一句）。每列可停用、移除（按兩次），按一下登記建議的，或貼網址登記。
 * 字、網址檢查、依分頁過濾在 nook-jni／nook-core，這裡只畫
 */
internal class WikiSrc(private val act: NookActivity) {
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-wikisrc") }
    /** 開著的分頁：repo、site；null 是沒開（館藏在書架或圖書館） */
    var kind: String? = null
    /** NativeNook.wikiSources 回的那組（照 kind 過濾好的）；null 是還沒讀到 */
    private var list: JSONObject? = null
    private var note: String? = null
    private var busy = false
    /** 按了「移除」、等再按一次的那筆 */
    private var removing: Long? = null
    /** 整理出的頁全部列出來的那幾筆（不然先列 PAGES_SHOWN 頁） */
    private val expanded = HashSet<Long>()
    /** 展開涵蓋表的那幾筆（#827） */
    private val covers = HashSet<Long>()
    /** 貼網址那格：重畫時沿用，打到一半的字不會不見；換分頁時清掉 */
    private var box: EditText? = null
    /** 登出、換分頁一次加一：上一次送出去的晚回來就丟掉 */
    private var epoch = 0
    /** 拿一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    private var asks = 0
    /** 有來源在等或在整理：隔一下重讀，標記自己會變；離開那頁就不重讀 */
    private val again = Runnable { if (showing()) load() }

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun showing() = act.tab == 0 && kind != null

    /** 切到 k 那個分頁，每次都重讀 */
    fun show(k: String) {
        if (k != kind) { epoch++; list = null; note = null; removing = null; box = null; busy = false }
        kind = k
        load()
        act.render()
    }

    private fun load() {
        val k = kind ?: return
        if (!act.signedIn) return
        val (e, n) = epoch to ++asks
        act.wait("src")
        act.load.execute {
            val j = JSONObject(NativeNook.wikiSources(k))
            act.ui.post {
                if (e != epoch || n != asks || act.isDestroyed) return@post
                // 讀不到（網路）：有畫過就留著、寫原因
                if (j.has("error") && list?.has("rows") == true) note = j.getString("error") else list = j
                act.ui.removeCallbacks(again)
                val s = list?.optLong("pollSecs") ?: 0
                if (s > 0) act.ui.postDelayed(again, s * 1000)
                if (showing()) act.refresh()
            }
        }
    }

    fun reset() {
        act.ui.removeCallbacks(again)
        epoch++; kind = null; list = null; note = null; busy = false; removing = null; box = null; expanded.clear(); covers.clear()
    }

    /** 送一個寫入，回來寫結果、重讀清單 */
    private fun send(clear: Boolean = false, what: () -> String) {
        if (busy || !act.signedIn) return
        busy = true; removing = null; note = null; act.render()
        val e = epoch
        net.execute {
            val j = runCatching { JSONObject(what()) }.getOrElse { JSONObject().put("note", it.message ?: "沒改成") }
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                busy = false
                note = j.optString("note")
                // 網址看不懂（ok=false）沒送出：那格留著讓人改
                if (clear && j.optBoolean("ok", true)) box?.setText("")
                load()
                if (showing()) act.render()
            }
        }
    }

    private fun add(url: String, clear: Boolean) {
        val k = kind ?: return
        send(clear) { NativeNook.wikiSourceAdd(url, k) }
    }

    private fun btn(s: String, main: Boolean, warn: Boolean = false, then: () -> Unit) = act.button(s, main, then).apply {
        isEnabled = !busy; if (busy) alpha = .5f
        if (warn) setTextColor(col(R.color.warn))
    }

    private fun line(s: String, size: Float, c: Int) = act.text(s, size, col(c)).apply { setPadding(dp(16), dp(8), dp(16), dp(8)) }

    /** 整頁：館藏的頁首和分頁，下面是這個分頁的來源 */
    fun page(): View = act.keepPage(
        "來源 $kind",
        act.topBar(act.title("館藏"), act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { load() }),
        act.libraryHead(false, null),
        *body().toTypedArray(),
    )

    private fun body(): List<View> {
        val j = list ?: return listOf(act.say("src", "載入中…") { load(); act.render() })
        act.str(j, "hidden")?.let { return listOf(act.blank(R.drawable.ic_folder_tree, it)) }
        if (!j.has("rows")) return listOf(act.say("src", "拿不到來源：" + j.optString("error")) { list = null; load(); act.render() })
        val views = mutableListOf<View>(act.text(j.getString("help"), 13f, col(R.color.muted)).apply { setPadding(dp(16), dp(4), dp(16), dp(4)) })
        act.str(j, "empty")?.let { views += line(it, 14f, R.color.muted) }
        val rows = j.getJSONArray("rows")
        for (i in 0 until rows.length()) views += row(j, rows.getJSONObject(i))
        // 建議的（後端給，還沒登記才列）：按一下登記
        val sug = j.getJSONArray("suggest")
        for (i in 0 until sug.length()) {
            val s = sug.getJSONObject(i)
            views += LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(10), dp(12), dp(10))
                addView(act.text(j.getString("suggestHelp"), 13f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(12) })
                addView(btn(s.getString("label"), true) { add(s.getString("url"), false) })
            }
        }
        // 貼網址＋登記
        val q = box ?: EditText(act).apply {
            hint = j.getString("hint")
            isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_VARIATION_URI
            imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        }.also { box = it }
        (q.parent as? ViewGroup)?.removeView(q)
        q.setOnEditorActionListener { _, a, _ -> (a == EditorInfo.IME_ACTION_GO).also { if (it) add(q.text.toString(), true) } }
        views += LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(4), dp(12), dp(10))
            addView(q, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
            addView(btn(j.getString("add"), false) { add(q.text.toString(), true) })
        }
        note?.let { views += line(it, 13f, R.color.muted) }
        return views
    }

    private fun look(s: String) = col(when (s) { "running" -> R.color.accent; "done" -> R.color.ok; "trouble" -> R.color.warn; else -> R.color.muted })

    /** 涵蓋表的一列：寫好了／還沒寫／略過、單元名、略過的原因；寫好的點了開那頁 */
    private fun unit(u: JSONObject) = LinearLayout(act).apply {
        val slug = act.str(u, "open")
        setPadding(dp(16), dp(6), dp(16), dp(6))
        addView(act.text(u.getString("mark"), 13f, look(u.getString("look"))), LinearLayout.LayoutParams(dp(60), WRAP_CONTENT))
        addView(LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(act.text(u.getString("title"), 14f, col(if (slug != null) R.color.accent else R.color.fg)))
            act.str(u, "note")?.let { addView(act.text(it, 13f, col(R.color.muted))) }
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        if (slug != null) { minimumHeight = dp(44); setOnClickListener { act.openWikiTab(slug) } }
    }

    /** 「還沒整理」「整理中 3/8」「整理完 · 2 頁」那個標記，有總數時旁邊一條進度 */
    private fun badge(b: JSONObject) = LinearLayout(act).apply {
        val c = look(b.getString("look"))
        gravity = Gravity.CENTER_VERTICAL
        addView(act.text(b.getString("text"), 13f, c).apply {
            setPadding(dp(8), dp(2), dp(8), dp(2))
            background = act.round(6, c and 0xffffff or 0x1c000000)
        })
        if (!b.isNull("frac")) addView(act.progress(b.getDouble("frac")), LinearLayout.LayoutParams(dp(96), dp(4)).apply { marginStart = dp(10) })
    }

    /** 一個來源：名字、整理到哪的標記、狀態那行、出錯原因、整理出的頁（點了開那頁）、看 Wiki／停用／移除 */
    private fun row(j: JSONObject, r: JSONObject) = LinearLayout(act).apply {
        val id = r.getLong("id"); val on = r.getBoolean("enabled")
        orientation = LinearLayout.VERTICAL; setPadding(0, dp(10), 0, dp(10))
        fun pad(v: View) = v.apply { setPadding(dp(16), 0, dp(16), 0) }
        addView(pad(act.text(r.getString("title"), 16f, col(R.color.fg))))
        addView(badge(r.getJSONObject("badge")), LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), dp(4)) })
        addView(pad(act.text(r.getString("line"), 13f, col(R.color.muted))))
        act.str(r, "routed")?.let { addView(pad(act.text(it, 13f, col(R.color.muted)))) }
        act.str(r, "problem")?.let { addView(pad(act.text(it, 13f, col(R.color.warn)))) }
        val pages = r.getJSONArray("pages")
        if (pages.length() > 0) {
            val all = id in expanded
            val n = if (all) pages.length() else minOf(pages.length(), PAGES_SHOWN)
            val chips = (0 until n).map { k ->
                val p = pages.getJSONObject(k)
                act.soft(p.getString("label")) { act.openWikiTab(p.getString("slug")) } as View
            }.toMutableList()
            if (pages.length() > PAGES_SHOWN) chips += act.chip(if (all) "收起來" else "還有 ${pages.length() - PAGES_SHOWN} 頁", false) {
                if (all) expanded.remove(id) else expanded.add(id); act.render()
            }
            addView(act.sideRow(chips, 16, 6))
        }
        r.optJSONObject("cover")?.let { c ->
            val shown = id in covers
            addView(act.sideRow(listOf(act.chip(c.getString("label"), shown) {
                if (shown) covers.remove(id) else covers.add(id); act.render()
            }), 16, 6))
            val us = c.getJSONArray("units")
            if (shown) for (k in 0 until us.length()) addView(unit(us.getJSONObject(k)))
        }
        addView(LinearLayout(act).apply {
            gravity = Gravity.END; setPadding(dp(16), 0, dp(12), 0)
            if (removing == id) {
                addView(btn(j.getString("keep"), false) { removing = null; act.render() })
                addView(btn(j.getString("confirm"), false, warn = true) { send { NativeNook.wikiSourceDelete(id) } })
            } else {
                act.str(r, "front")?.let { slug -> addView(act.button(j.getString("open"), true) { act.openWikiTab(slug) }) }
                addView(btn(r.getString("toggle"), false) { send { NativeNook.wikiSourceSet(id, !on) } })
                addView(btn(j.getString("remove"), false, warn = true) { removing = id; act.render() }
                    .apply { contentDescription = j.getString("removeHelp") })
            }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    }

    fun destroy() = net.shutdownNow()

    private companion object {
        /** 一個來源先列幾頁（同桌面） */
        const val PAGES_SHOWN = 6
    }
}
