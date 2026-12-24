package org.quarktech.nook

import android.content.Context
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.hardware.Sensor
import android.hardware.SensorEvent
import android.hardware.SensorEventListener
import android.hardware.SensorManager
import android.os.SystemClock
import android.util.Log
import android.view.Surface
import android.view.View
import android.widget.ImageView
import java.nio.ByteBuffer
import java.util.concurrent.Executors
import kotlin.math.abs

/** 開場圖的景深（#1127）：圖和深度圖的像素交給 nook-jni 的 deep.rs，照傾斜多少畫。兩張輪流，畫面在用的那張不動 */
internal class Deep private constructor(val no: Int, private val w: Int, private val h: Int) {
    private val buf = ByteBuffer.allocateDirect(w * h * 4)
    private val two = Array(2) { Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888) }
    private var next = 0

    /** 在 [DRAW] 叫；已經換張是 null */
    fun draw(x: Float, y: Float): Bitmap? {
        val t = SystemClock.elapsedRealtimeNanos()
        if (!NativeNook.deepDraw(no, x, y, buf)) return null
        ms += (SystemClock.elapsedRealtimeNanos() - t) / 1e6
        if (++frames == 100) { Log.i("nook", "景深 ${w}x$h 每張 ${"%.1f".format(ms / frames)} ms"); frames = 0; ms = 0.0 }
        buf.rewind()
        return two[next].also { it.copyPixelsFromBuffer(buf); next = 1 - next }
    }

    private var ms = 0.0
    private var frames = 0

    companion object {
        private const val WIDE = 720
        val DRAW = Executors.newSingleThreadExecutor { Thread(it, "nook-deep") }

        /** no 先在 UI 執行緒領好（deepNext）。要一點時間，不要在 UI 執行緒叫；壞檔、兩張尺寸不一樣、又領了新的是 null */
        fun open(no: Int, pic: Bitmap, depth: ByteArray): Deep? {
            val d = BitmapFactory.decodeByteArray(depth, 0, depth.size) ?: return null
            if (d.width != pic.width || d.height != pic.height) return null
            // 縮小再畫：黑板上本來就沒這麼大，點少一半才跟得上手
            val (w, h) = if (pic.width <= WIDE) pic.width to pic.height else WIDE to pic.height * WIDE / pic.width
            fun px(a: Bitmap): ByteBuffer {
                val b = Bitmap.createScaledBitmap(a, w, h, true)
                val c = if (b.config == Bitmap.Config.ARGB_8888) b else b.copy(Bitmap.Config.ARGB_8888, false)
                return ByteBuffer.allocateDirect(c.width * c.height * 4).also(c::copyPixelsToBuffer)
            }
            return if (NativeNook.deepOpen(no, w, h, pic.width, px(pic), px(d))) Deep(no, w, h) else null
        }
    }
}

/** 有 [deep] 就跟著手機傾斜偏一點；拿著不動會慢慢回正，不動就不重畫。看不到時不聽感測器 */
internal class DeepView(ctx: Context) : ImageView(ctx), SensorEventListener {
    var deep: Deep? = null
        set(v) { field = v; listen(isAttachedToWindow && windowVisibility == View.VISIBLE) }
    private val sensors = ctx.getSystemService(SensorManager::class.java)
    private var on = false
    private var busy = false
    /** 平常拿著的角度（慢慢跟上）、畫到哪 */
    private var rest: FloatArray? = null
    private val at = FloatArray(2)

    override fun onWindowVisibilityChanged(v: Int) { super.onWindowVisibilityChanged(v); listen(v == View.VISIBLE) }
    override fun onDetachedFromWindow() { listen(false); super.onDetachedFromWindow() }

    private fun listen(want: Boolean) {
        if (want && deep != null && !on) {
            val s = sensors.getDefaultSensor(Sensor.TYPE_GRAVITY) ?: sensors.getDefaultSensor(Sensor.TYPE_ACCELEROMETER) ?: return
            rest = null
            on = sensors.registerListener(this, s, SensorManager.SENSOR_DELAY_GAME)
        } else if (!want && on) { sensors.unregisterListener(this); on = false }
    }

    override fun onAccuracyChanged(s: Sensor?, n: Int) = Unit

    override fun onSensorChanged(e: SensorEvent) {
        val (gx, gy) = e.values[0] to e.values[1]
        // 感測器照機身的方向，換成畫面的方向
        val g = when (display?.rotation) {
            Surface.ROTATION_90 -> floatArrayOf(-gy, gx)
            Surface.ROTATION_180 -> floatArrayOf(-gx, -gy)
            Surface.ROTATION_270 -> floatArrayOf(gy, -gx)
            else -> floatArrayOf(gx, gy)
        }
        val r = rest ?: g.clone().also { rest = it }
        val d = deep ?: return
        var far = false
        for (i in 0..1) {
            r[i] += (g[i] - r[i]) * .01f
            // 歪 15 度左右就到底
            val step = (((g[i] - r[i]) / 2.5f).coerceIn(-1f, 1f) - at[i]) * .2f
            if (busy || abs(step) < .002f) continue
            at[i] += step; far = true
        }
        if (!far || busy) return
        busy = true
        val (x, y) = at[0] to -at[1]
        Deep.DRAW.execute {
            val b = d.draw(x, y)
            post { busy = false; if (b != null && deep === d) setImageBitmap(b) }
        }
    }
}
