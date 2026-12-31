package org.quarktech.pad

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.ColorStateList
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.RippleDrawable
import android.text.TextUtils
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.TextView
import org.quarktech.qt.CanvasPainter
import org.quarktech.qt.FrameReader
import java.util.UUID
import kotlin.math.abs
import kotlin.math.hypot
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * 手寫板（#1300）：上面一條把手（拖高低）、工具列、可以寫的紙。寫的在 Rust（[PadCore]），View 重建也還在。
 * 送、收起、清掉帳號由 App 決定。key：跟誰的對話；who：送給誰（「Natasha」「老師」），送出前看得到。
 */
@SuppressLint("ViewConstructor")
class PadView(ctx: Context, private val key: String, who: String, private val look: Look, tall: Int, private val on: On) : LinearLayout(ctx) {
    /** App 現在的顏色 */
    class Look(val fg: Int, val muted: Int, val accent: Int)

    interface On {
        /** 按了收起：寫的留著 */
        fun close()
        /** 寫了、清掉了、帶不帶變了：App 的送出鈕可能要換 */
        fun changed()
        /** App 自己在板子旁邊放送出鈕：工具列不寫「帶給誰」，換成放大鈕 */
        val plain: Boolean get() = false
        /** 放大、縮回來了：記著的話用 [big] 還原 */
        fun big(on: Boolean) {}
        /** 他拖成多高（dp）：App 記著，下次用 */
        fun tall(dp: Int)
    }

    private val den = resources.displayMetrics.density
    private fun dp(v: Int) = (v * den).roundToInt()
    private val name = if (who.first().code < 128) " $who" else who
    private var eraser = false
    /** 剛那一下寫不下 */
    private var full = false
    private var want = dp(tall)
    /** 鋪滿到輸入列上面 */
    var big = false
        set(v) { if (field != v) { field = v; requestLayout(); fill() } }

    /** App 給了整格（高度由外面定）：不用拖高、放大 */
    var fills = false
        set(v) { field = v; grip.visibility = if (v) GONE else VISIBLE; grow.visibility = grip.visibility; requestLayout() }

    private val grip = Grip()
    private val pen = key(R.drawable.pad_pen, "筆") { eraser = false }
    private val rub = key(R.drawable.pad_eraser, "橡皮擦：碰到的那一筆整筆擦掉") { eraser = true }
    private val undo = key(R.drawable.pad_undo, "退一筆") { PadCore.act(key, PadCore.UNDO) }
    private val clear = key(R.drawable.pad_trash, "全部清掉（按退一筆救得回你寫的）") { PadCore.act(key, PadCore.CLEAR); eraser = false }
    private val words = TextView(ctx).apply {
        textSize = 13f; maxLines = 2; ellipsize = TextUtils.TruncateAt.END
        gravity = Gravity.CENTER_VERTICAL or Gravity.END
        minHeight = dp(48); compoundDrawablePadding = dp(4); setPadding(dp(6), 0, dp(6), 0)
        setOnClickListener { PadCore.setOff(key, PadCore.state(key) and PadCore.OFF == 0); full = false; fill(); on.changed() }
    }
    private val grow = key(R.drawable.pad_grow, "放大，寫得下比較多") { big = !big; on.big(big) }
    private val paper = Paper()

    init {
        PadCore.open(key, UUID.randomUUID().toString())
        orientation = VERTICAL
        addView(grip, LayoutParams(LayoutParams.MATCH_PARENT, dp(20)))
        addView(LinearLayout(ctx).apply {
            gravity = Gravity.CENTER_VERTICAL
            for (b in listOf(pen, rub, undo, clear)) addView(b, LayoutParams(dp(44), dp(48)))
            // 字靠右、勾緊跟著字：外面那層佔滿，裡面照字寬
            addView(LinearLayout(ctx).apply { gravity = Gravity.END; addView(words, LayoutParams(LayoutParams.WRAP_CONTENT, LayoutParams.WRAP_CONTENT)) }, LayoutParams(0, LayoutParams.WRAP_CONTENT, 1f))
            if (on.plain) addView(grow, LayoutParams(dp(44), dp(48)))
            addView(key(R.drawable.pad_close, "收起手寫板（寫的留著）") { on.close() }, LayoutParams(dp(44), dp(48)))
            setPadding(dp(8), 0, dp(8), 0)
        }, LayoutParams(LayoutParams.MATCH_PARENT, LayoutParams.WRAP_CONTENT))
        addView(paper, LayoutParams(LayoutParams.MATCH_PARENT, 0, 1f))
        fill()
    }

    /** 筆還在紙上：這時不要拆掉重建 */
    val writing get() = paper.hand >= 0

    /** 她寫了（`hers`，捲到看得到）、送出了（「這句不帶」只管那一句）：重畫 */
    fun refresh(hers: Boolean = false) { if (hers) paper.show(true); paper.stale = true; paper.invalidate(); fill() }

    /** 最高佔六成：上面的對話、鍵盤出來時的輸入框都還看得到 */
    override fun onMeasure(ws: Int, hs: Int) {
        val room = if (MeasureSpec.getMode(hs) == MeasureSpec.UNSPECIFIED) Int.MAX_VALUE else MeasureSpec.getSize(hs)
        val h = if (fills && MeasureSpec.getMode(hs) == MeasureSpec.EXACTLY) room else if (room == Int.MAX_VALUE) want else if (big) max(dp(LOW), room - dp(UNDER)) else min(want, max(dp(LOW), min((room * .6f).toInt(), if (on.plain) room - dp(UNDER) else room))).coerceAtMost(room)
        super.onMeasure(ws, MeasureSpec.makeMeasureSpec(h, MeasureSpec.EXACTLY))
    }

    private fun key(icon: Int, tip: String, go: () -> Unit) = ImageView(context).apply {
        setImageResource(icon); scaleType = ImageView.ScaleType.CENTER
        contentDescription = tip; tooltipText = tip
        imageTintList = ColorStateList.valueOf(look.fg)
        background = RippleDrawable(ColorStateList.valueOf(look.fg and 0xffffff or 0x22000000), null, GradientDrawable().apply { cornerRadius = 10 * den; setColor(Color.WHITE) })
        setOnClickListener { full = false; go(); refresh(); on.changed() }
    }

    private fun fill() {
        val s = PadCore.state(key)
        val blank = s and PadCore.INK == 0; val off = s and PadCore.OFF != 0
        fun pick(v: ImageView, on: Boolean) {
            v.imageTintList = ColorStateList.valueOf(if (on) look.accent else look.fg)
            v.isSelected = on
        }
        pick(pen, !eraser); pick(rub, eraser)
        for ((v, ok) in listOf(undo to (s and PadCore.CAN_UNDO != 0), clear to !blank)) { pick(v, false); v.isEnabled = ok; v.alpha = if (ok) 1f else .35f }
        words.text = when { full -> "寫滿了，清掉再寫"; blank -> "寫好直接問，會帶給$name"; off -> "這句不帶"; else -> "帶給$name" }
        val c = if (blank || off) look.muted else look.accent
        words.setTextColor(c)
        words.isClickable = !blank
        words.visibility = if (on.plain && !full) INVISIBLE else VISIBLE
        grow.setImageResource(if (big) R.drawable.pad_shrink else R.drawable.pad_grow)
        grow.contentDescription = if (big) "縮回來" else "放大，寫得下比較多"
        grow.tooltipText = grow.contentDescription
        val mark = if (blank || full) null else context.getDrawable(if (off) R.drawable.pad_skip else R.drawable.pad_check)!!.mutate().apply { setTint(c); setBounds(0, 0, dp(16), dp(16)) }
        words.setCompoundDrawablesRelative(mark, null, null, null)
    }

    /** 拖著改板子高低 */
    private inner class Grip : View(context) {
        private val ink = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = look.muted; alpha = 120 }
        private var y0 = 0f; private var h0 = 0
        init { contentDescription = "上下拖，改手寫板高低" }
        override fun onDraw(c: Canvas) { val x = width / 2f; val y = height / 2f; c.drawRoundRect(x - 16 * den, y - 2 * den, x + 16 * den, y + 2 * den, 2 * den, 2 * den, ink) }
        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { parent.requestDisallowInterceptTouchEvent(true); y0 = e.rawY; h0 = this@PadView.height }
                MotionEvent.ACTION_MOVE -> { if (big) { big = false; on.big(false) }; want = max(dp(LOW), (h0 + y0 - e.rawY).toInt()); this@PadView.requestLayout() }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> { want = this@PadView.height; on.tall((want / den).roundToInt()) }
            }
            return true
        }
    }

    /** 寫字的地方。寫好的先畫成一張圖，寫的時候只重畫正在寫的那一筆，字才跟得上筆尖 */
    private inner class Paper : View(context) {
        var stale = true
        private var kept: Bitmap? = null
        private val painter = CanvasPainter(den)
        private val hint = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = look.muted; textSize = 13 * resources.displayMetrics.scaledDensity; textAlign = Paint.Align.CENTER }
        private val bar = Paint(Paint.ANTI_ALIAS_FLAG).apply { color = look.muted; alpha = 110 }
        /** 捲到哪（像素） */
        private var top = 0f
        /** 她寫的時候還沒排版：排好再捲過去 */
        private var late = false
        /** 用過筆：之後手指只管捲，手掌碰到不會畫出東西 */
        private var stylus = false
        /** 在寫的那一指；-1 沒在寫 */
        var hand = -1
            private set
        private var from = 0f to 0f; private var gone = 0f
        private var scrolling = false; private var lastY = 0f

        private val w get() = width / den
        private fun most() = max(0f, PadCore.height(key, w) * den - height)

        override fun onSizeChanged(nw: Int, nh: Int, ow: Int, oh: Int) {
            stale = true; kept = null
            top = if (nw > 0) top.coerceIn(0f, most()) else 0f
            // 鍵盤出來、拖矮了：最後寫的那一行還看得到
            if (nh < oh) show(false)
            if (late && nw > 0) { late = false; post { show(true) } }
            // 從邊邊寫起不要變成返回手勢（系統一邊最多讓 200dp）
            systemGestureExclusionRects = listOf(Rect(0, 0, nw, nh))
        }

        fun show(hers: Boolean) {
            if (width == 0) late = late || hers
            if (width == 0 || hand >= 0) return
            // 她寫的放不下：板子先長高（照樣最多六成），不記成他拖的高度
            val more = if (hers) (PadCore.hersTall(key, w) * den).toInt() - height else 0
            if (more > 0) { want = this@PadView.height + more; this@PadView.requestLayout(); post { follow(true) } } else follow(hers)
        }

        private fun follow(hers: Boolean) {
            if (hand >= 0) return
            top = (PadCore.reveal(key, w, top / den, height / den, hers) * den).coerceIn(0f, most())
            stale = true; invalidate()
        }

        private fun paint(c: Canvas, still: Boolean) {
            val b = PadCore.draw(key, w, den, look.fg, look.accent, still) ?: return
            c.save(); c.translate(0f, -top)
            painter.begin(c, false); FrameReader.read(b, painter); painter.end()
            c.restore()
        }

        override fun onDraw(c: Canvas) {
            if (width == 0 || height == 0) return
            val b = kept ?: Bitmap.createBitmap(width, height, Bitmap.Config.ARGB_8888).also { kept = it; stale = true }
            if (stale) { stale = false; b.eraseColor(Color.TRANSPARENT); paint(Canvas(b), true) }
            c.drawBitmap(b, 0f, 0f, null)
            if (hand >= 0) paint(c, false)
            if (PadCore.state(key) and PadCore.INK == 0 && hand < 0) c.drawText("用手指或筆寫，兩指上下捲", width / 2f, height / 2f, hint)
            val more = most()
            // 內容本來就多留一截接著寫：寫過了才看得到捲到哪
            if (more > 0 && scrolling) { val k = height / (height + more); val y = top * k; c.drawRoundRect(width - 5 * den, y, width - 2 * den, y + height * k, 2 * den, 2 * den, bar) }
        }

        private fun start(e: MotionEvent, i: Int) {
            parent.requestDisallowInterceptTouchEvent(true)
            requestUnbufferedDispatch(e)
            hand = e.getPointerId(i); from = e.getX(i) to e.getY(i); gone = 0f; scrolling = false
            val rub = eraser || e.getToolType(i) == MotionEvent.TOOL_TYPE_ERASER || e.buttonState and MotionEvent.BUTTON_STYLUS_PRIMARY != 0
            full = !PadCore.down(key, e.getX(i) / den, (e.getY(i) + top) / den, e.eventTime, w, rub)
            if (rub) stale = true
            invalidate(); fill()
        }

        private fun stop(what: Int) {
            if (hand < 0) return
            hand = -1
            PadCore.act(key, what)
            stale = true; invalidate(); fill(); on.changed()
        }

        private fun mid(e: MotionEvent, skip: Int = -1): Float { val y = (0 until e.pointerCount).filter { it != skip }.map { e.getY(it) }; return y.sum() / max(1, y.size) }

        private fun pen(e: MotionEvent, i: Int) = e.getToolType(i).let { it == MotionEvent.TOOL_TYPE_STYLUS || it == MotionEvent.TOOL_TYPE_ERASER }

        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            val i = e.actionIndex
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> {
                    if (pen(e, 0)) stylus = true
                    if (stylus && !pen(e, 0)) { parent.requestDisallowInterceptTouchEvent(true); scrolling = true; lastY = e.y } else start(e, 0)
                }
                MotionEvent.ACTION_POINTER_DOWN -> when {
                    pen(e, i) -> { stylus = true; stop(PadCore.CANCEL); start(e, i) }
                    // 剛碰到就多一指是要捲；已經在寫了，多碰到的不理
                    hand >= 0 && !stylus && gone < 24 * den -> { stop(PadCore.CANCEL); scrolling = true; lastY = mid(e) }
                    else -> lastY = mid(e)
                }
                MotionEvent.ACTION_MOVE -> {
                    val at = e.findPointerIndex(hand)
                    if (hand >= 0 && at >= 0) {
                        val n = e.historySize
                        // 每一點自己的時間：筆畫粗細看快慢，合併在一起送來的也要對
                        val xy = FloatArray(n * 3 + 3) { k ->
                            val h = k / 3
                            when (k % 3) {
                                0 -> (if (h < n) e.getHistoricalX(at, h) else e.getX(at)) / den
                                1 -> ((if (h < n) e.getHistoricalY(at, h) else e.getY(at)) + top) / den
                                else -> if (h < n) (e.eventTime - e.getHistoricalEventTime(h)).toFloat() else 0f
                            }
                        }
                        gone = max(gone, hypot(e.getX(at) - from.first, e.getY(at) - from.second))
                        if (PadCore.drag(key, xy, e.eventTime, w)) {
                            // 擦掉了幾筆：寫好的那張要重畫
                            if (eraser || e.getToolType(at) == MotionEvent.TOOL_TYPE_ERASER || e.buttonState and MotionEvent.BUTTON_STYLUS_PRIMARY != 0) stale = true
                            invalidate()
                        }
                    } else if (scrolling) {
                        val y = mid(e); val to = (top + lastY - y).coerceIn(0f, most()); lastY = y
                        if (abs(to - top) > .1f) { top = to; stale = true; invalidate() }
                    }
                }
                MotionEvent.ACTION_POINTER_UP -> if (e.getPointerId(i) == hand) stop(PadCore.UP) else lastY = mid(e, i)
                MotionEvent.ACTION_UP -> { stop(PadCore.UP); if (scrolling) { scrolling = false; invalidate() } }
                // 系統收走（來電、切換 App、手掌）：這筆不算
                MotionEvent.ACTION_CANCEL -> { stop(PadCore.CANCEL); if (scrolling) { scrolling = false; invalidate() } }
            }
            return true
        }
    }

    companion object {
        /** 最矮（dp）：工具列加一兩行字 */
        private const val LOW = 170
        /** 放大時下面留給送出那排、輸入列（dp） */
        private const val UNDER = 206
    }
}
