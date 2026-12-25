package org.quarktech.nook

import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject
import java.util.concurrent.Executor

/**
 * Wiki 閱讀紀錄（同電腦版 wiki/read.rs）：書架進度、難度地圖、閱讀歷史。
 * 分組、先修、天數和時間都在 nook-jni wiki_log.rs（規則 nook_core::wiki_read），這裡只畫、記切在哪個分頁和地圖點了哪本。
 */
internal class ReadLog(private val act: NookActivity) {
    /** wikiLog／wikiMark 回的；null 是還沒拿 */
    private var doc: JSONObject? = null
    private var tab = "shelf"
    private var picked: String? = null
    private var busy = false
    private var note: String? = null
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    /** 拿一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    private var asks = 0

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun list(a: JSONArray?) = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }
    private fun has(a: JSONArray?, s: String) = (0 until (a?.length() ?: 0)).any { a!!.optString(it) == s }

    fun reset() { epoch++; doc = null; tab = "shelf"; picked = null; busy = false; note = null }

    /** 打開：每次重拿（別台讀的也算） */
    fun open(again: Boolean = false) {
        if (busy && !again) return
        busy = false
        ask("拿不到閱讀紀錄：", act.load) { NativeNook.wikiLog() }
    }

    private fun ask(fail: String, on: Executor, call: () -> String) {
        if (busy || !act.signedIn) return
        val (e, n) = epoch to ++asks
        busy = true; note = null; act.wait("log")
        act.render()
        on.execute {
            val j = JSONObject(call())
            act.ui.post {
                if (e != epoch || n != asks || act.isDestroyed) return@post
                busy = false
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("shelf")) doc = j else note = fail + j.optString("error")
                act.render()
            }
        }
    }

    /** 頁首（Wiki 的標題列、搜尋框、分段）放最上面，跟著一起捲 */
    fun view(head: LinearLayout): View {
        val d = doc
        (note ?: if (busy) "載入中…" else null)?.let { head.addView(act.say("log", it, quiet = d != null) { open(true) }) }
        if (d == null) return act.scrollPage(head)
        head.addView(act.chipRow(listOf("shelf" to "書架進度", "map" to "難度地圖", "log" to "閱讀歷史"), tab) { tab = it; act.render() })
        head.addView(text(d.optString("head"), 13f, col(R.color.muted)).apply { setPadding(dp(16), dp(4), dp(16), 0) })
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(32)) }
        when (tab) {
            "map" -> map(box, d)
            "log" -> log(box, d)
            else -> shelf(box, d)
        }
        return act.keepPage("wiki-log-$tab", head, act.narrow(box, 720))
    }

    private fun shelf(box: LinearLayout, d: JSONObject) {
        val groups = list(d.optJSONArray("shelf"))
        if (groups.isEmpty()) box.addView(act.blank(R.drawable.ic_library_big, "Wiki 裡還沒有書"))
        groups.forEach { g ->
            box.addView(act.heading(g.optString("label")))
            list(g.optJSONArray("rows")).forEach { box.addView(book(it)) }
        }
    }

    /** 一本：書名和進度點了開書首頁；下面一排標想讀、讀完、開始讀或接著讀 */
    private fun book(r: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, 0, 0, dp(8))
        val id = r.optString("book")
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
            setPadding(dp(16), dp(6), dp(16), dp(6)); background = act.ripple(0)
            addView(text(r.optString("title"), 16f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(bar(r.optInt("pct")), LinearLayout.LayoutParams(dp(56), dp(4)).apply { leftMargin = dp(12) })
            addView(text(r.optString("sub"), 13f, col(R.color.muted)).apply { gravity = Gravity.END; minWidth = dp(44) })
            setOnClickListener { act.openWiki(id, true) }
        })
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(4), 0, dp(4), 0)
            if (!r.isNull("want")) { val on = r.optBoolean("want"); addView(act.chip("想讀", on) { mark(id, if (on) "" else "want") }) }
            val done = r.optBoolean("done")
            addView(act.chip("讀完", done) { mark(id, if (done) "" else "done") })
            addView(View(act), LinearLayout.LayoutParams(0, 1, 1f))
            r.optJSONObject("next")?.let { n ->
                addView(act.button(r.optString("go"), false) { act.openWiki(n.optString("slug"), true) }.apply { tooltipText = n.optString("label") })
            }
        })
    }

    private fun mark(book: String, m: String) = ask("沒存到：", act.net) { NativeNook.wikiMark(book, m) }

    /** 讀了幾成：一條，沒讀的部分是淡的 */
    private fun bar(pct: Int) = LinearLayout(act).apply {
        background = act.round(2, act.tone("sel"))
        if (pct > 0) addView(View(act).apply { background = act.round(2, col(R.color.accent)) }, LinearLayout.LayoutParams(0, MATCH_PARENT, pct.toFloat()))
        addView(View(act), LinearLayout.LayoutParams(0, MATCH_PARENT, (100 - pct).toFloat()))
    }

    /** 難度地圖：一個領域一段，裡面照程度排；點一本標出先讀（深一點的底）和之後（淡的底） */
    private fun map(box: LinearLayout, d: JSONObject) {
        val domains = list(d.optJSONArray("map"))
        if (domains.isEmpty()) return box.addView(act.blank(R.drawable.ic_layers, "還沒有書標程度"))
        val cur = domains.flatMap { list(it.optJSONArray("levels")) }.flatMap { list(it.optJSONArray("books")) }.find { it.optString("book") == picked }
        domains.forEach { dom ->
            box.addView(act.heading(dom.optString("domain")))
            list(dom.optJSONArray("levels")).forEach { lv ->
                box.addView(text(lv.optString("label"), 13f, col(R.color.muted)).apply { setPadding(dp(16), dp(8), dp(16), dp(2)) })
                list(lv.optJSONArray("books")).forEach { b -> box.addView(node(b, cur), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(2), dp(12), dp(2)) }) }
            }
        }
    }

    private fun node(b: JSONObject, cur: JSONObject?) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val id = b.optString("book")
        val here = cur != null && id == picked
        val accent = col(R.color.accent) and 0xFFFFFF
        val face = when {
            here -> accent or (0x50 shl 24)
            has(cur?.optJSONArray("pre"), id) -> accent or (0x2C shl 24)
            has(cur?.optJSONArray("post"), id) -> accent or (0x14 shl 24)
            else -> col(R.color.panel)
        }
        background = act.ripple(ROW_R, act.round(ROW_R, face))
        setPadding(dp(12), 0, dp(12), 0)
        isSelected = here
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(44)
            addView(text(b.optString("title"), 15f, col(R.color.fg), here).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (b.optBoolean("started")) addView(act.icon(R.drawable.ic_check, col(R.color.accent), 16).apply { contentDescription = "開始讀了" })
        })
        if (here) {
            addView(text(b.optString("note"), 14f, col(R.color.muted)).apply { setLineSpacing(0f, 1.3f) })
            addView(act.button("打開這本", false) { act.openWiki(id, true) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(-14) })
        }
        setOnClickListener { picked = if (here) null else id; act.render() }
    }

    /** 閱讀歷史：近 7 天每天多久、最近讀過的頁 */
    private fun log(box: LinearLayout, d: JSONObject) {
        box.addView(LinearLayout(act).apply {
            setPadding(dp(12), dp(16), dp(12), dp(16))
            val days = list(d.optJSONArray("days"))
            days.forEachIndexed { i, x -> addView(day(x, i == days.lastIndex), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) }
        })
        val rows = list(d.optJSONArray("log"))
        if (rows.isEmpty()) box.addView(text("還沒有紀錄。讀超過 30 秒的頁才會記進來", 14f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), 0) })
        rows.forEach { r ->
            box.addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
                setPadding(dp(16), dp(6), dp(16), dp(6)); background = act.ripple(0)
                addView(text(r.optString("day"), 13f, col(R.color.muted)), LinearLayout.LayoutParams(dp(52), WRAP_CONTENT))
                addView(text(r.optString("label"), 16f, col(R.color.fg)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(text(r.optString("time"), 13f, col(R.color.muted)).apply { setPadding(dp(12), 0, 0, 0) })
                setOnClickListener { act.openWiki(r.optString("slug"), true) }
            })
        }
    }

    private fun day(x: JSONObject, today: Boolean) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_HORIZONTAL
        val part = x.optInt("part")
        // 讀了不到最久那天的百分之一，part 是 0：有沒有讀看 time
        val read = !x.isNull("time")
        // 「1 小時 20 分」一格放不下：折成兩行，沒讀的也留一樣高
        addView(text(act.str(x, "time") ?: "", 11f, col(R.color.muted)).apply { gravity = Gravity.CENTER_HORIZONTAL or Gravity.BOTTOM; minLines = 2; maxLines = 2 },
            LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(LinearLayout(act).apply {
            gravity = Gravity.BOTTOM
            val h = if (read) dp(maxOf(4, 48 * part / 100)) else dp(2)
            addView(View(act).apply { background = act.round(3, if (read) col(R.color.accent) else col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, h))
        }, LinearLayout.LayoutParams(MATCH_PARENT, dp(48)).apply { setMargins(dp(4), dp(4), dp(4), dp(4)) })
        addView(text(if (today) "今天" else x.optString("day"), 12f, col(if (today) R.color.fg else R.color.muted), today).apply { gravity = Gravity.CENTER_HORIZONTAL })
    }
}
