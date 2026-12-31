package org.quarktech.nook

import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject

/**
 * 談好的草稿那張卡（#1303，同電腦版 natasha/handoff.rs）：在對話最下面，他按「要做」才開任務。
 * 寫什麼字、能不能按、按的是哪一版都在 nook_core::handoff，這裡照著畫。全部在主執行緒叫。
 */
internal class DraftCard(
    private val act: NookActivity,
    private val pictures: Pictures,
    /** 現在是哪一串；一般那串是空字串 */
    private val topic: () -> String,
    /** 她沒在寫、沒在念，可以換對話 */
    private val free: () -> Boolean,
    /** 重畫；帶著新的對話就先換上 */
    private val fill: (JSONArray?) -> Unit,
) {
    private var got = JSONObject()
    private val view get() = got.optJSONObject("view")
    /** 正在看全文 */
    val reading get() = view?.optJSONArray("reading") != null

    private fun col(id: Int) = act.col(id)
    private fun dp(v: Int) = act.dp(v)
    private fun small(s: String) = act.text(s, 12f, col(R.color.muted))

    /** 照現在這一串的重讀，等開任務、等結果的排下一次去問 */
    fun load() {
        got = JSONObject(NativeNook.natashaCard(topic(), "", ""))
        act.ui.removeCallbacks(poll)
        if (!got.isNull("again")) act.ui.postDelayed(poll, got.getLong("again"))
    }

    fun back() = act("back", "")

    private fun act(op: String, id: String) {
        val go = JSONObject(NativeNook.natashaCard(topic(), op, id)).optBoolean("go")
        fill(null)
        if (go) act.load.execute {
            val j = JSONObject(NativeNook.natashaCardSend())
            act.ui.post { if (!act.isDestroyed && !out(j)) fill(null) }
        }
    }

    private fun out(j: JSONObject) = j.optBoolean("login").also { if (it) act.signOut("登入過期了，請重新登入") }

    private val poll: Runnable = object : Runnable {
        override fun run() {
            if (!act.shown || !free()) { act.ui.postDelayed(this, 2000); return }
            val t = topic()
            act.load.execute {
                val j = JSONObject(NativeNook.natashaCardPoll(t))
                act.ui.post {
                    if (act.isDestroyed || out(j) || t != topic()) return@post
                    val lines = j.optJSONArray("lines")?.takeIf { free() }
                    val was = got.toString()
                    load()
                    if (lines != null || got.toString() != was) fill(lines)
                }
            }
        }
    }

    /** 她整理的那份的原文，蓋掉對話。不排版：排版後看不見的字，接的格一樣讀得到 */
    fun read(c: LinearLayout) {
        val r = view?.optJSONArray("reading") ?: return
        c.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(act.iconButton(R.drawable.ic_chevron_left, "回草稿", col(R.color.fg)) { back() })
            addView(LinearLayout(act).apply {
                orientation = LinearLayout.VERTICAL
                addView(act.text(r.getString(0), 15f, col(R.color.fg), true)); addView(small(r.getString(1)))
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        c.addView(act.text(r.getString(2), 15f, col(R.color.fg)).apply { setTextIsSelectable(true); setPadding(dp(8), dp(8), dp(8), dp(24)) })
    }

    fun draw(c: LinearLayout) {
        val v = view ?: return
        val box = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(12), dp(16), dp(12))
        }
        fun add(x: View, top: Int = 8) = box.addView(x, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) })
        c.addView(box, LinearLayout.LayoutParams(if (act.wide) dp(560) else MATCH_PARENT, WRAP_CONTENT).apply { setMargins(0, dp(8), 0, dp(8)) })
        act.str(v, "folded")?.let { return add(act.text(it, 14f, col(R.color.fg)), 0) }
        add(act.text(v.getString("title"), 16f, col(R.color.fg), true).apply { setTextIsSelectable(true) }, 0)
        v.getJSONArray("fields").each<JSONArray> { f ->
            add(LinearLayout(act).apply {
                addView(small(f.getString(0)).apply { setPadding(0, dp(2), 0, 0) }, LinearLayout.LayoutParams(dp(64), WRAP_CONTENT))
                addView(act.text(f.getString(1), 14f, col(R.color.fg)).apply { setTextIsSelectable(true) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
        }
        add(to(v.getJSONObject("to")))
        if (v.getJSONArray("rows").length() > 0 || !v.isNull("more")) add(small("附上什麼"), 12)
        v.getJSONArray("rows").each<JSONObject> { add(row(it), 0) }
        act.str(v, "more")?.let { box.addView(act.button(it, false) { act("more", "") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)) }
        act.str(v, "kept")?.let { add(small(it)) }
        act.str(v, "why")?.let { add(act.text(it, 13f, col(R.color.warn))) }
        val seen = v.getString("seen")
        add(LinearLayout(act).apply {
            gravity = Gravity.END or Gravity.CENTER_VERTICAL
            act.str(v, "beside")?.let { addView(small(it).apply { setPadding(0, 0, dp(8), 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) }
            addView(act.button(got.getString("no"), false) { act("no", seen) })
            addView(act.button(got.getString("do"), true) { act("make", seen) }.apply { if (!v.getBoolean("can")) { isEnabled = false; alpha = .4f } }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) })
        })
    }

    /** 派給誰、為什麼是它；要換才按「換人」，名單列在下面，按一格就換 */
    private fun to(t: JSONObject) = LinearLayout(act).apply {
        addView(small("派給").apply { setPadding(0, dp(2), 0, 0) }, LinearLayout.LayoutParams(dp(64), WRAP_CONTENT))
        addView(LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(act.text(t.getString("name"), 14f, col(R.color.fg)))
            act.str(t, "why")?.let { addView(small(it)) }
            t.getJSONArray("list").each<JSONObject> { c ->
                addView(LinearLayout(act).apply {
                    orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
                    setPadding(0, dp(6), dp(8), dp(6)); background = act.ripple(8)
                    addView(act.text(c.getString("name"), 14f, col(R.color.accent)))
                    c.getString("what").takeIf { it.isNotBlank() }?.let { addView(small(it)) }
                    setOnClickListener { act("give", c.getString("at")) }
                }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            }
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        act.str(t, "act")?.let { addView(act.button(it, false) { act("to", "") }) }
    }

    /** 附上的一樣；圖在自己那列上面看得到整張，她整理的那份按名字看全文 */
    private fun row(r: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        val on = r.getBoolean("on"); val doc = r.getString("kind") == "doc"
        if (!r.isNull("image")) pictures.views(JSONArray().put(r.getLong("image")))?.let {
            addView(it.apply { alpha = if (on) 1f else .6f; (layoutParams as LinearLayout.LayoutParams).gravity = Gravity.START })
        }
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(52)
            val icon = when (r.getString("kind")) { "doc" -> R.drawable.ic_notebook_pen; "media" -> R.drawable.ic_play_fill; "chip" -> R.drawable.ic_cpu; "lesson" -> R.drawable.ic_graduation_cap; "image" -> R.drawable.ic_image; else -> R.drawable.ic_book_open_text }
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; alpha = if (on) 1f else .5f
                addView(act.icon(icon, col(R.color.muted), 18))
                addView(LinearLayout(act).apply {
                    orientation = LinearLayout.VERTICAL; setPadding(dp(12), dp(6), dp(8), dp(6))
                    addView(act.text(r.getString("title"), 14f, col(R.color.fg)))
                    addView(act.text(r.getString("note"), 12f, col(if (doc) R.color.accent else R.color.muted)))
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (doc) { background = act.ripple(8); setOnClickListener { act("read", "") } }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button(r.getString("act"), false) { act("flip", r.getString("id")) }.apply { contentDescription = r.getString("act") + "：" + r.getString("title") })
        })
    }

    private inline fun <reified T> JSONArray.each(f: (T) -> Unit) { for (i in 0 until length()) f(get(i) as T) }
}
