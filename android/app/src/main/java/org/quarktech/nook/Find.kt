package org.quarktech.nook

import android.app.Dialog
import android.graphics.drawable.ColorDrawable
import android.text.Editable
import android.text.TextUtils
import android.text.TextWatcher
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.Window
import android.view.WindowManager
import android.view.inputmethod.EditorInfo
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject

/** 搜尋／跳到（同桌面 ⌘K，參考 Obsidian 快速切換）：浮動選單最上面那顆打開，打幾個字找書、Wiki 頁、影音、各頁。
 *  比對、排序在 nook-jni find.rs（nook_core::find，跟桌面同一套），這裡只畫列、點了開 */
internal class Find(private val act: NookActivity) {
    private var dlg: Dialog? = null
    private var rows = JSONArray()
    private fun dp(n: Int) = act.dp(n)

    private val box by lazy {
        EditText(act).apply {
            hint = "找書、Wiki 頁、影音或頁面"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_GO or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(act.col(R.color.fg)); setHintTextColor(act.col(R.color.muted))
            setOnEditorActionListener { _, _, _ -> pick(0); true } // 鍵盤的「前往」開第一項（同桌面 Enter）
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) { refresh(); list.setSelection(0) }
            })
        }
    }

    private val adapter = object : BaseAdapter() {
        override fun getCount() = rows.length()
        override fun getItem(i: Int): JSONObject = rows.getJSONObject(i)
        override fun getItemId(i: Int) = i.toLong()

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val r = getItem(i)
            val v = old as? LinearLayout ?: LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(52)
                setPadding(dp(16), 0, dp(16), 0)
                addView(act.icon(R.drawable.ic_search, act.col(R.color.muted)), LinearLayout.LayoutParams(dp(20), dp(20)).apply { rightMargin = dp(14) })
                addView(act.text("", 16f, act.col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(8), 0, dp(8)) },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.text("", 13f, act.col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; maxWidth = dp(140); setPadding(dp(12), 0, 0, 0) })
            }
            (v.getChildAt(0) as ImageView).setImageResource(when (r.optString("kind")) {
                "page" -> NookActivity.NAV.getOrElse(r.optInt("key")) { R.drawable.ic_house }
                "book" -> R.drawable.ic_library_big
                "wiki" -> R.drawable.ic_book_open_text
                "media" -> R.drawable.ic_headphones
                else -> R.drawable.ic_search
            })
            (v.getChildAt(1) as TextView).text = r.optString("title")
            (v.getChildAt(2) as TextView).text = r.optString("note")
            return v
        }
    }

    private val list by lazy {
        ListView(act).apply {
            divider = null; clipToPadding = false
            setPadding(0, 0, 0, dp(16))
            adapter = this@Find.adapter
            setOnItemClickListener { _, _, i, _ -> pick(i) }
        }
    }

    fun open() {
        if (dlg?.isShowing == true) return
        box.setText("")
        val page = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            setBackgroundColor(act.col(R.color.bg))
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(4), dp(8), dp(16), dp(8))
                addView(act.iconButton(R.drawable.ic_chevron_left, "關閉") { dlg?.dismiss() })
                addView(act.searchField(box), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
            addView(list, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        val d = Dialog(act).apply {
            requestWindowFeature(Window.FEATURE_NO_TITLE)
            setContentView(page)
            window?.setBackgroundDrawable(ColorDrawable(act.col(R.color.bg)))
            window?.setLayout(MATCH_PARENT, MATCH_PARENT)
            window?.setSoftInputMode(WindowManager.LayoutParams.SOFT_INPUT_STATE_VISIBLE or WindowManager.LayoutParams.SOFT_INPUT_ADJUST_RESIZE)
            setOnDismissListener { if (dlg === this) dlg = null }
        }
        dlg = d
        refresh()
        d.show(); box.requestFocus()
        // Wiki 頁、影音還沒拿的先拿，到了 NookActivity 叫 refresh 重排（書架登入時就拿了）
        act.findWant()
    }

    /** 照打的字重排；資料到了（Wiki 樹、影音清單）也叫這個。沒開著就不做 */
    fun refresh() {
        if (dlg?.isShowing != true) return
        rows = JSONObject(NativeNook.find(box.text.toString(), act.findExtra().toString())).optJSONArray("rows") ?: JSONArray()
        adapter.notifyDataSetChanged()
    }

    fun close() { dlg?.dismiss(); dlg = null }

    private fun pick(i: Int) {
        val r = rows.optJSONObject(i) ?: return
        close()
        when (r.optString("kind")) {
            "page" -> act.tapTab(r.optInt("key"))
            "book" -> act.openBookTab(r.getJSONObject("book"))
            "wiki" -> act.openWikiTab(r.optString("key"))
            "media" -> act.openVideo(r.optString("key"), r.optString("title"))
            "search" -> act.wikiSearchTab(r.optString("key"))
        }
    }
}
