package org.quarktech.nook

import android.app.AlertDialog
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ProgressBar
import android.widget.ScrollView
import android.widget.TextView
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 書庫的「找書」（Anna，#621，同桌面 anna.rs）：字和規則都在 nook-jni 的 anna.rs，這裡只畫、只排每幾秒問一次。
 * 搜尋要排找書那台的隊，每 3 秒問一次；按了匯入每 2 秒問進度；進了書庫重拿書架。
 */
internal class Anna(private val act: NookActivity) {
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-anna") }
    // 封面是外站的圖，慢的話別卡住搜尋和進度
    private val pics = Executors.newSingleThreadExecutor { Thread(it, "nook-anna-pic") }
    private var dlg: AlertDialog? = null
    /** 每搜一次加一：舊搜尋的輪詢看到不一樣就停 */
    private var seq = 0

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)

    fun close() { dlg?.dismiss(); dlg = null; seq++ }

    /** 背景做完才畫；對話框關了就不畫；金鑰失效回登入 */
    private fun run(d: AlertDialog, work: () -> String, then: (JSONObject) -> Unit) = net.execute {
        val j = runCatching { JSONObject(work()) }.getOrElse { JSONObject().put("error", it.message ?: "讀不懂") }
        act.ui.post {
            if (act.isDestroyed || !act.signedIn || dlg !== d || !d.isShowing) return@post
            if (j.optBoolean("login")) { close(); act.signOut("登入過期了，請重新登入") } else then(j)
        }
    }

    private fun later(ms: Long, f: () -> Unit) { act.ui.postDelayed(f, ms) }

    fun open() {
        close()
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(20), dp(4), dp(20), dp(8)) }
        val q = EditText(act).apply {
            hint = "書名、作者，或貼上書籍網址、md5"
            isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        }
        val quota = text("", 12f, col(R.color.muted)).apply { visibility = View.GONE; setPadding(0, dp(4), 0, 0) }
        val status = text("搜尋要排找書那台的隊，常要等一兩分鐘。只匯入 EPUB、PDF；搜不到時，可在自己的瀏覽器找到書，把網址或 md5 貼進來", 13f, col(R.color.muted))
            .apply { setPadding(0, dp(12), 0, dp(4)) }
        val rows = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        val d = AlertDialog.Builder(act).setTitle("找書").setView(ScrollView(act).apply { addView(box) })
            .setPositiveButton("關閉", null)
            .setOnDismissListener { if (dlg === it) { dlg = null; seq++ } }
            .create()
        dlg = d

        fun loadQuota() = run(d, { NativeNook.annaQuota() }) { j ->
            val line = act.str(j, "line") ?: return@run
            quota.text = line; quota.visibility = View.VISIBLE
            quota.setTextColor(col(if (j.optBoolean("warn")) R.color.warn else R.color.muted))
        }

        fun say(s: String, warn: Boolean) { status.text = s; status.visibility = View.VISIBLE; status.setTextColor(col(if (warn) R.color.warn else R.color.muted)) }

        fun cover(url: String?, into: ImageView) {
            url ?: return
            pics.execute {
                val b = NativeNook.annaCover(url)?.let { act.shrink(it) } ?: return@execute
                act.ui.post { if (dlg === d) { into.setImageBitmap(b); into.scaleType = ImageView.ScaleType.CENTER_CROP; into.setPadding(0, 0, 0, 0) } }
            }
        }

        fun row(r: JSONObject) = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(10), 0, dp(10))
            val raw = r.optJSONObject("raw")?.toString() ?: "{}"
            val ok = r.optBoolean("ok")
            val pic = ImageView(act).apply {
                setImageResource(R.drawable.ic_book_open_text); setColorFilter(col(R.color.muted))
                scaleType = ImageView.ScaleType.CENTER_INSIDE; setPadding(dp(12), dp(12), dp(12), dp(12))
                background = act.round(6, col(R.color.panel)); clipToOutline = true
            }
            cover(act.str(r, "cover"), pic)
            addView(pic, LinearLayout.LayoutParams(dp(48), dp(68)))
            val meta = text(r.optString("meta"), 12f, col(if (ok) R.color.muted else R.color.warn))
            val bar = ProgressBar(act, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100; visibility = View.GONE }
            addView(LinearLayout(act).apply {
                orientation = LinearLayout.VERTICAL; setPadding(dp(12), 0, dp(8), 0)
                addView(text(r.optString("name"), 15f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
                act.str(r, "by")?.let { addView(text(it, 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }) }
                addView(meta)
                addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, dp(6)).apply { topMargin = dp(4) })
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            val right = FrameLayout(act)
            addView(right, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))

            lateinit var start: () -> Unit
            fun show(v: View) { right.removeAllViews(); right.addView(v) }
            fun have(doc: Long) {
                bar.visibility = View.GONE; meta.text = r.optString("meta"); meta.setTextColor(col(R.color.muted))
                // 書架上有這本才給「打開」（書架重拿回來之後；不在自己書架上的只寫已在書庫）
                show(LinearLayout(act).apply {
                    orientation = LinearLayout.VERTICAL; gravity = Gravity.END
                    addView(text("✓ 已在書庫", 13f, col(R.color.accent)))
                    act.shelfBook(doc)?.let { b -> addView(act.button("打開", false) { close(); act.openBook(b) }) }
                })
            }
            fun failed(why: String, retry: Boolean) {
                bar.visibility = View.GONE; meta.text = why; meta.setTextColor(col(R.color.warn))
                show(if (retry) act.button("重試", false) { start() } else View(act))
            }
            fun track(task: String): Unit = later(2000) {
                run(d, { NativeNook.annaProgress(task) }) { j ->
                    when {
                        // shortcut: 等 1.5 秒讓書架重拿回來再找這本給「打開」；書架很慢時只寫已在書庫，要的話改成書架拿到時通知
                        j.optBoolean("have") -> { act.loadShelf(quiet = true); later(1500) { if (dlg === d) have(j.optLong("doc")) }; loadQuota() }
                        j.has("failed") -> { failed(j.optString("failed"), j.optBoolean("retry")); loadQuota() }
                        else -> {
                            act.str(j, "line")?.let { meta.text = it; meta.setTextColor(col(R.color.muted)) }
                            j.optInt("pct", -1).takeIf { it >= 0 }?.let { bar.progress = it }
                            track(task)
                        }
                    }
                }
            }
            start = {
                show(text("匯入中", 13f, col(R.color.muted)))
                meta.text = "送出中…"; meta.setTextColor(col(R.color.muted)); bar.progress = 0; bar.visibility = View.VISIBLE
                run(d, { NativeNook.annaImport(raw) }) { j ->
                    when {
                        j.optBoolean("have") -> have(j.optLong("doc"))
                        act.str(j, "task") != null -> track(j.getString("task"))
                        else -> failed(j.optString("error"), true)
                    }
                }
            }
            show(act.button("匯入", true) { start() }.apply { isEnabled = ok; alpha = if (ok) 1f else 0.4f })
        }

        fun results(j: JSONObject) {
            val l = j.optJSONArray("results") ?: return
            status.visibility = View.GONE
            for (i in 0 until l.length()) rows.addView(row(l.getJSONObject(i)), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }

        fun poll(job: String, s: Int, t0: Long): Unit = later(3000) {
            if (s != seq) return@later
            val secs = (System.currentTimeMillis() - t0) / 1000
            run(d, { NativeNook.annaPoll(job, secs) }) { j ->
                if (s != seq) return@run
                when {
                    j.has("results") -> results(j)
                    j.has("note") -> say(j.getString("note"), true)
                    else -> { act.str(j, "wait")?.let { say(it, false) }; poll(job, s, t0) }
                }
            }
        }

        fun search() {
            val text = q.text.toString().trim()
            if (text.isEmpty()) return
            val s = ++seq
            rows.removeAllViews(); say("送出中…", false)
            run(d, { NativeNook.annaSearch(text) }) { j ->
                if (s != seq) return@run
                when {
                    j.has("results") -> results(j)
                    j.has("job") -> { say("排隊中", false); poll(j.getString("job"), s, System.currentTimeMillis()) }
                    else -> say(act.str(j, "note") ?: j.optString("error"), true)
                }
            }
        }
        q.setOnEditorActionListener { _, _, _ -> search(); true }

        box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(q, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button("搜尋", true) { search() })
        })
        listOf(quota, status, rows).forEach { box.addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
        d.show()
        loadQuota()
        // 只給模擬器測（同 nook_api）：帶 anna=<書名> 開 App 就搜
        if (act.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0) act.intent?.getStringExtra("anna")?.let { q.setText(it); search() }
    }
}
