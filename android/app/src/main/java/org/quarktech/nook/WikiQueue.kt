package org.quarktech.nook

import android.app.AlertDialog
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import org.json.JSONObject
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * 「整理名單」（同桌面 wiki_queue.rs）：正在整理哪一件、誰在排、最近完成的；還沒開始的可以取消。
 * 排好的列和句子從 nook_core::wiki_queue 來，這裡只畫、開著時隔一陣子重拿。
 */
internal class WikiQueue(private val act: NookActivity) {
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-wiki-queue") }
    private var dlg: AlertDialog? = null

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)

    fun close() { dlg?.dismiss(); dlg = null }

    /** 背景做完才畫；對話框關了就不畫；金鑰失效回登入 */
    private fun run(d: AlertDialog, work: () -> String?, on: Executor = net, then: (JSONObject) -> Unit) = on.execute {
        if (dlg !== d) return@execute
        val j = runCatching { JSONObject(work() ?: "{}") }.getOrElse { JSONObject().put("error", it.message ?: "讀不懂") }
        act.ui.post {
            if (act.isDestroyed || !act.signedIn || dlg !== d || !d.isShowing) return@post
            if (j.optBoolean("login")) { close(); act.signOut("登入過期了，請重新登入") } else then(j)
        }
    }

    /** changed：取消了一件，卡片上的「W 排隊」要跟著拿掉 */
    fun open(video: Boolean, changed: () -> Unit) {
        close()
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(20), dp(4), dp(20), dp(8)) }
        val note = text("", 13f, col(R.color.warn)).apply { visibility = View.GONE; setPadding(0, dp(4), 0, dp(4)) }
        val rows = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        box.addView(note, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        box.addView(rows, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        val d = AlertDialog.Builder(act).setTitle(if (video) "影音整理名單" else "書的整理名單")
            .setView(ScrollView(act).apply { addView(box) })
            .setPositiveButton("關閉", null)
            .setOnDismissListener { if (dlg === it) dlg = null }
            .create()
        dlg = d
        var had = false
        val busy = HashSet<Long>()
        lateinit var load: () -> Unit
        val again = Runnable { if (dlg === d) load() }
        var asks = 0
        fun first() { rows.removeAllViews(); act.wait("queue"); rows.addView(act.say("queue", "載入中…") { first(); load() }) }
        fun say(s: String?) { note.text = s ?: ""; note.visibility = if (s == null) View.GONE else View.VISIBLE }

        fun row(r: JSONObject, n: Int?) = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(8), 0, dp(8))
            val id = r.optLong("id")
            n?.let { addView(text("$it.", 13f, col(R.color.muted)), LinearLayout.LayoutParams(dp(28), WRAP_CONTENT)) }
            addView(LinearLayout(act).apply {
                orientation = LinearLayout.VERTICAL
                addView(text(r.optString("name"), 15f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
                act.str(r, "sub")?.let { addView(text(it, 12f, col(if (r.optBoolean("bad")) R.color.warn else R.color.muted))) }
                r.optInt("pct", -1).takeIf { it >= 0 }?.let { p ->
                    addView(ProgressBar(act, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100; progress = p },
                        LinearLayout.LayoutParams(MATCH_PARENT, dp(6)).apply { topMargin = dp(4) })
                }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
            if (n != null) {
                val b = act.button(if (id in busy) "取消中" else "取消", false) {}
                b.isEnabled = id !in busy
                b.setOnClickListener {
                    if (!busy.add(id)) return@setOnClickListener
                    b.text = "取消中"; b.isEnabled = false; say(null)
                    run(d, { NativeNook.mediaWiki("unqueue", "$id") }) { j ->
                        busy.remove(id)
                        say(act.str(j, "error"))
                        if (act.str(j, "error") == null) changed()
                        load()
                    }
                }
                addView(b)
            }
            act.str(r, "page")?.let { p -> addView(act.button("Wiki 頁", false) { close(); act.openWikiTab(p) }) }
        }

        load = {
            act.ui.removeCallbacks(again)
            val n = ++asks
            run(d, { NativeNook.wikiQueue(video) }, act.load) { j ->
                if (n != asks) return@run
                if (j.has("line")) {
                    if (!had) say(null)
                    had = true
                    rows.removeAllViews()
                    rows.addView(text(j.optString("line"), 15f, col(R.color.fg)))
                    for ((key, title) in listOf("running" to "已經開始的", "waiting" to "排隊", "finished" to "最近完成")) {
                        val l = j.optJSONArray(key) ?: continue
                        if (l.length() == 0) continue
                        val wait = key == "waiting"
                        rows.addView(text(if (wait) "$title ${l.length()}" else title, 12f, col(R.color.muted)).apply { setPadding(0, dp(16), 0, 0) })
                        for (i in 0 until l.length()) rows.addView(row(l.getJSONObject(i), if (wait) i + 1 else null), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
                    }
                } else if (!had) { rows.removeAllViews(); say("拿不到名單：" + j.optString("error")) }
                // 拿到、沒拿到都再排下一次；關掉就停
                act.ui.postDelayed(again, j.optLong("poll", 60_000))
            }
        }
        first()
        d.show()
        load()
    }
}
