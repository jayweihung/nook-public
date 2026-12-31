package org.quarktech.nook

import android.app.Activity
import android.app.AlertDialog
import android.content.ActivityNotFoundException
import android.content.Intent
import android.net.Uri
import android.provider.OpenableColumns
import android.text.InputFilter
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ProgressBar
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 館藏的「上傳」（#1494，同桌面 upload.rs）：系統的選檔畫面選一個檔，看過書名和誰讀得到，按了「上傳」才開檔、才讀。
 * 規則、進度、每一句話都在 nook_core::upload；一次一本，對話框關掉也繼續傳，再按「上傳」看得到。
 */
internal class Upload(private val act: NookActivity) {
    private val work = Executors.newSingleThreadExecutor { Thread(it, "nook-upload") }
    private var dlg: AlertDialog? = null
    private var draw: (JSONObject) -> Unit = {}
    /** 選到的檔；「重送」再開一次同一個 */
    private var from: Uri? = null
    private var watching = false
    private var last = ""

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)

    /** 登出、關掉畫面：對話框收掉（Rust 那邊登出時自己停） */
    fun close() { dlg?.dismiss() }

    /** 有一本在傳、或傳完還沒看就打開它，沒有就選檔 */
    fun open() {
        val j = look()
        if (j.optString("state") == "none") pick() else show(j)
    }

    private fun look() = JSONObject(NativeNook.uploadLook())

    /** 系統的選檔畫面：不用權限，只拿得到選的那一個 */
    private fun pick() {
        val i = Intent(Intent.ACTION_OPEN_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("*/*")
            .putExtra(Intent.EXTRA_MIME_TYPES, arrayOf("application/pdf", "application/epub+zip"))
        try {
            @Suppress("DEPRECATION") act.startActivityForResult(i, REQ_PICK)
        } catch (e: ActivityNotFoundException) { act.toast("這支手機沒有可以選檔的地方") }
    }

    /** 選檔回來：只問檔名和大小 */
    fun back(code: Int, data: Intent?) {
        // 只收別的 App 給的：file:// 可以指到自己的私人檔
        val u = data?.data?.takeIf { code == Activity.RESULT_OK && it.scheme == "content" } ?: return
        work.execute {
            var name = ""; var size: Long? = null
            val j = runCatching {
                act.contentResolver.query(u, arrayOf(OpenableColumns.DISPLAY_NAME, OpenableColumns.SIZE), null, null, null)?.use { c ->
                    if (c.moveToFirst()) { name = c.getString(0) ?: ""; if (!c.isNull(1)) size = c.getLong(1) }
                }
                // 有的雲端硬碟不說多大：說清楚，別當成空的檔
                size?.let { JSONObject(NativeNook.uploadPick(name, it)) }
                    ?: JSONObject().put("error", "看不出這個檔多大。先把它存到手機裡，再選那一個")
            }.getOrElse { JSONObject().put("error", "看不到這個檔：${it.message}") }
            act.ui.post {
                if (act.isDestroyed || !act.signedIn) return@post
                // 上一本還在傳：打開的是那一本，不換檔
                if (j.optString("state") != "going") from = u
                show(j)
            }
        }
    }

    /** 按了「上傳」「重送」：這時才開檔 */
    private fun start(name: String) {
        val u = from
        work.execute {
            val j = runCatching {
                // 畫面被系統收掉重開過，就不記得是哪個檔了
                if (u == null) throw java.io.IOException("要再選一次")
                val fd = act.contentResolver.openFileDescriptor(u, "r")?.detachFd() ?: throw java.io.IOException("開不了")
                JSONObject(NativeNook.uploadStart(name, fd))
            }.getOrElse { look().put("state", "failed").put("note", "打不開這個檔，再選一次").put("again", false).put("relink", false) }
            act.ui.post { if (!act.isDestroyed && act.signedIn) { draw(j); watch() } }
        }
    }

    /** 每 0.3 秒看一次，傳完或停了就不看；對話框關著也看，傳好了講一聲、重拿書架 */
    private fun watch() {
        if (watching) return
        watching = true
        act.ui.postDelayed(object : Runnable {
            override fun run() {
                watching = false
                if (act.isDestroyed || !act.signedIn) return
                val j = look()
                if (j.optBoolean("login")) { close(); return act.signOut("登入過期了，請重新登入") }
                if (j.toString() != last) draw(j)
                last = j.toString()
                when (j.optString("state")) {
                    "going" -> { watching = true; act.ui.postDelayed(this, 300) }
                    "done" -> { act.loadShelf(quiet = true); if (dlg == null) act.toast("《${j.optString("name")}》傳好了，在書架上") }
                    "failed" -> if (dlg == null) act.toast("《${j.optString("name")}》沒傳上去，按「上傳」看原因")
                }
            }
        }, 300)
    }

    private fun show(first: JSONObject) {
        // 先換掉再收：收的那個不算他關的，剛選好的檔才不會跟著丟掉
        dlg.also { dlg = null }?.dismiss()
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(24), dp(8), dp(24), dp(16)) }
        val name = EditText(act).apply {
            setText(first.optString("name")); textSize = 16f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            hint = "書名"; contentDescription = "書名"; isSingleLine = true; filters = arrayOf(InputFilter.LengthFilter(200))
        }
        val d = AlertDialog.Builder(act).setTitle("上傳到書庫").setView(box).create()
        d.setOnDismissListener {
            if (dlg !== d) return@setOnDismissListener
            dlg = null; draw = {}
            // 還在傳的留著；其他的關掉就不要了
            if (look().optString("state") != "going") { NativeNook.uploadStop(false); from = null }
        }
        fun line(s: String, c: Int) = box.addView(act.text(s, 14f, col(c)).apply { setPadding(0, dp(8), 0, 0); setTextIsSelectable(true) })
        fun row(vararg v: View) = box.addView(LinearLayout(act).apply {
            gravity = Gravity.END; setPadding(0, dp(16), 0, 0)
            v.forEach { addView(it, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) }) }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        fun other() = act.button("選別的檔", false) { pick() }
        draw = { j ->
            val typing = name.parent != null && name.hasFocus()
            box.removeAllViews()
            val state = j.optString("state")
            val note = act.str(j, "note")
            if (j.has("error")) { line(j.optString("error"), R.color.warn); row(other()) }
            else {
                if (state == "ready" || state == "failed") { box.addView(name, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)); if (typing) name.requestFocus() }
                else box.addView(act.text(j.optString("name"), 16f, col(R.color.fg)))
                line(j.optString("line"), R.color.muted)
                when (state) {
                    "ready" -> {
                        line(j.optString("who"), R.color.muted)
                        note?.let { line(it, R.color.warn) }
                        row(other(), act.button("上傳", true) { start(name.text.toString()) })
                    }
                    "going" -> {
                        val p = j.optInt("pct")
                        box.addView(ProgressBar(act, null, android.R.attr.progressBarStyleHorizontal).apply { max = 100; progress = p }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) })
                        line(if (p == 100) "都送出去了，等書庫收好" else "上傳中 $p%。可以關掉這個視窗，Nook 要留在畫面上", R.color.muted)
                        if (p < 100) row(act.button("取消上傳", false) { draw(JSONObject(NativeNook.uploadStop(true))) })
                    }
                    "done" -> {
                        line(note ?: "傳好了，在書架上", R.color.accent)
                        val b = JSONObject().put("id", j.optLong("doc")).put("title", j.optString("name")).put("kind", j.optString("kind"))
                        row(other(), act.button("打開", true) { close(); act.openBook(act.shelfBook(b.optLong("id")) ?: b) })
                    }
                    else -> {
                        note?.let { line(it, R.color.warn) }
                        val go = when {
                            j.optBoolean("relink") -> act.button("重新連結", true) { close(); act.signIn() }
                            j.optBoolean("again") -> act.button("重送", true) { start(name.text.toString()) }
                            else -> null
                        }
                        row(*listOfNotNull(other(), go).toTypedArray())
                    }
                }
            }
        }
        dlg = d
        draw(first); last = first.toString()
        d.show()
        if (first.optString("state") == "going") watch()
    }

    companion object { const val REQ_PICK = 47 }
}
