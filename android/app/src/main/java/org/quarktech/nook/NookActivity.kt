package org.quarktech.nook

import android.Manifest
import android.animation.ArgbEvaluator
import android.annotation.SuppressLint
import android.app.Activity
import android.content.Context
import android.content.pm.PackageManager
import android.graphics.Canvas
import android.graphics.Paint
import android.graphics.RadialGradient
import android.graphics.Rect
import android.graphics.RectF
import android.graphics.Shader
import android.media.AudioManager
import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.MotionEvent
import android.content.BroadcastReceiver
import android.content.ComponentName
import android.content.Intent
import android.content.IntentFilter
import android.content.res.ColorStateList
import android.content.pm.ApplicationInfo
import android.content.res.Configuration
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Typeface
import android.graphics.drawable.ClipDrawable
import android.graphics.drawable.ColorDrawable
import android.graphics.drawable.GradientDrawable
import android.graphics.drawable.LayerDrawable
import android.net.Uri
import android.os.Build
import android.os.Bundle
import android.os.Handler
import android.os.Looper
import android.os.SystemClock
import android.text.Editable
import android.text.SpannableString
import android.text.Spanned
import android.text.SpannableStringBuilder
import android.text.TextUtils
import android.text.TextWatcher
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.RelativeSizeSpan
import android.text.style.StyleSpan
import android.text.style.UnderlineSpan
import android.util.Log
import android.util.LruCache
import android.view.Gravity
import android.view.KeyEvent
import android.view.View
import android.view.ViewConfiguration
import android.view.ViewGroup
import android.view.ViewTreeObserver
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.WindowInsets
import android.view.WindowInsetsController
import android.view.WindowManager
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import android.widget.AbsListView
import android.widget.BaseAdapter
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.ListView
import android.widget.PopupWindow
import android.widget.ProgressBar
import android.widget.SeekBar
import android.widget.ScrollView
import android.widget.LinearLayout
import android.widget.TextView
import android.widget.Toast
import android.window.OnBackInvokedCallback
import android.window.OnBackInvokedDispatcher
import androidx.media3.common.MediaItem
import androidx.media3.common.MediaMetadata
import androidx.media3.common.Player
import androidx.media3.session.MediaController
import androidx.media3.session.SessionToken
import com.google.common.util.concurrent.ListenableFuture
import org.json.JSONArray
import org.json.JSONObject
import org.quarktech.voice.MIC_ASK
import org.quarktech.voice.Recorder
import org.quarktech.voice.Speaker
import org.quarktech.voice.Talk
import org.quarktech.voice.plugged
import org.quarktech.auth.KeyVault
import java.io.ByteArrayInputStream
import java.io.File
import java.io.IOException
import java.nio.ByteBuffer
import java.util.TimeZone
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicReference
import kotlin.math.abs
import kotlin.math.roundToInt

internal fun thinkingWord(teacher: Boolean, wrote: Boolean, doing: String?): String =
    when {
        teacher -> "老師在想"
        wrote -> "她在想"
        else -> doing ?: "送出中"
    }

/** 關掉 App 時畫著哪一串對話（只記鍵和名字） */
/** 字幕框跳到對話裡那則：框起來多久（毫秒，同電腦版） */
private const val GOTO_LIT = 4000L

/**
 * Nook 第 1 步（#311）：登入 → 書庫書架 → 點書下載、在閱讀器打開，進度和劃線存回後端。
 * 資料都走 nook-jni（NativeNook），這裡只畫。照 qt-app 用平台的 View；androidx 只有 Reader 的 webkit 和影音的 Media3（PlayerService）。
 * 版面照視窗大小分（設計稿 §3.2）：窄的（外螢幕直）底部分頁；寬的（內螢幕）或矮的（外螢幕橫）左邊導覽列。
 * 摺開、摺合、轉向不重建（manifest 的 configChanges），只重新排版，WebView 和讀到哪都留著。
 */
class NookActivity : Activity() {
    internal companion object {
        const val TAG = "nook"
        const val KEY_PREFS = "nook-key"
        /** 按了登出、後端的金鑰還沒撤完：整個 App 一個，畫面重建也看得到 */
        @Volatile private var leaving = false
        /** 這次開著 App 按過「結束」：打字、打開她都不再自己開始聊。Natasha、老師同一個；整個 App 一個，轉向、攤開重建畫面不忘。
         *  再按一直聊、說話、講解這類按鈕，或登出就清掉 */
        private var chatEnded = false
        /** 這次開著 App 跳過麥克風權限視窗了：打字問的不再跳 */
        private var micAsked = false
        const val OPENING = "打開中…"
        const val REQ_EXPORT = 41
        const val REQ_SAVE_BOOK = 42
        /**
         * 人物的畫圖執行緒，整個 App 一條（不跟著 Activity）：Activity 重建時舊的下載還沒完，
         * 下載、登出刪模型也照順序，不會兩條同時寫、或刪完才又存進來
         */
        val drawer = Executors.newSingleThreadExecutor { Thread(it, "nook-avatar") }
        const val SITE = "https://www.quarktech.org"
        // 後端白名單的 Android client（桌面是 nook＋loopback 47914）；同意後網站用 intent 指定本 App 導回 DONE
        const val CLIENT = "nook-android"
        const val DONE = "/api/v1/trend/link/nook/done"
        const val OPEN_CLASSROOM = "/nook/open/classroom"
        /** 內螢幕 Wiki 左欄（分類樹）多寬，dp */
        const val WIKI_SIDE = 280
        // appassets 是 Android 留給 App 自己攔的網域，不會真的連出去
        const val WIKI_URL = "https://appassets.androidplatform.net/wiki"
        val TABS = listOf("館藏", "影音", "Wiki", "熱門", "Natasha", "設定", "教室", "晶片", "LLM")
        /** 導覽列、選單的順序（同桌面側欄）；號碼是 tab */
        val ORDER = listOf(0, 1, 2, 3, 6, 7, 8, 4, 5)
        /** 等多久算太久 */
        const val SLOW = 8_000L
        /** 拿不到的說法都這樣開頭：[say] 會給「再試一次」 */
        val BAD = listOf("拿不到", "打不開", "搜尋不到：", "圖書館載入失敗", "無法載入", "讀不到")
        /** 照 TABS 的順序 */
        val NAV = intArrayOf(R.drawable.ic_library_big, R.drawable.ic_headphones, R.drawable.ic_book_open_text, R.drawable.ic_flame,
            R.drawable.ic_message_circle, R.drawable.ic_settings, R.drawable.ic_graduation_cap, R.drawable.ic_cpu, R.drawable.ic_brain_circuit)
    }

    private val vault = KeyVault("nook-key", KEY_PREFS)
    // 書架、開書、頁面訊息、存進度照順序跑（nook-jni 的規定）；封面另外兩條
    internal val net = Executors.newSingleThreadExecutor()
    internal val pics = Executors.newFixedThreadPool(2)
    /** 只拿資料來看的（清單、一頁、統計）各走各的：一支卡住，別頁和「再試一次」照樣送得出去（站長 12/24）。
     *  誰先誰後由各頁自己的號碼認；要排在存進度後面的（關書、關影音）仍走 [net] */
    internal val load = Executors.newCachedThreadPool { Thread(it, "nook-load") }
    /** Wiki 讀到哪、讀多久：自己排一條，連線慢時不佔著 [net] 讓別的跟著等 */
    private val ticks = Executors.newSingleThreadExecutor()
    /** 各頁這次從什麼時候開始等（[say] 用） */
    private val waits = HashMap<String, Long>()
    /** 抓整本書檔（打開、下載原檔）：大本的要好一陣子，不能佔著 [net] 讓別頁跟著等 */
    private val fetch = Executors.newFixedThreadPool(2)
    private class BookFetch {
        val start = SystemClock.elapsedRealtime()
        var line = OPENING
        var slow = false
    }
    private val fetching = ConcurrentHashMap<Long, BookFetch>()
    internal val ui = Handler(Looper.getMainLooper())

    /** 後端網址；debug 版可用 intent 的 nook_api 換成假後端（同桌面的 NOOK_API） */
    private var site = SITE
    @Volatile internal var signedIn = false
        private set
    internal var tab = 0
    /** 登入頁或書架上的一行說明 */
    private var note: String? = null
    private var books = JSONArray()
    /** 書架的找書（同桌面 shelf::pick，在 Rust 篩）：分類、子分類、難度、類型、排序；domains 是 books() 回的分類，resume 是繼續閱讀 */
    private val shelfPick = BookFilter()
    private var shelfSorts = JSONArray()
    /** 「進度」那個下拉：讀到一半、讀完、沒讀過各幾本（Rust 算的），都沒讀過是空的 */
    private var shelfReads = JSONArray()
    private var shelfTotal = 0
    /** 有書在整理進 wiki：隔一陣子安靜重拿書架，徽章才會動；不在書架上就再等 */
    private var shelfPoll = 0L
    private val pollShelf = object : Runnable {
        override fun run() {
            if (signedIn && shown && tab == 0 && reading == null) loadShelf(true) else if (signedIn) ui.postDelayed(this, shelfPoll)
        }
    }
    private var domains: JSONObject? = null
    private var resume = JSONArray()
    private var shelfBox: EditText? = null
    /** 繼續閱讀那排；打字時只重填它和格子，不整頁重排（搜尋框才不會掉焦點） */
    private var resumeRow: LinearLayout? = null
    /** 書庫顯示我的劃線（null 是書架）；mineMore：還有下一批 */
    private var mine: JSONArray? = null
    /** 書庫的圖書館（策展收進來的書），畫面在 Library.kt */
    private val library by lazy { Library(this) }
    private var mineMore = false
    private var mineNote: String? = null
    /** 我的劃線的搜尋框（留著重用，重畫不掉字）、選的顏色、清單和顏色那排（打字時就地換，不整頁重畫） */
    private var mineBox: EditText? = null
    private var mineRgb = ""
    private var mineList: LinearLayout? = null
    private var mineHead: LinearLayout? = null
    /** 熱門（清單、影片、報告、播放器）：狀態在 Rust，畫面在 Hot.kt */
    private val hot by lazy { Hot(this) }
    private val anna by lazy { Anna(this) }
    private val upload by lazy { Upload(this) }
    private val wikiQueue by lazy { WikiQueue(this) }
    internal val classroom by lazy { Classroom(this) }
    private val links by lazy { Links(this) }
    private val wikiSrc by lazy { WikiSrc(this) }
    /** 晶片（#757）：範例、波形、原始碼；狀態在 Rust，畫面在 Chip.kt */
    internal val chip by lazy { Chip(this) }
    /** 模型設計台：算式和狀態在 Rust，畫面在 Llm.kt */
    internal val llm by lazy { Llm(this) }

    // Wiki（第 4 步）：開著的那頁 {slug,title,html,csp}、返回用的上一頁、搜尋結果或書目（有就顯示清單）
    private var wiki: JSONObject? = null
    private var wikiNote: String? = null
    /** 提示那行的「再試一次」做什麼（開頁、搜尋、書目） */
    private var wikiAgain: () -> Unit = {}
    private val wikiTrail = ArrayList<String>()
    private val wikiSpots = HashMap<String, Float>() // 返回清單裡每頁離開時捲到幾成
    private var wikiFrom = -1 // 從哪個分頁跳來的（-1 不是跳來的），返回退完跳來之後看的頁就回那裡
    private var wikiFromAt = 0 // 剛跳來時 wikiTrail 有幾頁
    private var bookTab = -1 // 從別的分頁開的書：關書回那一頁（-1 是回館藏）
    private var wikiHits: JSONArray? = null
    /** 從搜尋結果點開的那頁：開它時 wikiTrail 有幾頁、那份結果。跟 wikiHits 同時有＝已經返回到結果，底下那頁退掉了（同電腦版 wiki/hits.rs） */
    private class WikiCame(val depth: Int, val hits: JSONArray, val q: String)
    private var wikiCame: WikiCame? = null
    private var wikiQ = ""
    private var wikiBooks: JSONArray? = null
    /** 看清單：分類樹，或 wikiByBook 是書目 */
    private var wikiShowBooks = false
    private var wikiByBook = false
    private val wikiTree by lazy { WikiTree(this) }
    private val wikiFind by lazy { WikiFind(this) }
    /** 每日複習卡（#757）：開著就蓋掉頁面；牌堆在 Rust，畫面在 Review.kt */
    private val review by lazy { Review(this) }
    private var wikiReview = false
    /** 最近一次摸 Wiki 頁（捲、點）：3 分鐘內才算在讀；wikiHold 是剛接回上次那段、還沒自己動過（不存位置） */
    private var wikiTouched = 0L
    private var wikiHold = false
    /** 換深淺色、字大小重建後要捲回整頁的幾分之幾（字大小變了，像素對不上）；捲好、換頁就清掉 */
    private var wikiBackTo: Float? = null
    private fun wikiFull(w: WebView) = maxOf(1f, w.contentHeight * resources.displayMetrics.density)
    /** 頁首捲走時最後讀到的位置（px）：頁首跟著頁捲，要按「原書」得捲回頂端，這時用它對章 */
    private var wikiReadY = 0
    /** 上次看到讀到這頁的幾成：網頁程序被系統收掉時照這個接回來 */
    private var wikiReadAt = 0f
    private var wikiHead: View? = null
    /** 每 5 秒（同桌面）：記讀到哪、累計閱讀時間；規則在 Rust */
    private val wikiTicker = object : Runnable {
        override fun run() { wikiTick(true); ui.postDelayed(this, 5000) }
    }
    /** 搜尋／跳到（浮動選單最上面那顆） */
    private val find by lazy { Find(this) }
    private var wikiSeq = 0
    /** 搜尋、書目另外算：開頁取消它們；它們不取消還在開的頁（不然 Rust 已經換頁、畫面還是舊的） */
    private var wikiListSeq = 0
    private var wikiWeb: WebView? = null
    /** Wiki 內文字級（百分比，同桌面、網頁的 A-／A+：80–160、一次 10）；存在這支手機，不跨裝置 */
    private val wikiPrefs by lazy { getSharedPreferences("wiki", MODE_PRIVATE) }
    /** 內螢幕的分類欄：開著嗎。收起來內容用滿整個寬度，記在這台 */
    private var wikiSide: Boolean
        get() = wide && !wikiPrefs.getBoolean("fold", false)
        set(on) { wikiPrefs.edit().putBoolean("fold", !on).apply(); render() }
    private var wikiScale = -1
    /** 這個 WebView 套字級前的 textZoom（系統字大小 × App 字大小） */
    private var wikiZoom0 = 100
    /** 網頁上面空出頁首那麼高（WebView 的執行緒讀） */
    @Volatile private var wikiTop = ""
    /** 載進 WebView 的那頁用的是哪個 wikiTop：轉向、摺合後頁首變高變矮（窄的才有分類列），對不上就重載，不然上面空一塊或蓋到字 */
    @Volatile private var wikiTopIn = ""
    private var wikiBox: EditText? = null
    /** 影音：清單（mediaList 回的）、開著的那集（mediaOpen 回的；null 是看清單）、循環鈕亮哪幾顆（mediaLoop 回的） */
    // Natasha（第 5 步）：對話、念稿、按住說話；HTTP 走 talkNet（不擋書的那條 net），念稿在 Speaker 自己的執行緒
    // 換頁就換成那頁自己的對話（#1317、#1473）：規則在 Rust（電腦版同一份），natLines、natOlder、natTopic、natLabel 只由 [natThread] 換
    private var natLines: JSONArray? = null
    /** 收著幾則更早聊的（字幕框要找的比拿回來的還早） */
    private var natOlder = 0
    /** 現在是哪一串（#870）：每個在看的東西一串；null 是一般那串 */
    private var natTopic: String? = null
    private var natLabel = "一般"
    private var natHint: String? = null // 問她時會不會帶上他正在寫的程式（寫在「在聊」下面）
    /** 這串還沒說過話時點了就問的幾句（照在聊什麼，Rust 給） */
    private val natStarts: List<String> get() {
        val page = when (if (tab == 4) natFrom else tab) { 0 -> "library"; 1 -> "media"; 3 -> "trend"; 6 -> "classroom"; else -> "" }
        return JSONArray(NativeNook.natashaStarters(natTopic ?: "", page)).let { a -> (0 until a.length()).map(a::getString) }
    }
    private var natNote: String? = null
    /** 手機自己放進對話的（剛說的、寫到一半的）用負的編號 */
    private var natOwn = -10L
    /** 沒送出去的那句（對話裡哪一則、字、當時在看的、附的圖）：「再送一次」用 */
    internal class Unsent(val id: Long, val text: String, val here: String, val along: Pictures.Along, val why: String) {
        fun current(cache: PictureCache) = if (along.ink == 0L || cache.pending(along.ink) != null) this
            else Unsent(id, text, here, Pictures.Along(along.shots), why)
    }
    private var natUnsent: Unsent? = null
    internal val boards by lazy { Boards(this) }
    /** 手寫板多高（dp），他拖過就記著 */
    internal var padTall: Int
        get() = natPrefs.getInt("pad", 280)
        set(v) = natPrefs.edit().putInt("pad", v).apply()
    internal val pictures by lazy { Pictures(this, ::picturesChanged, { natNote = it; natFill() }) { if (natNote == Pictures.FITTING) { natNote = null; natFill() } } }
    private var natPartial = ""
    /** 寫到一半先交的圖（#778）：畫在寫到一半的那則下面，寫完那則自己有 */
    private var natFig: JSONObject? = null
    /** 正在念的那則帶圖，念到圖那句轉頭看它（[natMark] 換，畫圖執行緒讀） */
    @Volatile private var natFigRead = false
    /** 她回答裡的圖；最高半個視窗，扣掉上下的列（標題、念稿、輸入）整張和圖說還看得完 */
    private val natFigs by lazy { Figs(this, "Natasha 給的圖", null, NativeNook::natashaFigure,
        { (resources.displayMetrics.heightPixels * (if (natSheet) natTall else 1f)).toInt().let { maxOf(dp(120), minOf(it / 2, it - dp(360))) } }, ::natFigPut) }
    /** 最下面那則有圖時：那則的字、它的圖（[natStop]） */
    private var natFigLast: Pair<View, View>? = null
    /** 圖剛放進去：接下來捲過去要慢慢捲，看得出來是往下長 */
    private var natFigAt = 0L
    /** 邊寫邊出字：natPartial 已經顯示到第幾個 byte、畫出來的字、都出來了沒 */
    private var natShown = 0
    private var natTyped = ""
    private var natCaught = true
    /** 寫完換上存好的那則，字從剛剛顯示到的地方接著長（#1253）：第幾則、整則、顯示到第幾個 byte、畫出來的字 */
    private class Tail(val line: Int, val body: String, var shown: Int, var text: String)
    private var natTail: Tail? = null
    /** 這一輪有沒有念出過一句；上次叫醒她是什麼時候 */
    private var natVoiced = false
    private var natWoke = 0L
    /** 還沒有字時寫的：她在做什麼（null：剛送出）、照原樣寫不數秒（額度暫停）、這句什麼時候送的 */
    private var natDoing: String? = null
    private var natHeld = false
    private var natAsked = 0L
    private var natLooking: String? = null
    // 這三個人物的畫圖執行緒也會讀
    @Volatile private var natJob = -1L
    /** 她正在寫、剛寫完在念的是哪一輪：他插話時告訴後端講到哪（[natHearTo]）。整理重點、別串的不算 */
    private var natTold = -1L
    /** 他插話時聽到哪（natashaSay 的 follow.cut），跟著下一句送 */
    private var natHeard: JSONObject? = null
    /** 送出中的那句是第幾輪；回來前他又說了一句，那句就把這輪一起收走（只有 talkNet 和收到回覆時動） */
    @Volatile private var natLate: Pair<Int, Long>? = null
    @Volatile private var natAsking = false
    private var natHearing = false
        set(v) { val was = field; field = v; if (was != v) boards.hears("") }
    /** 這塊板的對象（空的是 Natasha）正在聽寫他剛講的 */
    internal fun hearing(k: String) = if (k.isEmpty()) natHearing else teacher.hearing
    /** 第幾次聽寫：聽寫中再按一下就取消，晚到的結果不理 */
    private var natHears = 0
    private var natSeq = 0
    /** 正在替哪支影片整理重點（不念出來，寫好交給 Hot 存）；null 是一般對話 */
    internal var natNotes: String? = null
        private set
    /** 登出一次加一：上一個帳號的載入回來就丟掉 */
    private var natEpoch = 0
    /** 對話串：0 還沒拿、1 拿中、2 拿到了 */
    private var natLoad = 0
    private var natOpens = 0
    /** 閱讀器旁邊開著 Natasha（寬螢幕並排，窄的蓋在書上） */
    private var natSide = false
    /** 夠寬時她在每一頁旁邊（同電腦版右欄）：換頁、開書都留著；收起來（折疊機合上）就不佔，攤開又回來 */
    private var natDock = false
    private val canDock get() = resources.configuration.screenWidthDp >= DOCK_MIN
    /** 她浮在正在看的那頁右下角（不換頁、不分割畫面，站長 #1037／#1047）；換到別頁就收起來 */
    internal var natSheet = false
        private set
    /** 浮著的她佔多高：他拉過的記住，攤開折起共用 */
    internal val natTall get() = if (tab == 3 && hot.watching) SHEET_VIDEO else if (natLift && Boards.isOpen("")) SHEET_MAX else natTallSet
    /** 開著手寫板時先升到最高，不然板子把對話整個擠掉；他自己拉過、收起板子就照他原本的 */
    private var natLift = true
    private var natTallNow: (() -> Unit)? = null
    /** 浮著的她多寬：大螢幕開著手寫板時用整個寬度，左邊對話、右邊板子 */
    private val natCardW get() = if (resources.configuration.screenWidthDp > 760 && !Boards.isOpen("")) dp(720) else MATCH_PARENT
    internal fun natPadFlip(on: Boolean) { natLift = on; if (tab == 4 && !natSheet && natW == 0 && wide) render() else natTallNow?.invoke() }
    /** 最矮：扣掉標題、念稿、輸入那幾列，對話還看得到一張小圖和圖說（折起、橫放時比例要高一點） */
    private val natLow get() = (440f / resources.configuration.screenHeightDp).coerceIn(SHEET_MIN, SHEET)
    private var natTallSet
        get() = natPrefs.getFloat("tall", SHEET).coerceIn(natLow, SHEET_MAX)
        set(v) = natPrefs.edit().putFloat("tall", v).apply()
    /** 他按過「放到旁邊」：下次打開她就直接在旁邊，重開 App 也記得；按「浮在下面」才改回來。放不下時照樣浮著 */
    private var natAside
        get() = natPrefs.getBoolean("aside", false)
        set(v) = natPrefs.edit().putBoolean("aside", v).apply()
    private val natPrefs by lazy { getSharedPreferences("natasha", MODE_PRIVATE) }
    /** 她下面那頁（[webPage]）：她變高變矮，頁尾跟著空 */
    internal var natUnder: View? = null
    private var natSheetAt = ""
    /** 她在旁邊是因為浮不下（橫放、攤開看影片）：轉回來、合上時回到浮窗，不然看不到她、聲音還在念 */
    private var natMoved = false
    /** 正在看的是哪一頁 */
    private fun natPlace() = "$tab/${reading?.optLong("id")}/${tab == 6 && classroom.lesson.shown}"
    /** 旁邊那欄 Natasha 現在佔多寬（dp）；沒並排是 0 */
    internal val natW: Int get() {
        val c = resources.configuration
        val book = natSide && reading != null && tab != 2 && (c.screenWidthDp >= 600 || c.screenHeightDp < 480)
        return if (signedIn && (book || (natDock && canDock && tab != 4))) NAT_W else 0
    }
    /** 切到 Natasha 分頁前在哪一頁：context 照它給 */
    private var natFrom = 0
    /** 切過去那一刻那一頁畫面上的字（[onScreen]）：她整頁時那一頁已經不在畫面上 */
    private var natLeft: JSONArray? = null
    /** 影音：講解展開在第幾句下面（不換頁、不分割畫面，站長 12/23 #1037）；-1 沒開 */
    private var natCue = -1
    /** 影音：問過 Natasha 的句子（#1211，mediaAsked 的 on）：第幾句→那句的問答（舊的在前）；askedRaw 是原樣，沒變不重畫 */
    private var asked: Map<Int, JSONArray> = emptyMap()
    private var askedRaw = ""
    /** 記號點開的那句（-1 沒開）；舊的問答點開了哪幾則（最新的一直開著） */
    private var askedOpen = -1
    private val askedOld = mutableSetOf<Long>()
    /** 字幕框按「到對話裡看前後」要找的那則（-1 沒有）、框到什麼時候（0 還沒捲過去） */
    private var natGoto = -1L
    private var natGotoLit = 0L
    /** 按了「到對話裡看前後」沒跳成的：null 是拿過前後那段還是沒有，字是沒拿到的原因（鈕留著再按） */
    private val askedFar = mutableMapOf<Long, String?>()
    /** 展開之後問了幾次：只列這幾次的，更早的在「整段對話」 */
    private var natCueAsks = 0
    private var cueChat: LinearLayout? = null
    private var cueTalk: View? = null
    /** 「請 Natasha 講解」的那段字（選的字或畫面上那段）：下一句帶進 here.selection，送了就清 */
    private var natWikiSel: String? = null
    /** Wiki 頁上選著的字（哪一頁, 字）：自己打字、說話問的下一句也帶；取消選取、換頁、送了就清 */
    private var wikiSel: Pair<String, String>? = null
    @Volatile private var rec: Recorder? = null
    /** 一直聊的麥克風：暫停時是 null（真的關掉，不是開著不送） */
    @Volatile private var talk: Talk? = null
    /** 按了一直聊，到結束為止（暫停也算）。多久暫停、結束由 Rust 看（chatTick） */
    @Volatile private var chatting = false
    /** 在跟誰聊：true 是正在上的那堂課的老師，false 是 Natasha */
    @Volatile private var withTeacher = false
    private val natChatting get() = chatting && !withTeacher
    internal val teacherChatting get() = chatting && withTeacher
    internal val teacher get() = classroom.lesson
    /** 在聊的那位的喇叭 */
    private val chatSpeaker get() = if (withTeacher) teacher.speaker() else speaker
    /** 在最前面：分割畫面點到另一邊的 App 時還看得到，但不是 */
    private var top = false
    /** 暫停時是哪一串、接著哪些麥克風和耳機：回來一樣才接著聽 */
    private var chatTopic: String? = null
    private var chatPlugged = emptySet<Pair<Int, String>>()
    /** 下面都是開機後幾毫秒：按下去、暫停、接著聽、別的聲音最後一次在播、被別的聲音搶走（0 是沒有） */
    private var chatSince = 0L
    private var chatPausedAt = 0L
    private var chatBackAt = 0L
    private var chatLoudAt = 0L
    private var chatLostAt = 0L
    /** 為什麼那位在念時聽不到他：問下一句 natNote 就清掉了，這份留到結束 */
    private var chatWhy = ""
    /** 暫停時、接著聽時那一列寫的 */
    private var chatSaid = ""
    /** 暫停的時候來電了：不自己接著聽 */
    private var chatCalled = false
    private val chatCalls by lazy { if (Build.VERSION.SDK_INT < 31) null else AudioManager.OnModeChangedListener { if (talk == null && it != AudioManager.MODE_NORMAL && SystemClock.uptimeMillis() - chatPausedAt > 1000) chatCalled = true } }
    /** 他說了「等一下」：咳嗽、聽不出字也不接著念，他下一句（說、打字、按鈕問）或按繼續才出聲 */
    private var natStay = false
    /** 他開口了，她先停著（是一句話還是咳嗽，聽寫回來由核心說）；還有在聽寫的 */
    private val chatHeld get() = NativeNook.chatTurn() and 1 != 0
    private val chatWait get() = NativeNook.chatTurn() and 2 != 0
    private val chatFirm get() = NativeNook.chatTurn() and 4 != 0
    /** 結束聊天時她還在寫的那一輪：字照樣寫完，不念 */
    private var chatMute = -1
    /** 這句送出時接著的耳機、喇叭 */
    private var natPlugged = emptySet<Pair<Int, String>>()
    /** 耳機拔掉、藍牙斷了，系統會改用喇叭：正在念的都停，她和老師還沒開口的也不念 */
    private val unplug = object : BroadcastReceiver() {
        override fun onReceive(c: Context, i: Intent) {
            if (speaker.speaking || aloud && (natAsking || natJob >= 0)) { chatMute = natSeq; speaker.stop(); if (natNote == null) natNote = EARS; natFill(); natBarTick() }
            classroom.lesson.unplugged()
            hushWiki()
        }
    }
    /** 「在聽」那一列：Natasha 的、老師的 */
    private var natChatBar: ChatBar? = null
    private var teacherBar: ChatBar? = null
    /** 剛剛沒開始聊，要寫給他看的那句（沒有權限、別的 App 在用麥克風）；送出一句會清掉提示，送完再寫 */
    private var chatWhyNot: String? = null
    /** 自己的麥克風什麼時候關的：系統要一下子才放掉，那時不算別的 App 在用 */
    @Volatile internal var micShut = -10_000L
    /** 她念到一半被插話的時刻：先停下來看著他，再聽 */
    @Volatile private var chatCut = -1000L
    private var natGoing: android.widget.ImageView? = null
    private val listens = Executors.newFixedThreadPool(2)
    /** 她的回答要念出來：設定開著，或正在一直聊 */
    private val aloud get() = natChatting && natSeq != chatMute || look.getBoolean("voice")
    /** 她最近寫到的那句的語氣：還沒開始念、關了念稿時的臉 */
    @Volatile private var natMood: String? = null
    /** 人物（nook-draw 在畫面外畫，wgpu）：一條畫圖執行緒下載模型、開 GPU、約 30fps 畫進 Bitmap；畫不起來照舊用立繪 */
    private val avRunning = AtomicBoolean()
    /** UI 換上上一張之前不畫下一張（兩張輪流，畫的那張不會是畫面上那張） */
    private val avPending = AtomicBoolean()
    /** 畫面上那個人物；null 是沒在畫面上 */
    @Volatile private var avFig: Figure? = null
    /** 他剛答了題，畫圖執行緒下一幀讓人物演一下（對了高興、錯了可惜） */
    private val avReact = AtomicReference<String?>()
    internal fun avAnswered(ok: Boolean) { if (avFig != null) avReact.set(if (ok) "praise" else "regret") }
    /** 上次失敗的時間：一分鐘內不再試，照舊用立繪 */
    @Volatile private var avFailed = 0L
    @Volatile private var avFailedWho: String? = null
    // 下面三個只有畫圖執行緒碰：開著的大小（avatarClose 後歸零）、讀回的 buffer、輪流的兩張
    private var avSize = 0 to 0
    private var avBuf: ByteBuffer = ByteBuffer.allocateDirect(4)
    private val avBmps = arrayOfNulls<Bitmap>(2)
    private var avNext = 0
    private var recCancel = false
    private var natBox: EditText? = null
    private var natChat: LinearLayout? = null
    /** 她整理好、等他按的那張（#1303） */
    private val draft by lazy { DraftCard(this, pictures, { natTopic.orEmpty() }, { natJob < 0 && !natAsking && natTail == null && natReading() == null && natLoad == 2 }) { got -> if (got != null) { natThread("merge", "topic" to natTopic, "lines" to got, "keep" to natUnsent?.id); natOpens++; pictures.again(); natFigs.again() }; natFill() } }
    /** 她那欄正蓋著全文 */
    private val draftOpen get() = natChat.let { it != null && it !== cueChat && it.isShown } && draft.reading
    private var natScroll: ScrollView? = null
    private var natTalk: TextView? = null
    /** 她這次回答念的句子（念稿控制列：上一句、下一句、點一句跳過去）；插話、新問題清掉 */
    private val natScript = mutableListOf<String>()
    /** 每句在那則回答原文的哪裡（byte，nook-jni 給的，跟 natScript 一一對應） */
    private val natSpots = mutableListOf<Pair<Int, Int>>()
    /** 每句的語氣（跟 natScript 一一對應，null 是平常臉）：念到哪句人物的臉就換成哪句的。每次換一份新的，畫圖執行緒讀 */
    @Volatile private var natFeels = listOf<String?>()
    /** 重念的是對話串第幾則；null 是她正在回、剛回的那則 */
    private var natReread: Int? = null
    /** 排出來的她那幾則：第幾則（寫到一半的是 -1）→ 原文、排好的字；念到哪句標在這上面 */
    private val natRich = mutableMapOf<Int, Pair<String, Rich>>()
    /** 正在念的那句在哪個字框的第幾個字（[natAim] 照它捲） */
    private var natSpotAt: Pair<TextView, Int>? = null
    /** 寫到一半的那則泡泡：只多了字就只重排它 */
    private var natLive: LinearLayout? = null
    /** 還沒有字時那一行（[natWaiting]） */
    private var natWait: TextView? = null
    /** 標著的：第幾則、哪一段；變了才重標 */
    private var natMarked: Pair<Int, Pair<Int, Int>>? = null
    /** 使用者自己捲走了：不再拉回最新一句或正在念的那句，問新的、點上下句才回去 */
    private var natAway = false
    /** 這次捲動是手指捲的（不是程式捲過去的） */
    private var natTouch = false
    /** 念稿列的句子是換串前那一串的：念完就收起來 */
    private var natStray = false
    private var natFull = false // 對話那塊現在是草稿的全文
    private var natFullY = 0 // 看全文之前捲到哪
    /** 控制列上一次標的那句（念完後留在最後那句） */
    private var natAt = 0
    private var natBar: LinearLayout? = null
    /** 控制列上一次畫的狀態：句子、念到哪、暫停、在念；變了才重畫 */
    private var natTight = false
    private var natBarDrawn: List<Any>? = null
    private val talkNet = Executors.newSingleThreadExecutor()
    // 念稿沒空、要重新登入走 natErr；其他念不出來（斷線、5xx）也寫一行，不然只是沒聲音（站長 12/18 23:25）
    val audio by lazy { getSystemService(AudioManager::class.java) }
    private val natSpeaker = lazy {
        natVoice(audio, { j -> ui.post { if (signedIn) natErr(j, "") } }, onFail = { j ->
            if (!j.optBoolean("busy") && !j.optBoolean("login")) ui.post { natNote = "念不出來" + (str(j, "error")?.let { "：$it" } ?: ""); natFill() }
        })
    }
    private val speaker by natSpeaker
    /** Wiki 朗讀（第一次點音檔連結才開）；換頁、登出停 */
    private var wikiSpeaker: Speaker? = null
    /** 最後點的音檔連結、它的聲波圖（逐句的小檔才有）、聲波圖放在哪個框 */
    private var wikiClip: String? = null
    private var wikiWave: WaveBar? = null
    private var wikiBoxOut: ViewGroup? = null

    private var media: JSONObject? = null
    private var mediaNote: String? = null
    /** 影音篩選（同桌面）：來源、選了來源時的分類；null 是全部。shown 是篩完的那份 */
    private var mediaSrc: String? = null
    private var mediaCat: String? = null
    /** 每句下面都顯示中譯 */
    private var zhAll = false
    /** 沒全開時只看這一句的中譯（同桌面「中」）；-1 是沒有，換集清掉 */
    private var zhOne = -1
    /** 逐字稿那塊換成這集的聽力教材（mediaOpen 的 study）；單字圖畫好的放這裡（null 是畫不出來），換集清掉 */
    internal var lessonOn = false
        private set
    private val lessonPics = HashMap<Int, Bitmap?>()
    /** 有集在整理：隔一陣子安靜重拿；不在清單上就再等（同 pollShelf） */
    private val pollMedia = object : Runnable {
        override fun run() {
            if (signedIn && shown && tab == 1 && study == 0 && ep == null && reading == null) loadMedia(true) else if (signedIn) ui.postDelayed(this, 20_000)
        }
    }
    private var epShown = JSONArray()
    internal var ep: JSONObject? = null
        private set
    private var epNote: String? = null
    private var loopNow = JSONObject()
    /** 跟讀：每句念完自動停（同桌面 P）；換集留著，聽寫時不停（syncShadow） */
    private var shadowOn = false
    /** 正在念第幾句（-1 沒有）、念到第幾個字、拖著進度條 */
    internal var curCue = -1
        private set
    private var said = 0
    private var dragging = false
    /** 播放在 PlayerService；畫面在前景時用 MediaController 接（onStop 放掉） */
    internal var ctl: MediaController? = null
        private set
    private var ctlWait: ListenableFuture<MediaController>? = null
    /** 播放畫面每一格要更新的 */
    private var playBtn: ImageView? = null
    private var timeText: TextView? = null
    private var seek: SeekBar? = null
    private var epNoteView: TextView? = null
    private var termView: TextView? = null
    /** 重點詞那行右邊：這集有幾個存過的字 */
    private var savedView: TextView? = null
    /** 練習（同桌面）：0 一般、1 聽寫、2 填空；規則在 nook_core::media，這裡只記作答 */
    internal var mode = 0
        private set
    /** 聽寫：現在那句（mediaDict 回的）、送出後每個字對不對、按了顯示答案、念完停過了、對幾個字、總共幾個字 */
    private var dict = JSONObject()
    private var dictEasy = false
    private var dictDiff: JSONArray? = null
    private var dictShown = false
    private var dictPaused = false
    private var dictOk = 0
    private var dictAll = 0
    /** 填空：每句挖哪幾段（mediaCloze 回的）、每格的結果（第幾句 to 第幾格 → 1 對、2 看了答案、3 錯）、現在填哪格 */
    private var clozeLevel = "medium"
    private var blanks = JSONArray()
    private val blankSt = HashMap<Pair<Int, Int>, Int>()
    private var blankAt: Pair<Int, Int>? = null
    /** 聽寫、填空共用的輸入框；重排時留著才不會掉字。fillPractice 只重填練習區，不整頁重排（鍵盤才不會收起來） */
    private val ansBox by lazy {
        EditText(this).apply {
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            inputType = android.text.InputType.TYPE_CLASS_TEXT or android.text.InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            setOnEditorActionListener { _, _, _ -> if (mode == 1) { if (dictDone()) dictNext() else dictSubmit() } else blankCheck(); true }
        }
    }
    private var fillPractice: (() -> Unit)? = null
    /** 練習時鍵盤一開就收起來的控制項（橫放時它們會把題目和輸入框擠到看不見） */
    internal var kbHide = emptyList<View>()
    /** 打字時 [kbHide] 都讓開；開著手寫板、上下疊時人物讓開，對話才看得到 */
    internal fun kbFit(kb: Boolean = window.decorView.rootWindowInsets?.isVisible(WindowInsets.Type.ime()) == true) =
        kbHide.forEach { it.visibility = if (kb || it is Figure && boards.stacked) View.GONE else View.VISIBLE }
    /** 影音頁上面的分頁：0 影音資料、1 聽力測驗、2 單字庫、3 統計 */
    internal var study = 0
        private set
    private val stats = MediaStats(this)
    /** 單字庫（#1276）：字幕小卡、我的單字、複習 */
    private val words by lazy { Words(this) }
    /** 測驗現在的樣子（quizLoad／quizDo 回的）、單字庫（vocab 回的）、篩過留下第幾個字、選的來源（null 全部） */
    private var quiz: JSONObject? = null
    private var podDlg: android.app.AlertDialog? = null
    private var quizNote: String? = null
    private var voc: JSONObject? = null
    private var vocNote: String? = null
    private var vocAsks = 0
    private var quizAsks = 0
    private var vocShown = IntArray(0)
    private var vocSrc: String? = null
    private var vocCount: TextView? = null
    private val vocAdapter = WordAdapter()
    private val vocHead by lazy { LinearLayout(this).apply { orientation = LinearLayout.VERTICAL } }
    /** 一排幾個字：寬 200dp、間隔 20dp 放得下幾個 */
    private var vocCols = 1
    private val vocList by lazy {
        RowList(this).apply {
            divider = null; clipToPadding = false
            descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS // 頁首的搜尋框要拿得到焦點
            addHeaderView(vocHead, null, false)
            adapter = vocAdapter
            addOnLayoutChangeListener { _, l, _, r, _, _, _, _, _ ->
                val n = maxOf(1, (r - l - dp(32) + dp(20)) / dp(200 + 20))
                if (n != vocCols) { vocCols = n; post { vocAdapter.notifyDataSetChanged() } }
            }
        }
    }
    private val vocBox by lazy {
        EditText(this).apply {
            hint = "搜尋單字、詞性、等級、來源"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) = pickVocab()
            })
        }
    }
    @Volatile internal var shown = false
        private set
    private val epAdapter = EpisodeAdapter()
    private val cueAdapter = CueAdapter()
    /** 影音清單上方（繼續播放、選集員建議、來源）：跟書架一樣放頁首，跟著卡片一起捲 */
    private val epHead by lazy { LinearLayout(this).apply { orientation = LinearLayout.VERTICAL } }
    /** 影音清單上面的繼續播放和推薦、找到幾集（mediaFound） */
    private var epMore: View? = null
    private var epFound: TextView? = null
    private val mediaBox by lazy {
        EditText(this).apply {
            hint = "搜尋片名、來源"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) = pickMedia()
            })
        }
    }
    /** 一排幾張影音卡片：寬 180dp、間隔 12dp 放得下幾張，最少 2（同網頁） */
    private var epCols = 2
    private val epList by lazy {
        RowList(this).apply {
            divider = null; clipToPadding = false
            addHeaderView(epHead, null, false)
            adapter = epAdapter
            addOnLayoutChangeListener { _, l, _, r, _, _, _, _, _ ->
                val n = maxOf(2, (r - l - dp(32) + dp(12)) / dp(180 + 12))
                if (n != epCols) { epCols = n; post { epAdapter.notifyDataSetChanged() } }
            }
        }
    }
    /** 選集員的建議全部列出來（平常先露 3 集） */
    private var sugAll = false
    /** 播放頁上面那些（標題、封面、速度、練習）：放在逐字稿的頁首一起捲 */
    private val cueHead by lazy { LinearLayout(this).apply { orientation = LinearLayout.VERTICAL } }
    /** 念到哪捲到哪；自己捲開了就不拉回來，捲回看得到那句、或按了上一句下一句再跟 */
    private var cueFollow = true
    private val cueList by lazy {
        ListView(this).apply {
            addHeaderView(cueHead, null, false)
            adapter = cueAdapter; divider = null; clipToPadding = false
            setOnScrollListener(object : AbsListView.OnScrollListener {
                override fun onScroll(v: AbsListView, a: Int, n: Int, all: Int) {}
                override fun onScrollStateChanged(v: AbsListView, s: Int) {
                    if (s == AbsListView.OnScrollListener.SCROLL_STATE_TOUCH_SCROLL) { cueFollow = false; if (natCue >= 0) natAway = true }
                    if (s == AbsListView.OnScrollListener.SCROLL_STATE_IDLE && curCue + headerViewsCount in firstVisiblePosition..lastVisiblePosition) cueFollow = true
                }
            })
            setOnItemClickListener { _, _, at, _ ->
                val i = at - headerViewsCount
                if (natCue < 0 && words.tap(i)) return@setOnItemClickListener
                closeTalk()
                NativeNook.mediaPick(i)
                if (mode != 2) return@setOnItemClickListener seekTo(cueAdapter.getItem(i).getLong(0))
                // 填空：從這句播，換填這句還沒填的第一格
                playFrom(cueAdapter.getItem(i).getLong(0))
                nextBlank(i)?.takeIf { it.first == i }?.let { pickBlank(it) }
            }
            // 長按一句：複製，或只看這句的中譯（網頁是滑過去看）
            setOnItemLongClickListener { _, v, at, _ ->
                val i = at - headerViewsCount
                val r = v.tag as? CueRow
                if (i !in 0 until cueAdapter.count || r == null || mode != 0) return@setOnItemLongClickListener false
                val zh = if (zhAll || cueAdapter.getItem(i).isNull(4)) null
                    else Pair(if (i == zhOne) "收起中譯" else "看這句的中譯") { toggleZhOne(i) }
                pick.ask(v, listOf(r.line, r.zh).filter { it.visibility == View.VISIBLE }.joinToString("\n") { it.text }, zh)
            }
        }
    }
    /** 有 key 沒值：拿過了、沒有封面 */
    private val covers = HashMap<Long, Bitmap?>()
    /** 開著的那本（書架的那筆） */
    private var reading: JSONObject? = null
    private var readNote: String? = null
    /** 關掉再開時接回來的那本（id） */
    private var bookBack: Long? = null
    private var openLine: TextView? = null // 打開中那句：下載時就地換成收到多少，不整頁重畫
    private var readFrom: String? = null
    /** 閱讀器全螢幕：系統列、App 的標題列收起來（頁面 ⋯ 選單切換，返回鍵離開） */
    private var readFull = false
    /** 匯出筆記：選好存哪之前 Markdown 先放這個暫存檔（不放記憶體：選的時候 Activity 可能被回收重建；不放 Bundle：筆記多會超過上限） */
    private val exportFile get() = File(cacheDir, "export.md")
    /** 下載原檔：選存檔位置時記著是哪本（重建時存進 Bundle） */
    private var saveBookOf: JSONObject? = null
    /** 重建回來的：分頁照存的，不因為服務還在播就跳到影音 */
    private var keepTab = false
    private var web: WebView? = null
    /** 書頁往上移時，下面空出來那塊的底色（跟書頁一樣） */
    private var webTail = Color.TRANSPARENT
    /** Natasha 浮著會蓋住選的那段時，書頁往上移多少；收起她、翻頁就回來 */
    private var webUp = 0f
    /** 退出全螢幕書頁變小也會回報位置，不是翻頁：移上去後到這時候、又沒摸過書頁的回報不歸零 */
    private var webHold = 0L
    /** 開著的書在閱讀器裡的網址 */
    private var bookUrl = ""
    private val adapter = ShelfAdapter()
    /** 書架上方（搜尋、篩選、繼續閱讀）：放在清單的頁首，跟書一起捲（站長 12/17：下面能捲的太少） */
    private val shelfHead by lazy { LinearLayout(this).apply { orientation = LinearLayout.VERTICAL } }
    /** 一排幾本：寬 136dp、間隔 12dp 放得下幾本（同原本 GridView 的 AUTO_FIT） */
    private var cols = 1
    internal fun columns(w: Int) = maxOf(1, (w - dp(32) + dp(12)) / dp(136 + 12))
    /** 書一排一列（ListView 才有頁首、又只建看得到的那幾排，封面不會一次全抓） */
    private val grid by lazy {
        RowList(this).apply {
            divider = null
            clipToPadding = false
            descendantFocusability = ViewGroup.FOCUS_AFTER_DESCENDANTS // 頁首的搜尋框要拿得到焦點
            addHeaderView(shelfHead, null, false)
            adapter = this@NookActivity.adapter
            addOnLayoutChangeListener { _, l, _, r, _, _, _, _, _ ->
                val n = columns(r - l)
                if (n != cols) { cols = n; post { this@NookActivity.adapter.notifyDataSetChanged() } }
            }
        }
    }

    // ---- 外觀（#544）：規則和色票在 nook_core::look；深淺色、字大小蓋在這個 Activity 的設定上，對話框、開關也一起跟 ----

    @Volatile internal lateinit var look: JSONObject // 畫圖執行緒也讀（人物的臉）
    private var sysNight = false
    private val tones = HashMap<Int, Int>()

    private fun lookDo(ctx: Context, set: String?) = JSONObject(NativeNook.look(File(ctx.noBackupFilesDir, "look.json").path, set, sysNight))

    override fun attachBaseContext(base: Context) {
        super.attachBaseContext(base)
        val c = base.resources.configuration
        sysNight = (c.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
        look = lookDo(base, null)
        val t = look.getJSONObject("c")
        mapOf(R.color.bg to "bg", R.color.panel to "panel", R.color.fg to "fg", R.color.muted to "muted", R.color.line to "line",
            R.color.accent to "accent", R.color.bad to "series5", R.color.ok to "ok", R.color.warn to "warn", R.color.blue to "series2")
            .forEach { (id, k) -> tones[id] = t.getInt(k) or (0xFF shl 24) }
        applyOverrideConfiguration(Configuration().apply {
            fontScale = c.fontScale * look.getDouble("scale").toFloat()
            uiMode = (c.uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                if (look.getBoolean("dark")) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO
        })
    }

    /** 改一項外觀：存好就整個重建（留著的網頁、輸入框才會一起換色），回到設定頁同一個位置 */
    private fun setLook(set: String) {
        if (upPct >= 0) return toast("新版下載完再換")
        val r = lookDo(this, set)
        if (!r.isNull("error")) return toast(r.getString("error"))
        if (r.toString() == look.toString()) return // 按了已經選的
        recreate()
    }

    /** 改一項不影響畫面顏色、大小的（開啟時、Natasha）：存好重畫設定頁就好 */
    internal fun setPref(set: String) {
        val r = lookDo(this, set)
        if (!r.isNull("error")) return toast(r.getString("error"))
        look = r
        if (tab == 5) render()
    }

    override fun onSaveInstanceState(out: Bundle) {
        super.onSaveInstanceState(out)
        savePlace(out)
    }

    /** 現在在哪：畫面重建、關掉再開都照這份回來 */
    private fun savePlace(out: Bundle) {
        hot.save(out)
        ep?.takeIf { it.has("url") }?.let { out.putString("ep", JSONObject().put("id", it.optString("id")).put("title", it.optString("title")).toString()) }
        out.putInt("natFrom", natFrom)
        if (tab == 5) out.putInt("settings", scrolledTo["設定"] ?: 0)
        if (tab == 6) out.putString("lesson", classroom.lesson.tutor)
        if (tab == Llm.TAB) out.putString("llmAt", llm.at())
        if (tab == Chip.TAB) out.putString("chipAt", chip.at())
        out.putString("spots", JSONObject(scrolledTo as Map<*, *>).toString()); out.putString("folds", chip.folds())
        out.putInt("tab", tab); out.putBoolean("natDock", natDock); out.putBoolean("natMoved", natMoved); if (natSheet) out.putString("natSheet", natSheetAt)
        reading?.let { out.putString("book", it.toString()); out.putString("bookFrom", readFrom?.let(NativeNook::bookFrom)); out.putBoolean("readFull", readFull); out.putInt("bookTab", bookTab) }
        saveBookOf?.let { out.putString("saveBookOf", it.toString()) }
        wiki?.optString("slug")?.let { out.putString("wiki", it) }
        out.putFloat("wikiY", wikiBackTo ?: wikiWeb?.let { it.scrollY / wikiFull(it) } ?: 0f)
        out.putStringArrayList("wikiTrail", wikiTrail); out.putStringArrayList("wikiSpots", ArrayList(wikiTrail.map { "${wikiSpots[it] ?: 0f}" })); out.putInt("wikiFrom", wikiFrom); out.putInt("wikiFromAt", wikiFromAt)
        out.putInt("study", study); words.save(out)
    }

    /** 關掉 App（滑掉、更新）前最後在哪；設定頁不算，留著進設定前那份。登出就刪 */
    private val placeFile get() = File(noBackupFilesDir, "place.json")

    private fun keepPlace() {
        if (!signedIn || tab == 5) return
        val b = Bundle().also(::savePlace)
        val j = JSONObject()
        @Suppress("DEPRECATION")
        for (k in b.keySet()) j.put(k, b.get(k).let { if (it is List<*>) JSONArray(it) else it })
        try { placeFile.writeText(j.toString()) } catch (e: IOException) { Log.w(TAG, "上次在哪沒存到：$e") }
    }

    /** 拿出來就刪：萬一接回去的那頁讓 App 當掉，再開就不接了 */
    private fun lastPlace(): Bundle? {
        val j = try { JSONObject(placeFile.readText()) } catch (e: Exception) { null }
        placeFile.delete()
        if (j == null || !look.getBoolean("reopen")) return null
        return Bundle().apply {
            for (k in j.keys()) when (val v = j.get(k)) {
                is Boolean -> putBoolean(k, v)
                is String -> putString(k, v)
                is JSONArray -> putStringArrayList(k, ArrayList((0 until v.length()).map(v::getString)))
                is Number -> if (k == "wikiY") putFloat(k, v.toFloat()) else putInt(k, v.toInt())
            }
            remove("saveBookOf") // 選存檔位置的畫面已經不在了
        }
    }

    private fun wikiFont(): Int {
        if (wikiScale < 0) wikiScale = wikiPrefs.getInt("scale", 100).coerceIn(80, 160)
        return wikiScale
    }

    /** 字級：A− 目前 A+，點目前的回 100%；只放大 Wiki 內文（同桌面、網頁） */
    private fun wikiFontPop(at: View) {
        val pct = text("", 14f, col(R.color.fg), true).apply { gravity = Gravity.CENTER; minWidth = dp(64); minHeight = dp(48); contentDescription = "回原本大小" }
        fun set(v: Int) {
            wikiScale = v.coerceIn(80, 160)
            wikiPrefs.edit().putInt("scale", wikiScale).apply()
            pct.text = "$wikiScale%"
            wikiWeb?.settings?.textZoom = wikiZoom0 * wikiScale / 100
        }
        set(wikiFont())
        pct.setOnClickListener { set(100) }
        pct.background = ripple(ROW_R)
        fun step(s: String, d: Int, told: String) = text(s, 16f, col(R.color.fg), true).apply {
            gravity = Gravity.CENTER; contentDescription = told; background = ripple(ROW_R)
            setOnClickListener { set(wikiFont() + d) }
        }
        val row = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(6), dp(4), dp(6), dp(4))
            background = round(CARD_R, tone("card"))
            addView(step("A−", -10, "字小一點"), LinearLayout.LayoutParams(dp(48), dp(48)))
            addView(pct)
            addView(step("A+", 10, "字大一點"), LinearLayout.LayoutParams(dp(48), dp(48)))
        }
        PopupWindow(row, WRAP_CONTENT, WRAP_CONTENT, true).apply {
            elevation = dp(8).toFloat(); isOutsideTouchable = true
            showAsDropDown(at, -dp(8), dp(4), Gravity.END) // 不貼螢幕邊
        }
    }

    /** 網頁的字跟著設定的字大小（系統的字大小 WebView 自己會算） */
    internal fun WebView.scaleText() { settings.textZoom = (settings.textZoom * look.getDouble("scale")).roundToInt() }

    internal fun col(id: Int) = tones.getValue(id)
    internal fun dp(v: Int) = (v * resources.displayMetrics.density).roundToInt()
    internal fun toast(s: String) = Toast.makeText(this, s, Toast.LENGTH_LONG).show()

    override fun onCreate(b: Bundle?) {
        super.onCreate(b)
        registerReceiver(unplug, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), RECEIVER_NOT_EXPORTED)
        NativeNook.init(File(noBackupFilesDir, "books").path)?.let { note = it }
        val fake = intent.getStringExtra("nook_api")
        if (fake != null && fake.startsWith("http://") && (applicationInfo.flags and ApplicationInfo.FLAG_DEBUGGABLE) != 0) {
            // 只給模擬器測：只收 http，nook-core 再擋成只准本機（127.0.0.1、localhost、[::1]），金鑰不存進保管
            site = fake
            signedIn = NativeNook.setToken(site, intent.getStringExtra("nook_token") ?: "test") == null
            ui.post(::askTrace)
        } else {
            val k = vault.key(this)
            // 真的沒存金鑰才叫 null：清掉上次過期沒清完的書和讀到哪。存著但 Keystore 一時打不開不清；登出還沒做完也不叫，它要用原本那把叫後端撤
            if (k != null || !leaving && !getSharedPreferences(KEY_PREFS, MODE_PRIVATE).contains("ct"))
                signedIn = NativeNook.setToken(site, k) == null && k != null
        }
        val at = b ?: if (signedIn) lastPlace() else null
        at?.getString("spots")?.let { s -> JSONObject(s).let { j -> j.keys().forEach { scrolledTo[it] = j.optInt(it) } } } // 每一頁捲到哪
        at?.getString("folds")?.let(chip::folds)
        natDock = at?.getBoolean("natDock") == true
        natMoved = at?.getBoolean("natMoved") == true
        b?.getInt("settings", -1)?.takeIf { it >= 0 }?.let { tab = 5; scrolledTo["設定"] = it }
        if (signedIn) at?.getString("lesson")?.let { tab = 6; classroom.lesson.restore(it, b == null) } // 摺疊換螢幕、關掉再開：接著上
        render()
        edgeToEdge() // insetsController 要等 setContentView 建好 decor view
        linkBack(intent)
        b?.getString("saveBookOf")?.let { saveBookOf = JSONObject(it) } // 選存檔位置時被回收重建：回來還知道是哪本
        if (b == null) whatsNewOnStart() // 摺疊換螢幕、換深淺色重建時不再跳
        if (signedIn) {
            loadShelf()
            // 系統換深淺色、字大小會重建 Activity，或關掉再開：回到原本的分頁、那本書、那頁 Wiki（設定頁、上課在上面接了）
            if (at != null) {
                keepTab = true
                at.getStringArrayList("wikiTrail")?.let(wikiTrail::addAll)
                at.getStringArrayList("wikiSpots")?.let { l -> wikiTrail.zip(l) { s, y -> y.toFloatOrNull()?.let { wikiSpots[s] = it } } } // 返回也回到那頁看到的地方
                at.getString("wiki")?.let { openWiki(it, false); wikiBackTo = at.getFloat("wikiY").takeIf { y -> y > 0f } }
                at.getString("book")?.let { readFull = at.getBoolean("readFull"); openBook(JSONObject(it), at.getString("bookFrom")); if (b == null) bookBack = reading?.optLong("id") }
                at.getInt("tab", -1).takeIf { it in ORDER && it != 5 && it != 6 && it != tab }?.let(::goTab)
                if (reading != null) bookTab = at.getInt("bookTab", -1)
                wikiFrom = at.getInt("wikiFrom", -1); wikiFromAt = at.getInt("wikiFromAt") // goTab 會清掉
                if (wikiFrom >= 0) render()
                words.restore(at); if (tab == 1) studyBack(at.getInt("study"))
                if (tab == Llm.TAB) at.getString("llmAt")?.let(llm::restore)
                if (tab == Chip.TAB) at.getString("chipAt")?.let(chip::restore)
                natFrom = at.getInt("natFrom") // goTab(4) 記成館藏了
                if (signedIn && at.containsKey("video")) hot.reopen(at.getBoolean("video"), b == null)
                // 服務已經沒在播了：那集停在上次聽到的地方
                if (signedIn && NativeNook.mediaNow() == null) at.getString("ep")?.let { openEpisode(JSONObject(it), hold = true) }
                // 分頁、書都接回來了才放：她原本浮在這一頁就再浮著
                at.getString("natSheet")?.takeIf { it == natPlace() }?.let { natSheet = true; natSheetAt = it; render(); natOpen() }
            }
            if (fake != null && intent.hasExtra("anna")) anna.open()
            if (at == null && look.getBoolean("reopen")) look.getString("last").toIntOrNull()?.takeIf { it in ORDER && it != 5 }?.let(::goTab)
        }
        // 登出途中被殺掉：人物模型（授權不可再散佈）可能還在，沒登入就刪（審查 b53d77b）
        else drawer.execute { NativeNook.avatarForget(File(noBackupFilesDir, "natasha").path) }
        if (b == null) openLink(intent) // 重建時不再跳
    }

    override fun onConfigurationChanged(c: Configuration) {
        super.onConfigurationChanged(c)
        peekDlg?.let { peekWidth(it) } // 開著時摺起、展開
        savedPop?.dismiss() // 選單照舊螢幕的位置放，摺起來會掉到畫面外
        render()
    }

    override fun onStart() {
        super.onStart()
        hot.background(false)
        links.check() // 開 App、回前景（含核准頁回來）：有沒有待核准的連結
        if (signedIn && tab == 5) links.load() // 摺疊換螢幕重建時停在設定頁
        // 回到前景、離上次查超過 6 小時：自己查一次新版，有的話「設定」後面加一個點
        if (signedIn && upPct < 0 && (upAt == 0L || SystemClock.elapsedRealtime() - upAt > 6 * 3600_000L)) checkUpdate()
        // 畫面被收掉又開（服務還在播）：把那集拿回來
        if (signedIn && ep == null) NativeNook.mediaNow()?.let { ep = JSONObject(it); if (tab != 5 && !keepTab) tab = 1; render(); askedLoad() }
        keepTab = false // 只管重建後第一次回前景
        if (ep != null) withCtl { c ->
            // 服務已經停了（沒在播時被系統收掉，位置停下時存過）：那集不算開著
            val gone = ep?.takeIf { c.mediaItemCount == 0 && it.has("url") }
            if (gone == null) syncControls()
            else if (tab == 1 && look.getBoolean("reopen")) openEpisode(gone, hold = true) // 還看著那集：停在上次聽到的地方
            else { ep = null; net.execute { NativeNook.mediaStop(-1, -1) }; render() }
        }
    }

    override fun onResume() {
        super.onResume()
        shown = true
        if (signedIn && library.shown && libraryVisible() && mine == null && wikiSrc.kind == null) library.curationVisible(true)
        words.beat.run(); syncFrame(); hot.resume(); classroom.lesson.resume()
        chatTick()
        ui.removeCallbacks(wikiTicker); ui.postDelayed(wikiTicker, 5000)
        if (avFig != null) avStart()
    }

    override fun onStop() {
        hot.background(true)
        links.pause()
        edge?.dismiss() // 摺疊換螢幕會重建 Activity，選單不能留在舊視窗上
        ctlWait?.let { MediaController.releaseFuture(it) } // 放掉不會停播放，服務照播
        ctlWait = null; ctl = null
        drawer.execute { avClose() } // 不在前景就放掉 GPU 和模型（畫圖迴圈 onPause 就停了）
        super.onStop()
    }

    override fun onPause() {
        super.onPause()
        boards.stopSync()
        library.curationVisible(false)
        shown = false; ui.removeCallbacks(frame); hot.pause(); classroom.lesson.pause()
        keepPlace() // 更新時直接從這裡被收掉，等不到 onStop
        ui.removeCallbacks(wikiTicker); wikiTick(false)
        ui.removeCallbacks(flushLater)
        flushRead()
        if (rec != null) talkUp(true) // 按著說話時切走：不送
        chatTick() // 鎖屏、切到別的 App：馬上關麥克風，不在背景聽；5 分鐘內回來自己接著聽
        hushWiki(); words.stopClip()
        if (natSpeaker.isInitialized() && !natChatting) speaker.stop() // 切走就不念了（回來不補念）；沒用過就不建
    }

    /** 分割畫面點到另一邊的 App（不會有 onPause） */
    override fun onTopResumedActivityChanged(top: Boolean) { super.onTopResumedActivityChanged(top); this.top = top; chatTick() }

    override fun onDestroy() {
        chatEnd(null)
        natFigs.close()
        unregisterReceiver(unplug)
        ui.removeCallbacksAndMessages(null)
        web?.destroy()
        wikiWeb?.destroy() // 重建（換外觀、深淺色）時舊的才不會連同舊 Activity 留在記憶體
        hot.destroy(); classroom.destroy(); links.destroy(); wikiSrc.destroy()
        net.shutdown() // 排著的（存進度）跑完才停
        pics.shutdownNow(); load.shutdownNow(); fetch.shutdown(); stats.destroy()
        if (natSpeaker.isInitialized()) speaker.close()
        wikiSpeaker?.close()
        talkNet.shutdownNow(); listens.shutdownNow(); pictures.close()
        drawer.execute { avClose() }
        super.onDestroy()
    }

    // ---- 版面 ----

    @Suppress("DEPRECATION")
    private fun edgeToEdge() {
        // API 35 起 targetSdk 本來就是邊到邊；30–34 自己開
        window.setDecorFitsSystemWindows(false)
        window.statusBarColor = Color.TRANSPARENT
        window.navigationBarColor = Color.TRANSPARENT
        val night = (resources.configuration.uiMode and Configuration.UI_MODE_NIGHT_MASK) == Configuration.UI_MODE_NIGHT_YES
        val f = WindowInsetsController.APPEARANCE_LIGHT_STATUS_BARS or WindowInsetsController.APPEARANCE_LIGHT_NAVIGATION_BARS
        window.insetsController?.setSystemBarsAppearance(if (night) 0 else f, f)
    }

    /** 根留著，換的是裡面的 page：播影片的 WebView 掛在根上，換頁不會重掛、不會停 */
    internal val root by lazy { FrameLayout(this).apply { setBackgroundColor(col(R.color.bg)); addView(page) } }
    private val page by lazy { FrameLayout(this) }
    private var handle: View? = null
    internal var bottomInset = 0
        private set
    internal val inBook get() = reading != null

    /** 整個畫面照現在的狀態重排（狀態都在欄位和 Rust 裡，View 每次重建；grid、web 留著重用） */
    internal fun render() {
        // 離開影片、又不是去看整段對話：收起講解，不然別頁問的會跟著列在那句下面
        if (natCue >= 0 && (reading != null || tab != 1 && tab != 4)) dropTalk()
        if (natSheet && (tab == 4 || natW > 0 || natPlace() != natSheetAt)) { natSheet = false; if (tab != 4 && natW == 0) natQuiet() }
        if (natMoved && !canDock) { natMoved = false; natDock = false; if (tab != 4) { natSheet = true; natSheetAt = natPlace() } }
        // 開著的時候轉向、攤開、點了影片，變成放不下：換到放得下的地方，她照念照寫
        if (natSheet && !natFits()) { natSheet = false; if (!natBeside()) return goTab(4) }
        edge?.dismiss() // 畫面要重建：選單跟著舊的把手，先關（審查 41d70a8）
        // 分頁一律用左邊把手叫出的浮動選單（同 Herdr 手機版 #508），不佔一條固定的欄（站長 12/20：空出來給 Wiki 分類）
        library.curationVisible(signedIn && library.shown && libraryVisible() && mine == null && wikiSrc.kind == null)
        val navOn = signedIn && reading == null
        val main: View = when {
            !signedIn -> loginView()
            reading != null && tab == 2 -> wikiView()
            reading != null && natSide && natW == 0 -> natashaView(true)
            reading != null -> readerView()
            tab == 0 && mine != null -> mineView()
            tab == 0 && wikiSrc.kind != null -> wikiSrc.page()
            tab == 0 && library.shown -> library.page()
            tab == 0 -> shelfView()
            tab == 1 && ep != null -> playerView()
            tab == 1 -> mediaView()
            tab == 3 -> hot.page()
            tab == 2 -> wikiView()
            tab == 4 -> natashaView(false)
            tab == 5 -> settingsView()
            tab == Chip.TAB -> chip.page()
            tab == Llm.TAB -> llm.page()
            else -> classroom.page()
        }
        pageNow = main
        val content = if (natSheet) natOver(main) else if (natW == 0) main else LinearLayout(this).apply {
            addView(main, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            addView(natashaView(true), LinearLayout.LayoutParams(dp(natW), MATCH_PARENT))
        }
        syncFull(readFull && reading != null && tab != 2) // 從書開了 Wiki：系統列先叫回來
        val body = LinearLayout(this).apply {
            addView(content, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
        }
        // 邊到邊：系統列底下照畫，內容避開。內容自己墊底部的系統列和鍵盤
        val bottom = content
        val pad = intArrayOf(bottom.paddingLeft, bottom.paddingTop, bottom.paddingRight, bottom.paddingBottom)
        // 待核准的連結：一條放在最上面，不擋畫面
        val bar = if (signedIn) links.banner() else null
        page.removeAllViews()
        page.addView(if (bar == null) body else LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(body, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        })
        handle?.let(root::removeView); handle = null
        if (navOn) handle = edgeHandle().also { root.addView(it, FrameLayout.LayoutParams(dp(22), dp(84), Gravity.START or Gravity.CENTER_VERTICAL)) }
        val insets = View.OnApplyWindowInsetsListener { v, ins ->
            val s = ins.getInsets(WindowInsets.Type.systemBars() or WindowInsets.Type.displayCutout() or WindowInsets.Type.ime())
            v.setPadding(s.left, s.top, s.right, 0)
            bottom.setPadding(pad[0], pad[1], pad[2], pad[3] + s.bottom)
            bottomInset = s.bottom
            handle?.translationY = -s.bottom / 2f // 根只避開上面：扣掉底部，把手才跟選單一樣在正中間
            val kb = ins.isVisible(WindowInsets.Type.ime())
            kbFit(kb)
            hot.place(); words.place()
            ins
        }
        root.setOnApplyWindowInsetsListener(insets)
        if (root.parent == null) setContentView(root)
        else root.rootWindowInsets?.let { insets.onApplyWindowInsets(root, it) } // 根還在，系統不會再給一次
        hot.place(); hotBadge(); words.drawn()
        syncBack()
        if (natSeen) natOpen() // 重建後她還在旁邊：對話再拿一次；換了頁換那一串（#870）
        syncFrame()
        // 不管從哪條路換頁：說話鍵不在畫面上了就關麥克風、不送；她還在旁邊、看得到鍵的照樣聽
        if (natTalk?.isAttachedToWindow != true) talkDrop()
        classroom.lesson.micSeen()
        boards.stopHidden()
    }

    /** 背景拿到的結果要重畫：正在打的字不掉焦點；按著說話時等放開再畫，不然會被當成取消 */
    private var redraw = false
    /** 剛才等著的那次重畫（說完話、寫完那一筆） */
    internal fun drawLate() { if (redraw && rec == null && !boards.writing && !pick.on) { redraw = false; ui.post { if (!isDestroyed) refresh() } } }
    internal fun hideKeys() { currentFocus?.let { getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(it.windowToken, 0) } }
    internal fun refresh() {
        if (rec != null || boards.writing || pick.on) { redraw = true; return }
        val f = currentFocus
        val list = if (f == null || f is EditText) null else generateSequence(f.parent) { it.parent }.firstOrNull { it is RowList } as? RowList
        val spot = list?.spot()
        render()
        if (f is EditText) { if (f.isAttachedToWindow && !f.hasFocus()) f.requestFocus() }
        // 排好才有那一列可以放
        else if (spot != null) page.post { if (list.isAttachedToWindow) spot() }
    }

    internal fun text(s: String, size: Float, c: Int, bold: Boolean = false) = TextView(this).apply {
        text = s; textSize = size; setTextColor(c)
        if (bold) typeface = SEMI
        addOnAttachStateChangeListener(pick)
    }
    /** 課文：寫成 `$…$` 的排成公式，其他同 [text] */
    internal fun said(s: String, size: Float, c: Int, bold: Boolean = false) = text("", size, c, bold).apply { text = said(s); if ('$' in s) { contentDescription = aloud(s); Rich.fit(this) } }
    /** 念給看不見的人聽的字：公式寫成一行（∂L/∂a），不念原始碼 */
    internal fun aloud(s: String): String = if ('$' in s) JSONObject(NativeNook.said(s)).optString("say") else s
    internal fun said(s: String): CharSequence = if ('$' in s) Rich(this).spanned(JSONObject(NativeNook.said(s))) else s
    /** 每個地方的字都能複製 */
    internal val pick = Pick(this)
    override fun onActionModeStarted(mode: ActionMode) { super.onActionModeStarted(mode); pick.on = true }
    override fun onActionModeFinished(mode: ActionMode) { super.onActionModeFinished(mode); pick.on = false; drawLate() }

    /** 開始等：[say] 的 8 秒從這裡算 */
    internal fun wait(key: String) { waits[key] = SystemClock.elapsedRealtime() }

    /** 頁首那句提示。「…中…」等超過 8 秒換成「比平常久」、出現「再試一次」；拿不到的馬上有「再試一次」。
     *  quiet：手上有舊的可以看，8 秒內不出聲；bone：在拿的時候畫成一列一列的樣子，不然寫字 */
    internal fun say(key: String, s: String, quiet: Boolean = false, bone: Boolean = true, again: (() -> Unit)?): View = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val line = text(s, 14f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(8)) }
        val bones = if (bone && (s == "載入中…" || s == "讀取中…")) bones(s) else null
        addView(bones ?: line)
        fun retry() { again?.let { a -> addView(button("再試一次", false) { a() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(8), 0, dp(8), dp(4)) }) } }
        if (BAD.any(s::startsWith)) return@apply retry()
        if (!s.endsWith("中…")) return@apply
        if (quiet) visibility = View.GONE
        val late = {
            line.text = "比平常久，還在讀取…"; visibility = View.VISIBLE
            if (bones != null) addView(line, 0)
            retry()
        }
        val left = SLOW - (SystemClock.elapsedRealtime() - (waits[key] ?: SystemClock.elapsedRealtime()))
        if (left <= 0) late() else postDelayed(late, left)
    }

    private fun center(s: String, c: Int) = text(s, 15f, c).apply { gravity = Gravity.CENTER; setPadding(dp(24), 0, dp(24), 0) }

    private var hotNav: TextView? = null
    private var hotDot: View? = null
    private var setDot: View? = null
    private var handleBar: View? = null

    /** 「熱門」後面的沒看過幾筆；有提示（報告好了、Reddit 被擋）亮一個點，窄的把手也變色 */
    internal fun hotBadge() {
        hotNav?.text = hotLabel()
        hotDot?.visibility = if (hot.alert()) View.VISIBLE else View.GONE
        handleBar?.apply {
            (background as GradientDrawable).setColor(col(if (hot.alert()) R.color.warn else R.color.muted))
            alpha = if (hot.alert()) .9f else .45f
        }
    }

    private fun hotLabel() = TABS[3] + (hot.badge().takeIf { it > 0 && tab != 3 }?.let { if (it > 99) " 99+" else " $it" } ?: "")

    /** 一個分頁的圖示，右上角的點：熱門有提示、設定有新版 */
    private fun navIcon(i: Int, on: Boolean) = FrameLayout(this).apply {
        addView(icon(NAV[i], col(if (on) R.color.accent else R.color.muted), 22), FrameLayout.LayoutParams(dp(22), dp(22), Gravity.CENTER))
        val dot = View(context).apply { background = round(4, col(R.color.warn)); visibility = View.GONE }
        addView(dot, FrameLayout.LayoutParams(dp(7), dp(7), Gravity.CENTER).apply { leftMargin = dp(11); bottomMargin = dp(10) })
        if (i == 3) { hotDot = dot; if (hot.alert()) dot.visibility = View.VISIBLE }
        if (i == 5) { setDot = dot; if (up != null) dot.visibility = View.VISIBLE }
    }

    /** 導覽列亮哪一頁：晶片全圖點進來的課跟 LLM 的課同一種頁，但他人在「晶片」 */
    private val face get() = if (tab == Llm.TAB && llm.chipOpen) Chip.TAB else tab

    private fun navItems(go: (Int) -> Unit = ::tapTab) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, dp(8), 0, dp(8))
        for (i in ORDER) {
            val on = i == face
            if (i == 5) addView(View(context), LinearLayout.LayoutParams(0, 0, 1f)) // 設定靠底，同桌面
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER
                addView(navIcon(i, on).apply { if (on) background = round(CARD_R, tone("sel")) }, LinearLayout.LayoutParams(dp(56), dp(32)))
                addView(text(if (i == 3) hotLabel() else TABS[i], 12f, col(if (on) R.color.fg else R.color.muted), on).apply {
                    if (i == 3) hotNav = this
                    gravity = Gravity.CENTER; maxLines = 1; setPadding(0, dp(3), 0, 0)
                })
                contentDescription = TABS[i]; isSelected = on
                background = ripple(CARD_R)
                setOnClickListener { go(i) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, dp(60)).apply { setMargins(dp(4), dp(2), dp(4), dp(2)) })
        }
    }

    /** 再點一次現在這頁：捲回最上面，分頁、篩選都在那裡 */
    private fun toTop(v: View): Boolean = when (v) {
        is ListView -> { v.setSelection(0); true }
        is ScrollView, is WebView -> { v.scrollTo(0, 0); true }
        is ViewGroup -> (v.childCount - 1 downTo 0).any { toTop(v.getChildAt(it)) } // 導覽列在前面，從後面找
        else -> false
    }

    /** 他自己按的換頁：到 Natasha 那頁、教室就開始聽。還原畫面、連結、返回走 [goTab]，不會開麥克風 */
    internal fun tapTab(i: Int) {
        if (i == 4 || i == 6) return opening(i == 6) { goTab(i) }
        // 開著一課晶片的：從別頁按「晶片」回那課，已經在那課就回全圖；按「LLM」是 LLM 自己的全圖
        if (llm.chipOpen) {
            if (i == Chip.TAB) return if (tab == Llm.TAB) { llm.leaveChip(); chip.fromLlm() } else goTab(Llm.TAB)
            if (i == Llm.TAB) { llm.leaveChip(); if (tab == i) return render() }
        }
        goTab(i)
    }

    internal fun goTab(i: Int) {
        if (tab == i) { if (i != 4) toTop(page); return }
        if (i == 5) keepPlace()
        if (i == 4) { natLeft = if (tab == 5) null else onScreen(pageNow); natFrom = tab } else wikiSel = null // 換到 Natasha 那頁問的還算，去別頁就不帶了
        if (tab == 6) teacher.leave() // 換到別頁：老師先不念
        tab = i; wikiFrom = -1; bookTab = -1
        if (i != 5) look = lookDo(this, "last:$face") // 開著晶片的課：下次打開是「晶片」
        when {
            i == 3 -> { hot.opened(); render() }
            i == 1 && media == null && ep == null && mediaNote != "載入中…" -> loadMedia() // 還在讀的不重來，「比平常久」才算得到
            i == 2 && wiki == null && wikiNote != "載入中…" -> openWiki("", false, start = true)
            i == 4 -> { render(); natOpen() }
            i == 5 -> { links.load(); render() }
            else -> render()
        }
    }

    /** 往左（dx<0）或往右滑超過 |dx| 就叫 then 一次；看到的觸控照常往下傳（點一下照樣是點） */
    private class Swipe(val dx: Int, val then: () -> Unit) {
        private var x0 = Float.NaN
        private var y0 = 0f
        fun feed(e: MotionEvent) {
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { x0 = e.rawX; y0 = e.rawY }
                MotionEvent.ACTION_MOVE -> if (!x0.isNaN()) {
                    val x = e.rawX - x0; val y = e.rawY - y0
                    if (abs(x) > abs(y) && (if (dx < 0) x < dx else x > dx)) { x0 = Float.NaN; then() }
                }
                MotionEvent.ACTION_UP, MotionEvent.ACTION_CANCEL -> x0 = Float.NaN
            }
        }
    }

    /** 外螢幕的選單把手（同 Herdr 手機版 #508、#555）：左邊正中間一條小槓，點一下或往右滑叫出分頁 */
    private fun edgeHandle(): View = object : FrameLayout(this) {
        val swipe = Swipe(dp(24)) { edgeOpen(this) }
        override fun dispatchTouchEvent(e: MotionEvent): Boolean { swipe.feed(e); return super.dispatchTouchEvent(e) }
        // 手勢導覽從左邊往右滑也是系統的「返回」，會直接退出 App；把手這塊不讓系統搶（每邊最多 200dp，把手 84dp）
        override fun onLayout(changed: Boolean, l: Int, t: Int, r: Int, b: Int) {
            super.onLayout(changed, l, t, r, b); systemGestureExclusionRects = listOf(Rect(0, 0, r - l, b - t))
        }
    }.apply {
        contentDescription = "選單"
        addView(View(context).apply {
            background = GradientDrawable().apply { cornerRadius = dp(3).toFloat(); setColor(col(R.color.muted)) }
            alpha = .45f
            handleBar = this
        }, FrameLayout.LayoutParams(dp(5), dp(56), Gravity.START or Gravity.CENTER_VERTICAL).apply { leftMargin = dp(3) })
        setOnClickListener { edgeOpen(this) }
    }

    /** 浮出的直排分頁：選一個、點外面、往左滑、返回鍵都會關（PopupWindow 拿焦點，返回鍵先關它） */
    private var edge: PopupWindow? = null
    private fun edgeOpen(anchor: View) {
        if (edge?.isShowing == true) return
        lateinit var pw: PopupWindow
        val list = object : ScrollView(this) {
            val swipe = Swipe(-dp(24)) { pw.dismiss() }
            // 按在按鈕之間的空隙也要收到後面的 MOVE，才認得出往左滑
            override fun dispatchTouchEvent(e: MotionEvent): Boolean { swipe.feed(e); super.dispatchTouchEvent(e); return true }
        }.apply {
            isVerticalScrollBarEnabled = false
            background = round(20, tone("card"))
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                // 最上面：搜尋／跳到（同桌面 ⌘K）
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER
                    addView(icon(R.drawable.ic_search, col(R.color.muted), 22), LinearLayout.LayoutParams(dp(22), dp(32)))
                    addView(text("搜尋", 12f, col(R.color.muted)).apply { gravity = Gravity.CENTER; maxLines = 1; setPadding(0, dp(3), 0, 0) })
                    contentDescription = "搜尋或跳到"
                    background = ripple(CARD_R)
                    setOnClickListener { pw.dismiss(); find.open() }
                }, LinearLayout.LayoutParams(MATCH_PARENT, dp(60)).apply { setMargins(dp(4), dp(10), dp(4), 0) })
                addView(navItems { pw.dismiss(); tapTab(it) })
            })
        }
        pw = PopupWindow(list, dp(76), WRAP_CONTENT, true).apply {
            elevation = dp(8).toFloat()
            isOutsideTouchable = true
        }
        edge = pw
        pw.showAtLocation(anchor, Gravity.START or Gravity.CENTER_VERTICAL, dp(8), 0)
        // 後面變暗一點，看得出選單開著（同 Herdr 的 backdrop）
        val root = pw.contentView.rootView
        (root.layoutParams as? WindowManager.LayoutParams)?.let { lp ->
            lp.flags = lp.flags or WindowManager.LayoutParams.FLAG_DIM_BEHIND; lp.dimAmount = .18f
            windowManager.updateViewLayout(root, lp)
        }
    }

    /** keepPage 記的：哪一頁捲到哪；登出清掉 */
    internal val scrolledTo = HashMap<String, Int>()

    private fun settingsView() = keepPage("設定", topBar(title("設定")), settingsBody().let { b -> if (settingsTwo) b else narrow(b) })

    /** 設定的一組：小標，底下一張卡片放幾列 */
    private fun LinearLayout.group(s: String, vararg rows: View) {
        addView(text(s, 13f, col(R.color.muted), true).apply { setPadding(dp(32), dp(20), dp(32), dp(8)) })
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL; background = round(CARD_R, tone("card")); clipToOutline = true
            rows.forEachIndexed { i, v ->
                if (i > 0) addView(View(context).apply { setBackgroundColor(col(R.color.line)) }, LinearLayout.LayoutParams(MATCH_PARENT, 1).apply { marginStart = dp(16) })
                addView(v, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { marginStart = dp(16); marginEnd = dp(16) })
    }

    /** 一列：左邊名字和說明，右邊控制項；外螢幕放不下的（below）排到下面 */
    private fun row(s: String, hint: String?, ctl: View?, below: Boolean = false) = LinearLayout(this).apply {
        orientation = if (below) LinearLayout.VERTICAL else LinearLayout.HORIZONTAL
        gravity = if (below) Gravity.START else Gravity.CENTER_VERTICAL
        setPadding(dp(16), dp(10), dp(if (below) 16 else 12), dp(10)); minimumHeight = dp(60)
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(s, 16f, col(R.color.fg)))
            hint?.let { addView(text(it, 13f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, 0) }) }
        }, if (below) LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT) else LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(12) })
        ctl?.let { addView(it, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { if (below) topMargin = dp(8) }) }
    }

    /** 一排主題放進卡片：名字在上，縮圖可以橫捲 */
    private fun themes(s: String, v: View) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL; setPadding(0, dp(12), 0, dp(8))
        addView(text(s, 16f, col(R.color.fg)).apply { setPadding(dp(16), 0, dp(16), dp(4)) }); addView(v)
    }

    /** 一排主題：縮圖用那個主題自己的顏色畫，選到的加主色框；重建後捲回選到的那張 */
    private fun themeRow(dark: Boolean, pick: String) = HorizontalScrollView(this).apply {
        isHorizontalScrollBarEnabled = false
        val row = LinearLayout(context).apply { setPadding(dp(12), dp(4), dp(12), dp(4)) }
        addView(row)
        val all = look.getJSONArray("themes")
        for (i in 0 until all.length()) {
            val x = all.getJSONObject(i); val t = x.getJSONObject("t")
            if (t.getBoolean("dark") != dark) continue
            val key = x.getString("key"); val on = key == pick
            val c = { k: String -> t.getInt(k) or (0xFF shl 24) }
            val dot = { color: Int, w: Int, h: Int -> View(context).apply {
                background = GradientDrawable().apply { cornerRadius = dp(h).toFloat(); setColor(color) }
                layoutParams = LinearLayout.LayoutParams(dp(w), dp(h)).apply { rightMargin = dp(5) }
            } }
            val mini = LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL; gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(12), 0, dp(8), 0)
                background = GradientDrawable().apply { cornerRadius = dp(8).toFloat(); setColor(c("bg")) }
                addView(dot(c("fg"), 40, 4))
                addView(LinearLayout(context).apply {
                    setPadding(0, dp(9), 0, 0)
                    listOf("accent", "series5", "series3", "series4", "series2").forEach { addView(dot(c(it), 8, 8)) }
                })
            }
            val card = LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                setPadding(dp(5), dp(5), dp(5), dp(5))
                if (on) background = GradientDrawable().apply { cornerRadius = dp(12).toFloat(); setStroke(dp(2), col(R.color.accent)) }
                contentDescription = x.getString("name") + (if (dark) "，深色主題" else "，淺色主題") + if (on) "，已選" else ""
                addView(mini, LinearLayout.LayoutParams(dp(104), dp(52)))
                addView(text(x.getString("name"), 12f, col(if (on) R.color.fg else R.color.muted), on).apply {
                    gravity = Gravity.CENTER; maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(6), 0, dp(2))
                }, LinearLayout.LayoutParams(dp(104), WRAP_CONTENT))
                setOnClickListener { if (!on) setLook("theme:$key") }
            }
            row.addView(card, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { rightMargin = dp(4) })
            if (on) post { scrollTo(card.left - dp(12), 0) }
        }
    }

    /** 設定：外觀（#544）、這支 App 的版本、網站上有新版就下載（#538） */
    /** 內螢幕橫的、直的都放得下兩欄：版本和外觀在左，其他在右 */
    private val settingsTwo get() = roomW >= 800
    private fun settingsBody() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, 0, 0, dp(24))
        val keys = look.getJSONArray("keys")
        val low = !wide || settingsTwo // 兩欄時一欄只有半寬
        fun pick(key: String, vararg xs: Pair<String, String>, set: (String) -> Unit) = segments(xs.toList(), key, set)
        versionCard()
        group("外觀",
            row("深淺色", null, pick(look.getString("mode"), "system" to "系統", "light" to "淺色", "dark" to "深色") { setLook("mode:$it") }, low),
            themes("淺色主題", themeRow(false, keys.getString(1))),
            themes("深色主題", themeRow(true, keys.getString(0))),
            row("字大小", null, pick(look.getString("text"), "small" to "小", "medium" to "中", "large" to "大") { setLook("text:$it") }, low))
        val cut = childCount
        group("開啟時", row("打開 Nook 先到", null, pick(look.getBoolean("reopen").toString(), "false" to "館藏", "true" to "上次的地方") { setPref("reopen:$it") }, low))
        group("Natasha",
            row("念出回覆", null, android.widget.Switch(this@NookActivity).apply {
                isChecked = look.getBoolean("voice"); contentDescription = "念出回覆"; minHeight = dp(48)
                setOnCheckedChangeListener { _, on -> setPref("voice:$on"); if (!on) speaker.stop() }
            }),
            row("人物", "一般比較省電；不畫時只放名字", pick(look.getString("figure"), "fine" to "細緻", "plain" to "一般", "off" to "不畫") {
                setPref("figure:$it"); if (it == "off") drawer.execute { avClose() }
            }, low))
        val b = JSONObject(NativeNook.savedBooks(false)); val n = b.getInt("n")
        group("這支手機",
            row("下載過的書", (if (n == 0) "還沒有" else "$n 本，%.1f MB".format(b.getLong("size") / 1048576.0)) + "。書庫、劃線、看到哪都在網站上，不會不見", if (n == 0) null else button("清掉", false) {
                android.app.AlertDialog.Builder(this@NookActivity).setMessage("清掉這支手機上的 $n 本書？要看時再下載")
                    .setPositiveButton("清掉") { _, _ -> JSONObject(NativeNook.savedBooks(true)).let { r -> if (!r.isNull("error")) toast(r.getString("error")) }; render() }
                    .setNegativeButton("不要", null).open()
            }))
        links.rows()?.let { (name, rows) -> group(name, *rows.toTypedArray()) }
        group("帳號",
            row("已連結 QuarkTech", linkNote ?: "權限有變、或要換帳號時，重新連結換一把新的金鑰", button("重新連結", false) { signIn() }),
            row("登出", listOfNotNull("這支手機上的金鑰會刪掉", words.held?.let { "單字庫$it，現在登出、重新連結會一起清掉" }).joinToString("。"), button("登出", false) {
                android.app.AlertDialog.Builder(this@NookActivity).setMessage("登出這支手機？要再用得重新連結")
                    .setPositiveButton("登出") { _, _ -> signOut(null) }.setNegativeButton("不要", null).open()
            }))
        if (settingsTwo) {
            val sides = listOf((0 until cut), (cut until childCount)).map { it.map(::getChildAt) }
            removeAllViews(); orientation = LinearLayout.HORIZONTAL
            sides.forEach { l -> addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; l.forEach(::addView) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)) }
        }
    }

    /** 這支的版本、網站上的新版（放最上面：最常來按的是更新） */
    private fun LinearLayout.versionCard() {
        val pi = packageManager.getPackageInfo(packageName, 0)
        val u = up
        if (u == null && upPct < 0 && upNote == null) checkUpdate()
        val mb = u?.optLong("size")?.takeIf { it > 0 }?.let { "（%.1f MB）".format(it / 1048576.0) } ?: ""
        val state = text(if (upPct >= 0) "下載中 $upPct%" else if (u != null) "有新版 ${u.optString("version")}$mb" else upNote ?: "", 13f, col(if (u != null) R.color.accent else R.color.muted))
        if (upPct >= 0) upLine = state
        // 網站只給最新那版的說明；裝的就是最新版時，那就是這版改的
        val changes = (u?.optString("changes") ?: upNow)?.takeIf { it.isNotEmpty() && upPct < 0 }
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL; background = round(CARD_R, tone("card")); setPadding(dp(16), dp(14), dp(12), dp(4))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(ImageView(context).apply { setImageResource(R.mipmap.ic_launcher) }, LinearLayout.LayoutParams(dp(48), dp(48)).apply { marginEnd = dp(14) })
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text("Nook ${pi.versionName?.substringBefore('+')}", 17f, col(R.color.fg), true)); addView(state)
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (upPct < 0) addView(if (u != null) button("下載", true) { downloadUpdate(u) } else iconButton(R.drawable.ic_refresh_cw, "再查一次新版") { checkUpdate(); render() })
            })
            // 改動：先露三行，點一下展開全文
            changes?.let { c -> addView(text(c, 13f, col(R.color.muted)).apply {
                maxLines = 3; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(12), dp(4), dp(12)); setLineSpacing(0f, 1.2f)
                contentDescription = (if (u != null) "新版" else "這版") + "改了什麼：" + c
                setOnClickListener { maxLines = if (maxLines == 3) Int.MAX_VALUE else 3 }
            }) }
            addView(text("改動紀錄  ›", 14f, col(R.color.accent), true).apply {
                minHeight = dp(48); gravity = Gravity.CENTER_VERTICAL; contentDescription = "改動紀錄：每一版改了什麼"
                setOnClickListener { changesHistory() }
            }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            // 授權條件：App 裡也要列是用哪個工具做的
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text("單字歌的音樂", 14f, col(R.color.muted)))
                JSONObject(NativeNook.wordsSee("song-by", 0, "")).let { addView(siteLink(it.getString("text"), it.getString("url"))) }
            })
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), 0) })
    }

    /** 更新後第一次打開：列上次打開到這版之間改了什麼（#758，同電腦版；CHANGES.md 編在 .so 裡）。列了（或沒東西列）就記成看過 */
    private fun whatsNewOnStart() {
        val me = packageManager.getPackageInfo(packageName, 0).longVersionCode
        val p = getSharedPreferences("whatsnew", MODE_PRIVATE)
        val v = JSONObject(NativeNook.whatsNew(p.getLong("seen", -1), signedIn, me, false)).getJSONArray("versions")
        p.edit().putLong("seen", me).apply()
        if (v.length() > 0) changesDialog("已更新到 0.1.$me", v)
    }

    /** 設定頁「改動紀錄」：這版以前每一版 */
    private val historyPosition = HistoryPosition()

    private fun changesHistory() {
        val me = packageManager.getPackageInfo(packageName, 0).longVersionCode
        val v = JSONObject(NativeNook.whatsNew(-1, true, me, true)).getJSONArray("versions")
        if (v.length() == 0) toast("這版還沒有改動紀錄") else showHistory(v, historyPosition)
    }

    private fun changesDialog(title: String, v: org.json.JSONArray) {
        val box = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(24), dp(8), dp(24), dp(8)) }
        for (i in 0 until v.length()) {
            val x = v.getJSONObject(i)
            box.addView(text(x.getString("name") + "・" + x.getString("date"), 12f, col(R.color.muted)).apply { setPadding(0, dp(if (i == 0) 0 else 16), 0, dp(4)) })
            val items = x.getJSONArray("items")
            for (k in 0 until items.length()) box.addView(text("•  " + items.getString(k), 15f, col(R.color.fg)).apply { setPadding(0, dp(3), 0, dp(3)); setLineSpacing(0f, 1.2f) })
        }
        android.app.AlertDialog.Builder(this).setTitle(title).setView(ScrollView(this).apply { addView(box) })
            .setPositiveButton("知道了", null).show()
    }

    /** 設定頁的新版：網站給的最新一版（比裝的新才放）、查的結果或下載結果、下載百分比（沒在下載是 -1） */
    private var up: JSONObject? = null
    private var upNote: String? = null
    private var upNow: String? = null
    private var upPct = -1
    private var upAt = 0L // 上次查的時間；0 是還沒查
    private var upLine: TextView? = null
    private var upSeq = 0

    private fun checkUpdate() {
        up = null; upNow = null; upNote = "查新版中…"; upAt = SystemClock.elapsedRealtime()
        val me = packageManager.getPackageInfo(packageName, 0).longVersionCode
        val n = ++upSeq
        ui.postDelayed({ if (n == upSeq && upNote == "查新版中…" && !isDestroyed) { upNote = "查新版比平常久，可以再按一次右邊的重新整理"; if (tab == 5) render() } }, SLOW)
        load.execute {
            val j = JSONObject(NativeNook.appLatest(me))
            ui.post {
                if (isDestroyed || !signedIn || upPct >= 0 || n != upSeq) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                up = j.takeIf { it.optBoolean("newer") }
                upNow = j.optString("changes").takeIf { up == null && it.isNotEmpty() }
                upNote = when {
                    j.optBoolean("none") -> "網站還沒有手機版的安裝檔"
                    j.has("error") -> "查不到新版：" + j.optString("error")
                    else -> "已經是最新版（${j.optString("version")}）"
                }
                setDot?.visibility = if (up != null) View.VISIBLE else View.GONE
                if (tab == 5) render()
            }
        }
    }

    /** 下載到「下載」資料夾再打開它讓站長點安裝（同 qt-app Update.kt：不要 REQUEST_INSTALL_PACKAGES，Play 安全防護會擋） */
    private fun downloadUpdate(u: JSONObject) {
        val key = if (site == SITE) vault.key(this) else intent.getStringExtra("nook_token") ?: "test"
        upPct = 0; render()
        Thread {
            val why = if (key == null) "沒有金鑰，請重新登入" else saveApk(u, key) { p -> ui.post { upLine?.text = "下載中 $p%" } }
            ui.post {
                upPct = -1; upLine = null
                if (why == null) {
                    up = null; upNote = "下載好了：在「下載」裡點 ${u.optString("filename")} 安裝"
                    runCatching { startActivity(Intent(android.app.DownloadManager.ACTION_VIEW_DOWNLOADS).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK)) }
                } else upNote = why
                if (!isDestroyed && tab == 5) render()
            }
        }.start()
    }

    /** 金鑰只給自己的後端（site＋nook-core 組好的路徑），不交給系統下載管理員；邊下邊算 sha256，對不上或斷掉就刪。成功回 null */
    private fun saveApk(u: JSONObject, key: String, onProgress: (Int) -> Unit): String? {
        val r = contentResolver
        val cv = android.content.ContentValues().apply {
            put(android.provider.MediaStore.Downloads.DISPLAY_NAME, u.optString("filename"))
            put(android.provider.MediaStore.Downloads.MIME_TYPE, "application/vnd.android.package-archive")
            put(android.provider.MediaStore.Downloads.IS_PENDING, 1)
        }
        val uri = r.insert(android.provider.MediaStore.Downloads.EXTERNAL_CONTENT_URI, cv) ?: return "存不進「下載」資料夾"
        return try {
            val c = (java.net.URL(site + u.optString("path")).openConnection() as java.net.HttpURLConnection).apply {
                connectTimeout = 15000; readTimeout = 60000; instanceFollowRedirects = false
                setRequestProperty("Authorization", "Bearer $key")
            }
            val why = try {
                if (c.responseCode != 200) "網站回 ${c.responseCode}，等一下再試"
                else {
                    val md = java.security.MessageDigest.getInstance("SHA-256")
                    val total = u.optLong("size").takeIf { it > 0 } ?: c.contentLengthLong
                    var n = 0L; var last = -1
                    c.inputStream.use { inp ->
                        (r.openOutputStream(uri) ?: throw java.io.IOException("no output")).use { out ->
                            val buf = ByteArray(64 * 1024)
                            while (true) {
                                val k = inp.read(buf); if (k < 0) break
                                out.write(buf, 0, k); md.update(buf, 0, k); n += k
                                val p = if (total > 0) (n * 100 / total).toInt().coerceIn(0, 99) else 0
                                if (p != last) { last = p; onProgress(p) }
                            }
                        }
                    }
                    val hex = md.digest().joinToString("") { "%02x".format(it) }
                    if (hex != u.optString("sha256")) "下載的檔案對不上（sha256），沒有留下" else null
                }
            } finally { c.disconnect() }
            if (why != null) r.delete(uri, null, null)
            else r.update(uri, android.content.ContentValues().apply { put(android.provider.MediaStore.Downloads.IS_PENDING, 0) }, null, null)
            why
        } catch (e: Exception) { r.delete(uri, null, null); "下載斷了，再按一次" }
    }

    private fun loginView() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        gravity = Gravity.CENTER
        setPadding(dp(32), dp(32), dp(32), dp(32))
        addView(ImageView(context).apply { setImageResource(R.mipmap.ic_launcher) }, LinearLayout.LayoutParams(dp(96), dp(96)))
        addView(text("Nook", 28f, col(R.color.fg), true).apply { gravity = Gravity.CENTER; setPadding(0, dp(16), 0, dp(8)) })
        addView(text("用 QuarkTech 帳號登入。書庫、讀到哪、劃線跟電腦版同一份。", 15f, col(R.color.muted)).apply { gravity = Gravity.CENTER })
        addView(button("登入", true) { signIn() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(24) })
        note?.let { addView(text(it, 14f, col(R.color.bad)).apply { gravity = Gravity.CENTER; setPadding(0, dp(16), 0, 0) }) }
    }

    private fun shelfView() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val head = shelfHead
        head.removeAllViews()
        head.addView(topBar(
            title("館藏"),
            iconButton(R.drawable.ic_download, "找書") { anna.open() },
            iconButton(R.drawable.ic_upload, "上傳") { upload.open() },
            iconButton(R.drawable.ic_list_checks, "整理名單") { wikiQueue.open(false) { loadShelf(quiet = true) } },
            iconButton(R.drawable.ic_highlighter, "我的劃線") { mineBox = null; mineRgb = ""; mine = JSONArray(); scrolledTo.remove("劃線"); loadMine() },
            iconButton(R.drawable.ic_refresh_cw, "重新整理") { loadShelf(now = true) },
        ))
        if (shelfTotal == 0) head.addView(libraryHead(false, null))
        note?.let { head.addView(say("shelf", it) { loadShelf(now = true) }) }
        if (shelfTotal > 0) {
            val box = shelfBox ?: EditText(context).apply {
                hint = "搜尋書名、作者"
                isSingleLine = true
                imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
                setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
                addTextChangedListener(object : TextWatcher {
                    override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                    override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                    override fun afterTextChanged(e: Editable?) { pickShelf(); fillResume() }
                })
            }.also { shelfBox = it }
            head.addView(libraryHead(false, box))
            filterRows(shelfPick, domains, shelfSorts, shelfReads) { pickShelf(); render() }.forEach { head.addView(it) }
            val row = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }.also { resumeRow = it }
            head.addView(row)
            fillResume()
        }
        head.addView(View(context), LinearLayout.LayoutParams(MATCH_PARENT, dp(8)))
        if (shelfTotal > 0 && books.length() == 0) {
            head.addView(blank(R.drawable.ic_search, "沒有符合的書", act = button("清除篩選", false) {
                shelfPick.clear()
                shelfBox?.setText("") // 會叫 pickShelf
                pickShelf(); render()
            }))
        }
        (grid.parent as? ViewGroup)?.removeView(grid)
        grid.setPadding(0, 0, 0, dp(16))
        addView(grid, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }

    /** 書庫上面的分頁和搜尋（同桌面）：跟著清單捲，不佔下面能捲的高度；寬的排一排 */
    internal fun libraryHead(lib: Boolean, box: EditText?) = LinearLayout(this).apply {
        orientation = if (wide) LinearLayout.HORIZONTAL else LinearLayout.VERTICAL
        setPadding(dp(16), dp(2), dp(16), dp(8))
        // 原始碼、網站：Wiki 來源（#769，站長 12/20「坐在館藏多一點 tab」）；在 WikiSrc 畫
        val at = wikiSrc.kind ?: if (lib) "1" else "0"
        addView(segments(listOf("0" to "書架", "repo" to "原始碼", "site" to "網站", "1" to "圖書館"), at) {
            grid.setSelection(0)
            when (it) {
                "repo", "site" -> { library.show(false); wikiSrc.show(it) }
                else -> { wikiSrc.kind = null; library.show(it == "1") }
            }
        })
        box?.let { addView(searchField(it), if (wide) LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(12) } else LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(10) }) }
    }

    /** 一份篩選（書架、圖書館各一份）：分類、子分類、難度、類型、讀到哪（0、null 是不篩；讀到哪只有書架有）、排序（null 是第一個） */
    internal class BookFilter {
        var domain = 0L; var sub = 0L; var level: String? = null; var nature: String? = null; var read: String? = null; var sort: String? = null
        fun clear() { domain = 0; sub = 0; level = null; nature = null; read = null }
    }

    /** 篩選列（同桌面、網頁 DomainFilter）：分類一排、選了分類時的子分類一排、難度和類型和排序收成下拉。0 本的不列；d 是 Rust 的 domains_json，選了就叫 changed */
    internal fun filterRows(f: BookFilter, d: JSONObject?, sorts: JSONArray, reads: JSONArray? = null, changed: () -> Unit): List<View> {
        val rows = ArrayList<View>()
        fun some(a: JSONArray?) = (0 until (a?.length() ?: 0)).mapNotNull { a!!.optJSONObject(it) }.filter { it.optLong("count") > 0 }
        fun named(o: JSONObject, k: String = "name") = "${o.optString(k)} ${o.optLong("count")}"
        val menus = ArrayList<View>()
        fun menu(name: String, list: JSONArray?, now: String?, set: (String?) -> Unit) {
            val a = some(list)
            if (a.isNotEmpty()) menus += dropdown(name, listOf("" to "$name：全部") + a.map { it.optString("key") to named(it, "label") }, now ?: "") { set(it.ifEmpty { null }); changed() }
        }
        menu("進度", reads, f.read) { f.read = it }
        if (d != null) {
            val tops = some(d.optJSONArray("top"))
            // 書架的總數和格子用同批資料，分類統計可能還在路上。
            val total = if (f === shelfPick) shelfTotal.toLong() else d.optLong("total")
            rows += sideRow(listOf(chip("全部 $total", f.domain == 0L) { f.domain = 0; f.sub = 0; changed() }) + tops.map { o ->
                val id = o.optLong("id")
                chip(named(o), id == f.domain) { f.domain = if (f.domain == id) 0 else id; f.sub = 0; changed() }
            }, 8)
            val subs = some(tops.find { it.optLong("id") == f.domain }?.optJSONArray("subs"))
            if (subs.isNotEmpty()) rows += sideRow(listOf(chip("全部", f.sub == 0L) { f.sub = 0; changed() }) + subs.map { o ->
                val id = o.optLong("id")
                chip(named(o), id == f.sub) { f.sub = if (f.sub == id) 0 else id; changed() }
            }, 8)
            menu("難度", d.optJSONArray("levels"), f.level) { f.level = it }
            menu("類型", d.optJSONArray("natures"), f.nature) { f.nature = it }
        }
        val by = (0 until sorts.length()).map { sorts.getJSONObject(it).run { getString("key") to optString("label") } }
        if (by.isNotEmpty()) menus += dropdown(by[0].second, by, f.sort ?: by[0].first) { f.sort = it; changed() }
        // 內螢幕放得下：難度、類型、排序接在分類那排的右邊
        if (wide && rows.isNotEmpty()) rows[0] = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, 0, dp(8), 0)
            addView(rows[0], LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); menus.forEach { addView(it) }
        } else rows += sideRow(menus, 8)
        return rows
    }

    /** 照現在的搜尋、篩選、排序重排書架（Rust 在上次拿到的書上做，不連網） */
    private fun pickShelf() {
        val j = JSONObject(NativeNook.shelfPick(shelfBox?.text?.toString() ?: "", shelfPick.domain, shelfPick.sub, shelfPick.level, shelfPick.nature, shelfPick.read ?: "", shelfPick.sort ?: ""))
        books = j.optJSONArray("books") ?: JSONArray()
        resume = j.optJSONArray("resume") ?: JSONArray()
        shelfTotal = j.optInt("total")
        shelfReads = j.optJSONArray("reads") ?: JSONArray()
        adapter.notifyDataSetChanged()
    }

    /** 繼續閱讀：最多 3 本，封面＋書名＋讀到幾 %（同桌面 resume_tile）；有搜尋或篩選時不放 */
    private fun fillResume() {
        val row = resumeRow ?: return
        row.removeAllViews()
        if (resume.length() == 0) return
        row.addView(heading("繼續閱讀").apply { setPadding(dp(16), dp(8), dp(16), dp(8)) })
        row.addView(sideRow((0 until resume.length()).mapNotNull { resume.optJSONObject(it) }.map(::resumeTile), gap = 12))
        row.addView(heading("所有的書"))
    }

    private fun resumeTile(b: JSONObject) = LinearLayout(this).apply {
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(10), dp(10), dp(16), dp(10))
        background = round(CARD_R, tone("card"))
        foreground = bookFeedback(CARD_R)
        layoutParams = LinearLayout.LayoutParams(dp(268), WRAP_CONTENT)
        addView(Cover(this@NookActivity).also { showCover(it, b, true) }, LinearLayout.LayoutParams(dp(56), WRAP_CONTENT).apply { rightMargin = dp(14) })
        val pct = b.optDouble("percent", 0.0)
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(b.optString("title"), 15f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
            addView(text("讀到 ${pct.roundToInt()}%", 12f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, dp(6)) })
            addView(progress(pct / 100), LinearLayout.LayoutParams(MATCH_PARENT, dp(4)))
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        setOnClickListener { openBook(b) }
        contentDescription = "繼續閱讀 " + b.optString("title")
    }

    /** 我的劃線：跨書清單，新的在前；點了開那本、跳到那裡（同桌面） */
    private fun mineView(): View {
        val head = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }.also { mineHead = it }
        val list = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(16), dp(16)) }.also { mineList = it }
        val box = mineBox ?: EditText(this).apply {
            hint = "找劃線、筆記、書名"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            addTextChangedListener(object : TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
                override fun afterTextChanged(e: Editable?) { fillMine() }
            })
        }.also { mineBox = it }
        val top = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            if ((mine?.length() ?: 0) > 0) addView(searchField(box), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(4)) })
            addView(head); addView(list)
        }
        fillMine()
        return keepPage("劃線", topBar(
            iconButton(R.drawable.ic_chevron_left, "回書架", col(R.color.fg)) { mine = null; render() },
            title("我的劃線"),
        ), narrow(top, 760))
    }

    /** 照搜尋和顏色重排清單（Rust 在拿過的劃線上做，不連網）；在找的時候還沒拿的也要找，一批接一批拿完 */
    private fun fillMine() {
        val all = mine ?: return
        val list = mineList ?: return
        val head = mineHead ?: return
        val q = mineBox?.text?.toString() ?: ""
        val finding = q.isNotBlank() || mineRgb.isNotEmpty()
        val got = JSONObject(NativeNook.minePick(all.toString(), q, mineRgb))
        val items = got.optJSONArray("items") ?: all
        val colors = got.optJSONArray("colors") ?: JSONArray()
        head.removeAllViews()
        if (colors.length() > 0) head.addView(sideRow(listOf(chip("全部", mineRgb.isEmpty()) { mineRgb = ""; fillMine() }) + (0 until colors.length()).map { i ->
            val c = colors.getJSONObject(i); val rgb = c.getString("rgb")
            chip("● " + c.getString("label"), mineRgb == rgb) { mineRgb = if (mineRgb == rgb) "" else rgb; fillMine() }.apply {
                text = SpannableString(text).apply { setSpan(ForegroundColorSpan(Color.parseColor(rgb)), 0, 1, 0) }
                contentDescription = "只看" + c.getString("label") + "色"
            }
        }))
        list.removeAllViews()
        for (i in 0 until items.length()) list.addView(noteRow(items.getJSONObject(i)))
        if (finding && mineMore && mineNote == null) return loadMine()
        mineNote?.let { list.addView(say("mine", it) { loadMine() }) }
        if (mineMore && mineNote == null) list.addView(button("再多一些", false) { loadMine() })
        if (finding && items.length() == 0 && !mineMore && mineNote == null) list.addView(blank(R.drawable.ic_search, "沒有符合的劃線", act = button("清除篩選", false) {
            mineRgb = ""; mineBox?.setText(""); fillMine()
        }))
    }

    private fun noteRow(a: JSONObject) = LinearLayout(this).apply {
        setPadding(dp(16), dp(14), dp(16), dp(14))
        minimumHeight = dp(48)
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(8) }
        background = round(CARD_R, tone("card"))
        addView(View(context).apply { background = round(2, Color.parseColor(a.optString("rgb", "#facc15"))) }, LinearLayout.LayoutParams(dp(3), MATCH_PARENT).apply { rightMargin = dp(14) })
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(text(a.optString("text"), 16f, col(R.color.fg)).apply { maxLines = 4; ellipsize = TextUtils.TruncateAt.END; setLineSpacing(0f, 1.2f) })
            if (!a.isNull("note")) addView(text(a.optString("note"), 14f, col(R.color.muted)).apply { setPadding(0, dp(6), 0, 0) })
            // 頁碼放前面：書名太長時收掉的是書名
            addView(text(listOfNotNull(str(a, "page"), a.optString("title")).joinToString(" · "), 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(8), 0, 0) })
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        val kind = if (a.isNull("kind") || a.isNull("book")) null else a.optString("kind")
        if (kind != null) {
            foreground = bookFeedback(CARD_R)
            setOnClickListener {
                openBook(JSONObject().put("id", a.getLong("book")).put("title", a.optString("title")).put("kind", kind), a.optString("location"))
            }
        }
        contentDescription = a.optString("title") + "：" + a.optString("text")
    }

    // ---- 共用：時區、開連結、chip ----

    internal fun tz() = TimeZone.getDefault().getOffset(System.currentTimeMillis()) / 60000

    internal fun openLink(url: String?) {
        if (url.isNullOrEmpty() || !url.startsWith("https://", ignoreCase = true)) return
        browse(url)
    }

    /** 點了開網站的字 */
    internal fun siteLink(name: String, url: String) = text("$name  ›", 14f, col(R.color.accent), true).apply {
        minHeight = dp(48); gravity = Gravity.CENTER_VERTICAL; setPadding(dp(8), 0, dp(8), 0); contentDescription = "$name：開它的網站"
        setOnClickListener { openLink(url) }
    }

    internal fun browse(url: String) {
        try { startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (e: Exception) { toast("開不了瀏覽器") }
    }

    internal fun str(o: JSONObject, k: String) = if (o.isNull(k)) null else o.optString(k).takeIf { it.isNotEmpty() }

    /** 小播放器點回影片頁 */
    internal fun toVideo() {
        hot.watch()
        if (reading != null) closeBook()
        if (tab != 3) goTab(3) else render()
    }

    internal fun notFound() = WebResourceResponse("text/plain", "utf-8", 404, "Not Found", emptyMap(), ByteArrayInputStream(ByteArray(0)))

    // ---- Wiki（第 4 步）：跟網頁、桌面同一支 /knowledge/wiki；頁面轉 HTML、前處理在 Rust，這裡只顯示 ----

    /** 自己動過了：不再接回上次的位置，也算在讀 */
    internal fun wikiMoved() { wikiTouched = SystemClock.uptimeMillis(); wikiHold = false }

    /** 找字那條看得到（清單、複習蓋著的時候不算） */
    private fun wikiFinding() = wikiFind.shown && !wikiReview && wikiHits == null && !wikiShowBooks

    /** 這頁是從搜尋結果點開的：返回先回到那份結果 */
    private fun wikiFromHits() = wikiCame?.takeIf { wikiHits == null && it.depth == wikiTrail.size }

    private fun wikiCanBack() = wikiFinding() || wikiFromHits() != null || wikiReview || wikiHits != null || wikiShowBooks || wikiTrail.isNotEmpty() || wikiFrom >= 0 || reading != null

    /** 現在這頁就是從別的分頁跳來的那頁：再返回就離開 Wiki */
    private fun wikiAtFrom() = wikiFrom >= 0 && wikiTrail.size <= wikiFromAt

    /** 返回一層：清單 → 頁面、從搜尋結果點開的頁 → 那份結果、頁面 → 上一頁、從別的分頁（書、來源清單、教室…）跳來的 → 回那裡 */
    private fun wikiBack() {
        // 返回過的那份結果底下那頁已經退掉：再返回就是搜尋前那頁
        if (wikiHits != null && wikiCame != null) { wikiCame = null; if (wikiTrail.isNotEmpty()) { wikiHits = null; wikiFind.turn() } }
        val came = wikiFromHits()
        when {
            // 找字那條是搜尋自動帶的字：不用多按一次返回
            wikiFinding() && (came == null || !wikiFind.auto(came.q)) -> wikiFind.close()
            wikiReview || wikiHits != null || wikiShowBooks -> { wikiListSeq++; wikiReview = false; wikiHits = null; wikiShowBooks = false; wikiNote = null
                if (wiki == null) openWiki("", false, start = true) else render() } // 還沒開過一頁（從搜尋、分類進來的）：不然底下是空的
            came != null -> {
                wikiSeq++; hushWiki(); wikiFind.turn() // 那頁還在載入的話不等了
                wikiHits = came.hits; wikiQ = came.q; wikiNote = null; render()
            }
            wikiAtFrom() -> { tab = wikiFrom; wikiFrom = -1; render() }
            wikiTrail.isNotEmpty() -> openWiki(wikiTrail.removeAt(wikiTrail.size - 1), false, back = true)
            reading != null -> { tab = 0; render() }
        }
    }

    /** 朗讀、單字發音（nook-core audio）：Rust 拿檔解碼切段，跟念稿同一套播；再點別的就換那個 */
    /** link 空的是聽力測驗現在這題的音檔：兩個共用一個喇叭，Rust 那邊的聲音才不會被兩條執行緒一起讀 */
    internal fun playWiki(link: String) {
        if (natSpeaker.isInitialized()) speaker.stop() // 點了發音就換念這個，不疊在 Natasha 上
        hushWiki()
        wikiClip = link
        wikiPlayer().say(link)
    }

    private fun wikiPlayer() = wikiSpeaker ?: Speaker(audio, {}, ::wikiSound, NativeNook::wikiAudioRead, shared = false, note = ::note, onFail = { j ->
        ui.post {
            if (!signedIn) return@post
            if (j.optBoolean("login")) signOut("登入過期了，請重新登入") else toast("播不了：" + j.optString("error"))
        }
    }).also { wikiSpeaker = it }

    /** 念稿執行緒叫：拿 what 的聲音。空的是測驗這題，at:0.4 是聲波圖點的地方，其他是頁上的連結（逐句的小檔順便畫聲波圖） */
    private fun wikiSound(what: String): String {
        if (what.isEmpty()) return NativeNook.quizAudio()
        if (what.startsWith("at:")) return NativeNook.wikiAudioSeek(what.drop(3).toFloat())
        val got = NativeNook.wikiAudio(what)
        val j = JSONObject(got)
        if (j.has("wave")) ui.post {
            // 等的時候換頁、點了別句、去別的分頁：不畫
            if (wikiClip != what || tab != 2 || wikiReview) return@post
            wikiWave = WaveBar(this, j, { at ->
                if (natSpeaker.isInitialized()) speaker.stop()
                wikiSpeaker?.let { it.stop(); it.say("at:$at") }
            }, { wikiSpeaker?.pause(it) }, ::hushWiki)
            wikiWaveIn(wikiBoxOut)
        }
        return got
    }

    /** 聲波圖浮在 Wiki 頁最下面；頁重畫時搬到新的那個 */
    private fun wikiWaveIn(box: ViewGroup?) {
        wikiBoxOut = box
        val w = wikiWave ?: return
        (w.parent as? ViewGroup)?.removeView(w)
        box?.addView(narrow(w), FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM).apply { setMargins(dp(12), 0, dp(12), dp(12)) })
    }

    /** 開著一頁又點了別頁：在拿、等太久、打不開都浮在底下。頁首跟著網頁捲走，寫在那裡的話捲到中間點連結會像沒反應 */
    private fun wikiFloat(box: ViewGroup) {
        val note = wikiNote?.takeIf { wiki != null } ?: return
        val card = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(0, dp(12), dp(4), dp(4)); background = round(CARD_R, tone("card")); elevation = dp(6).toFloat()
            addView(say("wiki", note, bone = false, again = wikiAgain), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(iconButton(R.drawable.ic_x, "關閉", size = 18) {
                box.removeView(this@apply)
                if (!note.endsWith("中…")) wikiNote = null // 看過就好：轉向、開關左欄重畫時不再浮出來
            })
        }
        box.addView(card, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.BOTTOM).apply { setMargins(dp(12), 0, dp(12), dp(12)) })
    }

    /** 停掉朗讀，聲波圖收起來 */
    private fun hushWiki() {
        wikiSpeaker?.stop()
        wikiClip = null
        wikiWave?.let { w -> (w.parent as? View)?.let { (it.parent as? ViewGroup)?.removeView(it) } }
        wikiWave = null
    }

    /** 開一頁（空的是首頁）；push：現在這頁放進返回的清單 */
    /** find：從搜尋結果來的，頁面好了就停在這個字；start：第一次進 Wiki，接回上次讀到的頁和段落（slug 不用）；back：從返回的清單拿出來的，開不了就放回去 */
    internal fun openWiki(slug: String, push: Boolean, start: Boolean = false, back: Boolean = false, find: String? = null, at: String = "") {
        hushWiki(); wikiBackTo = if (back) wikiSpots[slug] else null; wikiFind.turn(find)
        val over = wikiHits; val left = over != null && wikiCame != null
        // 還沒開好又點別的：現在這頁已經在清單最後，不放兩次
        if (push && !left) wiki?.optString("slug")?.takeIf { it != slug && it != wikiTrail.lastOrNull() }?.let { cur -> wikiTrail.add(cur); wikiSpots[cur] = wikiWeb?.let { it.scrollY / wikiFull(it) } ?: 0f }
        if (over != null) wikiCame = if (push) WikiCame(wikiTrail.size, over, wikiQ) else null
        wikiListSeq++
        wikiReview = false; wikiHits = null; wikiShowBooks = false; wikiNote = "載入中…"; wikiSel = null
        val seq = ++wikiSeq
        // 返回沒開成時 slug 放回清單了：再試一次要先拿掉，不然返回又是同一頁
        wikiAgain = { if (back && wikiTrail.lastOrNull() == slug) wikiTrail.removeAt(wikiTrail.size - 1); openWiki(slug, push, start, back, find, at) }
        wait("wiki")
        loadWikiTree() // 跟頁一起拿（先放上次存的）：等頁到了才問，連線慢時左欄要多等一輪
        render()
        load.execute {
            val j = JSONObject(if (start) NativeNook.wikiStart() else NativeNook.wikiPage(slug, at))
            ui.post {
                if (isDestroyed || !signedIn || seq != wikiSeq) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (j.has("html")) { wiki = j.put("no", seq); wikiNote = null } else {
                    wikiNote = j.optString("error")
                    // 還在原來那頁：返回的清單也回到點之前（不然按返回又開同一頁、或少一頁）
                    if (back) { wikiTrail.add(slug); wikiBackTo = null } // 那頁的位置別留給現在這頁
                    if (wikiTrail.isNotEmpty() && wikiTrail.last() == wiki?.optString("slug")) wikiTrail.removeAt(wikiTrail.size - 1)
                    if (over != null) { wikiHits = over; if (!left) wikiCame = null } // 從結果點的開不了：結果還在
                }
                wikiHold = j.optString("jump").isNotEmpty() || wikiBackTo != null; wikiTouched = SystemClock.uptimeMillis()
                if (j.has("html")) { wikiReadY = 0; wikiReadAt = 0f }
                val w = wikiWeb
                if (tab == 2) refresh()
                if (j.has("html")) w?.loadUrl(wikiAt())
                // 接回來的那頁開不了（改名、刪掉了）：照平常第一次進 Wiki。從別的分頁點連結來的不換：留著說明，返回就回那裡
                else if (wiki == null && !start && over == null && wikiFrom < 0) { wikiTrail.clear(); return@post openWiki("", false, start = true) }
            }
        }
    }

    private var peekDlg: android.app.Dialog? = null

    private fun peekWidth(d: android.app.Dialog) = d.window?.setLayout(minOf(resources.displayMetrics.widthPixels - dp(16), dp(560)), WRAP_CONTENT)

    /** 長按 Wiki 的連結：從下面浮出那頁的名字和開頭那段，不換頁；要看整頁再按「打開這頁」 */
    private fun wikiPeek(slug: String) {
        val box = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(24), dp(22), dp(24), dp(10)); background = round(24, tone("card")) }
        val d = android.app.Dialog(this).apply {
            requestWindowFeature(android.view.Window.FEATURE_NO_TITLE)
            setContentView(ScrollView(context).apply { addView(box) }) // 字很大、手機橫放時捲得到按鈕
            setCanceledOnTouchOutside(true)
            setOnDismissListener { if (peekDlg === this) peekDlg = null }
            window?.apply {
                setBackgroundDrawable(null)
                setGravity(Gravity.BOTTOM)
                setWindowAnimations(android.R.style.Animation_InputMethod)
                setDimAmount(.25f)
                attributes = attributes.apply { y = dp(8) }
            }
        }
        peekWidth(d)
        fun fill(name: String, meta: String?, body: String, open: Boolean = true) {
            box.removeAllViews()
            if (name.isNotEmpty()) box.addView(text(name, 19f, col(R.color.fg), true))
            meta?.let { box.addView(text(it, 13f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, 0) }) }
            if (body.isNotEmpty()) box.addView(text(body, 16f, col(R.color.fg)).apply { setLineSpacing(0f, 1.35f); setPadding(0, dp(12), 0, 0) })
            box.addView(LinearLayout(this).apply {
                gravity = Gravity.END; setPadding(0, dp(12), 0, 0)
                addView(button("關閉", false) { d.dismiss() })
                if (open) addView(button("打開這頁", true) { d.dismiss(); openWiki(slug, true) })
            })
        }
        fill("", null, "載入中…")
        peekDlg?.dismiss(); peekDlg = d
        d.show()
        load.execute {
            val j = JSONObject(NativeNook.wikiPeek(slug))
            ui.post {
                if (isDestroyed || peekDlg !== d) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (j.has("error")) j.optString("error").let { fill("", null, it, open = BAD.any(it::startsWith)) } // 沒有這頁的不給「打開這頁」
                else fill(j.optString("title"), str(j, "meta"), j.optString("text"))
            }
        }
    }

    /** 現在這份內文的網址：每份編一個號。共用一個網址的話，兩頁只差 # 會被 WebView 當成頁內跳段，內文不換 */
    private fun wikiUrl() = "$WIKI_URL?${wiki?.optInt("no")}"

    /** 接回上次讀到的那段，自己動過就不跳了 */
    private fun wikiAt() = wikiUrl() + (wiki?.optString("jump")?.takeIf { wikiHold && it.isNotEmpty() }?.let { "#$it" } ?: "")

    /** shown：App 在前面（切走時最後叫一次 false，累計的先送） */
    private fun wikiTick(shown: Boolean) {
        val w = wikiWeb ?: return
        if (wiki == null || !signedIn) return
        val seen = shown && tab == 2 && !wikiReview && wikiHits == null && !wikiShowBooks && w.isAttachedToWindow
        val active = SystemClock.uptimeMillis() - wikiTouched < 180_000
        if (w.scrollY > (wikiHead?.height ?: 0)) wikiReadY = w.scrollY
        val (y, h, hold) = Triple(w.scrollY / resources.displayMetrics.density, w.contentHeight.toFloat(), wikiHold)
        val slug = wiki?.optString("slug") ?: ""
        if (seen && !hold) wikiReadAt = w.scrollY / wikiFull(w)
        ticks.execute {
            val j = JSONObject(NativeNook.wikiTick(slug, y, h, active, seen, hold))
            if (j.optBoolean("login")) ui.post { if (signedIn) signOut("登入過期了，請重新登入") }
        }
    }

    /** 從別的分頁開 Wiki 一頁：記住從哪來。at 是要停在哪一節，空的停在最上面 */
    internal fun openWikiTab(slug: String, at: String = "") {
        val from = tab
        tab = 2
        if (from == 2) return openWiki(slug, wiki != null, at = at)
        wikiFrom = from; wikiFromAt = Int.MAX_VALUE; wikiHits = null; wikiCame = null // 返回要回到那個分頁，不是之前的搜尋結果
        openWiki(slug, wiki != null, at = at)
        wikiFromAt = wikiTrail.size // openWiki 可能把原本開著的頁放進清單，放完才算
    }

    /** 分類樹（麵包屑的名字、標籤、圖的資料夾也靠它）：第一次開 Wiki 才拿，到了把開著的那頁補齊 */
    private fun wikiTreeAgain() { loadWikiTree(true); render() }

    private fun loadWikiTree(again: Boolean = false) = wikiTree.load(again, ::wikiTreeCame)

    private fun wikiTreeCame(p: JSONObject?) {
        if (p != null && p.optString("slug") == wiki?.optString("slug")) { wiki = p.put("no", wiki?.optInt("no")); wikiWeb?.reload() }
        if (tab == 2 && (wikiShowBooks || wide)) refresh() // 內螢幕左欄常駐分類樹
        find.refresh() // 搜尋開著：Wiki 頁到了，列表跟著多
    }

    /** 搜尋的「在 Wiki 全文搜」：到 Wiki 分頁、填進搜尋框再搜 */
    internal fun wikiSearchTab(q: String) { tab = 2; wikiBox?.setText(q); wikiSearch(q) }

    /** 搜尋要的：Wiki 頁、影音還沒拿的先拿（到了各自叫 find.refresh） */
    internal fun findWant() {
        if (media == null) loadMedia(quiet = true)
        loadWikiTree()
    }

    /** 帶給 find 比對的各頁和影音（書架、Wiki 頁在 Rust 那邊有）；影音的 key 是清單第幾筆 */
    internal fun findExtra() = JSONArray().apply {
        for (i in ORDER) put(JSONObject().put("kind", "page").put("title", TABS[i]).put("key", i))
        val all = media?.optJSONArray("items") ?: JSONArray()
        // key 用那集的 id，不用清單第幾筆：清單剛好重拿時點下去才不會開到別集
        for (i in 0 until all.length()) all.optJSONObject(i)?.takeIf { it.optString("id").isNotEmpty() }?.let { a ->
            put(JSONObject().put("kind", "media").put("title", a.optString("title")).put("note", a.optString("label")).put("key", a.optString("id")))
        }
    }

    private fun wikiSearch(q: String) {
        if (q.isBlank()) return
        wikiNote = "搜尋中…"
        val seq = ++wikiListSeq
        wikiAgain = { wikiSearch(q) }; wait("wiki")
        render()
        load.execute {
            val j = JSONObject(NativeNook.wikiSearch(q.trim()))
            ui.post {
                if (isDestroyed || !signedIn || seq != wikiListSeq) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                val hits = j.optJSONArray("hits")
                if (hits != null) { wikiQ = q.trim(); wikiHits = hits; wikiCame = null; wikiShowBooks = false; wikiReview = false; wikiNote = if (hits.length() == 0) "找不到「$wikiQ」" else null }
                else wikiNote = "搜尋不到：" + j.optString("error")
                refresh()
            }
        }
    }

    private fun showWikiList(byBook: Boolean) {
        wikiListSeq++
        wikiReview = false; wikiHits = null; wikiShowBooks = true; wikiByBook = byBook
        if (!byBook) { wikiNote = null; loadWikiTree(); return render() }
        if (wikiBooks != null) { wikiNote = null; return render() }
        wikiNote = "載入中…"
        val seq = ++wikiListSeq
        wikiAgain = { showWikiList(true) }; wait("wiki")
        render()
        load.execute {
            val j = JSONObject(NativeNook.wikiBooks())
            ui.post {
                if (isDestroyed || !signedIn || seq != wikiListSeq) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                val b = j.optJSONArray("books")
                if (b != null) { wikiBooks = b; wikiNote = if (b.length() == 0) "還沒有書目" else null }
                else wikiNote = "拿不到書目：" + j.optString("error")
                refresh()
            }
        }
    }

    private fun hex(id: Int) = String.format("#%06X", 0xFFFFFF and col(id))

    /** 頁面的樣式跟著 App 的顏色（深色、淺色）；內文是 Rust 轉好、跳脫過的 HTML */
    internal fun wikiDoc(body: String, top: String = wikiTop.also { wikiTopIn = it }) = """<!doctype html><html><head><meta charset="utf-8">
<meta name="viewport" content="width=device-width,initial-scale=1"><style>
body{margin:0 auto;max-width:720px;padding:4px 20px 48px;font:17px/1.75 sans-serif;color:${hex(R.color.fg)};background:${hex(R.color.bg)};overflow-wrap:anywhere}
h1{font-size:28px;font-weight:600;line-height:1.3;margin:12px 0 16px}h2{font-size:21px;font-weight:600;line-height:1.35;margin:36px 0 8px}h3{font-size:18px;font-weight:600;margin:24px 0 4px}
a{color:${hex(R.color.accent)};text-decoration-thickness:1px;text-underline-offset:3px;text-decoration-color:${hex(R.color.line)}}code{font-family:monospace;font-size:15px}
pre{overflow-x:auto;padding:16px;border-radius:12px;background:${hex(R.color.panel)}}
table{border-collapse:collapse;display:block;overflow-x:auto}th,td{border-bottom:1px solid ${hex(R.color.line)};padding:10px 16px 10px 0;text-align:left;vertical-align:top;line-height:1.6;overflow-wrap:break-word}td{font-size:15px}th{font-weight:600;font-size:14px;color:${hex(R.color.muted)}}
blockquote{margin:0;padding-left:12px;border-left:3px solid ${hex(R.color.line)};color:${hex(R.color.muted)}}
.crumbs{margin:8px 0 0;font-size:14px;color:${hex(R.color.muted)}}.meta,.tags{margin:0 0 8px;font-size:14px;color:${hex(R.color.muted)}}.missed{margin:0 0 8px;font-size:14px;color:${hex(R.color.muted)}}.missed summary{padding:8px 0}.crumbs+h1{margin-bottom:8px}
.tags span{display:inline-block;margin:0 6px 6px 0;padding:2px 10px;border-radius:12px;background:${hex(R.color.panel)};color:${hex(R.color.muted)}}
img{display:none}img.site{display:block;max-width:100%;height:auto;margin:12px 0;border-radius:8px}.fig{display:block;margin:12px 0;padding:8px;border-radius:8px;background:#fff;color:#222;overflow-x:auto}.fig svg{max-width:100%;min-width:var(--w,0);height:auto}.math{line-height:1}.math.block{display:block;margin:12px 0;overflow-x:auto}h2.back{font-size:14px;color:${hex(R.color.muted)};border-top:1px solid ${hex(R.color.line)};padding-top:12px}
${look.optString("fig")}ul.back{list-style:none;padding:0}ul.back li{padding:6px 0}
</style>$top</head><body>$body</body></html>"""

    private fun wikiRow(title: String, sub: String?, indent: Int, place: String? = null, onClick: () -> Unit) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        minimumHeight = dp(48)
        gravity = Gravity.CENTER_VERTICAL
        setPadding(dp(16 + indent), dp(8), dp(16), dp(8))
        background = ripple(0)
        addView(text(title, 16f, col(R.color.fg)))
        place?.let { addView(text(it, 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }) }
        sub?.let { addView(text(it, 13f, col(R.color.muted)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }) }
        setOnClickListener { onClick() }
    }

    /** 頁首那幾個（標題列、搜尋、分頁）放進下面捲動的那塊裡 */
    private fun wikiView(): View {
        val title = when {
            wikiReview -> if (review.log) "閱讀紀錄" else "每日複習"
            wikiHits != null -> "搜尋「$wikiQ」"
            wikiShowBooks -> "分類"
            else -> wiki?.optString("title") ?: "Wiki"
        }
        val page = wikiHits == null && !wikiShowBooks && !wikiReview
        if (!page) wikiSel = null // 清單、複習蓋住了頁：選的字看不到了
        val back = if (!page || !wikiAtFrom()) "上一頁" else if (reading != null) "回書" else "返回"
        val head = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        head.addView(topBar(*listOfNotNull(
            if (wikiCanBack()) iconButton(R.drawable.ic_chevron_left, back, col(R.color.fg)) { wikiBack() } else null,
            title(title, wikiCanBack()),
            wiki?.optJSONArray("toc")?.takeIf { it.length() >= 2 && page }?.let { t -> iconButton(R.drawable.ic_table_of_contents, "目錄") { showToc(t) } },
            // 看一頁時：內螢幕這顆收起、打開左欄；手機直的放不下左欄，從左邊浮出樹（同分頁的浮動選單）。清單、搜尋結果上開整頁（探索／書目）
            iconButton(R.drawable.ic_folder_tree, if (!wide || !page) "分類" else if (wikiSide) "收起分類" else "打開分類", if (wikiShowBooks || page && wikiSide) col(R.color.accent) else col(R.color.muted)) {
                if (wide && page) wikiSide = !wikiSide else if (wide || wikiShowBooks || wikiHits != null) showWikiList(wikiByBook) else wikiTreePop()
            },
            // 同電腦版標題列那顆：再按一次收起來
            iconButton(R.drawable.ic_layers, "每日複習、閱讀紀錄", if (wikiReview) col(R.color.accent) else col(R.color.muted)) {
                wikiListSeq++; wikiReview = !wikiReview; wikiNote = null
                if (wikiReview) review.open() else render()
            },
            iconButton(R.drawable.ic_house, "首頁") { openWiki("", true) },
            if (page) { var b: View? = null; iconButton(R.drawable.ic_a_large_small, "字級") { b?.let(::wikiFontPop) }.also { b = it } } else null,
        ).toTypedArray()))
        val box = wikiBox ?: EditText(this).apply {
            hint = "搜尋 Wiki"
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_SEARCH or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            setOnEditorActionListener { v, action, _ ->
                if (action == EditorInfo.IME_ACTION_SEARCH) { wikiSearch(v.text.toString()); true } else false
            }
        }.also { wikiBox = it }
        head.addView(searchField(box), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) })
        // 窄的（手機直的、折起來的外螢幕）沒有左欄：一條寫著這頁在哪個分類的列，點了從左邊浮出分類樹
        if (!wide && page) head.addView(wikiPlaceBar(), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) })
        // 這頁屬於一本書：下一頁、原書（同電腦版頁首那條）；書首頁再列先修
        val m = { LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) } }
        if (page) wiki?.optJSONObject("strip")?.let { head.addView(wikiStrip(it), m()) }
        if (page) wiki?.optJSONObject("pre")?.let { head.addView(wikiPre(it), m()) }
        // 從 repo／網站整理的頁（#765）：「原始碼 · repo@sha」「原網頁 · 主機」，靠左一顆
        // 「請 Natasha 講解」講畫面上這段（選字選單裡同名那項講選的字，#777）；從 repo／網站整理的頁（#765）旁邊再一顆「原始碼 · repo@sha」「原網頁 · 主機」
        if (page && wiki != null) head.addView(LinearLayout(this).apply {
            addView(soft("請 Natasha 講解") { wikiExplain(null) }.apply {
                tooltipText = "講畫面上這一段；選了字，在選字選單按「請 Natasha 講解」講選的"
            })
            addView(soft("找字") { wikiFind.open(wikiWeb) }.apply { tooltipText = "在這一頁找字" }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) })
            wiki?.optJSONObject("origin")?.let { addView(wikiOrigin(it), LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { leftMargin = dp(8) }) }
        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) })
        if (wikiShowBooks) head.addView(segments(listOf("tree" to "探索", "books" to "書目"), if (wikiByBook) "books" else "tree") { showWikiList(it == "books") }.apply {
            layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) }
        })
        wikiTop = headCss(head, if (page && wikiSide) WIKI_SIDE else 0) // 提示那行不算：拿到頁面就收掉了
        if (wikiShowBooks && !wikiByBook) wikiTree.note?.let { head.addView(say("tree", it, wikiTree.old) { wikiTreeAgain() }) }
        else if (!page || wiki == null) wikiNote?.let { head.addView(say("wiki", it, again = wikiAgain)) } // 開著一頁時改放在 wikiFloat
        val hits = wikiHits
        val books = wikiBooks
        return when {
            wikiReview -> review.view(head)
            hits != null -> {
                for (i in 0 until hits.length()) hits.optJSONObject(i)?.let { h ->
                    head.addView(wikiRow(h.optString("label"), str(h, "snippet"), 0, str(h, "place")) { openWiki(h.optString("slug"), true, find = wikiQ) })
                }
                scrollPage(head)
            }
            wikiShowBooks && !wikiByBook -> wikiTree.view(wiki?.optString("slug") ?: "", head)
            wikiShowBooks -> {
                if (books != null) for (i in 0 until books.length()) books.optJSONObject(i)?.let { b ->
                    head.addView(text(b.optString("title"), 16f, col(R.color.fg), true).apply { setPadding(dp(16), dp(16), dp(16), dp(4)) })
                    val pages = b.optJSONArray("pages") ?: JSONArray()
                    for (k in 0 until pages.length()) pages.optJSONObject(k)?.let { p ->
                        head.addView(wikiRow(p.optString("name"), null, 12) { openWiki(p.optString("slug"), true) })
                    }
                }
                scrollPage(head)
            }
            else -> {
                val w = wikiWeb ?: WikiWeb().apply {
                    scaleText()
                    wikiZoom0 = settings.textZoom
                    settings.textZoom = wikiZoom0 * wikiFont() / 100
                    // 捲、點都算在讀；剛接回的那段，自己動過才開始記位置。選取早就收掉了（點過輸入框）又回來摸頁：之前選的不帶了
                    setOnTouchListener { _, e ->
                        wikiTouched = SystemClock.uptimeMillis(); wikiHold = false
                        if (e.actionMasked == MotionEvent.ACTION_DOWN && !selecting) wikiSel = null
                        false
                    }
                    settings.javaScriptEnabled = false
                    settings.allowFileAccess = false
                    settings.allowContentAccess = false
                    setBackgroundColor(col(R.color.bg))
                    // 連結長按本來沒有作用；選字的長按照舊
                    setOnLongClickListener {
                        val at = hitTestResult.takeIf { it.type == WebView.HitTestResult.SRC_ANCHOR_TYPE }?.extra?.let(android.net.Uri::parse)
                        val slug = at?.takeIf { it.scheme == "wiki" }?.schemeSpecificPart ?: return@setOnLongClickListener false
                        wikiPeek(slug)
                        true
                    }
                    webViewClient = object : WebViewClient() {
                        override fun onPageFinished(v: WebView, url: String) {
                            if (!url.startsWith(WIKI_URL)) return
                            wikiFind.loaded(v)
                            if (wikiBackTo == null) return
                            v.postVisualStateCallback(0, object : WebView.VisualStateCallback() {
                                override fun onComplete(id: Long) {
                                    val at = wikiBackTo ?: return
                                    wikiBackTo = null
                                    if (wikiHold) v.scrollTo(0, (at * wikiFull(v)).roundToInt()) // 自己先捲了就不搶
                                }
                            })
                        }
                        override fun shouldInterceptRequest(v: WebView, req: WebResourceRequest): WebResourceResponse? {
                            // 目錄跳段只換 # 後面；萬一當成新載入，也照樣給這頁
                            if (req.isForMainFrame && req.url.buildUpon().fragment(null).clearQuery().build().toString() == WIKI_URL) {
                                val j = wiki ?: return notFound()
                                return WebResourceResponse("text/html", "utf-8", 200, "OK",
                                    mapOf("Content-Security-Policy" to j.optString("csp"), "Cache-Control" to "no-store"),
                                    ByteArrayInputStream(wikiDoc(j.optString("html")).toByteArray()))
                            }
                            // 站內圖（CSP 只准這段）：Rust 帶金鑰拿，網頁看不到金鑰。種類 Rust 看檔頭濾過，WebView 自己認
                            val img = req.url.toString().takeIf { it.startsWith("$WIKI_URL/img/") } ?: return notFound()
                            val b = NativeNook.wikiImage(img.removePrefix("$WIKI_URL/img/")) ?: return notFound()
                            // WebView 不會自己認出 SVG；給的 SVG 只有「這張圖還拿不到」那塊
                            val kind = if (b[0] == '<'.code.toByte()) "image/svg+xml" else "image/*"
                            return WebResourceResponse(kind, null, 200, "OK", mapOf("Cache-Control" to "no-store"), ByteArrayInputStream(b))
                        }
                        // 網頁程序死了（記憶體不夠）：沒接的話整個 App 跟著閃退。換一個，重開這頁
                        override fun onRenderProcessGone(v: WebView, d: android.webkit.RenderProcessGoneDetail): Boolean {
                            // 回到讀到的那段；不這樣的話新的停在頁首，過幾秒連存的位置也蓋掉
                            if (wikiWeb === v) { wikiWeb = null; wikiBackTo = wikiBackTo ?: wikiReadAt.takeIf { it > 0f }; wikiHold = wikiHold || wikiBackTo != null; refresh() }
                            drop(v)
                            return true
                        }
                        // wiki: 換頁（schemeSpecificPart 已經解開百分比編碼）；https 交給系統瀏覽器；其他不理
                        override fun shouldOverrideUrlLoading(v: WebView, req: WebResourceRequest): Boolean {
                            if (!req.isForMainFrame) return true
                            when (req.url.scheme) {
                                "wiki" -> req.url.schemeSpecificPart?.let { openWiki(it, true) }
                                "audio", "say" -> playWiki(req.url.toString())
                                "try" -> req.url.schemeSpecificPart?.let { goTab(Chip.TAB); chip.openId(it) }
                                "https" -> openLink(req.url.toString())
                            }
                            return true
                        }
                    }
                // 頁面到的時候人在別頁（換外觀重建停在設定、還在載入就切走），那時還沒有這個 WebView：現在補載
                }.also { wikiWeb = it; if (wiki != null) it.loadUrl(wikiAt()) }
                if (wikiTopIn.isNotEmpty() && wikiTopIn != wikiTop) w.reload()
                wikiHead = head
                if (!wikiSide) wikiFind.over(webPage(w, head).also(::wikiFloat).also(::wikiWaveIn))
                // 內螢幕：左欄放分類樹（同桌面的「探索」，可以收起來），右邊是這頁；點分類就換頁、樹跟著標出來
                else LinearLayout(this).apply {
                    val side = LinearLayout(context).apply {
                        orientation = LinearLayout.VERTICAL
                        addView(LinearLayout(context).apply {
                            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(20), dp(10), dp(4), 0)
                            addView(text("分類", 15f, col(R.color.muted), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                            addView(text("書目", 15f, col(R.color.accent)).apply {
                                setPadding(dp(12), dp(10), dp(12), dp(10)); background = ripple(ROW_R)
                                setOnClickListener { showWikiList(true) }
                            })
                            addView(iconButton(R.drawable.ic_panel_left, "收起分類") { wikiSide = false })
                        })
                        wikiTree.note?.let { addView(say("tree", it, wikiTree.old) { wikiTreeAgain() }) }
                    }
                    addView(wikiTree.view(wiki?.optString("slug") ?: "", side).apply { setBackgroundColor(col(R.color.panel)) },
                        LinearLayout.LayoutParams(dp(WIKI_SIDE), MATCH_PARENT))
                    addView(wikiFind.over(webPage(w, head).also(::wikiFloat).also(::wikiWaveIn)), LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
                }
            }
        }
    }

    /** 分類列：「分類　財經 › 均線」，點了浮出分類樹 */
    private fun wikiPlaceBar() = LinearLayout(this).apply {
        val place = wiki?.optJSONArray("place")?.let { a -> (0 until a.length()).map(a::getString) }.orEmpty()
        val where = if (place.isEmpty()) "全部分類" else place.joinToString(" › ")
        gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(44)
        setPadding(dp(14), 0, dp(6), 0)
        background = ripple(CARD_R, round(CARD_R, tone("card")))
        addView(icon(R.drawable.ic_folder_tree, col(R.color.accent)), LinearLayout.LayoutParams(dp(20), dp(20)))
        addView(text("分類", 15f, col(R.color.fg), true).apply { setPadding(dp(10), 0, dp(10), 0) })
        // 太長留最裡面那層（離這頁最近）
        addView(text(where, 14f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.START }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        addView(icon(R.drawable.ic_chevron_right, col(R.color.muted)).apply { val q = dp(10); setPadding(q, q, q, q) }, LinearLayout.LayoutParams(dp(40), dp(40)))
        contentDescription = "分類：$where，點了打開分類樹"
        setOnClickListener { wikiTreePop() }
    }

    /** 「技術分析 · 建議順序第 2/3 步」、跳過的頁、下一頁、原書；× 是這本書先不提醒下一頁 */
    private fun wikiStrip(s: JSONObject) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(14), dp(4), dp(4), dp(6))
        background = round(CARD_R, tone("card"))
        val next = s.optJSONObject("next")
        val source = str(s, "source")?.let { soft(it) { wikiSource() }.apply { tooltipText = "打開這本書的原書或原音檔" } }
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
            addView(text(str(s, "step") ?: s.optString("book"), 13f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            // 按了先不提醒（或整本讀完）只剩書名和原書：放同一排
            if (next != null) addView(iconButton(R.drawable.ic_x, "這本書先不提醒下一頁", size = 18) { wikiQuiet("next") })
            else source?.let { addView(it, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { rightMargin = dp(8) }) }
        })
        if (next == null) return@apply
        str(s, "skipped")?.let { addView(text(it, 13f, col(R.color.muted)).apply { setPadding(0, 0, dp(10), dp(4)) }) }
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(button(next.optString("label"), false) { openWiki(next.optString("slug"), true) }.apply {
                maxLines = 1; ellipsize = TextUtils.TruncateAt.END; gravity = Gravity.CENTER_VERTICAL or Gravity.START
                setPadding(0, 0, dp(8), 0)
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            source?.let { addView(it) }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { rightMargin = dp(8) })
    }

    /** 原始碼／原網頁（同電腦版 wiki_origin）：一個連結直接開瀏覽器，多個先列出來挑。網址 nook-core 核過（GitHub 那個 commit 的檔、同一個網站） */
    private fun wikiOrigin(o: JSONObject): View {
        val links = o.optJSONArray("links") ?: JSONArray()
        return soft(o.optString("label")) {}.apply {
            tooltipText = o.optString("help"); contentDescription = "${o.optString("label")}：${o.optString("help")}"
            setOnClickListener { v ->
                if (links.length() == 1) return@setOnClickListener browse(links.getJSONObject(0).getString("url"))
                android.widget.PopupMenu(this@NookActivity, v).run {
                    for (i in 0 until links.length()) links.getJSONObject(i).let { l ->
                        menu.add(l.getString("label")).setOnMenuItemClickListener { browse(l.getString("url")); true }
                    }
                    show()
                }
            }
        }
    }

    /** 書首頁的先修：讀過的打勾，wiki 裡有的點了開那頁；× 是這頁先不提醒 */
    private fun wikiPre(p: JSONObject) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(14), dp(4), dp(4), dp(8))
        background = round(CARD_R, tone("card"))
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(40)
            addView(text(p.optString("head"), 14f, col(R.color.fg), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(iconButton(R.drawable.ic_x, "這頁先不提醒先修", size = 18) { wikiQuiet("pre") })
        })
        val rows = p.optJSONArray("rows") ?: JSONArray()
        for (i in 0 until rows.length()) rows.optJSONObject(i)?.let { r ->
            val slug = str(r, "slug")
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(44)
                setPadding(0, 0, dp(10), 0)
                val read = r.optBoolean("read")
                addView(if (read) icon(R.drawable.ic_check, col(R.color.accent), 18) else View(context), LinearLayout.LayoutParams(dp(18), dp(18)))
                addView(text(r.optString("label"), 15f, col(if (slug != null) R.color.fg else R.color.muted)).apply { setPadding(dp(10), 0, 0, 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                contentDescription = r.optString("label") + if (read) "，讀過了" else if (slug == null) "，Wiki 裡還沒有這頁" else "，還沒讀"
                if (slug != null) {
                    addView(icon(R.drawable.ic_chevron_right, col(R.color.muted), 18))
                    background = ripple(ROW_R)
                    setOnClickListener { openWiki(slug, true) }
                }
            })
        }
    }

    /** 先不提醒：Rust 記下來，回新的 strip、pre，頁不用重拿 */
    private fun wikiQuiet(what: String) {
        val seq = wikiSeq
        net.execute {
            val j = JSONObject(NativeNook.wikiQuiet(what))
            ui.post {
                if (isDestroyed || !signedIn || seq != wikiSeq) return@post
                wiki?.put("strip", j.opt("strip") ?: JSONObject.NULL)?.put("pre", j.opt("pre") ?: JSONObject.NULL)
                refresh()
            }
        }
    }

    /** 「請 Natasha 講解」：sel 是選的字，null 講畫面上那段（Rust 照捲到哪找那段，同電腦版） */
    private fun wikiExplain(sel: String?) {
        val w = wikiWeb ?: return
        val (y, h) = w.scrollY / resources.displayMetrics.density to w.contentHeight.toFloat()
        val seq = wikiSeq
        load.execute { // 只在手機上算，不排在存進度後面
            val j = JSONObject(NativeNook.wikiExplain(y, h, sel ?: ""))
            ui.post {
                if (isDestroyed || !signedIn || seq != wikiSeq || !j.has("ask")) return@post
                natWikiSel = str(j, "text") ?: ""
                natGo()
                // 選的那段會被她蓋住：捲到上面空著的地方。頁面先縮到她上面、WebView 照新的高度排好才捲得動頁尾
                val at = (w as? WikiWeb)?.pick?.let(::Rect)
                if (sel != null && natSheet && at != null) w.post {
                    w.postVisualStateCallback(0, object : WebView.VisualStateCallback() {
                        override fun onComplete(id: Long) { if (natSheet && at.bottom > w.height) w.scrollBy(0, at.top - dp(72)) }
                    })
                }
                natAsk(j.getString("ask"))
            }
        }
    }

    /**
     * Wiki 頁的 WebView：長按選字的選單最前面多一項「請 Natasha 講解」（#777）。系統的 PROCESS_TEXT 在 WebView 只列對外開的
     * Activity，所以自己加。JS 平常關著，按了、或選好字時才開、讀完選的字就關；頁面自己的 script 由 CSP 的 default-src 'none' 擋。
     * 選好就先記在 wikiSel：點 Natasha 的輸入框時 WebView 沒了焦點，選取就收掉了，那時才讀來不及
     */
    private inner class WikiWeb : WebView(this@NookActivity) {
        private val item = View.generateViewId()
        /** 選字選單開著（有選取） */
        var selecting = false
            private set
        /** 正在讀的有幾個：都讀完才關 JS */
        private var asking = 0
        /** 選取框的大小：拖把手變了才重讀，捲動不讀 */
        private var size = 0 to 0
        /** 選取框在畫面上的位置 */
        val pick = Rect()
        private val keep = Runnable {
            val slug = wiki?.optString("slug") ?: return@Runnable
            if (selecting) selected { t -> if (selecting && slug == wiki?.optString("slug")) wikiSel = if (t.isEmpty()) null else slug to t }
        }

        /** 讀現在選的字：開 JS、讀完就關 */
        private fun selected(then: (String) -> Unit) {
            asking++
            settings.javaScriptEnabled = true
            evaluateJavascript("getSelection().toString()") { got ->
                if (--asking <= 0) jsOff()
                then(if (got == "null") "" else JSONArray("[$got]").optString(0).trim().take(4000))
            }
        }

        private fun jsOff() { asking = 0; settings.javaScriptEnabled = false }

        /** 等把手停下來再讀 */
        private fun later() { ui.removeCallbacks(keep); ui.postDelayed(keep, 150) }

        override fun startActionMode(cb: ActionMode.Callback, type: Int): ActionMode? = super.startActionMode(object : ActionMode.Callback2() {
            override fun onCreateActionMode(m: ActionMode, menu: Menu) = cb.onCreateActionMode(m, menu).also { selecting = it }
            override fun onPrepareActionMode(m: ActionMode, menu: Menu): Boolean {
                later()
                val changed = cb.onPrepareActionMode(m, menu)
                if (menu.findItem(item) != null) return changed
                menu.add(Menu.NONE, item, 0, "請 Natasha 講解").setShowAsAction(MenuItem.SHOW_AS_ACTION_ALWAYS)
                return true
            }
            override fun onActionItemClicked(m: ActionMode, i: MenuItem): Boolean {
                if (i.itemId != item) return cb.onActionItemClicked(m, i)
                selected { t -> m.finish(); if (t.isNotEmpty()) wikiExplain(t) }
                return true
            }
            override fun onDestroyActionMode(m: ActionMode) {
                // 回呼沒回來（換頁、收掉選取）也要關回去（資安審查 ab46d8a）
                ui.removeCallbacks(keep); selecting = false; jsOff()
                cb.onDestroyActionMode(m)
                // 點了 Natasha 的輸入框、換到她那頁才收掉的還要帶；其他是取消選取。焦點換好了才看得出來
                ui.post { if (!selecting && tab == 2 && natBox?.hasFocus() != true) wikiSel = null }
            }
            override fun onGetContentRect(m: ActionMode, v: View, r: Rect) {
                if (cb is ActionMode.Callback2) cb.onGetContentRect(m, v, r) else super.onGetContentRect(m, v, r)
                pick.set(r)
                val now = r.width() to r.height()
                if (now != size) { size = now; later() }
            }
        }, type)
    }

    /** 原書：書摘頁開在正在讀的那章（Rust 照捲到哪比對原書目錄），原音檔到影音播那一集 */
    private fun wikiSource() {
        val w = wikiWeb
        // 看得到頁首（按鈕在那）就是捲回頂端了：用頁首捲走前讀到的那段
        val at = w?.scrollY?.takeIf { it > (wikiHead?.height ?: 0) } ?: wikiReadY
        val y = at / resources.displayMetrics.density
        val h = (w?.contentHeight ?: 0).toFloat()
        net.execute {
            val j = JSONObject(NativeNook.wikiSource(y, h))
            ui.post {
                if (isDestroyed || !signedIn) return@post
                val b = j.optJSONObject("book")
                when {
                    b != null -> openBookTab(b, str(j, "from"))
                    j.has("media") -> openVideo(j.optString("media"), j.optString("title"))
                    else -> toast(j.optString("error"))
                }
            }
        }
    }

    /** 手機直的：分類樹從左邊浮出來蓋在頁面上，點一頁就換過去（render 會關掉它）；點外面、返回鍵關 */
    private fun wikiTreePop() {
        if (edge?.isShowing == true) return
        loadWikiTree()
        val head = LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(20), dp(12), dp(8), dp(4))
            addView(text("分類", 15f, col(R.color.muted), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(text("書目", 15f, col(R.color.accent)).apply {
                setPadding(dp(12), dp(10), dp(12), dp(10)); background = ripple(ROW_R)
                setOnClickListener { edge?.dismiss(); showWikiList(true) }
            })
        }
        val v = wikiTree.view(wiki?.optString("slug") ?: "", head).apply { background = round(20, tone("card")); clipToOutline = true }
        val pw = PopupWindow(v, minOf(dp(320), root.width - dp(48)), root.height - dp(96), true).apply {
            elevation = dp(8).toFloat(); isOutsideTouchable = true
        }
        edge = pw
        pw.showAtLocation(root, Gravity.START or Gravity.CENTER_VERTICAL, dp(8), 0)
        val w = pw.contentView.rootView
        (w.layoutParams as? WindowManager.LayoutParams)?.let { lp ->
            lp.flags = lp.flags or WindowManager.LayoutParams.FLAG_DIM_BEHIND; lp.dimAmount = .18f
            windowManager.updateViewLayout(w, lp)
        }
    }

    /** Wiki 目錄（Rust 照 sections 給的）：點了捲到那段；只換 # 後面，同一頁不重載（頁面沒 JS） */
    private fun showToc(t: JSONArray) {
        val items = (0 until t.length()).mapNotNull { t.optJSONObject(it) }
        android.app.AlertDialog.Builder(this)
            .setTitle("目錄")
            .setItems(items.map { "　".repeat((it.optInt("level", 2) - 2).coerceIn(0, 3)) + it.optString("title") }.toTypedArray()) { _, i ->
                wikiWeb?.loadUrl(wikiUrl() + "#" + items[i].optString("id"))
            }
            .show()
    }

    /** 網頁程序死掉的 WebView：拿下來丟掉 */
    internal fun drop(w: WebView) { (w.parent as? ViewGroup)?.removeView(w); w.destroy() }

    /** 閱讀器當掉：說一聲，「再試一次」從最後讀到的地方開；去看出處的回到那句 */
    private fun readerGone(w: WebView) {
        if (web === w) {
            web = null
            if (reading != null) { readNote = "閱讀器當掉了，可能是記憶體不夠" }
            render()
        }
        drop(w)
    }

    private fun readerView() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        if (!readFull) addView(topBar(*listOfNotNull(
            iconButton(R.drawable.ic_chevron_left, if (bookTab >= 0) "返回" else "回館藏", col(R.color.fg)) { closeBook() },
            title(reading?.optString("title") ?: "", true),
            if (natSide || natW > 0 || natSheet) null else iconButton(R.drawable.ic_message_circle, "問 Natasha") { opening(false) { natGo() } },
        ).toTypedArray()))
        // 還沒打開、打不開時不放閱讀器：空的 WebView 是一整片黑
        readNote?.let { n ->
            val pending = reading?.let { fetching[it.getLong("id")] }
            val retry = if (n != OPENING || pending?.slow == true) button("再試一次", false) {
                reading?.let {
                    if (n != OPENING || fetching[it.getLong("id")] === pending) openBook(it, readFrom, retry = true)
                }
            } else null
            addView(if (n == OPENING) blank(R.drawable.ic_book_open_text, pending?.line ?: n, act = retry).also { openLine = it.getChildAt(1) as TextView }
                else blank(R.drawable.ic_book_open_text, "這本書打不開", n, retry))
            return@apply
        }
        val w = web ?: Reader.create(this@NookActivity, look.getString("js"), ::readerGone) { onPage(it) }.also {
            web = it; it.loadUrl(bookUrl) // 書開好時人在 Wiki、Natasha：這時才建，現在載
            it.setOnTouchListener { _, _ -> webHold = 0; false }
        }
        (w.parent as? ViewGroup)?.removeView(w)
        if (!natSheet && webUp > 0) webDown()
        w.translationY = -webUp
        // 外面這層把往上移的書頁切在標題列下面
        addView(FrameLayout(context).apply { setBackgroundColor(webTail); addView(w) }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
    }

    // ---- Natasha（第 5 步）：對話串、她邊寫邊念、按住說話、插話 ----

    /** 人物：像直播主站在畫面角落（站長 12/24），去背的上半身，沒有框；胸口以下切在這塊的下緣外。
     *  畫圖執行緒畫好的那張（bmp）貼在算好的位置，背後一圈主色的光淡到邊緣就沒了，說話、錄音時照音量亮。
     *  還沒有或畫不起來時是立繪（設計稿 §5 AvatarFallback）：圓裡一個字 */
    private class Figure(ctx: Context, val tutor: String?, val name: String, val level: () -> Float, val pose: () -> Pose, val fg: Int, val accent: Int, val panel: Int, val max: Int, val onScreen: (Figure, Boolean) -> Unit) : View(ctx) {
        private val p = Paint(Paint.ANTI_ALIAS_FLAG or Paint.FILTER_BITMAP_FLAG)
        private val glow = Paint(Paint.ANTI_ALIAS_FLAG)
        private val at = RectF()
        /** 畫圖執行緒讀：要畫多大（像素，2:3 直式構圖同桌面）。最高 max：細緻 1440、一般 640 */
        @Volatile var w = 0; private set
        @Volatile var h = 0; private set
        /** UI 執行緒換 */
        var bmp: Bitmap? = null
        /** 指左邊的內容時手伸出框外：往左多畫到 reachUntil（放下手要一點時間） */
        private var reachUntil = 0L
        fun point(on: Boolean) { if (on) reachUntil = SystemClock.uptimeMillis() + 700 }
        override fun onSizeChanged(nw: Int, nh: Int, ow: Int, oh: Int) {
            val fh = nh * 2.3f // 只露頭和肩膀：框很小，臉要夠大才看得出表情
            at.set((nw - fh * 2 / 3) / 2, 0f, (nw + fh * 2 / 3) / 2, fh)
            h = minOf(fh.toInt(), max); w = h * 2 / 3
            if (fh > 0) glow.shader = RadialGradient(nw / 2f, nh / 2f, minOf(nw, nh) / 2f, accent, accent and 0xFFFFFF, Shader.TileMode.CLAMP)
            onScreen(this, true)
        }
        override fun onAttachedToWindow() { super.onAttachedToWindow(); onScreen(this, true) }
        override fun onDetachedFromWindow() { onScreen(this, false); super.onDetachedFromWindow() }
        override fun onDraw(c: Canvas) {
            glow.alpha = (50 + 60 * (level() * 4).coerceIn(0f, 1f)).toInt()
            c.drawRect(0f, 0f, width.toFloat(), height.toFloat(), glow)
            bmp?.takeIf { it.width == w && it.height == h }?.let {
                // 上一層不裁（clipChildren=false），這裡自己裁：平常就是這塊，指的時候左邊多框寬的四分之一
                val out = if (SystemClock.uptimeMillis() < reachUntil) width * 0.25f else 0f
                if (out > 0f) (parent as? ViewGroup)?.clipChildren = false
                c.save(); c.clipRect(-out, 0f, width.toFloat(), height.toFloat()); c.drawBitmap(it, null, at, p); c.restore(); return
            }
            val r = minOf(width, height) * 0.3f
            val x = width / 2f
            val y = height / 2f
            p.color = panel
            c.drawCircle(x, y, r, p)
            p.color = fg; p.textSize = r; p.textAlign = Paint.Align.CENTER
            c.drawText(name, x, y + r * 0.35f, p)
            postInvalidateDelayed(66) // 沒掛在畫面上就不會再畫
        }
    }

    /** 畫圖執行緒叫：放掉 GPU 和模型，下次重開 */
    private fun avClose() { NativeNook.avatarClose(); avSize = 0 to 0; avBmps.fill(null) }

    private fun avStart() {
        val f = avFig
        if (!signedIn || !shown || f == null || look.getString("figure") == "off") return
        if (avFailed != 0L && avFailedWho == f.tutor && SystemClock.elapsedRealtime() - avFailed < 60_000) return
        if (!avRunning.compareAndSet(false, true)) return
        drawer.execute {
            try { avLoop() } catch (e: Exception) { Log.w(TAG, "人物畫不了", e); avFail(f.tutor, "", JSONObject()) } finally { avRunning.set(false) }
            // 停下來的那一刻畫面剛好換了新的一塊（上課換張）：接著畫
            ui.post(::avStart)
        }
    }

    private fun avFail(who: String?, what: String, j: JSONObject) {
        Log.w(TAG, what + j.optString("error"))
        avFailedWho = who; avFailed = SystemClock.elapsedRealtime()
    }

    /** 畫圖執行緒：人物離開畫面、App 到背景、登出就停（GPU 留著，onStop 才放） */
    private fun avLoop() {
        var path: String? = null
        var who: String? = null
        var frames = 0
        while (true) {
            val f = avFig
            if (f == null || !shown || !signedIn) return
            if (path == null || who != f.tutor) {
                who = f.tutor
                val m = JSONObject(NativeNook.avatarModel(File(noBackupFilesDir, "natasha").path, who))
                if (m.has("error")) return avFail(who, "人物模型拿不到：", m)
                path = m.getString("path"); avSize = 0 to 0
            }
            val t = SystemClock.uptimeMillis()
            // 大小只讀一次：摺開摺合時 UI 執行緒會改，兩次讀到不同的值 buffer 就對不上（模擬器實測）
            val w = f.w
            val h = f.h
            if (w > 0 && h > 0 && !avPending.get()) {
                if (avSize != w to h) {
                    val o = JSONObject(NativeNook.avatarOpen(path, w, h))
                    if (o.has("error")) { avSize = 0 to 0; return avFail(who, "人物開不了：", o) }
                    avSize = w to h
                    avBuf = ByteBuffer.allocateDirect(w * h * 4)
                    for (k in avBmps.indices) avBmps[k] = Bitmap.createBitmap(w, h, Bitmap.Config.ARGB_8888)
                }
                avReact.getAndSet(null)?.let(NativeNook::avatarReact)
                val p = f.pose()
                if (!NativeNook.avatarDraw(p.state, p.mood, p.level, p.words, p.silent, p.left, p.pointing, avBuf)) { avSize = 0 to 0; return }
                val b = avBmps[avNext]!!
                avBuf.rewind(); b.copyPixelsFromBuffer(avBuf); avBuf.rewind()
                avPending.set(true)
                ui.post { if (avFig === f) { f.bmp = b; f.point(p.pointing); f.invalidate() }; avPending.set(false) }
                avNext = 1 - avNext
                // 每 300 幀（約 10 秒）記一次每幀 p50／p95 和 GPU：adb logcat -s nook 看
                if (++frames % 300 == 0) Log.i(TAG, "人物效能 " + NativeNook.avatarStats())
            }
            Thread.sleep(maxOf(1L, 33 - (SystemClock.uptimeMillis() - t)))
        }
    }

    /** 錯誤：要重新登入就登出，其他記在 natNote；回 true 表示處理掉了 */
    private fun natErr(j: JSONObject, what: String): Boolean {
        if (j.optBoolean("login")) { signOut("登入過期了，請重新登入"); return true }
        if (!j.has("error")) return false
        natNote = what + j.optString("error"); natFill()
        return true
    }

    /** 這頁右下角浮得下她嗎：橫放太矮、內螢幕正在看影片（會蓋住）的不行 */
    private fun natFits() = resources.configuration.screenHeightDp >= 480 && !(tab == 3 && hot.watching && canDock)

    /** 浮不下時放旁邊或書上；都不行回 false（去她那頁） */
    private fun natBeside(): Boolean {
        if (canDock) { natDock = true; natMoved = true }
        else if (reading != null) { tab = 0; natSide = true }
        else return false
        return true
    }

    /** 叫她出來：浮在這頁右下角，看完收起來還在原來的地方 */
    internal fun natGo() {
        if (tab == 4) return
        if (natW == 0 && !natSheet) {
            if (natAside && canDock) natDock = true
            else if (natFits()) { natSheet = true; natSheetAt = natPlace() } else if (!natBeside()) return goTab(4)
        }
        readFull = false
        render(); natOpen()
    }

    /** 浮窗收起來就沒有念稿的鈕了：她停下來（一直聊的只暫停，再打開接著聊）。在整理重點的照樣整理完 */
    private fun natQuiet() { talkDrop(); if (natChatting) return; if (natNotes == null) natHush() else speaker.stop() }

    private fun natHide() {
        talkDrop()
        if (natSheet) natQuiet()
        natBlur()
        natSheet = false; natSide = false; natDock = false; natMoved = false; render()
    }

    /** 她和對話浮在 main 右下角，上面照樣能捲、能點。正在看影片時影片整個縮到她上面（影片層疊在頁面前面，會蓋住她） */
    private fun natOver(main: View) = FrameLayout(this).apply {
        val above = tab == 3 && hot.watching
        if (!above) addView(main, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
        addView(LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            addView(if (above) main else View(context), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1 - natTall))
            addView(natashaView(true).apply {
                if (!above) addView(natGrip(this), 0, LinearLayout.LayoutParams(MATCH_PARENT, dp(24)))
                isClickable = true // 點到空白不要點到下面那頁
                background = round(24, col(R.color.bg)).apply { setStroke(dp(1), col(R.color.line)) }; clipToOutline = true; elevation = dp(12).toFloat() // 深色時影子看不到，靠框線分出來
            }, LinearLayout.LayoutParams(natCardW, 0, natTall).apply { gravity = Gravity.END; setMargins(dp(8), dp(8), dp(8), dp(8)) })
        }, FrameLayout.LayoutParams(MATCH_PARENT, MATCH_PARENT))
    }

    /** 浮著的她上緣的把手：拖著變高變矮，點一下在最高和平常之間換 */
    @SuppressLint("ClickableViewAccessibility") // 點一下在 setOnClickListener，拖不動的人也用得到
    private fun natGrip(card: View) = FrameLayout(this).apply {
        contentDescription = "Natasha 的高度：拖著調，點一下放到最高或回平常"
        addView(View(context).apply { background = round(2, col(R.color.line)) }, FrameLayout.LayoutParams(dp(40), dp(4), Gravity.CENTER))
        fun tall(v: Float) {
            val box = card.parent as? ViewGroup ?: return
            (card.layoutParams as LinearLayout.LayoutParams).run { weight = v; width = natCardW }
            (box.getChildAt(0).layoutParams as LinearLayout.LayoutParams).weight = 1 - v
            box.getChildAt(0).requestLayout(); card.requestLayout()
        }
        fun keep(v: Float) { tall(v); natLift = false; natTallSet = v; natUnder?.requestLayout(); natFigs.fit() }
        natTallNow = { tall(natTall); natUnder?.requestLayout(); natFigs.fit() }
        setOnClickListener { keep(if (natTall > SHEET + .01f) SHEET else SHEET_MAX) }
        var from = 0f; var was = 0f; var now = 0f; var moved = false
        setOnTouchListener { v, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { from = e.rawY; was = natTall; now = was; moved = false }
                MotionEvent.ACTION_MOVE -> {
                    val d = from - e.rawY
                    if (moved || abs(d) > ViewConfiguration.get(context).scaledTouchSlop) {
                        moved = true
                        now = (was + d / maxOf(1, (card.parent as View).height)).coerceIn(natLow, SHEET_MAX)
                        tall(now)
                    }
                }
                MotionEvent.ACTION_UP -> if (moved) keep(now) else v.performClick()
                MotionEvent.ACTION_CANCEL -> if (moved) tall(was)
            }
            true
        }
    }

    /** 講解這句（i 是第幾句，-1 是正在播的）：先暫停，不跟她的聲音疊在一起；正在播的那句由 Rust 補。她已經在旁邊就在那裡回 */
    internal fun openTalk(ask: String, i: Int = -1) {
        ctl?.pause()
        if (natW > 0) return natAsk(ask)
        // 停在兩句中間算剛念完的那句（同 Rust 的 line_at）；聽寫是正在做的那句
        val pos = ctl?.currentPosition ?: 0
        natCue = if (i >= 0) i else if (mode == 1 && dict.has("i")) dict.optInt("i") else (0 until cueAdapter.count).lastOrNull { cueAdapter.getItem(it).getLong(0) <= pos } ?: 0
        natCueAsks = 0
        lessonOn = false
        cueAdapter.notifyDataSetChanged()
        render()
        // 字幕捲到別處時那句還沒畫出來，講解沒地方放：先跳過去（看得到的由 natPut 慢慢捲）
        if (mode != 1) cueJump(natCue)
        natOpen(); natAsk(ask)
    }

    /** 跳到第 i 句。排版前 [frame] 又刷新一次清單的話會留在原位，所以畫之前再核，沒到就再跳 */
    private fun cueJump(i: Int) {
        var left = 5
        cueList.viewTreeObserver.addOnPreDrawListener(object : ViewTreeObserver.OnPreDrawListener {
            override fun onPreDraw(): Boolean {
                val at = i + cueList.headerViewsCount
                if (natCue != i || left-- == 0 || at in cueList.firstVisiblePosition..cueList.lastVisiblePosition) {
                    cueList.viewTreeObserver.removeOnPreDrawListener(this)
                    return true
                }
                cueList.setSelectionFromTop(at, dp(8))
                return false
            }
        })
        cueList.invalidate()
    }

    /** 講解開著時，問的一直是展開的那句：暫停後位置會再動一點，可能跨到下一句 */
    private fun cueMs() = natCue.takeIf { it in 0 until cueAdapter.count }?.let { cueAdapter.getItem(it).getLong(0) }

    /** 收起講解：她還在念、在寫就停；對話留在她那頁 */
    private fun closeTalk() {
        if (natCue < 0) return
        dropTalk()
        natBlur()
        cueAdapter.notifyDataSetChanged(); render()
    }

    /** 她收起來時鍵盤一起收：不然還佔著半個畫面 */
    private fun natBlur() = natBox?.let { b -> if (b.hasFocus()) { getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(b.windowToken, 0); b.clearFocus() } }

    /** 只收狀態，不重畫 */
    private fun dropTalk() { natHush(); natCue = -1; cueTalk = null; cueChat = null }

    /** 展開在那句下面的講解。natChat 指到這裡，natFill 就只列這次問的 */
    private fun talkView() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        isClickable = true // 點到空白不算點那句字幕
        setPadding(dp(if (wide) 72 else 16), 0, dp(8), dp(12)) // 跟那句字幕的字對齊；外螢幕窄就不縮
        addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text("Natasha", 13f, col(R.color.muted), true), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(button("整段對話", false) { goTab(4) })
            addView(iconButton(R.drawable.ic_x, "收起講解", size = 20) { closeTalk() }, LinearLayout.LayoutParams(dp(48), dp(48)))
        })
        val chat = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; setPadding(0, 0, dp(8), 0) }
        addView(chat)
        natChat = chat; cueChat = chat; natScroll = null; cueTalk = this
    }

    /** 講解開著時播放列換成這條：接著聽、念稿控制、再問一句 */
    private fun talkDock(dock: LinearLayout) {
        dock.addView(LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(button("接著聽", true) {
                val at = natCue
                closeTalk()
                if (at in 0 until cueAdapter.count) { cueFollow = true; playFrom(cueAdapter.getItem(at).getLong(0)) }
            }.apply { contentDescription = "收起講解，從這句接著聽" })
            addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; natBar = this; natBarDrawn = null }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginStart = dp(8) })
            addView(voicePick())
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { bottomMargin = dp(6) })
        dock.addView(natComposer("再問一句…").apply { elevation = 0f; background = round(26, col(R.color.bg)) })
    }

    /** 把 v 裡從 top 到 bottom 那段捲進來（字幕清單或聽寫的捲動頁）；pin：不管看不看得到都捲到最上面 */
    private fun talkShow(v: View, top: Int, bottom: Int, pin: Boolean) {
        var host = v.parent
        while (host != null && host !is AbsListView && host !is ScrollView) host = host.parent
        val h = host as? ViewGroup ?: return
        val r = Rect(0, top, 1, bottom)
        runCatching { h.offsetDescendantRectToMyCoords(v, r) }.onFailure { return }
        val y0 = if (h is ScrollView) h.scrollY else 0
        val by = when {
            pin -> r.top - y0 - dp(8)
            r.top < y0 || r.bottom > y0 + h.height -> r.top - y0 - h.height / 3
            else -> return
        }
        if (h is ScrollView) h.smoothScrollBy(0, by) else (h as AbsListView).smoothScrollBy(by, 250)
    }

    /** 叫她出來，游標進輸入框、鍵盤跟著出來（熱門「問這支影片」，同電腦版） */
    internal fun natAskBox() {
        opening(false) { natGo() }
        val b = natBox ?: return
        b.post { if (b.isAttachedToWindow && b.requestFocus()) getSystemService(InputMethodManager::class.java).showSoftInput(b, 0) }
    }

    /** 她在畫面上：那頁、旁邊、蓋在上面 */
    private val natSeen get() = natW > 0 || natSheet || tab == 4 || (reading != null && natSide)

    /** 第一次打開：拿對話串；她還在寫就接著看 */
    private fun natOpen() {
        if (!signedIn) return
        natWake()
        if (natLoad == 2) return natTopicCheck()
        if (natLoad != 0) return
        natLoad = 1; natNote = "載入中…"; wait("nat"); natFill()
        val (seq, epoch) = natSeq to natEpoch
        val n = ++natOpens
        if (natLines == null) natTopicOf(natHere()).let { t -> natThread("turn", "topic" to str(t, "topic"), "label" to t.optString("label", "一般")) }
        val topic = natTopic
        load.execute { // 不排在 talkNet：對話拿不到時，照樣說得出去
            val j = JSONObject(NativeNook.natashaChat(topic ?: ""))
            ui.post {
                if (isDestroyed || natEpoch != epoch || n != natOpens) return@post
                if (natNote == "載入中…") natNote = null
                natLoad = 0 // 失敗的話下次打開再拿
                if (natErr(j, "拿不到對話：")) return@post
                natLoad = 2
                // 載入中就先說了一句：舊的接在前面；她那輪由那一句接手
                natThread("load", "topic" to topic, "lines" to j.optJSONArray("lines")); pictures.again(); natFigs.again()
                if (natSeq == seq && natJob < 0 && !natAsking && !j.isNull("job")) natFollow(j.getLong("job"), seq)
                if (natSeen) natTopicCheck() // 收著時不照路過的頁換：一串慢的要幾十秒，打開她會等在別頁那串後面。打開時會再對
                natFill()
            }
        }
    }

    /** 他打開她、要說話、開始打字：先叫醒她，隔很久沒聊的第一句少等幾秒；20 秒內不重複 */
    private fun natWake() {
        val now = SystemClock.uptimeMillis()
        if (!signedIn || (natWoke > 0 && now - natWoke < 20_000)) return
        natWoke = now
        NativeNook.natashaWake()
    }

    /** 對話做一件事（nook-jni thread.rs），換成回來的整份 */
    private fun natThread(op: String, vararg with: Pair<String, Any?>): JSONObject {
        val q = JSONObject().put("op", op)
        for ((k, v) in with) q.put(k, v ?: JSONObject.NULL)
        val j = JSONObject(NativeNook.natashaThread(q.toString()))
        natLines = j.getJSONArray("lines"); natOlder = j.getInt("older")
        natTopic = str(j, "topic"); natLabel = j.optString("label").ifEmpty { "一般" }
        return j
    }

    /** 問她算哪一串；一般那串寫現在這頁的名字（同電腦版 natasha_label_of） */
    private fun natTopicOf(here: String) = JSONObject(NativeNook.natashaTopic(here)).also { t ->
        val page = if (tab == 4) natFrom else tab
        if (str(t, "topic") == null && page != 4) t.put("label", TABS[if (page == tab) face else page])
    }

    /** 換了在看的東西（#870、#1473）：整條換成那一串。
     *  她在回、在送、在錄、在聽寫、在整理重點時不換（那一輪屬於原本那串），回完再換；念到一半的照念 */
    private fun natTopicCheck() {
        if (natJob >= 0 || natAsking || natNotes != null || rec != null || natHearing) return
        val t = natTopicOf(natHere())
        if (str(t, "topic") == natTopic) {
            // 名字比頁晚到（Wiki 標題還在載）
            val label = t.optString("label", "一般")
            if (label != natLabel) natThread("name", "topic" to natTopic, "label" to label) else if (str(t, "hint") == natHint) return
            return natFill()
        }
        natTurn(t)
        natOpen()
    }

    /** 換到 `t` 那一串：清空，還在拿的舊那串、沒送出的那句丟掉（同電腦版）。接著 [natOpen] 去拿 */
    private fun natTurn(t: JSONObject) {
        natThread("turn", "topic" to str(t, "topic"), "label" to t.optString("label", "一般"))
        // 沒送成的那句放回輸入框，不跟著上一頁不見
        natUnsent?.let { u -> natBox?.run { append(if (text.isEmpty()) u.text else "\n" + u.text) } }
        natTail = null; natUnsent = null; natLoad = 0; natEpoch++
        natTold = -1; natHeard = null
        natStray = true; natBarTick()
    }

    /** 對話中間（第 `from` 則起）多了 `n` 則：正在重念的、字還在長的那則跟著往後移 */
    private fun natShift(from: Int, n: Int) {
        natReread?.let { if (it >= from) natReread = it + n }
        natTail?.let { if (it.line >= from) natTail = Tail(it.line + n, it.body, it.shown, it.text) }
    }

    /** 送後端的「她看得到什麼」：閱讀器（書由 Rust 補）或切過來前那一頁。
     *  asking：真的要問了，帶上畫面上的字；沒有自己一套說法的頁（我的劃線、測驗、熱門清單、教室首頁…）Rust 才用它。設定頁有帳號，不收 */
    private fun natHere(visible: JSONArray? = null, notes: Boolean = false, asking: Boolean = false): String {
        val j = JSONObject().putOpt("visible", visible)
        if (asking && reading == null && !notes) j.putOpt("seen", if (tab == 4) natLeft else if (tab == 5) null else onScreen(pageNow))
        // Wiki 的「請 Natasha 講解」：講的是那頁，從書開的也是
        natWikiSel?.let { return wikiSeen(j.put("screen", "wiki").put("wiki", wiki?.optString("slug") ?: "").put("selection", it)).toString() }
        if (reading != null && tab != 2 && !notes) return j.put("screen", "reader").toString()
        when (if (tab == 4 || notes) natFrom else tab) { // 她在旁邊：就是現在這頁
            0 -> {
                j.put("screen", "library")
                // 劃線、原始碼、網站那幾頁沒有書單
                if (mine == null && wikiSrc.kind == null) j.put("visible", if (library.shown) library.titles() else seenTitles(books, "title"))
            }
            1 -> {
                j.put("screen", "media")
                val e = ep
                // 聽力教材開著：單字、重點句由 Rust 補
                if (e != null) j.put("media", JSONObject().put("id", e.optString("id")).put("ms", cueMs() ?: ctl?.currentPosition ?: e.optLong("start")).put("lesson", lessonOn))
                else if (study == 0) j.put("visible", seenTitles(epShown, "title"))
                else if (study == 2) j.put("visible", words.seen())
                else if (study == 3) j.put("visible", stats.seen())
            }
            2 -> wikiSeen(j.put("screen", "wiki").putOpt("wiki", wiki?.optString("slug"))) // 首頁是空字串；還沒載到不帶
            3 -> hot.here(j, notes)
            // 上課中：哪位老師、哪一張、講到第幾句由 Rust 照開著的課補
            6 -> j.put("screen", if (classroom.lesson.shown) "classroom" else "natasha")
            // 開著哪個範例的哪個檔、內容、波形游標由 Rust 補，這裡只給原始碼看得到哪幾行、選了哪些字；沒開檔 Rust 當一般聊天
            Chip.TAB -> { j.put("screen", "chip"); chip.seenLines()?.let { (a, b) -> j.put("from", a).put("to", b) }; chip.picked()?.let { (a, b) -> j.put("pick_from", a).put("pick_to", b) } }
            // 現在設計的那幾行字由 Rust 補；開著 LLM 學習路的一站、全圖，Rust 改成晶片頁的那條（#1195）；切到設計台那頁只有畫面知道
            Llm.TAB -> j.put("screen", "llm").put("desk", llm.deskOn)
            5 -> j.put("screen", "natasha").put("visible", JSONArray(listOf("設定：外觀、開啟時、Natasha、這支手機、帳號")))
            else -> j.put("screen", "natasha")
        }
        return j.toString()
    }

    /** 現在這一頁（不含旁邊、蓋在上面的 Natasha） */
    private var pageNow: View? = null

    /** 畫面上看得到的字，由上到下，最多 50 段（後端 visible 的上限）；他打的字不收 */
    private fun onScreen(v: View?): JSONArray = JSONArray().also { out ->
        val r = Rect()
        fun walk(v: View) {
            if (out.length() >= 50 || !v.isShown || !v.getGlobalVisibleRect(r)) return
            when (v) {
                is EditText -> {}
                is TextView -> v.text.trim().takeIf { it.isNotEmpty() }?.let { out.put(it.toString()) }
                is ViewGroup -> for (i in 0 until v.childCount) walk(v.getChildAt(i))
            }
        }
        v?.let(::walk)
    }

    /** 清單上的前 50 個標題（後端 visible 的上限） */
    private fun seenTitles(a: JSONArray?, key: String) = JSONArray().apply {
        for (i in 0 until minOf(50, a?.length() ?: 0)) a!!.optJSONObject(i)?.let { put(it.optString(key)) }
    }

    /** Wiki 畫面上的：頁開著就給捲到哪（Rust 換成小節的名字）和選著的字；清單開著就給標題（分類樹由 Rust 補） */
    private fun wikiSeen(j: JSONObject): JSONObject {
        val w = wikiWeb; val slug = wiki?.optString("slug")
        val page = wikiHits == null && !wikiShowBooks && !wikiReview
        if (page && slug != null && w != null) {
            j.put("scroll", (w.scrollY / resources.displayMetrics.density).toDouble()).put("height", w.contentHeight)
            wikiSel?.takeIf { it.first == slug && !j.has("selection") }?.let { j.put("selection", it.second) }
        }
        when {
            wikiReview -> {}
            wikiHits != null -> j.put("visible", seenTitles(wikiHits, "label"))
            wikiShowBooks && wikiByBook -> j.put("visible", seenTitles(wikiBooks, "title"))
            wikiShowBooks || (wikiSide && slug == "") -> j.put("list", "tree") // 首頁：內螢幕左欄的分類樹
        }
        return j
    }

    private fun natSend() {
        val b = natBox ?: return
        val said = b.text.toString().trim().ifEmpty { if (boards.fresh("")) Boards.LOOK else "" } // 只寫了板子：不用再想一句話
        if (!natTell(said, "type")) return
        b.setText("")
        getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(b.windowToken, 0) // 鍵盤會蓋住回答，同上課舉手
    }

    /** 自己打的、說的一句：附著的圖跟著送（講解那些鈕走 [natAsk]、整理重點走 [natSay]，不帶圖）。沒送的回 false，打的字留著。
     *  by：他怎麼問的（[chatStart]），問出去就開始一直聊；null 是聊天裡講的一句。board：帶哪一份手寫板 */
    private fun natTell(s: String, by: String? = null, board: Long = boards.freeze("")): Boolean {
        if (natStay && NativeNook.goOnOnly(s)) { natStay = false; speaker.pause(false); natFill(); natBarTick(); return true } // 停著時說「繼續」：從停的地方接著念
        if (NativeNook.holdOnly(s)) { natWait(); return true } // 只是叫她等：人對談時對方停下來安靜等，不會回一段話
        val ink = boards.still("", board)
        val why = if (pictures.fitting > 0) Pictures.FITTING else if (ink > 0 && pictures.full) Pictures.BOARD_TOO else if (s.isEmpty() && pictures.any) Pictures.NEED_WORDS else null
        if (why != null) { natNote = why; natFill() }
        if (why != null || s.isEmpty()) return false
        // 用講的、等著聽：她先回一句短的
        val along = pictures.take(ink)
        boards.asked("", ink)
        if (by == null) natSay(s, along = along, spoken = true)
        else chatAsk(false, by) { natSay(s, along = along, spoken = by == "say" && (natChatting || look.getBoolean("voice"))) }
        return true
    }

    /** 按鈕替他問的（「講解這句」「請 Natasha 講」…）。整理重點走 [natSay]，不會開麥克風 */
    internal fun natAsk(t: String, visible: JSONArray? = null) = chatAsk(false, "button") { natSay(t, visible) }

    /** 他問一句（打字、說話、按鈕）：開始一直聊再送，她講完直接開口就好，不用再按一次（#1260） */
    internal fun chatAsk(who: Boolean, by: String, send: () -> Unit) {
        chatWhyNot = null
        val on = chatStart(who, by)
        send()
        // 暫停在另一段的：改在這一段接著聽，這句也照念
        if (on && natChatting && talk == null) { chatTopic = natTopic; chatMute = -1 }
        val why = chatWhyNot ?: return
        chatWhyNot = null
        noteTo(who, why)
        if (why == MIC_FIRST) micReady() // 先送出問題才跳權限視窗
    }

    /** 說一句：她還在念、在寫就先停（後端也會打斷上一輪） */
    internal fun natSay(t: String, visible: JSONArray? = null, notes: String? = null, along: Pictures.Along = Pictures.Along(), spoken: Boolean = false) {
        val here = natHere(visible, notes != null, true)
        natWikiSel = null; wikiSel = null
        natPut(t, here, notes, along, spoken)
    }

    private fun picturesChanged() { natFill(); teacher.pictured() }

    internal fun revokePictures(key: String?) {
        pictures.cache.revoke(key)
        natUnsent = natUnsent?.current(pictures.cache)
        picturesChanged()
    }

    private fun natPut(t: String, here: String, notes: String? = null, along: Pictures.Along = Pictures.Along(), spoken: Boolean = false) {
        if (natChatting) NativeNook.chatSaid()
        natStay = false // 新的一句就不等了（審查 4453194）
        natYield()
        natSeq++; natUnsent = null; natAsking = false
        talkTo(false) // 上課時在旁邊問她：老師先停
        teacher.askedNatasha() // 她答完念完，課自己接著講
        if (notes == null) hot.still() // 整理重點不念出來，影片照播
        natNotes = notes
        val seq = natSeq
        val login = pictures.epoch
        // 按鈕直接問的（講解、整理重點）比畫面先換頁：先換到這句的那一串，收尾時拿回那串
        val to = natTopicOf(here)
        val turned = str(to, "topic") != natTopic
        // 同一串裡她還沒開口的那一輪收起來，跟這句一起回（#1474）；別串的照樣回完，只是不畫在這裡
        val merge = notes == null && !turned
        val over = if (merge) natJob else -1L
        natJob = -1; natBlank()
        if (turned) { natTurn(to); natOpen() }
        val heard = natHeard.takeIf { merge }
        natHeard = null
        natPlugged = audio.plugged()
        // 一直聊暫停時打字問的（在另一串、有別的聲音在播）：念不念照念稿開關，不因為在聊就出聲
        if (natChatting && talk == null && !look.getBoolean("voice")) chatMute = natSeq
        val own = --natOwn
        val mine = JSONObject().put("id", own).put("mine", true).put("body", t).put("pictures", pictures.hold(along))
        natThread("push", "line" to mine)
        if (natCue >= 0) natCueAsks++
        natAsking = true; natNote = null; natAsked = SystemClock.uptimeMillis(); natFill(); natTick()
        // 第一次：那句字幕捲到最上面，講解接在下面；再問的：新問的那句和下面幾行看得到就不捲
        if (natCue >= 0) cueChat?.let { c -> c.post {
            if (natCueAsks <= 1) ((cueTalk?.parent as? View)?.takeIf { it.parent === cueList } ?: cueTalk)?.let { talkShow(it, 0, it.height, true) }
            else c.getChildAt(c.childCount - 2)?.let { talkShow(it, 0, it.height + dp(120), false) }
        } }
        talkNet.execute {
            val up = pictures.send(along, login)
            val ids = up.optJSONArray("ids")
            // 收起來的那輪後端可能剛好開始寫了：他一個字都沒聽到
            val old = natLate?.takeIf { merge && it.first == login }?.second ?: over
            val follow = JSONObject().put("merge", merge).putOpt("cut", if (old >= 0) JSONObject().put("job", old) else heard)
            val j = if (ids == null) up else JSONObject(NativeNook.natashaSay(t, here, LongArray(ids.length(), ids::getLong), spoken, along.ink, follow.toString()))
            // 記著是哪次登入的：登出後才回來的，下一個人的第一句不能帶著它
            natLate = if (notes != null || j.isNull("job")) null else login to j.getLong("job")
            if (!j.isNull("inkId")) ids?.put(j.getLong("inkId"))
            ui.post {
                if (isDestroyed || natSeq != seq) return@post
                natAsking = false; natLate = null
                if (j.has("error")) { org.quarktech.pad.PadCore.told(along.ink, false); boards.refresh() } // 圖沒傳成也算：放開，讓他再按
                if (j.has("error")) natUnsent = Unsent(own, t, here, along, "沒送出：" + j.optString("error")).current(pictures.cache).takeIf { natNotes == null } // 整理重點有自己的鈕
                if (natErr(j, "沒送出：")) {
                    if (old >= 0 && !j.optBoolean("login")) { natFollow(old, seq); natFill() } // 收起來的那輪後端還會回，接著等
                    return@post natNotesEnd(null)
                }
                if (along.ink > 0 && j.isNull("inkId")) toast("手寫板已清除或已過期，這句沒帶到筆跡")
                if (ids != null) { pictures.sent(mine, ids); natThread("set", "id" to own, "with" to JSONObject().put("pictures", ids)) }
                if (j.isNull("job")) { natNote = "她現在忙，等一下會回"; natNotesEnd(null) } else natFollow(j.getLong("job"), seq)
                natFill()
            }
        }
    }

    /** 一直看她寫到哪（後端等到有新的才回），新寫完的句子交給念稿；寫完了收尾。不排在 talkNet：等的時候插話、送下一句要送得出去 */
    private fun natFollow(job: Long, seq: Int, fails: Int = 0, rev: String? = null) {
        natJob = job
        if (natNotes == null) natTold = job
        if (natAsked == 0L) natAsked = SystemClock.uptimeMillis()
        natTick()
        load.execute {
            val j = JSONObject(NativeNook.natashaLive(job, rev))
            ui.post {
                if (!isDestroyed && j.optBoolean("ink")) boards.refresh(true)
                if (isDestroyed || natSeq != seq) return@post
                if (j.has("error") && !j.optBoolean("login") && fails < 3) {
                    ui.postDelayed({ if (natSeq == seq) natFollow(job, seq, fails + 1) }, 2000)
                    return@post
                }
                if (natErr(j, "拿不到她的回答：")) { natJob = -1; natNotesEnd(null); return@post natFill() }
                // 這輪跟後面那句（多半是別台說的）一起回了：重拿這串，接著跟新的那輪
                if (j.optBoolean("merged")) { natJob = -1; natBlank(); natLoad = 0; natOpen(); return@post natFill() }
                val looked = natLooking
                str(j, "partial")?.let { if (it != natPartial) { natPartial = it; natCaught = false } }
                natLooking = str(j, "looking")
                // 先交的留著；換成第二張才重畫
                val fig = j.optJSONObject("figure")
                val figs = fig != null && fig.optLong("key") != natFig?.optLong("key")
                if (figs) natFig = fig
                natMood = str(j, "mood")
                natDoing = str(j, "doing"); natHeld = j.optBoolean("held")
                // 多的字由 natTick 一點一點長出來
                if (natTyped.isNotEmpty() && (figs || natLooking != looked)) natFill()
                natTick()
                if (natNotes == null) natSpeak(j.optJSONArray("say"))
                if (j.optBoolean("writing")) ui.postDelayed({ if (natSeq == seq) natFollow(job, seq, rev = str(j, "rev")) }, if (natChatting && j.isNull("rev")) 150 else j.optLong("next", 1000)) // 後端不會等的：聊天時早點開口
                else natFinish(job, seq)
            }
        }
    }

    /** 等的那行每秒換秒數、寫到一半的字一點一點長出來；只換她那則，前面選到一半的字、捲到的地方都留著 */
    private val natLoop = Runnable { natTick() }
    private var natTicked = 0L
    private fun natTick() {
        ui.removeCallbacks(natLoop)
        if (natCaught && natJob < 0 && !natAsking && natTail == null) { natTicked = 0; return }
        val now = SystemClock.uptimeMillis()
        val ms = if (natTicked == 0L) TYPE_MS else now - natTicked
        natTicked = now
        if (!natCaught) {
            val j = JSONObject(NativeNook.typingStep(natPartial, natShown, ms))
            natShown = j.optInt("shown"); natCaught = j.optBoolean("end")
            val s = j.optString("text")
            if (s != natTyped) {
                natTyped = s
                val box = natLive; val (_, r) = natRich[-1] ?: (null to null)
                if (box == null || r == null || s.isEmpty()) natFill()
                else { r.fill(box, s); natRich[-1] = s to r; if (natMarked?.first == -1) natMarked = null; natKeep() }
            }
        }
        natTail?.let { t ->
            val j = JSONObject(NativeNook.typingStep(t.body, t.shown, ms))
            t.shown = j.optInt("shown"); t.text = j.optString("text")
            val (box, r) = natLive to natRich[t.line]?.second
            if (j.optBoolean("end")) { natTail = null; natFill() }
            else if (box != null && r != null) { r.fill(box, t.text); natRich[t.line] = t.text to r; if (natMarked?.first == t.line) natMarked = null; natKeep() }
        }
        natWait?.let { w -> natWaiting().let { if (it != "${w.text}") w.text = it } }
        ui.postDelayed(natLoop, TYPE_MS)
    }

    private var askTraced = listOf("", "")
    /** 只有接假後端的測試版才跑：問了之後畫面上看得到什麼，變了就印一行（同電腦版的 NOOK_TRACE），出版前的檢查照它判斷（#1253） */
    private fun askTrace() {
        if (isDestroyed) return
        fun size(s: String) = s.toByteArray().size
        val wait = natWait?.takeIf { it.isShown }?.text ?: ""
        val old = natLastHers()?.let { natLines?.optJSONObject(it) }?.optString("body") ?: ""
        val (at, all) = natTail?.let { it.shown to size(it.body) } ?: if (natPartial.isNotEmpty()) natShown to size(natPartial) else if (natJob >= 0 || natAsking) 0 to 0 else size(old).let { it to it }
        val her = if (!natSpeaker.isInitialized()) "0/0 聲音等=0" else "${speaker.now}/${natScript.size} 聲音等=${speaker.prep}"
        val now = listOf("她 字=$at/$all 念=$her 等=$wait 註=${natNote ?: ""}", classroom.lesson.askTrace())
        for ((a, b) in askTraced.zip(now)) if (a != b && b.isNotEmpty()) Log.i("nookask", "TRACE $b")
        askTraced = now
        ui.postDelayed(::askTrace, 40)
    }

    /** 還沒有字時那一行 */
    private fun natWaiting() = natDoing?.takeIf { natHeld } ?: NativeNook.typingWait(natDoing, (SystemClock.uptimeMillis() - natAsked) / 1000)

    /** 這一輪寫的收掉（存好的那則會換上、或被插話） */
    private fun natBlank() { natPartial = ""; natShown = 0; natTyped = ""; natCaught = true; natDoing = null; natHeld = false; natAsked = 0; natLooking = null; natTail = null; natFig = null }
    /** 沒寫完就停了：寫到一半的字和圖留在對話串 */
    private fun natHalf(end: String) { if (natPartial.isNotEmpty()) natThread("push", "line" to (natFig ?: JSONObject()).put("id", --natOwn).put("mine", false).put("body", natPartial + end)) }

    /** 收尾：拿存好的對話串（她那則是後端存的版本），最後沒念的念完 */
    private fun natFinish(job: Long, seq: Int) {
        val topic = natTopic // 她在寫就不換段：還是問的那一串
        talkNet.execute {
            val j = JSONObject(NativeNook.natashaFinish(job, topic ?: ""))
            ui.post {
                if (!isDestroyed && j.optBoolean("ink")) boards.refresh(true)
                if (isDestroyed || natSeq != seq) return@post
                natJob = -1
                if (natErr(j, "")) { natHalf(""); natBlank(); natNotesEnd(null); return@post natFill() }
                j.optJSONArray("lines")?.let { natLoad = 2; natOpens++; natThread("merge", "topic" to topic, "lines" to it); pictures.again(); natFigs.again() } // 整串都在這了：還在載入的那份不用了
                if (natNotes == null) str(j, "note")?.let { natNote = it }
                val (partial, shown) = natPartial to natShown
                natBlank() // 念到哪句從這裡起標在存好的那則
                if (natNotes == null) {
                    natLines?.let { a -> natLastHers()?.let { i ->
                        val body = a.getJSONObject(i).optString("body")
                        val at = NativeNook.typingResume(body, j.optString("reply"), partial, shown)
                        if (at < body.toByteArray().size) natTail = Tail(i, body, at, JSONObject(NativeNook.typingStep(body, at, 0)).optString("text"))
                    } }
                    natSpeak(j.optJSONArray("say"))
                    // 開著念稿卻一句都沒念：說為什麼，不讓他猜是不是壞了
                    if (natSeq == chatMute && !natVoiced && natScript.isNotEmpty() && look.getBoolean("voice") && natNote == null) natNote = UNREAD
                    natTick()
                }
                natNotesEnd(natLastHers()?.let { natLines?.optJSONObject(it) }?.optString("body"))
                if (natSeen) natTopicCheck() // 她在回的時候換了頁
                natFill()
                askedLoad() // 剛問的那句多一個記號
            }
        }
    }

    private fun askedClear() { asked = emptyMap(); askedRaw = ""; askedOpen = -1; askedOld.clear(); askedFar.clear() }

    /** 重拿開著的這集問過的句子；換了集、內容沒變就不動 */
    private fun askedLoad() {
        val id = ep?.optString("id")?.takeIf { it.isNotEmpty() } ?: return
        load.execute {
            val j = JSONObject(NativeNook.mediaAsked())
            ui.post {
                if (isDestroyed || ep?.optString("id") != id || str(j, "vid") != id) return@post
                val on = j.optJSONArray("on") ?: JSONArray()
                if (on.toString() == askedRaw) return@post
                askedRaw = on.toString()
                asked = (0 until on.length()).associate { on.getJSONArray(it).let { r -> r.getInt(0) to r.getJSONArray(1) } }
                if (askedOpen !in asked) askedOpen = -1
                cueAdapter.notifyDataSetChanged()
            }
        }
    }

    private fun toggleAsked(i: Int) {
        askedOpen = if (askedOpen == i) -1 else i
        cueAdapter.notifyDataSetChanged()
    }

    /** 記號點開的框：只列問這句的，照時間排；最新的展開，舊的收成一行（點了再開） */
    private fun askedCard(i: Int, rows: JSONArray) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        isClickable = true // 點框裡不算點這句（不跳過去）
        setPadding(dp(14), dp(10), dp(14), dp(10))
        background = round(ROW_R, blend(tone("card"), col(R.color.fg), 0.04f))
        layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(if (wide) 72 else 16), 0, dp(16), dp(8)) } // 外螢幕窄就不縮，圖才夠大
        val last = rows.length() - 1
        for (k in 0..last) {
            val m = rows.getJSONObject(k)
            val id = m.optLong("id")
            val open = k == last || id in askedOld
            val head = text(m.optString("head"), 12f, col(R.color.muted)).apply {
                setPadding(0, if (k == 0) 0 else dp(10), 0, dp(4))
                if (k != last) {
                    minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL
                    compoundDrawablePadding = dp(4)
                    setCompoundDrawablesRelative(getDrawable(if (open) R.drawable.ic_chevron_down else R.drawable.ic_chevron_right)!!.mutate().apply { setBounds(0, 0, dp(14), dp(14)); setTint(col(R.color.muted)) }, null, null, null)
                    contentDescription = (if (open) "收起 " else "打開 ") + m.optString("when") + " 問的"
                    setOnClickListener { if (!askedOld.remove(id)) askedOld += id; cueAdapter.notifyDataSetChanged() }
                }
            }
            addView(head)
            if (!open) continue
            addView(text("你：" + m.optString("said"), 15f, col(R.color.fg)).apply { typeface = SEMI; setTextIsSelectable(true) })
            val a = str(m, "answer")
            if (a != null) addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; setPadding(0, dp(4), 0, 0); Rich(this@NookActivity) { words.pick(it, words.hers(ep?.let { e -> str(e, "video_id") })) }.fill(this, a) })
            else addView(text(if (m.optBoolean("replied")) "她有回，這版後端還沒給回答的內容；打開 Natasha 的對話看" else "她還沒回這句", 14f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, 0) })
            if (m.optBoolean("fig")) addView(natFigs.view(m))
            // 回答說「像剛剛講的」時要看前文：跳到對話裡那一刻
            val far = askedFar[id]
            addView(if (askedFar.containsKey(id) && far == null) text("Natasha 的對話裡找不到這則", 13f, col(R.color.muted)).apply { setPadding(0, dp(6), 0, 0) }
            else text("到對話裡看前後", 13f, col(R.color.muted)).apply {
                minHeight = dp(40); gravity = Gravity.CENTER_VERTICAL; compoundDrawablePadding = dp(6)
                setCompoundDrawablesRelative(getDrawable(R.drawable.ic_message_circle)!!.mutate().apply { setBounds(0, 0, dp(14), dp(14)); setTint(col(R.color.muted)) }, null, null, null)
                setOnClickListener { askedFar.remove(id); natGoto = id; natGotoLit = 0; goTab(4) }
            })
            if (far != null) addView(text("沒拿到那段對話（$far），再按一次", 13f, col(R.color.muted)))
        }
    }

    /** 整理重點：問的話由 nook-core 組，整份字幕當資料帶；人留在影片頁 */
    internal fun natNotesAsk(id: String, ask: String) { natFrom = 3; natSay(ask, null, id) }

    private fun natNotesEnd(body: String?) { natNotes?.let { natNotes = null; hot.notesDone(it, body) } }

    private fun natSpeak(say: JSONArray?) {
        if (say == null || !aloud) return
        if (!natVoiced && natSeq != chatMute && audio.plugged() != natPlugged) { chatMute = natSeq; natNote = EARS }
        natAdd(say) { if (natSeq != chatMute) { natVoiced = true; speaker.say(it, natScript.size) } }
        if (rec != null || natHearing) speaker.pause(true) // 他在說話：先排著，沒送成再念（[natFree]）
        natBarTick()
    }

    /** 念稿列接上 nook-jni 切好的句子：`[[句子, 原文從哪, 到哪, 語氣|null]]` */
    private fun natAdd(say: JSONArray, each: (String) -> Unit = {}) {
        for (i in 0 until say.length()) {
            val x = say.getJSONArray(i)
            val s = x.getString(0).takeIf { it.isNotBlank() } ?: continue
            natScript += s; natSpots += x.getInt(1) to x.getInt(2)
            natFeels = natFeels + if (x.isNull(3)) null else x.getString(3)
            each(s)
        }
    }

    private fun natUnscript() { natVoiced = false; natScript.clear(); natSpots.clear(); natFeels = listOf(); natMood = null; natStray = false; natReread = null; natAt = 0 }

    /** 她以前的一則從頭再念：念稿列換成那則的句子，上一句、下一句照常 */
    private fun natReplay(line: Int, body: String, moods: String) {
        if (natJob >= 0 || natAsking || natNotes != null) return
        val say = runCatching { JSONArray(NativeNook.natashaSentences(body, moods)) }.getOrNull() ?: return
        natUnscript()
        natAdd(say)
        natReread = line
        natSeek(0)
    }

    /** 選她的口音、語調（#1259，同電腦版）：她那頁最上面、影音講解的播放列都有。清單後端給，沒給就不出 */
    private fun voicePick() = dropdown("原本的聲音", listOf("" to ""), "") {}.apply {
        natPick = this
        setOnClickListener { voiceMenu(this) }
        voiceFill()
    }
    private var natPick: TextView? = null
    private var natFell: String? = null
    /** 試聽那句：念它時不把上一個回答標成正在念 */
    private var natSample: String? = null

    private fun voiceFill(j: JSONObject = JSONObject(NativeNook.natashaVoice(""))) {
        val fell = str(j, "fell")
        if (fell != natFell) { natFell = fell; if (fell != null) { natNote = fell; natFill() } }
        val v = natPick ?: return
        v.visibility = if (j.has("label")) View.VISIBLE else View.GONE
        v.text = j.optString("label"); v.contentDescription = "Natasha 的聲音：${j.optString("label")}"
    }

    /** [paced]：老師那邊只選得到快慢，選了叫它 */
    internal fun voiceMenu(at: View, paced: (() -> Unit)? = null) = android.widget.PopupMenu(this, at).run {
        val j = JSONObject(NativeNook.natashaVoice("")); val (accent, tone, speed) = listOf("accent", "tone", "speed").map(j::optString)
        val picks = ArrayList<String>()
        fun part(name: String, key: String, now: String, to: (String) -> String) {
            val a = j.optJSONArray(key)?.takeIf { it.length() > 1 } ?: return
            val g = menu.size() + 1
            val head = SpannableString(name).apply { setSpan(ForegroundColorSpan(col(R.color.muted)), 0, length, 0); setSpan(RelativeSizeSpan(.86f), 0, length, 0) }
            menu.add(g, -1 - g, 0, head).isEnabled = false
            for (i in 0 until a.length()) a.getJSONObject(i).let { menu.add(g, picks.size, 0, it.optString("label")).isChecked = it.optString("id") == now; picks += to(it.optString("id")) }
            menu.setGroupCheckable(g, true, true)
            menu.findItem(-1 - g).isCheckable = false
        }
        menu.setGroupDividerEnabled(true)
        if (paced == null) {
            part("口音（說英文時）", "accents", accent) { "$it/$tone/$speed" }
            part("語調", "tones", tone) { "$accent/$it/$speed" }
        }
        part(if (paced == null) "語速（老師也一樣）" else "語速（Natasha 也一樣）", "speeds", speed) { "$accent/$tone/$it" }
        setOnMenuItemClickListener { m ->
            val to = picks.getOrNull(m.itemId) ?: return@setOnMenuItemClickListener true
            if (paced == null) voiceTo(to)
            else if (JSONObject(NativeNook.natashaVoice(to)).optBoolean("new")) { Thread { NativeNook.natashaVoice("keep") }.start(); voiceFill(); paced() }
            true
        }
        show()
    }

    /** 正在念就用新的從這句重念，沒在念就念一句試聽；他正在講、在聽寫、在等她回時不出聲（會丟掉他講的），先記到帳號，下一句就聽得到 */
    private fun voiceTo(pick: String) {
        val j = JSONObject(NativeNook.natashaVoice(pick))
        voiceFill(j)
        if (!j.optBoolean("new")) return
        val sample = j.getString("sample")
        natSample = sample
        val his = rec != null || natHearing || chatting && (chatWait || talk?.talking == true)
        if (!his && speaker.speaking && speaker.words != sample) return natSeek(natAt)
        if (his || natJob >= 0 || natAsking || natNotes != null) return Thread { NativeNook.natashaVoice("keep") }.start()
        speaker.stop(); speaker.say(sample)
        natBarTick()
    }

    /** 從第 i 句重新念到最後（上一句、下一句、重聽、點一句） */
    private fun natSeek(i: Int) {
        if (i !in natScript.indices) return
        if (natStay) { natStay = false; speaker.pause(false) } // 「等一下」之後點某一句＝要聽了（審查 9575eec）
        speaker.stop()
        for (k in i until natScript.size) speaker.say(natScript[k], k + 1)
        natAt = i; natAway = false
        natBarTick()
    }

    /** 播放鍵：還在念就暫停／繼續，念完了從頭再念 */
    private fun natPause() {
        if (natStay) { natStay = false; speaker.pause(false); return natBarFill() } // 「等一下」之後按繼續＝不等了
        if (!speaker.speaking) return natSeek(0)
        speaker.pause(!speaker.paused)
        natBarFill()
    }

    /** 念的時候每 0.2 秒看念到哪句，變了重畫控制列；念完、頁面拿掉就停 */
    private fun natBarTick() {
        ui.removeCallbacks(natBarLoop)
        natBarFill()
        if (natBar != null && speaker.speaking) ui.postDelayed(natBarLoop, 200)
    }
    private val natBarLoop = Runnable { natBarTick() }

    private fun natBarFill() {
        val c = natBar ?: return
        voiceFill()
        val speaking = speaker.speaking
        if (natStray && !speaking) natUnscript()
        if (speaker.now > 0) natAt = speaker.now - 1
        natMark()
        val n = natScript.size
        val at = natAt.coerceIn(0, maxOf(0, n - 1))
        val paused = speaking && speaker.paused
        val prep = speaker.prep
        val state = listOf(n, at, paused, speaking, natScript.firstOrNull() ?: "", aloud, prep)
        if (state == natBarDrawn) return
        natBarDrawn = state
        c.visibility = if (n == 0 || !aloud) View.GONE else View.VISIBLE
        sayBar(c, natScript, at, speaking, paused, ::natSeek, ::natPause, slim = !natStray, tight = natTight, prep = prep) { teacher.stay(); speaker.stop(); natBarTick() }
    }

    /** 還輪到她、或他正在跟她說：在想、在念（含暫停）、在錄、在聽寫、他說了「等一下」 */
    internal val herTurn get() = natAsking || natJob >= 0 || natHearing || rec != null || natStay || natSpeaker.isInitialized() && speaker.speaking
    /** 她的回答整段念完了（沒念的、念到一半停掉的不算） */
    internal val herTold get() = natVoiced && natScript.isNotEmpty() && natSeq != chatMute && !herTurn
    /** Nook 沒有別的聲音、他也沒在跟她說話：課可以接著講 */
    internal val hushed get() = !nookLoud() && rec == null && !natHearing && !(natChatting && (talk?.talking == true || chatHeld || chatWait))

    /** 念稿控制列（像桌面 SayBar，Natasha 和舉手的回答共用）：上一句淡、這句粗加左邊線、下一句淡，點一句跳過去；下面上一句、暫停、下一句、x/n、重聽、不念了。
     *  slim：只要一排鈕（對話就在上面，念到的那句已經標著，不再寫一次）；tight：旁邊站著人物、位子窄，不放「重聽這句」（點粗的那句就是重聽）；prep：這句的聲音等了幾秒還沒來 */
    internal fun sayBar(c: LinearLayout, script: List<String>, at: Int, speaking: Boolean, paused: Boolean, seek: (Int) -> Unit, pause: () -> Unit, slim: Boolean = false, tight: Boolean = false, prep: Int = 0, stop: () -> Unit) {
        c.removeAllViews()
        if (c.visibility == View.GONE || script.isEmpty()) return
        val n = script.size
        fun line(k: Int, cur: Boolean) = text(script[k], if (cur) 15f else 13f, col(if (cur) R.color.fg else R.color.muted), cur).apply {
            contentDescription = "第 ${k + 1} 句：${script[k]}"
            setOnClickListener { seek(k) }
            setPadding(dp(if (cur) 10 else 0), dp(3), 0, dp(3))
            if (cur) background = android.graphics.drawable.LayerDrawable(arrayOf(round(1, col(R.color.accent)))).apply { setLayerWidth(0, dp(2)); setLayerGravity(0, Gravity.START or Gravity.FILL_VERTICAL) }
        }
        if (!slim) {
            if (at > 0) c.addView(line(at - 1, false))
            c.addView(line(at, true))
            if (at + 1 < n) c.addView(line(at + 1, false))
        }
        fun b(res: Int, label: String, ok: Boolean = true, go: () -> Unit) = iconButton(res, label, col(R.color.fg), 20) { go() }.apply { isEnabled = ok; if (!ok) alpha = .4f }
        val (play, tip) = when {
            !speaking -> R.drawable.ic_play_fill to "從頭再念"
            paused -> R.drawable.ic_play_fill to "繼續念"
            else -> R.drawable.ic_pause_fill to "暫停"
        }
        c.addView(LinearLayout(this).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(b(R.drawable.ic_chevron_left, "上一句", at > 0) { seek(at - 1) }, LinearLayout.LayoutParams(dp(40), dp(44)))
            addView(iconButton(play, tip, tone("on_accent"), 20) { pause() }.apply { background = ripple(20, round(20, col(R.color.accent))) }, LinearLayout.LayoutParams(dp(40), dp(40)))
            addView(b(R.drawable.ic_chevron_right, "下一句", at + 1 < n) { seek(at + 1) }, LinearLayout.LayoutParams(dp(40), dp(44)))
            addView(text(if (prep > 0) "聲音準備中…（$prep 秒）" else "${at + 1}/$n", 13f, col(R.color.muted)).apply {
                gravity = Gravity.END; contentDescription = if (prep > 0) "聲音準備中" else "第 ${at + 1} 句，共 $n 句"
                // 對話欄窄、句子多（20/20）時縮字，不折行
                maxLines = 1; setAutoSizeTextTypeUniformWithConfiguration(9, 13, 1, android.util.TypedValue.COMPLEX_UNIT_SP)
            },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(4) })
            if (!tight) addView(b(R.drawable.ic_rotate_ccw, "重聽這句") { seek(at) }, LinearLayout.LayoutParams(dp(40), dp(44)))
            addView(b(R.drawable.ic_x, "不念了", speaking) { stop() }, LinearLayout.LayoutParams(dp(40), dp(44)))
        })
    }

    /** 要停下來了：念到一半（關了念稿是字寫到一半）的那輪，記下他聽到（看到）哪 */
    private fun natHearTo() {
        val writing = natPartial.isNotEmpty()
        if (natTold < 0 || natNotes != null || natStray || natReread != null || natJob == natTold && !writing) return
        val on = speaker.speaking && speaker.words != natSample
        if (!writing && !on) return
        val text = if (writing) natPartial else natLastHers()?.let { natLines?.optJSONObject(it) }?.optString("body") ?: return
        val end = when {
            !aloud || natSeq == chatMute -> natShown
            !natVoiced -> 0
            on && speaker.now == 0 -> natSpots.getOrNull(natAt)?.first ?: 0 // 這句還在準備聲音
            else -> natSpots.getOrNull(if (on) speaker.now - 1 else natAt)?.second ?: 0
        }
        natHeard = JSONObject().put("job", natTold).put("text", text).put("end", end)
    }

    /** 換他說：她念到、寫到一半就停。還沒開口的（在送、在想）先不動，他真的又說了一句才一起回（[natPut]，#1474） */
    private fun natYield() {
        if (natNotes != null || natPartial.isNotEmpty() || natJob < 0 && !natAsking) return natHush()
        speaker.stop()
        natUnscript(); natAway = false; natBarTick()
    }

    /** 他沒說成（取消、聽不出字）：排著的接著念 */
    private fun natFree() { if (rec == null && !natHearing && !natStay && !(natChatting && (chatHeld || chatWait || talk?.talking == true))) speaker.pause(false) }

    /** 叫她停：停念稿，她還在想、在寫就叫後端停，寫到一半的留在對話串 */
    private fun natHush() {
        natHearTo()
        speaker.stop()
        natUnscript(); natAway = false; natBarTick()
        val job = natJob
        if (job >= 0) natHalf("（被你打斷）")
        natJob = -1; natBlank(); natAsking = false; natUnsent = null; natSeq++
        natNotesEnd(null)
        talkNet.execute { NativeNook.natashaInterrupt(job)?.let { Log.w(TAG, "插話沒送到：$it") } }
    }

    /** 登出：停念稿、丟掉錄到一半的、清掉對話 */
    private fun natReset() {
        chatEnd(null); chatEnded = false
        speaker.stop(); natNotes = null
        natUnscript(); natAway = false
        rec?.let { r -> rec = null; load.execute { r.stop(true) } } // 不排在 talkNet：前一句卡在網路時麥克風會晚關
        natTold = -1; natHeard = null; natLate = null
        natLines = null; natOlder = 0; natTopic = null; natLabel = "一般"; natNote = null; natUnsent = null; natBlank()
        natPrefs.edit().remove("talk").apply() // 0.1.1348 以前記的那一串名字
        natJob = -1; natAsking = false; natHearing = false; natMood = null
        // 模型授權不可再散佈：登出就刪。排在畫圖執行緒，下載到一半的存完才刪（跟 avatarModel 同一條）；背景在抓新外型的由 avatarForget 先停掉
        avFailed = 0L
        drawer.execute { avClose(); NativeNook.avatarForget(File(noBackupFilesDir, "natasha").path) }
        natSeq++; natEpoch++; natLoad = 0; natSheet = false; natSide = false; natDock = false; natMoved = false; natCue = -1; cueTalk = null; cueChat = null; natBox?.setText("")
        pictures.reset(); boards.reset(); natFigs.forget(); natFigs.close()
    }

    private fun talkLabel() = when {
        rec?.free == true -> "講完自動送出"
        rec != null && recCancel -> "放開取消"
        rec != null -> "放開送出"
        natHearing -> "聽寫中 · 取消"
        else -> "說話"
    }

    /** 能不能錄音；第一次按才要權限，這次先不錄 */
    internal fun micReady(): Boolean {
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) return true
        micAsked = true
        requestPermissions(arrayOf(Manifest.permission.RECORD_AUDIO), 31)
        return false
    }

    /** 說話鍵的手勢（Natasha、上課舉手共用）：按住的放開叫 up（true 是被系統打斷），slide 給現在是不是滑到上面（要取消）；
     *  只點一下（不到 0.35 秒）叫 tap。朗讀操作的點兩下也是點一下 */
    @SuppressLint("ClickableViewAccessibility") // 放開時有叫 performClick
    internal fun onHold(v: View, down: () -> Unit, slide: (Boolean) -> Unit, tap: () -> Unit, up: (Boolean) -> Unit) {
        var finger = false
        v.setOnClickListener { if (!finger) { down(); tap() } }
        v.setOnTouchListener { b, e ->
            when (e.actionMasked) {
                MotionEvent.ACTION_DOWN -> { finger = true; down() }
                MotionEvent.ACTION_MOVE -> slide(e.y < -dp(48))
                MotionEvent.ACTION_UP -> { if (e.eventTime - e.downTime < 350 && e.y >= -dp(48)) tap() else up(false); b.performClick(); finger = false }
                MotionEvent.ACTION_CANCEL -> { finger = false; up(true) }
            }
            true
        }
    }

    /** 實體鍵盤：上課時的空白鍵、←→、R、M（同電腦版）；正在打字時照常打 */
    override fun dispatchKeyEvent(e: KeyEvent): Boolean =
        (tab == 6 && currentFocus !is EditText && classroom.lesson.key(e)) || super.dispatchKeyEvent(e)

    /** 按下說話鍵：她在念、在寫就插話；第一次按才要麥克風權限（設計稿 §6） */
    private fun talkDown() {
        if (natChatting) return
        if (natHearing) { natHears++; natHearing = false; natFree(); return natFill() }
        if (rec?.free == true) return talkUp(false) // 再按一下：不等安靜，現在就送
        if (!signedIn || rec != null) return
        if (!micReady()) { natNote = MIC_ASK; natFill(); return }
        micBusy() // 自己的麥克風一開就看不出別人了，先記下來
        chatEnded = false
        natOpen()
        natYield()
        talkTo(false)
        natNote = null; recCancel = false
        rec = recorder(audio) { r, why -> ui.post {
            if (rec === r) { talkUp(why != null); if (why != null) { natNote = why; natFill() } }
        } }
        natFill()
    }

    /** 只點一下：放開也接著聽，講完自己送 */
    private fun talkTap() { rec?.letGo(); natFill() }

    /** 收起她、切走：看不到說話鍵了，麥克風不能還開著，錄到的不送；一直聊的暫停（換頁由 render 看） */
    private fun talkDrop() { if (rec != null) talkUp(true); chatTick() }

    // ---- 一直聊：安靜也一直聽。看不到這一列（切走、鎖屏、收起她）、影片或老師在出聲就暫停，麥克風真的關掉，回來自己接著聽；
    // 按結束、登出、來電、別的 App 出聲、耳機拔掉、半小時沒講話、滿 2 小時、暫停滿 5 分鐘才結束 ----

    /** 要跟誰說話了（true 是老師）：跟另一位聊的結束、錄到一半和在聽寫的不要、在念的停、還沒開口的不念。
     *  一次只有一支麥克風，對這位講的話不會送到那位 */
    internal fun talkTo(who: Boolean) {
        if (chatting && withTeacher != who) chatEnd(null)
        if (!who) { teacher.micDrop(); teacher.hearDrop(); if (tab == 6) teacher.giveWay(); return }
        if (rec != null) talkUp(true)
        if (natHearing) { natHears++; natHearing = false }
        if (natSpeaker.isInitialized() && speaker.speaking || natAsking || natJob >= 0) { chatMute = natSeq; speaker.stop(); natBarTick() }
        hushWiki()
    }

    /** 換課、下課、登出：跟老師聊的結束 */
    internal fun teacherOff(why: String?) { if (teacherChatting) chatEnd(why) }

    /** Nook 自己在出聲（影音、熱門、Wiki 朗讀、她、老師） */
    private fun nookLoud() = ctl?.isPlaying == true || hot.loud || teacher.loud || natSpeaker.isInitialized() && speaker.speaking && !speaker.paused || wikiSpeaker?.let { it.speaking && !it.paused } == true

    /** 他自己按開 Natasha（who 是 false）或走進教室、點輸入框：打開就開始聽（#1260）。只寫在他按的那一下，
     *  還原畫面、轉向、連結、只是看舊對話或搬位置的不走這裡。別的 App 在放音樂先看：go 剛停掉的是 Nook 自己的聲音，系統要一下子才算停 */
    internal fun opening(who: Boolean, go: () -> Unit = {}) {
        val music = audio.isMusicActive && !nookLoud()
        go()
        chatWhyNot = null
        chatStart(who, "open", music)
        chatWhyNot?.let { chatWhyNot = null; noteTo(who, it) }
    }

    /** 輸入框：他點一下就算打開她。用放開的那一下，程式自己給焦點的不算；朗讀操作走 click */
    @SuppressLint("ClickableViewAccessibility") // 照樣交給輸入框自己處理
    internal fun tapOpens(box: EditText, who: Boolean) {
        box.setOnTouchListener { v, e -> if (e.actionMasked == MotionEvent.ACTION_UP && e.x >= 0 && e.y >= 0 && e.x <= v.width && e.y <= v.height) v.post { opening(who) }; false }
        box.setOnClickListener { opening(who) }
    }

    /** 別的 App 正在用麥克風（開會、通話）。清單裡看不出是誰的，所以自己開著、剛關的那一下照自己開之前看到的 */
    internal fun micBusy(): Boolean {
        if (chatting && talk != null) return false
        if (rec == null && !teacher.taping && SystemClock.uptimeMillis() - micShut >= 1500)
            micOthers = audio.mode == AudioManager.MODE_IN_CALL || audio.mode == AudioManager.MODE_IN_COMMUNICATION || audio.activeRecordingConfigurations.isNotEmpty()
        return micOthers
    }
    private var micOthers = false

    private fun noteTo(who: Boolean, s: String) { if (who) teacher.tell(s) else { natNote = s; natFill() } }

    /** 開始一直聊；回有沒有在聊。who：true 是跟老師聊（同一套，在講的課照樣講，他開口才停）。
     *  by：他做了什麼（"talk" 按一直聊；"say" 說話；"button" 講解這類；"type" 打字；"open" 打開她），能不能開由核心說（電腦版同一個），沒開的原因放 [chatWhyNot] */
    internal fun chatStart(who: Boolean, by: String, music: Boolean = false): Boolean {
        val open = by == "open"
        if (by != "type" && !open) chatEnded = false
        // 跟她聊到一半暫停著（換了頁）：往下走，打開她就在現在這段接著聽
        if (open && (chatting && withTeacher == who && (who || talk != null) || rec != null || natHearing || teacher.taping)) return false
        val say = NativeNook.talkStart(by, !signedIn || who && !teacher.canAsk, chatEnded, look.getBoolean("voice"), micBusy(), music || othersLoud(who), chatting && withTeacher != who)
        if (say != "yes") { chatWhyNot = say.ifEmpty { null }; return false }
        // 暫停時換了麥克風或耳機：這次又按了，就用現在這副重新開始
        if (chatting && withTeacher == who && talk == null && audio.plugged() != chatPlugged) chatEnd(null)
        if (chatting && withTeacher == who) { if (open && natTopic != chatTopic) { chatMove(); chatShow() }; return true }
        if (checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) {
            if (!open && !(by == "type" && micAsked)) chatWhyNot = MIC_FIRST
            return false
        }
        // 只是打開：她在念、在寫的都不停
        if (!open) {
            if (who) teacher.micDrop() else { talkDrop(); natOpen(); natYield() } // 她在念的先停
            talkTo(who)
            hushWiki()
            if (by != "type") natBlur()
        }
        if (!NativeNook.chatOpen()) return false
        chatting = true; withTeacher = who
        chatSince = SystemClock.uptimeMillis(); chatPausedAt = 0; chatBackAt = 0; chatLoudAt = 0; chatLostAt = 0; chatCalled = false; chatWhy = ""
        chatPlugged = audio.plugged()
        if (Build.VERSION.SDK_INT >= 31) chatCalls?.let { audio.addOnModeChangedListener(mainExecutor, it) }
        if (who) teacher.tell(null) else natNote = null
        chatOpen()
        if (who) teacher.chatOn()
        // 打開時她正在念：這句從頭再念，改走通話那條路，麥克風才消得掉她的聲音（同老師）
        else if (open && speaker.speaking && !speaker.paused && speaker.words != natSample) natSeek(natAt)
        natFill(); chatTick()
        return true
    }

    /** 他又自己按說話了：按過「結束」的不算了 */
    internal fun chatAgainOk() { chatEnded = false }
    /** 「一直聊」那顆 */
    internal fun chatKey(who: Boolean) = chatAsk(who, "talk") {}

    /** 那位在做什麼（麥克風那條執行緒問）：2 在念、1 在想、0 都沒有 */
    private fun chatHers() = if (withTeacher) teacher.hers() else if (speaker.speaking && !speaker.paused) 2 else if (natAsking || natJob >= 0) 1 else 0

    /** 開麥克風（按下去、暫停回來） */
    private fun chatOpen() {
        chatSpeaker.kept = true
        talk = Talk(this, audio, ChatLine, ::note, ::chatHers) { c, what, n ->
            ui.post { if (talk === c) chatOn(c, what, n) }
        }
    }

    /** 關麥克風：錄到一半的、還在聽寫的都不要。她先停，關了通話模式聲音才不會換到別的地方出來 */
    private fun chatClose() {
        chatSpeaker.kept = false
        val c = talk ?: return
        talk = null; micShut = SystemClock.uptimeMillis()
        c.close()
    }

    private fun chatPause() {
        chatSpeaker.pause(true)
        chatClose()
        chatPausedAt = SystemClock.uptimeMillis(); chatTopic = natTopic
        natFill(); natBarTick()
    }

    /** 回來了：接著聽，她從停的地方接著念（他說過「等一下」的照樣停著） */
    private fun chatAgain() {
        if (audio.plugged() != chatPlugged) return chatEnd("麥克風、耳機或喇叭換了，先結束了，要接著聊再按一次")
        // 剛才停的是 Nook 自己的影片就不用問；別的 App 在播就不搶
        if (chatLoudAt < chatPausedAt - 1000 && audio.isMusicActive) return chatEnd("別的 App 在播聲音，先結束聊天了")
        // 暫停時他去開會了：不自己把麥克風打開
        if (micBusy()) return chatEnd("別的 App 正在用麥克風，先結束聊天了。要聊就自己按開")
        chatBackAt = SystemClock.uptimeMillis()
        chatOpen()
        chatUnhold()
        root.performHapticFeedback(android.view.HapticFeedbackConstants.CONFIRM)
        natFill(); natBarTick()
    }

    /** 影音、另一位、Wiki 朗讀在出聲 */
    private fun othersLoud(who: Boolean = withTeacher) = ctl?.isPlaying == true || hot.loud || (if (who) natSpeaker.isInitialized() && speaker.speaking && !speaker.paused else teacher.loud) || wikiSpeaker?.let { it.speaking && !it.paused } == true

    /** 「在聽」那一列看得到、Nook 在最前面、沒有別的聲音（停滿 2 秒才算，換段、緩衝時不會一開一關）、還是同一串 */
    private fun chatHere() = shown && top && (if (withTeacher) teacherBar.takeIf { !natSheet } else natChatBar)?.let { it.isAttachedToWindow && it.isShown } == true && chatLostAt == 0L &&
        (chatLoudAt == 0L || SystemClock.uptimeMillis() - chatLoudAt >= 2000) && (talk != null || withTeacher || natTopic == chatTopic)
    /** 他在說、在聽寫、麥克風暫停：老師先不出聲、不往下講 */
    internal val teacherHeld get() = teacherChatting && (talk?.talking != false || chatHeld || chatWait)

    /** 結束；why 是為什麼（按「結束」的不用說）。她念到一半的停下來，還在寫的字照樣寫完 */
    private fun chatEnd(why: String?) {
        if (!chatting) return
        chatting = false
        NativeNook.chatOver()
        // 念到一半才算叫她別念了；他自己按的，還沒開口的照樣念（#1253）。拔耳機、別的 App 出聲這些不念
        // 都先停：關了通話模式，剩下的會換到別的地方出聲
        val still = talk == null
        if (withTeacher) teacher.chatStop(why != null) else { if (speaker.speaking || why != null) chatMute = natSeq; speaker.stop() }
        chatClose()
        if (withTeacher) teacher.chatOver(why != null || still)
        if (Build.VERSION.SDK_INT >= 31) chatCalls?.let(audio::removeOnModeChangedListener)
        window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        if (!withTeacher) natStay = false
        if (why != null) chatNote(why)
        chatShow(); natFill(); natBarTick()
    }

    private fun chatNote(s: String) = noteTo(withTeacher, s)

    private fun chatOn(c: Talk, what: Int, n: Int) {
        val a = NativeNook.chatOn(what, n, withTeacher && teacher.writing)?.let(::JSONObject)
        when (a?.optString("k") ?: what) {
            // 他開口了：在念的馬上停，還沒念的先不念；是不是在問她，聽寫回來才知道（chatGot）
            "hold" -> chatSpeaker.pause(true)
            "cut" -> { chatSpeaker.pause(true); chatCut = SystemClock.uptimeMillis() }
            "listen" -> {
                val page = teacher.page
                val hers = if (withTeacher) teacher.justSaid() else natScript.subList(maxOf(0, natAt - 1).coerceAtMost(natScript.size), minOf(natScript.size, natAt + 1)).joinToString("")
                val here = if (withTeacher) null else natHere()
                val ink = boards.freeze(if (withTeacher) teacher.padKey else "") // 講完那一刻的板子
                listens.execute {
                    NativeNook.chatSay(c.id, n, hers, here)
                    ui.post { if (talk === c) chatGot(c, n, withTeacher && teacher.page != page, ink) }
                }
            }
            "none" -> Unit
            "end" -> chatEnd(a?.optString("text"))
            // 是 Nook 自己的影片要播就只是暫停：等一下看是不是（chatTick）
            Talk.OTHER -> { chatLostAt = SystemClock.uptimeMillis(); chatTick() }
            Talk.LOST -> chatEnd(CHAT_LOST)
            else -> chatEnd("麥克風停了，再按一次")
        }
        chatShow()
    }

    /** 停著的從那裡接著念；他說過「等一下」的照樣停著 */
    private fun chatUnhold() { if (!(if (withTeacher) teacher.wait else natStay)) chatSpeaker.pause(false) }
    /** 他只說了「等一下」（說的、打的都算）：念到一半的停在那裡，還在寫的寫完先不念；這句不送、不留、她不回。
     *  他下一句（說或打字）走 [natSay]，先停她再接 */
    private fun natWait() { NativeNook.chatNext(); natStay = true; if (natSpeaker.isInitialized()) speaker.pause(true); natFill() }

    /** 聽寫回來了，核心說做什麼就做什麼。moved：問老師的是上一張，聽寫回來前翻走了，不送 */
    private fun chatGot(c: Talk, n: Int, moved: Boolean, ink: Long) {
        val acts = JSONArray(NativeNook.chatGot(c.id, n, moved, if (withTeacher) teacher.wait else natStay, c.talking))
        for (i in 0 until acts.length()) {
            val a = acts.getJSONObject(i)
            when (a.getString("k")) {
                "login" -> return signOut("登入過期了，請重新登入")
                "end" -> return chatEnd(a.getString("text"))
                "note" -> chatNote(a.getString("text"))
                "moved" -> chatNote(MOVED)
                "hold" -> if (withTeacher) teacher.holdOn() else natWait()
                // 不是在問她（一聲咳嗽、聽不出字、聽到的是她自己）：從停的地方接著念
                "go" -> chatUnhold()
                "say" -> chatTell(a.getString("text"), a.getBoolean("held"), ink)
            }
        }
    }

    /** 用講的就是一句話，跟打字一樣；會改資料的照舊要在畫面上按。held：他又在講下一句了，她先不出聲 */
    private fun chatTell(said: String, held: Boolean, ink: Long) {
        if (withTeacher) {
            if (!teacher.say(said, true, board = ink)) teacher.unsaid(said)
            return
        }
        if (!natTell(said, board = ink)) { natBox?.append(said); if (!held && !chatWait) chatUnhold() }
        if (held) speaker.pause(true)
    }

    private val chatLoop = Runnable { chatTick() }
    /** 聊天列的字和跟著聲音大小動的點 */
    private fun chatTick() {
        ui.removeCallbacks(chatLoop)
        if (!chatting) return
        val now = SystemClock.uptimeMillis()
        // 剛開始時才叫別的聲音停，要一下子才真的停
        if (now - chatSince > 2000 && othersLoud()) { chatLoudAt = now; chatLostAt = 0 }
        if (talk == null && chatPausedAt != 0L && now - chatPausedAt > 1000 && audio.mode != AudioManager.MODE_NORMAL) chatCalled = true
        if (chatCalled || chatLostAt != 0L && now - chatLostAt > 1500) return chatEnd(CHAT_LOST)
        NativeNook.chatTick(chatHere())?.let {
            val j = JSONObject(it)
            chatSaid = j.optString("say")
            when (j.optString("do")) {
                "pause" -> chatPause()
                "resume" -> chatAgain()
                // 原因寫在輸入那一列上面（ChatBar），一直看得到；對話裡不再寫一次
                "deaf" -> chatWhy = chatSaid
                "firm" -> chatNote(chatSaid)
                else -> chatEnd(chatSaid)
            }
            if (!chatting) return
        }
        // 用講的不會碰螢幕，暗掉就斷了；安靜一陣子就照手機自己的設定
        if (NativeNook.chatBright()) window.addFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON) else window.clearFlags(WindowManager.LayoutParams.FLAG_KEEP_SCREEN_ON)
        chatShow()
        if (shown) ui.postDelayed(chatLoop, 100) // 在背景不用看：回來時 onResume 再看，過了多久照牆上的鐘
    }
    private fun chatShow() { natChatBar?.show(); teacherBar?.show() }

    /** 輸入那一列。聊的時候左邊多聲波、輸入框照樣能打字（沒字時寫輪到誰）、最右邊「結束」一直在；說話鍵和一直聊那顆收起來。
     *  暫停、沒聲音、聽不到他，或打了字蓋住提示時，上面多一行寫整句。只切看不看得到、不重建：打到一半的字和焦點都留著 */
    internal inner class ChatBar(private val who: Boolean, private val box: EditText, private val hint: String, private val talkKey: View, private val go: View, plus: View?, hand: View) : LinearLayout(this) {
        private val word = text("", 13f, col(R.color.muted)).apply { setPadding(dp(18), dp(8), dp(18), 0) }
        private val waves = Waves(who).apply { accessibilityLiveRegion = View.ACCESSIBILITY_LIVE_REGION_POLITE }
        private val more = button("", false) { chatMine() }
        private val end = button("結束", true) { chatEnded = true; chatEnd(null) }
        init {
            if (who) teacherBar = this else natChatBar = this
            orientation = VERTICAL
            addView(word)
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(4), 0, dp(4), 0)
                listOfNotNull(plus, hand).forEach { addView(it, LayoutParams(dp(44), dp(48))) }
                addView(waves, LayoutParams(dp(44), dp(28)).apply { marginEnd = dp(10) })
                addView(box, LayoutParams(0, dp(52), 1f))
                addView(talkKey)
                addView(more)
                addView(go, LayoutParams(dp(44), dp(44)))
                addView(end, LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { marginStart = dp(4) })
            })
            show()
        }

        fun show() {
            val on = chatting && withTeacher == who
            waves.see(on); end.see(on); talkKey.see(!on)
            if (!on) { word.see(false); more.see(false); go.see(true); return tip(hint) }
            val c = talk
            val now = SystemClock.uptimeMillis()
            val she = if (who) "老師" else "她"
            val hers = chatHers()
            val other = !who && c == null && natTopic != chatTopic
            val held = if (who) teacher.wait else natStay
            val s = when {
                other -> "暫停了，這是另一段對話"
                c == null || chatLostAt != 0L -> if (chatLoudAt != 0L && now - chatLoudAt < 2000) "有別的聲音在播，停了再聽" else chatSaid
                c.dead -> "麥克風沒有聲音"
                c.talking -> "在聽你說"
                chatWait -> "在聽寫"
                // 聽到「等一下」不回話：不寫出來就像沒聽到他（#1552）
                held -> "聽到了，停著等你。說「繼續」就接著"
                hers == 2 -> if (c.barge && chatFirm) "多講幾個字就能插話" else if (c.barge && c.unsure) "開口沒停就按「換我說」" else if (c.barge) "開口就能插話" else "${she}講完再聽你說"
                hers == 1 -> thinkingWord(who, natTyped.isNotEmpty(), natDoing)
                chatBackAt != 0L && now - chatBackAt < 3000 -> "接著聽了"
                teacher.resting -> "換你說，沒有要問就接著講課"
                else -> "換你說"
            }
            // 為什麼要等講完：寫在上面一行，寫在輸入框裡會被切掉。她那欄整次聊天都在，念稿暫停時上面的按鈕才不會跳
            val deaf = c?.barge == false && chatWhy.isNotEmpty() && if (who) hers == 2 else !other && box.text.isEmpty()
            val send = go.contentDescription == "送出"
            val dead = c?.dead == true
            word.set(if (dead) if (c!!.off) "手機現在不讓這裡收音：看看是不是按了靜音、關了麥克風，或別的 App 在用" else "麥克風沒有聲音進來：看看耳機，或換一支麥克風" else if (deaf) chatWhy else s)
            word.see(c == null || dead || deaf || chatLostAt != 0L || teacher.resting || held || box.text.isNotEmpty())
            tip(if (c == null) "暫停中，可以打字" else if (held && !c.talking && !chatWait && !dead) "停著等你" else if (teacher.resting) "換你說" else if (deaf && who) "可以先打字" else s)
            if (waves.contentDescription != s) waves.contentDescription = s
            val told = if (other) "在這段接著聽" else if (hers == 2 && c != null && (!c.barge || c.dead || c.unsure)) "換我說" else ""
            more.set(told)
            more.see(told.isNotEmpty() && (other || !send)); go.see(send)
        }

        /** 變了才設：設一次就重排一次 */
        private fun tip(s: String) { if (box.hint?.toString() != s) box.hint = s }
        private fun View.see(on: Boolean) { val v = if (on) View.VISIBLE else View.GONE; if (visibility != v) visibility = v }
    }

    /** 「換我說」：那位停下來、馬上聽；換了一段對話的是「在這段接著聽」 */
    private fun chatMine() {
        NativeNook.chatSaid()
        NativeNook.chatNext()
        when {
            withTeacher -> { chatCut = SystemClock.uptimeMillis(); teacher.cutIn() }
            talk != null -> { chatCut = SystemClock.uptimeMillis(); natYield() }
            else -> chatMove()
        }
    }

    /** 一直聊換到現在這段對話，下一次 [chatTick] 就接著聽。停著的是原本那串念到一半的：換了一段就不接著念 */
    private fun chatMove() {
        if (speaker.paused) { speaker.stop(); chatMute = natSeq }
        chatTopic = natTopic
    }
    private fun TextView.set(s: String) { if (text.toString() != s) text = s }

    /** 她在聽、想、講還是被插話：人物和聲波照同一個 */
    private fun natState() = chatState(false, rec != null, chatHers0(), false)
    private fun chatHers0() = if (speaker.speaking && !speaker.paused) 2 else if (natAsking || natJob >= 0) 1 else 0
    /** who 那位（true 是老師）的樣子；rec：按著說話，hers：在念、在想，hearing：在聽寫 */
    internal fun chatState(who: Boolean, rec: Boolean, hers: Int, hearing: Boolean): String {
        val on = chatting && withTeacher == who
        val c = talk.takeIf { on }
        return when {
            c != null && SystemClock.uptimeMillis() - chatCut < 500 -> "interrupted"
            rec || c?.talking == true -> "listening"
            hers == 2 -> "speaking"
            hers == 1 || hearing || on && chatWait -> "thinking"
            c != null && !c.dead -> "listening"
            else -> "idle"
        }
    }
    /** 正在出聲的多大聲：她在念是她的（1.4 同核心的 voices::MOUTH），其他是麥克風 */
    private fun natLoud() = if (speaker.speaking && !speaker.paused) speaker.level * 1.4f else rec?.level ?: talk?.level ?: 0f

    /** 聊天列左邊的聲波：每條多高由核心算（同電腦版） */
    private inner class Waves(private val who: Boolean) : View(this) {
        private val bars = FloatArray(21)
        private val ink = Paint(Paint.ANTI_ALIAS_FLAG)
        override fun onDraw(c: Canvas) {
            if (!chatting || withTeacher != who) return
            val hers = chatHers()
            val now = chatState(who, false, hers, false)
            NativeNook.voiceBars(now, if (hers == 2) chatSpeaker.level else talk?.level ?: 0f, bars)
            ink.color = col(if (now == "listening" || now == "speaking") R.color.accent else R.color.muted)
            val step = width / bars.size.toFloat()
            val w = step * .6f
            for ((i, b) in bars.withIndex()) {
                val x = i * step + (step - w) / 2; val h = maxOf(w, b * height)
                c.drawRoundRect(x, (height - h) / 2, x + w, (height + h) / 2, w / 2, w / 2, ink)
            }
            postInvalidateDelayed(33)
        }
    }
    /** 右邊那顆：有字、有圖是送出，空的是一直聊 */
    private fun natGoIcon() { natGoing?.let { goIcon(it, natBox?.text?.isNotBlank() == true || pictures.any || pictures.fitting > 0 || boards.fresh("")) } }
    /** 板子有沒有東西可以送變了：輸入列右邊那顆跟著換 */
    internal fun padInk(k: String) { if (k.isEmpty()) natGoIcon() else teacher.goIcon() }
    internal fun goIcon(v: android.widget.ImageView, send: Boolean) { v.setImageResource(if (send) R.drawable.ic_arrow_up else R.drawable.ic_audio_lines); v.contentDescription = if (send) "送出" else "一直聊"; chatShow() }

    /** 放開：送去聽寫，聽到的字直接說給她（cancel：往上滑或被系統打斷，丟掉） */
    private fun talkUp(cancel: Boolean) {
        val r = rec ?: return
        rec = null
        drawLate()
        val ink = if (cancel) 0 else boards.freeze("") // 講完那一刻的板子
        if (!cancel) natHearing = true
        natFill()
        val seq = natSeq
        val h = ++natHears
        val here = natHere()
        load.execute { // 不排在 talkNet：前面的卡住時照樣聽得到
            val pcm = r.stop(cancel); micShut = SystemClock.uptimeMillis()
            val j = pcm?.let { JSONObject(NativeNook.natashaListen(it, here)) }
            ui.post {
                if (isDestroyed || h != natHears) return@post
                // 先放開：錄失敗、等的時候打了字或點了人物（natSeq 變了）也不能一直卡在聽寫中
                natHearing = false
                if (j == null || natSeq != seq) { natFree(); natFill(); return@post }
                if (natErr(j, "")) return@post natFree()
                val said = j.optString("text")
                if (!natTell(said, "say", ink)) { natBox?.append(said); natFree() } // 圖還在縮、沒送：說的字留在輸入框
            }
        }
    }

    /** 淺色的卡片比頁面深一點：有的主題 card 是全白，跟頁面同色就看不出是一塊 */
    internal fun tone(k: String) = look.getJSONObject("c").getInt(if (k == "card" && !look.getBoolean("dark")) "panel" else k) or (0xFF shl 24)
    private fun blend(a: Int, b: Int, k: Float) = ArgbEvaluator().evaluate(k, a, b) as Int

    private fun bubble(s: String, mine: Boolean, line: Int = -1, sources: JSONArray? = null, lit: Boolean = false) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        if (mine) addView(text(s, 15f, col(R.color.fg)).apply { setTextIsSelectable(true); maxWidth = dp(640) }) else natHers(this, line, s, sources)
        setPadding(dp(14), dp(9), dp(14), dp(9))
        val card = tone("card")
        background = GradientDrawable().apply { cornerRadius = dp(18).toFloat(); setColor(if (mine) blend(card, col(R.color.accent), 0.28f) else blend(card, col(R.color.fg), 0.05f)); if (lit) setStroke(dp(2), col(R.color.accent)) }
        layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply {
            gravity = if (mine) Gravity.END else Gravity.START
            setMargins(if (mine) dp(40) else 0, dp(4), if (mine) 0 else dp(40), dp(4))
        }
    }

    /** 她最後說的是第幾則；任務結果（`result`）不是她說的 */
    private fun natLastHers() = natLines?.let { a -> (a.length() - 1 downTo 0).firstOrNull { i -> a.getJSONObject(i).let { !it.optBoolean("mine") && str(it, "result") == null } } }

    /** 交出去的任務有結果（#1303）：不是她說的也不是他說的，畫成一行；別格寫的字照原文，不排版、不做連結 */
    private fun natResult(head: String, body: String, lit: Boolean) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        addView(text(head, 12f, col(R.color.muted)))
        addView(text(body, 14f, col(R.color.fg)).apply { setTextIsSelectable(true); maxWidth = dp(640) })
        setPadding(dp(12), dp(7), dp(12), dp(7))
        background = GradientDrawable().apply { cornerRadius = dp(10).toFloat(); setStroke(dp(1), col(if (lit) R.color.accent else R.color.line)) }
        layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { gravity = Gravity.CENTER_HORIZONTAL; setMargins(dp(16), dp(6), dp(16), dp(6)) }
    }

    /** 她說的一則：排進泡泡，記下來給 [natMark] 標 */
    private fun natHers(box: LinearLayout, line: Int, s: String, sources: JSONArray? = null) {
        // 寫完的才能點字；在影音聽著哪一集，存那句時一起記
        val vid = ep?.let { str(it, "video_id") }
        natRich[line] = s to Rich(this, sources, live = line < 0 || natTail?.line == line) { if (line >= 0) words.pick(it, words.hers(vid)) }.apply { fill(box, s) }
        if (natMarked?.first == line) natMarked = null
    }

    /** 正在念的是第幾則的哪一段（原文 byte）；沒在念、念的是別串的、整理重點時沒有 */
    private fun natReading(): Pair<Int, Pair<Int, Int>>? {
        if (natStray || natNotes != null || !speaker.speaking || speaker.words == natSample) return null
        val spot = natSpots.getOrNull(natAt) ?: return null
        val line = natReread ?: if (natPartial.isNotEmpty()) -1 else natLastHers()
        return line?.let { it to spot }
    }

    /** 念到哪句就標哪句（同上課老師正在講的那句），畫面跟著捲（[natAim]） */
    private fun natMark() {
        val now = natReading()
        natFigRead = now != null && if (now.first < 0) natFig != null else natLines?.optJSONObject(now.first)?.optBoolean("fig") == true
        val old = natMarked
        if (now == old) return
        old?.let { (i, _) -> natRich[i]?.let { (s, r) -> r.mark(s, 0, 0) } }
        natMarked = now
        natSpotAt = now?.let { (line, spot) -> natRich[line]?.let { (s, r) -> r.mark(s, spot.first, spot.second) } }
        // 念完了：最後一則的到最下面；重念以前的一則留在那則
        if (now != null || old != null && natLast(old.first)) natAim()
    }
    /** 對話的最後一則（寫到一半的是 -1） */
    private fun natLast(line: Int) = line == -1 || line >= (natLines?.length() ?: 0) - 1

    /** 該停在哪：盡量到最下面，下面的字才不會被切掉，只有正在念的那句會被捲出去時才停在那句；重念以前的一則，那句不在畫面上才捲過去。
     *  排好、變高變矮（念稿列、提示、鍵盤）都重算；使用者自己捲走了不拉 */
    private fun natAim() {
        if (natAway || natFull) return
        val sc = natScroll
        val m = natMarked ?: return natEnd()
        val (v, at) = natSpotAt ?: return
        v.post {
            if (natAway || natMarked != m) return@post
            val l = v.layout?.takeIf { v.isAttachedToWindow && at <= v.length() } ?: return@post
            val row = l.getLineForOffset(at)
            if (sc == null) return@post talkShow(v, l.getLineTop(row) + v.totalPaddingTop, l.getLineBottom(row) + v.totalPaddingTop, false)
            val r = Rect(0, l.getLineTop(row), 1, l.getLineBottom(row)).also { it.offset(0, v.totalPaddingTop) }
            runCatching { sc.offsetDescendantRectToMyCoords(v, r) }.onFailure { return@post }
            val end = if (natLast(m.first)) maxOf(natStop(sc), natFigEnd(sc)) else maxOf(0, sc.getChildAt(0).height - sc.height)
            val out = r.top < sc.scrollY || r.bottom > sc.scrollY + sc.height
            if (natLast(m.first)) {
                val top = maxOf(0, minOf(end, r.top - dp(12)))
                if (top > sc.scrollY || out) natTo(sc, top)
            } else if (out) { natTouch = false; sc.smoothScrollTo(0, minOf(end, maxOf(0, r.top - sc.height / 3))) }
        }
    }

    /** 跟著最新一句時捲到哪：最下面。最後那則有圖就停在圖露出來、那則的字還看得到的地方：
     *  那則放得進視窗就從頭看得到，放不進的圖從下面三分之一起，正在看的那幾行不會被推走 */
    private fun natStop(sc: ScrollView): Int {
        val end = maxOf(0, sc.getChildAt(0).height - sc.height)
        val (said, fig) = natFigLast?.takeIf { it.second.isAttachedToWindow && it.second.visibility == View.VISIBLE } ?: return end
        return minOf(end, maxOf(0, said.top - dp(12), fig.top - sc.height * 2 / 3))
    }

    /** 念的時候捲到圖整張露出來：念過的字往上讓，正在念的那句 [natAim] 會留著（看圖講的時候圖被切掉就看不懂） */
    private fun natFigEnd(sc: ScrollView): Int {
        val fig = natFigLast?.second?.takeIf { it.isAttachedToWindow && it.visibility == View.VISIBLE } ?: return 0
        return minOf(maxOf(0, sc.getChildAt(0).height - sc.height), fig.bottom + dp(12) - sc.height)
    }

    private fun natTo(sc: ScrollView, y: Int) {
        natTouch = false
        if (SystemClock.uptimeMillis() - natFigAt < 600) sc.smoothScrollTo(0, y) else sc.scrollTo(0, y)
    }

    /** 圖到了，放進那則下面：在正在看（念）的地方上面的，字留在原位；在最下面的照 [natStop] 捲出來 */
    private fun natFigPut(v: View, put: () -> Unit) {
        val sc = natScroll
        if (v.parent !== natChat) return put() // 字幕底下「問過的」那張
        if (sc == null) { put(); if (natMarked != null) v.post { natAim() }; return }
        natFigAt = SystemClock.uptimeMillis(); natTouch = false
        val said = natSpotAt?.takeIf { natMarked != null }?.let { (t, at) ->
            t.layout?.takeIf { at <= t.length() }?.let { l -> Rect(0, l.getLineTop(l.getLineForOffset(at)) + t.totalPaddingTop, 1, 0).also { r -> runCatching { sc.offsetDescendantRectToMyCoords(t, r) } }.top }
        }
        keepBelow(sc, v, when {
            natAway -> sc.scrollY + sc.height / 3
            said != null -> said
            v === natFigLast?.second -> -1
            else -> sc.scrollY + sc.height
        }, put)
    }

    /** 重排之後留在該看的地方：在念就跟著念的那句，不然最新一句；使用者自己捲走了不動 */
    private fun natKeep() { natMark(); natAim() }

    /** 只重排對話串和說話鍵的字（不整頁 render：按著說話鍵時重建會把手勢弄斷） */
    private fun natFill() {
        natTalk?.text = talkLabel(); natGoIcon(); chatShow(); voiceFill()
        val c = natChat ?: return
        draft.load()
        c.removeAllViews(); natRich.clear(); natMarked = null; natLive = null; natWait = null; natFigLast = null
        val here = c === cueChat
        val full = !here && draft.reading
        c.gravity = if (full) Gravity.TOP else Gravity.BOTTOM
        if (full) { if (!natFull) natScroll?.run { natFullY = scrollY; scrollTo(0, 0) }; natFull = true; return draft.read(c) }
        if (natFull) natScroll?.run { val y = natFullY; post { scrollTo(0, y) } } // 回草稿：回到剛剛按的那裡
        natFull = false
        natHint = str(JSONObject(NativeNook.natashaTopic(natHere())), "hint")
        if (!here) c.addView(text("在聊：$natLabel", 12f, col(R.color.muted)).apply { setPadding(dp(14), dp(4), dp(14), dp(4)); maxLines = 1; ellipsize = android.text.TextUtils.TruncateAt.END })
        if (!here) natHint?.let { h -> c.addView(text(h, 12f, col(R.color.muted)).apply { setPadding(dp(14), 0, dp(14), dp(4)) }) }
        // 她以前的回答下面一個「再念一次」（開著念稿、她沒在回、不是在整理重點；展開在字幕下面的，播放列就有重念）
        val again = !here && look.getBoolean("voice") && natJob < 0 && !natAsking && natNotes == null
        // 展開在字幕下面的：從這次第一個問題之後列起（那句「講解這句」是按鈕代問的，不用列）
        val from = if (!here) 0 else natLines?.let { a -> ((0 until a.length()).filter { a.optJSONObject(it)?.optBoolean("mine") == true }.takeLast(natCueAsks).firstOrNull() ?: (a.length() - 1)) + 1 } ?: 0
        val goto = natGotoFind(here)
        var gotoView: View? = null
        if (!here && natOlder > 0) c.addView(text("更早聊過 $natOlder 句", 12f, col(R.color.accent)).apply {
            contentDescription = "展開更早聊過的 $natOlder 句"
            gravity = Gravity.CENTER; minHeight = dp(44)
            setOnClickListener { natAway = true; natShift(0, natThread("unfold").getInt("open")); natFill() }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        natLines?.let { a -> for (i in from until a.length()) a.optJSONObject(i)?.let line@{ l ->
            val mine = l.optBoolean("mine"); val body = l.optString("body")
            val lit = goto && isLine(l, natGoto)
            val head = str(l, "result")
            if (head != null) { c.addView(natResult(head, body, lit).also { if (lit) gotoView = it }); return@line }
            pictures.views(l.optJSONArray("pictures"))?.let(c::addView)
            val tail = natTail?.takeIf { it.line == i }
            val said = bubble(tail?.text ?: body, mine, i, l.optJSONArray("sources"), lit)
            if (lit) gotoView = said
            if (tail != null) natLive = said
            c.addView(said); natFigAdd(c, said, l)
            if (again && tail == null && !mine && body.isNotBlank()) c.addView(text("▶ 再念一次", 12f, col(R.color.accent)).apply {
                contentDescription = "從頭再念這則"
                setPadding(dp(14), dp(2), dp(14), dp(6))
                setOnClickListener { natReplay(i, body, l.optString("moods", "[]")) }
            })
        } }
        // 這串還沒說過話：列幾句點了就問，不留一片空白
        if (!here && natLoad == 2 && natNote == null && natLines?.length() == 0 && natPartial.isEmpty() && !natAsking && natJob < 0) natStarts.forEach { q ->
            c.addView(soft(q) { natTell(q, "button") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(8) })
        }
        when {
            natTyped.isNotEmpty() -> bubble(natTyped, false).let { natLive = it; c.addView(it); natFigAdd(c, it, natFig) }
            natAsking || natJob >= 0 -> { natFigLast = null; c.addView(text(natWaiting(), 14f, col(R.color.muted)).apply { setPadding(dp(14), dp(9), dp(14), dp(9)); breathe(); natWait = this }) }
        }
        // 對話還沒拿到：等太久、拿不到都能再試；之後的提示只是一句
        val opening = natLoad != 2 && natNote != null
        if (opening) c.addView(say("nat", natNote!!) { natLoad = 0; natOpen() })
        // 沒送出的原因跟著那句留著：上一題照樣答完、念不出來的說明都不能把它換掉
        for (s in listOfNotNull(natLooking.takeIf { natTyped.isNotEmpty() }, natUnsent?.why ?: natNote.takeIf { !opening })) c.addView(text(s, 13f, col(R.color.muted)).apply { setPadding(0, dp(4), 0, dp(4)) })
        natUnsent?.let { u -> c.addView(button("再送一次", false) { natThread("remove", "id" to u.id); if (natCue >= 0) natCueAsks--; natPut(u.text, u.here, along = u.along) }) }
        if (!here && natLoad == 2) draft.draw(c)
        natKeep()
        // 第一次畫到要找的那則：捲到它上面留一段（看得到前文），之後他自己捲不拉回來
        val v = gotoView
        if (v != null && natGotoLit == 0L) {
            natGotoLit = SystemClock.uptimeMillis() + GOTO_LIT
            natScroll?.let { sc -> sc.post { runCatching {
                val r = Rect(); v.getDrawingRect(r); sc.offsetDescendantRectToMyCoords(v, r)
                natTouch = false; sc.scrollTo(0, maxOf(0, r.top - dp(96)))
            } } }
            ui.postDelayed({ if (natGoto >= 0 && SystemClock.uptimeMillis() >= natGotoLit) { natGoto = -1; natFill() } }, GOTO_LIT + 50)
        }
    }

    /** 那則（said）有圖的話放在字下面 */
    private fun natFigAdd(c: LinearLayout, said: View, l: JSONObject?) {
        natFigLast = null
        if (l?.optBoolean("fig") == true) natFigs.view(l).let { c.addView(it); natFigLast = said to it }
    }

    /** 對話裡這則是不是 `id`：她連著回的幾則後端接成一則，其他幾則的 id 在 ids */
    private fun isLine(l: JSONObject, id: Long) = l.optLong("id", -2) == id || l.optJSONArray("ids")?.let { a -> (0 until a.length()).any { a.optLong(it, -2) == id } } == true

    /** 字幕框要找的那則：對話拿回來、換成那集那串了才找。找到回 true（框起來、捲過去）；
     *  比拿回來的還早就去拿那則前後那段（[natAroundGet]），拿過還是沒有才記成找不到、不找了 */
    private fun natGotoFind(here: Boolean): Boolean {
        if (natGoto < 0 || here || natLoad != 2) return false
        if (natGotoLit != 0L) return SystemClock.uptimeMillis() < natGotoLit
        if (str(JSONObject(NativeNook.natashaTopic(natHere())), "topic") != natTopic) return false
        val at = natThread("spot", "id" to natGoto)
        if (at.optBoolean("spot")) {
            natShift(0, at.optInt("open")) // 收在「更早聊過」的展開了
            natAway = true; return true
        }
        if (natAround != natGoto) { natAroundGet(natGoto); return false }
        // 人已經在這頁了：在這裡說一聲，字幕框那則也改說明
        askedFar[natGoto] = null; natGoto = -1; cueAdapter.notifyDataSetChanged()
        natNote = "字幕框那則在 Natasha 的對話裡找不到"
        return false
    }

    /** 剛拿回前後那段、正在找的那則（只在那次找，之後對話重拿再按會重新拿）、正在拿的那則（#1211） */
    private var natAround = -1L
    private var natAroundBusy = -1L

    /** 字幕框要找的那則不在拿回來的對話裡：拿那則前後那段，照 id 排進對話（已經有的不再放），再找一次；
     *  後端說不在這串才算找不到。拿的時候換了串、換了要找的就不管；拿不到，字幕框和這裡寫原因，鈕留著再按 */
    private fun natAroundGet(id: Long) {
        if (natAroundBusy == id) return
        natAroundBusy = id
        val (epoch, topic) = natEpoch to natTopic
        load.execute {
            val j = JSONObject(NativeNook.natashaAround(topic ?: "", id))
            ui.post {
                if (natAroundBusy == id) natAroundBusy = -1
                if (isDestroyed || natEpoch != epoch || natTopic != topic || natGoto != id) return@post
                if (j.optBoolean("login")) { signOut("登入過期了，請重新登入"); return@post }
                if (j.has("error")) {
                    askedFar[id] = j.optString("error"); natGoto = -1; cueAdapter.notifyDataSetChanged()
                    natNote = "沒拿到字幕框那則前後的對話：" + j.optString("error"); natFill()
                    return@post
                }
                val put = natThread("around", "topic" to topic, "lines" to j.optJSONArray("lines")).getJSONArray("put")
                for (k in 0 until put.length()) natShift(put.getInt(k), 1)
                pictures.again(); natFigs.again()
                natAround = id; natFill(); natAround = -1
            }
        }
    }

    /** 捲到最新一句。不用 fullScroll：它會把焦點從輸入框搶到泡泡上 */
    private fun natEnd() { natScroll?.let { v -> v.post { natStop(v).let { if (it > v.scrollY) natTo(v, it) } } } }

    /** 打字、按住說話、送出那條 */
    private fun natComposer(hint: String): LinearLayout {
        val box = natBox ?: EditText(this).apply {
            isSingleLine = true
            imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            background = null
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            setOnEditorActionListener { _, action, _ -> if (action == EditorInfo.IME_ACTION_SEND) { natSend(); true } else false }
            addTextChangedListener(object : android.text.TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun afterTextChanged(s: android.text.Editable?) { natGoIcon(); if (!s.isNullOrEmpty()) natWake() }
            })
            tapOpens(this, false)
        }.also { natBox = it }
        (box.parent as? ViewGroup)?.removeView(box)
        val talk = micKey(talkLabel()).apply {
            onHold(this, ::talkDown, { c -> if (rec != null && c != recCancel) { recCancel = c; natFill() } }, ::talkTap) { talkUp(it || recCancel) }
        }
        natTalk = talk
        lateinit var plus: View
        plus = iconButton(R.drawable.ic_plus, "附圖") { if (signedIn) pictures.menu(plus) }
        val go = goKey { send -> if (send) natSend() else chatKey(false) }.also { natGoing = it }
        return composer(false, box, hint, talk, go, plus, pictures.tray()).also { natGoIcon() }
    }

    /** 說話鍵；手勢由用的人接（[onHold]） */
    internal fun micKey(s: String) = text(s, 14f, col(R.color.muted), true).apply {
        gravity = Gravity.CENTER
        setCompoundDrawablesRelative(getDrawable(R.drawable.ic_mic)!!.mutate().apply { setBounds(0, 0, dp(18), dp(18)) }, null, null, null)
        compoundDrawablePadding = dp(6); compoundDrawableTintList = ColorStateList.valueOf(col(R.color.muted))
        minHeight = dp(48); minWidth = dp(48)
        setPadding(dp(10), 0, dp(10), 0)
        contentDescription = "按一下說話，講完自動送出；也可以按住說、放開送出，往上滑取消"
    }

    /** 右邊那顆圓的：送出／一直聊（[goIcon] 換） */
    internal fun goKey(go: (Boolean) -> Unit): android.widget.ImageView {
        var v: android.widget.ImageView? = null
        return iconButton(R.drawable.ic_audio_lines, "一直聊", tone("on_accent"), 20) { go(v?.contentDescription == "送出") }.apply { v = this; background = ripple(22, round(22, col(R.color.accent))); val q = dp(12); setPadding(q, q, q, q) }
    }

    /** 打字、按住說話、送出或一直聊的那一列（[ChatBar]：聊的時候同一列也看得到在聽、按得到結束）。hint 是沒在聊時輸入框裡的字。Natasha、老師（who）同一列 */
    internal fun composer(who: Boolean, box: EditText, hint: String, talk: View, go: View, plus: View? = null, tray: View? = null) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        background = GradientDrawable().apply { cornerRadius = dp(26).toFloat(); setColor(tone("card")) }
        elevation = dp(3).toFloat()
        val (pad, hand) = boards.place(if (who) teacher.padKey else "", if (who) "老師" else "Natasha") { if (who) teacher.askTyped() else natSend() }
        addView(pad, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        tray?.let { addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { marginStart = dp(16); marginEnd = dp(16) }) }
        addView(ChatBar(who, box, hint, talk, go, plus, hand))
    }

    /** 人物這時的樣子（畫圖執行緒問）。silent：沒出聲、只有字幕時這句講了幾秒，有聲音是 -1；left：看向左邊的字；pointing：抬手指左邊的內容 */
    internal class Pose(val state: String, val mood: String? = null, val level: Float = 0f, val words: String = "", val silent: Float = -1f, val left: Boolean = false, val pointing: Boolean = false)

    private var figWords = ""; private var figSaid = false
    /** 這句在講那張圖（畫圖執行緒每幀問，同一句只算一次） */
    internal fun atFigure(words: String): Boolean {
        if (words != figWords) { figWords = words; figSaid = NativeNook.atFigure(words) }
        return figSaid
    }

    /** 右下角的人物，Natasha（tutor 是 null）和老師同一塊；設定不畫就是 null */
    internal fun cornerFigure(tutor: String?, name: String, told: String, level: () -> Float, pose: () -> Pose, tap: () -> Unit): View? {
        val how = look.getString("figure")
        if (how == "off") return null
        return Figure(this, tutor, name, level, pose, col(R.color.fg), col(R.color.accent), col(R.color.panel), if (how == "fine") 1440 else 640) { f, on ->
            if (on) { avFig = f; avStart() } else if (avFig === f) avFig = null
        }.apply { contentDescription = told; setOnClickListener { tap() } }
    }

    /** 文字是主角、人物在右下角（站長 #1050），Natasha 和上課同一種排法：文字用整個寬度，只有最下面人物旁邊那一段讓開，
     *  放字幕、念稿的鈕；big（內螢幕）人物大一點，輸入框（ask）也排在她旁邊，不留白 */
    internal fun besideFigure(main: View, bar: View, fig: View?, big: Boolean, ask: View? = null) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        addView(main, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        (fig?.parent as? ViewGroup)?.removeView(fig)
        addView(LinearLayout(context).apply {
            gravity = Gravity.BOTTOM or Gravity.END // 沒在念時 bar 收起來，人物還是在右邊
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(bar, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
                ask?.let { addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(8), dp(12), dp(12)) }) }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            fig?.let { addView(it, LinearLayout.LayoutParams(dp(if (big) 150 else 112), dp(if (big) 170 else 126)).apply { marginEnd = dp(12); if (big) marginStart = dp(26) }) } // 大的旁邊就是「結束」：留給她指圖時伸出來的手（[Figure.point]）
        })
    }

    /** 她那頁：對話是主角，用整個寬度；人物像直播主站在右下角，念稿列在她左邊（站長 12/24 #1050）。
     *  打字時她先讓開，字才看得多。side：在書上或別頁旁邊那欄，同一種排法 */
    private fun natashaView(side: Boolean) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val slot = if (resources.configuration.screenWidthDp > 760 && natW == 0 && (!side || natSheet)) LinearLayout(context) else null
        boards.slot("", slot)
        val back = when {
            side && natW == 0 && !natSheet -> iconButton(R.drawable.ic_chevron_left, "回書", col(R.color.fg)) { natHide() }
            side -> iconButton(R.drawable.ic_x, "收起 Natasha", col(R.color.fg)) { natHide() }
            natBack -> iconButton(R.drawable.ic_chevron_left, "回" + TABS[natFrom], col(R.color.fg)) { goTab(natFrom) }
            else -> null
        }
        val dock = if ((!side || natSheet) && canDock) iconButton(R.drawable.ic_panel_right, "放到旁邊，邊看邊問", col(R.color.fg)) { natDock = true; natAside = true; if (side) render() else goTab(natFrom) }
            else if (side && natDock && canDock && natFits()) iconButton(R.drawable.ic_panel_bottom, "浮在下面，內容用整個寬度", col(R.color.fg)) { natDock = false; natMoved = false; natAside = false; natSheet = true; natSheetAt = natPlace(); render() } else null
        val all = if (natSheet && reading == null) button("整段對話", false) { goTab(4) } else null
        addView(topBar(*listOfNotNull(back, title("Natasha", back != null), voicePick(), all, dock).toTypedArray()).apply { if (natSheet) minimumHeight = dp(48) }) // 上面已經有把手那一條
        val chat = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; gravity = Gravity.BOTTOM; setPadding(dp(16), 0, dp(16), dp(8)) }
        val scroll = ScrollView(context).apply { isFillViewport = true; isVerticalScrollBarEnabled = false; addView(chat) }
        natChat = chat; natScroll = scroll
        // 變高變矮（鍵盤、念稿列、提示那行、多了「再念一次」）：重算該停在哪
        val fit = View.OnLayoutChangeListener { _, _, t, _, b, _, ot, _, ob -> if (b - t != ob - ot) natAim() }
        scroll.addOnLayoutChangeListener(fit); chat.addOnLayoutChangeListener(fit)
        // 手指捲過就算自己捲走；沒在念時捲回最下面，又跟著最新一句
        @SuppressLint("ClickableViewAccessibility")
        scroll.setOnTouchListener { _, e -> if (e.actionMasked == MotionEvent.ACTION_MOVE) natTouch = true; false }
        scroll.setOnScrollChangeListener { _, _, y, _, _ -> if (natTouch) natAway = natMarked != null || y + scroll.height < chat.height - dp(24) }
        val fig = cornerFigure(null, "N", "Natasha（點一下讓她停）", { natLoud() }, {
            val on = speaker.speaking && !speaker.paused
            (on && natFigRead && atFigure(speaker.words)).let { fig -> Pose(natState(), if (on) natFeels.getOrNull(speaker.now - 1) else natMood, natLoud(), speaker.words, left = fig, pointing = fig) }
        }) { natHush(); natFill() }
        // 念稿像字幕接在她旁邊，不加底色：字和人在同一個畫面裡
        val bar = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(16), 0, dp(8), 0); natBar = this; natBarDrawn = null }
        natTight = fig != null && (side || !wide)
        val big = !side && wide && !(slot != null && Boards.isOpen("")) // 板子佔了右半：輸入框用左半整個寬度
        val ask = natComposer("跟 Natasha 說…")
        val body = if (slot == null) this else LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        body.addView(besideFigure(scroll, bar, fig, big, ask.takeIf { big }), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        kbHide = listOfNotNull(fig)
        if (!big) body.addView(ask, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), 0, dp(12), dp(12)) })
        if (slot != null) addView(LinearLayout(context).apply {
            addView(body, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            addView(slot, LinearLayout.LayoutParams(0, MATCH_PARENT, 1.1f).apply { setMargins(0, 0, dp(12), dp(12)) })
        }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        natFill()
        natBarTick()
    }

    // ---- 返回：報告、閱讀器、我的劃線退一層（Android 13 起走預覽式返回）；其他時候交給系統（回桌面） ----

    private fun canBack() = draftOpen || words.canBack() || (tab == 2 && wikiCanBack()) || (tab == 3 && hot.canBack()) || (tab == 6 && classroom.lesson.shown) || (tab == Chip.TAB && chip.shown) || (tab == Llm.TAB && llm.shown) || reading != null || ((mine != null || library.shown || wikiSrc.kind != null) && tab == 0) || (ep != null && tab == 1) || natBack || natW > 0 || natSheet
    /** 她那頁是從別頁過來的：返回、左上角的鈕回那一頁 */
    private val natBack get() = tab == 4 && reading == null && natW == 0 && natFrom != 4

    /** 返回一層：報告 → 報告清單、閱讀器 → 書庫、我的劃線、圖書館 → 書架、播放 → 影音清單、上課 → 教室 */
    private fun goBack() {
        when {
            draftOpen -> draft.back()
            natSheet -> natHide() // 她浮在最上面，先收她
            words.canBack() -> words.back()
            tab == 2 && wikiCanBack() -> wikiBack()
            readFull && reading != null -> { readFull = false; render() }
            reading != null && (natSide || natW > 0) -> natHide()
            natCue >= 0 && tab == 1 && reading == null -> closeTalk()
            natBack -> goTab(natFrom)
            ep != null && tab == 1 && reading == null -> closeEpisode()
            reading != null -> closeBook()
            tab == 3 && hot.canBack() -> hot.back()
            tab == 6 && classroom.lesson.shown -> classroom.lesson.close()
            tab == Chip.TAB && chip.shown -> chip.back()
            tab == Llm.TAB && llm.shown -> llm.close()
            mine != null && tab == 0 -> { mine = null; render() }
            library.shown && tab == 0 -> library.show(false)
            wikiSrc.kind != null && tab == 0 -> { wikiSrc.kind = null; render() }
            natW > 0 -> natHide()
        }
    }

    private val backCb by lazy { OnBackInvokedCallback { goBack() } }
    private var backOn = false
    internal fun syncBack() {
        val want = canBack()
        if (Build.VERSION.SDK_INT < 33 || want == backOn) return
        backOn = want
        if (want) onBackInvokedDispatcher.registerOnBackInvokedCallback(OnBackInvokedDispatcher.PRIORITY_DEFAULT, backCb)
        else onBackInvokedDispatcher.unregisterOnBackInvokedCallback(backCb)
    }

    @Deprecated("Android 13 起走 OnBackInvokedCallback（syncBack）")
    override fun onBackPressed() {
        if (canBack()) goBack() else @Suppress("DEPRECATION") super.onBackPressed()
    }

    // ---- 登入：一鍵授權（PKCE，跟桌面同一套 qt-auth），網站用 intent 指定本 App 導回 DONE ----

    /** 重新連結到哪了（寫在設定頁；還沒登入時寫在登入畫面那行） */
    private var linkNote: String? = null
    private fun linkSay(s: String) { if (signedIn) linkNote = s else note = s; render() }
    private fun linkFailed(why: String) = linkSay(if (signedIn) "沒有重新連結：$why。照用現在的連結" else why)

    /** 登入；已經登入時是重新連結：拿到新金鑰才換，取消或失敗照用現在的（同桌面 sign_in） */
    internal fun signIn() {
        val j = JSONObject(NativeNook.loginStart(site, CLIENT, Build.MODEL))
        getSharedPreferences("link", MODE_PRIVATE).edit().putString("v", j.getString("verifier"))
            .putString("s", j.getString("state")).putLong("t", System.currentTimeMillis()).apply()
        try {
            startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(j.getString("url"))))
            linkSay("在瀏覽器登入、按同意，完成後會回到這裡")
        } catch (e: Exception) { linkFailed("開不了瀏覽器") }
    }

    override fun onNewIntent(i: Intent) {
        super.onNewIntent(i)
        setIntent(i)
        linkBack(i)
        openLink(i)
    }

    /** 從連結開到某一頁（目前只有教室）：網址固定一條，不收參數、不替人按任何東西，別的 App 送來的也只會換頁。還沒登入就記著，登入後再開 */
    private fun openLink(i: Intent?) {
        val u = i?.data ?: return
        if (u.scheme != "https" || u.host != "www.quarktech.org" || u.path != OPEN_CLASSROOM) return
        i.data = null // 只處理一次
        if (!signedIn) { wantClassroom = true; return }
        if (reading != null) closeBook()
        if (tab != 6) goTab(6) // 已經在教室（可能正在上課）就留在原處
    }
    private var wantClassroom = false

    /** 網站導回來的 DONE 網址：verifier、state 只放 10 分鐘、用一次 */
    private fun linkBack(i: Intent?) {
        val u = i?.data ?: return
        if (u.scheme != "https" || u.host != "www.quarktech.org" || u.path != DONE) return
        i.data = null // 只處理一次
        val p = getSharedPreferences("link", MODE_PRIVATE)
        val v = p.getString("v", null); val st = p.getString("s", null); val at = p.getLong("t", 0)
        // state 對不上的不是這次登入（可能是別的 App 送來的）：忽略，verifier 留著繼續等真的那個
        if (v != null && st != null && u.getQueryParameter("state") != st) return
        p.edit().clear().apply()
        val code = u.getQueryParameter("code")
        val why = when {
            v == null -> "沒有在等登入，再按一次"
            u.getQueryParameter("error") != null -> "網站上按了不同意"
            st == null || u.getQueryParameter("state") != st || code.isNullOrEmpty() -> "這次登入對不上，再按一次"
            System.currentTimeMillis() - at > 10 * 60_000 -> "超過 10 分鐘，再按一次"
            else -> null
        }
        if (why != null) return linkFailed(why)
        linkSay("登入中…")
        net.execute {
            val r = try { JSONObject(NativeNook.loginExchange(site, code!!, v!!)) } catch (e: Exception) { JSONObject() }
            ui.post {
                if (isDestroyed) return@post
                val key = r.optString("key")
                if (key.isEmpty() || !vault.save(this, key)) return@post linkFailed(r.optString("error").ifEmpty { "金鑰存不進這支手機，再試一次" })
                if (signedIn) relink(key) else { NativeNook.setToken(site, null); useKey(key) } // 上一個帳號沒清到的先清
            }
        }
    }

    private fun useKey(key: String) {
        if (NativeNook.setToken(site, key) != null) { note = "金鑰不能用，再試一次"; return render() }
        signedIn = true; note = null; loadShelf(); links.check(); words.beat.run()
        if (wantClassroom) { wantClassroom = false; goTab(6) }
    }

    /** 新金鑰存好了：收掉畫面、撤舊的、清下載的書，都做完才換上新的。可能換了帳號，舊帳號的東西不留（同桌面 signed_in） */
    private fun relink(key: String) {
        val had = playing()
        NativeNook.beginBoardLogout()
        leave("換成新的連結…")
        net.execute {
            val err = NativeNook.signOut()
            ui.post {
                if (isDestroyed) return@post
                linkNote = if (err == null) "已重新連結" else "已重新連結；$err"
                useKey(key)
            }
        }
        stopPlaying(had)
        render()
    }

    /** 登出（why 是 null）：叫後端撤金鑰、清下載的書，跟桌面同一段；金鑰失效（why 有值）：後端不用撤，其他一樣清掉、回登入頁 */
    internal fun signOut(why: String?) {
        vault.save(this, null)
        val had = playing()
        if (why == null) NativeNook.beginBoardLogout()
        leave(why ?: "登出中…")
        leaving = why == null
        net.execute {
            if (why != null) { NativeNook.closeBook(); NativeNook.setToken(site, null); return@execute }
            val err = NativeNook.signOut()
            leaving = false
            ui.post { if (!isDestroyed && !signedIn) { note = if (err == null) "已登出" else "已登出這支手機；$err"; render() } }
        }
        stopPlaying(had)
        render()
    }

    /** 有沒有在播或接著服務：要在 leave 清掉 ep 之前看（在背景時 onStop 已經放掉 ctl，只剩 ep 看得出來） */
    private fun playing() = ctl != null || ctlWait != null || ep != null

    private fun stopPlaying(had: Boolean) {
        // 停掉播放（還沒接上服務也等接上再停，審查 e011089）；正在播的那集 Rust 那邊登出時一起忘掉（不存）
        if (had) withCtl { c -> c.stop(); c.clearMediaItems() }
    }

    /** 登出、重新連結都走這裡：這個帳號在畫面上的東西全部收掉；say 寫在登入畫面 */
    private fun leave(say: String) {
        ui.removeCallbacks(flushLater)
        up = null; upNote = null; upAt = 0; linkNote = null // 換帳號再查一次新版
        web?.loadUrl("about:blank")
        if (tab != 5) tab = 0 // 其他頁的內容都清掉了，再登入從館藏開始；設定頁留著，要看「已重新連結」
        placeFile.delete()
        library.reset(); links.reset(); wikiSrc.reset(); scrolledTo.clear()
        signedIn = false; reading = null; readFull = false; bookTab = -1; books = JSONArray(); resume = JSONArray(); domains = null; shelfTotal = 0; shelfPick.clear(); shelfPick.sort = null; shelfBox?.setText(""); mine = null; hot.reset(); classroom.reset(); chip.reset(); llm.reset(); covers.clear(); note = say
        media = null; ep = null; epNote = null; mediaNote = null; mediaSrc = null; mediaCat = null; sugAll = false; thumbs.evictAll(); thumbBad.clear(); epShown = JSONArray(); epAdapter.notifyDataSetChanged()
        podDlg?.dismiss(); podDlg = null; peekDlg?.dismiss(); anna.close(); upload.close(); wikiQueue.close(); find.close(); wikiFind.reset()
        setMode(0); study = 0; stats.reset(); words.reset(); quiz = null; quizNote = null; voc = null; vocNote = null; vocSrc = null; vocBox.setText(""); mediaBox.setText("")
        wiki = null; wikiSel = null; wikiNote = null; wikiTrail.clear(); wikiSpots.clear(); wikiFrom = -1; wikiHits = null; wikiCame = null; wikiBooks = null; wikiShowBooks = false; wikiByBook = false; wikiTree.reset(); wikiReview = false; review.reset(); wikiSeq++; wikiListSeq++; wikiQ = ""; wikiBox?.setText("")
        wikiWeb?.loadUrl("about:blank")
        hushWiki()
        natReset(); natLeft = null
    }

    // ---- 書架 ----

    private var shelfAsks = 0
    private var shelfGot = 0
    private var domainAsks = 0

    /** quiet：背景重拿，畫面不閃、拿不到就留著舊的；now：使用者按的，不排在存進度後面，也不先補送沒存到的 */
    internal fun loadShelf(quiet: Boolean = false, now: Boolean = false) {
        ui.removeCallbacks(pollShelf)
        val n = ++shelfAsks
        // 上次沒拿到的封面（斷線）再試一次
        if (!quiet) { covers.values.removeAll { it == null }; note = "載入中…"; wait("shelf"); render() }
        if (shelfTotal == 0) load.execute {
            val old = JSONObject(NativeNook.last("books", null, 0f))
            val d = JSONObject(NativeNook.last("domains", null, 0f)).optJSONObject("domains")
            ui.post {
                if (isDestroyed || !signedIn || !old.has("books") || shelfTotal > 0 || n != shelfAsks) return@post
                shelfSorts = old.optJSONArray("sorts") ?: JSONArray()
                if (domains == null) domains = d
                pickShelf(); render()
            }
        }
        // 分類另外拿：慢了書先出來，到了才多出篩選列
        fun refreshDomains() {
            val request = ++domainAsks
            load.execute {
                val d = JSONObject(NativeNook.shelfDomains()).optJSONObject("domains") ?: return@execute
                ui.post {
                    if (isDestroyed || !signedIn || request != domainAsks || "$d" == "$domains") return@post
                    domains = d
                    if (shelfTotal > 0 && grid.isAttachedToWindow) render()
                }
            }
        }
        val fetchingDomains = domains == null || now
        if (fetchingDomains) refreshDomains()
        (if (now) load else net).execute {
            val j = JSONObject(NativeNook.books(!now))
            ui.post {
                // 後來的已經拿到了：這次的不要（Rust 那邊留的也是後來的）
                if (isDestroyed || !signedIn || n < shelfGot) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                val previousTotal = shelfTotal
                val previousNote = note
                if (j.has("books")) {
                    shelfGot = n; shelfSorts = j.optJSONArray("sorts") ?: JSONArray()
                    pickShelf() // 照現在的篩選重排剛拿到的書
                    note = if (shelfTotal == 0) "書架上還沒有書" else null
                    shelfPoll = j.optLong("poll")
                } else if (!quiet) note = "拿不到書架：" + j.optString("error") + if (shelfTotal > 0) "，先看上次的內容" else ""
                if (shelfPoll > 0) ui.postDelayed(pollShelf, shelfPoll)
                // pickShelf 只更新書格。背景匯入改變本數或提示時，已顯示的頁首也得更新。
                val changed = previousTotal != shelfTotal
                if (changed && !fetchingDomains) refreshDomains()
                if (!quiet || (changed || previousNote != note) && grid.isAttachedToWindow) render()
            }
        }
    }

    /** 接著拿下一批我的劃線 */
    private fun loadMine() {
        val offset = mine?.length() ?: return
        // 清單已經畫著：只換清單，正在打字的搜尋框不動
        fun again() { if (offset > 0 && mineList?.isAttachedToWindow == true) fillMine() else render() }
        mineMore = false; mineNote = "載入中…"; wait("mine"); again()
        load.execute {
            val j = JSONObject(NativeNook.mine(offset.toLong()))
            ui.post {
                val m = mine ?: return@post
                if (isDestroyed || !signedIn || m.length() != offset) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                val got = j.optJSONArray("items")
                if (got != null) {
                    for (i in 0 until got.length()) m.put(got.get(i))
                    mineMore = j.optBoolean("more")
                    mineNote = if (m.length() == 0) "還沒有劃線" else null
                } else { mineNote = "拿不到劃線：" + j.optString("error"); mineMore = true }
                again()
            }
        }
    }

    /** 放上書封（沒有圖的先畫字封面）；has：後端說有封面才去拿 */
    internal fun showCover(v: Cover, b: JSONObject, has: Boolean) {
        val id = b.optLong("id")
        v.words(id, b.optString("title"), str(b, "author"))
        val pic = covers[id]
        if (pic == null) v.setImageDrawable(null) else v.setImageBitmap(pic)
        if (has && !covers.containsKey(id)) loadCover(id)
    }

    /** 細的進度條：0～1 */
    internal fun progress(f: Double) = ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
        max = 1000; progress = (f * 1000).roundToInt(); minimumHeight = 0
        progressDrawable = LayerDrawable(arrayOf(round(2, tone("sel")), ClipDrawable(round(2, col(R.color.accent)), Gravity.START, ClipDrawable.HORIZONTAL))).apply {
            setId(0, android.R.id.background); setId(1, android.R.id.progress)
        }
    }

    private class Cell(val cover: Cover, val title: TextView, val sub: TextView, val step: TextView, val wiki: TextView, val wikiTap: View)

    /** 徽章的字（同電腦版）：「W ✓」寫 Wiki、「W 33%」寫 Wiki 33% */
    internal fun wikiWords(s: String) = "Wiki" + when (val x = s.removePrefix("W ")) { "✓" -> ""; "✗" -> " 沒整理成"; else -> " $x" }

    /** 一排 cols 本；最後一排不滿的格子藏起來（INVISIBLE 才會佔位、寬度跟上一排一樣） */
    private inner class ShelfAdapter : BaseAdapter() {
        override fun getCount() = (books.length() + cols - 1) / cols
        override fun getItem(i: Int) = i
        override fun getItemId(i: Int) = i.toLong()

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val row = (old as? LinearLayout)?.takeIf { it.childCount == cols } ?: LinearLayout(this@NookActivity).apply {
                setPadding(dp(16), 0, dp(16), dp(20))
                repeat(cols) { k -> addView(cell(), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { if (k > 0) leftMargin = dp(12) }) }
            }
            for (k in 0 until cols) bind(row.getChildAt(k), i * cols + k)
            return row
        }

        private fun cell() = LinearLayout(this@NookActivity).apply {
            orientation = LinearLayout.VERTICAL
            val cover = Cover(this@NookActivity)
            val title = text("", 14f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(8), 0, 0) }
            val sub = text("", 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
            // 排進 Wiki 的：前面還有幾件、已寫幾頁
            val step = text("", 12f, col(R.color.muted)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END }
            val wiki = coverTag()
            // 徽章很小：外面多包一圈才點得到
            val tap = FrameLayout(context).apply { setPadding(dp(16), dp(16), dp(6), dp(6)); addView(wiki) }
            addView(FrameLayout(context).apply { addView(cover); addView(tap, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.END)) })
            addView(title); addView(sub); addView(step)
            foreground = bookFeedback(IN_R)
            tag = Cell(cover, title, sub, step, wiki, tap)
        }

        private fun bind(v: View, i: Int) {
            if (i >= books.length()) { v.visibility = View.INVISIBLE; v.setOnClickListener(null); return }
            v.visibility = View.VISIBLE
            val c = v.tag as Cell
            val b = books.getJSONObject(i)
            c.title.text = b.optString("title")
            c.sub.text = listOfNotNull(
                b.optString("kind").takeIf { it.isNotEmpty() && it != "null" }?.uppercase() ?: "App 開不了",
                when { b.optBoolean("done") -> "讀完"; b.isNull("percent") -> null; else -> "讀到 ${b.optDouble("percent").roundToInt()}%" },
            ).joinToString(" · ")
            c.step.text = str(b, "step") ?: ""; c.step.visibility = if (c.step.text.isEmpty()) View.GONE else View.VISIBLE
            showCover(c.cover, b, true)
            // Wiki 徽章：整理好的點了開 wiki 那一頁
            val badge = str(b, "wiki"); val page = str(b, "page")
            c.wikiTap.visibility = if (badge == null) View.GONE else View.VISIBLE
            c.wiki.text = badge?.let(::wikiWords)
            c.wiki.alpha = if (page != null) 1f else .75f
            c.wikiTap.setOnClickListener(page?.let { p -> View.OnClickListener { openWikiTab(p) } })
            c.wikiTap.isClickable = page != null // 還沒整理好的照樣點到書
            c.wikiTap.contentDescription = listOfNotNull(if (page != null) "開 Wiki 頁" else "Wiki $badge", str(b, "routed")).joinToString("，")
            v.contentDescription = c.title.text
            v.setOnClickListener { openBook(b) }
            // 長按：下載原檔（同桌面書架右邊那顆）
            v.setOnLongClickListener { bookMenu(it, b); true }
        }
    }

    /** 疊在封面角落的小字（Wiki 徽章、策展分數） */
    internal fun coverTag() = text("", 11f, Color.WHITE).apply { setPadding(dp(6), dp(2), dp(6), dp(2)); background = round(5, 0xA8000000.toInt()) }

    /** 解成寬 480 左右就好；又長又窄的（高超過 2880）也要縮，不然一張就吃掉幾十 MB（資安審查建議） */
    internal fun shrink(b: ByteArray): Bitmap? {
        val o = BitmapFactory.Options().apply { inJustDecodeBounds = true }
        BitmapFactory.decodeByteArray(b, 0, b.size, o)
        var s = 1
        while (o.outWidth / (s * 2) >= 480 || o.outHeight / s > 2880) s *= 2
        return BitmapFactory.decodeByteArray(b, 0, b.size, BitmapFactory.Options().apply { inSampleSize = s })
    }

    private fun loadCover(id: Long) {
        covers[id] = null
        pics.execute {
            val bytes = NativeNook.cover(id)
            val pic = bytes?.let { shrink(it) }
            ui.post {
                if (!isDestroyed && pic != null && covers.containsKey(id)) {
                    covers[id] = pic; adapter.notifyDataSetChanged(); library.books.notifyDataSetChanged()
                    // 繼續閱讀那排是一般 View，封面到了要重填
                    if ((0 until resume.length()).any { resume.optJSONObject(it)?.optLong("id") == id }) fillResume()
                }
            }
        }
    }

    // ---- 閱讀器 ----

    /** 書架上這本（找書匯入完要直接打開）；不在書架上回 null */
    internal fun shelfBook(id: Long): JSONObject? = (0 until books.length()).map { books.getJSONObject(it) }.firstOrNull { id > 0 && it.optLong("id") == id }

    /** 從別的分頁（教室、Wiki、搜尋、熱門）開書：切到館藏開，關書回原來那一頁 */
    internal fun openBookTab(b: JSONObject, from: String? = null) {
        val t = tab
        if (b.optString("kind") !in listOf("pdf", "epub")) return openBook(b, from) // 開不了：說一聲，留在原來那一頁
        goTab(0)
        openBook(b, from)
        if (reading != null && t != 0) bookTab = t
    }

    internal fun openBook(b: JSONObject, from: String? = null, retry: Boolean = false) {
        val kind = b.optString("kind").takeIf { it == "pdf" || it == "epub" } ?: return toast(if (b.has("save")) "App 只能開 PDF 和 EPUB；長按這本可以下載原檔，用別的 App 開" else "這本不是 PDF 或 EPUB，App 還開不了")
        val id = b.getLong("id")
        reading = b; readFrom = from; readNote = OPENING
        // 回到同一本沿用下載，明確按重試才換一筆，舊的進度和結果都不再畫。
        if (!retry && fetching.containsKey(id)) { render(); return }
        val pending = BookFetch()
        fetching[id] = pending
        render()
        ui.postDelayed(object : Runnable {
            override fun run() {
                if (isDestroyed || fetching[id] !== pending) return
                if (reading?.optLong("id") == id && readNote == OPENING) {
                    val progress = NativeNook.fetchProgress(id)?.let { JSONObject(it) }
                    val slow = progress?.optBoolean("stalled") ?: (SystemClock.elapsedRealtime() - pending.start >= SLOW)
                    pending.line = progress?.optString("line") ?: if (slow) "比平常久，還在打開…" else OPENING
                    if (pending.slow != slow) { pending.slow = slow; refresh() }
                    else openLine?.text = pending.line
                }
                ui.postDelayed(this, 500)
            }
        }, 500)
        fetch.execute {
            // 排隊時可能又按了重試，只讓同一本書最後一次排的開始下載。
            if (fetching[id] !== pending) return@execute
            val j = JSONObject(NativeNook.fetchBook(id, kind))
            ui.post {
                if (fetching[id] !== pending) return@post
                fetching -= id
                if (isDestroyed || reading?.optLong("id") != id) return@post
                when {
                    j.optBoolean("login") -> signOut("登入過期了，請重新登入")
                    // 關掉再開接回來的這本已經不在了：回書架
                    j.optBoolean("gone") && bookBack == id -> { closeBook(); toast("上次那本書打不開了：" + j.optString("error")) }
                    j.has("error") -> { readNote = j.optString("error"); render() }
                    else -> {
                        if (pending.slow) refresh()
                        openFetched(id, kind)
                    }
                }
            }
        }
    }

    /** 書檔在這支手機上了：拿位置、劃線，載進閱讀器 */
    private fun openFetched(id: Long, kind: String) {
        val from = readFrom
        val b = reading ?: return
        net.execute {
            val j = JSONObject(NativeNook.openBook(id, kind, from))
            ui.post {
                if (isDestroyed || reading?.optLong("id") != id) return@post
                when {
                    j.has("url") -> {
                        readNote = null
                        bookUrl = j.getString("url") + "&title=" + Uri.encode(b.optString("title").take(300))
                        val w = web
                        render()
                        w?.loadUrl(bookUrl)
                        if (!j.isNull("note")) toast(j.getString("note"))
                    }
                    j.optBoolean("login") -> signOut("登入過期了，請重新登入")
                    else -> { readNote = j.optString("error"); render() }
                }
            }
        }
    }

    private fun closeBook() {
        ui.removeCallbacks(flushLater)
        reading = null; readNote = null; readFull = false; bookBack = null
        if (bookTab >= 0) { // 走 goTab：記下最後一頁、那一頁進場要做的照做（審查 66b13d1）
            val nf = natFrom; val left = natLeft
            goTab(bookTab)
            natFrom = nf; natLeft = left // 回 Natasha 時，她的返回、「畫面上的字」仍是開書前的那一頁，不是館藏、剛關掉的書
        }
        web?.loadUrl("about:blank")
        net.execute { NativeNook.closeBook()?.let { Log.w(TAG, "進度沒存到：$it") } }
        render()
        loadShelf() // 同一條 net 執行緒，排在存進度後面，書架的 % 和繼續閱讀才會更新
    }

    /** 系統列跟著閱讀器全螢幕藏起來；滑邊緣暫時叫出來（不切回一般） */
    private var barsHidden = false
    private fun syncFull(want: Boolean) {
        if (want == barsHidden) return
        barsHidden = want
        val c = window.insetsController ?: return
        if (want) {
            c.systemBarsBehavior = WindowInsetsController.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            c.hide(WindowInsets.Type.systemBars())
        } else c.show(WindowInsets.Type.systemBars())
    }

    /** 這本的劃線、筆記存成 .md：內容 Rust 組（同電腦版），存到哪讓使用者在系統的檔案選擇器挑 */
    private fun exportNotes() {
        val title = reading?.optString("title") ?: return
        val now = java.text.SimpleDateFormat("yyyy-MM-dd HH:mm", java.util.Locale.ROOT).format(java.util.Date())
        val j = JSONObject(NativeNook.notesExport(title, now))
        val md = j.optString("md").takeIf { j.has("md") } ?: return toast(j.optString("error"))
        exportFile.writeText(md)
        val pick = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType("text/markdown").putExtra(Intent.EXTRA_TITLE, j.optString("name"))
        try {
            @Suppress("DEPRECATION") startActivityForResult(pick, REQ_EXPORT)
        } catch (e: android.content.ActivityNotFoundException) {
            exportFile.delete(); toast("這支手機沒有可以存檔的地方")
        }
    }

    /** 正在看圖書館（沒開書、App 在前面） */
    internal fun libraryVisible() = shown && tab == 0 && reading == null

    /** 選單裡只看、不能按的那行：淡色（系統不會自己變淡） */
    private fun faint(s: String) = android.text.SpannableString(s).apply { setSpan(android.text.style.ForegroundColorSpan(col(R.color.muted)), 0, length, 0) }

    /** 書架長按、圖書館「⋯」：b 是 book_json 那幾欄；沒有 save 就是沒有書檔 */
    internal fun bookMenu(at: View, b: JSONObject) = android.widget.PopupMenu(this, at).run {
        // 派給哪一科整理（同館藏 › 原始碼那一行）：只看，不能按
        str(b, "routed")?.let { menu.add(faint(it)).isEnabled = false }
        if (str(b, "save") != null) menu.add("下載原檔").setOnMenuItemClickListener { saveBook(b); true }
        if (b.optBoolean("ingest")) menu.add("整理到 Wiki").setOnMenuItemClickListener { ingestBook(b.getLong("id")); true }
        str(b, "page")?.let { p -> menu.add("開 Wiki 那一頁").setOnMenuItemClickListener { openWikiTab(p); true } }
        show()
    }

    /** 書架的「整理到 Wiki」（#769，同桌面）：排進去後重拿書單，W 徽章照常輪詢 */
    private fun ingestBook(id: Long) {
        toast("排進 Wiki 整理…")
        net.execute {
            val j = JSONObject(NativeNook.bookIngest(id))
            ui.post {
                if (isDestroyed || !signedIn) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (j.has("error")) return@post toast(j.getString("error"))
                loadShelf(true)
                library.poll() // 圖書館也有這本：徽章一起換
            }
        }
    }

    /** 下載原檔：先問存在哪（系統的「存到哪」），檔名同桌面 */
    private fun saveBook(b: JSONObject) {
        val name = b.optString("save").ifEmpty { b.optString("title") }
        val mime = android.webkit.MimeTypeMap.getSingleton().getMimeTypeFromExtension(name.substringAfterLast('.', "").lowercase()) ?: "application/octet-stream"
        saveBookOf = b
        val pick = Intent(Intent.ACTION_CREATE_DOCUMENT).addCategory(Intent.CATEGORY_OPENABLE).setType(mime).putExtra(Intent.EXTRA_TITLE, name)
        try {
            @Suppress("DEPRECATION") startActivityForResult(pick, REQ_SAVE_BOOK)
        } catch (e: android.content.ActivityNotFoundException) {
            saveBookOf = null; toast("這支手機沒有可以存檔的地方")
        }
    }

    /** 先存進 App 的暫存檔（nook-core 邊下邊限大小），再抄進選的位置；暫存檔一定刪 */
    private fun saveBookTo(b: JSONObject, uri: android.net.Uri) {
        val id = b.getLong("id")
        toast("下載中…")
        fetch.execute {
            val tmp = java.io.File(cacheDir, "save-$id-${System.nanoTime()}") // 同一本存兩次也不會撞
            val why = try {
                val j = JSONObject(NativeNook.saveBook(id, tmp.path))
                if (j.has("error")) j.optString("error")
                else {
                    val out = contentResolver.openOutputStream(uri, "wt") ?: throw java.io.IOException("開不了選的位置")
                    out.use { o -> tmp.inputStream().use { it.copyTo(o) } }
                    null
                }
            } catch (e: Exception) { "存不進去：${e.message}" } finally { tmp.delete() }
            if (why != null) dropIfEmpty(uri)
            val name = if (why == null) docName(uri) ?: b.optString("save") else null
            ui.post { if (!isDestroyed) toast(why ?: "已存成 $name") }
        }
    }

    /** 存檔失敗時把剛建的空檔刪掉；有內容的不動（選檔畫面可以點既有的檔覆蓋，失敗時舊檔還在，不能刪） */
    private fun dropIfEmpty(uri: android.net.Uri) = runCatching {
        contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.SIZE), null, null, null)?.use { c ->
            if (c.moveToFirst() && !c.isNull(0) && c.getLong(0) == 0L) android.provider.DocumentsContract.deleteDocument(contentResolver, uri)
        }
    }

    /** 使用者在選檔畫面最後取的檔名（可能改過預設的） */
    private fun docName(uri: android.net.Uri) = runCatching {
        contentResolver.query(uri, arrayOf(android.provider.OpenableColumns.DISPLAY_NAME), null, null, null)?.use { c -> if (c.moveToFirst()) c.getString(0) else null }
    }.getOrNull()

    @Deprecated("只用在匯出筆記、下載原檔選存檔位置、附圖、選模型檔")
    override fun onActivityResult(req: Int, code: Int, data: Intent?) {
        @Suppress("DEPRECATION") super.onActivityResult(req, code, data)
        if (req == Pictures.REQ_PICK || req == Pictures.REQ_PHOTO) return pictures.back(req, code, data)
        if (req == LlmRun.REQ_PICK) return llm.back(code, data)
        if (req == Upload.REQ_PICK) return upload.back(code, data)
        if (req == REQ_SAVE_BOOK) {
            val b = saveBookOf.also { saveBookOf = null } ?: return
            data?.data?.takeIf { code == RESULT_OK }?.let { saveBookTo(b, it) }
            return
        }
        if (req != REQ_EXPORT) return
        val f = exportFile
        val uri = data?.data?.takeIf { code == RESULT_OK } ?: return run { f.delete() }
        net.execute {
            val ok = runCatching { val md = f.readBytes(); contentResolver.openOutputStream(uri, "wt")?.use { it.write(md) } != null }.getOrDefault(false)
            f.delete()
            if (!ok) dropIfEmpty(uri)
            ui.post { if (!isDestroyed) toast(if (ok) "筆記存好了" else "筆記沒存到") }
        }
    }

    /** 選的那段會被浮著的 Natasha 蓋住：書頁往上移到剛好看得到，選的第一行不推出去（橫放只剩一小截）。
     *  移上來時頁尾的進度條先收起來，下面空出來的塗成頁面的底色，看起來還是同一頁 */
    private fun webClear() {
        if (!natSheet) return
        // 選的那段在哪、頁面底色都問頁面：[上緣, 下緣, r, g, b]
        web?.evaluateJavascript("window.nook.lift(true)") { got ->
            val w = web ?: return@evaluateJavascript
            val box = w.parent as? View ?: return@evaluateJavascript
            val main = box.parent as? View ?: return@evaluateJavascript
            val at = runCatching { JSONArray(got).let { a -> List(5) { a.getDouble(it) } } }.getOrNull()
            if (at == null || !natSheet) return@evaluateJavascript webDown()
            val d = resources.displayMetrics.density
            val low = main.height * (1 - natTall) - box.top
            webUp = (at[1].toFloat() * d + dp(24) - low).coerceAtMost(at[0].toFloat() * d - dp(24)).coerceAtLeast(0f)
            if (webUp == 0f) return@evaluateJavascript webDown()
            webTail = Color.rgb(at[2].toInt(), at[3].toInt(), at[4].toInt())
            box.setBackgroundColor(webTail)
            webHold = SystemClock.uptimeMillis() + 3000
            w.translationY = -webUp
        }
    }

    /** 書頁放回原來的地方 */
    private fun webDown() {
        webUp = 0f; webTail = Color.TRANSPARENT
        val w = web ?: return
        w.translationY = 0f
        w.evaluateJavascript("window.nook&&window.nook.lift(false)", null)
    }

    /** 等 1.5 秒沒再翻頁才送位置（跟桌面一樣） */
    private val flushLater = Runnable { flushRead() }

    /** 送出讀到哪；後端有更前一次的位置、這次的不存時說一聲。沒送成的 Rust 記在這台，之後補送 */
    private fun flushRead() = net.execute {
        val j = JSONObject(NativeNook.flush() ?: return@execute)
        if (j.has("note")) ui.post { if (!isDestroyed && reading != null) toast(j.getString("note")) }
        else Log.w(TAG, "進度沒存到：$j")
    }

    /** 閱讀器主頁送來的訊息（Reader 已確認來源）；白名單檢查、存回後端都在 Rust */
    private fun onPage(body: String) {
        val id = reading?.optLong("id") ?: return
        net.execute {
            val r = NativeNook.message(body) ?: run {
                Log.w(TAG, "丟掉不認得的訊息（${body.length} 字）")
                return@execute
            }
            val j = JSONObject(r)
            ui.post {
                if (isDestroyed || reading?.optLong("id") != id) return@post
                j.optString("eval").takeIf { it.isNotEmpty() }?.let { web?.evaluateJavascript(it, null) }
                if (j.optBoolean("later")) { if (webUp > 0 && SystemClock.uptimeMillis() > webHold) webDown(); ui.removeCallbacks(flushLater); ui.postDelayed(flushLater, 1500) }
                // 工具列的「講解」：選的字 Rust 記著，跟著這句一起送
                if (j.has("explain")) { natGo(); ui.post(::webClear); natAsk(j.getString("explain")) }
                if (j.has("wiki")) openWikiTab(j.optString("wiki"))
                when (j.optString("full")) {
                    "toggle" -> { readFull = !readFull; render() }
                    "leave" -> if (readFull) { readFull = false; render() }
                }
                if (j.optBoolean("export")) exportNotes()
                if (j.optBoolean("login")) signOut("登入過期了，請重新登入")
                else j.optString("error").takeIf { it.isNotEmpty() }?.let { toast(it) }
            }
        }
    }

    // ---- 影音（第 3 步）：跟網頁、桌面同一支 /knowledge/video_assets；續播、存位置、循環的規則在 nook-core，播放在 PlayerService ----

    /** 跟 nook_core::media::clock 一樣：1:05、1:02:03 */
    private fun clock(ms: Long): String {
        val s = ms.coerceAtLeast(0) / 1000
        val (h, m, x) = Triple(s / 3600, s / 60 % 60, s % 60)
        return if (h > 0) "%d:%02d:%02d".format(h, m, x) else "%d:%02d".format(m, x)
    }

    private var mediaAsks = 0
    private var mediaGot = 0

    /** quiet：只換徽章，不出「載入中」；after：排在存位置後面（剛關掉一集，清單的聽到幾 % 才是新的） */
    private fun loadMedia(quiet: Boolean = false, after: Boolean = false) {
        ui.removeCallbacks(pollMedia)
        val n = ++mediaAsks
        if (!quiet) { thumbBad.clear(); mediaNote = "載入中…"; wait("media"); render() }
        if (media == null) load.execute {
            val old = JSONObject(NativeNook.last("media", null, 0f))
            ui.post {
                if (isDestroyed || !signedIn || !old.has("items") || media != null || n != mediaAsks) return@post
                media = old; pickMedia()
                if (tab == 1 && ep == null && reading == null) refresh()
            }
        }
        (if (after) net else load).execute {
            val j = JSONObject(NativeNook.mediaList())
            ui.post {
                if (isDestroyed || !signedIn || n < mediaGot) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                val items = j.optJSONArray("items")
                if (items != null) {
                    // 背景重拿（quiet）不清「沒成功」這類提示，只清上次拿不到清單的、還在等的
                    mediaGot = n
                    media = j; mediaNote = if (items.length() == 0) "還沒有影音" else mediaNote?.takeIf { quiet && !it.startsWith("拿不到影音") && it != "載入中…" }
                    // 上次選的來源或分類不見了就回全部
                    if (mediaSrc != null && j.optJSONObject("cats")?.has(mediaSrc) != true) { mediaSrc = null; mediaCat = null }
                    if (mediaCat != null && j.optJSONObject("cats")?.optJSONArray(mediaSrc)?.let { a -> (0 until a.length()).any { a.optString(it) == mediaCat } } != true) mediaCat = null
                } else if (!quiet) mediaNote = "拿不到影音：" + j.optString("error") + if (media != null) "，先看上次的內容" else ""
                pickMedia()
                if (tab == 1 && ep == null && reading == null) refresh() // 看不到清單時不重畫
                find.refresh() // 搜尋開著：影音到了，列表跟著多
                // 有集在排隊、整理中：隔 20 秒重拿，徽章才會動（同網頁）
                if (media?.optBoolean("busy") == true) ui.postDelayed(pollMedia, 20_000)
            }
        }
    }

    /** 選集員建議的「開始」「不要」、整理進 wiki；做完重拿清單 */
    private fun wikiAct(what: String, id: String) {
        mediaNote = "送出中…"; render()
        net.execute {
            val j = NativeNook.mediaWiki(what, id)?.let { JSONObject(it) }
            ui.post {
                if (isDestroyed || !signedIn) return@post
                if (j?.optBoolean("login") == true) return@post signOut("登入過期了，請重新登入")
                if (j == null) return@post loadMedia()
                mediaNote = j.optString("error"); render()
            }
        }
    }

    /** 一集的「⋯」（網址 nook-core 濾過，只有 http、https）：開原網頁、整理進 wiki、開 wiki 那一頁 */
    private fun episodeMenu(at: View, a: JSONObject) = android.widget.PopupMenu(this, at).run {
        str(a, "routed")?.let { menu.add(faint(it)).isEnabled = false }
        str(a, "web")?.let { u -> menu.add("開原網頁").setOnMenuItemClickListener { browse(u); true } }
        if (a.optBoolean("can")) menu.add("整理進 wiki").setOnMenuItemClickListener { wikiAct("ingest", a.optString("id")); true }
        str(a, "page")?.let { p -> menu.add("開 wiki 那一頁").setOnMenuItemClickListener { openWikiTab(p); true } }
        show()
    }

    /** 播客來源設定（同桌面 podcast.rs，規則在 nook_core::podcast）：開關、每次抓幾集；新增、刪除、立刻收集到網頁做。每次開都重拿 */
    private fun openPodcasts() {
        val rows = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        val web = button("到網頁管理", false) {}.apply { visibility = View.GONE }
        val foot = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(0, dp(12), 0, 0) }
        val box = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL; setPadding(dp(20), dp(8), dp(20), dp(8)) }
        val dlg = android.app.AlertDialog.Builder(this).setTitle("播客來源").setView(ScrollView(this).apply { addView(box) })
            .setPositiveButton("關閉", null)
            // 集數打到一半就關：照樣送出（輸入框離開焦點時送）
            .setOnDismissListener { rows.findFocus()?.clearFocus() }
            .create()
        podDlg = dlg
        // 背景做完才畫；關掉了就不畫
        fun run(work: () -> String, on: java.util.concurrent.Executor = net, then: (JSONObject) -> Unit) = on.execute {
            val j = JSONObject(work())
            ui.post {
                if (isDestroyed || !signedIn || !dlg.isShowing) return@post
                if (j.optBoolean("login")) signOut("登入過期了，請重新登入") else then(j)
            }
        }
        val notes = HashMap<Long, String>()
        lateinit var load: () -> Unit
        var asks = 0
        fun tell(s: String, quiet: Boolean = false) { foot.removeAllViews(); foot.addView(say("pod", s, quiet) { load() }) }
        // 成功、失敗都重拿：開關和集數才會是後端現在的樣子
        fun act(id: Long, what: String, n: Long) = run({ NativeNook.podcastDo(id, what, n) }) { j ->
            val e = str(j, "error")
            if (e != null) notes[id] = e else notes.remove(id)
            load()
        }
        fun row(s: JSONObject) = LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(0, dp(16), 0, 0)
            val id = s.optLong("id"); val name = s.optString("name"); val limit = s.optLong("limit")
            addView(android.widget.Switch(context).apply {
                text = name + if (s.optBoolean("ads")) "（含廣告）" else ""
                textSize = 16f; setTextColor(col(R.color.fg)); minHeight = dp(48)
                isChecked = s.optBoolean("on")
                setOnCheckedChangeListener { _, on -> act(id, "on", if (on) 1 else 0) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
            addView(text(notes[id] ?: s.optString("line"), 12f, col(if (id in notes || s.optBoolean("bad")) R.color.bad else R.color.muted)))
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(text("每次", 14f, col(R.color.muted)))
                addView(EditText(context).apply {
                    setText("$limit"); contentDescription = "$name 每次抓幾集"
                    isSingleLine = true; inputType = android.text.InputType.TYPE_CLASS_NUMBER
                    imeOptions = EditorInfo.IME_ACTION_DONE or EditorInfo.IME_FLAG_NO_EXTRACT_UI
                    setTextColor(col(R.color.fg)); gravity = Gravity.CENTER; setSelectAllOnFocus(true)
                    setOnEditorActionListener { v, _, _ -> v.clearFocus(); false }
                    setOnFocusChangeListener { _, on ->
                        // 整數、1–30、有變才送，不然彈回原值（同 podcast::parse_limit）
                        if (!on) text.toString().toLongOrNull()?.takeIf { it in 1..30 && it != limit }?.let { act(id, "limit", it) } ?: setText("$limit")
                    }
                }, LinearLayout.LayoutParams(dp(64), dp(48)))
                addView(text("集", 14f, col(R.color.muted)))
            })
        }
        load = {
            val n = ++asks
            wait("pod")
            tell("載入中…", rows.childCount > 0)
            run({ NativeNook.podcasts() }, this.load) { j ->
                if (n != asks) return@run
                rows.removeAllViews()
                val l = j.optJSONArray("items") ?: JSONArray()
                for (i in 0 until l.length()) rows.addView(row(l.getJSONObject(i)))
                tell(str(j, "error")?.let { "拿不到播客來源：$it" } ?: j.optString("foot"))
                str(j, "web")?.let { p -> web.visibility = View.VISIBLE; web.setOnClickListener { browse(site + p) } }
            }
        }
        listOf(rows, foot, web).forEach { box.addView(it, LinearLayout.LayoutParams(if (it === web) WRAP_CONTENT else MATCH_PARENT, WRAP_CONTENT)) }
        dlg.show()
        load()
    }

    /** 照來源、分類、搜尋的字篩（同 nook_core::media::pick：每個字都要在片名或來源名裡） */
    private fun pickMedia() {
        val all = media?.optJSONArray("items") ?: JSONArray()
        val heard = if (mediaSrc == ":heard") media?.optJSONArray("heard") ?: JSONArray() else null
        val words = mediaQ().lowercase().split(' ', '\n', '\t', '\u3000').filter { it.isNotEmpty() }
        epShown = JSONArray()
        for (i in 0 until (heard ?: all).length()) all.optJSONObject(heard?.optInt(i) ?: i)?.let { a ->
            if (heard == null && mediaSrc != null && a.optString("source") != mediaSrc) return@let
            if (mediaCat != null && str(a, "category") != mediaCat) return@let
            val text = if (words.isEmpty()) "" else (a.optString("title") + "\n" + a.optString("label")).lowercase()
            if (words.all { it in text }) epShown.put(a)
        }
        epAdapter.notifyDataSetChanged()
        mediaFound()
    }

    private fun mediaQ() = mediaBox.text?.toString().orEmpty().trim()

    /** 在找東西：上面只留幾集符合；重畫整頁會收掉鍵盤，所以只改這兩塊 */
    private fun mediaFound() {
        val on = mediaQ().isNotEmpty()
        epMore?.visibility = if (on) View.GONE else View.VISIBLE
        epFound?.apply {
            visibility = if (on) View.VISIBLE else View.GONE
            text = if (epShown.length() == 0) "沒有符合的影音" else "${epShown.length()} 集"
        }
    }

    /** 接上 PlayerService（第一次會把服務帶起來） */
    internal fun withCtl(then: (MediaController) -> Unit) {
        ctl?.let { return then(it) }
        val f = ctlWait ?: MediaController.Builder(this, SessionToken(this, ComponentName(this, PlayerService::class.java)))
            .buildAsync().also { ctlWait = it }
        f.addListener({
            if (ctlWait !== f || isDestroyed) return@addListener
            val c = ctl ?: runCatching { f.get() }.getOrNull()?.also { it.addListener(ctlListener); ctl = it } ?: return@addListener
            then(c)
        }, mainExecutor)
    }

    private val ctlListener = object : Player.Listener {
        override fun onEvents(p: Player, ev: Player.Events) = syncControls()
    }

    /** Wiki 每日複習的「去單字庫複習」；影音正在播一集的先收起來 */
    internal fun openWords() { if (ep != null) closeEpisode(); words.mine(); goTab(1); setStudy(2) }

    /** 單字庫「跳回那集」：從那句開始播 */
    internal fun openAt(id: String, title: String, ms: Long) = openEpisode(JSONObject().put("id", id).put("title", title), ms)

    // 單字庫小卡要的：停、接著播、現在的速度，和字幕那列在哪
    internal val playing get() = ctl?.isPlaying == true
    internal val speed get() = ctl?.playbackParameters?.speed ?: 1f
    internal fun pausePlay() { ctl?.pause() }
    internal fun playOn() { ctl?.play() }
    internal fun quietHer() { hushWiki(); if (natSpeaker.isInitialized()) speaker.stop() }
    internal fun cuesChanged() { cueAdapter.notifyDataSetChanged(); fillSaved() }

    /** 第 i 句那行字；沒畫出來是 null */
    internal fun cueLine(i: Int): TextView? {
        if (ep == null || !cueList.isAttachedToWindow) return null
        val v = cueList.getChildAt(i + cueList.headerViewsCount - cueList.firstVisiblePosition) ?: return null
        return (v.tag as? CueRow ?: (v as? ViewGroup)?.getChildAt(0)?.tag as? CueRow)?.line
    }

    /** 小卡蓋在字幕上（null 是收起來了）：清單下面留出這麼高，那句捲到小卡上面 */
    internal fun cueRoom(card: View?) {
        val top = card?.let { IntArray(2).also(it::getLocationInWindow)[1] }
        val bottom = IntArray(2).also(cueList::getLocationInWindow)[1] + cueList.height
        val pad = dp(16) + if (top == null) 0 else maxOf(0, bottom - top)
        if (cueList.paddingBottom != pad) cueList.setPadding(0, 0, 0, pad)
        val i = if (top == null || curCue < 0) return else curCue
        val v = cueLine(i) ?: return cueList.setSelectionFromTop(i + cueList.headerViewsCount, dp(8))
        val low = IntArray(2).also(v::getLocationInWindow)[1] + v.height + dp(12)
        val high = low - v.height - dp(24) - (bottom - cueList.height)
        if (low > top!!) cueList.smoothScrollBy(low - top, 200) else if (high < 0) cueList.smoothScrollBy(high, 200)
    }

    /** 下面那條提示離底部多遠：播放時在控制的上面 */
    internal fun barRoom() = playDock?.takeIf { it.isAttachedToWindow && it.height > 0 }?.let { d -> IntArray(2).also(root::getLocationInWindow)[1] + root.height - IntArray(2).also(d::getLocationInWindow)[1] } ?: bottomInset
    private var playDock: View? = null

    /** 從別頁（教室）開一集；先開再切分頁，才不用等清單 */
    internal fun openVideo(id: String, title: String) { if (reading != null) closeBook(); openEpisode(JSONObject().put("id", id).put("title", title)); goTab(1) }

    /**
     * Natasha 回答裡點回原處的連結（#778）：哪一種、哪裡由 Rust 拆（nook_core::spot）。
     * 書開到那頁、影音跳到那秒、晶片亮那行；不是這幾種回 false
     */
    internal fun openSpot(url: String): Boolean {
        val j = JSONObject(NativeNook.spot(url))
        when {
            j.has("wiki") -> openWikiTab(j.getString("wiki"))
            j.has("book") -> {
                val id = j.getLong("book")
                val b = shelfBook(id)
                val kind = str(j, "kind")
                if (b == null && kind == null) { toast("書架上沒有這本書"); return true }
                // 書架上的格式跟連結的位置對不上（頁碼給了 EPUB）：開在上次讀到的地方。原句沒有格式，哪種書都找
                val from = str(j, "from")?.takeIf { b == null || kind == null || b.optString("kind") == kind }
                openBookTab(b ?: JSONObject().put("id", id).put("title", "").put("kind", kind), from)
            }
            j.has("media") -> {
                val id = j.getString("media")
                val ms = j.optLong("ms", -1)
                if (reading != null) closeBook() // 書開著時畫面一直是書，切了分頁也看不到
                if (tab != 1) goTab(1) // 已經在影音頁（字幕下面的講解點的）：再切一次會捲回最上面
                if (ep?.optString("id") == id && ep?.has("url") == true) { if (ms >= 0) { closeTalk(); cueFollow = true; playFrom(ms) } }
                else openEpisode(JSONObject().put("id", id).put("title", ""), ms)
            }
            j.has("design") -> { if (reading != null) closeBook(); goTab(Chip.TAB); chip.openAt(j.getString("design"), j.getString("file"), j.optInt("line"), str(j, "time"), str(j, "sig")) }
            else -> return false
        }
        return true
    }

    /** at：從哪裡播（ms），-1 是上次的位置；hold：打開但停著 */
    private fun openEpisode(a: JSONObject, at: Long = -1, hold: Boolean = false) {
        val id = a.optString("id")
        // 正在播別集（教室開影片、再試一次）：先停、先存位置；net 是單一執行緒，存完才開新的。開失敗也不會留著舊的在背景播
        words.stopClip(); stopEpisode()
        ep = JSONObject().put("id", id).put("title", a.optString("title")); epNote = "打開中…"
        curCue = -1; loopNow = JSONObject(); mode = 0; syncShadow(); lessonOn = false; lessonPics.clear()
        askedClear()
        cueFollow = true; cueList.setSelection(0)
        render()
        val mine = ep
        ui.postDelayed({ if (ep === mine && epNote == "打開中…" && !isDestroyed) { epNote = "比平常久，還在打開…"; render() } }, SLOW)
        net.execute {
            val j = JSONObject(NativeNook.mediaOpen(id))
            ui.post {
                if (isDestroyed || ep?.optString("id") != id || ep?.has("url") == true) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (!j.has("url")) {
                    ep = null; mediaNote = j.optString("error"); render()
                    if (media == null) loadMedia(quiet = true) // 從教室直接開的，清單還沒拿過；quiet 才留得住錯誤那句
                    return@post
                }
                if (at >= 0) j.put("start", at)
                ep = j; epNote = null; zhOne = -1
                cueAdapter.notifyDataSetChanged()
                render()
                askedLoad() // 拿不到就沒記號，不擋播放
                withCtl { c -> if (ep === j) play(c, j, hold = hold) }
            }
        }
    }

    private fun play(c: MediaController, j: JSONObject, url: String = j.getString("url"), at: Long = j.optLong("start"), hold: Boolean = false) {
        val meta = MediaMetadata.Builder().setTitle(j.optString("title")).setArtist(j.optString("source")).build()
        c.setMediaItem(MediaItem.Builder().setMediaId(j.getString("id")).setUri(url).setMediaMetadata(meta).build(), at)
        c.prepare()
        if (hold) syncControls() else c.play()
    }

    /** 回清單：不播了，位置先存（跟桌面一樣），清單重拿（聽到幾 % 會變） */
    private fun closeEpisode() {
        stopEpisode()
        ep = null; epNote = null; curCue = -1; mode = 0; lessonOn = false; lessonPics.clear()
        askedClear()
        loadMedia(after = true)
    }

    /** 停播放器、排著存位置（沒在播也叫 mediaStop，讓 Rust 那邊放掉那集） */
    private fun stopEpisode() {
        if (natCue >= 0) dropTalk()
        val c = ctl?.takeIf { it.mediaItemCount > 0 }
        val pos = c?.currentPosition ?: -1
        val dur = c?.duration ?: -1
        ctl?.run { stop(); clearMediaItems() }
        net.execute { NativeNook.mediaStop(pos, dur)?.let { Log.w(TAG, "播放位置沒存到：$it") } }
    }

    private fun togglePlay() {
        val c = ctl ?: return
        val j = ep ?: return
        when {
            c.isPlaying -> c.pause()
            // 播不了（服務已經重試過一次）：再拿一次網址，從原本的位置播
            c.playerError != null || c.mediaItemCount == 0 -> {
                val at = c.currentPosition
                net.execute {
                    val u = runCatching { JSONObject(NativeNook.mediaUrl()).optString("url") }.getOrDefault("")
                    ui.post { if (ep === j && u.isNotEmpty()) ctl?.let { play(it, j, u, at) } }
                }
            }
            c.playbackState == Player.STATE_ENDED -> { c.seekTo(0); c.play() }
            else -> c.play()
        }
    }

    /** 上一句／下一句；沒有逐字稿跳 5 秒 */
    private fun step(forward: Boolean) {
        val c = ctl ?: return
        val to = NativeNook.mediaStep(c.currentPosition, forward)
        seekTo(if (to >= 0) to else (c.currentPosition + if (forward) 5000 else -5000).coerceAtLeast(0))
    }

    /** 跳到 ms；聽寫還沒對答案時跳到別句就換成那句（廣告句不換，同桌面） */
    private fun seekTo(ms: Long) {
        cueFollow = true
        ctl?.seekTo(ms)
        val i = NativeNook.mediaCue(ms)
        if (mode == 1 && !dictDone() && i >= 0 && i != dict.optInt("i") && !cueAdapter.getItem(i).optBoolean(3)) dictGo(i, false)
    }

    internal fun playFrom(ms: Long) {
        dictPaused = false
        ctl?.run { seekTo(ms); if (!isPlaying) play() }
    }

    private fun savedIn() = JSONArray(NativeNook.wordsSee("episode", curCue.toLong(), ""))

    /** 單字庫拿到了、剛存或拿掉一個字也會換 */
    private fun fillSaved() {
        val v = savedView ?: return
        val n = savedIn().length()
        v.visibility = if (n > 0) View.VISIBLE else View.GONE
        v.text = "存過的字 $n"; v.contentDescription = "這集有 $n 個你存過的字"
    }

    /** 這集有哪些存過的字：點一個就從下一次出現的那句播 */
    private fun savedMenu(at: View) = android.widget.PopupMenu(this, at).run {
        val ws = savedIn()
        for (i in 0 until ws.length()) ws.getJSONArray(i).run {
            val n = optInt(1)
            menu.add(0, i, i, optString(0) + (if (n > 1) " ×$n" else "") + (if (optString(2).isEmpty()) "" else "　" + optString(2)))
        }
        setOnMenuItemClickListener { playFrom(ws.getJSONArray(it.itemId).getLong(3)); true }
        setOnDismissListener { savedPop = null }
        savedPop = this
        show()
    }
    private var savedPop: android.widget.PopupMenu? = null

    // ---- 練習：聽寫、填空（同桌面 media.rs 的 Dictation、Cloze） ----

    /** 切模式：單句循環一併取消；進聽寫從第一句不是廣告的開始播 */
    private fun setMode(m: Int) {
        if (m == mode) return
        if (loopNow.optBoolean("cue")) loopNow = JSONObject(NativeNook.mediaLoop("off", 0))
        mode = m; fillPractice = null; ansBox.setText("")
        syncShadow()
        when (m) {
            1 -> { dictOk = 0; dictAll = 0; dictGo(-1, true) }
            2 -> newCloze()
        }
        cueAdapter.notifyDataSetChanged()
    }

    private fun dictDone() = dictDiff != null || dictShown

    /** 換到第 i 句（-1 是第一句能聽的） */
    private fun dictGo(i: Int, play: Boolean) {
        dict = JSONObject(NativeNook.mediaDict(i)); dictDiff = null; dictShown = false
        ansBox.setText("")
        if (play && dict.has("i")) playFrom(cueAdapter.getItem(dict.optInt("i")).getLong(0))
        fillPractice?.invoke()
    }

    private fun dictNext() { if (!dict.isNull("next")) dictGo(dict.optInt("next"), true) }

    /** 送出：一個字一個字對（空的不送） */
    private fun dictSubmit() {
        if (ansBox.text.isBlank() || dictDone()) return
        val d = JSONArray(NativeNook.mediaDictDiff(dict.optInt("i"), ansBox.text.toString()))
        dictDiff = d
        dictOk += (0 until d.length()).count { d.getJSONArray(it).optBoolean(1) }
        dictAll += d.length()
        fillPractice?.invoke()
    }

    private fun newCloze() {
        blanks = JSONArray(NativeNook.mediaCloze(clozeLevel)); blankSt.clear()
        blankAt = nextBlank(0); ansBox.setText("")
        cueAdapter.notifyDataSetChanged()
    }

    /** 第 from 句起還沒填好的第一格；都填完了是 null */
    private fun nextBlank(from: Int): Pair<Int, Int>? {
        for (i in from until blanks.length()) for (k in 0 until blanks.getJSONArray(i).length())
            if ((blankSt[i to k] ?: 0) !in 1..2) return i to k
        return null
    }

    private fun pickBlank(at: Pair<Int, Int>?) {
        blankAt = at; ansBox.setText("")
        fillPractice?.invoke(); cueAdapter.notifyDataSetChanged()
    }

    /** 對答案：對了換下一格，錯了留著再試 */
    private fun blankCheck() {
        val at = blankAt ?: return
        if (ansBox.text.isBlank()) return
        val b = blanks.getJSONArray(at.first).getJSONArray(at.second)
        val word = cueAdapter.getItem(at.first).getString(2).substring(b.getInt(0), b.getInt(1))
        val ok = NativeNook.mediaClozeOk(ansBox.text.toString(), word)
        blankSt[at] = if (ok) 1 else 3
        if (ok) pickBlank(nextBlank(at.first)) else { fillPractice?.invoke(); cueAdapter.notifyDataSetChanged() }
    }

    private fun TextView.usable(on: Boolean) { isEnabled = on; alpha = if (on) 1f else .4f }

    private fun SpannableStringBuilder.mark(span: Any, a: Int, b: Int) = setSpan(span, a, b, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)

    /** 聽寫：第幾句、正確率、提示或對完的答案、輸入框、四個按鈕 */
    private fun dictView() = LinearLayout(this).apply {
        val n = cueAdapter.count
        val info = text("", 13f, col(R.color.muted))
        val prompt = text("", 18f, col(R.color.fg)).apply {
            setPadding(dp(12), dp(12), dp(12), dp(12))
            background = round(CARD_R, tone("card"))
        }
        val show = button("顯示答案", false) { dictShown = true; fillPractice?.invoke() }
        val send = button("送出", false) { dictSubmit() }
        val next = button("下一句", true) { dictNext() }
        orientation = LinearLayout.VERTICAL
        setPadding(dp(16), dp(4), dp(16), dp(16))
        addView(info)
        addView(prompt, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(8) })
        (ansBox.parent as? ViewGroup)?.removeView(ansBox)
        ansBox.hint = "輸入你聽到的句子…"
        addView(ansBox, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(8) })
        addView(HorizontalScrollView(context).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(context).apply {
                addView(button("重播此句", false) { playFrom(cueAdapter.getItem(dict.optInt("i")).getLong(0)) })
                addView(show); addView(send); addView(next)
            })
        })
        fun fill() {
            if (!dict.has("i")) return
            val d = dictDiff
            info.text = "句子 ${dict.optInt("i") + 1} / $n" + if (dictAll > 0) " · 正確率 ${(dictOk * 100 + dictAll / 2) / dictAll}%" else ""
            prompt.typeface = if (!dictDone() && dictEasy) Typeface.MONOSPACE else Typeface.DEFAULT
            prompt.setTextColor(col(if (dictDone()) R.color.fg else R.color.muted))
            prompt.text = when {
                d != null -> SpannableStringBuilder().apply {
                    for (k in 0 until d.length()) d.getJSONArray(k).let { w ->
                        val a = length
                        append(w.optString(0))
                        mark(ForegroundColorSpan(col(if (w.optBoolean(1)) R.color.ok else R.color.bad)), a, length)
                        mark(StyleSpan(Typeface.BOLD), a, length)
                        append(" ")
                    }
                }
                dictShown -> cueAdapter.getItem(dict.optInt("i")).optString(2)
                dictEasy -> dict.optString("hint")
                else -> "聽完後輸入你聽到的內容"
            }
            show.usable(!dictDone()); send.usable(!dictDone()); next.usable(!dict.isNull("next"))
        }
        fillPractice = ::fill
        fill()
    }

    /** 填空：清單下面一條，填現在選的那格（挖掉的字在清單裡是底線）；點一句就換填那句 */
    private fun clozeBar() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(dp(16), dp(8), dp(16), dp(8))
        setBackgroundColor(col(R.color.panel))
        val info = text("", 13f, col(R.color.muted))
        val row = LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            (ansBox.parent as? ViewGroup)?.removeView(ansBox)
            ansBox.hint = "填這個字"
            addView(ansBox, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(button("看答案", false) { blankAt?.let { blankSt[it] = 2; pickBlank(nextBlank(it.first)) } })
            addView(button("對答案", true) { blankCheck() })
        }
        addView(info); addView(row)
        fillPractice = {
            val at = blankAt
            val wrong = at != null && blankSt[at] == 3
            info.text = when {
                at == null -> if (blankSt.isEmpty()) "這集沒有能挖空的字" else "填完了：答對 ${blankSt.values.count { it == 1 }} 格，看答案 ${blankSt.values.count { it == 2 }} 格"
                else -> "第 ${at.first + 1} 句、第 ${at.second + 1} 格" + if (wrong) " · 不對，再試一次" else ""
            }
            info.setTextColor(col(if (wrong) R.color.bad else R.color.muted))
            row.visibility = if (at == null) View.GONE else View.VISIBLE
        }.also { it() }
    }

    /** 聽力教材（wiki 聽力頁放進這集，不另開 wiki；格式看 nook-jni media.rs 的 study，同桌面 lesson_panel）：
     *  摘要 → 詞彙（例句、單字圖）→ 重點句（notes）→ 語法重點 → 討論引子；句子有秒數的點了跳過去播 */
    /** 教材裡有秒數的句子（畫面、開頭、結尾 ms）：frame 播到哪句就標那句 */
    private val lessonLines = mutableListOf<Triple<View, Long, Long>>()
    private var lessonOnLine: View? = null

    private fun lessonView(s: JSONObject) = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        setPadding(0, 0, 0, dp(16))
        fun sentence(x: JSONObject) = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL; setPadding(dp(8), dp(6), dp(8), dp(6))
            addView(text(x.optString("en"), 15f, col(R.color.fg)))
            str(x, "zh")?.let { addView(text(it, 13f, col(R.color.muted))) }
            val ns = x.optJSONArray("notes") ?: JSONArray()
            for (k in 0 until ns.length()) addView(text("・" + ns.optString(k), 13f, col(R.color.muted)))
            if (!x.isNull("at")) {
                val at = x.optLong("at")
                background = ripple(IN_R); contentDescription = "從這句播：" + x.optString("en")
                setOnClickListener { playFrom(at) }
                if (!x.isNull("to")) lessonLines.add(Triple(this, at, x.optLong("to")))
            }
        }
        lessonLines.clear(); lessonOnLine = null
        fun block(v: View) = addView(v, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(8), 0, dp(8), dp(4)) })
        fun para(t: String, bold: Boolean = false) = text(t, 15f, col(R.color.fg), bold).apply { setPadding(dp(8), dp(2), dp(8), dp(2)) }
        str(s, "summary")?.let { addView(heading("摘要")); block(para(it)) }
        val vs = s.optJSONArray("vocab") ?: JSONArray()
        if (vs.length() > 0) addView(heading("詞彙"))
        // 單字圖 480×300，寬最多 480dp
        val w = minOf(dp(480), resources.displayMetrics.widthPixels - dp(56))
        for (i in 0 until vs.length()) vs.getJSONObject(i).let { v ->
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL; setPadding(dp(8), dp(10), dp(8), dp(10)); background = round(CARD_R, tone("card"))
                // AI 貼圖是方的、去背：從卡片最上面就跟字並排，墊淺色底（深色主題也看得清楚）；其他圖照舊放例句下面
                val ai = v.optBoolean("ai")
                val pw = if (ai) dp(120) else w
                val ph = if (ai) pw else w * 300 / 480
                fun column() = LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
                val left = if (ai) column() else this
                val under = if (ai) column() else this
                if (ai) addView(LinearLayout(context).apply {
                    addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(under)
                })
                left.addView(LinearLayout(context).apply {
                    gravity = Gravity.CENTER_VERTICAL
                    addView(text(listOf(v.optString("word"), v.optString("pos"), v.optString("zh")).filter { it.isNotEmpty() }.joinToString("  "), 16f, col(R.color.fg), true).apply { setPadding(dp(8), 0, dp(8), 0) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    str(v, "say")?.let { link -> addView(iconButton(R.drawable.ic_volume_2, "聽發音：" + v.optString("word"), size = 20) { playWiki(link) }, LinearLayout.LayoutParams(dp(44), dp(44))) }
                    val had = words.has(v.optString("word"))
                    addView(iconButton(if (had) R.drawable.ic_check else R.drawable.ic_plus, v.optString("word") + if (had) " 已在單字庫" else "：加進單字庫", col(if (had) R.color.accent else R.color.muted), 20) { words.addTerm(i); render() }.apply { isEnabled = !had }, LinearLayout.LayoutParams(dp(44), dp(44)))
                })
                v.optJSONObject("ex")?.let { left.addView(sentence(it)) }
                if (v.optBoolean("fig")) under.addView(ImageView(context).apply {
                    scaleType = ImageView.ScaleType.FIT_CENTER
                    if (ai) { background = round(ROW_R, 0xFFF4F1EA.toInt()); clipToOutline = true }
                    contentDescription = "圖：" + (str(v, "cap") ?: v.optString("word"))
                    val had = lessonPics[i]
                    if (had != null) setImageBitmap(had)
                    else if (lessonPics.containsKey(i)) visibility = View.GONE
                    else {
                        val id = ep?.optString("id")
                        pics.execute {
                            val got = NativeNook.mediaFigure(i, pw, ph)?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
                            ui.post {
                                if (isDestroyed || ep?.optString("id") != id) return@post
                                // 貼圖要連網：沒拿到的不記，下次打開教材再拿
                                if (got != null || !ai) lessonPics[i] = got
                                if (got != null) setImageBitmap(got) else (if (ai) under else this).visibility = View.GONE
                            }
                        }
                    }
                }, LinearLayout.LayoutParams(pw, ph).apply { setMargins(dp(8), dp(6), dp(8), dp(2)) })
                str(v, "cap")?.let { under.addView(text(it, 12.5f, col(R.color.muted)).apply { setPadding(dp(8), dp(2), dp(8), 0) }) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(10)) })
        }
        val ks = s.optJSONArray("keys") ?: JSONArray()
        if (ks.length() > 0) addView(heading("重點句"))
        for (i in 0 until ks.length()) block(sentence(ks.getJSONObject(i)))
        val gs = s.optJSONArray("grammar") ?: JSONArray()
        if (gs.length() > 0) addView(heading("語法重點"))
        for (i in 0 until gs.length()) gs.getJSONObject(i).let { g ->
            block(para(g.optString("title"), true))
            block(para(g.optString("body")).apply { setTextColor(col(R.color.muted)); textSize = 14f })
        }
        val ts = s.optJSONArray("talk") ?: JSONArray()
        if (ts.length() > 0) addView(heading("討論引子"))
        for (i in 0 until ts.length()) block(para("・" + ts.optString(i), i == 0 && s.optBoolean("ask")))
        if (childCount == 0) addView(blank(R.drawable.ic_book_open_text, "這集的聽力頁還沒有內容"))
    }

    /** 重點詞那一行（放在句子裡整串會跳）：還沒整理進 wiki、正在念的那句的詞、或這集有幾個 */
    private fun termText(): String? {
        val j = ep ?: return null
        val ts = j.optJSONArray("terms") ?: return null
        if (!j.optBoolean("paged")) return "這集還沒整理進 wiki，所以沒有重點詞。"
        if (ts.length() == 0) return null
        val ws = if (curCue in 0 until cueAdapter.count) cueAdapter.getItem(curCue).optJSONArray(5) else null
        val now = (0 until (ws?.length() ?: 0)).map { ws!!.getJSONArray(it).getInt(3) }.filter { it >= 0 }.distinct()
        if (now.isEmpty()) return "這集有 ${ts.length()} 個重點詞，唸到時會標出來。"
        return now.joinToString("　") { k -> ts.getJSONArray(k).run { "${optString(0)} ${optString(1)} ${optString(2)}" } }
    }

    /** 一句的字：一般模式念到的變色、重點詞淡底色；填空把挖掉的換成底線 */
    private fun cueText(i: Int, c: JSONArray): CharSequence = SpannableStringBuilder(c.optString(2)).apply {
        if (mode == 2) {
            val bs = blanks.optJSONArray(i) ?: return@apply
            // 從後面換，前面的位置才不會跑掉
            for (k in bs.length() - 1 downTo 0) {
                val a = bs.getJSONArray(k).getInt(0)
                var b = bs.getJSONArray(k).getInt(1)
                val st = blankSt[i to k]
                if (st != 1 && st != 2) { replace(a, b, "______"); b = a + 6 }
                when (st) {
                    1 -> mark(ForegroundColorSpan(col(R.color.ok)), a, b)
                    2 -> { mark(ForegroundColorSpan(col(R.color.warn)), a, b); mark(UnderlineSpan(), a, b) }
                    3 -> mark(ForegroundColorSpan(col(R.color.bad)), a, b)
                }
                if (blankAt == i to k) mark(BackgroundColorSpan(soft()), a, b)
            }
            return@apply
        }
        if (mode == 0) words.paint(i, this)
        val ws = c.optJSONArray(5) ?: return@apply
        for (k in 0 until ws.length()) {
            val w = ws.getJSONArray(k)
            // 同一個詞的幾個字底色連起來
            if (w.getInt(3) >= 0) {
                val next = ws.optJSONArray(k + 1)?.takeIf { it.getInt(3) == w.getInt(3) }
                mark(BackgroundColorSpan(soft()), w.getInt(0), next?.getInt(0) ?: w.getInt(1))
            }
            if (i == curCue && k < said) mark(ForegroundColorSpan(col(R.color.accent)), w.getInt(0), w.getInt(1))
        }
    }

    /** 重點詞、正在填的那格的底色（主色 25%，同桌面） */
    private fun soft() = (col(R.color.accent) and 0xFFFFFF) or 0x40000000

    /** 重聽正在念的那句，停著就順便播 */
    private fun replay() {
        val c = ctl ?: return
        val to = NativeNook.mediaReplay(c.currentPosition)
        if (to < 0) return
        seekTo(to)
        if (!c.isPlaying) c.play()
    }

    /** 跟讀的開關交給 nook-jni；播放服務每 50ms 問 mediaShadowStop，念完一句就暫停（App 在背景也照停） */
    private fun syncShadow() = NativeNook.mediaShadow(shadowOn && mode != 1)

    private fun setLoop(key: String) {
        loopNow = JSONObject(NativeNook.mediaLoop(key, ctl?.currentPosition ?: 0))
        render()
    }

    /** 播放鈕和錯誤說明照播放器的狀態 */
    private fun syncControls() {
        val c = ctl
        val on = c?.isPlaying == true
        playBtn?.apply { setImageResource(if (on) R.drawable.ic_pause_fill else R.drawable.ic_play_fill); contentDescription = if (on) "暫停" else "播放" }
        epNoteView?.apply {
            val t = c?.playerError?.let { "播不了（${it.errorCodeName}），再按一次播放試試" } ?: epNote
            text = t ?: ""
            visibility = if (t == null) View.GONE else View.VISIBLE
        }
    }

    private fun syncFrame() {
        ui.removeCallbacks(frame)
        if (shown && tab == 1 && ep != null && reading == null) ui.post(frame)
    }

    /** 播放畫面每 33ms：正在念的句子標亮並捲到看得到、時間和進度條（跟桌面的 media_tick 一樣） */
    private val frame = object : Runnable {
        override fun run() {
            val c = ctl
            val j = ep
            if (c?.isPlaying == true && natCue >= 0) return closeTalk() // 從耳機、通知按了播放：講解收起來，兩個聲音不疊
            if (c != null && j != null && c.mediaItemCount > 0) {
                val pos = c.currentPosition // 循環跳回去在 PlayerService 做
                words.tick(pos, c.isPlaying)
                val i = if (natCue >= 0) natCue else words.cue.takeIf { it >= 0 } ?: NativeNook.mediaCue(pos) // 講解、單字小卡開著：亮的就是那句，不跟著位置換
                // 聽寫：念完這句就停
                if (mode == 1 && !dictPaused && dict.has("i")) cueAdapter.getItem(dict.optInt("i")).let {
                    if (pos >= it.getLong(0) + it.getLong(1)) { dictPaused = true; c.pause() }
                }
                val ws = if (i in 0 until cueAdapter.count) cueAdapter.getItem(i).optJSONArray(5) else null
                val n = if (ws == null) 0 else (0 until ws.length()).count { ws.getJSONArray(it).getLong(2) <= pos }
                if (i != curCue || n != said) {
                    val moved = i != curCue
                    curCue = i; said = n
                    cueAdapter.notifyDataSetChanged()
                    if (moved) termView?.text = termText() ?: ""
                    // 填空在打字時不跟著捲，正在填的那句才不會跑掉
                    if (moved && i >= 0 && natCue < 0 && cueFollow && !(mode == 2 && ansBox.hasFocus())) {
                        // 念到的那句捲到中間，不是貼在底下（站長 12/19 截圖）；那列還沒畫出來先當一般高
                        val at = i + cueList.headerViewsCount
                        val h = cueList.getChildAt(at - cueList.firstVisiblePosition)?.height ?: dp(56)
                        cueList.smoothScrollToPositionFromTop(at, maxOf(0, (cueList.height - h) / 2))
                    }
                }
                // 教材：正在念的那句上淡底（換了才重設背景）
                if (lessonOn) {
                    val on = lessonLines.firstOrNull { (_, a, b) -> pos in a until b }?.first
                    if (on !== lessonOnLine) {
                        lessonOnLine?.background = ripple(IN_R)
                        on?.background = ripple(IN_R, round(IN_R, col(R.color.panel)))
                        lessonOnLine = on
                    }
                }
                val dur = c.duration.takeIf { it > 0 } ?: j.optLong("dur")
                // 字有變才寫：重寫一樣的字也會重排，暫停時畫面就一直在重畫
                val time = clock(pos) + " / " + clock(dur)
                timeText?.takeIf { it.text.toString() != time }?.text = time
                seek?.takeIf { !dragging }?.apply { max = dur.toInt().coerceAtLeast(1); progress = pos.toInt() }
            }
            ui.postDelayed(this, 33)
        }
    }

    /** 標題列、分頁跟下面的清單、題目、單字整頁一起捲 */
    private fun mediaView(): View {
        val top = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }
        top.addView(topBar(
            title("影音"),
            iconButton(R.drawable.ic_rss, "播客來源") { openPodcasts() }.apply { visibility = if (study == 0) View.VISIBLE else View.GONE },
            iconButton(R.drawable.ic_list_checks, "整理名單") { wikiQueue.open(true) { loadMedia(quiet = true) } }.apply { visibility = if (study == 0) View.VISIBLE else View.GONE },
            iconButton(R.drawable.ic_refresh_cw, "重新整理") { when (study) { 0 -> loadMedia(); 1 -> loadQuiz(); 2 -> words.reload(); else -> stats.load() } },
        ))
        top.addView(segments(listOf("0" to "影音資料", "1" to "聽力測驗", "2" to (if (words.left > 0 && roomW >= 420) "單字庫 ${words.left}" else "單字庫"), "3" to "統計"), "$study") { setStudy(it.toInt()) }.apply {
            layoutParams = LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(2), dp(16), dp(10)) }
        })
        if (study == 1) return scrollPage(top, quizView())
        if (study == 2) return words.view(top)
        if (study == 3) return stats.view(top)
        val m = media
        val head = epHead
        head.removeAllViews()
        head.addView(top)
        if ((m?.optJSONArray("items")?.length() ?: 0) > 0) head.addView(searchField(mediaBox).apply {
            layoutParams = LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(8)) }
        })
        mediaNote?.let { head.addView(say("media", it) { loadMedia() }) }
        // 繼續播放、推薦、建議：在找東西時收起來，只留結果（mediaFind）
        val more = LinearLayout(this).apply { orientation = LinearLayout.VERTICAL }.also { epMore = it }
        head.addView(more)
        if (m != null && !m.isNull("resume")) m.optJSONArray("items")?.optJSONObject(m.optInt("resume"))?.let { a ->
            more.addView(LinearLayout(this).apply {
                gravity = Gravity.CENTER_VERTICAL
                setPadding(dp(10), dp(10), dp(8), dp(10))
                background = ripple(CARD_R, round(CARD_R, tone("card")))
                addView(EpisodeCover(context).also { it.show(a) }, LinearLayout.LayoutParams(dp(144), WRAP_CONTENT).apply { rightMargin = dp(14) })
                addView(LinearLayout(context).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(text("繼續播放", 12f, col(R.color.muted)))
                    addView(text(a.optString("title"), 16f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(2), 0, 0) })
                    addView(text(a.optString("sub"), 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) })
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(icon(R.drawable.ic_play_fill, tone("on_accent"), 18).apply { val q = dp(12); setPadding(q, q, q, q); background = round(21, col(R.color.accent)) }, LinearLayout.LayoutParams(dp(42), dp(42)).apply { marginStart = dp(12); marginEnd = dp(6) })
                contentDescription = "繼續播放：" + a.optString("title")
                setOnClickListener { openEpisode(a) }
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(16), dp(8)) })
        }
        val picks = m?.optJSONArray("picks") ?: JSONArray()
        if (picks.length() > 0) more.addView(heading("選集員推薦"))
        for (i in 0 until picks.length()) pickRow(picks.getJSONObject(i))?.let(more::addView)
        val sug = m?.optJSONArray("suggest") ?: JSONArray()
        if (sug.length() > 0) more.addView(LinearLayout(this).apply {
            orientation = LinearLayout.VERTICAL
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(heading("選集員挑的影片").apply { setPadding(dp(16), dp(16), dp(8), dp(2)) }); addView(text("${sug.length()} 集", 13f, col(R.color.muted)).apply { setPadding(0, dp(14), 0, 0) })
            })
            addView(text("按「開始」才會整理進 Wiki", 13f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(4)) })
            for (i in 0 until if (sugAll) sug.length() else minOf(3, sug.length())) sug.optJSONObject(i)?.let { s ->
                addView(LinearLayout(context).apply {
                    gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(4), 0)
                    addView(text(s.optString("name"), 15f, col(R.color.fg)).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(6), 0, dp(6)) },
                        LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                    addView(soft("開始") { wikiAct("start", s.optString("id")) })
                    addView(iconButton(R.drawable.ic_x, "不要這集：" + s.optString("name"), size = 18) { wikiAct("cancel", s.optString("id")) })
                })
            }
            if (sug.length() > 3) addView(button(if (sugAll) "收起" else "全部 ${sug.length()} 集", false) { sugAll = !sugAll; render() })
        })
        if (m != null) {
            val srcs = m.optJSONArray("sources") ?: JSONArray()
            if (srcs.length() > 1) {
                val items = mutableListOf("" to "全部 ${m.optJSONArray("items")?.length() ?: 0}")
                for (i in 0 until srcs.length()) srcs.optJSONObject(i)?.let { items += it.optString("key") to "${it.optString("label")} ${it.optInt("n")}" }
                head.addView(chipRow(items, mediaSrc ?: "") { k -> mediaSrc = k.ifEmpty { null }; mediaCat = null; pickMedia(); render() })
            }
            val cats = mediaSrc?.let { m.optJSONObject("cats")?.optJSONArray(it) }
            if (cats != null && cats.length() > 0) {
                val items = mutableListOf("" to "全部")
                for (i in 0 until cats.length()) items += cats.optString(i) to cats.optString(i)
                head.addView(chipRow(items, mediaCat ?: "") { k -> mediaCat = k.ifEmpty { null }; pickMedia(); render() })
            }
            head.addView(text("", 13f, col(R.color.muted)).apply { setPadding(dp(16), dp(6), dp(16), dp(2)) }.also { epFound = it })
            head.addView(View(this), LinearLayout.LayoutParams(MATCH_PARENT, dp(6)))
        }
        mediaFound()
        (epList.parent as? ViewGroup)?.removeView(epList)
        epList.setPadding(0, 0, 0, dp(16))
        return FrameLayout(this).apply { addView(epList) }
    }

    /** 選集員推薦的一集：小封面、標題、為什麼值得聽；整理成 wiki 的附那一頁 */
    private fun pickRow(p: JSONObject): View? {
        val a = media?.optJSONArray("items")?.optJSONObject(p.optInt("i")) ?: return null
        return LinearLayout(this).apply {
            setPadding(dp(16), dp(8), dp(16), dp(8)); background = ripple(0)
            addView(EpisodeCover(context).also { it.show(a) }, LinearLayout.LayoutParams(dp(128), WRAP_CONTENT).apply { rightMargin = dp(14) })
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(text(a.optString("title"), 15f, col(R.color.fg), true).apply { maxLines = 2; ellipsize = TextUtils.TruncateAt.END })
                addView(text(p.optString("reason"), 13f, col(R.color.muted)).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(4), 0, 0) })
                str(p, "page")?.let { addView(soft("Wiki 頁") { openWikiTab(it) }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(4) }) }
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            setOnClickListener { openEpisode(a) }
        }
    }

    /** 播放頁非清單那種（教材、聽寫、沒逐字稿）捲到哪：（哪一集／模式／教材, y） */
    private var playY = "" to 0

    private fun playerView() = LinearLayout(this).apply {
        orientation = LinearLayout.VERTICAL
        val j = ep!!
        val cues = j.optJSONArray("cues")
        if (natW > 0 && natCue >= 0) { natCue = -1; cueTalk = null; cueChat = null } // 她到旁邊那欄了
        val talking = natCue >= 0
        val noCues = j.has("url") && (cues == null || cues.length() == 0)
        // 有逐字稿就放在清單的頁首；聽寫、沒逐字稿的是一般的捲動頁
        val lesson = j.optJSONObject("study")
        if (lesson == null) lessonOn = false
        val inList = mode != 1 && !noCues && !lessonOn
        val head = if (inList) cueHead.apply { removeAllViews() } else LinearLayout(context).apply { orientation = LinearLayout.VERTICAL }
        val dock = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL; background = round(20, tone("card")); setPadding(dp(8), dp(8), dp(8), dp(6))
        }
        val bar = topBar(iconButton(R.drawable.ic_chevron_left, "回影音清單", col(R.color.fg)) { closeEpisode() }, title(str(j, "source") ?: "", true),
            iconButton(R.drawable.ic_external_link, "開原網頁") { browse(j.optString("web")) }.apply { visibility = if (str(j, "web") == null) View.GONE else View.VISIBLE })
        head.addView(bar)
        // 封面和標題；外螢幕橫放太矮就只留標題
        head.addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), 0, dp(16), dp(8))
            if (resources.configuration.screenHeightDp >= 480) {
                // 從背景播放接回來的那集沒有封面欄位：照清單裡的那筆
                val all = media?.optJSONArray("items")
                val a = (0 until (all?.length() ?: 0)).mapNotNull { all!!.optJSONObject(it) }.find { it.optString("id") == j.optString("id") }
                a?.let { x -> addView(EpisodeCover(context).also { it.show(x) }, LinearLayout.LayoutParams(dp(if (wide) 208 else 128), WRAP_CONTENT).apply { rightMargin = dp(16) }) }
            }
            addView(text(j.optString("title"), if (wide) 22f else 17f, col(R.color.fg), true).apply { maxLines = 3; ellipsize = TextUtils.TruncateAt.END; setLineSpacing(0f, 1.1f) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        })
        epNoteView = text("", 14f, col(R.color.muted)).apply { setPadding(dp(8), 0, dp(8), dp(4)) }.also { dock.addView(it) }
        seek = slider().apply {
            setOnSeekBarChangeListener(object : SeekBar.OnSeekBarChangeListener {
                override fun onProgressChanged(b: SeekBar, p: Int, user: Boolean) { if (user) timeText?.text = clock(p.toLong()) + " / " + clock(b.max.toLong()) }
                override fun onStartTrackingTouch(b: SeekBar) { dragging = true }
                override fun onStopTrackingTouch(b: SeekBar) { dragging = false; seekTo(b.progress.toLong()) }
            })
            contentDescription = "播放位置"
        }
        timeText = text("0:00 / " + clock(j.optLong("dur")), 12f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) }
        dock.addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(timeText); addView(seek, LinearLayout.LayoutParams(0, dp(40), 1f))
        })
        dock.addView(LinearLayout(context).apply {
            gravity = Gravity.CENTER
            // 有逐字稿時上一句／下一句、重聽這句（同桌面 ←→、R）；沒有就跳 5 秒
            val hasCues = (cues?.length() ?: 0) > 0
            fun side(res: Int, s: String, go: () -> Unit) = addView(iconButton(res, s, col(R.color.fg), 24) { go() }, LinearLayout.LayoutParams(dp(48), dp(48)))
            if (hasCues) side(R.drawable.ic_rotate_ccw, "重聽這句") { replay() }
            if (hasCues) side(R.drawable.ic_skip_back, "上一句") { step(false) } else addView(button("−5", false) { step(false) }.apply { contentDescription = "倒退 5 秒" })
            playBtn = iconButton(R.drawable.ic_play_fill, "播放", tone("on_accent"), 24) { togglePlay() }.also {
                val q = dp(14); it.setPadding(q, q, q, q); it.background = ripple(26, round(26, col(R.color.accent)))
                addView(it, LinearLayout.LayoutParams(dp(52), dp(52)).apply { setMargins(dp(14), 0, dp(14), 0) })
            }
            if (hasCues) side(R.drawable.ic_skip_forward, "下一句") { step(true) } else addView(button("+5", false) { step(true) }.apply { contentDescription = "快轉 5 秒" })
            // 也讓播放鈕留在正中間
            if (hasCues) side(R.drawable.ic_message_circle, "請 Natasha 講解這句") { openTalk(j.optString("explain")) }
        })
        // 倍速（0.75／1／1.25，同網頁）和循環：單句、A、B
        val speed = ctl?.playbackParameters?.speed ?: 1f
        val cs = cues ?: JSONArray()
        val pace = listOfNotNull(
            segments(listOf("0.75" to "0.75×", "1.0" to "1×", "1.25" to "1.25×"), "$speed") { ctl?.setPlaybackSpeed(it.toFloat()); render() },
            View(context).apply { layoutParams = LinearLayout.LayoutParams(dp(10), 1) },
            text("循環", 13f, col(R.color.muted)),
            chip("單句", loopNow.optBoolean("cue")) { setLoop("l") }.apply { contentDescription = "單句循環" },
            chip("A", loopNow.optBoolean("a")) { setLoop("a") }.apply { contentDescription = "循環起點" },
            chip("B", loopNow.optBoolean("ab")) { setLoop("b") }.apply { contentDescription = "循環終點" },
            if (loopNow.isNull("text")) null else iconButton(R.drawable.ic_x, "取消循環", size = 18) { setLoop("off") },
            if (cs.length() > 0 && mode != 1) chip("跟讀", shadowOn) { shadowOn = !shadowOn; syncShadow(); render() }.apply { contentDescription = "跟讀：每句念完自動停" } else null,
            if ((0 until cs.length()).any { !cs.getJSONArray(it).isNull(4) }) chip("中譯", zhAll) { zhAll = !zhAll; cueAdapter.notifyDataSetChanged(); render() } else null,
            // 跟練習方式分開：只換下面那塊，不改模式
            if (lesson != null) chip("聽力教材", lessonOn) { lessonOn = !lessonOn; render() }.apply { contentDescription = "逐字稿換成這集的聽力教材" } else null,
            str(j, "page")?.let { p -> chip("Wiki", false) { openWikiTab(p) }.apply { contentDescription = "開這集的 Wiki 頁" } },
        )
        val ways = if (cues == null || cues.length() == 0) emptyList() else listOfNotNull(
            segments(listOf("0" to "一般", "1" to "聽寫", "2" to "填空"), "$mode") { setMode(it.toInt()); render() },
            View(context).apply { layoutParams = LinearLayout.LayoutParams(dp(10), 1) },
            *when (mode) {
                1 -> arrayOf(chip("簡單", dictEasy) { dictEasy = true; render() }, chip("困難", !dictEasy) { dictEasy = false; render() })
                2 -> listOf("簡單" to "easy", "中等" to "medium", "困難" to "hard").map { (s, l) -> chip(s, clozeLevel == l) { clozeLevel = l; newCloze(); render() } }.toTypedArray()
                else -> emptyArray()
            },
        )
        // 內螢幕放得下：練習方式和速度排一排，逐字稿多一行
        if (wide) head.addView(sideRow(ways + (if (ways.isEmpty()) emptyList() else listOf(View(context).apply { layoutParams = LinearLayout.LayoutParams(dp(14), 1) })) + pace))
        else head.addView(sideRow(pace))
        str(loopNow, "text")?.let { head.addView(text(it, 13f, col(R.color.accent)).apply { setPadding(dp(16), 0, dp(16), dp(4)) }) }
        fillPractice = null; termView = null; savedView = null
        kbHide = if (mode == 0) emptyList() else (1 until head.childCount).map { head.getChildAt(it) } + (if (talking) emptyList() else listOf(dock))
        if (!wide && ways.isNotEmpty()) head.addView(sideRow(ways))
        // 聽寫、填空、教材開著時不放：存過的字會先看到答案
        if (mode == 0 && cues != null && cues.length() > 0 && !lessonOn) {
            termView = text(termText() ?: "", 12f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
            savedView = text("", 13f, col(R.color.fg)).apply { gravity = Gravity.CENTER; minHeight = dp(40); setPadding(dp(12), 0, dp(8), 0); setOnClickListener(::savedMenu) }
            val row = LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL
                addView(termView, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f)); addView(savedView)
            }
            fillSaved()
            // 念到哪句就換的放在控制那條上面，捲下去也看得到
            if (j.optBoolean("paged")) dock.addView(row.apply { setPadding(dp(8), 0, 0, 0) }, 0) else head.addView(row.apply { setPadding(dp(16), 0, dp(8), 0) })
        }
        if (inList) {
            (cueList.parent as? ViewGroup)?.removeView(cueList)
            cueList.setPadding(0, 0, 0, dp(16))
            addView(cueList, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
            if (mode == 2 && !talking) addView(clozeBar())
        } else {
            if (lessonOn && lesson != null) head.addView(lessonView(lesson))
            else if (noCues) {
                val miss = j.optBoolean("subs")
                head.addView(blank(R.drawable.ic_book_open_text, if (miss) "這集有逐字稿，但這次沒拿到" else "這集沒有逐字稿", act = if (miss) button("再試一次", false) { openEpisode(j) } else null))
            } else head.addView(dictView())
            if (talking) head.addView(talkView())
            // 每次 render 都是新的 ScrollView：換倍速、循環、中譯也會重畫，捲到的位置要接回去（同一集、同一種畫面才接）
            val key = "${j.optString("id")}/$mode/$lessonOn"
            val y = if (playY.first == key) playY.second else 0
            addView(scrollPage(head).apply { post { scrollTo(0, y); setOnScrollChangeListener { _, _, n, _, _ -> playY = key to n } } }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        }
        if (talking) {
            dock.removeAllViews(); talkDock(dock)
            if (inList) { talkView(); cueAdapter.notifyDataSetChanged() } // 由那句的列放進去
            natFill(); natBarTick()
        }
        addView(dock, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(8), dp(4), dp(8), dp(8)) })
        playDock = dock
        // 整頁重畫時還沒排好、不知道多高：排好了再把提示條移上去
        dock.addOnLayoutChangeListener { _, _, t, _, b, _, was, _, _ -> if (b > t && was != t) ui.post { words.place() } }
        syncControls()
    }

    // ---- 聽力測驗、單字庫（同桌面 study.rs；規則在 nook_core::quiz，網頁和桌面也都只在本機作答） ----

    internal fun setStudy(i: Int) {
        study = i
        epList.setSelection(0); vocList.setSelection(0) // 分頁在最上面，換過去也從最上面看
        hushWiki()
        when {
            i == 1 && quiz == null -> loadQuiz()
            i == 2 -> { words.opened(); render() }
            i == 3 -> stats.load()
            i == 0 && media?.optBoolean("busy") == true -> { render(); pollMedia.run() }
            else -> render()
        }
    }

    /** 畫面重建後回到測驗那題、單字庫；題目還在 Rust 那邊就接著，不重拿（重拿會從頭） */
    private fun studyBack(i: Int) {
        if (i == 1) JSONObject(NativeNook.quizDo("see", 0)).takeIf { it.has("stage") }?.let { quiz = it }
        if (i > 0) setStudy(i)
    }

    internal fun loadVocab() {
        vocNote = "載入中…"; wait("voc"); render()
        val n = ++vocAsks
        if (voc == null) load.execute {
            val old = JSONObject(NativeNook.last("vocab", null, 0f))
            ui.post {
                if (isDestroyed || !signedIn || !old.has("words") || voc != null || n != vocAsks) return@post
                voc = old; pickVocab()
                if (tab == 1 && study == 2) render()
            }
        }
        load.execute {
            val j = JSONObject(NativeNook.vocab())
            ui.post {
                if (isDestroyed || !signedIn || n != vocAsks) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (j.has("words")) { voc = j; vocNote = null } else vocNote = "無法載入單字資料：" + j.optString("error") + if (voc != null) "，先看上次的內容" else ""
                pickVocab()
                if (tab == 1 && study == 2) render()
            }
        }
    }

    /** 字表：沒拿過才拿 */
    internal fun wantVocab() { if (voc == null) loadVocab() }

    /** 打字、換來源：只換留下的字，不整頁重排（搜尋框才不會掉焦點） */
    private fun pickVocab() {
        vocShown = if (voc == null) IntArray(0) else NativeNook.vocabPick(vocBox.text.toString(), vocSrc)
        vocCount?.text = if (vocShown.isEmpty()) "沒有符合的單字" else "${vocShown.size} 字"
        vocAdapter.notifyDataSetChanged()
    }

    /** tabs：「我的單字／字表」 */
    internal fun vocabView(top: View, tabs: View) = FrameLayout(this).apply {
        val head = vocHead
        head.removeAllViews()
        head.addView(top); head.addView(tabs)
        (vocList.parent as? ViewGroup)?.removeView(vocList)
        vocList.setPadding(0, 0, 0, dp(16))
        addView(vocList)
        vocNote?.let { head.addView(say("voc", it) { loadVocab() }) }
        val v = voc ?: return@apply
        head.addView(searchField(vocBox), LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), 0, dp(16), dp(4)) })
        val srcs = v.optJSONArray("sources") ?: JSONArray()
        // 不斷行空白：「牛津 5000」的 5000 是名字，不要被 chip 當成本數畫淡
        if (srcs.length() > 1) head.addView(chipRow(listOf("" to "全部來源") + (0 until srcs.length()).map { val s = srcs.getJSONArray(it); s.optString(0) to s.optString(1).replace(' ', '\u00a0') }, vocSrc ?: "") { k ->
            vocSrc = k.ifEmpty { null }; pickVocab(); render()
        })
        vocCount = text("", 12f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(16), dp(8)) }.also { head.addView(it) }
        pickVocab()
    }

    private class WordCell(val word: TextView, val level: TextView, val sub: TextView, val add: ImageView)

    private inner class WordAdapter : BaseAdapter() {
        override fun getCount() = (vocShown.size + vocCols - 1) / vocCols
        override fun getItem(i: Int) = i
        override fun getItemId(i: Int) = i.toLong()

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val row = (old as? LinearLayout)?.takeIf { it.childCount == vocCols } ?: LinearLayout(this@NookActivity).apply {
                setPadding(dp(16), 0, dp(16), 0)
                repeat(vocCols) { k -> addView(cell(), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { if (k > 0) leftMargin = dp(20) }) }
            }
            for (k in 0 until vocCols) bind(row.getChildAt(k), i * vocCols + k)
            return row
        }

        private fun cell() = LinearLayout(this@NookActivity).apply {
            // 字和等級，下面詞性和中文，右邊直接加進我的單字；底下一條細線。來源在上面選，念給人聽時才說
            gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(60)
            background = LayerDrawable(arrayOf(ColorDrawable(col(R.color.line)), ripple(IN_R))).apply { setLayerGravity(0, Gravity.BOTTOM or Gravity.FILL_HORIZONTAL); setLayerHeight(0, 1) }
            val word = text("", 16f, col(R.color.fg), true).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
            val level = text("", 13f, col(R.color.accent), true).apply { setPadding(dp(8), 0, 0, 0) }
            val sub = text("", 13f, col(R.color.muted)).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
            val add = iconButton(R.drawable.ic_plus, "加進單字庫", size = 20) {}
            addView(LinearLayout(context).apply {
                orientation = LinearLayout.VERTICAL
                addView(LinearLayout(context).apply { addView(word); addView(level) }); addView(sub)
            }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(add)
            tag = WordCell(word, level, sub, add)
        }

        private fun bind(v: View, i: Int) {
            v.visibility = if (i < vocShown.size) View.VISIBLE else View.INVISIBLE
            if (i >= vocShown.size) return
            val r = v.tag as WordCell
            val w = voc!!.getJSONArray("words").getJSONArray(vocShown[i])
            val word = w.optString(0)
            val zh = if (w.isNull(4)) "" else w.optString(4)
            r.level.text = w.optString(2)
            r.level.setTextColor(col(when (w.optString(2)) { "A1" -> R.color.ok; "A2" -> R.color.blue; "B1" -> R.color.warn; "B2" -> R.color.bad; else -> R.color.accent }))
            r.word.text = word
            r.sub.text = listOf(w.optString(1), zh).filter { it.isNotEmpty() }.joinToString("　")
            v.contentDescription = listOf(word, w.optString(1), zh, w.optString(2), w.optString(3)).filter { it.isNotEmpty() }.joinToString("，")
            v.setOnClickListener { words.word(word, r.word) }
            val had = words.has(word)
            r.add.setImageResource(if (had) R.drawable.ic_check else R.drawable.ic_plus)
            r.add.imageTintList = ColorStateList.valueOf(col(if (had) R.color.accent else R.color.muted))
            r.add.contentDescription = if (had) "$word 已在單字庫" else "把 $word 加進單字庫"
            r.add.isEnabled = !had
            r.add.setOnClickListener { words.addWord(word); vocAdapter.notifyDataSetChanged() }
        }
    }

    private fun loadQuiz() {
        quizNote = "載入中…"; wait("quiz"); render()
        val n = ++quizAsks
        load.execute {
            val j = JSONObject(NativeNook.quizLoad())
            ui.post {
                if (isDestroyed || !signedIn || n != quizAsks) return@post
                if (j.optBoolean("login")) return@post signOut("登入過期了，請重新登入")
                if (j.has("stage")) { quiz = j; quizNote = null } else quizNote = "拿不到聽力題目：" + j.optString("error")
                if (tab == 1 && study == 1) render()
            }
        }
    }

    /** 開始、作答、下一題；換題和看結果時停掉音檔 */
    private fun quizAct(what: String, i: Int = 0) {
        val j = JSONObject(NativeNook.quizDo(what, i))
        if (j.has("stage")) { quiz = j; quizNote = null } else quizNote = j.optString("error")
        if (what != "answer" || j.optString("stage") == "done") hushWiki()
        render()
    }

    private fun quizView() = FrameLayout(this).apply {
        val box = LinearLayout(context).apply {
            orientation = LinearLayout.VERTICAL
            setPadding(dp(16), dp(8), dp(16), dp(24))
        }
        // 寬螢幕不要拉滿，選項才好讀
        addView(box, FrameLayout.LayoutParams(minOf(dp(512), dp(roomW)), WRAP_CONTENT, Gravity.CENTER_HORIZONTAL))
        fun mid(s: String, size: Float = 14f, c: Int = col(R.color.muted)) = box.addView(text(s, size, c).apply { gravity = Gravity.CENTER; setPadding(0, dp(4), 0, dp(4)) })
        fun wide(v: View) = box.addView(v, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { topMargin = dp(12) })
        fun act(v: View) = box.addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(16); gravity = Gravity.CENTER_HORIZONTAL })
        val q = quiz
        quizNote?.let { if (q == null || it == "載入中…") box.addView(say("quiz", it) { loadQuiz() }) else mid(it, 14f, col(R.color.bad)) }
        when (q?.optString("stage")) {
            null -> {}
            "ask" -> quizAsk(q, box, ::wide)
            "done" -> {
                mid("測驗完成", 18f, col(R.color.fg))
                // 每級一根柱子：測完的那級最高、到過的次高
                wide(LinearLayout(context).apply {
                    gravity = Gravity.BOTTOM or Gravity.CENTER_HORIZONTAL
                    val ls = q.getJSONArray("levels")
                    for (i in 0 until ls.length()) ls.getJSONArray(i).let { l ->
                        val (h, c) = when (l.optString(1)) { "end" -> 96 to col(R.color.accent); "peak" -> 64 to ((col(R.color.accent) and 0xFFFFFF) or (0x80 shl 24)); else -> 32 to col(R.color.line) }
                        addView(LinearLayout(context).apply {
                            orientation = LinearLayout.VERTICAL
                            addView(View(context).apply { setBackgroundColor(c) }, LinearLayout.LayoutParams(dp(44), dp(h)))
                            addView(text(l.optString(0), 12f, col(R.color.muted)).apply { gravity = Gravity.CENTER }, LinearLayout.LayoutParams(dp(44), WRAP_CONTENT))
                        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { setMargins(dp(4), 0, dp(4), 0) })
                    }
                })
                mid("最終等級：${q.optString("end")}")
                str(q, "peak")?.let { mid("最高達到：$it") }
                mid("正確率：${q.optInt("correct")}/${q.optInt("answered")}")
                act(button("再測一次", true) { quizAct("start") })
            }
            else -> {
                mid("CEFR 聽力測驗", 18f, col(R.color.fg))
                mid("${q.optInt("max")} 題，從 A2 開始，照答對答錯在 A1 到 C1 之間調整")
                if (q.optBoolean("has")) act(button("開始測驗", true) { quizAct("start") }) else mid("沒有可用的聽力題目")
            }
        }
    }

    /** 作答中的一題：進度、播放音檔、題目、選項；答完顯示句子和對錯 */
    private fun quizAsk(q: JSONObject, box: LinearLayout, wide: (View) -> Unit) {
        val done = !q.isNull("picked")
        val streak = q.optInt("streak")
        box.addView(text("第 ${q.optInt("n")} / ${q.optInt("max")} 題 · 等級 ${q.optString("level")}" + if (streak > 0) " · 連對 $streak" else "", 13f, col(R.color.muted)))
        box.addView(ProgressBar(this, null, android.R.attr.progressBarStyleHorizontal).apply {
            max = q.optInt("max"); progress = q.optInt("n"); progressTintList = ColorStateList.valueOf(col(R.color.accent))
        }, LinearLayout.LayoutParams(MATCH_PARENT, dp(4)).apply { topMargin = dp(6) })
        if (q.optBoolean("audio")) box.addView(iconButton(R.drawable.ic_play_fill, "播放音檔", if (done) col(R.color.accent) else tone("on_accent"), 24) { playWiki("") }.apply {
            val p = dp(20); setPadding(p, p, p, p); background = ripple(32, round(32, if (done) tone("card") else col(R.color.accent)))
        }, LinearLayout.LayoutParams(dp(64), dp(64)).apply { topMargin = dp(20); bottomMargin = dp(4); gravity = Gravity.CENTER_HORIZONTAL })
        wide(text(if (done) q.optString("sentence") else "作答後會顯示句子內容", 15f, col(if (done) R.color.fg else R.color.muted)))
        wide(text(q.optString("question"), 17f, col(R.color.fg), true))
        val opts = q.optJSONArray("options") ?: JSONArray()
        for (i in 0 until opts.length()) {
            val right = done && q.optInt("right") == i
            val wrong = done && !right && q.optInt("picked") == i
            val c = col(if (right) R.color.ok else if (wrong) R.color.bad else R.color.fg)
            // 字母自己一欄，長的選項折行才對得齊
            wide(LinearLayout(this).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(56); setPadding(dp(16), dp(10), dp(16), dp(10))
                background = ripple(CARD_R, round(CARD_R, if (right || wrong) blend(tone("card"), c, .14f) else tone("card")))
                addView(text("${'A' + i}", 15f, if (right || wrong) c else col(R.color.muted), true), LinearLayout.LayoutParams(dp(28), WRAP_CONTENT))
                addView(text(opts.optString(i), 16f, col(if (done && !right && !wrong) R.color.muted else R.color.fg), right), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (right || wrong) addView(icon(if (right) R.drawable.ic_check else R.drawable.ic_x, c))
                contentDescription = "${'A' + i}，${opts.optString(i)}" + if (right) "，正確答案" else if (wrong) "，你選的，不對" else ""
                if (!done) setOnClickListener { quizAct("answer", i) }
            })
        }
        if (done) box.addView(button("下一題", true) { quizAct("next") }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { topMargin = dp(16); gravity = Gravity.CENTER_HORIZONTAL })
    }

    // ---- 影音封面：外站的圖（Rust 拿，只收 https、不帶金鑰）。最後要的先拿，捲過去的就不拿了 ----

    private val thumbs = object : LruCache<String, Bitmap>(64 shl 20) {
        override fun sizeOf(k: String, b: Bitmap) = b.byteCount
    }
    /** 拿不到的，重新整理才再試 */
    private val thumbBad = HashSet<String>()
    private val thumbWait = ArrayList<EpisodeCover>()
    private var thumbBusy = 0

    private fun pumpThumbs() {
        while (thumbBusy < 2) {
            val v = thumbWait.removeLastOrNull() ?: return
            val url = v.url ?: continue
            if (url in thumbBad || thumbs.get(url) != null) { v.paint(); continue }
            thumbBusy++
            pics.execute {
                val b = NativeNook.mediaThumb(url)?.let { shrink(it) }
                ui.post {
                    thumbBusy--
                    if (isDestroyed) return@post
                    if (b != null) thumbs.put(url, b) else thumbBad += url
                    if (v.url == url) v.paint()
                    pumpThumbs()
                }
            }
        }
    }

    /** 一集的封面，固定 16:9：圖、左上 Wiki 徽章、右下長度、下緣聽到哪。沒有圖就用來源的顏色和名字當封面 */
    private inner class EpisodeCover(ctx: Context) : FrameLayout(ctx) {
        var url: String? = null
        private val name = text("", 17f, col(R.color.fg), true).apply { gravity = Gravity.CENTER; maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(dp(12), dp(8), dp(12), dp(8)) }
        private val pic = ImageView(ctx).apply { scaleType = ImageView.ScaleType.CENTER_CROP }
        private val dur = text("", 11f, Color.WHITE).apply {
            setPadding(dp(5), dp(1), dp(5), dp(1))
            background = GradientDrawable().apply { cornerRadius = dp(4).toFloat(); setColor(0xb3000000.toInt()) }
        }
        val bar = ProgressBar(ctx, null, android.R.attr.progressBarStyleHorizontal).apply { max = 1000; progressTintList = ColorStateList.valueOf(col(R.color.accent)) }
        private val back = GradientDrawable().apply { cornerRadius = dp(8).toFloat() }
        private var tone = 0

        init {
            background = back; clipToOutline = true
            addView(name, LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(pic, LayoutParams(MATCH_PARENT, MATCH_PARENT))
            addView(dur, LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.BOTTOM or Gravity.END).apply { setMargins(0, 0, dp(6), dp(8)) })
            addView(bar, LayoutParams(MATCH_PARENT, dp(3), Gravity.BOTTOM))
        }

        override fun onMeasure(w: Int, h: Int) =
            super.onMeasure(w, MeasureSpec.makeMeasureSpec(MeasureSpec.getSize(w) * 9 / 16, MeasureSpec.EXACTLY))

        fun show(a: JSONObject) {
            url = str(a, "thumb")
            tone = sourceTone(a)
            name.text = a.optString("label")
            dur.text = str(a, "dur"); dur.visibility = if (a.isNull("dur")) View.GONE else View.VISIBLE
            val frac = if (a.isNull("frac")) 0.0 else a.optDouble("frac")
            bar.progress = (frac * 1000).roundToInt()
            bar.visibility = if (frac > 0) View.VISIBLE else View.GONE
            paint()
            if (pic.drawable == null && name.visibility != View.VISIBLE) { thumbWait += this; pumpThumbs() }
        }

        /** 有圖放圖；還在拿是素底；沒有圖、拿不到放來源名 */
        fun paint() {
            val b = url?.let { thumbs.get(it) }
            if (b == null) pic.setImageDrawable(null) else pic.setImageBitmap(b)
            val none = url == null || url in thumbBad
            name.visibility = if (none) View.VISIBLE else View.GONE
            name.setTextColor(tone)
            back.setColor(if (none) androidx.core.graphics.ColorUtils.blendARGB(col(R.color.panel), tone, .22f) else col(R.color.line))
        }
    }

    /** 同一個來源永遠同一色 */
    private fun sourceTone(a: JSONObject) =
        col(listOf(R.color.accent, R.color.blue, R.color.ok, R.color.warn, R.color.bad)[a.optString("source").hashCode().mod(5)])

    private class EpisodeCell(val cover: EpisodeCover, val wiki: TextView, val wikiTap: View, val title: TextView, val src: TextView, val sub: TextView, val more: View)

    /** 一排 epCols 張卡片；最後一排不滿的藏起來（同 ShelfAdapter） */
    private inner class EpisodeAdapter : BaseAdapter() {
        override fun getCount() = (epShown.length() + epCols - 1) / epCols
        override fun getItem(i: Int) = i
        override fun getItemId(i: Int) = i.toLong()

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            val row = (old as? LinearLayout)?.takeIf { it.childCount == epCols } ?: LinearLayout(this@NookActivity).apply {
                setPadding(dp(16), 0, dp(16), dp(12))
                repeat(epCols) { k -> addView(cell(), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { if (k > 0) leftMargin = dp(12) }) }
            }
            for (k in 0 until epCols) bind(row.getChildAt(k), i * epCols + k)
            return row
        }

        private fun cell() = LinearLayout(this@NookActivity).apply {
            orientation = LinearLayout.VERTICAL
            val cover = EpisodeCover(context)
            val wiki = coverTag()
            val tap = FrameLayout(context).apply { setPadding(dp(6), dp(6), dp(16), dp(16)); addView(wiki) }
            cover.addView(tap, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            val title = text("", 14f, col(R.color.fg)).apply { minLines = 2; maxLines = 2; ellipsize = TextUtils.TruncateAt.END; setPadding(0, dp(6), 0, 0) }
            fun small(bold: Boolean) = text("", 12f, col(R.color.muted), bold).apply { maxLines = 1; ellipsize = TextUtils.TruncateAt.END }
            val src = small(true); val sub = small(false)
            val more = iconButton(R.drawable.ic_ellipsis, "更多", size = 20) {}
            addView(cover, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT)); addView(title)
            addView(LinearLayout(context).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48)
                addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; addView(src); addView(sub) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                addView(more)
            })
            foreground = ripple(IN_R)
            tag = EpisodeCell(cover, wiki, tap, title, src, sub, more)
        }

        private fun bind(v: View, i: Int) {
            val c = v.tag as EpisodeCell
            if (i >= epShown.length()) { v.visibility = View.INVISIBLE; v.setOnClickListener(null); c.cover.url = null; return }
            v.visibility = View.VISIBLE
            val a = epShown.getJSONObject(i)
            c.cover.show(a)
            c.title.text = a.optString("title")
            c.src.text = a.optString("label"); c.src.setTextColor(sourceTone(a))
            val frac = if (a.isNull("frac")) 0.0 else a.optDouble("frac")
            // 排進 Wiki 的那幾集改寫做到哪（同電腦版）
            c.sub.text = listOfNotNull(str(a, "step") ?: str(a, "date"), if (frac > 0) "聽到 ${(frac * 100).roundToInt()}%" else null).joinToString(" · ")
            c.sub.visibility = if (c.sub.text.isEmpty()) View.GONE else View.VISIBLE
            // Wiki 徽章：整理好的點了開 wiki 那一頁（同書架）
            val badge = str(a, "badge"); val page = str(a, "page")
            c.wikiTap.visibility = if (badge == null) View.GONE else View.VISIBLE
            c.wiki.text = badge?.let(::wikiWords)
            c.wiki.alpha = if (page != null) 1f else .75f
            c.wikiTap.setOnClickListener(page?.let { p -> View.OnClickListener { openWikiTab(p) } })
            c.wikiTap.isClickable = page != null
            c.wikiTap.contentDescription = listOfNotNull(if (page != null) "開 Wiki 頁" else badge, str(a, "routed")).joinToString("，")
            c.more.visibility = if (str(a, "web") != null || page != null || a.optBoolean("can") || str(a, "routed") != null) View.VISIBLE else View.GONE
            c.more.setOnClickListener { episodeMenu(it, a) }
            v.contentDescription = a.optString("title") + "，" + a.optString("sub")
            v.setOnClickListener { openEpisode(a) }
        }
    }

    private fun toggleZhOne(i: Int) {
        zhOne = if (zhOne == i) -1 else i
        cueAdapter.notifyDataSetChanged()
    }

    private class CueRow(val at: TextView, val line: TextView, val zh: TextView, val one: TextView, val ask: TextView)

    private inner class CueAdapter : BaseAdapter() {
        private fun cues() = ep?.optJSONArray("cues") ?: JSONArray()
        override fun getCount() = cues().length()
        override fun getItem(i: Int): JSONArray = cues().getJSONArray(i)
        override fun getItemId(i: Int) = i.toLong()
        // 講解展開的那句自成一種：重用時不跟別句換來換去，選字、捲動才留得住
        override fun getViewTypeCount() = 3
        override fun getItemViewType(i: Int) = when {
            i == natCue && mode != 1 -> 1
            i == askedOpen && mode == 0 && i in asked -> 2
            else -> 0
        }

        override fun getView(i: Int, old: View?, parent: ViewGroup): View {
            if (getItemViewType(i) == 0) return row(i, old)
            if (getItemViewType(i) == 2) {
                val box = (old as? LinearLayout)?.takeIf { it.tag == "asked" } ?: LinearLayout(this@NookActivity).apply { orientation = LinearLayout.VERTICAL; tag = "asked" }
                val v = row(i, box.getChildAt(0))
                if (v.parent == null) box.addView(v, 0)
                // 框裡有能選的字，清單不會送點擊：這句自己接
                v.setOnClickListener { if (natCue >= 0 || !words.tap(i)) { closeTalk(); NativeNook.mediaPick(i); seekTo(getItem(i).getLong(0)) } }
                while (box.childCount > 1) box.removeViewAt(1)
                asked[i]?.let { box.addView(askedCard(i, it)) }
                return box
            }
            val box = (old as? LinearLayout)?.takeIf { it.tag == "talk" } ?: LinearLayout(this@NookActivity).apply { orientation = LinearLayout.VERTICAL; tag = "talk" }
            val v = row(i, box.getChildAt(0))
            if (v.parent == null) box.addView(v, 0)
            v.setOnClickListener { closeTalk(); cueFollow = true; playFrom(getItem(i).getLong(0)) } // 裡面有能選的字，清單不會送點擊
            cueTalk?.let { t -> if (t.parent !== box) {
                (t.parent as? ViewGroup)?.removeView(t)
                while (box.childCount > 1) box.removeViewAt(1)
                box.addView(t)
            } }
            return box
        }

        private fun row(i: Int, old: View?): View {
            // 收起講解那一下，清單會把展開的那列當一般的列拿來重用：不是字幕列就重做
            val v = old?.takeIf { it.tag is CueRow } ?: LinearLayout(this@NookActivity).apply {
                minimumHeight = dp(48)
                setPadding(dp(8), dp(8), dp(8), dp(8))
                val at = text("", 12f, col(R.color.muted)).apply { setPadding(0, dp(2), dp(12), 0) }
                val line = text("", 17f, col(R.color.fg)).apply { setLineSpacing(0f, 1.15f) }
                addView(at, LinearLayout.LayoutParams(dp(56), WRAP_CONTENT))
                val zh = text("", 14f, col(R.color.muted)).apply { setPadding(0, dp(2), 0, 0) }
                addView(LinearLayout(context).apply { orientation = LinearLayout.VERTICAL; addView(line); addView(zh) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                // 「中」：每句都擺太吵，只出在正在念的、打開中譯的那句（桌面是滑到那句才出）
                val one = text("中", 14f, col(R.color.muted)).apply {
                    gravity = Gravity.CENTER; contentDescription = "看這句的中譯"
                    isFocusable = false // 不然整列點不到
                }
                addView(one, LinearLayout.LayoutParams(dp(48), dp(48)).apply { marginStart = dp(4) })
                // 問過 Natasha 的句子（#1211）：記號＋問過幾次，點了在這句下面看當時的問答
                val ask = text("", 13f, col(R.color.muted)).apply {
                    gravity = Gravity.CENTER; setPadding(dp(12), 0, dp(12), 0); isFocusable = false
                    compoundDrawablePadding = dp(3)
                    setCompoundDrawablesRelative(getDrawable(R.drawable.ic_message_circle)!!.mutate().apply { setBounds(0, 0, dp(16), dp(16)); setTint(col(R.color.muted)) }, null, null, null)
                }
                addView(ask, LinearLayout.LayoutParams(WRAP_CONTENT, dp(48)))
                tag = CueRow(at, line, zh, one, ask)
            }
            val r = v.tag as CueRow
            v.setOnTouchListener { _, e -> words.touch(i, e); false } // 點在哪個字，清單不說
            val c = getItem(i)
            val on = i == curCue
            r.at.text = clock(c.getLong(0))
            r.line.text = cueText(i, c)
            r.zh.text = if (c.isNull(4)) "" else c.optString(4)
            val hasZh = mode == 0 && r.zh.text.isNotEmpty()
            r.zh.visibility = if (hasZh && (zhAll || i == zhOne)) View.VISIBLE else View.GONE
            r.one.visibility = if (hasZh && !zhAll && (on || i == zhOne)) View.VISIBLE else View.GONE
            r.one.setTextColor(col(if (i == zhOne) R.color.accent else R.color.muted))
            r.one.setOnClickListener { toggleZhOne(i) }
            val n = if (mode == 0) asked[i]?.length() ?: 0 else 0
            r.ask.visibility = if (n > 0) View.VISIBLE else View.GONE
            r.ask.text = n.toString()
            r.ask.setTextColor(col(if (i == askedOpen) R.color.accent else R.color.muted))
            r.ask.compoundDrawablesRelative[0]?.setTint(col(if (i == askedOpen) R.color.accent else R.color.muted))
            r.ask.contentDescription = "這句問過 Natasha $n 次，" + if (i == askedOpen) "收起" else "看她之前的回答"
            r.ask.setOnClickListener { toggleAsked(i) }
            // 廣告句變淡（同網頁）；正在念的標亮
            r.line.setTextColor(col(if (c.optBoolean(3)) R.color.muted else R.color.fg))
            r.line.typeface = if (on) SEMI else Typeface.DEFAULT
            v.background = if (on) android.graphics.drawable.InsetDrawable(round(ROW_R, col(R.color.panel)), dp(8), 0, dp(8), 0) else null
            v.setPadding(dp(16), dp(8), dp(16), dp(8)) // InsetDrawable 會改內距
            return v
        }
    }
}
