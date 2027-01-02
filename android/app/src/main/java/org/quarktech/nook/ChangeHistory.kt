package org.quarktech.nook

import android.app.AlertDialog
import android.text.Editable
import android.text.TextWatcher
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray

/** 只保留這次使用的完整清單位置，搜尋字和結果都不存。 */
internal class HistoryPosition(var first: Int = 0, var top: Int = 0)

internal data class HistoryVersion(val name: String, val date: String, val items: List<String>)

// 與電腦版 search_history 相同，版號或日期命中才整版列出。
internal fun List<HistoryVersion>.matchingChanges(query: String): List<HistoryVersion> {
    val q = query.trim().lowercase()
    if (q.isEmpty()) return this
    return mapNotNull { v ->
        if (q in v.name || q in v.date) v
        else v.items.filter { q in it.lowercase() }.takeIf { it.isNotEmpty() }?.let { v.copy(items = it) }
    }
}

internal fun NookActivity.showHistory(versions: JSONArray, position: HistoryPosition) {
    val all = List(versions.length()) { i ->
        val v = versions.getJSONObject(i)
        val items = v.getJSONArray("items")
        HistoryVersion(v.getString("name"), v.getString("date"), List(items.length()) { items.getString(it) })
    }
    val search = EditText(this).apply {
        hint = "搜尋版號、日期或內容"
        isSingleLine = true
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
    }
    val count = text("", 13f, col(R.color.muted)).apply {
        setPadding(0, dp(8), 0, dp(4))
        accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
    }
    // 依標題和內文回收文字列，不在開啟時建出全部幾百個 View。
    data class Row(val title: Boolean, val label: String)
    val rows = ArrayList<Row>()
    val cells = object : BaseAdapter() {
        override fun getCount() = rows.size
        override fun getItem(i: Int) = rows[i]
        override fun getItemId(i: Int) = i.toLong()
        override fun getViewTypeCount() = 2
        override fun getItemViewType(i: Int) = if (rows[i].title) 0 else 1
        override fun isEnabled(i: Int) = false
        override fun areAllItemsEnabled() = false
        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val row = rows[i]
            val cell = old as? TextView ?: if (row.title) {
                text("", 13f, col(R.color.muted), true).apply { isAccessibilityHeading = true }
            } else {
                text("", 15f, col(R.color.fg)).apply { setLineSpacing(0f, 1.2f) }
            }
            cell.setPadding(0, dp(if (row.title && i > 0) 16 else 4), 0, dp(4))
            cell.text = row.label
            return cell
        }
    }
    var filtering = false
    val list = object : ListView(this) {
        // 每列都不能點，接鍵盤時系統找不到能選的列，就不肯回到指定的位置；當成用手指的就照做
        override fun isInTouchMode() = true
        // 同一個原因方向鍵也不會動，自己捲；到底了才交還
        override fun onKeyDown(code: Int, e: KeyEvent): Boolean {
            val by = when (code) {
                KeyEvent.KEYCODE_DPAD_DOWN -> dp(64)
                KeyEvent.KEYCODE_DPAD_UP -> -dp(64)
                KeyEvent.KEYCODE_PAGE_DOWN, KeyEvent.KEYCODE_SPACE -> height * 9 / 10
                KeyEvent.KEYCODE_PAGE_UP -> -height * 9 / 10
                else -> 0
            }
            if (by == 0 || !canScrollList(by)) return super.onKeyDown(code, e)
            scrollListBy(by)
            return true
        }
    }.apply {
        divider = null
        adapter = cells
        setOnScrollChangeListener { _, _, _, _, _ ->
            if (!filtering && childCount > 0) {
                position.first = firstVisiblePosition
                position.top = getChildAt(0).top - paddingTop
            }
        }
    }
    fun update(query: String) {
        filtering = query.isNotBlank()
        val shown = all.matchingChanges(query)
        rows.clear()
        for (v in shown) {
            rows.add(Row(true, v.name + "・" + v.date))
            v.items.forEach { rows.add(Row(false, "•  $it")) }
        }
        count.text = when {
            shown.isEmpty() -> "沒有符合的改動"
            filtering -> "找到 ${shown.size} 版"
            else -> "共 ${shown.size} 版"
        }
        cells.notifyDataSetChanged()
        if (filtering) list.setSelection(0) else list.setSelectionFromTop(position.first, position.top)
    }
    search.addTextChangedListener(object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun afterTextChanged(e: Editable?) = update(e.toString())
    })
    update("")
    val panel = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(20), dp(8), dp(20), 0)
        // 一開先停在這，鍵盤才不會自己跳出來；離開後 Tab 就不再經過
        isFocusableInTouchMode = true
        setOnFocusChangeListener { v, on -> if (!on) v.isFocusable = false }
        addView(searchField(search), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        addView(count)
        addView(list, LinearLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }
    AlertDialog.Builder(this).setTitle("改動紀錄").setView(panel).setPositiveButton("知道了", null).show()
}
