package org.quarktech.nook

import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.os.Bundle
import android.os.SystemClock
import android.text.Editable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextPaint
import android.text.TextUtils
import android.text.TextWatcher
import android.text.method.LinkMovementMethod
import android.text.style.BackgroundColorSpan
import android.text.style.ClickableSpan
import android.text.style.ReplacementSpan
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.LinearLayout
import android.widget.ListView
import android.widget.ScrollView
import android.widget.TextView
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import org.json.JSONArray
import org.json.JSONObject

/**
 * 單字庫（#1276，同電腦版 words/）：影音字幕點字出小卡、我的單字、複習。
 * 存了什麼、還沒送的、複習到哪都在 nook-jni words.rs（規則 nook_core::words），這裡只畫、只記畫面上的事。
 * 改什麼都先寫進這台、馬上看得到，再叫 [push] 在背景送。
 */
internal class Words(private val act: NookActivity) {
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    /** wordsSee("brief")：還剩幾張、幾筆沒送、在不在複習 */
    private var brief = JSONObject()

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    private fun small(s: String) = text(s, 13f, col(R.color.muted))
    private fun str(o: JSONObject, k: String) = act.str(o, k)
    private fun see(what: String, id: Long = 0, q: String = "") = NativeNook.wordsSee(what, id, q)
    private fun put(op: JSONObject) = JSONObject(NativeNook.wordsDo(op.toString())).also { brief = JSONObject(see("brief")) }
    private fun op(what: String) = JSONObject().put("do", what)
    private fun column(gap: Int = 0) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        if (gap > 0) { showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE; dividerDrawable = gap(gap) }
    }
    private fun line(gap: Int = 0) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL
        if (gap > 0) { showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE; dividerDrawable = gap(gap) }
    }
    private fun gap(n: Int) = android.graphics.drawable.GradientDrawable().apply { setSize(dp(n), dp(n)) }
    private fun rest() = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
    private fun full(h: Int = WRAP_CONTENT) = LinearLayout.LayoutParams(MATCH_PARENT, h)

    /** 還有幾筆沒送；都送了是 null。設定頁登出那列用 */
    val held get() = str(brief, "held")
    /** 今天剩幾張：寫在分頁上 */
    val left get() = brief.optInt("left")

    /** 看著字表還是哪個字：換深淺色、關掉再開都回這裡（複習到哪張在 Rust 那邊） */
    fun save(out: Bundle) { out.putBoolean("wordDict", dict); sel?.let { out.putLong("wordAt", it) } }
    fun restore(at: Bundle) { dict = at.getBoolean("wordDict"); sel = at.getLong("wordAt").takeIf { it != 0L } }

    fun reset() {
        epoch++
        closeCard(false); stopClip(); bar?.let(act.root::removeView); bar = null
        pushing = false; again = false; relist = false; asked = false; listing = false; dealing = false
        sel = null; edit = null; dict = false; peek = false; box.setText(""); marks.clear()
        figs.forget(); figs.close()
        brief = JSONObject()
    }

    // ---- 連網 ----

    private var pushing = false
    private var again = false
    private var relist = false
    /** 這次登入拿過清單沒有 */
    private var asked = false
    private var listing = false
    private var dealing = false
    /** 第幾次拿清單、拿牌：晚回來的舊結果不算。兩樣分開數，拿清單不會讓在拿的牌變成舊的 */
    private var lists = 0
    private var deals = 0

    private var beats = 0
    /** 開 App：先拿一次清單；還有沒送成的，每 20 秒再送。正在看的那張例句、圖還在做，也隔一陣子再拿清單，離開就停 */
    val beat = object : Runnable {
        override fun run() {
            if (act.signedIn && act.shown) {
                if (!asked) { sync(); act.load.execute { NativeNook.wordsNet(op("dict").toString()) } }
                else if (brief.optInt("waiting") > 0) push()
                else if (busy().let { it > 0 && ++beats % it == 0 } && !listing && !dealing && edit == null && !box.hasFocus()) sync(true) // 重畫會收掉打字的鍵盤
            }
            act.ui.removeCallbacks(this); act.ui.postDelayed(this, 20_000)
        }
    }

    private fun net(op: JSONObject, then: (JSONObject) -> Unit) {
        val e = epoch
        act.load.execute {
            val j = JSONObject(NativeNook.wordsNet(op.toString()))
            act.ui.post {
                if (e != epoch || act.isDestroyed || !act.signedIn) return@post
                if (j.optBoolean("login")) act.signOut("登入過期了，請重新登入") else then(j)
            }
        }
    }

    /** 改了什麼就叫：背景照順序送 */
    private fun push() {
        if (pushing) { again = true; return }
        pushing = true
        net(op("push")) { j ->
            pushing = false
            val halt = j.optBoolean("halt")
            val more = again && !halt
            again = false
            relist = relist || j.optBoolean("moved")
            sent(j)
            if (more) push() else if (relist && !halt) { relist = false; sync() }
        }
    }

    /** 看得到的那張（小卡、一個字、翻了面的複習）例句還在寫、圖還在畫：隔幾個 20 秒再拿清單，都好了是 0 */
    private fun busy(): Int = when {
        layer != null -> card
        !onPage || dict -> null
        open -> JSONObject(see("review")).optJSONObject("card")
        else -> sel?.let(::one)
    }?.optInt("busy") ?: 0

    /** 拿清單（先把沒送的送完）；quiet：在背景更新，畫面不寫在拿、好了才換 */
    fun sync(quiet: Boolean = false) {
        val n = ++lists
        if (!quiet) { figs.again(); asked = true; listing = true; act.wait("words"); if (onPage) act.refresh() }
        net(op("sync")) { j -> if (n == lists) { listing = false; sent(j) } }
    }

    private fun deal(more: Int = 0) {
        val n = ++deals
        dealing = true; act.wait("words"); act.refresh()
        net(op("deal").apply { if (more > 0) put("more", more) }) { j -> if (n == deals) { dealing = false; sent(j) } }
    }

    private fun sent(j: JSONObject) {
        val was = left
        brief = JSONObject(see("brief"))
        str(j, "dropped")?.let { toast(it, null) }
        redraw(was != left)
    }

    /** 清單、張數變了：在單字庫就重畫，在聽影音就換底線；影音的其他頁只有分頁上的張數要換 */
    private fun redraw(count: Boolean = false) {
        marks.clear()
        if (layer != null && card.optInt("busy") > 0) fill()
        if (act.ep != null) act.cuesChanged() else if (onPage || count && act.signedIn && act.tab == 1) act.refresh()
    }

    /** 單字庫那頁在畫面上 */
    private val onPage get() = act.signedIn && act.tab == 1 && act.study == 2 && act.ep == null && !act.inBook

    /** 每次整頁重畫完叫：小卡指的那句不在了就收掉，離開單字庫就不念了 */
    fun drawn() {
        if (!onPage) stopClip()
        if (layer != null && !(act.signedIn && act.tab == 1 && !act.inBook && act.ep === cardEp && (if (cardEp == null) act.study == 2 else act.mode == 0 && !act.lessonOn) || said && act.signedIn && act.tab == saidTab)) closeCard(false)
        place()
    }

    // ---- 小卡 ----

    /** 手指按下去的地方：清單點一句時不說點在哪 */
    private var down: Triple<Int, Float, Float>? = null
    private var layer: Layer? = null
    private var cardEp: JSONObject? = null
    private var card = JSONObject()
    /** 從她的回答、單字庫例句點的：在哪個分頁，換了就收掉 */
    private var said = false
    private var saidTab = 0
    /** 小卡是從哪個字點出來的（字表、範例句）；字幕的現算 */
    private var from: Rect? = null
    /** 是小卡叫停的：收起來就接著播 */
    private var resume = false
    /** 重聽這句：念到這裡停（ms） */
    private var stopAt = -1L
    private val own by lazy { input("自己寫意思", R.color.bg) { saveButton() } }
    private var save: TextView? = null

    /** fill：放在卡片上的用底色，直接放頁面上的用面板色（淺色時卡片和面板同色，分不出框） */
    private fun input(hint: String, fill: Int, changed: () -> Unit) = EditText(act).apply {
        this.hint = hint; isSingleLine = true; textSize = 16f
        imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
        setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
        background = act.round(ROW_R, col(fill)); setPadding(dp(14), 0, dp(14), 0); minHeight = dp(48)
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun afterTextChanged(e: Editable?) = changed()
        })
    }

    private fun hideKeys(v: View) {
        act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(v.windowToken, 0)
        v.clearFocus()
    }

    /** 記下按在哪；字幕那列用，一律不攔 */
    fun touch(i: Int, e: MotionEvent) { if (e.actionMasked == MotionEvent.ACTION_DOWN) down = Triple(i, e.rawX, e.rawY) }

    /** 點了第 i 句：點在正在播的那句的字上就出小卡，回 true；其他照舊跳過去播 */
    fun tap(i: Int): Boolean {
        val (at, x, y) = down ?: return false
        down = null
        return at == i && open(i, x, y)
    }

    private fun open(i: Int, x: Float, y: Float): Boolean {
        val k = act.cueLine(i)?.let { letter(it, x, y) } ?: return false
        val got = put(op("open").put("i", i).put("at", k).put("cur", act.curCue).put("mode", act.mode).put("lesson", act.lessonOn))
        if (!got.optBoolean("card")) return false
        show(act.ep, null)
        return true
    }

    /** 畫面上的一點落在第幾個字元；字行之外、行尾空白是 null */
    private fun letter(v: TextView, x: Float, y: Float): Int? {
        val l = v.layout ?: return null
        val at = IntArray(2).also(v::getLocationOnScreen)
        val (px, py) = x - at[0] - v.totalPaddingLeft to y - at[1] - v.totalPaddingTop
        if (py < -dp(10) || py >= l.height + dp(10)) return null // 手指比字高
        val row = l.getLineForVertical(py.toInt())
        if (px < -dp(6) || px > l.getLineRight(row) + dp(6)) return null
        val k = l.getOffsetForHorizontal(row, px)
        return if (k > l.getLineStart(row) && l.getPrimaryHorizontal(k) > px) k - 1 else k
    }

    /** 字表、範例句的一個字 */
    fun word(w: String, by: View, spot: Rect? = null) {
        if (!put(op("word").put("w", w)).optBoolean("card")) return
        stopClip()
        val at = IntArray(2).also(by::getLocationOnScreen)
        show(null, Rect(spot ?: Rect(0, 0, by.width, by.height)).apply { offset(at[0], at[1]) })
    }

    /** Natasha 說的；vid 是正在聽的那集 */
    fun hers(vid: String?): JSONObject = JSONObject().put("kind", "natasha").put("video_id", vid ?: JSONObject.NULL)

    /** v 的字選得起來（長按：複製、講解），點裡面的英文字出小卡；from 是這段字從哪來，沒有就只能選 */
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    fun pick(v: TextView, from: JSONObject?): TextView = v.apply {
        if (!isTextSelectable) setTextIsSelectable(true)
        customSelectionActionModeCallback = object : android.view.ActionMode.Callback {
            override fun onCreateActionMode(m: android.view.ActionMode, menu: android.view.Menu): Boolean { menu.add(0, EXPLAIN, 0, "講解"); return true }
            override fun onPrepareActionMode(m: android.view.ActionMode, menu: android.view.Menu) = false
            override fun onActionItemClicked(m: android.view.ActionMode, i: android.view.MenuItem): Boolean {
                if (i.itemId != EXPLAIN) return false
                val s = text.substring(minOf(selectionStart, selectionEnd).coerceAtLeast(0), maxOf(selectionStart, selectionEnd).coerceAtLeast(0))
                m.finish()
                if (s.isNotBlank()) { act.natGo(); act.natAsk(put(op("explain").put("text", s)).optString("ask")) }
                return true
            }
            override fun onDestroyActionMode(m: android.view.ActionMode) {}
        }
        if (from == null) return@apply
        // 有選著的字時，點一下是取消選取
        var busy = false
        val tap = android.view.GestureDetector(act, object : android.view.GestureDetector.SimpleOnGestureListener() {
            override fun onSingleTapUp(e: MotionEvent): Boolean { if (!busy) spoken(v, e.rawX, e.rawY, from); return false }
        })
        setOnTouchListener { _, e -> if (e.actionMasked == MotionEvent.ACTION_DOWN) busy = hasSelection(); tap.onTouchEvent(e); false }
    }

    private fun spoken(v: TextView, x: Float, y: Float, from: JSONObject) {
        val k = letter(v, x, y) ?: return
        // 公式底下的 LaTeX 不是英文字
        if ((v.text as? Spanned)?.getSpans(k, k + 1, Rich.Formula::class.java)?.isNotEmpty() == true) return
        // 連結照舊是開連結
        if ((v.text as? Spanned)?.getSpans(k, k + 1, ClickableSpan::class.java)?.isNotEmpty() == true) return
        if (!put(op("said").put("text", v.text.toString()).put("at", k).put("said", from)).optBoolean("card")) return
        stopClip()
        val l = v.layout ?: return
        val row = l.getLineForOffset(k)
        val at = IntArray(2).also(v::getLocationOnScreen)
        val left = l.getPrimaryHorizontal(k).toInt()
        show(null, Rect(left, l.getLineTop(row), left, l.getLineBottom(row)).apply { offset(at[0] + v.totalPaddingLeft, at[1] + v.totalPaddingTop) }, true)
    }

    private fun show(ep: JSONObject?, at: Rect?, hers: Boolean = false) {
        if (layer == null) resume = ep != null && act.playing
        if (ep != null) act.pausePlay()
        if (!hers) act.quietHer() // 她在念的時候點她說的字：不打斷她
        said = hers; saidTab = act.tab
        cardEp = ep; from = at; stopAt = -1
        own.setText("")
        if (layer == null) layer = Layer().also { act.root.addView(it, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)) }
        act.syncBack()
        look()
        fill()
    }

    /** 換了字：停一下再查，連按換字時不會每個都查 */
    private fun look() {
        card = JSONObject(see("card", 0, own.text.toString()))
        val n = card.optLong("n")
        act.ui.postDelayed({ ask(n) }, 120)
        act.ui.postDelayed({ if (now(n)) fill() }, SLOW)
    }

    private fun now(n: Long) = layer != null && card.optLong("n") == n

    private fun ask(n: Long) {
        if (now(n)) net(op("look").put("n", n)) { j ->
            if (!now(n)) return@net
            fill()
            if (j.optBoolean("again")) act.ui.postDelayed({ ask(n) }, SLOW)
        }
    }

    private fun turn(op: JSONObject) { put(op); look(); fill() }

    /** aloud：接著播（只有小卡叫停的才會） */
    fun closeCard(aloud: Boolean = true) {
        val l = layer ?: return
        put(op("close"))
        hideKeys(own)
        layer = null; act.root.removeView(l)
        val ours = act.ep != null && act.ep === cardEp
        val go = aloud && resume && ours
        if (go) act.playOn() else if (stopAt >= 0 && ours) act.pausePlay()
        stopAt = -1; cardEp = null; from = null
        act.cueRoom(null); act.cuesChanged(); act.syncBack()
    }

    /** 小卡指著第幾句（-1 沒有）：開著的時候亮的就是那句，重聽念過頭也不換 */
    val cue get() = if (layer != null && cardEp != null) card.optInt("i", -1) else -1

    /** 播放畫面每一格叫：重聽念到句尾就停；從耳機、通知按了播放，小卡收起來 */
    fun tick(ms: Long, on: Boolean) {
        if (layer == null || !on) return
        if (stopAt < 0) return closeCard(false)
        if (ms >= stopAt) { stopAt = -1; act.pausePlay() }
    }

    private fun saveCard() {
        val got = put(op("save").put("zh", own.text.toString()))
        closeCard()
        str(got, "toast")?.let { toast(it, str(got, "undo")) }
        marks.clear(); push()
        if (onPage) act.refresh() else act.cuesChanged()
    }

    private fun saveButton() {
        val c = JSONObject(see("card", 0, own.text.toString()))
        val s = str(c, "save")
        save?.apply { text = s ?: ""; visibility = if (s == null) View.GONE else View.VISIBLE }
    }

    /** 小卡的字照現在的重畫；他正在打的那格不動 */
    private fun fill() {
        val l = layer ?: return
        val c = JSONObject(see("card", 0, own.text.toString()))
        if (!c.has("word")) return closeCard(false)
        card = c
        own.hint = c.optString("hint")
        act.cuesChanged()
        l.head.apply {
            removeAllViews()
            addView(column().apply {
                addView(text(c.optString("word"), 20f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
                c.optString("about").takeIf { it.isNotEmpty() }?.let { addView(small(it)) }
            }, rest())
            sound(c)?.let { addView(it) }
            addView(act.iconButton(R.drawable.ic_x, "關掉", size = 20) { closeCard() })
        }
        l.mid.apply {
            removeAllViews()
            val near = c.optJSONArray("near")
            if (near != null && near.length() > 1) addView(near(near))
            val kinds = c.optJSONArray("kinds") ?: JSONArray()
            if (kinds.length() > 1) addView(act.chipRow((0 until kinds.length()).map { "$it" to kinds.optString(it) }, "${c.optInt("sel")}") { put(op("kind").put("k", it.toInt())); fill() }.apply { setPadding(-dp(12), 0, 0, 0) })
            str(c, "note")?.let { addView(small(it).apply { setPadding(0, dp(4), 0, dp(4)) }) }
            if (c.optBoolean("bones")) addView(act.bones("查字中").apply { setPadding(0, 0, 0, 0) })
            str(c, "now")?.let { addView(small(it).apply { setPadding(0, dp(4), 0, 0) }) }
            c.optJSONArray("senses")?.let { ss -> senses(this, ss, R.color.bg, { ss.getJSONObject(it).optBoolean("on") }) { put(op("sense").put("k", it)); fill() } }
        }
        l.foot.apply {
            removeAllViews()
            str(c, "had")?.let { had -> addView(line(8).apply {
                addView(small(had), rest())
                str(c, "take")?.let { t -> addView(act.button(t, false) { val id = c.optLong("id"); closeCard(); take(id) }.apply { setTextColor(col(R.color.muted)) }) }
            }) }
            addView(line().apply {
                addView(act.button("", true) { saveCard() }.also { save = it })
                if (cardEp != null) addView(act.button("重聽這句", false) { stopAt = c.optLong("to"); act.playFrom(c.optLong("from")) })
                addView(act.button("講解", false) {
                    val i = if (cardEp != null) c.optInt("i") else -1
                    closeCard(false)
                    if (i >= 0) act.openTalk(c.optString("ask"), i) else { act.natGo(); act.natAsk(c.optString("ask")) }
                })
            })
        }
        l.more.apply { removeAllViews(); picture(this, c); c.optJSONArray("others")?.let { for (k in 0 until it.length()) addView(brief(it.getJSONObject(k))) }; doing(this, c, "write") }
        saveButton()
    }

    /** 小卡裡別的句子：不放鈕 */
    private fun brief(l: JSONObject) = column(2).apply { addView(marked(l, 15f)); str(l, "zh")?.let { addView(small(it)) }; str(l, "source")?.let { addView(small(it)) } }

    /** 選了哪個字：左右換一個，點旁邊的字加長成片語 */
    private fun near(a: JSONArray) = line().apply {
        fun step(by: Int, res: Int, s: String, ok: Boolean) = addView(act.iconButton(res, s, col(if (ok) R.color.fg else R.color.line), 20) { turn(op("step").put("by", by)) }.apply { isEnabled = ok }, LinearLayout.LayoutParams(dp(44), dp(48)))
        fun on(k: Int) = a.getJSONArray(k).optBoolean(2)
        step(-1, R.drawable.ic_chevron_left, "換成前一個字", !on(0))
        val words = (0 until a.length()).map { k ->
            val w = a.getJSONArray(k)
            text(w.optString(1), 16f, col(if (on(k)) R.color.fg else R.color.muted), on(k)).apply {
                gravity = Gravity.CENTER; minHeight = dp(44); setPadding(dp(8), 0, dp(8), 0)
                background = android.graphics.drawable.InsetDrawable(if (on(k)) act.round(IN_R, soft()) else act.ripple(IN_R), 0, dp(6), 0, dp(6))
                setPadding(dp(8), 0, dp(8), 0)
                isSelected = on(k)
                setOnClickListener { turn(op("tap").put("k", w.optInt(0))) }
            }
        }
        addView(act.sideRow(words, 0, 0).apply {
            // 選到的那個字捲到中間
            post { words.firstOrNull { it.isSelected }?.let { scrollTo(it.left + it.width / 2 - width / 2, 0) } }
        }, rest())
        step(1, R.drawable.ic_chevron_right, "換成後一個字", !on(a.length() - 1))
        setPadding(-dp(12), 0, -dp(12), 0)
    }

    private fun soft() = (col(R.color.accent) and 0xFFFFFF) or 0x40000000

    private fun sound(o: JSONObject) = str(o, "sound")?.let { link -> act.iconButton(R.drawable.ic_volume_2, "聽發音", size = 20) { stopClip(); if (act.ep != null) act.pausePlay(); act.playWiki(link) } }

    /** 一列一個意思，點了選起來；專業領域的前面有小標 */
    private fun senses(box: LinearLayout, a: JSONArray, fill: Int, on: (Int) -> Boolean, pick: (Int) -> Unit) {
        for (k in 0 until a.length()) a.getJSONObject(k).let { s ->
            val sel = on(k)
            box.addView(line(8).apply {
                minimumHeight = dp(48); setPadding(dp(10), dp(6), dp(10), dp(6))
                background = act.ripple(ROW_R, act.round(ROW_R, if (sel) soft() else col(fill)))
                addView(column().apply {
                    addView(text("", 16f, col(R.color.fg)).apply { text = SpannableStringBuilder().also { tagged(it, str(s, "tag"), s.optString("say")) } })
                    addView(text(s.optString("label"), 12f, col(R.color.muted)))
                }, rest())
                addView(act.icon(R.drawable.ic_check, col(R.color.accent), 18).apply { visibility = if (sel) View.VISIBLE else View.INVISIBLE })
                isSelected = sel; contentDescription = listOfNotNull(str(s, "tag"), s.optString("say"), s.optString("label")).joinToString("，")
                setOnClickListener { pick(k) }
            }, full().apply { topMargin = dp(6) })
        }
    }

    private fun tagged(b: SpannableStringBuilder, tag: String?, s: String) {
        if (tag != null) { val i = b.length; b.append(tag); b.setSpan(Tag(), i, b.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE); b.append(" ") }
        b.append(s)
    }

    /** 領域小標：小一號、淡底圓角 */
    private inner class Tag : ReplacementSpan() {
        private fun small(p: Paint) = TextPaint(p).apply { textSize = p.textSize * .74f; color = col(R.color.muted) }
        override fun getSize(p: Paint, t: CharSequence, a: Int, b: Int, m: Paint.FontMetricsInt?): Int {
            m?.let { p.getFontMetricsInt(it) }
            return (small(p).measureText(t, a, b) + dp(10)).toInt()
        }
        override fun draw(c: Canvas, t: CharSequence, a: Int, b: Int, x: Float, top: Int, y: Int, bottom: Int, p: Paint) {
            val s = small(p)
            val mid = y + (p.ascent() + p.descent()) / 2
            val h = (s.descent() - s.ascent()) / 2 + dp(1)
            c.drawRoundRect(x, mid - h, x + s.measureText(t, a, b) + dp(10), mid + h, dp(4).toFloat(), dp(4).toFloat(), Paint(Paint.ANTI_ALIAS_FLAG).apply { color = act.tone("sel") })
            c.drawText(t, a, b, x + dp(5), mid - (s.ascent() + s.descent()) / 2, s)
        }
    }

    /** [[領域|null, 意思]] → 一行字 */
    private fun means(a: JSONArray?, none: String): CharSequence {
        if (a == null || a.length() == 0) return none
        val b = SpannableStringBuilder()
        for (k in 0 until a.length()) a.getJSONArray(k).let { if (k > 0) b.append("；"); tagged(b, if (it.isNull(0)) null else it.optString(0), it.optString(1)) }
        return b
    }

    fun place() {
        layer?.requestLayout(); bar?.let { placeBar(it) }
        // 鍵盤出來：系統只管打字那格看得到，下面的按鈕也要
        if (onPage && box.hasFocus()) findUp()
        edit?.takeIf { it.box.hasFocus() }?.let { e -> (e.ok?.parent as? View)?.run { postDelayed({ aboveKeyboard(dp(8)) }, 100) } }
    }

    /** 小卡和它外面那層：折起貼在最下面，攤開放在字旁邊；永遠在鍵盤上面，放不下的中間那段自己捲 */
    private inner class Layer : FrameLayout(act) {
        val head = line().apply { setPadding(dp(16), dp(8), dp(4), dp(4)) }
        val mid = column()
        /** 存過的字：圖和別的句子 */
        val more = column(8)
        val foot = column().apply { setPadding(dp(16), dp(8), dp(8), dp(8)) }
        val face = column().apply {
            background = act.round(20, act.tone("card")); elevation = dp(10).toFloat(); isClickable = true
            accessibilityPaneTitle = "單字小卡"
            addView(head, full())
            addView(ScrollView(act).apply {
                addView(column().apply {
                    setPadding(dp(16), 0, dp(16), dp(4))
                    (own.parent as? ViewGroup)?.removeView(own)
                    addView(mid); addView(own, full().apply { topMargin = dp(10) }); addView(more, full().apply { topMargin = dp(8) })
                })
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, 1f))
            addView(foot, full())
        }
        private var x0 = 0f
        private var y0 = 0f

        init { elevation = dp(12).toFloat(); addView(face) }

        private val floor get() = height0 - act.bottomInset - dp(8)
        private var height0 = 0

        override fun onMeasure(w: Int, h: Int) {
            val (ww, hh) = MeasureSpec.getSize(w) to MeasureSpec.getSize(h)
            setMeasuredDimension(ww, hh); height0 = hh
            val room = ww - dp(act.natW)
            val cw = if (act.wide) dp(360) else minOf(room - dp(16), dp(480))
            // 上面留一點看得到那句；鍵盤出來時全部給它
            val most = if (act.wide || own.hasFocus()) floor - dp(8) else minOf(floor - dp(8), hh * 2 / 3)
            face.measure(MeasureSpec.makeMeasureSpec(cw, MeasureSpec.EXACTLY), MeasureSpec.makeMeasureSpec(maxOf(most, 0), MeasureSpec.AT_MOST))
        }

        override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
            val (cw, ch) = face.measuredWidth to face.measuredHeight
            val room = r - l - dp(act.natW)
            val a = if (act.wide) spot() else null
            val x = if (a == null) (room - cw) / 2 else (a.left - dp(16)).coerceIn(dp(8), maxOf(dp(8), room - cw - dp(8)))
            val low = floor - ch
            val y = when {
                a == null -> low
                a.bottom + dp(8) <= low -> a.bottom + dp(8)
                a.top - dp(8) - ch >= dp(8) -> a.top - dp(8) - ch
                else -> low
            }
            face.layout(x, y, x + cw, y + ch)
            if (!act.wide && cardEp != null) post { if (layer === this) act.cueRoom(face) }
        }

        /** 那個字在這一層的哪裡 */
        private fun spot(): Rect? {
            val me = IntArray(2).also(::getLocationOnScreen)
            val r = from ?: card.optJSONArray("range")?.let { a ->
                val v = act.cueLine(card.optInt("i")) ?: return null
                val lay = v.layout ?: return null
                if (a.optInt(1) > lay.text.length) return null
                val at = IntArray(2).also(v::getLocationOnScreen)
                val row = lay.getLineForOffset(a.optInt(0))
                Rect(lay.getPrimaryHorizontal(a.optInt(0)).toInt(), lay.getLineTop(row), 0, lay.getLineBottom(lay.getLineForOffset(maxOf(0, a.optInt(1) - 1)))).apply { offset(at[0] + v.totalPaddingLeft, at[1] + v.totalPaddingTop) }
            } ?: return null
            return Rect(r).apply { offset(-me[0], -me[1]) }
        }

        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { x0 = e.rawX; y0 = e.rawY }
                MotionEvent.ACTION_UP -> if (Math.hypot((e.rawX - x0).toDouble(), (e.rawY - y0).toDouble()) < dp(12)) {
                    // 同一句的別的字：換成那個字；其他地方：收起來
                    if (cardEp == null || !open(card.optInt("i", -1), e.rawX, e.rawY)) closeCard()
                }
            }
            return true
        }
    }

    // ---- 字幕上的記號 ----

    /** 每句存過的是哪幾段；清單一變就重算 */
    private val marks = HashMap<Int, IntArray>()
    private var marksOf: Any? = null

    /** 第 i 句：存過的字畫底線，小卡選著的上底色 */
    fun paint(i: Int, s: SpannableStringBuilder) {
        val key = act.ep to brief.optLong("rev")
        if (marksOf != key) { marks.clear(); marksOf = key }
        val m = marks.getOrPut(i) { NativeNook.wordsHits(s.toString()) }
        for (k in 0 until m.size - 1 step 2) s.setSpan(Under(col(R.color.accent), dp(2)), m[k], m[k + 1], Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        if (layer == null || cardEp == null || card.optInt("i", -1) != i) return
        val r = card.optJSONArray("range") ?: return
        if (r.optInt(1) <= s.length) s.setSpan(BackgroundColorSpan(soft()), r.optInt(0), r.optInt(1), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
    }

    /** 存過的字：主色的底線，字本身照原來的顏色 */
    private class Under(private val c: Int, private val h: Int) : android.text.style.CharacterStyle() {
        override fun updateDrawState(p: TextPaint) { p.underlineColor = c; p.underlineThickness = h.toFloat() }
    }

    fun has(w: String): Boolean = NativeNook.wordsHits(w).isNotEmpty()

    /** 整張從單字庫拿掉；下面那條可以復原 */
    private fun take(id: Long) {
        val got = put(op("take").put("id", id))
        if (sel == id) { stopClip(); sel = null; edit = null }
        str(got, "toast")?.let { toast(it, str(got, "undo")) }
        push(); redraw()
    }

    /** 字表、聽力教材按「＋」：不開小卡，直接存 */
    fun add(op: JSONObject) {
        val got = put(op)
        str(got, "toast")?.let { toast(it, str(got, "undo")) }
        marks.clear(); push()
    }
    fun addWord(w: String) = add(op("add").put("w", w))
    fun addTerm(k: Int) = add(op("term").put("k", k))

    // ---- 「已加進單字庫」那條 ----

    private var bar: View? = null

    private fun toast(s: String, undo: String?) {
        bar?.let(act.root::removeView)
        val v = line(12).apply {
            background = act.round(CARD_R, act.tone("card")); elevation = dp(14).toFloat(); setPadding(dp(16), dp(6), dp(if (undo == null) 16 else 6), dp(6)); minimumHeight = dp(52)
            accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE
            addView(column().apply {
                addView(text(s, 15f, col(R.color.fg)))
                // 沒送成的別說得像存好了
                if (str(brief, "err") != null) held?.let { addView(small("$it，記在這台，會自己再送")) }
            }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            if (undo != null) addView(act.button("復原", false) { toast(put(op("unsave").put("undo", undo)).optString("toast"), null); push(); redraw() })
        }
        bar = v
        act.root.addView(v, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL))
        placeBar(v)
        act.ui.postDelayed({ if (bar === v) { bar = null; act.root.removeView(v) } }, if (undo == null) 6000 else 10_000) // 有「復原」的多留一下
    }

    private fun placeBar(v: View) {
        val p = v.layoutParams as FrameLayout.LayoutParams
        val up = act.barRoom() + dp(12)
        if (p.bottomMargin == up && p.leftMargin == dp(16)) return
        p.bottomMargin = up; p.leftMargin = dp(16); p.rightMargin = dp(16 + act.natW)
        v.layoutParams = p
    }

    // ---- 單字庫頁 ----

    /** 切在「字表」（牛津五千這些） */
    var dict = false
        private set
    private var sel: Long? = null
    private var edit: Edit? = null
    private var peek = false
    private var rows = JSONArray()

    private inner class Edit(val id: Long, val mine: String, val fill: Int) {
        val picked = HashSet<Int>()
        var ok: TextView? = null
        val box = input("自己寫意思", fill) { ready() }.apply { setText(mine); setSelection(mine.length) }
        /** 放字進 box 時也會叫到，那時 box 還沒好：先看按鈕在不在 */
        fun ready() { ok?.apply { isEnabled = picked.isNotEmpty() || box.text.trim().toString() != mine; alpha = if (isEnabled) 1f else .45f } }
    }

    private val box: EditText by lazy {
        EditText(act).apply {
            hint = "搜尋我的單字"; isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) { if (rows.length() > 0 || !e.isNullOrEmpty()) { find(JSONObject(see("page", 0, e.toString()))); findUp() } }
            })
        }
    }
    /** 鍵盤占掉半個畫面：搜尋框捲到最上面，找到的才看得到 */
    private fun findUp() { list.postDelayed({
        if (box.hasFocus() && box.isAttachedToWindow && act.bottomInset > dp(120)) {
            val (a, b) = IntArray(2).also(box::getLocationInWindow)[1] to IntArray(2).also(list::getLocationInWindow)[1]
            if (a - b > dp(12)) list.smoothScrollBy(a - b - dp(12), 200)
        }
    }, 100) }
    private val head by lazy { column() }
    private var none: View? = null
    private val list: ListView by lazy {
        ListView(act).apply {
            divider = null; clipToPadding = false; itemsCanFocus = true
            descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS // 頁首的搜尋框要拿得到焦點
            addHeaderView(head, null, false)
            adapter = Rows()
        }
    }

    private val open get() = brief.optBoolean("open")
    private val side get() = act.roomW >= 800

    /** 切到單字庫：拿清單；上次停在複習就接著 */
    fun opened() {
        brief = JSONObject(see("brief"))
        list.setSelection(0)
        if (dict) act.wantVocab()
        // 停在一半的也拿清單：別台刪掉、複習過的要拿掉
        if (open && JSONObject(see("review")).optInt("left") == 0) deal() else { if (open) act.render(); sync() }
    }

    /** 從別頁來複習：不停在字表 */
    fun mine() { dict = false }

    /** 按重新整理 */
    fun reload() { if (dict) act.loadVocab() else if (open) deal() else sync() }

    /** 給 Natasha 看的：我的單字，或複習中的那張（還沒翻面的不說意思） */
    fun seen() = JSONArray(see("seen"))

    fun canBack() = layer != null || onPage && (edit != null || open || sel != null)
    fun back() {
        when {
            layer != null -> closeCard()
            edit != null -> { edit = null; act.render() }
            open -> leave()
            sel != null -> choose(null)
        }
    }

    fun view(top: View): View {
        brief = JSONObject(see("brief"))
        if (open) return review()
        if (dict) return act.vocabView(top, tabs(null))
        val p = JSONObject(see("page", 0, box.text.toString()))
        val item = sel?.let(::one)
        if (item == null) sel = null
        if (item != null && !side) return withSong(item, act.keepPage("word-item-$sel", act.narrow(item(item, false))))
        val h = head
        h.removeAllViews()
        h.addView(top)
        val left = FrameLayout(act).apply {
            (list.parent as? ViewGroup)?.removeView(list)
            list.setPadding(0, 0, 0, dp(16)); addView(list)
        }
        p.optJSONObject("today")?.let { h.addView(today(it, p.optBoolean("no_more")), full().apply { setMargins(dp(16), 0, dp(16), dp(12)) }) }
        h.addView(tabs(p.optInt("n")))
        val err = str(p, "err")
        if (p.optInt("n") == 0) {
            rows = JSONArray(); none = null
            h.addView(when {
                p.optBoolean("known") -> tryOne(p.optString("try"))
                err != null && !listing -> act.blank(R.drawable.ic_book_open_text, "拿不到我的單字", err, act.button("再試一次", false) { sync() })
                else -> act.say("words", "載入中…") { sync() }
            })
            (list.adapter as android.widget.HeaderViewListAdapter).wrappedAdapter.let { (it as BaseAdapter).notifyDataSetChanged() }
            return left
        }
        str(p, "note")?.let { h.addView(small(it).apply { setPadding(dp(16), 0, dp(16), dp(8)) }) }
        h.addView(act.searchField(box), full().apply { setMargins(dp(16), 0, dp(16), dp(4)) })
        none = act.blank(R.drawable.ic_book_open_text, "沒有符合的單字").also(h::addView)
        find(p)
        if (item == null) return left
        return LinearLayout(act).apply {
            addView(left, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            addView(withSong(item, act.keepPage("word-item-$sel", item(item, true))), LinearLayout.LayoutParams(dp(360), MATCH_PARENT))
        }
    }

    private fun find(p: JSONObject) {
        rows = p.optJSONArray("rows") ?: JSONArray()
        none?.visibility = if (rows.length() == 0) View.VISIBLE else View.GONE
        (list.adapter as android.widget.HeaderViewListAdapter).wrappedAdapter.let { (it as BaseAdapter).notifyDataSetChanged() }
    }

    private fun tabs(n: Int?) = act.segments(listOf("mine" to "我的單字" + (n ?: JSONObject(see("page")).optInt("n")).let { if (it > 0) " $it" else "" }, "dict" to "字表"), if (dict) "dict" else "mine") {
        dict = it == "dict"; edit = null
        if (dict) act.wantVocab() else if (!asked) sync()
        act.render()
    }.apply { layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(12)) } }

    /** 今天要複習的 */
    private fun today(t: JSONObject, noMore: Boolean) = line(12).apply {
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(18), dp(12), dp(14), dp(12))
        addView(column().apply {
            addView(text(t.optString("title"), 17f, col(R.color.fg), true))
            addView(small(if (noMore) "沒有可以提前複習的了" else t.optString("hint")))
        }, rest())
        val go = str(t, "go")
        addView(if (go != null) act.button(go, true) { start() } else act.soft(if (dealing) "在拿…" else "再來 10 張") { more() }.apply { isEnabled = !dealing })
    }

    /** 還沒有字：一句可以點的例句，和真的要去哪裡存 */
    private fun tryOne(s: String) = act.blank(R.drawable.ic_book_open_text, "還沒有存過單字", "聽影音時，點正在播那句的字就能加進來。先點一個試試：", column(16).apply {
        gravity = Gravity.CENTER_HORIZONTAL
        addView(text("", 19f, col(R.color.fg)).apply {
            gravity = Gravity.CENTER; setLineSpacing(0f, 1.5f); movementMethod = LinkMovementMethod.getInstance(); highlightColor = act.tone("sel")
            text = SpannableStringBuilder(s).also { b ->
                for (m in Regex("[A-Za-z]+").findAll(s)) b.setSpan(object : ClickableSpan() {
                    override fun onClick(v: View) {
                        val l = (v as TextView).layout
                        val row = l.getLineForOffset(m.range.first)
                        word(m.value, v, Rect(l.getPrimaryHorizontal(m.range.first).toInt(), l.getLineTop(row), l.getPrimaryHorizontal(m.range.first).toInt(), l.getLineBottom(row)))
                    }
                    override fun updateDrawState(p: TextPaint) {} // 不要連結的顏色和底線
                }, m.range.first, m.range.last + 1, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            }
        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)) // 預設撐滿：會跟著下面的鈕一樣窄，字被切掉
        addView(act.soft("去挑一集來聽") { act.setStudy(0) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
    })

    private fun choose(id: Long?) { stopClip(); sel = id; edit = null; act.render() }

    private class Row(val word: TextView, val mean: TextView, val from: TextView, val n: TextView, val at: TextView, val del: View)

    private inner class Rows : BaseAdapter() {
        override fun getCount() = rows.length()
        override fun getItem(i: Int): JSONObject = rows.getJSONObject(i)
        override fun getItemId(i: Int) = i.toLong()
        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val v = old ?: line(12).apply {
                minimumHeight = dp(64); setPadding(dp(16), dp(8), dp(4), dp(8))
                fun one(size: Float, c: Int, bold: Boolean = false) = text("", size, col(c), bold).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
                val r = Row(one(16f, R.color.fg, true), one(14f, R.color.fg), one(13f, R.color.muted), small(""), small(""), act.iconButton(R.drawable.ic_trash, "從單字庫拿掉", size = 18) {})
                addView(column(2).apply {
                    addView(LinearLayout(act).apply { addView(r.word); addView(r.mean, rest().apply { leftMargin = dp(10) }) }) // 照字的底線對齊
                    addView(r.from)
                }, rest())
                addView(r.n); addView(r.at); addView(r.del, LinearLayout.LayoutParams(dp(48), dp(48)))
                tag = r
            }
            val (r, w) = v.tag as Row to getItem(i)
            r.word.text = w.optString("word")
            r.mean.text = means(w.optJSONArray("means"), "還沒有意思，點一下自己寫")
            r.mean.setTextColor(col(if ((w.optJSONArray("means")?.length() ?: 0) == 0) R.color.muted else R.color.fg))
            r.from.text = str(w, "from") ?: ""; r.from.visibility = if (w.isNull("from")) View.GONE else View.VISIBLE
            r.n.text = "${w.optInt("lines")} 句"; r.n.visibility = if (w.optInt("lines") > 1) View.VISIBLE else View.GONE
            r.at.text = w.optString("when")
            v.alpha = if (w.optBoolean("off")) .55f else 1f
            val id = w.optLong("id")
            v.background = if (id == sel && side) act.ripple(ROW_R, act.round(ROW_R, act.tone("sel"))) else act.ripple(ROW_R)
            v.setOnClickListener { hideKeys(box); choose(id) }
            r.del.contentDescription = "從單字庫拿掉：${w.optString("word")}"
            r.del.setOnClickListener { hideKeys(box); take(id) }
            return v
        }
    }

    private fun one(id: Long) = see("item", id).takeIf { it != "null" }?.let(::JSONObject)?.takeIf { it.has("id") }

    /** 單字的圖：載入、點開放大、拿不到再試跟對話裡的圖同一套；小卡裡矮一點 */
    private val figs by lazy { Figs(act, "單字的圖", "圖畫不出來", NativeNook::wordsFigure, { dp(if (layer != null) 120 else 240) }) { _, put -> put() } }

    /** o 的圖，或圖還在畫的那行；都沒有就不放 */
    private fun picture(box: LinearLayout, o: JSONObject) { o.optJSONObject("pic")?.let { box.addView(figs.view(it)) }; doing(box, o, "draw") }
    private fun doing(box: LinearLayout, o: JSONObject, what: String) { str(o, what)?.let { box.addView(small(it)) } }

    /** 一張卡的全部 */
    private fun item(i: JSONObject, side: Boolean): View = column(16).apply {
        val id = i.optLong("id")
        setPadding(dp(if (side) 8 else 16), dp(8), dp(16), dp(24))
        addView(line().apply {
            if (!side) addView(act.iconButton(R.drawable.ic_chevron_left, "回清單", col(R.color.fg)) { choose(null) }, LinearLayout.LayoutParams(dp(48), dp(48)).apply { leftMargin = -dp(12) })
            addView(column().apply {
                addView(pick(text(i.optString("word"), 24f, col(R.color.fg), true), null))
                i.optString("about").takeIf { it.isNotEmpty() }?.let { addView(small(it)) }
            }, rest())
            sound(i)?.let { addView(it) }
            if (side) addView(act.iconButton(R.drawable.ic_x, "收起來", size = 20) { choose(null) })
        })
        addView(meaning(i.getJSONObject("edit"), i.optJSONArray("means"), "還沒有意思", 17f))
        picture(this, i)
        i.optJSONObject("song")?.let { addView(song(it)) }
        val ls = i.optJSONArray("lines") ?: JSONArray()
        for (k in 0 until ls.length()) addView(sentence(ls.getJSONObject(k), true))
        val es = i.optJSONArray("examples") ?: JSONArray()
        if (es.length() > 0) addView(small("例句"))
        for (k in 0 until es.length()) addView(sentence(es.getJSONObject(k), true))
        doing(this, i, "write")
        addView(View(act).apply { setBackgroundColor(col(R.color.line)) }, full(1))
        addView(line().apply {
            addView(small(i.optString("next")), rest())
            val off = i.optBoolean("off")
            // 還沒送到後端的不能退出
            if (i.optBoolean("sent")) addView(act.button(if (off) "放回來複習" else "不再出", false) { put(op("retire").put("id", id).put("off", !off)); push(); act.render() }.apply { setTextColor(col(R.color.muted)) })
            addView(act.button("刪掉", false) { take(id) }.apply { setTextColor(col(R.color.muted)) })
        })
    }

    /** 單字歌：聽歌、誰做的、歌詞 */
    private fun song(s: JSONObject): View = column(8).apply {
        addView(songRow(s))
        clipNote(s)?.let { addView(small(it)) }
        addView(small(s.optString("about")))
        val ls = s.optJSONArray("lyrics") ?: JSONArray()
        for (k in 0 until ls.length()) ls.getJSONArray(k).let { l ->
            addView(column().apply { addView(pick(text(l.optString(0), 15f, col(R.color.fg)), s.optJSONObject("said"))); if (!l.isNull(1)) addView(pick(small(l.optString(1)), null)) })
        }
    }

    /** 聽歌和「ACE Music」（點了開它的網站）放同一排 */
    private fun songRow(s: JSONObject): View = line(8).apply {
        clipButton(s)?.let { addView(it) }
        s.optJSONObject("credit")?.let { addView(act.siteLink(it.optString("text"), it.optString("url"))) }
    }

    /** 歌在播：捲到哪都看得到誰做的（授權條件）、按得到停 */
    private fun withSong(i: JSONObject, page: View): View {
        val s = i.optJSONObject("song")?.takeIf { clip != null && clip?.text == it.optString("text") } ?: return page
        return column().apply {
            addView(page, full(0).apply { weight = 1f })
            addView(songRow(s).apply { setBackgroundColor(act.tone("card")); setPadding(dp(16), dp(4), dp(16), dp(4)) }, full())
        }
    }

    /** 意思，和「改意思」；改的時候換成挑意思、自己寫 */
    private fun meaning(e: JSONObject, means: JSONArray?, none: String, size: Float): View {
        val id = e.optLong("id")
        val now = edit?.takeIf { it.id == id } ?: return line(8).apply {
            addView(pick(text("", size, col(if ((means?.length() ?: 0) == 0) R.color.muted else R.color.fg)).apply { text = means(means, none); setLineSpacing(0f, 1.2f) }, null), rest())
            addView(act.soft(if (e.optString("zh").isEmpty()) "寫意思" else "改意思") { edit = Edit(id, e.optString("own"), if (open) R.color.bg else R.color.panel); act.render() })
        }
        return column().apply {
            val ss = e.optJSONArray("senses") ?: JSONArray()
            senses(this, ss, now.fill, { it in now.picked }) { k -> if (!now.picked.remove(k)) now.picked.add(k); act.render() }
            (now.box.parent as? ViewGroup)?.removeView(now.box)
            addView(now.box, full().apply { topMargin = dp(10) })
            addView(line().apply {
                addView(act.button("就用這個", true) { edited(now) }.also { now.ok = it })
                addView(act.button("取消", false) { hideKeys(now.box); edit = null; act.render() })
            }, full().apply { topMargin = dp(4) })
            now.ready()
        }
    }

    /** 存改好的意思：自己寫的優先；什麼都沒挑就不動 */
    private fun edited(e: Edit) {
        hideKeys(e.box); edit = null
        put(op("mean").put("id", e.id).put("picked", JSONArray(e.picked)).put("zh", e.box.text.toString()))
        push(); act.render()
    }

    private fun marked(l: JSONObject, size: Float) = text("", size, col(R.color.fg)).apply {
        setLineSpacing(0f, 1.25f)
        text = SpannableStringBuilder(l.optString("text")).also { b ->
            l.optJSONArray("at")?.let { b.setSpan(BackgroundColorSpan(soft()), it.optInt(0), it.optInt(1), Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) }
        }
    }

    /** 一句：字標出來、中譯、聽原句、（go）跳回那集、從哪來 */
    private fun sentence(l: JSONObject, go: Boolean): View = column(4).apply {
        addView(pick(marked(l, 16f), l.optJSONObject("said")))
        str(l, "zh")?.let { addView(pick(small(it), null)) }
        val vid = str(l, "vid").takeIf { go }
        if (l.optJSONArray("clip") != null || vid != null) addView(line(8).apply {
            clipButton(l)?.let { addView(it) }
            if (vid != null) addView(act.button("跳回那集", false) { act.openAt(vid, l.optString("place"), if (l.isNull("ms")) -1 else l.optLong("ms")) })
        })
        clipNote(l)?.let { addView(small(it)) }
        str(l, "source")?.let { addView(small(it)) }
    }

    // ---- 複習 ----

    private fun start() {
        val have = JSONObject(see("page")).optJSONObject("today")?.isNull("go") == false && JSONObject(see("review")).optInt("left") > 0
        stopClip(); edit = null; peek = false
        put(op("review")); push()
        if (have) { act.render(); listen() } else deal()
    }

    private fun more() { put(op("review")); push(); deal(10) }

    private fun leave() { stopClip(); edit = null; put(op("leave")); push(); sync() }

    private fun grade(g: String) {
        stopClip(); edit = null; peek = false
        put(op("grade").put("g", g)); push(); act.render(); listen()
    }

    /** 這張只考聽的：直接放 */
    private fun listen() {
        val r = JSONObject(see("review"))
        r.optJSONObject("card")?.takeIf { !r.optBoolean("shown") && it.optString("ask") == "listen" }?.optJSONObject("line")?.let { play(it) }
    }

    private fun review(): View {
        val r = JSONObject(see("review"))
        val left = r.optInt("left")
        val top = line(8).apply {
            setPadding(dp(4), dp(8), dp(8), dp(8))
            addView(act.iconButton(R.drawable.ic_chevron_left, "單字庫：先離開，下次從這張接著", col(R.color.fg)) { leave() })
            addView(LinearLayout(act).apply {
                background = act.round(2, col(R.color.line)); weightSum = maxOf(1, r.optInt("done") + left).toFloat()
                addView(View(act).apply { background = act.round(2, col(R.color.accent)) }, LinearLayout.LayoutParams(0, MATCH_PARENT, r.optInt("done").toFloat()))
            }, LinearLayout.LayoutParams(0, dp(4), 1f))
            if (left > 0 || !dealing && r.isNull("err")) addView(small("剩 $left 張"))
            val undo = r.optBoolean("undo")
            addView(act.iconButton(R.drawable.ic_rotate_ccw, "上一張：收回剛才按的", col(if (undo) R.color.fg else R.color.line)) { stopClip(); edit = null; put(op("undo")); push(); act.render() }.apply { isEnabled = undo })
        }
        val body = column(12).apply { setPadding(dp(16), 0, dp(16), dp(24)) }
        val c = r.optJSONObject("card")
        when {
            c != null -> { body.addView(face(c, r.optBoolean("shown"))); body.addView(answer(c, r.optBoolean("shown"))) }
            dealing -> body.addView(act.say("words", "載入中…") { deal() })
            !r.isNull("err") -> body.addView(act.blank(R.drawable.ic_layers, "拿不到今天的單字", r.optString("err"), act.button("再試一次", false) { deal() }))
            else -> body.addView(act.blank(R.drawable.ic_layers, "今天的做完了", r.optString("none"), line(8).apply {
                if (!r.optBoolean("no_more")) addView(act.soft("再來 10 張") { more() })
                addView(act.button("回單字庫", true) { leave() })
            }))
        }
        str(r, "wait")?.let { body.addView(small(it)) }
        // 換一張從頭；同一張翻面、轉向留在原地
        return act.keepPage("word-" + (c?.optString("key") ?: ""), act.narrow(column().apply { addView(top); addView(body) }))
    }

    private fun face(c: JSONObject, shown: Boolean) = column(14).apply {
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(18), dp(16), dp(18), dp(18))
        c.optString("head").takeIf { it.isNotEmpty() }?.let { addView(small(it)) }
        fun big(s: String) = text(s, 26f, col(R.color.fg), true)
        val l = c.optJSONObject("line")
        if (!shown) {
            addView(small(c.optString("prompt")))
            when (c.optString("ask")) {
                "cloze" -> { addView(text(c.optString("cloze"), 19f, col(R.color.fg)).apply { setLineSpacing(0f, 1.3f) }); str(c, "zh")?.let { addView(text(it, 15f, col(R.color.muted))) } }
                "listen" -> if (l != null) {
                    addView(line(8).apply {
                        clipButton(l)?.let { addView(it) }
                        if (!peek) addView(act.button("看句子", false) { peek = true; act.render() })
                    })
                    clipNote(l)?.let { addView(small(it)) }
                    if (peek) addView(marked(l, 19f))
                }
                else -> { addView(big(c.optString("heading"))); if (l != null) addView(marked(l, 18f)) }
            }
            return@apply
        }
        addView(line(8).apply {
            addView(column().apply { addView(big(c.optString("heading"))); str(c, "about")?.let { addView(small(it)) } }, rest())
            sound(c)?.let { addView(it) }
        })
        val e = c.optJSONObject("edit")
        if (e != null) addView(meaning(e, c.optJSONArray("means"), "還沒有意思，自己寫一個", 18f))
        else addView(text("", 18f, col(R.color.fg)).apply { text = means(c.optJSONArray("means"), "還沒有意思") })
        if (edit == null) str(c, "unpicked")?.let { addView(small(it)) }
        picture(this, c)
        val ls = c.optJSONArray("lines") ?: JSONArray()
        for (k in 0 until ls.length()) addView(sentence(ls.getJSONObject(k), false))
        doing(this, c, "write")
        str(c, "stuck")?.let { addView(text(it, 14f, col(R.color.warn))) }
    }

    /** 沒翻面只有「翻面」；翻了是三顆評分，下面寫下次什麼時候 */
    private fun answer(c: JSONObject, shown: Boolean): View {
        if (!shown) return act.button("翻面", true) { put(op("flip")); act.render() }.apply { layoutParams = full() }
        return column(4).apply {
            val gs = c.optJSONArray("grades") ?: JSONArray()
            addView(LinearLayout(act).apply {
                for (k in 0 until gs.length()) gs.getJSONArray(k).let { g ->
                    addView(column().apply {
                        addView(act.button(g.optString(1), g.optString(0) == "good") { grade(g.optString(0)) }.apply {
                            if (g.optString(0) != "good") background = android.graphics.drawable.InsetDrawable(act.ripple(24, act.round(24, act.tone("sel"))), 0, dp(3), 0, dp(3))
                            setPadding(0, 0, 0, 0)
                        }, full())
                        addView(small(if (g.isNull(2)) "" else g.optString(2)).apply { gravity = Gravity.CENTER }, full())
                    }, rest().apply { if (k > 0) leftMargin = dp(8) })
                }
            })
            str(c, "retire")?.let { addView(act.button(it, false) { grade("retire") }.apply { setTextColor(col(R.color.muted)); tooltipText = "記熟了、或對你沒用：之後不再出這張" }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { gravity = Gravity.END }) }
        }
    }

    // ---- 聽原句：就是那一集的那幾秒，用播影音的同一個播放器，不剪檔 ----

    private class Clip(val text: String, val play: String, val vid: String?, val from: Long, val to: Long, val speed: Float) {
        val since = SystemClock.elapsedRealtime()
        /** 真的開始出聲了 */
        var on = false
        /** 網址過期，重拿過一次 */
        var again = false
        var slow = false
    }
    private var clip: Clip? = null
    private var bad: Pair<String, String>? = null

    private fun clipButton(l: JSONObject): View? {
        if (l.optJSONArray("clip") == null) return null
        val on = clip?.text == l.optString("text")
        return act.soft(if (on) "停" else l.optString("play")) { play(l) }.apply {
            setCompoundDrawablesRelative(act.getDrawable(if (on) R.drawable.ic_pause_fill else R.drawable.ic_play_fill)!!.mutate().apply { setBounds(0, 0, dp(16), dp(16)); setTint(col(R.color.fg)) }, null, null, null)
            compoundDrawablePadding = dp(6)
        }
    }

    private fun clipNote(l: JSONObject): String? {
        val s = l.optString("text")
        return bad?.takeIf { it.first == s }?.second ?: clip?.takeIf { it.text == s && it.slow }?.let { "比平常久，還在載…" }
    }

    /** 播這句；正在播的就是它就停 */
    private fun play(l: JSONObject) {
        val same = clip?.text == l.optString("text")
        stopClip()
        val a = l.optJSONArray("clip")
        if (same || a == null || act.ep != null) return act.render()
        act.quietHer()
        val c = Clip(l.optString("text"), l.optString("play"), str(l, "vid"), a.optLong(1), a.optLong(2), act.speed)
        clip = c
        act.render()
        load(c, a.optString(0), str(l, "place"))
        act.ui.postDelayed(watch, 33)
    }

    private fun load(c: Clip, url: String, place: String?) = act.withCtl { p ->
        if (clip !== c) return@withCtl
        p.setPlaybackSpeed(1f)
        p.setMediaItem(MediaItem.Builder().setMediaId("clip:${c.from}").setUri(url).setMediaMetadata(MediaMetadata.Builder().setTitle(c.play).setArtist(place).build()).build(), c.from)
        p.prepare(); p.play()
    }

    private val watch = object : Runnable {
        override fun run() {
            val c = clip ?: return
            act.ctl?.takeIf { it.currentMediaItem?.mediaId == "clip:${c.from}" }?.let { p ->
                val e = p.playerError
                val ms = p.currentPosition
                when {
                    e != null && !c.again && c.vid != null -> {
                        c.again = true
                        p.clearMediaItems()
                        net(op("clip").put("vid", c.vid)) { j -> if (clip === c) str(j, "url")?.let { load(c, it, null) } ?: fail(c, j.optString("error")) }
                    }
                    e != null -> return fail(c, if (e.errorCode in PlaybackException.ERROR_CODE_IO_UNSPECIFIED until PlaybackException.ERROR_CODE_PARSING_CONTAINER_MALFORMED) "現在聽不到，連上網路再試" else "沒有播出來，再按一次")
                    // 念到句尾、放完了、被別的停掉了
                    c.on && (ms >= c.to || p.playbackState == Player.STATE_ENDED || !p.playWhenReady) -> { stopClip(); return act.render() }
                    p.isPlaying && ms + 700 >= c.from -> c.on = true
                }
            }
            if (!c.on && !c.slow && SystemClock.elapsedRealtime() - c.since >= SLOW) { c.slow = true; act.render() }
            if (c.on && c.slow) { c.slow = false; act.render() }
            act.ui.postDelayed(this, 33)
        }
    }

    private fun fail(c: Clip, why: String) { stopClip(); bad = c.text to why; act.render() }

    /** 停掉；沒在播就不動。開一集、換頁、離開 App 前叫 */
    fun stopClip() {
        act.ui.removeCallbacks(watch)
        bad = null
        val c = clip ?: return
        clip = null
        act.ctl?.run { stop(); clearMediaItems(); setPlaybackSpeed(c.speed) }
    }

    private companion object {
        /** 比平常久就說一聲；字典還在準備時隔這麼久再問 */
        const val SLOW = 8000L
        /** 選了字跳出的那排裡「講解」的編號 */
        const val EXPLAIN = 1471
    }
}
