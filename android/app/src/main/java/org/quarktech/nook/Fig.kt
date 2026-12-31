package org.quarktech.nook

import android.annotation.SuppressLint
import android.app.Dialog
import android.content.Context
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Matrix
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.Drawable
import android.util.LruCache
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.ViewTreeObserver
import android.view.Window
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import org.json.JSONObject
import java.nio.ByteBuffer
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/** 後端的圖照黑板的粉筆色畫好了：墊在圖底下的深色（同 nook-core look.rs 的 CHALKBOARD） */
internal const val CHALKBOARD = 0xFF12202B.toInt()
/** 對話裡的圖解到這麼大（攤開也夠清楚）；放大看時再要大一點的 */
private const val WIDE = 1600
private const val TALL = 1200
private const val BIG = 3000

/**
 * 回答裡的圖（#778）：Natasha 的對話和老師的舉手共用。圖在背景拿，快捲到才拿、捲遠了放掉，
 * 留著的有上限；整串重排時從留著的拿。照 key 認是哪一張（同一則邊寫邊換、寫完存好都不會弄混）。只在主執行緒叫。
 *
 * load：key 那張圖（空的是沒有這張，null 是這次拿不到）；tall：最高多少像素；
 * lost：沒有這張時寫什麼，null 是整塊收掉；put：圖到了要放進那一塊時，由畫面決定怎麼不把正在看的推走
 */
internal class Figs(
    private val act: NookActivity,
    private val name: String,
    private val lost: String?,
    private val load: (Long, Int, Int) -> ByteArray?,
    private val tall: () -> Int,
    private val put: (View, () -> Unit) -> Unit,
) {
    private val kept = object : LruCache<Long, Bitmap>((Runtime.getRuntime().maxMemory() / 8 / 1024).toInt()) {
        override fun sizeOf(key: Long, value: Bitmap) = value.allocationByteCount / 1024 + 1
    }
    /** 圖放掉了也記得寬高比：位子留著，捲回來時字不會跳 */
    private val ratios = HashMap<Long, Float>()
    private val busy = HashSet<Long>()
    private val none = HashSet<Long>()
    private val missed = HashSet<Long>()
    /** 現在在畫面上的那幾塊：晚到的圖照 key 放，不會放到別則下面 */
    private val cards = LinkedHashSet<Card>()
    /** 換帳號、換課加一：晚回來的丟掉 */
    private var epoch = 0
    private var zoom: Dialog? = null

    /** 圖都不要了；開著放大看的那張留著（老師自己翻頁時不要關掉他正在看的） */
    fun forget() { epoch++; kept.evictAll(); ratios.clear(); busy.clear(); none.clear(); missed.clear() }
    fun close() { zoom?.dismiss() }
    /** 上次沒拿到的再拿一次 */
    fun again() = missed.clear()
    /** 能放多高變了 */
    fun fit() = cards.forEach { it.img.requestLayout() }

    /** 一則的圖那一塊；j 有 key、what、link、paint */
    fun view(j: JSONObject): View = Card(j)

    private inner class Card(j: JSONObject) : LinearLayout(act), ViewTreeObserver.OnPreDrawListener {
        val key = j.optLong("key")
        private val what = act.str(j, "what")
        private val link = act.str(j, "link")
        private val paint = j.optBoolean("paint")
        val img = FigView(act, tall, paint).apply {
            contentDescription = what ?: name
            setOnClickListener { zoom(key, what, paint, drawable) }
        }
        private val hint = act.text("", 13f, act.col(R.color.muted)).apply {
            setPadding(0, act.dp(8), 0, act.dp(8))
            setOnClickListener { if (missed.remove(key)) { fill(); invalidate() } }
        }
        private val told = act.text(what ?: "看出處", 13f, act.col(if (link != null) R.color.accent else R.color.muted)).apply {
            if (link == null) { setPadding(0, act.dp(4), 0, act.dp(4)); return@apply }
            gravity = Gravity.CENTER_VERTICAL; minHeight = act.dp(48); background = act.ripple(ROW_R)
            setOnClickListener { act.openSpot(link) }
        }

        init {
            orientation = VERTICAL
            setPadding(0, act.dp(8), 0, act.dp(4))
            j.optJSONArray("shapes")?.let { addView(ShapeRow(act, it), LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = act.dp(8) }) }
            addView(img, LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(hint)
            if (what != null || link != null) addView(told)
            fill()
        }

        /** 照現在有的畫：圖、載入中、拿不到 */
        fun fill() {
            val gone = key in none; val miss = key in missed
            img.ratio = ratios[key] ?: 0f
            kept[key]?.let(img::setImageBitmap)
            visibility = if (gone && lost == null) GONE else VISIBLE
            img.visibility = if (img.ratio > 0 && !gone) VISIBLE else GONE
            hint.text = when { gone -> lost; miss -> "圖拿不到，點一下再試"; else -> "圖載入中…" }
            hint.isClickable = miss; if (miss) hint.minHeight = act.dp(48)
            hint.visibility = if (img.visibility == VISIBLE && !miss) GONE else VISIBLE
            // 圖還沒來、拿不到：不留一行「AI 畫的」
            if (paint && link == null) told.visibility = if (hint.visibility == VISIBLE) GONE else VISIBLE
        }

        override fun onAttachedToWindow() { super.onAttachedToWindow(); cards += this; viewTreeObserver.addOnPreDrawListener(this) }
        override fun onDetachedFromWindow() { viewTreeObserver.removeOnPreDrawListener(this); cards -= this; super.onDetachedFromWindow() }

        private val at = IntArray(2)
        /** 上下一個螢幕內才拿、才留著圖：長長一串不會一次全抓、全放在記憶體 */
        override fun onPreDraw(): Boolean {
            if (visibility == GONE || !isShown) return true
            getLocationOnScreen(at)
            val screen = act.resources.displayMetrics.heightPixels
            if (at[1] + height < -screen || at[1] > screen * 2) { if (img.drawable != null) img.setImageDrawable(null) }
            else if (img.drawable == null) get(key)
            return true
        }
    }

    private fun get(key: Long) {
        if (kept[key] != null) return came(key)
        if (key in none || key in missed || !busy.add(key)) return
        val e = epoch
        act.load.execute {
            val raw = load(key, WIDE, TALL)
            val got = raw?.let { decode(it, WIDE, TALL) }
            act.ui.post {
                if (act.isDestroyed || e != epoch) return@post
                busy -= key
                when {
                    got != null -> { ratios[key] = got.width.toFloat() / got.height; kept.put(key, got) }
                    raw == null -> missed += key
                    else -> none += key
                }
                came(key)
            }
        }
    }

    private fun came(key: Long) = cards.filter { it.key == key }.forEach { put(it, it::fill) }

    /** 點圖放大看：先放手上這張，再換成大的 */
    private fun zoom(key: Long, what: String?, paint: Boolean, now: Drawable?) {
        zoom?.dismiss()
        val img = ZoomImg(act, if (paint) Color.WHITE else CHALKBOARD).apply { contentDescription = what ?: name; setImageDrawable(now?.constantState?.newDrawable(act.resources)) }
        val d = fullPage(act, what.orEmpty(), "關掉大圖", img) { if (zoom === it) zoom = null }
        zoom = d
        d.show()
        act.load.execute {
            val got = load(key, BIG, BIG)?.let { decode(it, BIG, BIG) } ?: return@execute
            act.ui.post { if (zoom === d) img.setImageBitmap(got) }
        }
    }

    /** 解成放得進 w×h 的大小（不放大）；壞的檔、太大放不進記憶體是 null */
    private fun decode(b: ByteArray, w: Int, h: Int): Bitmap? = if (b.isEmpty()) null else runCatching {
        ImageDecoder.decodeBitmap(ImageDecoder.createSource(ByteBuffer.wrap(b))) { d, i, _ ->
            val s = min(1f, min(w / i.size.width.toFloat(), h / i.size.height.toFloat()))
            d.setTargetSize(max(1, (i.size.width * s).roundToInt()), max(1, (i.size.height * s).roundToInt()))
        }
    }.getOrNull()
}

/** 那塊 v 變高變矮（圖到了）：它整塊在 anchor（捲動頁裡的 y）上面的話，下面的字留在原位 */
internal fun keepBelow(sc: ScrollView, v: View, anchor: Int, change: () -> Unit) {
    val r = Rect(0, 0, 1, v.height)
    val above = runCatching { sc.offsetDescendantRectToMyCoords(v, r) }.isSuccess && r.bottom <= anchor
    val was = v.height
    change()
    if (!above) return
    // 排好、還沒畫之前就補上，看不到跳一下
    sc.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
        override fun onPreDraw(): Boolean {
            sc.viewTreeObserver.removeOnPreDrawListener(this)
            sc.scrollBy(0, (if (v.visibility == View.GONE) 0 else v.height) - was)
            return true
        }
    })
}

/** 對話裡的一張圖：用滿寬度，太高就縮到 tall。粉筆色的墊黑板色，自己有淺色底的（書的原圖、結構圖）不加框 */
@SuppressLint("ViewConstructor")
private class FigView(act: NookActivity, private val tall: () -> Int, private val paint: Boolean) : ImageView(act) {
    var ratio = 0f
        set(v) { if (field != v) { field = v; requestLayout() } }

    init {
        background = act.round(ROW_R, if (paint) Color.WHITE else CHALKBOARD)
        clipToOutline = true
        if (!paint) act.dp(12).let { setPadding(it, it, it, it) }
    }

    override fun onMeasure(ws: Int, hs: Int) {
        val pad = paddingLeft + paddingRight
        val w = max(0, MeasureSpec.getSize(ws) - pad)
        if (ratio <= 0f) return setMeasuredDimension(w + pad, 0)
        val h = min((w / ratio).roundToInt(), max(1, tall() - pad))
        // 縮了就連底一起變窄，旁邊不留一大片白
        setMeasuredDimension((if (paint) min(w, (h * ratio).roundToInt()) else w) + pad, h + pad)
    }
}

/** 蓋滿畫面的一頁，上面一個叉和一行說明；返回鍵也關 */
internal fun fullPage(act: NookActivity, title: String, close: String, body: View, gone: (Dialog) -> Unit): Dialog {
    val d = Dialog(act, android.R.style.Theme_Black_NoTitleBar)
    val page = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        @Suppress("DEPRECATION")
        setOnApplyWindowInsetsListener { v, i -> v.setPadding(i.systemWindowInsetLeft, i.systemWindowInsetTop, i.systemWindowInsetRight, i.systemWindowInsetBottom); i }
        addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(act.dp(4), act.dp(8), act.dp(16), act.dp(8))
            addView(act.iconButton(R.drawable.ic_x, close, Color.WHITE) { d.dismiss() })
            addView(act.text(title, 15f, Color.WHITE), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }
    d.requestWindowFeature(Window.FEATURE_NO_TITLE)
    d.setContentView(page)
    d.window?.setBackgroundDrawable(ColorDrawable(Color.BLACK))
    d.window?.setLayout(MATCH_PARENT, MATCH_PARENT)
    d.setOnDismissListener { gone(d) }
    return d
}

/** 捏合放大、拖著看；點兩下放大，再點兩下回原本大小。under 墊在圖底下：底透明的圖直接放在黑的上面看不清楚 */
@SuppressLint("ViewConstructor")
private class ZoomImg(context: Context, under: Int) : ImageView(context) {
    private var z = 1f
    /** 圖的中心離畫面中心多遠：換成大的那張、轉向時還在同一個地方 */
    private var dx = 0f
    private var dy = 0f
    private val m = Matrix()
    private val under = Paint().apply { color = under }

    init { scaleType = ScaleType.MATRIX }

    private fun place() {
        val d = drawable ?: return
        if (width == 0 || height == 0) return
        val s = min(width / d.intrinsicWidth.toFloat(), height / d.intrinsicHeight.toFloat()) * z
        val w = d.intrinsicWidth * s; val h = d.intrinsicHeight * s
        val x = max(0f, (w - width) / 2); val y = max(0f, (h - height) / 2)
        dx = dx.coerceIn(-x, x); dy = dy.coerceIn(-y, y)
        m.setScale(s, s); m.postTranslate((width - w) / 2 + dx, (height - h) / 2 + dy)
        imageMatrix = m
        invalidate()
    }

    /** 放大到 to 倍，(fx, fy) 那點不動 */
    private fun zoom(to: Float, fx: Float, fy: Float) {
        val k = to.coerceIn(1f, 8f) / z
        val x = fx - width / 2f; val y = fy - height / 2f
        z *= k; dx = x - (x - dx) * k; dy = y - (y - dy) * k
        place()
    }

    private val pinch = ScaleGestureDetector(context, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
        override fun onScale(d: ScaleGestureDetector): Boolean { zoom(z * d.scaleFactor, d.focusX, d.focusY); return true }
    }).apply { isQuickScaleEnabled = false } // 點兩下留給下面的放大
    private val drag = GestureDetector(context, object : GestureDetector.SimpleOnGestureListener() {
        override fun onDown(e: MotionEvent) = true
        override fun onScroll(e1: MotionEvent?, e2: MotionEvent, x: Float, y: Float): Boolean { dx -= x; dy -= y; place(); return true }
        override fun onDoubleTap(e: MotionEvent): Boolean { zoom(if (z > 1.05f) 1f else 2.5f, e.x, e.y); return true }
    })

    @SuppressLint("ClickableViewAccessibility") // 只有看圖的手勢，沒有點一下的動作
    override fun onTouchEvent(e: MotionEvent): Boolean { pinch.onTouchEvent(e); drag.onTouchEvent(e); return true }
    override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) { super.onSizeChanged(w, h, ow, oh); place() }
    override fun setImageBitmap(b: Bitmap?) { super.setImageBitmap(b); place() }

    override fun onDraw(c: Canvas) {
        drawable?.let { d -> c.save(); c.concat(m); c.drawRect(0f, 0f, d.intrinsicWidth.toFloat(), d.intrinsicHeight.toFloat(), under); c.restore() }
        super.onDraw(c)
    }
}
