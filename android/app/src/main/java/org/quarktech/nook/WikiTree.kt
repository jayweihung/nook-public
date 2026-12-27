package org.quarktech.nook

import android.graphics.Typeface
import android.text.TextUtils
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.BaseAdapter
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject

/** Wiki 的分類樹（同桌面左欄的「探索」）。樹、排法、哪些資料夾展開都在 nook-jni 的 wiki.rs，這裡只畫看得到的列 */
internal class WikiTree(private val act: NookActivity) {
    /** 還沒拿到是 null */
    private var rows: JSONArray? = null
    private var here = ""
    /** 已經捲到過的那頁：換一頁才捲一次，自己捲開不拉回來（同桌面） */
    private var seen = ""
    private var loading = false
    /** 登出一次加一：上一個帳號送出的回來就丟掉 */
    private var epoch = 0
    var note: String? = null
        private set
    /** rows 是上次存的，新的還沒到（或沒拿成） */
    var old = false
        private set

    private fun dp(n: Int) = act.dp(n)
    private fun rows(toggle: String) { rows = JSONObject(NativeNook.wikiTreeRows(toggle)).optJSONArray("rows") }

    /** 先放上次存的，再拿整站的樹（拿過就不做）；done 的參數是樹到了要重畫的那頁，沒有是 null */
    fun load(again: Boolean = false, done: (JSONObject?) -> Unit) {
        if ((loading && !again) || (rows != null && !old)) return
        loading = true; note = "載入分類中…"; act.wait("tree")
        val e = epoch
        last(done)
        act.load.execute {
            val j = JSONObject(NativeNook.wikiTree())
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || e != epoch || (rows != null && !old)) return@post // 再試的那次先到了
                loading = false; note = null
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("error")) note = "拿不到分類：" + j.optString("error") + (if (old) "，先看上次的內容" else "") else { old = false; rows(""); adapter.notifyDataSetChanged() } // 浮出的樹開著也要補上
                done(j.optJSONObject("page"))
            }
        }
    }

    /** 只放上次存的，不連網：頁還沒到，左欄先有東西 */
    private fun last(done: (JSONObject?) -> Unit) {
        if (rows != null) return
        val e = epoch
        act.load.execute {
            val j = JSONObject(NativeNook.last("wiki", null, 0f))
            act.ui.post {
                if (act.isDestroyed || !act.signedIn || e != epoch || rows != null || j.has("error")) return@post
                old = true; rows(""); adapter.notifyDataSetChanged()
                done(j.optJSONObject("page"))
            }
        }
    }

    fun reset() { epoch++; rows = null; old = false; loading = false; note = null; here = ""; seen = "" }

    /** now 是開著的那頁（標出來，它的資料夾已經展開） */
    fun view(now: String, top: View): View {
        here = now
        head.removeAllViews(); head.addView(top)
        if (rows != null) rows("")
        adapter.notifyDataSetChanged()
        (list.parent as? ViewGroup)?.removeView(list)
        list.post { follow() }
        // 畫面會把底部的系統列加在最外層的內距上，外面包一層
        return LinearLayout(act).apply { addView(list, LinearLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)) }
    }

    /** 從搜尋、連結開的頁，那一列可能在好幾畫面下面：捲到看得到的地方；本來就看得到就不動 */
    private fun follow() {
        if (here == seen || list.height == 0) return
        val i = (0 until adapter.count).firstOrNull { adapter.getItem(it).getString("slug") == here } ?: return // 樹還沒到，到了會再畫一次
        seen = here
        val at = i + list.headerViewsCount
        val v = list.getChildAt(at - list.firstVisiblePosition)
        if (v == null || v.top < 0 || v.bottom > list.height) list.setSelectionFromTop(at, list.height / 3)
    }

    private val adapter = object : BaseAdapter() {
        override fun getCount() = rows?.length() ?: 0
        override fun getItem(i: Int): JSONObject = rows!!.getJSONObject(i)
        override fun getItemId(i: Int) = i.toLong()
        override fun isEnabled(i: Int) = false // 整列自己接點擊，箭頭才分得開

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val r = getItem(i)
            val v = old as? LinearLayout ?: LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
                background = act.ripple(0)
                addView(act.icon(R.drawable.ic_chevron_right, act.col(R.color.muted)).apply { setPadding(dp(11), dp(15), dp(11), dp(15)) }, LinearLayout.LayoutParams(dp(40), dp(48)))
                addView(act.text("", 16f, act.col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(8), 0, dp(8)) },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            }
            val arrow = v.getChildAt(0); val title = v.getChildAt(1) as TextView
            val slug = r.getString("slug"); val folder = r.getBoolean("folder"); val open = r.getBoolean("open")
            // 太深就不再往右縮，字才放得下
            v.setPadding(dp(8 + 16 * r.getInt("depth").coerceAtMost(6)), 0, dp(16), 0)
            val toggle = View.OnClickListener { rows(slug); notifyDataSetChanged() }
            arrow.visibility = if (folder) View.VISIBLE else View.INVISIBLE; arrow.rotation = if (open) 90f else 0f
            arrow.contentDescription = if (folder) (if (open) "收起 " else "展開 ") + r.getString("title") else null
            arrow.setOnClickListener(if (folder) toggle else null); arrow.isClickable = folder
            title.text = r.getString("title")
            val on = slug == here
            title.setTextColor(act.col(if (on) R.color.accent else R.color.fg))
            title.typeface = if (on) SEMI else Typeface.DEFAULT
            // 有頁就開；沒有自己那頁的資料夾只收合、展開（同桌面）
            v.setOnClickListener(if (r.getBoolean("page")) View.OnClickListener { act.openWiki(slug, true) } else toggle)
            return v
        }
    }

    private val head by lazy { LinearLayout(act).apply { orientation = LinearLayout.VERTICAL } }
    private val list by lazy {
        ListView(act).apply {
            divider = null; itemsCanFocus = true; clipToPadding = false
            descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS // 頁首的搜尋框要拿得到焦點
            setPadding(0, 0, 0, dp(16))
            addHeaderView(head, null, false)
            adapter = this@WikiTree.adapter
        }
    }
}
