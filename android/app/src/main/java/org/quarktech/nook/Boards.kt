package org.quarktech.nook

import android.content.res.ColorStateList
import android.view.ViewGroup
import android.widget.ImageView
import android.widget.LinearLayout
import org.quarktech.pad.PadCore
import org.quarktech.pad.PadView

/**
 * 手寫板（#1300，同電腦版 ink.rs）：Natasha、每位老師各一塊，開在輸入列裡最上面。
 * 板子和畫法是 common 的 android/pad，三個 App 同一份；只在記憶體，登出就清掉。
 */
internal class Boards(private val act: NookActivity) {
    private class Seat(val pad: LinearLayout, val home: LinearLayout, val key: ImageView, val who: String, val send: () -> Unit, var sync: android.widget.TextView? = null, var row: Row? = null)
    /** 板子下面那排：怎麼交給她、這句帶不帶、送出 */
    private class Row(val words: android.widget.TextView, val off: android.widget.TextView, val go: android.widget.TextView)

    private val seats = HashMap<String, Seat>()
    /** 她寫的他還沒接著寫：畫面重建（換頁回來、對話拿到了）時再捲到看得到 */
    private val fresh = HashSet<String>()

    private fun pad(k: String) = seats[k]?.pad?.getChildAt(0) as? PadView
    /** 正在寫：畫面先不要整個重建，那一筆會斷掉 */
    val writing get() = seats.keys.any { pad(it)?.writing == true }

    /** 他送出、講完那一刻的板子；沒寫字、收起來了、選了「這句不帶」是 0 */
    fun freeze(k: String) = if (pad(k)?.isShown == true) PadCore.freeze(k).also { act.pictures.cache.track(k, it) } else 0L

    /** 聽寫回來要送了：講完之後他才按「這句不帶」的，也不帶 */
    fun still(k: String, ink: Long) = if (PadCore.state(k) and PadCore.OFF != 0 || act.pictures.cache.pending(ink) == null) 0L else ink

    /** 問出去了：「這句不帶」只管那一句；ink 是跟著去的那份。送出就縮回來，回答才看得到 */
    fun asked(k: String, ink: Long) {
        if (k !in open) return
        PadCore.asked(k)
        if (ink > 0) { PadCore.told(ink, true); big = false; pad(k)?.big = false }
        refresh()
    }

    /** 開始聽寫、聽寫完了：那句會帶著講完那一刻的板子，這時再送一次就重複了 */
    fun hears(k: String) { seats[k]?.let { tint(k, it) } }

    /** 他寫了還沒送過的、也沒說不帶，而且看得到：不用打字也送得出去 */
    fun fresh(k: String) = act.signedIn && !act.hearing(k) && pad(k)?.isShown == true && PadCore.state(k).let { it and PadCore.FRESH != 0 && it and PadCore.OFF == 0 }

    /** 她寫了（`hers`）、送出了：板子和鈕重畫 */
    fun refresh(hers: Boolean = false) { if (hers) fresh += open; for ((k, s) in seats) { pad(k)?.refresh(hers); tint(k, s) } }

    private var sharing: String? = null
    private val beat = Runnable { tick(false) }
    private fun label(k: String, text: String) {
        val button = seats[k]?.sync ?: return
        if (button.text != text) button.text = text
    }

    private fun stopped() {
        act.ui.removeCallbacks(beat)
        sharing?.let { label(it, SYNC) }
        sharing = null
    }

    /** 停止也會帶回下一拍前已收到的撤權。 */
    fun stopSync(): Boolean {
        stopped()
        val reply = NativeNook.boardSync(null, false) ?: return false
        return revoked(org.json.JSONObject(reply))
    }

    /** 換頁或收浮窗時就停，不等下一拍。還在畫面上的另一塊不受影響。 */
    fun stopHidden() { sharing?.let { if (pad(it)?.isShown != true) stopSync() } }

    private fun tick(start: Boolean) {
        val k = sharing ?: return
        val reply = if (act.signedIn && pad(k)?.isShown == true) NativeNook.boardSync(k, start) else null
        if (reply == null) { stopSync(); return }
        val state = org.json.JSONObject(reply)
        if (revoked(state)) return
        if (state.optBoolean("changed")) refresh()
        label(k, state.getString("label"))
        act.ui.postDelayed(beat, state.getLong("ms"))
    }

    private fun revoked(state: org.json.JSONObject): Boolean {
        if (state.optBoolean("peerRevoked")) {
            stopped()
            val k = state.getString("key")
            fresh -= k
            open -= k
            seats[k]?.let { fill(k, it); tint(k, it) }
            act.teacher.padFlip()
            act.revokePictures(k)
            act.toast("另一台已登出或失去權限，已清除這塊同步板")
            return true
        }
        if (state.optBoolean("revoked")) {
            stopped()
            clearBoards()
            act.revokePictures(null)
            act.toast("手寫板同步權限失效，已清除手寫板")
            return true
        }
        return false
    }

    private fun clearBoards() {
        open.clear()
        fresh.clear()
        // 撤權後仍可用原來的鈕重開本機板，保留按鈕對應的位置。
        for ((k, seat) in seats) { fill(k, seat); tint(k, seat) }
        act.teacher.padFlip()
    }

    fun reset() { stopSync(); clearBoards(); seats.clear() }

    /** 輸入列裡放板子的地方、開關它的鈕。輸入列重建就再拿一次，寫的都還在 */
    fun place(k: String, who: String, send: () -> Unit): Pair<LinearLayout, ImageView> {
        val pad = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        val home = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        lateinit var s: Seat
        val key = act.iconButton(org.quarktech.pad.R.drawable.pad_hand, "") { if (act.signedIn) flip(k, s) }
        s = Seat(pad, home, key, who, send)
        seats[k] = s
        if (k in open) fill(k, s)
        tint(k, s)
        return home to key
    }

    /** 夠寬時板子放在對話旁邊的這一格，不然在輸入列裡；[place] 之前先說 */
    fun slot(k: String, v: LinearLayout?) { if (v == null) slots -= k else slots[k] = v.apply { visibility = android.view.View.GONE } }
    private val slots = HashMap<String, LinearLayout>()

    private fun flip(k: String, s: Seat) {
        if (sharing == k && stopSync()) return
        if (!open.remove(k)) { open += k; act.hideKeys() } // 鍵盤和板子搶地方
        fill(k, s); tint(k, s)
        act.teacher.padFlip()
        act.kbFit()
        if (k.isEmpty()) act.natPadFlip(k in open)
    }

    fun opened(k: String) = k in open

    /** 看得到的那塊板子疊在對話下面（不是放在旁邊那一格） */
    val stacked get() = (!act.wide || act.natW > 0) && open.any { it !in slots && seats[it]?.home?.isAttachedToWindow == true }

    private fun fill(k: String, s: Seat) {
        s.sync = null
        s.row = null
        s.pad.removeAllViews()
        (s.pad.parent as? ViewGroup)?.removeView(s.pad)
        val slot = slots[k]
        slot?.visibility = if (k in open) android.view.View.VISIBLE else android.view.View.GONE
        if (k !in open) return
        if (slot != null) slot.addView(s.pad.apply { background = android.graphics.drawable.GradientDrawable().apply { cornerRadius = act.dp(20).toFloat(); setColor(act.tone("card")) } }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.MATCH_PARENT))
        else s.home.addView(s.pad, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
        val look = PadView.Look(act.col(R.color.fg), act.col(R.color.muted), act.col(R.color.accent))
        val v = PadView(act, k, s.who, look, act.padTall, object : PadView.On {
            override fun close() = flip(k, s)
            override fun changed() { fresh -= k; tint(k, s); act.drawLate() }
            override fun tall(dp: Int) { act.padTall = dp }
            override val plain get() = true
            override fun big(on: Boolean) { big = on; if (on) act.hideKeys() }
        })
        v.fills = slot != null
        v.big = big && slot == null
        if (k in fresh) v.refresh(true)
        s.pad.addView(v, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, if (slot != null) 0 else ViewGroup.LayoutParams.WRAP_CONTENT, if (slot != null) 1f else 0f))
        val button = act.button(SYNC, false) {
            val active = sharing == k
            if (!stopSync() && !active && act.signedIn) {
                sharing = k
                tick(true)
            }
        }
        s.sync = button
        val row = Row(
            act.text("", 13f, act.col(R.color.muted)),
            act.button("", false) { PadCore.setOff(k, PadCore.state(k) and PadCore.OFF == 0); refresh() },
            act.button(if (s.who.first().code < 128) "送給 ${s.who}" else "送給${s.who}", true) { if (fresh(k)) s.send() },
        )
        s.row = row
        // 窄螢幕一排放不下：說明自己一行，三顆鈕在下面
        s.pad.addView(row.words.apply { setPadding(act.dp(16), act.dp(8), act.dp(16), 0) })
        s.pad.addView(LinearLayout(act).apply {
            gravity = android.view.Gravity.CENTER_VERTICAL
            setPadding(act.dp(8), 0, act.dp(12), act.dp(4))
            addView(button); addView(row.off)
            addView(android.view.View(act), LinearLayout.LayoutParams(0, 1, 1f))
            addView(row.go)
        }, LinearLayout.LayoutParams(ViewGroup.LayoutParams.MATCH_PARENT, ViewGroup.LayoutParams.WRAP_CONTENT))
    }

    private fun tint(k: String, s: Seat) {
        val on = k in open
        val state = PadCore.state(k)
        val ink = state and PadCore.INK != 0
        s.row?.let {
            val off = state and PadCore.OFF != 0; val new = state and PadCore.FRESH != 0
            it.words.text = if (!ink) "公式、圖用寫的，寫好按右下" else if (off) "下一句不帶板子" else if (new) "打字、用講的也會帶著" else "送過了，再問還會帶著"
            it.off.text = if (off) "改成要帶" else "不帶"
            it.off.visibility = if (ink) android.view.View.VISIBLE else android.view.View.GONE
            val go = new && !off && !act.hearing(k)
            it.go.isEnabled = go; it.go.alpha = if (go) 1f else .4f
        }
        act.padInk(k)
        s.key.imageTintList = ColorStateList.valueOf(act.col(if (on || ink) R.color.accent else R.color.muted))
        s.key.contentDescription = if (on) "收起手寫板（寫的留著）" else if (ink) "打開手寫板：上次寫的還在，打開才會跟著問" else "手寫板：公式、圖用寫的，寫好直接問"
    }

    companion object {
        /** 哪幾塊開著：換深淺色、換語言時畫面整個重來，板子不要跟著收起來 */
        private val open = HashSet<String>()
        private var big = false
        fun isOpen(k: String) = k in open
        /** 沒打字就送板子，替他說的那句（同電腦版 ink.rs 的 LOOK） */
        const val LOOK = "看一下我寫的"
        private const val SYNC = "跟電腦同步"
    }
}
