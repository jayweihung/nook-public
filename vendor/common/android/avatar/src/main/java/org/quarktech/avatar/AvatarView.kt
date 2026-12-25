package org.quarktech.avatar

import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.RectF
import android.graphics.Shader
import android.view.View
import java.nio.ByteBuffer

/**
 * 右下角的人物（從 Nook 的 Figure 來）：去背的上半身，沒有框，背後一圈主色的光淡到邊緣就沒了；胸口以下切在下緣外。
 * 還沒畫好、拿不到模型是圓裡一個字 [name]。看不到（收起、App 到背景）就停下來不畫。
 * [draw] 在畫圖執行緒叫：把新的一幀（[W]×[H]，預乘 alpha 的 RGBA）寫進 buffer。回 1 寫好了、0 還沒有新的、-1 現在沒有人物（停下，下次看得到再問）
 */
class AvatarView(ctx: Context, private val name: String, private val accent: Int, private val draw: (ByteBuffer) -> Int) : View(ctx) {
    private val p = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
    private val glow = Paint(Paint.ANTI_ALIAS_FLAG).apply { alpha = 50 }
    private val at = RectF()
    private var bmp: Bitmap? = null
    private var loop: Loop? = null

    override fun onVisibilityAggregated(seen: Boolean) {
        super.onVisibilityAggregated(seen)
        loop?.on = false
        loop = if (seen) Loop().also { it.start() } else null
    }

    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
        val fh = h * 2.3f // 只露頭和肩膀：框很小，臉要夠大才看得出表情
        at.set((w - fh * 2 / 3) / 2, 0f, (w + fh * 2 / 3) / 2, fh)
        if (w > 0 && h > 0) glow.shader = RadialGradient(w / 2f, h / 2f, minOf(w, h) / 2f, accent, accent and 0xFFFFFF, Shader.TileMode.CLAMP)
    }

    override fun onDraw(c: Canvas) {
        c.drawRect(0f, 0f, width.toFloat(), height.toFloat(), glow)
        bmp?.let { c.drawBitmap(it, null, at, p); return }
        val r = minOf(width, height) * 0.225f
        p.color = (accent and 0xFFFFFF) or (36 shl 24)
        c.drawCircle(width / 2f, height / 2f, r, p)
        p.color = accent; p.textSize = r * 0.8f; p.textAlign = Paint.Align.CENTER
        c.drawText(name, width / 2f, height / 2f + r * 0.28f, p)
    }

    /** 兩張輪流：畫面上那張不改 */
    private inner class Loop : Thread("avatar") {
        @Volatile var on = true
        @Volatile private var waiting = false
        override fun run() {
            val buf = ByteBuffer.allocateDirect(W * H * 4)
            val pair = Array(2) { Bitmap.createBitmap(W, H, Bitmap.Config.ARGB_8888) }
            var k = 0
            while (on) {
                val r = if (waiting) 0 else draw(buf)
                if (r < 0) { show(null); return }
                if (r > 0) {
                    buf.rewind(); pair[k].copyPixelsFromBuffer(buf)
                    show(pair[k]); k = 1 - k
                }
                sleep(16)
            }
        }
        private fun show(b: Bitmap?) {
            waiting = true
            post { if (loop === this) { bmp = b; invalidate() }; waiting = false }
        }
    }

    companion object {
        /** 畫布（像素），2:3 */
        const val W = 534
        const val H = 801
    }
}
