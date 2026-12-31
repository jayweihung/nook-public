package org.quarktech.nook

import android.annotation.SuppressLint
import android.content.Context
import android.graphics.Bitmap
import android.view.MotionEvent
import android.widget.ImageView
import java.nio.ByteBuffer

/** 重點旁邊可以轉的立體模型（#1127）：畫法在 nook-jni 的 prop.rs。兩張輪流，畫面在用的那張不動 */
internal class Spin(val no: Int, private val side: Int, private val paint: (Int, Float, Float, ByteBuffer) -> Boolean = NativeNook::propDraw) {
    private val buf = ByteBuffer.allocateDirect(side * side * 4)
    private val two = Array(2) { Bitmap.createBitmap(side, side, Bitmap.Config.ARGB_8888) }
    private var next = 0
    /** 左右、上下轉到哪；一打開斜斜往下看，看得出是立體的 */
    var yaw = .6f
    var pitch = .35f

    /** 在 [Deep.DRAW] 叫；已經換掉是 null */
    fun draw(yaw: Float, pitch: Float): Bitmap? {
        if (!paint(no, yaw, pitch, buf)) return null
        buf.rewind()
        return two[next].also { it.copyPixelsFromBuffer(buf); next = 1 - next }
    }
}

/** 手指拖著轉；沒人碰不重畫 */
internal open class SpinView(ctx: Context) : ImageView(ctx) {
    var spin: Spin? = null
        set(v) { field = v; turn() }
    private var busy = false
    private var last = FloatArray(2)
    /** 一像素轉多少弧度：拖過整張大約半圈 */
    private val perPx = .012f / resources.displayMetrics.density

    /** 正在畫就等它畫完再畫最後那個角度 */
    private fun turn() {
        val s = spin ?: return
        if (busy) return
        busy = true
        val (y, p) = s.yaw to s.pitch
        Deep.DRAW.execute {
            val b = s.draw(y, p)
            post {
                busy = false
                if (spin !== s) return@post turn()
                if (b != null) setImageBitmap(b)
                if (y != s.yaw || p != s.pitch) turn()
            }
        }
    }

    protected fun roll(s: Spin, dx: Float, dy: Float) {
        s.yaw += dx * perPx
        s.pitch = (s.pitch + dy * perPx).coerceIn(-1.2f, 1.2f)
        turn()
    }

    @SuppressLint("ClickableViewAccessibility") // 點一下沒有動作，只有拖
    override fun onTouchEvent(e: MotionEvent): Boolean {
        val s = spin ?: return super.onTouchEvent(e)
        when (e.actionMasked) {
            // 手指在模型上：左右拖不翻頁、上下拖不捲
            MotionEvent.ACTION_DOWN -> parent.requestDisallowInterceptTouchEvent(true)
            MotionEvent.ACTION_MOVE -> roll(s, e.x - last[0], e.y - last[1])
        }
        last[0] = e.x; last[1] = e.y
        return true
    }
}
