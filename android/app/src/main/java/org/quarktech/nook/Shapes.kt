package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.util.LruCache
import android.view.MotionEvent
import android.view.ViewConfiguration
import android.view.ViewGroup
import org.json.JSONArray
import java.nio.ByteBuffer
import kotlin.math.abs
import kotlin.math.min

/** 一個最大多大、最小多寬（再窄就排成兩排）、中間隔多少；同電腦版 shapes.rs */
private const val SIDE = 200
private const val LEAST = 104
private const val GAP = 8

/** 回答裡的零件立體圖（#1497）：電路符號上面一排，跟下面的符號一欄對一欄；窄了排成兩排 */
@SuppressLint("ViewConstructor")
internal class ShapeRow(private val act: NookActivity, shapes: JSONArray) : ViewGroup(act) {
    private var cols = 1
    private var side = 0

    init {
        for (i in 0 until shapes.length()) shapes.optJSONObject(i)?.let { addView(ShapeView(act, it.optString("piece"), it.optString("name"))) }
    }

    override fun onMeasure(ws: Int, hs: Int) {
        val w = MeasureSpec.getSize(ws)
        val gap = act.dp(GAP)
        cols = if (childCount > 2 && (w + gap) / childCount - gap < act.dp(LEAST)) 2 else maxOf(1, childCount)
        side = min((w + gap) / cols - gap, act.dp(SIDE)).coerceAtLeast(0)
        val s = MeasureSpec.makeMeasureSpec(side, MeasureSpec.EXACTLY)
        for (i in 0 until childCount) getChildAt(i).measure(s, s)
        val rows = (childCount + cols - 1) / cols
        setMeasuredDimension(w, rows * side + maxOf(0, rows - 1) * gap)
    }

    override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
        val gap = act.dp(GAP)
        val each = (width + gap) / cols - gap
        for (i in 0 until childCount) {
            val x = i % cols * (each + gap) + (each - side) / 2
            val y = i / cols * (side + gap)
            getChildAt(i).layout(x, y, x + side, y + side)
        }
    }
}

/** 一個零件。沒人碰是一張畫好的圖；左右拖才開始轉（上下拖照樣捲對話），一次只有手上那個開著 */
@SuppressLint("ViewConstructor")
private class ShapeView(private val act: NookActivity, private val piece: String, name: String) : SpinView(act) {
    private val slop = ViewConfiguration.get(act).scaledTouchSlop
    private var from = FloatArray(2)
    private var turning = false

    init {
        contentDescription = "$name，左右拖著可以轉"
        background = act.round(ROW_R, NativeNook.propPaper())
        clipToOutline = true
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        super.onSizeChanged(w, h, ow, oh)
        if (w <= 0 || spin != null) return
        val key = "$w $piece"
        STILL[key]?.let { return setImageBitmap(it) }
        Deep.DRAW.execute {
            val got = STILL[key] ?: still(w)?.also { STILL.put(key, it) } ?: return@execute
            post { if (spin == null && width == w) setImageBitmap(got) }
        }
    }

    private fun still(side: Int): Bitmap? {
        val buf = ByteBuffer.allocateDirect(side * side * 4)
        if (!NativeNook.shapeStill(piece, side, buf)) return null
        buf.rewind()
        return Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888).also { it.copyPixelsFromBuffer(buf) }
    }

    /** 抓住了：還是手上那個就接著轉，不然重新開（角度留著）。開和畫排在同一條執行緒，先開好才畫 */
    private fun take(): Spin {
        spin?.takeIf { it.no == held }?.let { return it }
        val (no, side) = NativeNook.shapeNext() to width
        held = no
        Deep.DRAW.execute { NativeNook.shapeOpen(no, piece, side) }
        return Spin(no, side, NativeNook::shapeDraw).also { s -> spin?.let { s.yaw = it.yaw; s.pitch = it.pitch }; spin = s }
    }

    @SuppressLint("ClickableViewAccessibility") // 點一下沒有動作，只有拖
    override fun onTouchEvent(e: MotionEvent): Boolean {
        val dx = e.x - from[0]; val dy = e.y - from[1]
        when (e.actionMasked) {
            MotionEvent.ACTION_DOWN -> turning = false
            MotionEvent.ACTION_MOVE -> {
                if (!turning && (abs(dx) < slop || abs(dx) < abs(dy))) return true
                if (!turning) { turning = true; parent.requestDisallowInterceptTouchEvent(true) }
                roll(take(), dx, dy)
            }
        }
        from[0] = e.x; from[1] = e.y
        return true
    }

    private companion object {
        /** 畫好的，同一種零件只畫一次 */
        val STILL = LruCache<String, Bitmap>(24)
        var held = -1
    }
}
