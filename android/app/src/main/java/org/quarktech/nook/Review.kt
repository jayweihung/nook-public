package org.quarktech.nook

import android.graphics.Color
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import org.json.JSONObject
import java.util.concurrent.Executor

/**
 * Wiki 每日複習卡（#757，同電腦版 wiki/read.rs 的複習）：牌堆、評分、復原在 nook-jni review.rs（規則 nook_core::wiki_read），
 * 這裡只畫一張卡和評分鈕、記翻面。章卡、單字卡先想再翻面；劃線卡直接看原句。
 * 同一塊上面切到「閱讀紀錄」，那邊在 ReadLog.kt。
 */
internal class Review(private val act: NookActivity) {
    /** wikiReview／wikiGrade／wikiUndo 回的；null 是還沒拿 */
    private var doc: JSONObject? = null
    private var busy = false
    private var flipped = false
    private var note: String? = null
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    /** 拿一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    private var asks = 0

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)

    /** 今天還剩幾張（頁首那顆鈕旁邊寫）；還沒拿是 0 */
    val left get() = doc?.optInt("left") ?: 0

    /** 切在「閱讀紀錄」 */
    var log = false
        private set
    private val readLog = ReadLog(act)

    fun reset() { log = false; readLog.reset(); epoch++; doc = null; busy = false; flipped = false; note = null }

    /** 打開：每次重拿今天的（隔天就是新的一輪） */
    fun open(again: Boolean = false) {
        if (log) return readLog.open(again)
        if (busy && !again) return
        busy = false
        ask(act.load) { NativeNook.wikiReview() }
    }

    private fun ask(on: Executor = act.net, call: () -> String) {
        if (busy || !act.signedIn) return
        val (e, n) = epoch to ++asks
        busy = true; note = null; act.wait("review")
        act.render()
        on.execute {
            val j = JSONObject(call())
            act.ui.post {
                if (e != epoch || n != asks || act.isDestroyed) return@post
                busy = false
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("grades")) { doc = j; flipped = false; note = j.optString("note").takeIf { !j.isNull("note") } }
                else note = "拿不到複習卡：" + j.optString("error")
                act.refresh()
            }
        }
    }

    /** 頁首（Wiki 的標題列、搜尋框）放最上面，跟著一起捲 */
    fun view(head: LinearLayout): View {
        head.addView(act.segments(listOf("review" to "每日複習", "log" to "閱讀紀錄"), if (log) "log" else "review") { log = it == "log"; open(); act.render() },
            LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(12)) })
        if (log) return readLog.view(head)
        val d = doc
        (note ?: if (d == null && busy) "載入中…" else null)?.let { head.addView(act.say("review", it) { open(true) }) }
        if (d == null) return act.scrollPage(head)
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), dp(4), dp(16), dp(32)) }
        // 剛移出的那張：寫出是哪張，按錯了可以復原
        if (!d.isNull("retired")) box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text(d.optString("retired"), 14f, col(R.color.muted)).apply { maxLines = 2 }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button("復原", false) { ask { NativeNook.wikiUndo() } })
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(8) })
        // 單字在影音的單字庫複習，這裡只說還有幾張
        val words = d.optInt("words").takeIf { it > 0 }?.let { n ->
            LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text("單字還有 $n 張", 14f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.button("去單字庫複習", false) { act.openWords() })
            }
        }
        val c = d.optJSONObject("card")
        if (c == null) {
            val e = d.optJSONObject("empty")
            if (e != null) box.addView(act.blank(R.drawable.ic_layers, e.optString("title"), e.optString("hint")))
            words?.let(box::addView)
            return act.scrollPage(head, act.narrow(box))
        }
        box.addView(card(c, d.optInt("left")))
        box.addView(foot(c, d), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) })
        words?.let { box.addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(16) }) }
        // 同一張翻面留在原地，換一張從頭
        return act.keepPage("wiki-review-" + c.optString("key"), head, act.narrow(box))
    }

    private fun badge(s: String, c: Int) = text(s, 12f, c).apply {
        background = act.round(4, (c and 0xFFFFFF) or (0x24 shl 24)); setPadding(dp(6), dp(1), dp(6), dp(1))
        layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) }
    }

    private fun card(c: JSONObject, left: Int) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(18), dp(14), dp(18), dp(18))
        val hl = c.optString("kind") == "highlight"
        // 哪本書、你劃的／新、剩幾張
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            // 書名太長就截，徽章和張數留在右邊
            addView(text(c.optString("book"), 13f, col(R.color.muted)).apply { maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (hl) addView(badge("你劃的", col(R.color.muted)))
            if (c.optBoolean("new")) addView(badge("新", col(R.color.accent)))
            addView(text("剩 $left 張", 13f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) })
        })
        if (hl) {
            addView(text(c.optString("ask"), 14f, col(R.color.muted)).apply { setPadding(0, dp(12), 0, dp(10)) })
            addView(LinearLayout(act).apply {
                addView(View(act).apply { background = act.round(2, Color.parseColor(c.optString("color", "#FACC15"))) }, LinearLayout.LayoutParams(dp(3), MATCH_PARENT).apply { rightMargin = dp(12) })
                addView(text(c.optJSONArray("claims")?.optString(0) ?: c.optString("heading"), 17f, col(R.color.fg)).apply { setLineSpacing(0f, 1.35f) },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
            if (!c.isNull("note")) addView(text(c.optString("note"), 14f, col(R.color.muted)).apply { setPadding(0, dp(10), 0, 0) })
            return@apply
        }
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(10), 0, 0)
            addView(text(c.optString("heading"), 19f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            if (!c.isNull("sound")) { val link = c.optString("sound"); addView(act.iconButton(R.drawable.ic_volume_2, "聽發音", size = 20) { act.playWiki(link) }, LinearLayout.LayoutParams(dp(44), dp(44))) }
        })
        addView(text(c.optString("ask"), 14f, col(R.color.muted)).apply { setPadding(0, dp(6), 0, 0) })
        if (flipped) {
            addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, dp(1)).apply { topMargin = dp(12); bottomMargin = dp(10) })
            val claims = c.optJSONArray("claims")
            for (i in 0 until (claims?.length() ?: 0)) addView(LinearLayout(act).apply {
                setPadding(0, dp(4), 0, dp(4))
                addView(text("${i + 1}.", 16f, col(R.color.muted)), LinearLayout.LayoutParams(dp(26), WRAP_CONTENT))
                addView(text(claims!!.optString(i), 16f, col(R.color.fg)).apply { setLineSpacing(0f, 1.3f) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
        }
    }

    /** 沒翻面只有「翻面」；翻了（劃線卡一開始就是）上排三顆評分，下排不再出、看書摘／回原書（外螢幕直立也排得下） */
    private fun foot(c: JSONObject, d: JSONObject): View {
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        if (!(flipped || c.optString("kind") == "highlight")) {
            box.addView(act.button("翻面", true) { flipped = true; act.render() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            return box
        }
        val grades = d.optJSONArray("grades")
        box.addView(LinearLayout(act).apply {
            for (i in 0 until (grades?.length() ?: 0)) grades!!.optJSONObject(i)?.let { g ->
                val id = g.optString("id")
                addView(act.button(g.optString("label"), id == "good") { grade(id) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { rightMargin = dp(8) })
            }
        })
        val more = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL }
        if (c.optBoolean("retire")) more.addView(act.soft(d.optString("retire", "不再出")) { grade("retire") }.apply {
            tooltipText = "記熟了、或對你沒用：之後不再出這張"
        })
        more.addView(View(act), LinearLayout.LayoutParams(0, 1, 1f))
        c.optJSONObject("open")?.let { o ->
            more.addView(act.button(o.optString("label"), false) {
                val b = o.optJSONObject("book")
                when {
                    o.has("page") -> act.openWiki(o.optString("page"), true)
                    b != null -> act.openBookTab(b, o.optString("from").takeIf { !o.isNull("from") })
                    else -> act.toast(o.optString("error"))
                }
            })
        }
        box.addView(more, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(4) })
        return box
    }

    private fun grade(id: String) = ask { NativeNook.wikiGrade(id) }
}
