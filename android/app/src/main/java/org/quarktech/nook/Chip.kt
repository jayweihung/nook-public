package org.quarktech.nook

import android.annotation.SuppressLint
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.Rect
import android.graphics.Typeface
import android.os.SystemClock
import android.text.Editable
import android.text.InputType
import android.text.Spannable
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextUtils
import android.text.TextWatcher
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.view.GestureDetector
import android.view.Gravity
import android.view.MotionEvent
import android.view.ScaleGestureDetector
import android.view.View
import android.view.ViewGroup
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.CheckBox
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.ScrollView
import android.widget.SeekBar
import android.widget.TextView
import org.json.JSONArray
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.time.LocalDate
import java.time.ZoneId
import java.util.Locale
import java.util.concurrent.Executors
import kotlin.math.roundToInt

/**
 * 晶片頁（#757，同電腦版 chip.rs）：範例清單 → 打開看波形或原始碼。範例、波形、原始碼上色都在 nook-jni chip.rs，
 * 波形在 Rust 畫成 PNG，這裡只放圖、把手勢換成 dp 傳回去：捏合縮放、左右拖平移、上下拖捲列、點名字欄選列、點波形放游標。
 * 窄螢幕（外螢幕、一般手機）訊號清單收進「訊號」對話框；寬的（內螢幕、平板）放左邊一欄。
 */
internal class Chip(private val act: NookActivity) {
    /** 下載、開檔照順序跑；畫波形另一條（畫的時候拖動照樣收） */
    private val draw = Executors.newSingleThreadExecutor { Thread(it, "nook-chip-draw") }
    /** 範例清單（chipExamples 回的）：sections 各級一段，打開才拿、按「再載入」拿下一頁（#854） */
    private var list: JSONObject? = null
    /** 開頁那次更新安靜地拿：清單在就不寫「讀取中…」（等太久照說） */
    private var calm = false
    /** 搜尋框：重排畫面時搬過去，打的字不掉；按鍵盤的搜尋才搜 */
    private val box: EditText by lazy {
        EditText(act).apply {
            hint = "找範例：名稱、說明、標籤"
            isSingleLine = true; textSize = 15f; setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setOnEditorActionListener { v, _, _ ->
                act.getSystemService(android.view.inputmethod.InputMethodManager::class.java).hideSoftInputFromWindow(v.windowToken, 0)
                val (q, src) = text.toString() to (list?.let { str(it, "source") } ?: "")
                ask { NativeNook.chipExFind(q, src, list?.optBoolean("wave") ?: false) }
                true
            }
        }
    }
    private var note: String? = null
    /** chipView／chipDo 回的；kind 是 none 就是看清單 */
    private var doc: JSONObject? = null
    private var busy: String? = null
    /** 清單上點的是哪一張卡：打開中、打不開的那句寫在它底下（清單捲到下面時，寫在最上面看不到） */
    private var tapped: String? = null
    private var placed = false
    /** 哪一天拿的「做到第幾個」：答了題、重新整理就清掉，下次畫清單再拿；沒拿成當天不再問，也不吵 */
    private var mineDay: LocalDate? = null
    /** 晶片全圖（#1452）：chipMapView 回的；後端還沒有這張就照舊列「照順序學」 */
    private var map = JSONObject()
    private val course = Course(act)
    /** 哪一天拿的；答了題、看過一課回來就清掉，下次畫再拿 */
    private var mapDay: LocalDate? = null
    private var maps = 0
    /** 點了全圖的十二站、還在讀站的那句（或打不開的原因） */
    private var station: String? = null
    /** 最後一次打開的那步，再試一次用 */
    private var retry: (() -> Unit)? = null
    /** 原始碼要亮、捲到的那行（從 1 起），0 是沒有 */
    private var goto = 0
    /** 從電路圖點元件跳到程式的：那個範例，返回時回電路圖（null 是照常回清單） */
    private var fromSch: Pair<String, Int>? = null
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    private var epoch = 0
    /** 拿一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    private var asks = 0
    private var wave: WaveImg? = null
    /** 波形上面會亮的板子（#1147）；收起來、接不出板子是 null */
    private var board: BoardImg? = null
    /** 狀態圖下面那一行（現在在哪個狀態、接著等什麼） */
    private var stateLine: TextView? = null
    /** 板子上次捲到的狀態的高度，同一個狀態不再捲（他自己捲去看別的不搶） */
    private var spotWas = -1.0
    /** 板子那塊最高到多少（px）：有狀態圖的照這個高度把整張縮小；0 不限 */
    private var boardCap = 0
    /** 按一次播放加一；0 是沒在播 */
    private var playing = 0
    private var plays = 0
    private var playKey: ImageView? = null
    /** 自己撥開關（#1147）那塊和「第幾拍」；playWas 是畫的時候的樣子，沒變就不重排 */
    private var playBox: LinearLayout? = null
    private var playWas = ""
    private var beat: TextView? = null
    /** 正在一步一步叫 chipPlay 的那趟；0 是沒有 */
    private var pumping = 0
    private var pumps = 0
    /** 改數值馬上看（#1147）：曲線圖和裝旋鈕、量測、那句話的地方；沒開著是 null */
    private var curve: CurveImg? = null
    private var knobs: LinearLayout? = null
    private var said: TextView? = null
    /** 原始碼那塊字（seenLines 量看到哪） */
    private var code: TextView? = null
    /** code 畫的是哪一份：同一份重畫（打開 Natasha、換步失敗）捲到哪留著 */
    private var drawn: JSONObject? = null
    /** 原始碼選起來的字：在那塊字裡從哪到哪（含行號欄，Rust 換算成第幾行、原文），給 Natasha；換檔就沒了 */
    private var picked: Pair<Int, Int>? = null
    private var info: LinearLayout? = null
    private var side: LinearLayout? = null
    /** 畫的時候又動了：畫完再畫一次 */
    private var drawing = false
    private var again = false

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)

    /** 一顆晶片的旅程（#1148）：清單最上面那塊和十二站的頁 */
    private val journey = Journey(act, Journey.CHIP, { ex, lab -> open(0, LABS) { NativeNook.chipLabs(ex, lab) } }, { busy?.takeIf { tapped == LABS }?.let(::opening) }) {
        mineDay = null; mapDay = null
        // 答完停在那一刻；底下是對錯和接著做什麼
        if (drill != null) { doc = JSONObject(NativeNook.chipDo("lab-look", 0.0, 0.0)); labEnd = true }
    }
    /** 開著的動手題（#1147，nook-jni journey.rs 的 drill_view） */
    private val drill get() = doc?.optJSONObject("drill")
    /** 外螢幕一次一頁：動手題現在看的是波形 */
    private var labWave = false
    /** 剛答完：捲到底看結果 */
    private var labEnd = false
    /** 實驗桌（#1452）：全圖底下一個鈕打開 */
    private val lab = Lab(act) { if (!opened) drawNow() }
    /** 我的晶片（#1452）：自己寫一顆，從程式做到版圖；結果開在這頁，返回回到那一段 */
    private val mine = Mine(act, { if (!opened) drawNow() }, { key -> open(0, MINE) { NativeNook.mineOpen(key) } }) { busy?.takeIf { tapped == MINE }?.let(::opening) }
    /** 開著一個檔 */
    private val opened get() = doc?.optString("kind")?.let { it != "none" } == true
    /** 不在清單上：開著檔、實驗桌、我的晶片或十二站 */
    val shown get() = opened || lab.shown || mine.shown || journey.shown

    fun reset() {
        writeRow = null; writeEx = null; writeOut = null; writePumping = 0
        epoch++; list = null; mineDay = null; map = JSONObject(); mapDay = null; station = null; note = null; doc = null; busy = null; wave = null; board = null; curve = null; knobs = null; said = null; playing = 0; pumping = 0; code = null; drawn = null; picked = null; labWave = false; labEnd = false; leaf = ""; dropLeaf()
        box.setText(""); journey.reset(); lab.reset(); mine.reset()
    }

    /** 開著的是範例的第幾個檔；-1 是說不上來（沒有檔的那一步） */
    private fun fileAt(d: JSONObject): Int = if (d.optString("file") == NETLIST) CIRCUIT else d.optJSONArray("files")?.let { fs ->
        (0 until fs.length()).firstOrNull { fs.getJSONObject(it).optString("name") == d.optString("file") }
    } ?: -1

    /** 現在在哪（換深淺色重建、關掉再開照這個回來）；清單和十二站是 null */
    fun at(): String? {
        val ex = doc?.takeIf { opened }?.let { str(it, "example") }
        return if (ex != null) "ex:${fileAt(doc!!)}:$ex" else if (opened) null else if (lab.shown) "lab" else if (mine.shown) "mine" else null
    }

    /** 回到 [at] 記的；還開著就不動 */
    fun restore(s: String) {
        if (s == at()) return
        when {
            s == "lab" -> lab.open()
            s == "mine" -> mine.open()
            s.startsWith("ex:") -> s.split(":", limit = 3).let { (_, file, id) -> open(id, file.toIntOrNull() ?: -1) }
        }
    }

    /** 從全圖點去 LLM 頁的課看完回來：做完幾課可能變了 */
    fun fromLlm() { mapDay = null; act.goTab(TAB) }

    /** 十二站沒開著檔就退那一頁；外螢幕看著動手題的波形就回題目。回清單；還在下載別步的作廢（Rust 會回 stale），「下載、打開中…」也收掉 */
    fun back() {
        mapDay = null // 看過一課，下一課可能換了
        if (!opened) return if (lab.shown) lab.back() else if (mine.shown) mine.back() else journey.back()
        busy = null; playing = 0
        if (leaf != "" && drill == null) { leaf = ""; act.render(); act.syncBack(); return }
        if (drill != null && labWave && !two) { labWave = false; act.render(); return }
        if (sweep != null && drill == null) return got(NativeNook.chipDo("sweep-off", 0.0, 0.0))
        if (writing != null && drill == null) return got(NativeNook.chipDo("write-off", 0.0, 0.0))
        fromSch?.let { (ex, file) -> return open(ex, file) }
        // 進了子模組：先回上一層
        doc?.optJSONArray("crumbs")?.length()?.takeIf { it > 1 }?.let { return got(NativeNook.chipDo("sch-crumb", it - 2.0, 0.0)) }
        val s = NativeNook.chipDo("close", 0.0, 0.0)
        journey.sync()
        got(s)
    }

    /** 背景回來的：人在別頁就不畫（回來時會畫新的），按著說話、在打字時不打斷 */
    private fun drawNow() { if (act.tab == TAB) act.refresh() }

    fun page(): View = if (opened) docView() else if (lab.shown) lab.page() else if (mine.shown) mine.page() else if (journey.shown) journey.page() else list()

    // ---- 範例清單 ----

    /** 先放上次存的，再拿新的（手上的留著看）。每次自己一條：上一次卡著，「再試一次」照樣送出去 */
    private fun load() {
        val e = epoch
        calm = list == null; mineDay = null
        if (list == null) act.load.execute {
            val j = JSONObject(NativeNook.last("chip", null, 0f))
            act.ui.post {
                if (e != epoch || act.isDestroyed || j.has("error")) return@post
                take(j)
                drawNow()
            }
        }
        ask(true) { NativeNook.chipExamples() }
    }

    /** 換上清單；比手上舊的（晚到的）不換。還有更新前的（old）時，「先看上次的內容」和「再試一次」留著，更新成功才收 */
    private fun take(j: JSONObject) {
        if (j.optLong("rev") < (list?.optLong("rev") ?: 0)) return
        list = j
        if (!j.optBoolean("old")) note = null else str(j, "note")?.let { note = bad(it) }
    }

    private fun bad(why: String) = "讀不到範例：$why，先看上次的內容"

    /** 整個重拿（連網）：打開、重新整理（again）、搜尋、換來源 */
    private fun ask(again: Boolean = false, what: () -> String) {
        if (!again) calm = false
        if (!act.signedIn) return
        val (e, n) = epoch to ++asks
        note = null; busy = "讀取中…"; act.wait("chip")
        drawNow()
        act.load.execute {
            val j = JSONObject(what())
            act.ui.post {
                if (e != epoch || n != asks || act.isDestroyed) return@post
                busy = null
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (!j.has("error")) take(j)
                else note = j.optString("error").let { if (again && list != null) bad(it) else "讀不到範例：$it" }
                drawNow()
            }
        }
    }

    /** 今天還沒拿過全圖就拿；手上的留著看 */
    private fun mapTick() {
        val today = LocalDate.now(ZoneId.of("Asia/Taipei"))
        if (mapDay == today || !act.signedIn) return
        mapDay = today; act.wait(MAP)
        if (map.optJSONObject("map") == null) map = JSONObject().put("map_at", "wait")
        val (e, n) = epoch to ++maps
        act.load.execute {
            val j = JSONObject(NativeNook.chipMapLoad())
            act.ui.post {
                if (e != epoch || n != maps || act.isDestroyed) return@post
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                map = if (j.has("error")) JSONObject(NativeNook.chipMapView()) else j
                if (!shown) drawNow()
            }
        }
    }

    /** 開全圖的一課：開在它自己的頁。[at] 是從哪裡點的（卡片上、那一課），「打開中」寫在那裡；[again] 直接到要再考的題 */
    private fun go(key: String, at: String = "$MAP/$key", again: Boolean = false) {
        station = null; journey.forget()
        when (JSONObject(NativeNook.chipMapGo(key)).optString("go")) {
            "example" -> open(0, at) { if (again) NativeNook.chipAgain(key) else NativeNook.chipOpen(key, -1) }
            "station" -> {
                tapped = at; busy = null; retry = { go(key, at, again) }
                station = OPEN_NOTE; act.wait("chipOpen")
                journey.openStation({ JSONObject(NativeNook.chipMapGo(key)).let { if (it.isNull("station")) null else it.optInt("station") } }) { why -> station = "打不開：$why" }
                if (journey.shown) station = null else act.render()
            }
            "llm" -> { act.goTab(Llm.TAB); act.llm.openLesson(key) }
            "wiki" -> act.openWikiTab(key)
        }
    }

    /** 全圖那塊：最上面做到哪、接著學；下面一段一條。搜尋、只看某個來源時不放 */
    private fun mapView(l: JSONObject?): View? {
        val m = map.optJSONObject("map") ?: return null
        if (l != null && (str(l, "q") != null || str(l, "source") != null || l.optBoolean("wave"))) return null
        val say = (station ?: busy?.takeIf { it != "讀取中…" })?.takeIf { tapped?.startsWith(MAP) == true }?.let { placed = true; opening(it) }
        val top = "$MAP-top"
        val card = course.card(m, "接著學", map, { go(it, top) }, { d -> go(d.optString("lesson"), top, true) }, say?.takeIf { tapped == top }) { mapDay = null; act.render() }
        // 兩個入口緊跟在最上面那張卡底下（同電腦版）：放在課表後面要捲過幾十課
        val head = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; addView(card); lab.door()?.let(::addView); mine.door()?.let(::addView) }
        return act.narrow(course.folded(m, head, say?.takeIf { tapped != top }?.let { tapped!!.substringAfter('/') to it }) { go(it) })
    }

    /** 照順序學每個做到哪：跟清單分開拿，清單不用等它 */
    private fun mineTick() {
        val today = LocalDate.now(ZoneId.of("Asia/Taipei"))
        if (mineDay == today || !act.signedIn || (list?.optJSONArray("path")?.length() ?: 0) == 0) return
        mineDay = today
        val e = epoch
        act.load.execute {
            val j = JSONObject(NativeNook.chipMine())
            act.ui.post {
                if (e != epoch || act.isDestroyed || j.has("error")) return@post
                take(j)
                if (!shown) drawNow()
            }
        }
    }

    /** 按標題、「再載入」：馬上換畫面，要拿那一級的下一頁再去拿。正在更新的不受影響 */
    private fun tap(lv: String, j: JSONObject) {
        if (j.has("error")) return
        take(j)
        if (j.optBoolean("load")) page(lv)
        act.render()
    }

    private fun page(lv: String) {
        val e = epoch
        act.wait("chip-$lv")
        act.load.execute {
            val j = JSONObject(NativeNook.chipExPage(lv))
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("error")) return@post
                take(j)
                drawNow()
            }
        }
    }

    private fun list(): View {
        if (list == null && note == null && busy == null) load()
        mineTick(); mapTick()
        val box0 = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, 0, dp(24)) }
        val head = act.topBar(act.title("晶片"), act.iconButton(R.drawable.ic_refresh_cw, "重新整理") { journey.load(); load() })
        box0.addView(act.searchField(box), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) })
        val l = list
        // 來源篩選：全部、內建、收進來的設計集，後面寫個數（只有一個來源不畫）；最後「有波形 N」按了只看有波形的（一個都沒有不畫）
        if (l != null) {
            val chips = mutableListOf<View>()
            val wave = l.optBoolean("wave")
            val cur = str(l, "source")
            l.optJSONArray("sources")?.let { ss ->
                if (ss.length() > 1 || cur != null) {
                    val all = (0 until ss.length()).sumOf { ss.getJSONObject(it).optInt("count") }
                    chips += act.chip("全部 $all", cur == null) { if (cur != null) ask { NativeNook.chipExFind(box.text.toString(), "", wave) } }
                    for (i in 0 until ss.length()) {
                        val o = ss.getJSONObject(i)
                        val id = o.optString("id")
                        chips += act.chip("${o.optString("label")} ${o.optInt("count")}", id == cur) { if (id != cur) ask { NativeNook.chipExFind(box.text.toString(), id, wave) } }
                    }
                }
            }
            val waves = l.optInt("waves")
            if (waves > 0 || wave) chips += act.chip("有波形 $waves", wave) { ask { NativeNook.chipExFind(box.text.toString(), cur ?: "", !wave) } }.apply {
                contentDescription = if (wave) "只看有波形的 $waves 個，點了看全部" else "有波形的 $waves 個，點了只看這些"
            }
            if (chips.isNotEmpty()) box0.addView(act.sideRow(chips))
        }
        placed = false
        // 第一次在拿時照順序學也先不列，免得回來時整頁換掉
        val at = map.optString("map_at")
        val atlas = map.optJSONObject("map") != null || at == "wait"
        val againMap = { mapDay = null; act.render() }
        if (map.optJSONObject("map") != null) mapView(l)?.let(box0::addView)
        else if (at == "wait") box0.addView(act.say(MAP, "載入中…") { againMap() })
        else {
            if (at == "fail") box0.addView(act.say(MAP, "讀不到晶片全圖：" + map.optString("map_error")) { againMap() })
            journey.today()?.let(box0::addView)
        }
        val top = box0.childCount
        busy?.takeIf { it == "讀取中…" }?.let { box0.addView(act.say("chip", it, calm && list != null) { load() }) }
        note?.let { box0.addView(act.say("chip", it) { load() }) }
        val secs = l?.optJSONArray("sections")
        l?.takeIf { !it.optBoolean("old") }?.let { str(it, "note") }?.let { box0.addView(line(it)) }
        // 拿新的時舊的留著（按標題、再載入時畫面不跳）
        if (l != null && secs != null) {
            if (l.optInt("total") == 0 && busy == null) box0.addView(act.blank(R.drawable.ic_cpu, str(l, "q")?.let { "找不到「$it」" } ?: "還沒有範例"))
            // 照順序學放最前面，各級收在底下
            if (atlas) box0.addView(act.heading("全部範例"))
            else l.optJSONArray("path")?.takeIf { it.length() > 0 }?.let {
                box0.addView(routeHead(l))
                cards(box0, "path", it)
                box0.addView(act.heading("全部範例"))
            }
            // 各級一段：標題寫個數、點了收合，沒有的級別不畫
            for (k in 0 until secs.length()) {
                val sec = secs.getJSONObject(k)
                val n = sec.optInt("count")
                if (n == 0) continue
                val lv = sec.optString("level")
                val open = sec.optBoolean("open")
                box0.addView(act.heading("$lv　$n").apply {
                    setCompoundDrawablesRelative(act.getDrawable(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right)!!.mutate().apply { setBounds(0, 0, dp(18), dp(18)) }, null, null, null)
                    compoundDrawablePadding = dp(6); compoundDrawableTintList = android.content.res.ColorStateList.valueOf(col(R.color.muted))
                    background = act.ripple(ROW_R)
                    setPadding(dp(16), dp(14), dp(16), dp(14)) // 收著的一列一列，照可以按的高度
                    contentDescription = "$lv，$n 個，" + if (open) "點了收起" else "點了展開"
                    setOnClickListener { tap(lv, JSONObject(NativeNook.chipExLevel(lv))) }
                })
                if (!open) continue
                cards(box0, lv, sec.optJSONArray("items") ?: JSONArray())
                val more = sec.optInt("more")
                if (sec.optBoolean("loading")) box0.addView(act.say("chip-$lv", "讀取中…") { page(lv); act.render() })
                else if (more > 0) box0.addView(act.button("再載入（還有 $more 個）", false) { tap(lv, JSONObject(NativeNook.chipExMore(lv))) },
                    LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(8), dp(4), 0, 0) })
            }
        }
        // 不是從卡片點的（連結、十二站），或那張卡現在收著：照舊寫在最上面
        busy?.takeIf { it != "讀取中…" && !placed }?.let { box0.addView(opening(it), top) }
        return act.keepPage("晶片", head, box0)
    }

    /** 「照順序學」那行：做到第幾個，右邊換數位、電路（只有一條時不畫） */
    private fun routeHead(l: JSONObject): View {
        val name = act.heading(l.optString("route"))
        val ts = l.optJSONArray("tracks")?.let { a -> (0 until a.length()).map(a::getJSONObject) }.orEmpty()
        if (ts.isEmpty()) return name
        return LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, 0, dp(16), 0)
            addView(name, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.segments(ts.map { it.optString("key") to it.optString("name") }, l.optString("track")) { k ->
                tap("", JSONObject(NativeNook.chipExTrack(k)))
            })
        }
    }

    /** JSON 的字串欄位；null 或空的是 null（org.json 的 optString 會把 null 寫成 "null"） */
    private fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }

    private fun line(s: String) = text(s, 14f, col(R.color.muted)).apply { setPadding(dp(16), dp(8), dp(16), dp(8)) }

    /** 一串範例卡：寬的一排放兩、三個，同一排一樣高。at 是哪一段（同一個範例可能在兩段都有） */
    private fun cards(to: LinearLayout, at: String, items: JSONArray) {
        val row = (act.roomW / 340).coerceIn(1, 3)
        for (r in 0 until items.length() step row) {
            to.addView(LinearLayout(act).apply {
                setPadding(dp(12), 0, dp(12), 0)
                for (i in r until r + row) addView(if (i < items.length()) card(items.getJSONObject(i), at) else View(act),
                    LinearLayout.LayoutParams(0, if (row == 1) WRAP_CONTENT else MATCH_PARENT, 1f).apply { setMargins(dp(4), dp(4), dp(4), dp(4)) })
            })
            busy?.takeIf { it != "讀取中…" && (r until minOf(r + row, items.length())).any { i -> tapped == "$at/${items.getJSONObject(i).optString("id")}" } }
                ?.let { to.addView(opening(it)); placed = true }
        }
    }

    /** 清單上的一個：標題、來源和作者、有哪幾步（摘要沒有檔，點了才拿完整內容）；照順序學的前面寫第幾個、底下寫學完會什麼 */
    private fun card(x: JSONObject, at: String) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        background = act.ripple(CARD_R, act.round(CARD_R, act.tone("card")))
        setPadding(dp(16), dp(12), dp(16), dp(12))
        val title = (if (x.has("no")) "${x.optInt("no")}　" else "") + x.optString("title")
        val goal = str(x, "goal")
        // 有波形的標題後面放個小圖示
        val wave = x.optBoolean("wave")
        addView(text(title, 16f, col(R.color.fg), true).apply {
            if (wave) {
                setCompoundDrawablesRelative(null, null, act.getDrawable(R.drawable.ic_audio_lines)!!.mutate().apply { setBounds(0, 0, dp(14), dp(14)) }, null)
                compoundDrawablePadding = dp(6); compoundDrawableTintList = android.content.res.ColorStateList.valueOf(col(R.color.muted))
            }
        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        if (goal == null) str(x, "meta")?.let { addView(text(it, 12f, col(R.color.accent)).apply { setPadding(0, dp(2), 0, 0) }) }
        (goal ?: str(x, "story"))?.let { addView(text(it, 14f, col(R.color.muted)).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) }) }
        // 照順序學的只寫學完會什麼；有哪幾步在別的清單才拿來挑
        if (goal == null) str(x, "has")?.let { addView(text("有：$it", 12f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, 0) }) }
        val id = x.optString("id")
        val labs = x.optJSONObject("labs")
        // 做到哪：接著學哪一個、做對幾題；到期的「今天再考」點了直接開那一題
        if (labs != null) addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            setPadding(0, dp(6), 0, 0)
            if (labs.optBoolean("done")) addView(act.icon(R.drawable.ic_check, col(R.color.accent), 16).apply { setPadding(0, 0, dp(6), 0) })
            str(labs, "next")?.let { addView(text("$it　", 13f, col(R.color.accent), true)) }
            addView(text(labs.optString("say"), 13f, col(R.color.muted)))
            str(labs, "again")?.let { s -> addView(act.chip(s, true) { open(0, "$at/$id") { NativeNook.chipAgain(id) } }.apply { isSelected = false }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(8) }) }
        })
        contentDescription = listOfNotNull(title, "有波形".takeIf { wave }, labs?.let { str(it, "next") }, labs?.optString("say")).joinToString("，")
        setOnClickListener { open(0, "$at/$id") { NativeNook.chipOpen(id, -1) } }
    }

    /** 五步一排：有檔的點了開（cur 是現在開的檔索引，null 是在清單上），缺的灰掉、點了說原因 */
    private fun steps(id: String, st: JSONArray, cur: Int?, x0: Int, more: List<View> = emptyList(), same: List<Int> = emptyList()) = act.sideRow((0 until st.length()).map { k ->
        val s = st.getJSONObject(k)
        val f = s.optInt("file", -1)
        val label = if (st.length() == 1) s.optString("label") else "${k + 1} ${s.optString("label")}"
        if (f != -1) act.chip(label, (f == cur || f in same) && drill == null && sweep == null && writing == null && leaf == "") { if (f != cur) open(id, f) else if (leaf != "") { leaf = ""; if (sweep != null) labDo("sweep-off") else if (writing != null) labDo("write-off") else act.render() } else if (drill != null) labDo("lab-off") else if (sweep != null) labDo("sweep-off") else if (writing != null) labDo("write-off") }
        else act.chip(label, false) { act.toast(s.optString("label") + "：" + s.optString("why")) }.apply {
            alpha = 0.45f; contentDescription = label + "，" + s.optString("why")
        }
    } + more, x0).apply {
        // 選的那頁在後面（自己寫、動手題）：換頁重畫後還看得到自己在哪
        val row = getChildAt(0) as ViewGroup
        post { (0 until row.childCount).map(row::getChildAt).firstOrNull { it.isSelected }?.let { scrollTo(it.left - (width - it.width) / 2, 0) } }
    }

    private fun open(id: String, file: Int) = open(0, note = if (file == CIRCUIT) SCH_NOTE else OPEN_NOTE) { NativeNook.chipOpen(id, file) }

    /** Wiki 頁的「動手試」：用代號開一個範例 */
    fun openId(id: String) = open(0) { NativeNook.chipOpen(id, -1) }

    /** 從 Natasha 的連結來：哪個設計的哪個檔、亮第幾行（0 是沒說）、波形的哪一刻和哪條訊號（null 是沒說） */
    fun openAt(design: String, file: String, line: Int, time: String?, sig: String?) = open(line) { NativeNook.chipOpenAt(design, file, time, sig) }

    /** 打開某一步的那句（OPEN_NOTE、「打不開：」）：等太久、打不開都能再試一次 */
    private fun opening(s: String) = act.say("chipOpen", s) { retry?.invoke() }

    /** 每次自己一條：上一次卡著也送得出去，晚回來的那次 Rust 回 stale。at 是從清單的哪張卡點的（null 是別的地方） */
    private fun open(line: Int, at: String? = null, note: String = OPEN_NOTE, what: () -> String) {
        val e = epoch
        tapped = at; fromSch = null
        retry = { open(line, at, note, what) }
        busy = note; act.wait("chipOpen"); act.render()
        act.load.execute {
            val j = JSONObject(what())
            act.ui.post {
                if (e != epoch || act.isDestroyed || j.optBoolean("stale")) return@post
                busy = null
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.has("error")) {
                    // 開著別步、或清單在就留在畫面上（下一次點開或返回時收掉），toast 幾秒就不見了；清單還沒拿到的照舊去拿
                    val why = "打不開：" + j.optString("error")
                    if (opened || list != null || journey.shown || mine.shown) busy = why else act.toast(why)
                    act.render(); return@post
                }
                doc = j; playing = 0; labWave = false; leaf = ""
                str(j, "note")?.let(act::toast)
                goto = line
                picked = null
                act.render()
                act.syncBack()
            }
        }
    }

    /** 收到 chipDo／chipView 回的：關掉了回清單，換了檔重排，波形只重畫 */
    private fun got(s: String) {
        val j = JSONObject(s)
        val was = doc?.optString("kind")
        doc = j
        if (j.optString("kind") != "src") picked = null
        str(j, "note")?.let(act::toast)
        // 勾選框自己已經變了，清單不用重排
        if (j.optString("kind") == "wave" && was == "wave" && wave != null) { fillInfo(); fillPlay(); redraw() }
        else if (j.optString("kind") == "sch" && was == "sch" && sch != null) { fillSch(); sch?.redraw() }
        else { act.render(); act.syncBack() }
    }

    // ---- 開著的檔 ----

    private fun docView(): View {
        val d = doc!!
        val page = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        // 原始碼：標題到出處跟著程式一起捲（手機畫面小，上面不固定）；波形、電路圖要拖，照樣固定
        val whole = drill == null && sweep == null && writing == null && leaf == "" && d.optString("kind") == "src"
        val root = if (whole) LinearLayout(act).apply { orientation = LinearLayout.VERTICAL } else page
        root.addView(act.topBar(
            act.iconButton(R.drawable.ic_chevron_left, if (d.isNull("example") && mine.shown) "返回" else "回範例", col(R.color.fg)) { back() },
            act.title(str(d, "title") ?: d.optString("file"), true),
            // 在全圖上的課：接著下一課，不用回去找
            *listOfNotNull(str(d, "example")?.let { JSONObject(NativeNook.chipMapGo(it)).optJSONObject("after") }?.let { n ->
                act.soft("下一課") { go(n.optString("key")) }.apply { contentDescription = "下一課：" + n.optString("title") }
            }).toTypedArray(),
        ))
        // 範例的五步 SystemC 模型 → RTL → 波形 → 電路圖 → 版圖：點了換那一步的檔
        val ex = str(d, "example")
        val fs = d.optJSONArray("files")
        val beside = d.optJSONArray("beside")?.let { b -> (0 until b.length()).map(b::getJSONObject) }.orEmpty()
        val same = beside.map { it.optInt("file") }
        if (ex != null) d.optJSONArray("steps")?.let { st ->
            val cur = fileAt(d)
            val leaves = d.optJSONArray("leaves")?.let { l -> (0 until l.length()).map(l::getJSONObject) }.orEmpty().map { l ->
                val key = l.optString("key")
                act.chip(l.optString("name"), leaf == key && drill == null) { if (leaf != key || drill != null) { if (drill != null) labDo("lab-off"); leaf = key; act.render(); act.syncBack() } }
            }
            root.addView(steps(ex, st, cur, 8, listOfNotNull(
                if (d.isNull("sweep")) null else act.chip("改數值", sweep != null && drill == null && leaf == "") { if (leaf != "") { leaf = ""; act.render() }; if (sweep == null || drill != null) labDo("sweep-on") },
                if (d.isNull("write")) null else act.chip("自己寫", writing != null && drill == null && leaf == "") { if (leaf != "") { leaf = ""; act.render() }; if (writing == null || drill != null) labDo("write-on") },
                if (d.optBoolean("labs")) act.chip("動手題", drill != null) { if (drill == null) open(0) { NativeNook.chipLabs(ex, null) } } else null,
            ) + leaves, same))
        }
        val dr = drill
        val read = leaf != "" && dr == null
        val sw = sweep.takeIf { !read }
        val wr = writing?.takeIf { dr == null && !read }
        // 做題、改數值、自己寫時把地方留給題目和波形
        val plain = dr == null && sw == null && wr == null && !read
        // 這一步不只一個檔（六站的版圖、程式和測試台）：再一排，點了換
        if (plain && same.isNotEmpty()) root.addView(act.sideRow(beside.map { b ->
            val f = b.optInt("file")
            act.chip(b.optString("label"), b.optBoolean("on")) { if (!b.optBoolean("on")) open(ex!!, f) }
        }, 8))
        if (plain) str(d, "look_at")?.let { s ->
            val of = if (d.optJSONObject("play")?.optBoolean("on") == true) "（講的是原來的波形）" else "" // 自己撥的時間對不上
            root.addView(text("看哪裡$of：$s", 13f, col(R.color.muted)).apply {
                maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(16), dp(2), dp(16), dp(6))
                setOnClickListener { maxLines = if (maxLines == 2) 40 else 2 } // 點一下看全文
            })
        }
        if (plain) deepLine(d)?.let { root.addView(it.apply { setPadding(dp(16), 0, dp(16), 0) }) }
        if (plain) str(d, "made")?.let { root.addView(text(it, 13f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(4)) }) }
        // 出處：來源 · 作者 · 授權；有原網址就點了用瀏覽器開
        if (plain) d.optJSONObject("credit")?.let { c ->
            val url = str(c, "url")
            str(c, "line")?.let { s ->
                root.addView(text("出處：$s" + (if (url != null) "　↗" else ""), 12f, col(if (url != null) R.color.accent else R.color.muted)).apply {
                    maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(16), 0, dp(16), dp(6))
                    if (url != null) setOnClickListener { act.openLink(url) }
                })
            }
        }
        busy?.let { root.addView(opening(it)) }
        if (sw == null) { curve = null; knobs = null; said = null }
        if (wr == null) writeOut = null
        val body: View = if (read) without(leafView(ex ?: "", leaf)) else if (dr != null) drillView(dr) else if (sw != null) sweepView(sw) else if (wr != null) writeView(wr) else when (d.optString("kind")) {
            "wave" -> waveView()
            "src" -> srcView(root, d.optJSONArray("lines") ?: JSONArray())
            "sch" -> schView()
            else -> act.blank(R.drawable.ic_cpu, str(d, "later") ?: "這個檔這版還不能看")
        }
        page.addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        return page
    }

    /** 講深一點：到 Wiki 那一節，返回就回這裡 */
    private fun deepLine(d: JSONObject) = d.optJSONObject("deep")?.let { w ->
        text(w.optString("say") + "　›", 14f, col(R.color.accent)).apply {
            gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(IN_R)
            setOnClickListener { act.openWikiTab(w.optString("slug"), str(w, "anchor") ?: "") }
        }
    }

    // ---- 從原理推（#1452） ----

    /** 停在「從原理推」「實際接」（key）；蓋在這一課的其他頁上面，返回就收起來 */
    private var leaf = ""
        set(key) { field = key; NativeNook.chipLeafOn(key) }
    /** 排好的那頁留著，換分頁回來還在讀到的地方；[leafFor] 是哪一課的哪一頁、什麼外觀 */
    private var leafWeb: WebView? = null
    private var leafFor = ""

    private fun dropLeaf() { leafWeb?.let(act::drop); leafWeb = null; leafFor = "" }

    /** 跟 Wiki 頁同一種排法（樣式、CSP、不開 JS） */
    private fun leafView(ex: String, at: String): View {
        val now = act.wikiDoc("", "")
        val key = "$ex\n$at\n$now"
        leafWeb?.takeIf { leafFor == key }?.let { (it.parent as? ViewGroup)?.removeView(it); return it }
        dropLeaf(); leafFor = key
        val web = WebView(act).apply {
            settings.javaScriptEnabled = false; settings.allowFileAccess = false; settings.allowContentAccess = false
            with(act) { scaleText() }
            setBackgroundColor(col(R.color.bg))
        }.also { leafWeb = it }
        act.load.execute {
            val j = NativeNook.chipLeaf(at).takeIf { it != "null" }?.let(::JSONObject)
            act.ui.post {
                if (leafWeb !== web) return@post
                if (j == null) { leaf = ""; act.render(); return@post }
                val page = act.wikiDoc(j.optString("html"), "").toByteArray()
                web.webViewClient = object : WebViewClient() {
                    override fun shouldInterceptRequest(v: WebView, r: WebResourceRequest) =
                        if (r.isForMainFrame && r.url.toString() == LEAF_URL) WebResourceResponse("text/html", "utf-8", 200, "OK",
                            mapOf("Content-Security-Policy" to j.optString("csp"), "Cache-Control" to "no-store"), ByteArrayInputStream(page))
                        else act.notFound()
                    // wiki:頁#節 在 App 裡開，返回就回這裡；https 交給系統瀏覽器
                    override fun shouldOverrideUrlLoading(v: WebView, r: WebResourceRequest): Boolean {
                        val u = r.url
                        if (r.isForMainFrame) when (u.scheme) {
                            "wiki" -> u.schemeSpecificPart?.let { act.openWikiTab(it, u.fragment ?: "") }
                            "https" -> act.openLink(u.toString())
                        }
                        return true
                    }
                    // 網頁程序死了：不接的話整個 App 跟著閃退
                    override fun onRenderProcessGone(v: WebView, d: android.webkit.RenderProcessGoneDetail): Boolean {
                        if (leafWeb === v) dropLeaf() else act.drop(v)
                        drawNow(); return true
                    }
                }
                web.loadUrl(LEAF_URL)
            }
        }
        return web
    }

    // ---- 動手題 ----

    /** 內螢幕左邊題目、右邊波形；外螢幕不硬分割，一次一頁 */
    private val two get() = act.roomW >= 640

    private fun labDo(what: String, a: Int = 0) { playing = 0; doc = JSONObject(NativeNook.chipDo(what, a.toDouble(), 0.0)); act.render() }

    /** 換題：要看的是別的波形檔就打開它 */
    private fun labGo(o: JSONObject) {
        labWave = false
        val ex = drill?.optString("ex") ?: return
        if (o.optBoolean("here")) labDo("lab-go", o.optInt("at")) else open(0) { NativeNook.chipLabs(ex, o.optString("lab")) }
    }

    /** 畫面上沒有波形時，舊的那張不要再畫 */
    private fun without(v: View) = v.also { wave = null; sch = null; board = null; info = null; side = null; playing = 0 }

    private fun drillView(dr: JSONObject): View {
        val covered = dr.optBoolean("covered")
        // 沒有波形的題看的是可以撥的曲線
        fun look() = sweep?.let(::sweepView) ?: waveView()
        if (two) return LinearLayout(act).apply {
            isBaselineAligned = false
            addView(drillPanel(dr), LinearLayout.LayoutParams(0, MATCH_PARENT, 45f))
            addView(if (covered) without(cover(dr)) else look(), LinearLayout.LayoutParams(0, MATCH_PARENT, 55f))
        }
        if (covered || !labWave) return without(drillPanel(dr))
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(8), dp(4))
                addView(text(dr.optJSONObject("lab")?.optString("q") ?: "", 14f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(act.soft("回題目") { labWave = false; act.render() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
            })
            addView(look(), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
    }

    /** 先猜的題蓋住波形：答案就在波形上 */
    private fun cover(dr: JSONObject) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER
        background = act.round(CARD_R, act.tone("card")); setPadding(dp(16), dp(16), dp(16), dp(16))
        addView(text(word(dr, "cover"), 15f, col(R.color.muted)).apply { gravity = Gravity.CENTER; setPadding(0, 0, 0, dp(8)) })
        addView(act.soft(word(dr, "peek")) { labDo("lab-peek") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
    }.let { c -> android.widget.FrameLayout(act).apply { setPadding(0, 0, dp(16), dp(16)); addView(c, MATCH_PARENT, MATCH_PARENT) } }

    /** 看波形、看曲線的字各一套（nook_core::journey::Words） */
    private fun word(dr: JSONObject, k: String) = dr.optJSONObject("words")?.optString(k) ?: ""

    /** 第幾題、題目；答完了給「請 Natasha 講那一刻」「看那一刻」「下一題」、複習的 Wiki 和參考資料 */
    private fun drillPanel(dr: JSONObject): View {
        val l = dr.getJSONObject("lab")
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(24)) }
        fun put(v: View, top: Int, w: Int = WRAP_CONTENT) = box.addView(v, LinearLayout.LayoutParams(w, WRAP_CONTENT).apply { topMargin = dp(top) })
        val (prev, next) = dr.optJSONObject("prev") to dr.optJSONObject("next")
        val head = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(16), 0)
            addView(text("動手題　" + dr.optString("place"), 13f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            fun key(icon: Int, tip: String, o: JSONObject?) = addView(act.iconButton(icon, tip) { o?.let(::labGo) }.apply { if (o == null) { isEnabled = false; alpha = .35f } })
            key(R.drawable.ic_chevron_left, "上一題", prev); key(R.drawable.ic_chevron_right, "下一題", next)
        }
        put(journey.lab(l), 0, MATCH_PARENT)
        if (dr.optBoolean("settled")) {
            put(act.button(word(dr, "ask"), true) {
                NativeNook.chipDo("lab-look", 0.0, 0.0)
                str(dr, "ask")?.let { act.natGo(); act.natAsk(it) }
            }, 12)
            put(LinearLayout(act).apply {
                if (dr.optBoolean("look")) addView(act.soft(word(dr, "look")) { labWave = true; labDo("lab-look") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginEnd = dp(8) })
                if (next != null) addView(act.soft("下一題") { labGo(next) })
            }, 4)
            dr.optJSONObject("wiki")?.let { w ->
                put(text("Wiki：" + w.optString("title"), 15f, col(R.color.accent)).apply {
                    gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(IN_R)
                    setOnClickListener { act.openWikiTab(w.optString("slug")) }
                }, 4, MATCH_PARENT)
            }
            str(dr, "source")?.let { url ->
                put(text("參考資料　↗", 15f, col(R.color.accent)).apply {
                    gravity = Gravity.CENTER_VERTICAL; minHeight = dp(44); background = act.ripple(IN_R)
                    setOnClickListener { act.openLink(url) }
                }, if (dr.isNull("wiki")) 4 else 0, MATCH_PARENT)
            }
        } else if (!two) {
            val covered = dr.optBoolean("covered")
            if (covered) put(text(word(dr, "cover"), 14f, col(R.color.muted)), 12)
            put(act.soft(word(dr, if (covered) "peek" else "open")) { labWave = true; labDo(if (covered) "lab-peek" else "lab-look") }, 8)
        }
        val key = "動手題 " + l.optString("id")
        val page = ScrollView(act).apply {
            addView(box)
            val end = labEnd
            labEnd = false
            post {
                scrollTo(0, act.scrolledTo[key] ?: 0)
                setOnScrollChangeListener { _, _, y, _, _ -> act.scrolledTo[key] = y }
                if (end) smoothScrollTo(0, box.height)
            }
        }
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(head); addView(page, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
    }

    // ---- 改數值馬上看 ----

    /** 開著的改數值（nook-jni chip/sweep.rs，跟電腦版同一套）；這個範例沒有、沒開著是 null */
    private val sweep get() = doc?.optJSONObject("sweep")?.takeIf { it.optBoolean("on") }

    /** 內螢幕左邊旋鈕和量測、右邊曲線；外螢幕曲線在上，旋鈕在下面捲 */
    private fun sweepView(s: JSONObject): View {
        val word = text("", 15f, col(R.color.fg)).apply { setPadding(dp(16), dp(4), dp(16), dp(8)) }.also { said = it }
        val img = CurveImg().also { curve = it }
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(24)) }.also { knobs = it }
        val keys = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(4), dp(8), dp(4)) }.also { sweepKeys = it }
        sweepLook = ""
        val page = ScrollView(act).apply { addView(box) }
        fillSweep(s)
        val right = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        // 電路課有兩張圖：塞在固定高度裡兩張都看不清楚，各給固定高度往下捲（直的整頁一起捲，橫的右欄自己捲）
        val moving = s.optBoolean("circuit")
        val tall = moving && !(two && drill == null)
        fun size(h: Int) = LinearLayout.LayoutParams(MATCH_PARENT, if (moving) dp(h) else 0, if (moving) 0f else 1f).apply { setMargins(dp(8), 0, dp(8), 0) }
        right.addView(word)
        // 電路課：曲線上面是會動的電路圖，下面一列播放鍵和時間
        circuit = null
        if (moving) {
            val c = CircuitImg().also { circuit = it }
            right.addView(c, size(240))
            right.addView(c.bar())
        }
        right.addView(img, size(300))
        right.addView(act.sideRow(listOf(keys), 0))
        if (tall) {
            page.removeView(box)
            right.addView(box)
            return without(ScrollView(act).apply { addView(right) })
        }
        return without(LinearLayout(act).apply {
            isBaselineAligned = false
            if (two && drill == null) {
                addView(page, LinearLayout.LayoutParams(0, MATCH_PARENT, 42f))
                addView(if (moving) ScrollView(act).apply { addView(right) } else right, LinearLayout.LayoutParams(0, MATCH_PARENT, 58f))
            } else {
                orientation = LinearLayout.VERTICAL
                addView(right, LinearLayout.LayoutParams(MATCH_PARENT, 0, 52f))
                addView(page, LinearLayout.LayoutParams(MATCH_PARENT, 0, 48f))
            }
        })
    }

    private var circuit: CircuitImg? = null

    private var sweepKeys: LinearLayout? = null

    // ---- 自己寫（#1194）----

    /** 開著的自己寫（nook-jni chip/write.rs，跟電腦版同一套）；這個範例沒有、沒開著是 null */
    private val writing get() = doc?.optJSONObject("write")?.takeIf { it.optBoolean("on") }
    /** 框：重排畫面時搬過去，打的字和游標不掉；換了範例才換新的 */
    private var writeRow: CodeBox? = null
    private var writeEx: String? = null
    /** 送出鈕、結果那塊：跑完、打字時只換這塊 */
    private var writeOut: LinearLayout? = null
    private var writeWas = ""
    private var writeFlags = ""
    private var waving = false
    /** 正在一步一步叫 chipWrite 的那趟；0 是沒有 */
    private var writePumping = 0
    private var writePumps = 0

    /** 題目在上（寬的在左）、等寬字的框和送出、結果在下（寬的在右） */
    private fun writeView(w: JSONObject): View {
        val row = writeBox(w)
        (row.parent as? ViewGroup)?.removeView(row)
        val task = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), dp(4), dp(16), dp(12)) }
        fun put(v: View, top: Int) = task.addView(v, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) })
        put(text(w.optString("title"), 16f, col(R.color.fg), true), 0)
        str(w, "task")?.let { put(text(it, 14f, col(R.color.fg)).apply { setLineSpacing(0f, 1.25f) }, 6) }
        put(text(w.optString("ports_head"), 12f, col(R.color.muted), true), 12)
        val ports = w.optJSONArray("ports") ?: JSONArray()
        fun port(a: String, b: String, c: String, head: Boolean) = LinearLayout(act).apply {
            listOf(a, b, c).forEachIndexed { i, x ->
                addView(text(x, 13f, col(if (head) R.color.muted else R.color.fg)).apply { if (i == 0 && !head) typeface = Typeface.MONOSPACE; maxLines = 1; ellipsize = TextUtils.TruncateAt.END },
                    LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            }
            setPadding(0, dp(2), 0, dp(2))
        }
        put(port("名字", "方向", "寬度", true), 4)
        for (i in 0 until ports.length()) ports.optJSONArray(i)?.let { put(port(it.optString(0), it.optString(1), it.optString(2), false), 0) }
        val tests = w.optJSONArray("tests") ?: JSONArray()
        if (tests.length() > 0) put(text("怎麼測", 12f, col(R.color.muted), true), 12)
        for (i in 0 until tests.length()) put(text("・" + tests.optString(i), 13f, col(R.color.fg)), 2)
        put(text(w.optString("limits"), 12f, col(R.color.muted)), 12)
        val out = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), dp(8), dp(16), dp(24)) }.also { writeOut = it }
        writeWas = ""
        fillWrite(w)
        val work = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(row, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(4), dp(12), 0) })
            addView(out)
        }
        return without(if (two) LinearLayout(act).apply {
            isBaselineAligned = false
            addView(ScrollView(act).apply { addView(task) }, LinearLayout.LayoutParams(0, MATCH_PARENT, 40f))
            addView(ScrollView(act).apply { addView(work) }, LinearLayout.LayoutParams(0, MATCH_PARENT, 60f))
        } else ScrollView(act).apply {
            addView(LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; addView(task); addView(work) })
        })
    }

    /** 這一題的框：重排畫面時搬過去 */
    private fun writeBox(w: JSONObject): View {
        val ex = str(doc!!, "example")
        writeRow?.takeIf { writeEx == ex }?.let { return it.view }
        val box = CodeBox(act, w.optString("code"), ::writeTyped)
        writeRow = box; writeEx = ex
        box.numbers(w.optJSONArray("marks"))
        return box.view
    }

    private fun tone(k: String) = act.tone(k)

    /** 打了字：給 Rust 記下、存在這台；行數變了換行號，「重來」、舊結果那句變了才重排結果那塊 */
    private fun writeTyped(s: String) {
        val j = JSONObject(NativeNook.chipWriteCode(s))
        val box = writeRow ?: return
        val n = s.count { it == '\n' } + 1
        val flags = "${j.optBoolean("moved")} ${j.optBoolean("stale")} ${j.optString("say")}"
        if (flags == writeFlags && n == box.lines) return
        writeFlags = flags
        doc = JSONObject(NativeNook.chipView())
        val w = writing ?: return
        box.numbers(w.optJSONArray("marks"))
        fillWrite(w)
    }

    private fun writeDo(what: String) {
        doc = JSONObject(NativeNook.chipDo(what, 0.0, 0.0))
        if (what == "write-stop") writePumping = 0
        val w = writing ?: return act.render()
        if (what == "write-reset") writeRow?.edit?.setText(w.optString("code"))
        if (what == "write-send") writeRow?.hideKeys()
        writeRow?.numbers(w.optJSONArray("marks"))
        fillWrite(w)
    }

    /** 送出、不等了、看波形、重來；一句結論；編不過的行、log 最後幾行、跟標準答案比的表 */
    private fun fillWrite(w: JSONObject) {
        val box = writeOut ?: return
        // 框裡的字不算：打字不重排這塊
        val now = JSONObject(w.toString()).apply { remove("code") }.toString()
        if (now == writeWas) return writePump()
        writeWas = now
        box.removeAllViews()
        val busy = w.optBoolean("busy")
        val tn = w.optString("tone")
        box.addView(act.sideRow(listOfNotNull(
            act.button(if (busy) "在跑…" else "送出", true) { if (!busy) writeDo("write-send") }.apply { isEnabled = !busy; alpha = if (busy) .6f else 1f },
            if (busy) act.soft("不等了") { writeDo("write-stop") } else null,
            if (w.optBoolean("wave")) act.soft(if (waving) "下載波形中…" else "看波形") { writeWave() }.apply { isEnabled = !waving } else null,
            act.soft("重來") { writeDo("write-reset") }.apply { val on = w.optBoolean("moved") && !busy; isEnabled = on; alpha = if (on) 1f else .45f; contentDescription = "重來：把一開始給的放回框裡" },
        ), 0, 8))
        val c = when (tn) { "good" -> R.color.ok; "bad" -> R.color.warn; else -> R.color.muted }
        fun put(v: View, top: Int) = box.addView(v, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(top) })
        put(text(w.optString("say"), 15f, col(c), tn == "good"), 6)
        if (w.optBoolean("stale")) put(text("這是改之前那份的結果；改好再送一次", 12f, col(R.color.muted)), 2)
        fun mono(s: String, color: Int) = text(s, 12f, color).apply { typeface = Typeface.MONOSPACE; setTextIsSelectable(true) }
        val errs = w.optJSONArray("errors") ?: JSONArray()
        for (i in 0 until errs.length()) errs.optJSONObject(i)?.let { e ->
            val l = e.optInt("line")
            put(mono((if (l > 0) "第 $l 行：" else "") + e.optString("text"), col(R.color.warn)), if (i == 0) 8 else 2)
        }
        val log = w.optJSONArray("log") ?: JSONArray()
        if (log.length() > 0) put(mono((0 until log.length()).joinToString("\n") { log.optString(it) }, col(R.color.muted)).apply {
            setPadding(dp(8), dp(6), dp(8), dp(6)); setBackgroundColor(tone("panel"))
        }, 8)
        w.optJSONObject("compare")?.let { put(compareTable(it), 10) }
        writePump()
    }

    /** 比對表：一段一列，對不上的那格標紅；欄多時左右捲 */
    private fun compareTable(c: JSONObject): View = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        str(c, "legend")?.let { addView(text(it, 12f, col(R.color.muted))) }
        val rows = c.optJSONArray("rows") ?: JSONArray()
        val head = c.optJSONArray("head") ?: JSONArray()
        val grid = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        fun line(cells: List<Pair<String, Boolean>>, h: Boolean) = grid.addView(LinearLayout(act).apply {
            for ((x, bad) in cells) addView(text(x, 12f, col(if (bad) R.color.warn else if (h) R.color.muted else R.color.fg), bad).apply {
                maxLines = 1; typeface = if (bad) SEMI else Typeface.MONOSPACE
            }, LinearLayout.LayoutParams(dp(76), WRAP_CONTENT))
            setPadding(0, dp(2), 0, dp(2))
        })
        line((0 until head.length()).map { head.optString(it) to false }, true)
        for (i in 0 until rows.length()) rows.optJSONArray(i)?.let { r -> line((0 until r.length()).map { k -> r.optJSONArray(k).let { it.optString(0) to it.optBoolean(1) } }, false) }
        addView(HorizontalScrollView(act).apply { addView(grid) }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(4) })
    }

    /** 送出去、看跑到哪，一步一步到跑完；離開再回來會接著看 */
    private fun writePump() {
        if (writePumping != 0 || writing?.optBoolean("busy") != true) return
        val (n, e) = ++writePumps to epoch
        writePumping = n
        act.load.execute {
            val j = JSONObject(NativeNook.chipWrite())
            act.ui.post {
                if (n != writePumping || e != epoch || act.isDestroyed) return@post
                writePumping = 0
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                str(j, "error")?.let { return@post act.toast(it) }
                if (!opened || j.optBoolean("stale")) return@post
                // 等的時候又打字、又看別的了：拿現在的
                doc = JSONObject(NativeNook.chipView())
                val w = writing ?: return@post drawNow()
                if (writeOut?.isAttachedToWindow != true) return@post drawNow()
                writeRow?.numbers(w.optJSONArray("marks"))
                fillWrite(w)
            }
        }
    }

    /** 看波形：標準答案、你的、哪裡不一樣疊在一起（下載好換成開著的檔） */
    private fun writeWave() {
        if (waving) return
        waving = true; writeWas = ""; writing?.let(::fillWrite)
        val e = epoch
        act.load.execute {
            val j = JSONObject(NativeNook.chipWriteWave())
            act.ui.post {
                waving = false
                if (e != epoch || act.isDestroyed) return@post
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                if (j.optBoolean("stale")) return@post
                str(j, "error")?.let { act.toast("波形沒拿到：$it"); writeWas = ""; writing?.let(::fillWrite); return@post }
                doc = j; playing = 0; act.render(); act.syncBack()
            }
        }
    }
    private var sweepLook = ""
    private var sweepRows: LinearLayout? = null

    /** 曲線下面那排鈕：猜的時候換成看答案、擦掉；沒變就不重做，手指在圖上畫的時候才不會一直閃 */
    private fun fillKeys(s: JSONObject) {
        val g = s.optJSONObject("guess") ?: JSONObject()
        val look = g.toString() + s.optBoolean("near")
        val box = sweepKeys?.takeIf { look != sweepLook } ?: return
        sweepLook = look
        box.removeAllViews()
        fun put(v: View) = box.addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { if (box.childCount > 0) leftMargin = dp(8) })
        val (on, covered) = g.optBoolean("on") to g.optBoolean("covered")
        if (covered) put(act.button("看答案", true) { sweepDo("sweep-open") }.apply { isEnabled = g.optBoolean("open"); alpha = if (isEnabled) 1f else .45f })
        if (covered && g.optBoolean("drawn")) put(act.soft("擦掉重畫") { sweepDo("sweep-wipe") })
        // 在做題：題目那邊有「請 Natasha 講」，也不另外猜
        if (drill == null) {
            if (!covered) put(act.button("問 Natasha 為什麼", true) { sweep?.let { str(it, "ask") }?.let { act.natGo(); act.natAsk(it) } })
            if (on || g.optBoolean("can")) put(act.soft(if (on) "不猜了" else "先猜再看") { sweepDo("sweep-guess", if (on) 0 else 1) })
        }
        if (s.optBoolean("near")) put(act.soft("看整段") { sweepDo("sweep-all") })
        put(act.soft("回到一開始") { sweepDo("sweep-reset") })
    }

    /** 拖著拉桿：旋鈕那邊不重做（手還按著），只換字、量測和曲線 */
    private fun sweepDrag(k: Int, x: Double, value: TextView) {
        doc = JSONObject(NativeNook.chipDo("sweep-drag", k.toDouble(), x))
        val s = sweep ?: return
        value.text = s.optJSONArray("knobs")?.optJSONObject(k)?.optString("text")
        fillSay(s); fillRows(s); fillKeys(s); curve?.redraw()
    }

    /** 手指在曲線圖上畫自己猜的 */
    private fun sweepPen(x: Double, y: Double) {
        doc = JSONObject(NativeNook.chipDo("sweep-draw", x, y))
        val s = sweep ?: return
        fillSay(s); fillKeys(s); curve?.redraw()
    }

    /** 撥一格：只換字和曲線，捲到哪留著 */
    private fun sweepDo(what: String, a: Int = 0, b: Int = 0) {
        doc = JSONObject(NativeNook.chipDo(what, a.toDouble(), b.toDouble()))
        val s = sweep ?: return act.render()
        fillSweep(s); curve?.redraw(); circuit?.invalidate()
    }

    private fun fillSay(s: JSONObject) {
        said?.text = s.optString("say")
        curve?.contentDescription = "曲線圖：" + s.optString("say")
    }

    private fun fillSweep(s: JSONObject) {
        fillSay(s); fillKeys(s)
        val box = knobs ?: return
        box.removeAllViews()
        val ks = s.optJSONArray("knobs") ?: JSONArray()
        for (i in 0 until ks.length()) {
            val k = ks.getJSONObject(i)
            val name = text(k.optString("name"), 15f, col(R.color.fg), true)
            if (s.optBoolean("smooth")) {
                val value = text(k.optString("text"), 15f, col(R.color.fg), true)
                box.addView(LinearLayout(act).apply {
                    setPadding(0, dp(8), 0, 0)
                    addView(name, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(value)
                })
                box.addView(SeekBar(act).apply {
                    max = 500; progress = (k.optDouble("slide") * 500).roundToInt()
                    contentDescription = k.optString("name"); minimumHeight = dp(48)
                    setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                        private var held = false
                        override fun onProgressChanged(b: SeekBar, p: Int, user: Boolean) {
                            if (!user) return
                            sweepDrag(i, p / 500.0, value)
                            // 用鍵盤、朗讀操作時沒有「放開」：每一步都算撥了一次
                            if (!held) sweepDo("sweep-drop")
                        }
                        override fun onStartTrackingTouch(b: SeekBar) { held = true }
                        override fun onStopTrackingTouch(b: SeekBar) { held = false; sweepDo("sweep-drop") }
                    })
                }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            } else box.addView(name.apply { setPadding(0, dp(8), 0, 0) })
            val cs = k.optJSONArray("cells") ?: JSONArray()
            // 平分一排：每一格都看得到，不用左右捲
            box.addView(LinearLayout(act).apply {
                for (v in 0 until cs.length()) addView(act.chip(cs.optString(v), v == k.optInt("at")) { sweepDo("sweep-set", i, v) }.apply {
                    contentDescription = k.optString("name") + " " + cs.optString(v)
                    gravity = Gravity.CENTER; setPadding(dp(2), paddingTop, dp(2), paddingBottom)
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
            str(k, "why")?.let { box.addView(text(it, 13f, col(R.color.muted)).apply { setPadding(0, 0, 0, dp(4)) }) }
        }
        box.addView(LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }.also { sweepRows = it })
        fillRows(s)
        // 做題時不放：題目旁邊已經有自己的說明
        if (drill == null) doc?.let(::deepLine)?.let { box.addView(it) }
        box.addView(text(s.optString("setup"), 12f, col(R.color.muted)).apply { setPadding(0, dp(8), 0, 0) })
    }

    private fun fillRows(s: JSONObject) {
        val box = sweepRows ?: return
        box.removeAllViews()
        val rows = s.optJSONArray("rows") ?: JSONArray()
        if (rows.length() > 0) box.addView(text(if (s.optBoolean("zooms")) "量到的（點一列就放大到那裡）" else "量到的（點一列會亮起來）", 13f, col(R.color.muted)).apply { setPadding(0, dp(12), 0, dp(4)) })
        for (i in 0 until rows.length()) {
            val r = rows.getJSONObject(i)
            val on = r.optBoolean("on")
            box.addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
                background = act.ripple(ROW_R, if (on) act.round(ROW_R, act.tone("card")) else null)
                setPadding(dp(8), dp(4), dp(8), dp(4))
                addView(LinearLayout(act).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text(r.optString("name"), 15f, col(if (on) R.color.accent else R.color.fg)))
                    addView(text(r.optString("how"), 12f, col(R.color.muted)))
                    // 手算的對照；選到的那列才列公式、代進去的數字、出處
                    listOfNotNull(str(r, "hand"), str(r, "work").takeIf { on }).forEach { h ->
                        addView(text(h, 12f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, 0) })
                    }
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                str(r, "before")?.let { addView(text("$it →", 13f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) }) }
                addView(text(r.optString("now"), 15f, col(R.color.fg), true).apply { setPadding(dp(8), 0, 0, 0) })
                setOnClickListener { sweepDo("sweep-pick", i) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
    }

    private fun wideNow() = act.wide

    private val prefs by lazy { act.getSharedPreferences("chip", android.content.Context.MODE_PRIVATE) }
    /** 內螢幕的訊號欄開著嗎，記在這台 */
    private var sideOpen: Boolean
        get() = wideNow() && drill == null && !prefs.getBoolean("fold", false)
        set(on) { prefs.edit().putBoolean("fold", !on).apply() }

    private fun waveView(): View {
        val bar = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(8), 0) }
        info = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(8), 0, dp(8), 0) }
        bar.addView(info, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        bar.addView(act.iconButton(R.drawable.ic_chevron_left, "上一個變化") { got(NativeNook.chipDo("edge", 0.0, 0.0)) })
        bar.addView(act.iconButton(R.drawable.ic_chevron_right, "下一個變化") { got(NativeNook.chipDo("edge", 1.0, 0.0)) })
        bar.addView(act.soft("全部") { got(NativeNook.chipDo("full", 0.0, 0.0)) })
        bar.addView(act.soft(if (sideOpen) "收起訊號" else "訊號") { if (wideNow() && drill == null) { sideOpen = !sideOpen; act.render() } else pickDialog() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(4) })
        fillInfo()
        val img = WaveImg().also { wave = it }
        val graphs = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        boardInto(graphs)
        graphs.addView(img, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        val body = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }
        body.addView(bar)
        if (sideOpen) {
            // 內螢幕、平板：左邊一欄勾訊號，可以收起來
            val list = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(8), 0, dp(8), dp(16)) }
            side = list
            fillSide()
            body.addView(LinearLayout(act).apply {
                addView(ScrollView(act).apply { addView(list) }, LinearLayout.LayoutParams(dp(260), MATCH_PARENT))
                addView(graphs, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        } else {
            side = null
            body.addView(graphs, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        body.addView(text("兩指捏合縮放・左右拖移動・上下拖捲列・點名字選列・點波形放游標", 12f, col(R.color.muted)).apply {
            setPadding(dp(16), dp(4), dp(16), dp(4)); maxLines = 2
        })
        return body
    }

    /** 板子開著嗎，記在這台 */
    private var boardOpen: Boolean
        get() = !prefs.getBoolean("board-off", false)
        set(on) { prefs.edit().putBoolean("board-off", !on).apply() }

    /** 會亮的板子：開關是輸入、燈是輸出，照游標那一刻亮；接不出板子的檔沒有這塊 */
    private fun boardInto(into: LinearLayout) {
        board = null; stateLine = null; playKey = null; playBox = null; beat = null
        val on = doc?.optJSONObject("play")?.optBoolean("on") == true
        val names = doc?.optJSONObject("wave")?.optJSONArray("board") ?: return
        if (names.length() == 0) return
        val fsm = str(doc?.optJSONObject("wave") ?: JSONObject(), "state") != null
        val open = boardOpen
        into.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(8), 0)
            if (open) {
                addView(act.iconButton(R.drawable.ic_skip_back, "板子回到開頭") { stop(); got(NativeNook.chipDo("board-first", 0.0, 0.0)) })
                addView(act.iconButton(R.drawable.ic_chevron_left, if (on) "上一拍" else "板子上一步") { stop(); got(NativeNook.chipDo("board-edge", 0.0, 0.0)) })
                addView(act.iconButton(R.drawable.ic_play_fill, "播放板子") { play() }.also { playKey = it })
                addView(act.iconButton(R.drawable.ic_chevron_right, if (on) "下一拍" else "板子下一步") { stop(); got(NativeNook.chipDo("board-edge", 1.0, 0.0)) })
            }
            addView(text(if (open && fsm) "點狀態跳到那一刻" else if (open) "開關是輸入、燈是輸出" else "這個波形接得出會亮的板子", 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(8), 0, dp(8), 0); if (open) beat = this },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.soft(if (open) "收起板子" else "打開板子") { stop(); boardOpen = !open; act.render() })
        })
        if (!open) return
        into.addView(LinearLayout(act).apply { orientation = LinearLayout.VERTICAL }.also { playBox = it })
        playWas = ""; fillPlay()
        val img = BoardImg().also { board = it }
        img.contentDescription = "板子：" + (0 until names.length()).joinToString("、") { names.optString(it) }
        spotWas = -1.0
        // 零件多的在裡面捲，波形至少留五分之二：外螢幕排成兩排的零件、狀態圖都要一眼看得到整張
        into.addView(object : ScrollView(act) {
            override fun onMeasure(w: Int, h: Int) {
                val cap = View.MeasureSpec.getSize(h) * 3 / 5
                if (cap != boardCap) { boardCap = cap; post { redraw() } }
                super.onMeasure(w, View.MeasureSpec.makeMeasureSpec(cap, View.MeasureSpec.AT_MOST))
            }
        }.apply { addView(img) }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(6) })
        if (fsm) into.addView(text(doc?.optJSONObject("wave")?.optString("state").orEmpty(), 14f, col(R.color.fg)).apply {
            // 窄的時候句子一行兩行換來換去，波形會跟著跳：先留兩行
            if (!wideNow() || sideOpen) minLines = 2
            setPadding(dp(16), 0, dp(16), dp(6)); stateLine = this
        })
        playIcon()
    }

    /** 換成另一個波形的（開始撥、回原來的）整頁重畫，其他的只換那塊 */
    private fun playDo(what: String, k: Int = 0, page: Boolean = false) {
        stop()
        val s = NativeNook.chipDo(what, k.toDouble(), 0.0)
        if (what == "play-stop") pumping = 0
        if (page) { doc = JSONObject(s); str(doc!!, "note")?.let(act::toast); act.render() } else got(s)
    }

    /** 自己撥開關（nook-core play.rs，跟電腦版同一套）：點板子上的開關就撥過去，按「跑一次」真的再跑，燈和波形換成新的 */
    private fun fillPlay() {
        val p = doc?.optJSONObject("play")
        str(p ?: JSONObject(), "beat")?.let { beat?.text = it }
        val b = playBox ?: return
        val now = p?.let { JSONObject(it.toString()).apply { remove("beat") }.toString() } ?: ""
        if (now == playWas) return pump()
        playWas = now
        val old = (b.getChildAt(1) as? HorizontalScrollView)?.scrollX ?: 0
        b.removeAllViews()
        if (p == null) return
        val (on, busy) = p.optBoolean("on") to p.optBoolean("busy")
        val tone = str(p, "tone")
        b.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(8), 0)
            val say = if (on || busy || tone == "bad") str(p, "say") else null
            addView(text(say ?: "開關可以自己撥，真的再跑一次看燈怎麼變", 13f, col(if (tone == "bad") R.color.warn else if (tone == "stale") R.color.fg else R.color.muted)).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(8) })
            addView(when {
                busy -> act.soft("不等了") { playDo("play-stop") }
                !on -> act.button("自己撥", true) { playDo("play-on", page = true) }
                tone == "stale" -> act.button("跑一次", true) { playDo("play-run") }
                else -> act.soft("跑一次") { playDo("play-run") }
            })
        })
        if (on) b.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(8), 0)
                fun put(v: View) = addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginEnd = dp(6) })
                if (p.optBoolean("more")) put(act.soft("多跑幾拍") { playDo("play-more") })
                put(act.soft("看原來的波形") { playDo("play-off", page = true) })
                val pokes = p.optJSONArray("pokes") ?: JSONArray()
                for (i in 0 until pokes.length()) put(act.soft("✕ " + pokes.optString(i)) { playDo("play-remove", i) }.apply { contentDescription = "拿掉：" + pokes.optString(i) })
                if (pokes.length() > 1) put(act.soft("全部清掉") { playDo("play-clear") })
            })
            post { scrollTo(old, 0) }
        })
        pump()
    }

    /** 送出去、看跑到哪，一步一步到跑完；離開板子再回來會接著看 */
    private fun pump() {
        if (pumping != 0 || doc?.optJSONObject("play")?.optBoolean("busy") != true) return
        val (n, e) = ++pumps to epoch
        pumping = n
        act.load.execute {
            val j = JSONObject(NativeNook.chipPlay())
            act.ui.post {
                if (n != pumping || e != epoch || act.isDestroyed) return@post
                pumping = 0
                if (j.optBoolean("login")) return@post act.signOut("登入過期了，請重新登入")
                str(j, "error")?.let { return@post act.toast(it) }
                if (!opened || j.optBoolean("stale")) return@post
                str(j, "note")?.let(act::toast)
                // 等的時候又撥、又看別的了：拿現在的，不用那一步帶回來的
                doc = JSONObject(NativeNook.chipView())
                if (doc?.optJSONObject("play")?.optBoolean("busy") == true) fillPlay() else drawNow()
            }
        }
    }

    private fun playIcon() = playKey?.run {
        setImageResource(if (playing != 0) R.drawable.ic_pause_fill else R.drawable.ic_play_fill)
        contentDescription = if (playing != 0) "暫停板子" else "播放板子"
    }

    private fun stop() { playing = 0; playIcon() }

    /** 一步一步走：每步跳到板子上下一個有變化的地方，變化太多的檔一次跳一段（nook-core board.rs） */
    private fun play() {
        if (playing != 0) return stop()
        val n = ++plays
        playing = n; playIcon()
        fun step(first: Boolean) {
            if (playing != n) return
            if (act.isDestroyed || board?.isShown != true) return stop()
            val s = NativeNook.chipDo("board-play", if (first) 1.0 else 0.0, 0.0)
            if (JSONObject(s).optBoolean("stop")) stop()
            got(s)
            if (playing == n) act.ui.postDelayed({ step(false) }, STEP_MS)
        }
        step(true)
    }

    /** 上面那排：時間窗、游標、幾條 */
    private fun fillInfo() {
        val b = info ?: return
        val w = doc?.optJSONObject("wave") ?: return
        str(w, "state")?.let { stateLine?.text = it }
        b.removeAllViews()
        b.addView(text("${w.optString("from")} – ${w.optString("to")}", 13f, col(R.color.fg)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END })
        val cur = str(w, "cursor")
        b.addView(text((cur?.let { "游標 $it・" } ?: "") + "${w.optInt("rows")} 條訊號", 12f, col(R.color.muted)).apply { maxLines = 1 })
    }

    /** 訊號清單（模組 → 訊號，勾了就加進波形） */
    private fun signalList(into: LinearLayout) {
        into.removeAllViews()
        val mods = doc?.optJSONObject("wave")?.optJSONArray("modules") ?: return
        for (i in 0 until mods.length()) {
            val m = mods.getJSONObject(i)
            into.addView(text(m.optString("path"), 12f, col(R.color.accent)).apply { setPadding(dp(4), dp(10), dp(4), dp(2)) })
            val sigs = m.optJSONArray("signals") ?: continue
            for (k in 0 until sigs.length()) {
                val s = sigs.getJSONObject(k)
                val w = s.optInt("width")
                into.addView(CheckBox(act).apply {
                    text = s.optString("name") + if (w > 1) " [${w - 1}:0]" else ""
                    setTextColor(col(R.color.fg)); textSize = 14f; minHeight = dp(44)
                    buttonTintList = android.content.res.ColorStateList.valueOf(col(R.color.accent))
                    isChecked = s.optBoolean("on")
                    setOnCheckedChangeListener { _, _ -> got(NativeNook.chipDo("toggle", s.optInt("id").toDouble(), 0.0)) }
                })
            }
        }
    }

    private fun fillSide() { side?.let(::signalList) }

    private fun pickDialog() {
        val box = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(8)) }
        signalList(box)
        android.app.AlertDialog.Builder(act).setTitle("勾要看的訊號").setView(ScrollView(act).apply { addView(box) })
            .setPositiveButton("好", null).show()
    }

    /** 原始碼畫面上看得到第幾行到第幾行（從 0 起，不含尾），給 Natasha；開著的不是原始碼是 null */
    fun seenLines(): Pair<Int, Int>? {
        val tv = code?.takeIf { shown && doc?.optString("kind") == "src" } ?: return null
        val l = tv.layout ?: return null
        val sv = tv.page() ?: return null
        val top = sv.scrollY - tv.topIn(sv)
        return l.getLineForVertical(top.coerceAtLeast(0)) to l.getLineForVertical((top + sv.height).coerceAtLeast(0)) + 1
    }

    /** 原始碼在哪個捲動的頁裡 */
    private fun View.page(): ScrollView? = parent.let { if (it is ScrollView) it else (it as? View)?.page() }
    /** 第一行離那頁最上面多遠（上面還有標題、步驟、出處） */
    private fun View.topIn(sv: ScrollView) = Rect(0, paddingTop, 1, paddingTop + 1).also { sv.offsetDescendantRectToMyCoords(this, it) }.top

    /** 原始碼選起來的字從哪到哪，給 Natasha；沒選、開著的不是原始碼是 null */
    fun picked(): Pair<Int, Int>? = picked.takeIf { shown && doc?.optString("kind") == "src" }

    /** 原始碼那塊字：記住選了哪裡。點到別處（打字問 Natasha）系統會把選取收掉，選的字改用底色標著，問的時候照樣算選著 */
    @SuppressLint("ViewConstructor")
    private inner class Code : TextView(act) {
        private val tint = BackgroundColorSpan((col(R.color.accent) and 0xffffff) or 0x4d000000)

        override fun onSelectionChanged(a: Int, b: Int) {
            super.onSelectionChanged(a, b)
            if (a != b && minOf(a, b) >= 0) picked = minOf(a, b) to maxOf(a, b)
            else if (isFocused) picked = null // 沒焦點時收成一點是系統收的，不是他取消
        }

        override fun onFocusChanged(on: Boolean, direction: Int, from: Rect?) {
            super.onFocusChanged(on, direction, from)
            if (on && !hasSelection()) picked = null
            mark(!on)
        }

        /** 選的字標上底色；有焦點時系統自己畫選取，不用標 */
        fun mark(show: Boolean) {
            val s = text as? Spannable ?: return
            s.removeSpan(tint)
            val (a, b) = picked?.takeIf { show && it.second <= s.length } ?: return
            s.setSpan(tint, a, b, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
        }
    }

    /** head 是標題到出處那幾排，跟程式一起捲 */
    private fun srcView(head: View, lines: JSONArray): View {
        val sb = SpannableStringBuilder()
        val tone = mapOf("kw" to col(R.color.accent), "dir" to col(R.color.accent), "cmt" to col(R.color.muted),
            "num" to col(R.color.warn), "str" to col(R.color.warn))
        val width = lines.length().toString().length
        for (i in 0 until lines.length()) {
            val n = sb.length
            sb.append((i + 1).toString().padStart(width)).append("  ")
            sb.setSpan(ForegroundColorSpan(col(R.color.muted) and 0xFFFFFF or 0x80000000.toInt()), n, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            val segs = lines.getJSONArray(i)
            for (k in 0 until segs.length()) {
                val seg = segs.getJSONArray(k)
                val a = sb.length
                sb.append(seg.getString(0))
                val kind = seg.getString(1)
                tone[kind]?.let { sb.setSpan(ForegroundColorSpan(it), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE) }
                if (kind == "kw") sb.setSpan(StyleSpan(Typeface.BOLD), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                if (kind == "cmt") sb.setSpan(StyleSpan(Typeface.ITALIC), a, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            }
            if (i + 1 == goto) sb.setSpan(BackgroundColorSpan((col(R.color.accent) and 0xffffff) or 0x2e000000), n, sb.length, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
            if (i + 1 < lines.length()) sb.append('\n')
        }
        val tv = Code().apply {
            textSize = 13f; setTextColor(col(R.color.fg))
            typeface = Typeface.MONOSPACE; setText(sb); setTextIsSelectable(true)
            setPadding(dp(12), dp(8), dp(16), dp(24))
            mark(true) // 重排畫面：原本選著的照樣標
        }
        val wasX = code?.takeIf { drawn === doc }?.parent as? HorizontalScrollView
        val wasY = wasX?.page()
        // 要捲到指定那行的，捲好才算畫過：還沒捲又重畫，下一次照樣捲
        val jump = wasY == null && goto in 1..lines.length()
        code = tv; drawn = doc.takeIf { !jump }
        return ScrollView(act).apply {
            // 長行不折：左右捲（原始碼折行對不齊）
            val across = HorizontalScrollView(act).apply { addView(tv) }
            addView(LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; addView(head); addView(across) })
            if (wasY != null) { val (x, y) = wasX.scrollX to wasY.scrollY; post { scrollTo(0, y); across.scrollTo(x, 0) } }
            // 不折行，第幾行就是版面的第幾行；捲到畫面上三分之一
            else if (jump) post { drawn = doc; tv.layout?.let { l -> scrollTo(0, (tv.topIn(this) + l.getLineTop(goto - 1) - height / 3).coerceAtLeast(0)) } }
        }
    }

    // ---- 電路圖 ----

    private var sch: SchImg? = null
    /** 圖下面那行：選到的元件、導線 */
    private var schInfo: TextView? = null
    /** 選到的元件寫在哪一行：點了打開那個檔 */
    private var schSrc: TextView? = null
    /** 點了東西：圖下面的說明換成「看第 N 行」「問 Natasha」（同一塊、一樣高，圖不會跳） */
    private var schAct: View? = null
    private var schHint: View? = null
    /** 「進去看」「再往回看」 */
    private var schGo: TextView? = null
    private var schAsk: View? = null
    /** 圖上面：走到哪一層、這張只有一段時說明和「換一個點」 */
    private var schTop: LinearLayout? = null
    private var schAt = ""

    private fun schView(): View {
        val bar = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(8), 0); minimumHeight = dp(48) }
        schInfo = text("", 13f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
        bar.addView(schInfo, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        schSrc = act.soft("") {
            val ex = doc?.let { d -> str(d, "example")?.let { it to fileAt(d) } }
            doc?.optJSONObject("src")?.let { s -> openAt(s.optString("design"), s.optString("file"), s.optInt("line"), null, null) }
            fromSch = ex
        }
        bar.addView(act.soft("全部") { got(NativeNook.chipDo("full", 0.0, 0.0)) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(4) })
        val img = SchImg().also { sch = it }
        val go = LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL or Gravity.END; setPadding(dp(16), 0, dp(8), 0)
            addView(act.soft("") { got(NativeNook.chipDo("sch-go", 0.0, 0.0)) }.also { schGo = it }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { rightMargin = dp(8) })
            addView(schSrc)
            addView(act.soft("問 Natasha") { doc?.let { str(it, "ask") }?.let { act.natGo(); act.natAsk(it) } }.also { schAsk = it }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
        }
        val hint = text("兩指放大、拖曳移動・點元件看它是什麼、寫在哪一行（圖太小先放大）・點導線看整條接到哪", 12f, col(R.color.muted)).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(4), dp(16), dp(4)); maxLines = 2
        }
        schAct = go; schHint = hint
        val foot = FrameLayout(act).apply {
            addView(hint, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT)); addView(go, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        }
        schTop = LinearLayout(act).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), 0) }
        schAt = ""
        fillSch()
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            addView(schTop)
            addView(bar)
            addView(img, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            addView(foot, LinearLayout.LayoutParams(MATCH_PARENT, dp(56)))
        }
    }

    private fun fillSch() {
        val d = doc ?: return
        schInfo?.text = d.optString("info")
        fillSchTop(d)
        val go = str(d, "go")
        schGo?.apply { visibility = if (go == null) View.GONE else View.VISIBLE; text = go }
        schAsk?.visibility = if (str(d, "ask") == null) View.GONE else View.VISIBLE
        val on = str(d, "ask") != null || go != null
        schAct?.visibility = if (on) View.VISIBLE else View.GONE
        schHint?.visibility = if (on) View.INVISIBLE else View.VISIBLE
        val s = d.optJSONObject("src")
        schSrc?.apply {
            visibility = if (s == null) View.GONE else View.VISIBLE
            if (s != null) text = "看第 ${s.optInt("line")} 行"
            contentDescription = s?.let { "看 ${it.optString("file")} 第 ${it.optInt("line")} 行" }
        }
    }

    /** 走到哪一層：「top › cpu」點了回去；只有一段的寫是從哪裡往回看，可以換 */
    private fun fillSchTop(d: JSONObject) {
        val box = schTop ?: return
        val at = d.optJSONArray("crumbs") ?: JSONArray()
        val layer = str(d, "layer")
        // 拖、縮放時每一格都會來：沒換層就不重排
        if (schAt == "$at$layer") return
        schAt = "$at$layer"
        box.removeAllViews()
        val n = at.length()
        if (n > 1) box.addView(act.sideRow((0 until n).map { i ->
            act.chip((if (i > 0) "› " else "") + at.optString(i), i == n - 1) { if (i < n - 1) got(NativeNook.chipDo("sch-crumb", i.toDouble(), 0.0)) }
        }, 0))
        if (layer != null) box.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text(layer, 13f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.soft("換一個點") { pickPoint() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
        })
    }

    /** 從哪個輸出或暫存器往回看：打字找、點了換 */
    private fun pickPoint() {
        val j = JSONObject(NativeNook.chipDo("sch-points", 0.0, 0.0))
        val all = j.optJSONArray("list") ?: return
        val names = (0 until all.length()).map { all.getJSONObject(it).let { p -> p.optString("label") + if (p.optBoolean("register")) "　暫存器" else "　輸出" } }
        var hits = names.indices.toList()
        val rows = android.widget.ArrayAdapter<String>(act, android.R.layout.simple_list_item_1, ArrayList(names))
        val find = android.widget.EditText(act).apply {
            hint = "找名字"; isSingleLine = true; textSize = 16f
            addTextChangedListener(object : android.text.TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(s: android.text.Editable?) {
                    hits = names.indices.filter { names[it].contains(s.toString().trim(), true) }
                    rows.clear(); rows.addAll(hits.map(names::get))
                }
            })
        }
        val list = android.widget.ListView(act).apply { adapter = rows }
        val box = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), 0)
            addView(find)
            addView(list, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        val dlg = android.app.AlertDialog.Builder(act).setTitle("從哪裡往回看").setView(box).setNegativeButton("取消", null).show()
        list.setOnItemClickListener { _, _, i, _ -> dlg.dismiss(); hits.getOrNull(i)?.let { got(NativeNook.chipDo("sch-from", it.toDouble(), 0.0)) } }
    }

    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class SchImg : ImageView(act) {
        private val d get() = act.resources.displayMetrics.density.toDouble()
        private var busy = false
        private var more = false
        private val scale = ScaleGestureDetector(act, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(g: ScaleGestureDetector): Boolean {
                NativeNook.chipDo("zoom-at", g.focusX / d, g.focusY / d)
                got(NativeNook.chipDo("zoom", g.scaleFactor.toDouble(), 0.0))
                return true
            }
        })
        private val gest = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true
            override fun onSingleTapUp(e: MotionEvent): Boolean { got(NativeNook.chipDo("tap", e.x / d, e.y / d)); return true }
            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
                if (!scale.isInProgress) got(NativeNook.chipDo("pan", -dx / d, -dy / d))
                return true
            }
        })

        init {
            scaleType = ScaleType.FIT_XY
            setBackgroundColor(BG)
            contentDescription = "電路圖"
            setOnTouchListener { v, e ->
                v.parent?.requestDisallowInterceptTouchEvent(true)
                scale.onTouchEvent(e); gest.onTouchEvent(e); true
            }
        }

        fun redraw() {
            if (width <= 0 || height <= 0) return
            if (busy) { more = true; return }
            busy = true; more = false
            val (w, h, e) = Triple(width / d, height / d, epoch)
            draw.execute {
                val bmp = NativeNook.chipSch(w, h, d)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                act.ui.post {
                    busy = false
                    if (e != epoch || act.isDestroyed) return@post
                    if (bmp != null && sch === this) setImageBitmap(bmp)
                    if (more) redraw()
                }
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w > 0 && h > 0) post { redraw() }
        }
    }

    // ---- 波形圖 ----

    private fun redraw() {
        val v = wave ?: return
        if (v.width <= 0 || v.height <= 0) return
        if (drawing) { again = true; return }
        drawing = true; again = false
        val d = act.resources.displayMetrics.density.toDouble()
        val (w, h, e) = Triple(v.width / d, v.height / d, epoch)
        val b = board
        val bw = (b?.width ?: 0) / d
        val cap = boardCap / d
        draw.execute {
            fun bmp(png: ByteArray?): Bitmap? = png?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            val bmp = bmp(NativeNook.chipWave(w, h, d))
            val lit = if (bw > 0) bmp(NativeNook.chipBoard(bw, d, cap)) else null
            val spot = if (lit != null && stateLine != null) JSONObject(NativeNook.chipView()).optJSONObject("wave")?.optJSONArray("stateAt") else null
            act.ui.post {
                drawing = false
                if (e != epoch || act.isDestroyed) return@post
                if (bmp != null && wave === v) v.setImageBitmap(bmp)
                if (lit != null && board === b) b?.setImageBitmap(lit)
                if (spot != null && board === b) b?.post { showState(b, spot.optDouble(0) * d, spot.optDouble(1) * d) }
                // 畫的時候游標、時間窗動了（拖、捏）：上面那排跟著換
                if (wave === v) fillInfo()
                if (again) redraw()
            }
        }
    }

    /** 板子放不下整張狀態圖時，捲到現在的狀態看得見（px） */
    private fun showState(b: BoardImg, top: Double, bottom: Double) {
        val s = b.parent as? ScrollView ?: return
        if (top == spotWas) return
        spotWas = top
        val pad = dp(24)
        if (bottom + pad > s.scrollY + s.height) s.smoothScrollTo(0, (bottom + pad - s.height).toInt())
        else if (top - pad < s.scrollY) s.smoothScrollTo(0, (top - pad).toInt())
    }

    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class WaveImg : ImageView(act) {
        private val d get() = act.resources.displayMetrics.density.toDouble()
        /** 上下拖還沒滿一列的那段（dp） */
        private var rowAcc = 0.0
        private val scale = ScaleGestureDetector(act, object : ScaleGestureDetector.SimpleOnScaleGestureListener() {
            override fun onScale(g: ScaleGestureDetector): Boolean {
                got(NativeNook.chipDo("zoom", g.focusX / d, g.scaleFactor.toDouble()))
                return true
            }
        })
        private val gest = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
            override fun onDown(e: MotionEvent) = true
            override fun onSingleTapUp(e: MotionEvent): Boolean {
                got(NativeNook.chipDo("tap", e.x / d, e.y / d)); return true
            }
            override fun onScroll(e1: MotionEvent?, e2: MotionEvent, dx: Float, dy: Float): Boolean {
                if (scale.isInProgress) return true
                if (kotlin.math.abs(dx) >= kotlin.math.abs(dy)) {
                    // 手指往右（dx<0）＝往前看
                    got(NativeNook.chipDo("pan", -dx / d, 0.0))
                } else {
                    rowAcc += dy / d
                    val rows = (rowAcc / ROW_DP).toInt()
                    if (rows != 0) { rowAcc -= rows * ROW_DP; got(NativeNook.chipDo("scroll", rows.toDouble(), 0.0)) }
                }
                return true
            }
        })

        init {
            scaleType = ScaleType.FIT_XY
            setBackgroundColor(BG)
            contentDescription = "波形"
            setOnTouchListener { v, e ->
                // 在波形上拖動時，外層不要搶走（橫向捲動、返回手勢以外）
                v.parent?.requestDisallowInterceptTouchEvent(true)
                scale.onTouchEvent(e); gest.onTouchEvent(e); true
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w > 0 && h > 0) post { redraw() }
        }
    }

    /**
     * 會動的電路圖（#1452）：底圖畫一次，線的顏色、點、電壓每一格向 core 要（跟電腦版同一套）疊上去。
     * 下一格是 onDraw 排的，看不到、換頁了就自己停
     */
    private inner class CircuitImg : ImageView(act) {
        private val d = act.resources.displayMetrics.density
        private val paint = Paint(Paint.ANTI_ALIAS_FLAG)
        private var paused = false
        private var last = 0L
        private var seek = -1.0
        /** 下一格只排一個：旋鈕換了另外叫 invalidate()，多畫一次不能多一條重畫鏈 */
        private val tick = Runnable { invalidate() }
        private var seekBar: SeekBar? = null
        private var time: TextView? = null

        init { scaleType = ScaleType.FIT_XY; setBackgroundColor(BG); contentDescription = "電路圖：線的顏色是電壓、點是電流" }

        fun bar(): View {
            lateinit var key: TextView
            key = act.soft("暫停") {
                paused = !paused; last = 0L; key.text = if (paused) "播放" else "暫停"; invalidate()
            }
            val at = SeekBar(act).apply {
                max = 1000; contentDescription = "時間"; minimumHeight = dp(48)
                setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                    override fun onProgressChanged(b: SeekBar, p: Int, user: Boolean) {
                        if (!user) return
                        paused = true; key.text = "播放"; seek = p / 1000.0; this@CircuitImg.invalidate()
                    }
                    override fun onStartTrackingTouch(b: SeekBar) {}
                    override fun onStopTrackingTouch(b: SeekBar) {}
                })
            }.also { seekBar = it }
            val ms = text("", 12f, col(R.color.muted)).also { time = it }
            return LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(12), 0)
                addView(key); addView(at, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(ms)
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w <= 0 || h <= 0) return
            draw.execute {
                val png = NativeNook.chipCircuit((w / d).toDouble(), (h / d).toDouble(), d.toDouble())
                val bmp = png?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                act.ui.post { if (circuit === this) setImageBitmap(bmp) }
            }
        }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            if (drawable == null) return
            val now = SystemClock.uptimeMillis()
            val dt = if (paused || last == 0L) 0.0 else (now - last) / 1000.0
            last = now
            val f = NativeNook.chipCircuitFrame(dt, seek, (width / d).toDouble(), (height / d).toDouble())
            seek = -1.0
            // 答案蓋著、這個組合沒有算：只有圖
            val o = if (f == "null") null else JSONObject(f)
            curve?.cursor = o?.takeIf { !it.isNull("cursor") }?.optDouble("cursor")?.toFloat()
            if (o != null) {
                paint.strokeWidth = 2.5f * d; paint.strokeCap = Paint.Cap.ROUND
                val lines = o.getJSONArray("lines")
                for (i in 0 until lines.length()) {
                    val l = lines.getJSONArray(i)
                    paint.color = 0xFF000000.toInt() or l.getInt(4)
                    canvas.drawLine(l.getDouble(0).toFloat() * d, l.getDouble(1).toFloat() * d, l.getDouble(2).toFloat() * d, l.getDouble(3).toFloat() * d, paint)
                }
                paint.color = 0xFF000000.toInt() or o.getInt("fg")
                val dots = o.getJSONArray("dots")
                for (i in 0 until dots.length()) {
                    val p = dots.getJSONArray(i)
                    canvas.drawCircle(p.getDouble(0).toFloat() * d, p.getDouble(1).toFloat() * d, 2.5f * d, paint)
                }
                paint.textSize = 12f * d
                val labels = o.getJSONArray("labels")
                for (i in 0 until labels.length()) {
                    val l = labels.getJSONArray(i)
                    val side = l.getInt(3)
                    paint.textAlign = if (side == 2) Paint.Align.LEFT else Paint.Align.CENTER
                    val x = l.getDouble(0).toFloat() * d + if (side == 2) 4 * d else 0f
                    // drawText 的 y 是字的底線
                    val y = l.getDouble(1).toFloat() * d + when (side) { 0 -> -4 * d; 1 -> 13 * d; else -> 4 * d }
                    canvas.drawText(l.getString(2), x, y, paint)
                }
                if (!paused) seekBar?.progress = (o.getDouble("at") * 1000).roundToInt()
                time?.text = String.format(Locale.US, "第 %.1f 毫秒", o.getDouble("ms"))
            }
            removeCallbacks(tick)
            // 這個組合沒有算的只有圖，不用一直重畫（換旋鈕會再叫 invalidate）
            if (o == null) last = 0L else if (!paused) postDelayed(tick, 33)
        }
    }

    /** 改數值的曲線：這一格亮的、上一格淡的 */
    @SuppressLint("ViewConstructor")
    private inner class CurveImg : ImageView(act) {
        private var busy = false
        private var more = false
        private val line = Paint().apply { strokeWidth = act.resources.displayMetrics.density }

        /** 電路圖播到的那一刻（CSS 像素）：畫一條直線 */
        var cursor: Float? = null
            set(x) { if (field != x) { field = x; invalidate() } }

        override fun onDraw(canvas: Canvas) {
            super.onDraw(canvas)
            val x = (cursor ?: return) * act.resources.displayMetrics.density
            line.color = 0xAAE6E6E6.toInt()
            canvas.drawLine(x, 0f, x, height.toFloat(), line)
        }

        init { scaleType = ScaleType.FIT_XY; setBackgroundColor(BG) }

        /** 答案蓋著的時候，點一下、拖著畫都是在猜 */
        @SuppressLint("ClickableViewAccessibility")
        override fun onTouchEvent(e: MotionEvent): Boolean {
            if (sweep?.optJSONObject("guess")?.optBoolean("covered") != true) return super.onTouchEvent(e)
            if (e.actionMasked != MotionEvent.ACTION_DOWN && e.actionMasked != MotionEvent.ACTION_MOVE) return true
            parent.requestDisallowInterceptTouchEvent(true)
            val d = act.resources.displayMetrics.density
            sweepPen((e.x / d).toDouble(), (e.y / d).toDouble())
            return true
        }

        fun redraw() {
            if (width <= 0 || height <= 0) return
            if (busy) { more = true; return }
            busy = true; more = false
            val d = act.resources.displayMetrics.density.toDouble()
            val (w, h) = width / d to height / d
            draw.execute {
                val png = NativeNook.chipSweep(w, h, d)
                val bmp = png?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                act.ui.post {
                    busy = false
                    if (act.isDestroyed || curve !== this) return@post
                    setImageBitmap(bmp) // 這個組合沒有算：清掉，不留上一格的
                    if (more) redraw()
                }
            }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            post { redraw() }
        }
    }

    /** 板子的圖：寬是整欄、高照圖；點零件，下面的波形就選那一條 */
    @SuppressLint("ViewConstructor", "ClickableViewAccessibility")
    private inner class BoardImg : ImageView(act) {
        init {
            adjustViewBounds = true
            setBackgroundColor(BG)
            minimumHeight = dp(80)
            val d = act.resources.displayMetrics.density.toDouble()
            val tap = GestureDetector(act, object : GestureDetector.SimpleOnGestureListener() {
                override fun onDown(e: MotionEvent) = true
                override fun onSingleTapUp(e: MotionEvent): Boolean { got(NativeNook.chipDo("board-tap", e.x / d, e.y / d)); return true }
            })
            setOnTouchListener { _, e -> tap.onTouchEvent(e) }
        }

        override fun onSizeChanged(w: Int, h: Int, ow: Int, oh: Int) {
            super.onSizeChanged(w, h, ow, oh)
            if (w != ow) post { redraw() }
        }
    }

    companion object {
        /** 播放時每一步停多久（同電腦版 chip/board.rs） */
        const val STEP_MS = 450L
        /** NookActivity.TABS 裡的號碼 */
        const val TAB = 7
        /** 從十二站開動手題（tapped） */
        private const val LABS = "labs"
        private const val MINE = "mine"
        /** 晶片全圖等多久、從哪裡點的 */
        private const val MAP = "chip-map"
        const val OPEN_NOTE = "下載、打開中…"
        /** 不用「…中…」結尾：合成要幾秒到幾十秒，8 秒就說「比平常久」是騙人；真的太久由 Rust 回錯誤 */
        const val SCH_NOTE = "正在準備電路圖，沒合成過的要等幾秒，好了自己打開"
        /** 合成出來的網表、chipOpen 的第幾個檔（chip.rs 的 CIRCUIT） */
        const val NETLIST = "netlist.json"
        const val CIRCUIT = -2
        /** nook-draw wave.rs 的 ROW_H（一列多高，dp） */
        const val ROW_DP = 28.0
        /** nook-draw chip_theme 的底色（還沒畫好時先塗這個，不閃白） */
        const val BG = 0xFF14171C.toInt()
        const val LEAF_URL = "https://appassets.androidplatform.net/leaf"
        val KIND = mapOf("wave" to "波形", "src" to "原始碼", "gds" to "版圖", "sch" to "電路圖")
    }
}
