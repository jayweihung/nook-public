package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Canvas
import android.graphics.Paint
import android.os.SystemClock
import android.view.Gravity
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import org.json.JSONObject

/**
 * 英語聽力頁：播一句剪好的小檔時，頁面最下面浮出這一句的聲波圖（同電腦版 wiki/wave.rs、網頁 wikiWave）。
 * 看得到哪裡重、哪裡連在一起、哪裡停；點或拖到哪裡就從哪裡聽。直條 Rust 算好（nook_core::audio）。
 */
@SuppressLint("ViewConstructor")
internal class WaveBar(
    private val act: NookActivity,
    j: JSONObject,
    /** 從哪裡（0–1）開始聽 */
    private val seek: (Float) -> Unit,
    private val pause: (Boolean) -> Unit,
    close: () -> Unit,
) : LinearLayout(act) {
    private val bars = j.getJSONArray("wave").let { a -> FloatArray(a.length()) { a.getDouble(it).toFloat() } }
    private val secs = j.optDouble("secs", 0.0).toFloat().coerceAtLeast(.001f)
    // 播到哪照時鐘算：AudioTrack 一收尾就把播放位置歸零，最後那一小段問不到
    private var from = 0f
    private var since = SystemClock.uptimeMillis()
    private var on = true
    /** 按了暫停，喇叭停在那裡等 */
    private var held = false
    private var drag: Float? = null
    private val wave = Wave()
    private val time = act.text("", 12f, act.col(R.color.muted)).apply { gravity = Gravity.END; minWidth = act.dp(74) }
    private val play = act.iconButton(R.drawable.ic_pause_fill, "暫停", act.col(R.color.accent)) { toggle() }
    private val tick = object : Runnable {
        override fun run() {
            if (on && at() >= 1f) { from = 1f; on = false; face() }
            val s = "%.1f / %.1f 秒".format((drag ?: at()) * secs, secs)
            if (time.text.toString() != s) time.text = s
            wave.invalidate()
            if (on) postOnAnimation(this)
        }
    }

    init {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(act.dp(4), act.dp(4), act.dp(4), act.dp(4))
        background = act.round(CARD_R, act.tone("card")); elevation = act.dp(6).toFloat()
        isClickable = true // 點到空白處不要按到下面的頁
        addView(play)
        addView(wave, LinearLayout.LayoutParams(0, act.dp(56), 1f))
        addView(time, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = act.dp(8) })
        addView(act.iconButton(R.drawable.ic_x, "收起聲波圖", size = 18) { close() })
    }

    override fun onAttachedToWindow() { super.onAttachedToWindow(); redraw() }
    override fun onDetachedFromWindow() { removeCallbacks(tick); super.onDetachedFromWindow() }

    private fun redraw() { removeCallbacks(tick); tick.run() }
    private fun at() = if (on) (from + (SystemClock.uptimeMillis() - since) / 1000f / secs).coerceAtMost(1f) else from
    private fun face() {
        play.setImageResource(if (on) R.drawable.ic_pause_fill else R.drawable.ic_play_fill)
        (if (on) "暫停" else "播放這一句").let { play.contentDescription = it; play.tooltipText = it }
    }

    private fun go(p: Float) { from = p; since = SystemClock.uptimeMillis(); on = true; held = false; face(); seek(p); redraw() }

    private fun toggle() {
        when {
            on -> { from = at(); on = false; held = true; pause(true); face(); redraw() }
            held -> { since = SystemClock.uptimeMillis(); on = true; held = false; pause(false); face(); redraw() }
            else -> go(if (from >= 1f) 0f else from) // 播完了：從頭再聽一次
        }
    }

    private inner class Wave : View(act) {
        private val p = Paint(Paint.ANTI_ALIAS_FLAG)
        private val said = act.col(R.color.accent)
        private val rest = act.col(R.color.muted) and 0x73FFFFFF
        init { contentDescription = "這一句的聲波圖：點任何一處從那裡聽" }
        override fun onDraw(c: Canvas) {
            if (bars.isEmpty()) return
            val step = width.toFloat() / bars.size
            val here = drag ?: at()
            bars.forEachIndexed { i, v ->
                val h = maxOf(v * height, act.dp(2).toFloat())
                p.color = if ((i + .5f) / bars.size <= here) said else rest
                c.drawRoundRect(i * step, (height - h) / 2, i * step + maxOf(step * .66f, 1f), (height + h) / 2, step / 3, step / 3, p)
            }
        }
        @SuppressLint("ClickableViewAccessibility") // 讀螢幕的人用旁邊的播放鈕
        override fun onTouchEvent(e: MotionEvent): Boolean {
            val x = (e.x / width.coerceAtLeast(1)).coerceIn(0f, 1f)
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN, MotionEvent.ACTION_MOVE -> { parent.requestDisallowInterceptTouchEvent(true); drag = x; redraw() }
                MotionEvent.ACTION_UP -> { drag = null; go(x) }
                MotionEvent.ACTION_CANCEL -> { drag = null; redraw() }
            }
            return true
        }
    }
}
