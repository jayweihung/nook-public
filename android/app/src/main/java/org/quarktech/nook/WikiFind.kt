package org.quarktech.nook

import android.text.Editable
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.webkit.WebView
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.TextView

/**
 * 在這頁找字：頁面上方固定一條，全部標出來、寫第幾處，↑↓ 跳。找和標都交給系統的網頁元件（頁面不開 JavaScript）。
 * 從搜尋結果點進來的頁自動找剛才搜的字，頁裡沒有就不出現。
 */
internal class WikiFind(private val act: NookActivity) {
    var shown = false
        private set
    private var seed: String? = null
    private var web: WebView? = null
    /** 自動帶的字、還沒看到結果：一處都沒有就當沒找過 */
    private var auto = false
    private var focus = false

    private val count: TextView by lazy { act.text("", 14f, act.col(R.color.muted)).apply { gravity = Gravity.CENTER; minWidth = act.dp(56); maxLines = 1 } }
    private val box: EditText by lazy {
        EditText(act).apply {
            hint = "在這頁找"; isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(act.col(R.color.fg)); setHintTextColor(act.col(R.color.muted))
            // 鍵盤的搜尋鍵＝下一處，鍵盤收起來才看得到
            setOnEditorActionListener { _, a, _ -> (a == EditorInfo.IME_ACTION_SEARCH).also { if (it) { hideKeys(); step(true) } } }
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) { if (shown && !auto) run() }
            })
        }
    }

    /** 頁首那顆「找字」；已經開著就把游標放回去 */
    fun open(w: WebView?) {
        web = w ?: return
        shown = true; auto = false; focus = true
        act.render()
        if (box.text.isNotEmpty()) { box.selectAll(); run() }
    }

    /** 換頁：先收起來。q 是從搜尋結果來的那個字，頁面載好再找 */
    fun turn(q: String? = null) { seed = q; if (shown) quit() }

    /** 開著的是搜尋帶過來的那個字，他沒改過 */
    fun auto(q: String) = box.text.toString() == q

    fun close() { quit(); act.render() }

    fun reset() { turn(); box.setText("") }

    private fun quit() { hideKeys(); shown = false; auto = false; web?.clearMatches(); web = null }

    /** 頁面載好了（也包括換字級、版面重載） */
    fun loaded(w: WebView) {
        val q = seed.also { seed = null }
        if (shown) { web = w; run() } else if (q != null) { web = w; auto = true; box.setText(q); run() }
    }

    private fun run() {
        val w = web ?: return
        val q = box.text.toString().trim()
        if (q.isEmpty()) { w.clearMatches(); count.text = ""; return }
        w.setFindListener { at, n, done ->
            if (!done || web !== w) return@setFindListener
            count.text = if (n == 0) "找不到" else "${at + 1}／$n"
            count.contentDescription = if (n == 0) "這頁找不到" else "第 ${at + 1} 處，共 $n 處"
            if (auto) { auto = false; if (n == 0) quit() else { shown = true; act.render() } }
        }
        w.findAllAsync(q)
    }

    private fun step(next: Boolean) { act.wikiMoved(); web?.findNext(next) }

    private fun hideKeys() { if (box.hasFocus()) { act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(box.windowToken, 0); box.clearFocus() } }

    /** 找字開著就在頁面上方加一條，頁面自己捲、這條不動 */
    fun over(page: View): View {
        if (!shown) return page
        val typing = focus || box.hasFocus() // 整頁重畫（分類樹到了）時別把正在打的字打斷
        focus = false
        listOf(box, count).forEach { (it.parent as? ViewGroup)?.removeView(it) }
        box.background = null; box.textSize = 16f; box.setPadding(act.dp(16), 0, 0, 0)
        val bar = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(act.col(R.color.panel))
            addView(box, LinearLayout.LayoutParams(0, act.dp(52), 1f))
            addView(count)
            addView(act.iconButton(R.drawable.ic_chevron_up, "上一處") { hideKeys(); step(false) })
            addView(act.iconButton(R.drawable.ic_chevron_down, "下一處") { hideKeys(); step(true) })
            addView(act.iconButton(R.drawable.ic_x, "收起找字", size = 18) { close() })
        }
        if (typing) box.post { if (box.isAttachedToWindow && box.requestFocus()) act.getSystemService(InputMethodManager::class.java).showSoftInput(box, 0) }
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(page, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
    }
}
