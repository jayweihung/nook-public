package org.quarktech.nook

import android.animation.ObjectAnimator
import android.animation.ValueAnimator
import android.content.res.ColorStateList
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.graphics.drawable.Drawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.InsetDrawable
import android.graphics.drawable.RippleDrawable
import android.text.Editable
import android.text.Layout
import android.text.SpannableString
import android.text.StaticLayout
import android.text.TextPaint
import android.text.TextUtils
import android.text.TextWatcher
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.view.Gravity
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.webkit.WebView
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView

/*
 * 每頁共用的元件（#559）。規則：
 * - 主色只給選到的、和一頁裡最主要的那顆按鈕；其他動作是灰的圖示或字
 * - 卡片不畫框，靠底色分出來。圓角：卡片 16、影音封面 10、書封 6、輸入框 14、按鈕和 chip 是長圓
 * - 看起來再小，按得到的範圍都有 44dp 以上；只有圖示的一定要有說明（報讀、長按看得到）
 */

/** 標題、選到的字：半粗；全粗太重 */
internal val SEMI: Typeface = Typeface.create(Typeface.DEFAULT, 600, false)

/** 圓角只有這三種，再加膠囊：卡片、一列和輸入框、它們裡面的小塊。更小的只給線條和標記 */
internal const val CARD_R = 16
internal const val ROW_R = 12
internal const val IN_R = 8

internal fun NookActivity.round(r: Int, c: Int) = GradientDrawable().apply { cornerRadius = dp(r).toFloat(); setColor(c) }

/** 按下的水波，照 r 的圓角切；over 是平常的底 */
internal fun NookActivity.ripple(r: Int, over: Drawable? = null) = RippleDrawable(ColorStateList.valueOf(tone("sel")), over, round(r, Color.WHITE))

/** 開書卡片改用靜態前景，避免第一次點擊時等待水波繪製（#692）。 */
internal fun NookActivity.bookFeedback(r: Int) = round(r, Color.TRANSPARENT).apply {
    val ink = col(R.color.fg) and 0x00FFFFFF
    setColor(ColorStateList(
        arrayOf(
            intArrayOf(android.R.attr.state_pressed),
            intArrayOf(android.R.attr.state_focused),
            intArrayOf(android.R.attr.state_hovered),
            intArrayOf(),
        ),
        intArrayOf(ink or 0x29000000, ink or 0x1F000000, ink or 0x14000000, Color.TRANSPARENT),
    ))
}

internal val NookActivity.wide get() = roomW >= 600
/** 這一頁有多寬（dp）：螢幕寬扣掉旁邊那欄 Natasha */
internal val NookActivity.roomW get() = resources.configuration.screenWidthDp - natW
/** 邊寫邊出字：多久長一次（同 nook-core typing::TICK_MS） */
internal const val TYPE_MS = 50L
/** 旁邊那欄 Natasha 的寬；螢幕至少這麼寬，她才放得到每一頁旁邊（這頁還留 360，跟一支手機一樣寬） */
internal const val NAT_W = 360
internal const val DOCK_MIN = 720
/** Natasha 浮在那頁下面時佔多高：先給七成放得下圖，他拉過就照他的（[NookActivity.natTall]）；正在看影片時留一半給影片 */
internal const val SHEET = .72f
internal const val SHEET_VIDEO = .56f
internal const val SHEET_MIN = .5f
internal const val SHEET_MAX = .94f

internal fun NookActivity.icon(res: Int, c: Int, size: Int = 20) = ImageView(this).apply {
    setImageResource(res); imageTintList = ColorStateList.valueOf(c)
    layoutParams = LinearLayout.LayoutParams(dp(size), dp(size))
}

/** 只有圖示的按鈕：48dp 可以按 */
internal fun NookActivity.iconButton(res: Int, label: String, c: Int = col(R.color.muted), size: Int = 22, onClick: () -> Unit) = icon(res, c).apply {
    val p = dp(48 - size) / 2; setPadding(p, p, p, p)
    layoutParams = LinearLayout.LayoutParams(dp(48), dp(48))
    contentDescription = label; tooltipText = label
    background = ripple(24)
    setOnClickListener { onClick() }
}

/** 有字的按鈕：filled 是一頁裡最主要的那顆；其他只有主色的字 */
internal fun NookActivity.button(s: String, filled: Boolean, onClick: () -> Unit) = text(s, 14f, if (filled) tone("on_accent") else col(R.color.accent), true).apply {
    gravity = Gravity.CENTER
    minHeight = dp(48); minWidth = dp(48)
    val face = InsetDrawable(round(24, if (filled) col(R.color.accent) else Color.TRANSPARENT), 0, dp(3), 0, dp(3))
    background = RippleDrawable(ColorStateList.valueOf(tone("sel")), face, InsetDrawable(round(24, Color.WHITE), 0, dp(3), 0, dp(3)))
    if (filled) setPadding(dp(22), 0, dp(22), 0) else setPadding(dp(14), 0, dp(14), 0)
    setOnClickListener { onClick() }
}

/** 次要的動作（不是選擇）：淡底長圓 */
internal fun NookActivity.soft(s: String, onClick: () -> Unit) = pill(s, tone("sel"), col(R.color.fg), false, onClick)

/** 選擇：選到的墊一層底，沒選的只有字 */
internal fun NookActivity.chip(s: String, on: Boolean, onClick: () -> Unit) =
    pill(s, if (on) tone("sel") else Color.TRANSPARENT, col(if (on) R.color.fg else R.color.muted), on, onClick).apply { isSelected = on; text = quietCount(s) }

/** 「名字 數字」的數字小一點、淡一點，名字才好掃 */
private fun NookActivity.quietCount(s: String): CharSequence {
    val at = s.lastIndexOf(' ').takeIf { i -> i > 0 && s.length > i + 1 && s.drop(i + 1).all { it.isDigit() || it == ',' } } ?: return s
    return SpannableString(s).apply {
        setSpan(RelativeSizeSpan(.86f), at, s.length, 0)
        setSpan(ForegroundColorSpan(col(R.color.muted)), at, s.length, 0)
    }
}

private fun NookActivity.pill(s: String, bg: Int, c: Int, bold: Boolean, onClick: () -> Unit) = text(s, 14f, c, bold).apply {
    gravity = Gravity.CENTER; minHeight = dp(44); maxLines = 1
    background = RippleDrawable(ColorStateList.valueOf(tone("sel")), InsetDrawable(round(18, bg), 0, dp(4), 0, dp(4)), InsetDrawable(round(18, Color.WHITE), 0, dp(4), 0, dp(4)))
    setPadding(dp(13), 0, dp(13), 0) // 要在 background 後面：InsetDrawable 會帶自己的
    setOnClickListener { onClick() }
}

/** 拖拉條：系統預設是主題檔的橘色，換成外觀的主色 */
internal fun NookActivity.slider() = SeekBar(this).apply {
    val on = ColorStateList.valueOf(col(R.color.accent))
    progressTintList = on; thumbTintList = on; progressBackgroundTintList = ColorStateList.valueOf(col(R.color.muted))
}

/** 橫著捲的一排；x0 是左右留白 */
internal fun NookActivity.sideRow(items: List<View>, x0: Int = 16, gap: Int = 2) = HorizontalScrollView(this).apply {
    isHorizontalScrollBarEnabled = false
    addView(LinearLayout(context).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(x0), dp(2), dp(x0), dp(2))
        items.forEach { v ->
            val lp = v.layoutParams as? LinearLayout.LayoutParams ?: LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)
            addView(v, lp.apply { rightMargin = dp(gap) })
        }
    })
}

/** 一排 chip：items 是 (key, 字)，選到的是 pick */
internal fun NookActivity.chipRow(items: List<Pair<String, String>>, pick: String, onPick: (String) -> Unit) =
    sideRow(items.map { (k, s) -> chip(s, k == pick) { onPick(k) } })

/** 分段：兩三個選一個（分頁、深淺色）。凹下去的槽，選到的那塊浮起來 */
internal fun NookActivity.segments(items: List<Pair<String, String>>, pick: String, onPick: (String) -> Unit) = LinearLayout(this).apply {
    background = round(ROW_R, col(R.color.panel)); setPadding(dp(3), dp(3), dp(3), dp(3))
    items.forEach { (k, s) ->
        val on = k == pick
        addView(text(s, 14f, col(if (on) R.color.fg else R.color.muted), on).apply {
            gravity = Gravity.CENTER; minHeight = dp(40); minWidth = dp(64); maxLines = 1; setPadding(dp(14), 0, dp(14), 0)
            background = if (on) round(ROW_R - 3, if (look.getBoolean("dark")) tone("card") else col(R.color.bg)) else ripple(ROW_R - 3)
            if (on) elevation = dp(1).toFloat()
            isSelected = on
            setOnClickListener { if (!on) onPick(k) }
        })
    }
    layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)
}

/** 下拉：平常寫 name，選了別的就寫選到的、墊底 */
internal fun NookActivity.dropdown(name: String, items: List<Pair<String, String>>, pick: String, onPick: (String) -> Unit): TextView {
    val at = items.indexOfFirst { it.first == pick }.coerceAtLeast(0)
    return chip(if (at == 0) name else items[at].second, at != 0) {}.apply {
        setCompoundDrawablesRelative(null, null, getDrawable(R.drawable.ic_chevron_down)!!.mutate().apply { setBounds(0, 0, dp(16), dp(16)) }, null)
        compoundDrawablePadding = dp(4); compoundDrawableTintList = ColorStateList.valueOf(col(R.color.muted))
        setPadding(dp(13), 0, dp(10), 0)
        contentDescription = "$name：${items[at].second}"
        setOnClickListener {
            PopupMenu(context, this).apply {
                items.forEachIndexed { i, (_, s) -> menu.add(1, i, i, s).isChecked = i == at }
                menu.setGroupCheckable(1, true, true)
                setOnMenuItemClickListener { m -> onPick(items[m.itemId].first); true }
            }.show()
        }
    }
}

/** 搜尋框：box 留著重用（打到一半重畫不掉字），外面這層每次重做 */
internal fun NookActivity.searchField(box: EditText) = LinearLayout(this).apply {
    gravity = Gravity.CENTER_VERTICAL; setPadding(dp(14), 0, 0, 0)
    background = round(ROW_R, col(R.color.panel))
    addView(icon(R.drawable.ic_search, col(R.color.muted), 18))
    (box.parent as? ViewGroup)?.removeView(box)
    box.background = null; box.textSize = 15f; box.setPadding(dp(10), 0, 0, 0)
    addView(box, LinearLayout.LayoutParams(0, dp(48), 1f))
    val clear = iconButton(R.drawable.ic_x, "清掉搜尋的字", size = 16) { box.setText("") }.apply { visibility = if (box.text.isEmpty()) View.GONE else View.VISIBLE }
    addView(clear)
    if (box.tag == null) box.addTextChangedListener(object : TextWatcher {
        override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
        override fun afterTextChanged(e: Editable?) { (box.tag as? View)?.visibility = if (e.isNullOrEmpty()) View.GONE else View.VISIBLE }
    })
    box.tag = clear
}

/** 頁首：返回（有的話）、標題、右邊幾顆圖示 */
internal fun NookActivity.topBar(vararg views: View) = LinearLayout(this).apply {
    gravity = Gravity.CENTER_VERTICAL
    minimumHeight = dp(64)
    setPadding(dp(if (views.firstOrNull() is ImageView) 4 else 16), 0, dp(8), 0)
    views.forEach { addView(it) }
}

/** 整頁一起捲：頁首也在捲動區裡（站長 12/17：手機畫面小，上面不要固定、只有下面移動） */
internal fun NookActivity.scrollPage(vararg views: View) = ScrollView(this).apply {
    addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; views.forEach { addView(it) } })
}

/** 捲到這塊和它下面 more 都在鍵盤上面。頁面墊了鍵盤高的底部留白，ScrollView 自己的 requestRectangleOnScreen 不算留白，所以自己捲 */
internal fun View.aboveKeyboard(more: Int) {
    var p = parent
    while (p != null && p !is ScrollView) p = p.parent
    val sv = p as? ScrollView ?: return
    val r = Rect(0, 0, width, height + more)
    sv.offsetDescendantRectToMyCoords(this, r)
    val shown = sv.scrollY + sv.height - sv.paddingBottom
    if (r.bottom > shown) sv.smoothScrollBy(0, r.bottom - shown)
}

/** 會重畫的清單頁：捲到哪照 key 記著，重畫（展開、自動重讀、載入更多）後回到原來的地方，不跳回最上面 */
internal fun NookActivity.keepPage(key: String, vararg views: View) = scrollPage(*views).apply {
    val y = scrolledTo[key] ?: 0
    post { scrollTo(0, y); setOnScrollChangeListener { _, _, n, _, _ -> scrolledTo[key] = n } }
}

/** 網頁型的頁：頁首蓋在最上面，跟著網頁捲走。網頁自己上面要空出 headCss 這麼高。Natasha 浮著時只到她上面，頁尾才捲得出來 */
internal fun NookActivity.webPage(w: WebView, head: View) = object : FrameLayout(this) {
    override fun onMeasure(w: Int, h: Int) {
        setPadding(0, 0, 0, if (natSheet) (View.MeasureSpec.getSize(h) * natTall).toInt() else 0)
        super.onMeasure(w, h)
    }
    // 頁首照自己的高度排、超出的跟著捲：Natasha 拉高、只剩一小截時才不會把裡面的按鈕壓扁
    override fun measureChildWithMargins(v: View, w: Int, usedW: Int, h: Int, usedH: Int) =
        super.measureChildWithMargins(v, w, usedW, if (v === head) View.MeasureSpec.makeMeasureSpec(0, View.MeasureSpec.UNSPECIFIED) else h, usedH)
}.apply {
    natUnder = this
    (w.parent as? ViewGroup)?.removeView(w)
    addView(w, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
    head.setBackgroundColor(col(R.color.bg))
    head.translationY = -w.scrollY.toFloat()
    addView(head, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
    w.setOnScrollChangeListener { _, _, y, _, _ -> head.translationY = -y.toFloat() }
}

/** 頁首有多高，寫成接在網頁後面的樣式（1 CSS px＝1 dp）。side：左欄佔掉多寬（dp），沒扣的話字折的行數不同、上面空得不夠 */
internal fun NookActivity.headCss(head: View, side: Int = 0): String {
    head.measure(View.MeasureSpec.makeMeasureSpec(resources.displayMetrics.widthPixels - dp(natW + side), View.MeasureSpec.EXACTLY), View.MeasureSpec.UNSPECIFIED)
    return "<style>html{padding-top:${head.measuredHeight / resources.displayMetrics.density}px}</style>"
}

/** 一頁的名字，佔滿中間；small 是開著一本書、一集、一頁時的標題 */
internal fun NookActivity.title(s: String, small: Boolean = false) = text(s, if (small) 17f else 24f, col(R.color.fg), true).apply {
    maxLines = 1; ellipsize = TextUtils.TruncateAt.END
    layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)
}

/** 讀取中先畫出一列一列的樣子，越下面越淡、慢慢一明一暗；系統關掉動畫就不動。報讀的人聽到的還是 s */
internal fun NookActivity.bones(s: String) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL; setPadding(dp(16), dp(4), dp(16), dp(8)); contentDescription = s
    importantForAccessibility = View.IMPORTANT_FOR_ACCESSIBILITY_YES
    for (k in 0 until 4) addView(LinearLayout(context).apply {
        orientation = LinearLayout.VERTICAL; background = round(CARD_R, tone("card")); alpha = 1f - k * .22f
        setPadding(dp(16), dp(18), dp(16), dp(18))
        for ((n, share) in listOf(12, 10).zip(listOf(.55f - k * .07f, .85f - k * .1f))) addView(LinearLayout(context).apply {
            weightSum = 1f
            addView(View(context).apply { background = round(4, tone("sel")) }, LinearLayout.LayoutParams(0, dp(n), share))
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = if (n == 12) 0 else dp(12) })
    }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(8) })
    breathe()
}

/** 還在等：慢慢一明一暗，系統關掉動畫就不動 */
internal fun View.breathe() {
    val beat = ObjectAnimator.ofFloat(this, View.ALPHA, 1f, .55f).apply { duration = 1000; repeatMode = ValueAnimator.REVERSE; repeatCount = ValueAnimator.INFINITE }
    addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
        override fun onViewAttachedToWindow(v: View) { if (ValueAnimator.areAnimatorsEnabled()) beat.start() }
        override fun onViewDetachedFromWindow(v: View) = beat.cancel()
    })
}

/** 段落的小標 */
internal fun NookActivity.heading(s: String) = text(s, 15f, col(R.color.fg), true).apply { setPadding(dp(16), dp(20), dp(16), dp(8)) }

/** 沒東西時：一個淡圖示、一句話、補一句怎麼辦 */
internal fun NookActivity.blank(res: Int, s: String, hint: String? = null, act: View? = null) = LinearLayout(this).apply {
    orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_HORIZONTAL; setPadding(dp(32), dp(56), dp(32), dp(32))
    addView(icon(res, col(R.color.muted), 32).apply { alpha = .6f })
    addView(text(s, 16f, col(R.color.fg), true).apply { gravity = Gravity.CENTER; setPadding(0, dp(14), 0, 0) })
    hint?.let { addView(text(it, 14f, col(R.color.muted)).apply { gravity = Gravity.CENTER; setPadding(0, dp(6), 0, 0) }) }
    act?.let { addView(it, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(8) }) }
}

/** 內容不要拉得比 max 寬（內螢幕），置中 */
internal fun NookActivity.narrow(v: View, max: Int = 640) = object : FrameLayout(this) {
    override fun onMeasure(w: Int, h: Int) {
        val side = maxOf(0, (View.MeasureSpec.getSize(w) - dp(max)) / 2)
        setPadding(side, 0, side, 0)
        super.onMeasure(w, h)
    }
}.apply { addView(v, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)) }

/** 書封，固定 2:3。沒有圖的畫成布面精裝：書背一條深的、書名、一條短線、作者；同一本永遠同一色 */
internal class Cover(private val act: NookActivity) : ImageView(act) {
    private var name = ""
    private var by = ""
    private var cloth = 0
    private var made: Triple<Int, StaticLayout, StaticLayout?>? = null
    private val ink = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { color = PAPER; typeface = SEMI }
    private val small = TextPaint(Paint.ANTI_ALIAS_FLAG).apply { color = PAPER and 0xFFFFFF or (0xB8 shl 24) }
    private val fill = Paint()

    init {
        scaleType = ScaleType.CENTER_CROP; clipToOutline = true
        background = act.round(6, act.tone("hover"))
        // 白底的封面在淺色頁面上才有邊
        foreground = GradientDrawable().apply { cornerRadius = act.dp(6).toFloat(); setStroke(1, act.col(R.color.fg) and 0xFFFFFF or (0x22 shl 24)) }
    }

    fun words(id: Long, title: String, author: String?) {
        name = title.trim(); by = author?.trim() ?: ""; cloth = CLOTH[(id % CLOTH.size).toInt().let { if (it < 0) it + CLOTH.size else it }]
        made = null; invalidate()
    }

    override fun onMeasure(w: Int, h: Int) = View.MeasureSpec.getSize(w).let { setMeasuredDimension(it, it * 3 / 2) }

    override fun onDraw(c: Canvas) {
        if (drawable != null || name.isEmpty()) return super.onDraw(c)
        val (w, h) = width.toFloat() to height.toFloat()
        c.drawColor(cloth)
        fill.color = 0x2E000000; c.drawRect(0f, 0f, w * .06f, h, fill)
        fill.color = 0x1EFFFFFF; c.drawRect(w * .06f, 0f, w * .06f + act.dp(1), h, fill)
        // 小封面放不下書名，只放第一個字
        if (w < act.dp(80)) {
            ink.textSize = w * .42f; ink.textAlign = Paint.Align.CENTER
            return c.drawText(name, 0, name.offsetByCodePoints(0, 1), w * .53f, h / 2 - (ink.ascent() + ink.descent()) / 2, ink)
        }
        ink.textAlign = Paint.Align.LEFT
        val x = w * .15f
        val (_, t, a) = made?.takeIf { it.first == width } ?: run {
            val inner = (w * .75f).toInt()
            ink.textSize = (w * .105f).coerceAtMost(act.dp(20).toFloat()); small.textSize = (w * .07f).coerceIn(act.dp(9).toFloat(), act.dp(13).toFloat())
            fun lay(s: String, p: TextPaint, n: Int) = StaticLayout.Builder.obtain(s, 0, s.length, p, inner).setMaxLines(n).setEllipsize(TextUtils.TruncateAt.END)
                .setLineSpacing(0f, 1.12f).setBreakStrategy(Layout.BREAK_STRATEGY_HIGH_QUALITY).build()
            Triple(width, lay(name, ink, 6), by.takeIf { it.isNotEmpty() }?.let { lay(it, small, 2) })
        }.also { made = it }
        c.save(); c.translate(x, h * .1f); t.draw(c); c.restore()
        fill.color = PAPER and 0xFFFFFF or (0x70 shl 24)
        val y = h * .1f + t.height + h * .04f
        if (y < h * .8f) c.drawRect(x, y, x + w * .14f, y + act.dp(1), fill)
        a?.let { c.save(); c.translate(x, h * .93f - it.height); it.draw(c); c.restore() }
    }

    companion object {
        const val PAPER = 0xFFF3ECDD.toInt()
        /** 書布的顏色：赭、灰藍、苔綠、磚紅、靛、橄欖、茄紫、墨綠；配米色字都過 4.5:1 */
        val CLOTH = intArrayOf(0xFF6B4A2E.toInt(), 0xFF3F5866.toInt(), 0xFF49593F.toInt(), 0xFF74423A.toInt(), 0xFF454B6B.toInt(), 0xFF5E5530.toInt(), 0xFF5C4258.toInt(), 0xFF2F5550.toInt())
    }
}
