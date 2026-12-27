package org.quarktech.qt

import android.graphics.Canvas
import android.graphics.DashPathEffect
import android.graphics.LinearGradient
import android.graphics.Paint
import android.graphics.Path
import android.graphics.RectF
import android.graphics.Shader
import android.graphics.Typeface

// common-chart 的 wire（common-chart src/render/wire.rs）畫到 Canvas：qt-app 的 K 線、靜態圖和 Nook 共用（#311）。
// 用法：painter.begin(canvas, skipTop = false); FrameReader.read(bytes, painter); painter.end()

fun face(weight: Int, mono: Boolean) = Typeface.create(if (mono) Typeface.MONOSPACE else Typeface.DEFAULT, weight, false)

// 量字（K 線、靜態圖共用）：sizePx 是 CSS 像素；回 {寬, ascent, descent}，ascent／descent 從 em 中線算（canvas textBaseline=middle）
fun wireMeasurer(): TextMeasurer {
    val paint = Paint(Paint.ANTI_ALIAS_FLAG)
    val bounds = android.graphics.Rect()
    return TextMeasurer { text, size, weight, mono ->
        paint.textSize = size; paint.typeface = face(weight, mono)
        val fm = paint.fontMetrics; val mid = (fm.ascent + fm.descent) / 2
        paint.getTextBounds(text, 0, text.length, bounds)
        floatArrayOf(paint.measureText(text), mid - bounds.top, bounds.bottom - mid)
    }
}

// 照 FrameReader 讀出來的 wire 畫在 Canvas（K 線、靜態圖共用）；onLw 收主圖的左軸寬（CSS 像素）
class CanvasPainter(private val dpr: Float, private val onLw: (Float) -> Unit = {}) : FrameReader.Painter {
        private lateinit var cv: Canvas
        private var skipTop = false
        private var skip = false
        private var saved = 0
        // 圖區寬高、右軸寬、時間軸高、左軸寬（螢幕像素）
        private var pw = 0f; private var ph = 0f; private var aw = 0f; private var ah = 0f; private var lwp = 0f
        private val path = Path()
        private val fill = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.FILL }
        private val line = Paint(Paint.ANTI_ALIAS_FLAG).apply { style = Paint.Style.STROKE }
        private val text = Paint(Paint.ANTI_ALIAS_FLAG)
        private val oval = RectF()

        // 主圖、副圖各一個 pane：上緣（螢幕像素）和那個 pane 整格時的版面（renderCursor 的版面是 0，沿用）
        private var y0 = 0f
        private var pane = -1
        private val layouts = ArrayList<FloatArray>()
        // 先還原上一輪留下的 save（整格讀完最後一層還開著；不還原，十字線那層會疊在副圖的位移上）
        fun begin(c: Canvas, skipTop: Boolean) { end(); cv = c; this.skipTop = skipTop; pane = -1 }
        override fun paneTop(top: Float) { y0 = top * dpr; pane++ }
        fun end() { while (saved > 0) { cv.restore(); saved-- } }

        override fun layout(paneW: Float, paneH: Float, priceAxisW: Float, timeAxisH: Float, leftAxisW: Float) {
            // renderCursor 的 layout 全 0：沿用整格那次這個 pane 的
            val l = if (paneW == 0f && paneH == 0f) layouts.getOrNull(pane) ?: return
                else floatArrayOf(paneW, paneH, priceAxisW, timeAxisH, leftAxisW).also { while (layouts.size <= pane) layouts.add(it); layouts[pane] = it }
            pw = l[0] * dpr; ph = l[1] * dpr; aw = l[2] * dpr; ah = l[3] * dpr; lwp = l[4] * dpr; if (pane == 0) onLw(l[4])
        }

        override fun layer(id: Int) {
            if (saved > 0) { cv.restore(); saved-- }
            skip = skipTop && id in intArrayOf(3, 4, 5, 7)
            // (原點 x, 裁切 x, y, 寬, 高)，跟電腦版 chart.rs 一樣
            val (ox, mx, y, w, hh) = when (id) {
                0, 3 -> listOf(lwp, lwp, 0f, pw, ph)
                1, 4 -> listOf(lwp + pw, lwp + pw, 0f, aw, ph)
                2, 5 -> listOf(lwp, lwp, ph, pw, ah)
                6, 7 -> listOf(0f, 0f, 0f, lwp, ph)
                else -> listOf(lwp, 0f, 0f, lwp + pw + aw, ph) // 8 疊層：膠囊、量價分布
            }
            cv.save(); saved++
            cv.clipRect(mx, y0 + y, mx + w, y0 + y + hh)
            cv.translate(ox, y0 + y)
        }

        override fun rect(x: Float, y: Float, w: Float, h: Float, argb: Int) { if (!skip) { fill.shader = null; fill.color = argb; cv.drawRect(x, y, x + w, y + h, fill) } }
        override fun clear(x: Float, y: Float, w: Float, h: Float) {} // 電腦版也不理（一張畫布，不是一層一張）
        override fun beginPath() { path.reset() }
        override fun moveTo(x: Float, y: Float) { path.moveTo(x, y) }
        override fun lineTo(x: Float, y: Float) { path.lineTo(x, y) }
        override fun roundRect(x: Float, y: Float, w: Float, h: Float, r: FloatArray) {
            path.addRoundRect(x, y, x + w, y + h, floatArrayOf(r[0], r[0], r[1], r[1], r[2], r[2], r[3], r[3]), Path.Direction.CW)
        }
        // shortcut: canvas arcTo（切線畫弧）Android Path 沒有，先畫直線到 (x1,y1)；common-chart 有用到再照 canvas 規格補
        override fun arcTo(x1: Float, y1: Float, x2: Float, y2: Float, r: Float) { path.lineTo(x1, y1) }
        override fun arc(x: Float, y: Float, r: Float, start: Float, end: Float, ccw: Boolean) =
            ellipse(x, y, r, r, 0f, start, end, ccw)
        override fun ellipse(cx: Float, cy: Float, rx: Float, ry: Float, rot: Float, start: Float, end: Float, ccw: Boolean) {
            oval.set(cx - rx, cy - ry, cx + rx, cy + ry)
            var sweep = Math.toDegrees((end - start).toDouble()).toFloat()
            if (ccw && sweep > 0) sweep -= 360f else if (!ccw && sweep < 0) sweep += 360f
            val m = if (rot != 0f) android.graphics.Matrix().apply { setRotate(Math.toDegrees(rot.toDouble()).toFloat(), cx, cy) } else null
            val p = if (m != null) Path() else path
            if (Math.abs(sweep) >= 360f) p.addOval(oval, Path.Direction.CW) else p.arcTo(oval, Math.toDegrees(start.toDouble()).toFloat(), sweep)
            if (m != null) { p.transform(m); path.addPath(p) }
        }
        override fun closePath() { path.close() }

        private fun stroker(width: Float, dash: FloatArray, cap: Int) = line.apply {
            strokeWidth = width
            pathEffect = if (dash.isEmpty()) null else DashPathEffect(if (dash.size % 2 == 1) dash + dash else dash, 0f)
            strokeCap = when (cap) { 1 -> Paint.Cap.ROUND; 2 -> Paint.Cap.SQUARE; else -> Paint.Cap.BUTT }
            // 圓頭的（手寫板的筆劃）轉角也圓
            strokeJoin = if (cap == 1) Paint.Join.ROUND else Paint.Join.MITER
        }
        override fun stroke(argb: Int, width: Float, dash: FloatArray, cap: Int) {
            if (skip) return
            stroker(width, dash, cap).apply { shader = null; color = argb }; cv.drawPath(path, line)
        }
        override fun fill(argb: Int) { if (!skip) { fill.shader = null; fill.color = argb; cv.drawPath(path, fill) } }
        override fun fillGradient(top: Float, bottom: Float, positions: FloatArray, colors: IntArray) {
            if (skip) return
            fill.shader = LinearGradient(0f, top, 0f, bottom, colors, positions, Shader.TileMode.CLAMP); cv.drawPath(path, fill); fill.shader = null
        }
        override fun strokeGradient(top: Float, bottom: Float, positions: FloatArray, colors: IntArray, width: Float, dash: FloatArray, cap: Int) {
            if (skip) return
            stroker(width, dash, cap).shader = LinearGradient(0f, top, 0f, bottom, colors, positions, Shader.TileMode.CLAMP)
            cv.drawPath(path, line); line.shader = null
        }
        override fun text(s: String, x: Float, y: Float, sizePx: Float, weight: Int, mono: Boolean, argb: Int, align: Int, baseline: Int, rotDeg: Float) {
            if (skip) return
            text.textSize = sizePx; text.typeface = face(weight, mono); text.color = argb
            text.textAlign = when (align) { 2 -> Paint.Align.RIGHT; 3 -> Paint.Align.CENTER; else -> Paint.Align.LEFT }
            val fm = text.fontMetrics
            val by = when (baseline) { 1 -> y - (fm.ascent + fm.descent) / 2; 2 -> y - fm.descent; else -> y }
            if (rotDeg == 0f) { cv.drawText(s, x, by, text); return }
            cv.save(); cv.rotate(rotDeg, x, y); cv.drawText(s, x, by, text); cv.restore()
        }
    }
