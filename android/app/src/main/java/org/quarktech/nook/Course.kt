package org.quarktech.nook

import android.graphics.Typeface
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import org.json.JSONArray
import org.json.JSONObject

/**
 * 全圖的樣子（#1452，同電腦版 course.rs）：LLM 頁和晶片頁同一個。最上面一塊是下一課、今天再考，下面一段一條軌，
 * 軌上幾步、每步幾課，過關作品在最後。內螢幕兩欄、外螢幕一欄。字都在 Rust（nook-jni llm_map.rs 的 whole），點了開哪裡由各頁給。
 */
internal class Course(private val act: NookActivity) {
    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun str(o: JSONObject, k: String) = act.str(o, k)
    private fun objs(a: JSONArray?) = (0 until (a?.length() ?: 0)).map { a!!.getJSONObject(it) }
    private fun muted(s: String, size: Float = 13f) = text(s, size, col(R.color.muted))
    private fun stack() = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
    private fun column() = stack().apply { setPadding(dp(16), 0, dp(16), dp(24)) }
    private fun LinearLayout.put(x: View, top: Int = 0, w: Int = MATCH_PARENT) = addView(x, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })

    /** 最上面那塊：做到哪、下一課（[go] 那顆鈕）、今天再考；[v] 的 map_at 是 fail 時多一行原因和「再試一次」。[more] 接在最下面 */
    fun card(m: JSONObject, go: String, v: JSONObject, open: (String) -> Unit, again: (JSONObject) -> Unit, more: View? = null, retry: () -> Unit) = stack().apply {
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(14), dp(16), dp(14))
        put(muted("${m.optString("title")} · ${m.optString("progress")}", 12f))
        put(text(m.optString("head"), 18f, col(R.color.fg), true), 6)
        put(text(m.optString("next"), 15f, col(R.color.fg)), 8)
        str(m, "now")?.let { k -> put(act.button(go, true) { open(k) }, 6, WRAP_CONTENT) }
        val due = objs(m.optJSONArray("due"))
        if (due.isNotEmpty()) {
            put(muted(m.optString("again")), 12)
            put(act.sideRow(due.map { d -> act.soft(d.optString("label")) { again(d) } }, 0, 6), 2)
        }
        if (v.optString("map_at") == "fail") put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text("沒更新成：" + v.optString("map_error"), 13f, col(R.color.warn)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button("再試一次", false) { retry() })
        }, 8)
        more?.let { put(it, 4) }
    }

    /** 段很多的那張（晶片）：一段一條，收得起來 */
    private val folds = HashMap<String, Boolean>()

    /** 哪幾段開著、收著：畫面重建、關掉再開照這份 */
    fun reset() = folds.clear()
    fun folds() = JSONObject(folds as Map<*, *>).toString()
    fun folds(s: String) = JSONObject(s).let { j -> j.keys().forEach { folds[it] = j.optBoolean(it) } }

    /** 可以收合的全圖：現在學的那段先打開，其他點標題才展開；[under] 是點了哪一課、它底下要寫的那句（打開中、打不開） */
    fun folded(m: JSONObject, card: View, under: Pair<String, View>?, open: (String) -> Unit): View {
        val all = objs(m.optJSONArray("rails"))
        val first = all.indexOfFirst { it.optBoolean("branch") }
        return column().apply {
            put(card, 4)
            str(m, "one")?.let { put(muted(it), 16) }
            all.forEachIndexed { i, r ->
                val key = r.optString("key")
                val on = folds[key] ?: r.optBoolean("here")
                put(rail(r, i == first, open, under, on) { folds[key] = !on; act.render() }, if (i == 0) 16 else 8)
            }
        }
    }

    /** 全圖由上到下幾塊：外螢幕一欄；內螢幕兩欄，照每條軌多長分左右，兩邊差不多高。[tail] 接在軌的後面 */
    fun lay(m: JSONObject, card: View, tail: List<View>, open: (String) -> Unit): List<View> {
        val all = objs(m.optJSONArray("rails"))
        val first = all.indexOfFirst { it.optBoolean("branch") }
        val rails = all.mapIndexed { i, r -> rail(r, i == first, open) }
        val one = str(m, "one")?.let { muted(it) }
        if (!act.wide) {
            val col = column()
            col.put(card, 4); one?.let { col.put(it, 16) }
            (rails + tail).forEach { col.put(it, 24) }
            return listOf(act.narrow(col))
        }
        val weights = all.map { r -> 2 + objs(r.optJSONArray("steps")).sumOf { 1 + (it.optJSONArray("lessons")?.length() ?: 0) / 3 } }
        val half = weights.sum() / 2
        val left = column(); val right = column()
        var sum = 0
        rails.forEachIndexed { i, r -> (if (sum < half) left else right).put(r, 24); sum += weights[i] }
        tail.forEach { right.put(it, 24) }
        val top = column().apply { put(card, 4); one?.let { put(it, 12) } }
        return listOf(act.narrow(top, 1100), act.narrow(LinearLayout(act).apply {
            isBaselineAligned = false; setPadding(dp(8), 0, dp(8), 0)
            addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(right, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }, 1100))
    }

    /** 一條軌：名字、做完幾課、每一步和它的課；[pick] 是「選一條走」的第一條，上面多一句 */
    private fun rail(r: JSONObject, pick: Boolean, open: (String) -> Unit, under: Pair<String, View>? = null, on: Boolean = true, fold: (() -> Unit)? = null) = stack().apply {
        if (pick) put(muted("選一條走，也可以都走").apply { setPadding(0, dp(if (fold != null) 16 else 0), 0, dp(8)) })
        put(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            if (fold != null) {
                minimumHeight = dp(48); background = act.ripple(IN_R)
                addView(act.icon(if (on) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right, col(R.color.muted), 18).apply { setPadding(0, 0, dp(6), 0) })
                contentDescription = r.optString("title") + "，" + r.optString("progress") + if (on) "，點了收起" else "，點了展開"
                setOnClickListener { fold() }
            }
            addView(text(r.optString("title"), 16f, col(R.color.fg), true))
            addView(muted(r.optString("progress"), 12f).apply { setPadding(dp(8), 0, 0, 0) })
        })
        if (!on) return@apply
        str(r, "one")?.let { put(muted(it), 2) }
        val steps = stack().apply { setPadding(dp(12), 0, 0, 0) }
        val all = objs(r.optJSONArray("steps"))
        if (all.isEmpty()) steps.put(muted("課還在排"), 4)
        all.forEach { s ->
            steps.put(step(s, open), 10)
            under?.takeIf { u -> (objs(s.optJSONArray("lessons")) + listOfNotNull(s.optJSONObject("gate"))).any { it.optString("key") == u.first } }?.let { steps.put(it.second, 2) }
        }
        put(LinearLayout(act).apply {
            addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(dp(2), MATCH_PARENT))
            addView(steps, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        }, 6)
    }

    /** 一步：名字、幾課、要先會；課一顆一顆排，排不下換行；過關作品在最後 */
    private fun step(s: JSONObject, open: (String) -> Unit) = stack().apply {
        val ready = s.optBoolean("ready", true)
        if (!ready) alpha = .7f
        str(s, "title")?.let { t ->
            val needs = s.optJSONArray("needs").let { a -> (0 until (a?.length() ?: 0)).map { a!!.optString(it) } }
            val tail = listOfNotNull(str(s, "count"), needs.takeIf { it.isNotEmpty() }?.let { "要先會：" + it.joinToString("、") },
                if (ready) null else "準備中").joinToString(" · ")
            put(text(t, 14f, col(R.color.fg), true))
            if (tail.isNotEmpty()) put(muted(tail, 12f))
            str(s, "one")?.let { put(muted(it), 2) }
        }
        val dots = objs(s.optJSONArray("lessons")).map { dot(it, open) } + listOfNotNull(s.optJSONObject("gate")?.let { dot(it, open) })
        if (dots.isEmpty()) { if (ready) put(muted("課還在排"), 4) }
        else put(LlmMap.Wrap(act, dp(4)).apply { dots.forEach { addView(it) } }, 4)
    }

    /** 一課：做完打勾、下一課是這課有箭頭和底色、還沒準備好畫淡不能點 */
    private fun dot(d: JSONObject, open: (String) -> Unit): View {
        val ready = d.optBoolean("ready", true); val done = d.optBoolean("done"); val now = d.optBoolean("now")
        val name = d.optString("title")
        val mark = when { done -> "✓ "; now -> "→ "; else -> "" }
        return act.soft(mark + name + if (ready) "" else " · 準備中") { open(d.optString("key")) }.apply {
            // 下一課：主色淡底、主色字
            if (now) {
                val tint = (col(R.color.accent) and 0xFFFFFF) or 0x30000000
                background = act.ripple(18, android.graphics.drawable.InsetDrawable(act.round(18, tint), 0, dp(4), 0, dp(4)))
                setPadding(dp(13), 0, dp(13), 0) // InsetDrawable 會改內距
                setTextColor(col(R.color.accent)); typeface = Typeface.DEFAULT_BOLD
            }
            if (!ready) { isEnabled = false; alpha = .5f; setTextColor(col(R.color.muted)) }
            contentDescription = listOfNotNull(name, when { done -> "做完了"; now -> "下一課"; !ready -> "還在準備"; else -> null }, act.str(d, "one")).joinToString("，")
        }
    }
}
