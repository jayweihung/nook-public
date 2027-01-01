package org.quarktech.nook

import android.app.AlertDialog
import android.os.SystemClock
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
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/**
 * 書庫的「找書」（#1521，同桌面 anna.rs）：字和規則都在 nook-jni 的 anna.rs，這裡只畫、只排每幾秒問一次。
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
    private fun run(d: AlertDialog, work: () -> String, pool: Executor = net, then: (JSONObject) -> Unit) = pool.execute {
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
            hint = "書名或作者"
            isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        }
        val quota = text("", 12f, col(R.color.muted)).apply { visibility = View.GONE; setPadding(0, dp(4), 0, 0) }
        val status = text("可匯入 EPUB、PDF。已有 Anna 書籍網址或 md5，也可以直接貼上。", 13f, col(R.color.muted))
            .apply { setPadding(0, dp(12), 0, dp(4)) }
        val rows = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        val d = AlertDialog.Builder(act).setTitle("找書").setView(ScrollView(act).apply { addView(box) })
            .setPositiveButton("關閉", null)
            .setOnDismissListener { if (dlg === it) { dlg = null; seq++ } }
            .create()
        dlg = d

        val bookQuota = BookQuota()
        val sourceRow = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL }
        val sourceNote = text("", 12f, col(R.color.muted))
        val opened = seq
        var saving = false
        var loading = false
        fun loadQuota() {
            val request = bookQuota.request()
            val from = bookQuota.source.orEmpty()
            run(d, { NativeNook.annaQuota(from) }) { j ->
                if (!bookQuota.current(request)) return@run
                val line = act.str(j, "line")?.takeIf { bookQuota.matches(j.optString("source")) }
                quota.visibility = if (line == null) View.GONE else View.VISIBLE
                quota.text = line
                quota.setTextColor(col(if (j.optBoolean("warn")) R.color.warn else R.color.muted))
            }
        }

        lateinit var go: TextView
        fun source(change: String = "") {
            if (saving || loading) return
            saving = change.isNotEmpty()
            loading = !saving
            go.isEnabled = !saving
            go.alpha = if (saving) 0.4f else 1f
            if (saving && seq == opened) {
                bookQuota.search()
                quota.visibility = View.GONE
            }
            sourceRow.removeAllViews()
            sourceNote.visibility = View.VISIBLE
            sourceNote.text = if (saving) "正在切換找書來源…" else "正在確認找書來源…"
            run(d, { NativeNook.bookSource(change) }, if (saving) net else act.load) { j ->
                saving = false
                loading = false
                go.isEnabled = true
                go.alpha = 1f
                val current = act.str(j, "source")
                if (seq == opened) {
                    bookQuota.source = current
                    loadQuota()
                }
                val error = act.str(j, "error")
                if (error != null) {
                    sourceNote.text = "無法確認找書來源，$error"
                    sourceRow.addView(act.button("重新讀取", false) { source() })
                    return@run
                }
                sourceNote.visibility = View.GONE
                if (current != null) {
                    val ready = j.optBoolean("zlib_ready")
                    sourceRow.addView(text("下次搜尋", 12f, col(R.color.muted)).apply { setPadding(0, 0, dp(4), 0) })
                    fun choice(key: String, name: String) {
                        val picked = current == key
                        val unavailable = key == "zlib" && !ready
                        val label = (if (picked) "✓ " else "") + name + (if (unavailable) "\n還不能用" else "")
                        sourceRow.addView(act.chip(label, picked) { source(key) }.apply {
                            isEnabled = !picked && !unavailable
                            if (unavailable) {
                                alpha = 0.6f
                                contentDescription = "Z-Library 還不能用"
                            }
                            setPadding(dp(6), 0, dp(6), 0)
                            maxLines = 2
                        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, if (key == "zlib") 1.5f else 1f))
                    }
                    choice("zlib", "Z-Library")
                    choice("anna", "Anna")
                }
            }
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
            val rowSource = bookQuota.source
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
            // 和 postDelayed 用同一個時鐘，深度睡眠期間沒查進度，不算斷線。
            fun track(task: String, lastOk: Long = SystemClock.uptimeMillis()): Unit = later(2000) {
                if (dlg !== d || !d.isShowing || !act.signedIn) return@later
                run(d, { NativeNook.annaProgress(task, SystemClock.uptimeMillis() - lastOk) }) { j ->
                    when {
                        // shortcut: 等 1.5 秒讓書架重拿回來再找這本給「打開」；書架很慢時只寫已在書庫，要的話改成書架拿到時通知
                        j.optBoolean("have") -> { act.loadShelf(quiet = true); later(1500) { if (dlg === d) have(j.optLong("doc")) }; if (bookQuota.shouldRefresh(rowSource)) loadQuota() }
                        j.has("failed") -> { failed(j.optString("failed"), j.optBoolean("retry")); if (bookQuota.shouldRefresh(rowSource)) loadQuota() }
                        j.has("error") -> failed(j.optString("error"), true)
                        j.optInt("pct", -1) < 0 -> track(task, lastOk)
                        else -> {
                            act.str(j, "line")?.let { meta.text = it; meta.setTextColor(col(R.color.muted)) }
                            bar.progress = j.optInt("pct")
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
            bookQuota.source = l.optJSONObject(0)?.optJSONObject("raw")?.optString("source")
            loadQuota()
            status.visibility = View.GONE
            for (i in 0 until l.length()) rows.addView(row(l.getJSONObject(i)), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }

        fun poll(job: String, s: Int, t0: Long): Unit = later(3000) {
            if (s != seq) return@later
            val secs = (System.currentTimeMillis() - t0) / 1000
            run(d, { NativeNook.annaPoll(job, secs) }) { j ->
                if (s != seq) return@run
                when {
                    j.has("results") -> { results(j); source() }
                    j.has("note") -> { say(j.getString("note"), true); source() }
                    else -> { act.str(j, "wait")?.let { say(it, false) }; poll(job, s, t0) }
                }
            }
        }

        fun search() {
            val text = q.text.toString().trim()
            if (text.isEmpty() || saving) return
            val s = ++seq
            bookQuota.search()
            quota.visibility = View.GONE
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
        go = act.button("搜尋", true) { search() }
        q.setOnEditorActionListener { _, _, _ -> search(); true }

        box.addView(sourceRow)
        box.addView(sourceNote)
        box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(q, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(go)
        })
        listOf(quota, status, rows).forEach { box.addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }
        d.show()
        source()
        // 只給模擬器測（同 nook_api）：帶 anna=<書名> 開 App 就搜
        if (act.applicationInfo.flags and android.content.pm.ApplicationInfo.FLAG_DEBUGGABLE != 0) act.intent?.getStringExtra("anna")?.let { q.setText(it); search() }
    }
}

/** 同來源的另一本書也會扣額。搜尋中不顯示上一輪額度，較早的查詢不能覆蓋新值。 */
internal class BookQuota {
    var source: String? = null
    private var quotaSeq = 0

    fun search() {
        source = null
        quotaSeq++
    }

    fun request() = ++quotaSeq
    fun current(request: Int) = request == quotaSeq
    fun matches(from: String) = source == null || source == from
    fun shouldRefresh(imported: String?) = imported != null && imported == source
}
