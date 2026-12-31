package org.quarktech.nook

import android.animation.ValueAnimator
import android.app.Dialog
import android.graphics.Bitmap
import android.graphics.BitmapFactory
import android.graphics.Color
import android.graphics.Rect
import android.graphics.drawable.GradientDrawable
import android.media.AudioManager
import android.net.Uri
import android.os.SystemClock
import android.text.TextUtils
import android.view.Gravity
import android.view.KeyEvent
import android.view.MotionEvent
import android.view.View
import android.view.ViewGroup
import android.view.inputmethod.EditorInfo
import android.widget.EditText
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.MediaController
import android.widget.ScrollView
import android.widget.TextView
import android.widget.VideoView
import org.json.JSONArray
import org.json.JSONObject
import org.quarktech.voice.MIC_ASK
import org.quarktech.voice.Recorder
import org.quarktech.voice.Speaker
import org.quarktech.voice.plugged
import java.util.concurrent.Executor
import java.util.concurrent.Executors

/** 要點一行一行寫出來：一行多久 */
private const val WRITE_MS = 350L
/** 翻頁、作答多久後存進度（連翻只存最後一次） */
private const val SAVE_MS = 1000L
/** 念稿時多久看一次念完沒；念完停一下再換下一句（#603） */
private const val POLL_MS = 200L
private const val GAP_MS = 600L

/**
 * 上課（#553，同桌面 lesson.rs）：黑板、講解、字幕、分段列。看到第幾張和作答都在 nook-jni 的 lesson.rs，
 * 這裡照它給的樣子畫、按它說的時間去送；轉向、摺開摺合重建時再拿一次就接得上。
 * 寬的時候黑板在左、講解在右各自捲；窄的時候講解接在黑板下面
 */
internal class Lesson(private val act: NookActivity) {
    // 送作答、進度照順序，不擋教室頁那條
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-lesson") }
    /** 在上誰的課；null 是沒在上課 */
    var tutor: String? = null
        private set
    val shown get() = tutor != null
    /** 這位老師的手寫板是哪一塊（[Boards]）：換一位就是另一塊 */
    internal val padKey get() = "tutor:" + tutor.orEmpty()
    /** 附的圖拿到了 */
    internal fun pictured() { val v = j ?: return; if (shown && handBox?.isAttachedToWindow == true) { handDrawn = ""; drawHand(v) } }
    /** 現在的樣子（lessonView）；還沒拿到是 null */
    private var j: JSONObject? = null
    private var note: String? = null
    /** 換課、離開、登出加一：之前的回來就丟掉 */
    private var epoch = 0
    /** 進教室一次加一：按了「再試一次」，卡住的那次晚回來不蓋掉 */
    @Volatile private var loads = 0
    private var front = false
    private var host: LinearLayout? = null
    private var drawnAt = -1
    private var main: ScrollView? = null
    /** 字幕：老師正在講的那句，在他旁邊、控制列上面，捲到哪都看得到 */
    private var words: TextView? = null
    /** 右下角的老師（同 Natasha）：換張、作答重畫時留著同一塊，不閃；設定換了才重做 */
    private var fig: View? = null
    private var figFor = ""
    /** 人物的樣子要的，畫圖執行緒讀：這句的語氣、字、多長（沒出聲時嘴動多久）、答案每句的語氣、寫板書到什麼時候 */
    @Volatile private var mood: String? = null
    @Volatile private var saying = ""
    @Volatile private var sayingMs = 0L
    @Volatile private var feels = listOf<String?>()
    @Volatile private var writingTill = 0L
    /** 這張講解帶圖：講到圖那句轉頭看它 */
    @Volatile private var figHere = false
    @Volatile private var asking = false
    /** 正在播的老師的動畫 */
    private var film: Dialog? = null
    /** 講解控制列（#618）：換句時只重畫這條 */
    private var ctl: LinearLayout? = null
    /** 講解那塊：換句時只重畫它，標出老師講到的那句（#762） */
    private var talkBox: LinearLayout? = null
    /** 講解裡標著的那句：哪塊字、從哪到哪（回答在念時不標，是 null） */
    private var talkSaid: Triple<TextView, Int, Int>? = null
    /** 他自己把那句捲出去了：不拉回來，翻張、點一句、選答案、接著講才又跟 */
    private var talkAway = false
    /** 用老師的聲音念對白（#603）；念不出來的原因記在 mute，這堂就不再念、改看字 */
    @Volatile private var voice: Speaker? = null
    @Volatile private var mute: String? = null
    /** 念到哪張哪句、那句什麼時候開始、有沒有聽到聲音 */
    private var spoken = ""
    @Volatile private var since = 0L
    private var heard = false
    /** 現在這張的圖：哪一張、多寬畫的 */
    private var pic: Pair<String, Bitmap>? = null
    /** 這張（第幾張）的景深：重畫黑板時不用再拿一次 */
    private var deep: Pair<Int, Deep>? = null
    /** 最後領的編號：景深、立體模型各只留這一號的，別號的畫不出來了 */
    private var deepNo = 0
    private var spinNo = 0
    /** 這張（第幾張）的立體模型；開不出來也記著，重畫黑板時不用再試，翻到別張再翻回來才再拿 */
    private var spin: Pair<Int, Spin?>? = null
    /** 這張問過的題裡的圖：老師邊寫邊重畫時不用再畫一次 */
    private val askFigs = Figs(act, "老師畫的圖", "（圖：畫不出來）", NativeNook::lessonHandFigure, { figSize(false).second }) { v, put ->
        val m = main
        if (m == null) put() else { handTouch = false; keepBelow(m, v, m.scrollY + m.height / 3, put) }
    }
    /** 舉手區（#643）：老師邊寫邊更新只重畫問過的那幾題；輸入列不動（焦點、打到一半的字都留著） */
    private var handBox: LinearLayout? = null
    /** 延伸問題那一排（內螢幕）；外螢幕接在問過的題下面，是 null */
    private var handMore: LinearLayout? = null
    private var handDrawn = ""
    /** 上次畫了幾題、最後一題寫到哪（要不要跟著捲） */
    private var handAsks = 0
    /** 舉手的回答跟到最下面：他問了一題起，自己捲走就不跟，捲回最下面又跟 */
    private var handFollow = false
    private var handTouch = false
    /** 正在念的那句在哪個字框的第幾個字 */
    private var markedAt: Pair<android.widget.TextView, Int>? = null
    /** 他自己按「上課」進來的：課拿到了就開始聽 */
    private var hearNext = false
    private var handWords: String? = null
    /** 老師正在寫的那題：等的那一行，或寫到哪的字；只換它，不整塊重畫 */
    private var handLive: ((JSONObject) -> Unit)? = null
    private var handStepped = 0L
    /** 舉手的答案念的每一句、是哪一張的、念到第幾句、正在念（含暫停）；控制列同 Natasha（act.sayBar） */
    private val answer = ArrayList<String>()
    private var answerFor = -1
    /** 正在答的那題寫完就好、不念（改去跟 Natasha 說話、耳機拔了）；問下一題再念。[handNote] 是為什麼 */
    private var hushed = false
    private var handNote: String? = null
    /** 問的時候接著的耳機、喇叭 */
    private var handPlugged: Set<Pair<Int, String>>? = null
    private var answerAt = 0
    /** 答案還在寫、念到哪接到哪；按了停、去聽別的就不接 */
    private var answerOn = false
    private var answering = false
    /** 念回答的那一排：在下面換掉講課的那一排（[lowBox]），不會有兩排播放鍵 */
    private var answerBox: LinearLayout? = null
    private var lowBox: LinearLayout? = null
    /** 舉手區那顆「再聽一次」，念不出來時寫為什麼 */
    private var answerMore: LinearLayout? = null
    private var answerDrawn: List<Any?>? = null
    /** 念的每一句在哪一題的哪裡（byte）；那題畫在哪、現在標著哪句 */
    private val spots = ArrayList<Triple<Long, Int, Int>>()
    private val askRich = HashMap<Long, Pair<String, Rich>>()
    private var marked: Triple<Long, Int, Int>? = null
    /** 他說了「等一下」：停在這裡等他下一句（同 Natasha 的 natStay） */
    internal var wait = false
        private set
    /** 課是為了一句問話才停的：答完念完、安靜幾秒自己接著講（[goOnLoop]）。他按停的、拔耳機停的不算 */
    private var resume = false
    /** 問的是 Natasha；她念完了沒（收起她也記得） */
    private var askedHer = false
    private var herTold = false
    /** 正在數那幾秒：輸入那一列寫「沒有要問就接著講課」 */
    internal var resting = false
        private set
    /** 在講課（人物、麥克風那條執行緒讀） */
    @Volatile private var lecturing = false
    private var handQ: EditText? = null
    private var handGo: ImageView? = null
    /** 輸入列上面那行：沒送成、為什麼不念 */
    private var handTip: LinearLayout? = null
    /** 按住說話舉手（同 Natasha 那顆）：錄音中、往上滑要取消、放開後聽寫中 */
    private var handMic: TextView? = null
    @Volatile private var rec: Recorder? = null
    private var recCancel = false
    internal var hearing = false
        private set(v) { val was = field; field = v; if (was != v) act.boards.hears(padKey) }
    /** 第幾次聽寫：聽寫中再按一下就取消，晚到的結果不理 */
    private var hears = 0

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)
    private fun str(o: JSONObject, k: String) = act.str(o, k)
    private fun objs(a: JSONArray?) = a?.let { (0 until it.length()).map(it::getJSONObject) } ?: emptyList()
    private fun text(s: String, size: Float, c: Int, bold: Boolean = false) = act.text(s, size, c, bold)
    /** 板子的底和字，跟著外觀走（nook-core look.rs 的 Board） */
    private fun ink(k: String) = act.look.getJSONObject("board").getInt(k) or (0xFF shl 24)
    private fun chalk(x: JSONObject, size: Float, c: Int = ink("ink")) = Rich(act).line(x, size, c).apply { setTextIsSelectable(false) }
    private fun box(gap: Int = 0) = LinearLayout(act).apply {
        orientation = LinearLayout.VERTICAL
        if (gap > 0) { showDividers = LinearLayout.SHOW_DIVIDER_MIDDLE; dividerDrawable = GradientDrawable().apply { setSize(0, dp(gap)); setColor(0) } }
    }
    private fun frame(r: Int, fill: Int, line: Int) = GradientDrawable().apply { cornerRadius = dp(r).toFloat(); setColor(fill); setStroke(dp(1), line) }

    // ---- 進出、送 ----

    private val save = Runnable { send { NativeNook.lessonSync(true) } }
    private val again = Runnable { if (front) send(NativeNook::lessonFinish) }
    private val poll = Runnable { if (act.tab == 6) load() }
    private val handTick = Runnable { if (act.tab == 6) hand() }
    private val talk: Runnable = Runnable {
        // 切到別頁：這句不念了，回來再從這句念
        if (act.tab != 6) { if (!act.teacherChatting) hush(); return@Runnable }
        // 他在說話：停在這句
        if (held) { act.ui.postDelayed(talk, POLL_MS); return@Runnable }
        val s = voice
        heard = heard || (s?.level ?: 0f) > 0f
        val wait = if (heard) GAP_MS else j?.optLong("lineMs") ?: 0
        if (s?.speaking == true || SystemClock.uptimeMillis() - since < wait) act.ui.postDelayed(talk, POLL_MS) else nextLine()
    }
    private fun quiet(vararg rs: Runnable) = rs.forEach(act.ui::removeCallbacks)

    fun open(id: String) { begin(id); hearNext = true; act.render(); load() }

    /** Activity 重建（摺疊換螢幕）：Rust 那邊還在就接著上，不在就重拿（進度在後端）。cold：關掉再開，老師先停著，按「繼續講」才念 */
    fun restore(id: String, cold: Boolean) {
        begin(id)
        still = cold
        j = view()?.takeIf { it.optString("tutor") == id }?.let(::stay)
        if (j == null) load()
    }

    private var still = false
    private fun stay(v: JSONObject): JSONObject {
        if (!still || v.has("error")) return v
        still = false
        return if (v.optBoolean("paused") || v.optBoolean("told")) v else NativeNook.lessonDo("pause", 0)?.let(::JSONObject) ?: v
    }

    private fun begin(id: String?) { act.teacherOff(null); epoch++; hears++; film?.dismiss(); quiet(save, again, poll, talk, handTick, handLoop); hush(); stay(); talkAway = false; handStepped = 0; rec?.stop(true); rec = null; hearing = false; mute = null; wait = false; spots.clear(); askRich.clear(); marked = null; handFollow = false; hearNext = false; still = false; tutor = id; j = null; note = null; pic = null; deep = null; spin = null; askFigs.forget(); askFigs.close(); drawnAt = -1; answer.clear(); hushed = false; handNote = null; handPlugged = null; handQ?.setText("") }

    fun close() {
        begin(null)
        net.execute { NativeNook.lessonClose() }
        act.render()
    }

    /** 登出：Rust 那邊由 sign_out、set_token 清，還沒送的不送 */
    fun reset() = begin(null)
    fun destroy() { voice?.close(); net.shutdown() } // 排著的（存進度）跑完才停

    fun pause() {
        front = false
        film?.dismiss()
        micDrop()
        quiet(save, again, poll, talk, handTick, handLoop, goOnLoop)
        leave()
        if (shown) net.execute { NativeNook.lessonSync(true) }
    }

    /** 離開這頁、App 到後面：正在念的停掉；一直聊的只暫停，回來從停的地方接著 */
    internal fun leave() { if (act.teacherChatting) voice?.pause(true) else hush() }

    fun resume() { front = true; if (shown && j != null) view()?.let(::show); if (resume) goOnStart() }

    private fun work(f: () -> String, on: Executor = net, done: (JSONObject) -> Unit) {
        val e = epoch
        on.execute {
            val got = JSONObject(f())
            act.ui.post {
                if (act.isDestroyed || e != epoch || !act.signedIn) return@post
                if (got.optBoolean("login")) act.signOut("登入過期了，請重新登入") else done(got)
            }
        }
    }

    /** again：上一次卡著，不排在它後面；平常要排在存進度、離開上一堂後面 */
    private fun load(again: Boolean = false) {
        val id = tutor ?: return
        act.teacherOff(null)
        val n = ++loads
        act.wait("lesson")
        if (note != null) { note = null; j = null; fill() }
        // 排隊時又按了「再試一次」：這次不用拿了，拿了會蓋掉正在上的
        work({ if (n == loads) NativeNook.lessonLoad(id) else "{}" }, if (again) act.load else net) {
            if (n != loads) return@work
            pic = null; deep = null; spin = null; drawnAt = -1; stay()
            // 接回來的這堂已經沒了：回課表
            if (still && it.optBoolean("gone")) { close(); act.toast("上次那堂課打不開了：${it.optString("error")}") } else take(stay(it))
            // 課自己換節、還原畫面的不算他按的；人已經不在這頁就不開
            if (hearNext) { hearNext = false; if (front && act.tab == 6) act.opening(true) }
        }
    }

    /** 送完只拿最新的樣子回來；有變（沒記到、連續天數、小結）才重畫 */
    private fun send(f: () -> String) = work(f) {
        val (old, v) = (j ?: return@work) to (view() ?: return@work)
        j = v
        timers(v)
        if (listOf("writeNote", "study", "end").any { k -> "${old.opt(k)}" != "${v.opt(k)}" }) fill()
    }

    private fun view() = NativeNook.lessonView()?.let(::JSONObject)?.takeUnless { it.has("error") }
    private fun tap(what: String, i: Int = 0) { NativeNook.lessonDo(what, i)?.let { take(JSONObject(it)) } }
    /** 翻到哪一張了：聽寫回來對得上才送 */
    internal val page get() = epoch to drawnAt
    private fun take(v: JSONObject) { if (v.has("error")) { note = v.optString("error"); fill() } else show(v) }

    private fun go(i: Int) {
        tap("go", i)
        // 問到一半翻頁：這張從頭講起，不用再按繼續；Natasha 還在答的等她念完
        if (resume && !(askedHer && act.herTurn) && j?.optBoolean("paused") == true) lineDo("pause")
        val v = j ?: return
        say("第 ${v.optInt("at") + 1} 張，共 ${v.optInt("n")} 張：${v.optJSONObject("head")?.optString("text")}")
    }

    private fun pick(i: Int) {
        talkAway = false
        tap("pick", i) // 選了就從講解第一句念
        if (act.herTurn) { hold(); askedNatasha() } // Natasha 還在答：等她念完
        val x = j?.optJSONObject("explain") ?: return
        say(verdict(x))
        if (x.has("ok")) act.avAnswered(x.optBoolean("ok"))
    }

    @Suppress("DEPRECATION") // 換張、答對沒是按了才變的，念一次就好
    private fun say(s: String) { host?.announceForAccessibility(s) }
    private fun verdict(x: JSONObject) = if (x.optBoolean("ok")) "答對了" else "這題沒選對"

    private fun show(v: JSONObject) { j = v; timers(v); fill() }

    /** 照 lessonView 說的：作答、完成馬上送，進度等一下再存，備課中、還在判過關過一陣子再問 */
    private fun timers(v: JSONObject) {
        quiet(save, again, poll)
        handTimer(v)
        if (!front) return
        if (v.optBoolean("save")) act.ui.postDelayed(save, SAVE_MS)
        if (v.optBoolean("send")) send { NativeNook.lessonSync(false) }
        if (v.optBoolean("finish")) send(NativeNook::lessonFinish)
        v.optLong("again").takeIf { it > 0 }?.let { act.ui.postDelayed(again, it) }
        v.optLong("poll").takeIf { it > 0 }?.let { act.ui.postDelayed(poll, it) }
    }

    // ---- 舉手問老師（#643）：讀、送、問進度都在 Rust 的 lessonHand，這裡只排時間和畫 ----

    /** 換了張馬上讀這張問過的；正在盯老師答就照 handIn 的時間再問 */
    private fun handTimer(v: JSONObject) {
        quiet(handTick)
        if (front && v.optJSONObject("hand")?.optBoolean("asking") == true) { quiet(handLoop); act.ui.postDelayed(handLoop, TYPE_MS) }
        if (!front || v.isNull("handIn") || !v.has("handIn")) return
        act.ui.postDelayed(handTick, v.optLong("handIn"))
    }

    /** 問過的題、送問題、等老師答都不排在 net：存進度卡住時照樣用得了（同聽寫） */
    private fun hand() = work({ NativeNook.lessonHand() }, act.load) { got ->
        act.boards.refresh(got.optBoolean("ink")) // 沒送成的也要放開那顆鈕
        got.optJSONArray("renamed")?.let { act.pictures.sent(it.getLong(0), it.getLong(1)) }
        if (!got.has("at")) return@work
        // 路上又問了、停了、翻了張：畫面照現在的，不照這次的
        val v = view() ?: return@work
        if (v.optInt("at") != drawnAt) return@work show(v)
        j = v
        handTimer(v)
        handStep()
        // 打斷之前寫好、晚到的句子不念
        if (got.optInt("at") == drawnAt && got.optInt("handNo") == v.optInt("handNo")) handSay(got)
    }

    /** 老師在答：等的那行每秒換秒數、寫到一半的字一點一點長出來（不連網） */
    private fun handStep() {
        quiet(handLoop)
        val v = j ?: return
        val now = SystemClock.uptimeMillis()
        val got = NativeNook.lessonHandStep(if (handStepped == 0L) TYPE_MS else now - handStepped)?.let(::JSONObject)
        got?.optJSONObject("hand")?.let { v.put("hand", it) }
        drawHand(v)
        val go = front && got?.optBoolean("go") == true
        handStepped = if (go) now else 0
        if (go) act.ui.postDelayed(handLoop, TYPE_MS)
    }
    private val handLoop = Runnable { handStep() }

    /** 老師寫好幾句就先念幾句：用老師的聲音，講解先停（要繼續按「繼續講」），後面寫好的接著念；不在這頁、正在錄音就先不念（控制列可以按念） */
    private fun handSay(v: JSONObject) {
        val say = v.optJSONArray("handSay") ?: return
        if (say.length() == 0) return
        val here = front && act.tab == 6
        if (v.optBoolean("handFirst")) { answer.clear(); spots.clear(); feels = listOf(); answerAt = 0; answerFor = v.optInt("at")
            if (!hushed && handPlugged?.let { it != act.audio.plugged() } == true) unread(EARS)
            if (hushed && handNote == null && voiced) unread(UNREAD)
            // 一直聊時離開這頁只是暫停：先排著，回來接著念
            answerOn = (here || act.teacherChatting) && !hushed
        }
        val from = answer.size
        (0 until say.length()).mapTo(answer, say::getString)
        v.optJSONArray("handSpots")?.let { a -> (0 until a.length()).mapTo(spots) { i -> a.getJSONArray(i).let { Triple(v.optLong("handAsk"), it.getInt(0), it.getInt(1)) } } }
        feels = feels + v.optJSONArray("handFeels")?.let { f -> (0 until f.length()).map { i -> if (f.isNull(i)) null else f.getString(i) } }.orEmpty()
        when {
            !answerOn || !here && !act.teacherChatting -> answerFill()
            answering -> { for (k in from until answer.size) speaker().say(answer[k], k + 1); answerFill() }
            else -> answerPlay(from) // 頭一句，或前面寫好的念完了在等
        }
    }

    /** 自己按的：上一句、下一句、重聽、點一句。要聽了，「等一下」就不等了 */
    private fun answerSeek(i: Int) { wait = false; answerPlay(i) }

    /** 答案從第 i 句念到最後；老師的講解先停 */
    private fun answerPlay(i: Int) {
        if (i !in answer.indices || !voiced) return
        hold()
        if (held) speaker().pause(true) // 他在說話：先排著，說完再念
        for (k in i until answer.size) speaker().say(answer[k], k + 1)
        answerAt = i; answering = true; answerOn = true
        answerTick()
    }

    /** 暫停／繼續；念完了按就從頭再念 */
    private fun answerPause() {
        val s = voice
        if (!answering || s == null) return answerSeek(0)
        wait = false // 「等一下」之後按繼續＝不等了
        s.pause(!s.paused)
        answerFill()
    }

    /** 念的時候每 0.2 秒看念到哪句；念完、停掉就收。切到別頁這句就不念了 */
    private fun answerTick() {
        quiet(answerLoop)
        if (answering && act.tab != 6 && !act.teacherChatting) hush()
        val s = voice
        if (answering && s != null) {
            if (s.now > 0) answerAt = s.now - 1
            answering = s.speaking
        }
        answerMark()
        answerFill()
        if (answering) act.ui.postDelayed(answerLoop, POLL_MS)
    }
    private val answerLoop = Runnable { answerTick() }

    /** 念到哪句就標回答裡的那句（同 Natasha） */
    private fun answerMark() {
        val now = spots.getOrNull(answerAt)?.takeIf { answering && askRich.containsKey(it.first) }
        if (now == marked) return
        marked?.let { (id, _, _) -> askRich[id]?.let { (s, r) -> r.mark(s, 0, 0) } }
        marked = now
        markedAt = now?.let { (id, from, to) -> askRich[id]?.let { (s, r) -> r.mark(s, from, to) } }
        if (handFollow) return handAim()
        val (v, at) = markedAt ?: return
        val m = main ?: return
        // 看得到舉手那塊才跟著捲；自己往上看黑板了不拉回來
        val b = handBox ?: return
        v.post {
            val l = v.layout?.takeIf { v.isAttachedToWindow && at <= v.length() } ?: return@post
            val row = l.getLineForOffset(at)
            val box = Rect(0, 0, 1, b.height)
            val q = Rect(0, l.getLineTop(row), 1, l.getLineBottom(row)).also { it.offset(0, v.totalPaddingTop) }
            runCatching { m.offsetDescendantRectToMyCoords(b, box); m.offsetDescendantRectToMyCoords(v, q) }.onFailure { return@post }
            if (box.top < m.scrollY + m.height && q.bottom > m.scrollY + m.height) m.smoothScrollTo(0, q.top - m.height / 3)
        }
    }

    /** 那塊字的第 from 到 to 個字在整頁的哪裡（跟 scrollY 同一個算法） */
    private fun lineAt(m: ScrollView, v: TextView, from: Int, to: Int): Rect? {
        val l = v.layout?.takeIf { v.isAttachedToWindow && to <= v.length() } ?: return null
        val r = Rect(0, l.getLineTop(l.getLineForOffset(from)), 1, l.getLineBottom(l.getLineForOffset(maxOf(from, to - 1)))).also { it.offset(0, v.totalPaddingTop) }
        return r.takeIf { runCatching { m.offsetDescendantRectToMyCoords(v, r) }.isSuccess }
    }

    /** 念到的那句捲進來看得到（只捲剛好的量）。在看回答、他自己捲走了不拉；剛翻到的第一句先留著看黑板 */
    private fun talkAim() {
        val m = main ?: return
        m.post {
            val (v, from, to) = talkSaid ?: return@post
            if (main !== m || talkAway || handFollow || telling) return@post
            val r = lineAt(m, v, from, to) ?: return@post
            val first = j?.let { it.optInt("lineAt") == 0 && it.optJSONObject("explain")?.has("ok") != true } == true
            val y = when {
                r.top < m.scrollY -> r.top - dp(24)
                r.bottom > m.scrollY + m.height && !first -> minOf(r.bottom + dp(64) - m.height, r.top - dp(12))
                else -> return@post
            }
            handTouch = false
            m.smoothScrollTo(0, maxOf(0, y))
        }
    }

    /** 問了之後該停在哪（同 Natasha 的 natAim）：盡量看到舉手那塊的最下面，正在念的那句不捲出去；自己捲走了不拉 */
    private fun handAim() {
        val m = main ?: return
        if (!handFollow) return
        m.post {
            val area = handBox?.parent as? View
            if (!handFollow || main !== m || area?.isAttachedToWindow != true) return@post
            val box = Rect(0, 0, 1, area.height)
            val said = markedAt?.takeIf { marked != null }?.let { (v, at) ->
                v.layout?.takeIf { v.isAttachedToWindow && at <= v.length() }?.let { l ->
                    val row = l.getLineForOffset(at)
                    v to Rect(0, l.getLineTop(row), 1, l.getLineBottom(row)).also { it.offset(0, v.totalPaddingTop) }
                }
            }
            runCatching { m.offsetDescendantRectToMyCoords(area, box); said?.let { (v, r) -> m.offsetDescendantRectToMyCoords(v, r) } }.onFailure { return@post }
            val end = (box.bottom + dp(12) - m.height).coerceIn(0, maxOf(0, m.getChildAt(0).height - m.height))
            val top = maxOf(0, said?.second?.let { minOf(end, it.top - dp(12)) } ?: end)
            if (top > m.scrollY || said?.second?.let { it.top < m.scrollY } == true) { handTouch = false; m.scrollTo(0, top) }
        }
    }

    /** 測試版印的那行（[NookActivity.askTrace]）：老師這邊最後一題 */
    internal fun askTrace(): String {
        val h = j?.optJSONObject("hand")?.takeIf { shown } ?: return ""
        val a = h.optJSONArray("asks")?.let { it.optJSONObject(it.length() - 1) } ?: return ""
        val words = a.optString("words"); val waiting = a.optBoolean("waiting"); val n = if (waiting) 0 else words.toByteArray().size
        return "老師 字=$n/$n 念=${if (answering) voice?.now ?: 0 else 0}/${answer.size} 聲音等=${voice?.takeIf { answering }?.prep ?: 0} 等=${if (waiting) words else ""} 註=${str(h, "note") ?: handNote ?: mute ?: ""}"
    }

    /** 輪到念回答：在念，或前面寫好的念完了在等下一句 */
    private val telling get() = answering || answerOn && asking && answer.isNotEmpty()

    /** 講解那句標不標：在念老師或 Natasha 的回答時不標（那邊標著，一次只標一處），接著講再回來 */
    private val marking get() = !telling && !(askedHer && resume)

    /** 念回答時下面換成念回答的那一排，講解的標記也先收掉（一次只標一處）；念完換回來 */
    private fun answerFill() {
        val c = answerBox ?: return
        val paused = answering && voice?.paused == true
        val on = act.look.getBoolean("voice") || act.teacherChatting
        val prep = voice?.takeIf { answering }?.prep ?: 0
        val state = listOf(answer.firstOrNull(), answer.size, answerAt, answering, paused, on, mute, prep, spots.size, telling)
        if (state == answerDrawn) return
        val was = answerDrawn?.last()
        answerDrawn = state
        val m = mute
        val bar = telling && on && m == null
        c.visibility = if (bar) View.VISIBLE else View.GONE
        lowBox?.visibility = if (bar) View.GONE else View.VISIBLE
        if (was != telling) talkFill()
        answerMore?.let { b ->
            b.removeAllViews()
            // 念不出來就寫原因（有字幕的張寫在字幕下面）
            if (answer.isNotEmpty() && on && !bar) {
                if (m == null) b.addView(row(act.soft("再聽一次") { answerSeek(0) }))
                else if (j?.isNull("line") != false) b.addView(text(m, 12f, col(R.color.muted)))
            }
            b.visibility = if (b.childCount == 0) View.GONE else View.VISIBLE
        }
        if (bar) act.sayBar(c, answer, answerAt, answering, paused, ::answerSeek, ::answerPause, slim = spots.size == answer.size, prep = prep) { hush(); answerMark(); answerFill() }
    }

    /** 課講到一半 */
    private val running get() = j?.let { !it.optBoolean("paused") && !it.optBoolean("told") && it.optInt("lines") > 0 } == true

    /** 老師講到一半先停下來；已經暫停的只停掉正在念的 */
    internal fun hold() {
        j ?: return
        if (running) pauseToAnswer() else { hush(); tick() }
    }

    /** 為了一句問話停下來：盯到答完念完、安靜幾秒就接著講 */
    private fun pauseToAnswer() { stay(); resume = true; lineDo("pause"); goOnStart() }

    /** 停在這句等他按，不自己接著講 */
    internal fun stay() { quiet(goOnLoop); val hers = askedHer; resume = false; askedHer = false; herTold = false; resting = false; if (hers) talkFill() }

    /** 講到一半問了 Natasha：她答完念完也接著講 */
    internal fun askedNatasha() { askedHer = resume; herTold = false; if (askedHer) talkFill() }

    /** 重新數：離開過這頁、剛停下來的都從零起 */
    private fun goOnStart() {
        quiet(goOnLoop)
        NativeNook.lessonGoOn(SystemClock.uptimeMillis(), false, false, false)
        resting = false
        if (front) act.ui.postDelayed(goOnLoop, POLL_MS)
    }

    /** 規則在 nook-core 的 seat::GoOn（同電腦版），這裡只說現在的樣子。只放老師的聲音，不碰麥克風 */
    private val goOnLoop: Runnable = Runnable { goOnTick() }
    private fun goOnTick() {
        if (!resume || j?.optBoolean("paused") != true) { resting = false; return }
        herTold = askedHer && (herTold || act.herTold)
        val her = askedHer && act.herTurn
        val got = NativeNook.lessonGoOn(SystemClock.uptimeMillis(), true, told || herTold && !her, front && act.tab == 6 && !held && !her && act.hushed)
        resting = got == 1
        if (got == 2) lectureOn() else act.ui.postDelayed(goOnLoop, POLL_MS)
    }

    /** 在講的課停在這句；正在念的回答不動 */
    private fun yieldLesson() { if (running) pauseToAnswer() }

    /** 他在說話、叫等一下、人不在這頁：不出聲、不往下講 */
    private val held get() = wait || rec != null || hearing || act.teacherHeld

    // ---- 一直聊（同 Natasha，NookActivity 的 chat*） ----

    /** 這張有舉手那一列 */
    internal val canAsk get() = shown && j?.has("hand") == true
    /** 按著說話、在聽寫 */
    internal val taping get() = rec != null || hearing
    /** 2 在念（講課、回答）、1 在想；麥克風那條執行緒也問 */
    internal fun hers() = if (loud || lecturing && !wait) 2 else if (asking) 1 else 0
    /** 老師已經寫出字了 */
    internal val writing get() = j?.optJSONObject("hand")?.optBoolean("writing") == true
    /** 剛念的兩句：聽到的是老師自己就不要 */
    internal fun justSaid() = if (answering) answer.subList(maxOf(0, answerAt - 1).coerceAtMost(answer.size), minOf(answer.size, answerAt + 1)).joinToString("") else str(j ?: JSONObject(), "lineSaid").orEmpty()
    /** 老師的回答整段念完了（按停的、沒念的、念不出來的不算） */
    private val told get() = !wait && voiced && answerOn && !answering && !asking
    /** 接著講課 */
    internal fun lectureOn() { if (j?.optBoolean("paused") == true && (j?.optInt("lines") ?: 0) > 0) { hush(); lineDo("pause") } }

    /** 老師這邊要說一句給他看（輸入列上面）；null 清掉 */
    internal fun tell(s: String?) { handNote = s; tipFill() }
    /** 沒送成的那句放回輸入框 */
    internal fun unsaid(s: String) { handQ?.apply { append(s); setSelection(length()) } }

    /** 他說了「等一下」：課和回答都停在這裡，還在寫的照樣寫完、先不念 */
    internal fun holdOn() { yieldLesson(); wait = true; voice?.pause(true); answerFill() }

    /** 他說了「繼續」：停著的回答接著念，不然課接著講；沒有停著的回 false（那就是一句問話）。不換張、不交答案 */
    private fun goOn(): Boolean {
        val waited = wait
        if (!waited && (asking || answering)) return false
        val paused = j?.let { it.optBoolean("paused") && it.optInt("lines") > 0 } == true
        wait = false
        voice?.pause(false)
        if (!asking && !answering && paused) lectureOn()
        answerFill()
        return waited || paused
    }

    /** 他打的、說的一句，回有沒有收下。「等一下」「繼續」只管停和接著講；其他的問出去就開始一直聊（by 同 Natasha 的 natTell） */
    internal fun say(q: String, spoken: Boolean, by: String = "type", board: Long = act.boards.freeze(padKey)): Boolean {
        if (NativeNook.holdOnly(q)) { holdOn(); return true }
        if (NativeNook.goOnOnly(q) && goOn()) return true
        if (q.isBlank() || j?.has("hand") != true) return false
        val ink = act.boards.still(padKey, board)
        var ok = false
        if (act.teacherChatting && spoken) ok = ask(q, spoken, ink) // 聊天裡講的一句
        else act.chatAsk(true, by) { ok = ask(q, spoken || by == "say" && act.teacherChatting, ink) }
        if (ok) act.boards.asked(padKey, ink) // 再送一次的不算：他剛按的「這句不帶」是下一句的
        return ok
    }

    /** 他聽到哪：正在念第幾題的第幾個 byte；沒在念是 -1 和寫到一半的看到哪（開著念稿就是還沒聽到）。要在 [hush] 之前拿 */
    private fun heardAt(): Pair<Long, Int> {
        val now = voice?.now ?: 0
        val (id, from, to) = spots.getOrNull(if (now > 0) now - 1 else answerAt)?.takeIf { answering } ?: return -1L to if (voiced) 0 else Int.MAX_VALUE
        return id to if (now > 0) to else from
    }

    /** 換他說：課和回答都停下來，寫到一半的叫後端停；還沒開口的先不動，他真的問了才跟那句一起答 */
    internal fun cutIn() {
        val (on, end) = heardAt()
        yieldLesson(); hush(); answerMark()
        NativeNook.lessonCut(on, end)?.let { cutOff(JSONObject(it)) }
        answerFill()
    }

    private fun cutOff(v: JSONObject) {
        if (!v.isNull("cut")) v.getLong("cut").let { id -> act.pics.execute { NativeNook.lessonInterrupt(id) } }
        j = v
        drawHand(v)
    }

    /** 開始聊了：正在念的這句從頭再念，改走通話那條路，麥克風才消得掉老師的聲音 */
    internal fun chatOn() {
        // 按住說話問的也會走到這裡：為了那句停下來的課（resume）照樣等答完接著講
        wait = false; hushed = false
        if (voice?.speaking != true || voice?.paused == true) return
        if (answering) answerPlay(answerAt) else { hush(); tick() }
    }

    /** 換了老師念多快：正在念的從這句用新的重念，暫停著的還是暫停 */
    private fun paced() {
        val s = voice?.takeIf { it.speaking } ?: return
        val paused = s.paused
        if (answering) answerPlay(answerAt) else { hush(); tick() }
        if (paused) s.pause(true)
        answerFill()
    }

    /** 不聊了：念到一半的回答停掉、後面的也不念（字照樣寫完）；老師還沒開口的照樣念，unread（不是他按的）就不念 */
    internal fun chatStop(unread: Boolean) {
        wait = false
        if (answering) { if (asking) hushed = true; hush() } else if (unread && asking) hushed = true
        voice?.stop() // 關了通話模式，剩下的會換到別的地方出聲
        spoken = ""
    }

    /** 麥克風關好了：在講的課從這句接著講；stop（停著的、不是他按的）就停在這句，不會突然出聲 */
    internal fun chatOver(stop: Boolean) { if (stop) { val on = running; hold(); if (on) stay() } else tick(); answerFill() }

    private val voiced get() = mute == null && (act.look.getBoolean("voice") || act.teacherChatting)

    /** 正在答的那題照樣寫完、不念 */
    private fun unread(why: String?) {
        hushed = true
        if (why != null && voiced) tell(why)
    }

    /** 改去跟 Natasha 說話：老師先停，還沒開口的也不念，不蓋過去、不錄進去 */
    internal fun giveWay() {
        hold()
        if (asking) unread(null)
    }

    /** 耳機拔了：在念的停在這句，還沒開口的也不念 */
    internal fun unplugged() {
        val on = voice?.speaking == true
        if (on) hold()
        if (on || asking) unread(EARS)
        stay() // 等他按才講，不會突然從喇叭出聲
    }

    private fun micDown() {
        if (hearing) { hears++; hearing = false; voice?.takeIf { !held }?.pause(false); return drawMic() }
        if (rec?.free == true) return micUp(false) // 再按一下：現在就送
        if (rec != null || j?.has("hand") != true) return
        if (!act.micReady()) return act.toast(MIC_ASK)
        act.micBusy() // 同 Natasha：自己的麥克風開之前先看
        act.chatAgainOk()
        act.talkTo(true) // 這句是問老師的，不要 Natasha 也聽到
        cutIn() // 老師先停，才不會錄進去
        tell(null)
        recCancel = false
        rec = recorder(act.audio) { r, why -> act.ui.post { if (rec === r) { micUp(why != null); why?.let(::tell) } } }
        drawMic()
    }

    private fun micTap() { rec?.letGo(); drawMic() }

    /** 看不到說話鍵了：關麥克風，錄到的不送 */
    internal fun micDrop() = micUp(true)
    /** 還在聽寫的不要了（改去跟 Natasha 說話） */
    internal fun hearDrop() { if (hearing) { hears++; hearing = false; drawMic() } }
    /** 畫面重建後說話鍵還在不在 */
    internal fun micSeen() { if (handMic?.isAttachedToWindow != true) micDrop() }

    /** 放開：聽寫完直接送給老師；聽的時候翻了張就不送 */
    private fun micUp(cancel: Boolean) {
        val r = rec ?: return
        rec = null; hearing = !cancel
        drawMic()
        val (n, at) = epoch to drawnAt
        val h = ++hears
        val ink = if (cancel) 0 else act.boards.freeze(padKey) // 講完那一刻的板子
        act.load.execute { // 不排在 net：存進度、翻頁卡住時照樣聽得到
            val v = r.stop(cancel).also { act.micShut = SystemClock.uptimeMillis() }?.let { JSONObject(NativeNook.natashaListen(it, null)) }
            act.ui.post {
                if (act.isDestroyed || n != epoch || h != hears) return@post
                hearing = false
                drawMic()
                voice?.takeIf { !held }?.pause(false) // 錄音時排著的那題接著念
                when {
                    v == null -> {}
                    v.optBoolean("login") -> act.signOut("登入過期了，請重新登入")
                    v.has("error") -> tell(v.optString("error"))
                    at != drawnAt -> tell(MOVED)
                    else -> v.optString("text").let { if (!say(it, act.look.getBoolean("voice"), "say", ink)) unsaid(it) }
                }
            }
        }
    }

    private fun drawMic() {
        val on = rec != null
        handMic?.apply {
            text = when { rec?.free == true -> "講完自動送出"; on && recCancel -> "放開取消"; on -> "放開送出"; hearing -> "聽寫中 · 取消"; else -> "說話" }
            setTextColor(col(if (on) R.color.accent else R.color.muted))
        }
    }

    /** 實體鍵盤：空白鍵暫停、←→ 上下句、R 重聽這句、M 靜音（在念舉手的答案就管那個），選擇題按數字作答（同電腦版 lesson_key） */
    fun key(e: KeyEvent): Boolean {
        val v = j ?: return false
        if (!shown || !e.hasNoModifiers()) return false
        val at = v.optInt("lineAt")
        val q = v.optJSONObject("quiz")
        val n = e.keyCode - KeyEvent.KEYCODE_1
        val go: () -> Unit = when {
            // 1、2、3… 就是第幾個選項，選過就不再換
            q != null && n in 0 until (q.optJSONArray("choices")?.length() ?: 0) -> {{ if (!q.optBoolean("done")) pick(n) }}
            answering && e.keyCode == KeyEvent.KEYCODE_SPACE -> ::answerPause
            answering && e.keyCode == KeyEvent.KEYCODE_DPAD_LEFT -> {{ answerSeek(maxOf(answerAt - 1, 0)) }}
            answering && e.keyCode == KeyEvent.KEYCODE_DPAD_RIGHT -> {{ answerSeek(answerAt + 1) }}
            answering && e.keyCode == KeyEvent.KEYCODE_R -> {{ answerSeek(answerAt) }}
            v.optInt("lines") == 0 -> return false
            else -> when (e.keyCode) {
                KeyEvent.KEYCODE_SPACE -> {{ lineDo("pause") }}
                KeyEvent.KEYCODE_DPAD_LEFT -> {{ lineDo("seek", maxOf(at - 1, 0)) }}
                KeyEvent.KEYCODE_DPAD_RIGHT -> {{ if (at + 1 < v.optInt("lines")) lineDo("seek", at + 1) }}
                KeyEvent.KEYCODE_R -> {{ lineDo("seek", at) }}
                KeyEvent.KEYCODE_M -> ::toggleVoice
                else -> return false
            }
        }
        if (e.action == KeyEvent.ACTION_DOWN && e.repeatCount == 0) go()
        return true
    }

    /** 問老師一題（[say] 和再送一次），回有沒有收下。老師念到、寫到一半就停下來答這句，還沒開口就跟上一句一起答（#1474） */
    private fun ask(q: String, spoken: Boolean = false, ink: Long = 0): Boolean {
        if (q.isBlank() || j?.has("hand") != true) return false
        act.talkTo(true)
        if (act.teacherChatting) yieldLesson() // 一直聊時課先停；沒在聊的等答案寫好、要念了才停
        val (on, end) = heardAt()
        val v = NativeNook.lessonAsk(q, spoken, on, end, ink)?.let(::JSONObject) ?: return false
        quiet(handTick)
        // 上一題的答案不念了
        if (answering) hush()
        answerOn = false; answer.clear(); spots.clear(); answerMark(); handPlugged = act.audio.plugged()
        wait = false; hushed = false; handNote = null
        voice?.takeIf { !held }?.pause(false)
        cutOff(v)
        answerFill()
        hand()
        handStepped = 0
        quiet(handLoop); act.ui.postDelayed(handLoop, TYPE_MS) // 送出去的那題馬上看得到
        return true
    }

    internal fun askTyped() {
        val box = handQ ?: return
        val q = box.text.toString().ifBlank { if (act.boards.fresh(padKey)) Boards.LOOK else "" }
        if (q.isBlank() || !say(q, false)) return
        box.setText("")
        act.getSystemService(android.view.inputmethod.InputMethodManager::class.java).hideSoftInputFromWindow(box.windowToken, 0) // 鍵盤會蓋住回答
    }

    /** 舉手區：問過的題（每次重畫）；輸入列在下面老師旁邊，不跟著捲 */
    private fun handArea(v: JSONObject) = box(10).apply {
        handBox = box(10).also { addView(it) }
        handDrawn = ""
        if (answerFor != v.optInt("at")) { answer.clear(); spots.clear() }
        answerMore = box().also(::addView)
        answerDrawn = null; answerFill()
        drawHand(v)
    }

    /** 問老師的那一列，跟 Natasha 同一條（act.composer）：打字、說話、送出或一直聊。輸入框只建一次，重畫時打到一半的字還在 */
    private fun askRow(): View {
        val q = handQ ?: EditText(act).apply {
            imeOptions = EditorInfo.IME_ACTION_SEND or EditorInfo.IME_FLAG_NO_EXTRACT_UI
            isSingleLine = true
            background = null
            setTextColor(col(R.color.fg)); setHintTextColor(col(R.color.muted))
            setOnEditorActionListener { _, action, _ -> if (action == EditorInfo.IME_ACTION_SEND) { askTyped(); true } else false }
            addTextChangedListener(object : android.text.TextWatcher {
                override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) = Unit
                override fun afterTextChanged(s: android.text.Editable?) = goIcon()
            })
            act.tapOpens(this, true)
        }.also { handQ = it }
        (q.parent as? ViewGroup)?.removeView(q)
        val mic = act.micKey("").apply {
            contentDescription = "按一下問老師，講完自動送出；也可以按住說、放開送出，往上滑取消"
            act.onHold(this, ::micDown, { c -> if (rec != null && c != recCancel) { recCancel = c; drawMic() } }, ::micTap) { micUp(it || recCancel) }
        }
        handMic = mic
        val go = act.goKey { send -> if (send) askTyped() else act.chatKey(true) }.also { handGo = it }
        return box(4).apply {
            handTip = LinearLayout(act).apply { gravity = Gravity.CENTER_VERTICAL }.also(::addView)
            addView(act.composer(true, q, "看不懂哪裡？直接問老師", mic, go))
            goIcon(); tipFill(); drawMic()
        }
    }
    internal fun goIcon() { handGo?.let { act.goIcon(it, handQ?.text?.isNotBlank() == true || act.boards.fresh(padKey)) } }

    private fun tipFill() {
        val b = handTip ?: return
        b.removeAllViews()
        val h = j?.optJSONObject("hand")
        val n = h?.let { str(it, "note") } ?: handNote
        b.visibility = if (n == null) View.GONE else View.VISIBLE
        if (n == null) return
        b.addView(text(n, 12f, col(R.color.warn)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
        h?.let { str(it, "retry") }?.let { q -> b.addView(act.button("再送一次", false) { ask(q, ink = h.optLong("retryInk")) }) }
    }

    private fun drawHand(v: JSONObject) {
        val b = handBox ?: return
        val h = v.optJSONObject("hand") ?: return
        val asking = h.optBoolean("asking")
        this.asking = asking
        tipFill()
        val asks = objs(h.optJSONArray("asks"))
        // 只有老師正在寫的那題的字變了：只換那幾個字
        val live = asks.lastOrNull { it.optBoolean("running") }
        val wrote = live?.optString("words")
        live?.put("words", "")
        val seen = h.toString()
        live?.put("words", wrote)
        val grew = wrote != null && wrote != handWords
        if (seen == handDrawn && !grew) return
        // 剛送出就捲到那題；答案越寫越長，正看著底下就跟著捲，自己往上看黑板了就不拉回來
        val end = main?.let { it.getChildAt(0).height - it.height } ?: 0
        if (handDrawn.isNotEmpty() && (asks.size > handAsks && asking || end > 0 && main!!.scrollY >= end - dp(40) && asks.lastOrNull()?.optString("words") != handWords)) handFollow = true
        val same = seen == handDrawn
        handDrawn = seen; handAsks = asks.size; handWords = asks.lastOrNull()?.optString("words")
        handLive?.takeIf { same && live != null }?.let { it(live!!); answerMark(); return handAim() }
        b.removeAllViews(); handLive = null; askRich.clear(); marked = null
        b.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(text("舉手問老師", 15f, col(R.color.fg), true))
            str(h, "past")?.let { addView(text(it, 12f, col(if (h.optBoolean("lost")) R.color.warn else R.color.muted)).apply { setPadding(dp(12), 0, 0, 0) }) }
        })
        for (a in asks) b.addView(box(6).apply {
            background = act.round(CARD_R, act.tone("card"))
            setPadding(dp(16), dp(12), dp(16), dp(12))
            addView(text("你問：${a.optString("q")}", 14f, col(R.color.fg), true))
            act.pictures.views(a.optJSONArray("pictures"))?.let { addView(it, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)) }
            str(a, "quote")?.let { addView(text("指著：$it", 12f, col(R.color.muted))) }
            str(a, "forward")?.let { addView(text(it, 12f, col(R.color.accent))) }
            val running = a.optBoolean("running")
            if (a.optBoolean("waiting")) {
                val w = text(a.optString("words"), 14f, col(R.color.muted)).apply { breathe() }
                addView(w); handLive = { x -> x.optString("words").let { if (it != "${w.text}") w.text = it } }
            } else {
                val r = Rich(act, a.optJSONArray("sources"), live = running); val body = box()
                val c = col(if (a.optBoolean("dim")) R.color.muted else R.color.fg)
                val id = a.optLong("id")
                r.fill(body, a.optString("words"), c); addView(body); askRich[id] = a.optString("words") to r
                if (running) handLive = { x -> x.optString("words").let { r.fill(body, it, c); askRich[id] = it to r }; if (marked?.first == id) marked = null }
            }
            if (a.optBoolean("fig")) addView(askFigs.view(a))
            str(a, "figLine")?.let { addView(text(it, 12f, col(R.color.muted))) }
        })
        // 最新答完那題的延伸問題：橫著一排，點了直接問
        val more = h.optJSONArray("follow")?.let { f -> (0 until f.length()).map(f::getString) }.orEmpty()
        // 內螢幕就排在輸入框上面（老師旁邊）
        val at = handMore?.also { it.removeAllViews() } ?: b
        if (more.isNotEmpty()) at.addView(act.sideRow(more.map { q ->
            act.soft(q) { say(q, false, "button") } // 同 Natasha 那些按鈕：問出去就開始一直聊，板子也帶
        }, 0, 8))
        answerMark(); handAim()
    }

    /** 字幕：換到新的一句就用老師的聲音念（設定「念出來」關了、這堂念不出來就不念），念完（沒念就照字數）換下一句，只換那一行 */
    private fun tick() {
        quiet(talk)
        val v = j ?: return
        val line = str(v, "line")
        mood = str(v, "lineMood"); saying = line.orEmpty(); sayingMs = if (v.optBoolean("paused")) 0 else v.optLong("lineLen")
        val key = "${v.optInt("at")}|$line|${v.optBoolean("paused")}|${v.optBoolean("told")}"
        val on = front && !v.optBoolean("paused")
        // 回答還在念時課是停著的：不要把它停掉
        if (front && key != spoken && !(answering && v.optBoolean("paused"))) {
            hush()
            if (on && held) voice?.pause(true) // 他在說話：先排著
            spoken = key; since = SystemClock.uptimeMillis()
            val parts = v.optJSONArray("lineSay")
            lecturing = on && parts != null && v.optLong("lineMs") > 0 && mute == null && act.look.getBoolean("voice")
            if (parts != null && mute == null && act.look.getBoolean("voice")) (0 until parts.length()).forEach { speaker().say(parts.getString(it)) }
        }
        if (front && v.optLong("lineMs") > 0) act.ui.postDelayed(talk, POLL_MS)
    }

    /** 老師（或老師的回答）正在出聲 */
    internal val loud get() = voice?.let { it.speaking && !it.paused } == true

    /** 停掉正在念的；回來或換句再從這句念 */
    internal fun hush() { voice?.stop(); lecturing = false; spoken = ""; heard = false; answering = false; answerOn = false }

    internal fun speaker() = voice ?: natVoice(act.audio, { e ->
        act.ui.post {
            if (e.optBoolean("login")) act.signOut("登入過期了，請重新登入")
            else if (shown) { mute = e.optString("error"); fill() }
        }
    }, { t -> NativeNook.tutorTts(tutor ?: "", t) }).also { voice = it }

    private fun nextLine() = lineDo("line")

    /** 換句、跳句（seek 同一句＝重聽）、暫停／繼續：只換字幕那行和控制列 */
    private fun lineDo(what: String, i: Int = 0) {
        val v = JSONObject(NativeNook.lessonDo(what, i) ?: return)
        if (v.has("error")) return
        j = v
        words?.text = v.optString("line")
        ctl?.let { lineBar(it, v) }
        if (what == "seek") hush()
        if (!v.optBoolean("paused")) { wait = false; stay() }
        tick()
        talkFill(); answerFill()
        // 點了一句、接著講：回到念的那句；其他只是換下一句，他捲走了就不拉
        if (what != "line" && !v.optBoolean("paused")) { talkAway = false; if (!asking) handFollow = false }
        if (!v.optBoolean("paused") || what == "seek") talkAim()
    }

    /** 講解重畫一次：標到現在念的那句 */
    private fun talkFill() { val x = j?.optJSONObject("explain") ?: return; talkBox?.let { it.removeAllViews(); explainFill(it, x) } }

    /** 靜音（跟設定的「念出回覆」同一個開關）：關了照字數換句；開回來再試一次念得出來沒 */
    private fun toggleVoice() { act.setPref("voice:${!act.look.getBoolean("voice")}"); mute = null; hush(); fill() }

    /** 講解控制列（像影音）：上面每句一格可點，下面上一句、暫停、下一句、重聽、靜音 */
    private fun lineBar(c: LinearLayout, v: JSONObject) {
        c.removeAllViews()
        val (at, n, paused) = Triple(v.optInt("lineAt"), v.optInt("lines"), v.optBoolean("paused"))
        c.visibility = if (n == 0) View.GONE else View.VISIBLE
        if (n == 0) return
        c.addView(LinearLayout(act).apply {
            (0 until n).forEach { k ->
                addView(FrameLayout(act).apply {
                    contentDescription = "第 ${k + 1} 句"; setOnClickListener { lineDo("seek", k) }
                    addView(View(act).apply { background = act.round(2, col(if (k <= at) R.color.accent else R.color.line)) },
                        FrameLayout.LayoutParams(MATCH_PARENT, dp(4), Gravity.CENTER_VERTICAL))
                }, LinearLayout.LayoutParams(0, dp(24), 1f).apply { if (k > 0) leftMargin = dp(4) })
            }
        }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        val told = v.optBoolean("told")
        val (play, tip) = if (told) R.drawable.ic_play_fill to "從頭再講" else if (paused) R.drawable.ic_play_fill to "繼續講" else R.drawable.ic_pause_fill to "暫停"
        fun size(h: Int = 44) = LinearLayout.LayoutParams(dp(40), dp(h))
        fun b(res: Int, s: String, ok: Boolean = true, go: () -> Unit) = act.iconButton(res, s, col(R.color.fg), 20) { go() }.apply { isEnabled = ok; if (!ok) alpha = .4f; layoutParams = size() }
        val voice = act.look.getBoolean("voice")
        c.addView(LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            addView(b(R.drawable.ic_chevron_left, "上一句", at > 0) { lineDo("seek", at - 1) })
            addView(act.iconButton(play, tip, act.tone("on_accent"), 20) { lineDo("pause") }.apply {
                background = act.ripple(20, act.round(20, col(R.color.accent)))
            }, size(40))
            addView(b(R.drawable.ic_chevron_right, "下一句", at + 1 < n) { lineDo("seek", at + 1) })
            addView(text("${at + 1}/$n", 13f, col(R.color.muted)).apply { contentDescription = "第 ${at + 1} 句，共 $n 句"
                // 老師旁邊窄：縮字，不折行（同 sayBar）
                maxLines = 1; setAutoSizeTextTypeUniformWithConfiguration(9, 13, 1, android.util.TypedValue.COMPLEX_UNIT_SP) },
                LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { leftMargin = dp(8) })
            // 外螢幕放不下：點上面亮著的最後那格就是重聽
            if (wideHere) addView(b(R.drawable.ic_rotate_ccw, "重聽這句") { lineDo("seek", at) })
            if (JSONObject(NativeNook.natashaVoice("")).optString("pace").isNotEmpty()) addView(act.dropdown("語速", listOf("" to ""), "") {}.apply { contentDescription = "老師念多快"; setOnClickListener { act.voiceMenu(this) { paced() } } })
            addView(b(if (voice) R.drawable.ic_volume_2 else R.drawable.ic_volume_x, if (voice) "靜音" else "念出來") { toggleVoice() })
        })
    }

    // ---- 畫 ----

    /** 整頁重畫（打開 Natasha、看完 Wiki 回來）還是同一張：捲到哪留著，板書不從頭再寫一次 */
    fun page(): View = box().also { host = it; fill(); if (front) j?.let(::timers) }

    /** 大螢幕開著手寫板：左邊課、右邊板子，課那半照一半的寬度排（同電腦版） */
    private val split get() = act.roomW >= 760 && act.boards.opened(padKey)
    private var splitDrawn = false
    private val roomW get() = if (split) act.roomW / 2 else act.roomW
    private val wideHere get() = roomW >= 600

    private fun fill() {
        val whole = host ?: return
        splitDrawn = split
        val slot = if (splitDrawn) LinearLayout(act) else null
        act.boards.slot(padKey, slot)
        val h = if (slot == null) whole else box()
        val v = j
        val at = v?.optInt("at") ?: -1
        // 同一張重畫（作答、翻開）捲到哪留著，換張從頭
        val keep = if (at == drawnAt) main?.scrollY ?: 0 else 0
        val fresh = at != drawnAt
        if (fresh && spin?.second == null) spin = null
        if (fresh) askFigs.forget()
        drawnAt = at; main = null; words = null; ctl = null; handBox = null; answerBox = null; answerMore = null; lowBox = null; talkSaid = null; handGo = null; handMic = null; handTip = null; askRich.clear(); marked = null
        if (fresh) { if (answering) hush(); handFollow = false; talkAway = false; wait = false; handNote = null }
        if (rec != null) act.ui.post { micSeen() } // 這張沒有舉手區就關
        whole.removeAllViews()
        if (slot != null) whole.addView(LinearLayout(act).apply {
            addView(h, LinearLayout.LayoutParams(0, MATCH_PARENT, 1f))
            addView(slot, LinearLayout.LayoutParams(0, MATCH_PARENT, 1.1f).apply { setMargins(dp(4), dp(8), dp(12), dp(12)) })
        }, LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        val head = top(v)
        // 進度沒存到：放在底部那條上面，捲到哪都看得到
        val warn = v?.let { str(it, "writeNote") }?.let { text(it, 12f, col(R.color.warn)).apply { setPadding(dp(16), dp(6), dp(16), 0) } }
        val msg = note ?: if (v == null) "讀取中…" else str(v, "say")
        if (v == null || msg != null) {
            h.addView(head)
            warn?.let(h::addView)
            if (v == null && note == null) h.addView(act.say("lesson", "讀取中…") { load(true); fill() })
            else h.addView(text(msg ?: "", 15f, col(R.color.muted)).apply { setPadding(dp(16), dp(12), dp(16), dp(12)) })
            if (note != null) h.addView(act.button("再試一次", false) { load() }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
            return
        }
        val wide = roomW >= 800
        talkBox = null
        val talk = v.optJSONObject("explain")?.let(::explain)
        // 橫放時矮：問過的題也放右邊，不用往下捲；直放的放黑板下面
        val lying = wide && roomW > act.resources.configuration.screenHeightDp
        val left = box(12).apply { setPadding(dp(16), 0, dp(if (wide && (talk != null || lying && v.has("hand"))) 8 else 16), dp(12)); addView(board(v, wide, fresh)); v.optJSONObject("end")?.let { addView(end(it)) } }
        // 頂列、黑板、解釋整頁一起捲；寬的解釋在黑板右邊
        val body = LinearLayout(act)
        body.addView(left, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1.8f))
        if (!wide) talk?.let(left::addView)
        // 問老師的那一列捲到哪都看得到（同 Natasha）：內螢幕在老師旁邊，外螢幕窄，接在老師下面
        val ask = if (v.has("hand")) askRow() else null
        // 先換成這次的框：handArea 就會把延伸問題畫進去
        handMore = if (wideHere) box().apply { setPadding(dp(16), 0, dp(8), 0) } else null
        val hand = if (v.has("hand")) handArea(v) else null
        if (!lying) hand?.let(left::addView)
        val side = listOfNotNull(talk.takeIf { wide }, hand.takeIf { lying })
        if (side.isNotEmpty()) body.addView(box(12).apply { setPadding(dp(8), 0, dp(16), dp(12)); side.forEach(::addView) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, if (talk == null) 1.4f else 1f))
        figHere = v.optBoolean("fig")
        if (fresh) writingTill = if (ValueAnimator.areAnimatorsEnabled()) SystemClock.uptimeMillis() + WRITE_MS * (v.optJSONArray("items")?.length() ?: 0) else 0
        val low = box().apply { warn?.let(::addView) }
        // 講課的字幕和那一排；念回答時整塊換成念回答的那一排
        val line = box().apply { caption(this, v) }.also(low::addView)
        ctl = box().apply { setPadding(dp(16), 0, dp(8), 0); lineBar(this, v) }.also(line::addView)
        lowBox = line
        if (hand != null) { answerBox = box().apply { setPadding(dp(16), 0, dp(8), 0) }.also(low::addView); answerDrawn = null; answerFill() }
        handMore?.let(low::addView)
        padFlip()
        val f = teacher()
        val turn = bar(v)
        // 打字時地方小：人先讓開，外螢幕連講解的鈕、分段列也讓開
        act.kbHide = listOfNotNull(f, low.takeIf { !wideHere }, turn.takeIf { !wideHere })
        h.addView(act.besideFigure(act.scrollPage(head, body).also(::handWatch), low, f, wideHere, ask.takeIf { wideHere }), LinearLayout.LayoutParams(MATCH_PARENT, 0, 1f))
        if (!wideHere) ask?.let { h.addView(it, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(12), dp(8), dp(12), dp(4)) }) }
        h.addView(turn)
        h.post { main?.scrollTo(0, keep) }
        tick()
        if (!fresh && running) talkAim()
    }

    /** 手寫板開著時，建議問題那排讓開：黑板上的題目要看得到 */
    internal fun padFlip() {
        if (host != null && split != splitDrawn) { splitDrawn = split; act.ui.post { fill() } }
        handMore?.visibility = if (act.boards.opened(padKey)) View.GONE else View.VISIBLE
    }

    /** 變高變矮（念稿列、提示、鍵盤、答案變長）就重算該停在哪；手指捲過才算他自己捲走 */
    @android.annotation.SuppressLint("ClickableViewAccessibility")
    private fun handWatch(m: ScrollView) {
        main = m
        val fit = View.OnLayoutChangeListener { _, _, t, _, b, _, ot, _, ob -> if (b - t != ob - ot) handAim() }
        m.addOnLayoutChangeListener(fit); m.getChildAt(0).addOnLayoutChangeListener(fit)
        m.setOnTouchListener { _, e -> if (e.actionMasked == MotionEvent.ACTION_MOVE) handTouch = true; false }
        m.setOnScrollChangeListener { _, _, y, _, _ -> if (handTouch) handFollow = marked == null && handAsks > 0 && y + m.height >= m.getChildAt(0).height - dp(24)
            if (handTouch) talkSaid?.let { (v, from, to) -> lineAt(m, v, from, to) }?.let { talkAway = it.bottom <= y || it.top >= y + m.height } }
    }

    /** 右下角的老師；Natasha 出來時讓給她（同電腦版，一次只畫一個） */
    private fun teacher(): View? {
        val id = tutor ?: return null
        val key = "$id|${act.look.getString("figure")}"
        if (key != figFor || fig == null) { figFor = key; fig = act.cornerFigure(id, "師", "老師（點一下暫停或繼續）", { voice?.level ?: 0f }, ::pose) { if (answering) answerPause() else lineDo("pause") } }
        return fig.takeIf { act.natW == 0 && !act.natSheet }
    }

    /** 念舉手的答案照答案那句，講解照正在講的這句；沒出聲就照字數動嘴 */
    private fun pose(): NookActivity.Pose {
        val s = voice
        val now = SystemClock.uptimeMillis()
        val left = now < writingTill
        val t = now - since
        val chat = act.chatState(true, rec != null, hers(), hearing)
        fun talk(mood: String?, level: Float, words: String, silent: Float = -1f) =
            (figHere && !answering && act.atFigure(words)).let { fig -> NookActivity.Pose("speaking", mood, level, words, silent, left || fig, pointing = fig) }
        return when {
            chat == "listening" || chat == "interrupted" -> NookActivity.Pose(chat, left = left)
            s != null && s.speaking && !s.paused -> talk(if (s.now > 0) feels.getOrNull(s.now - 1) else mood, s.level, s.words)
            asking || chat == "thinking" -> NookActivity.Pose("thinking")
            (mute != null || !act.look.getBoolean("voice")) && t < sayingMs -> talk(mood, 0f, saying, t / 1000f)
            else -> NookActivity.Pose("idle", left = left)
        }
    }

    private fun caption(b: LinearLayout, v: JSONObject) {
        val w = str(v, "line") ?: return
        words = text(w, 15f, col(R.color.fg), true).apply {
            maxLines = 4; ellipsize = TextUtils.TruncateAt.END
            setPadding(dp(10), dp(3), 0, dp(3))
            background = android.graphics.drawable.LayerDrawable(arrayOf(act.round(1, col(R.color.accent)))).apply { setLayerWidth(0, dp(2)); setLayerGravity(0, Gravity.START or Gravity.FILL_VERTICAL) }
            contentDescription = "老師：$w（點一下跳下一句）"
            setOnClickListener { lineDo("seek", (j?.optInt("lineAt") ?: 0) + 1) }
        }
        b.addView(words, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT).apply { setMargins(dp(16), dp(4), dp(8), 0) })
        mute?.let { b.addView(text(it, 12f, col(R.color.muted)).apply { setPadding(dp(16), 0, dp(8), 0) }) }
    }

    /** 頂列：回教室、課名、連續天數（寬的時候連近 28 天一格一天） */
    private fun top(v: JSONObject?) = act.topBar(
        act.iconButton(R.drawable.ic_chevron_left, "回教室", col(R.color.fg)) { close() },
        text(v?.let { str(it, "title") } ?: "上課", 17f, col(R.color.fg), true).apply {
            maxLines = 1; ellipsize = TextUtils.TruncateAt.END
            layoutParams = LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { rightMargin = dp(8) }
        },
    ).apply {
        setPadding(dp(4), 0, dp(16), 0)
        // 上課問 Natasha：哪一張、講到第幾句由 Rust 帶（同電腦版打開 Natasha 欄）；老師先停
        if (v != null) addView(act.iconButton(R.drawable.ic_message_circle, "問 Natasha") { act.opening(false) { hold(); act.natGo() } })
        val s = v?.optJSONObject("study") ?: return@apply
        addView(text(s.optString("head"), 13f, col(R.color.accent)))
        if (roomW < 800) return@apply
        str(s, "tail")?.let { addView(text(it, 12f, col(R.color.muted)).apply { setPadding(dp(8), 0, 0, 0) }) }
        val days = s.optJSONArray("days") ?: return@apply
        addView(LinearLayout(act).apply {
            setPadding(dp(10), 0, 0, 0)
            for (i in 0 until days.length()) addView(View(act).apply {
                // 今天還沒上：空心的一格，看得出就差這格
                background = if (i == days.length() - 1 && !days.optBoolean(i)) frame(2, 0, col(R.color.accent))
                else act.round(2, col(if (days.optBoolean(i)) R.color.accent else R.color.line))
            },
                LinearLayout.LayoutParams(dp(7), dp(7)).apply { rightMargin = dp(2) })
        })
    }

    /** 黑板上的按鈕：粉筆框，選了的整塊填滿 */
    private fun pill(s: String, on: Boolean, tap: () -> Unit) = act.button(s, false, tap).apply {
        setTextColor(if (on) ink("bg") else ink("ink"))
        background = frame(24, if (on) ink("ink") else 0, if (on) ink("ink") else ink("faint"))
        isSelected = on
    }

    private fun row(vararg vs: View) = LinearLayout(act).apply {
        vs.forEachIndexed { i, v -> addView(v, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT).apply { if (i > 0) leftMargin = dp(8) }) }
    }

    /** 黑板：位置、小標、標題、要點或選項或先想再看、圖 */
    private fun board(v: JSONObject, wide: Boolean, fresh: Boolean) = box(10).apply {
        background = act.round(CARD_R, ink("bg")).apply { if (!act.look.getBoolean("dark")) setStroke(dp(1), ink("rule")) }
        val pad = dp(if (wide) 22 else 16)
        setPadding(pad, pad, pad, pad); minimumHeight = dp(if (wideHere) 180 else 260)
        val paint = v.optBoolean("paint")
        val model = str(v, "prop")
        fun LinearLayout.model() = model?.let { prop(this, it, v.optInt("at")) }
        if (wide && (paint || model != null)) {
            // 夠寬：畫好的圖（沒有圖就是立體模型）放在字的右邊，跟標題、要點同一眼看完
            addView(LinearLayout(act).apply {
                addView(box(10).apply { write(this, v, wide, fresh); if (paint) model() else figure(this, v, wide) }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1.3f))
                addView(box(6).apply { if (paint) figure(this, v, wide) else model() }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { leftMargin = dp(16) })
            })
        } else { write(this, v, wide, fresh); figure(this, v, wide); model() }
        v.optJSONObject("anim")?.let { a ->
            addView(row(pill("播動畫", false) { playFilm(a) }))
            str(a, "caption")?.let { addView(text(it, 13f, ink("faint"))) }
        }
    }

    /** 黑板上的字：小標、標題、要點（或選項、先想再看） */
    private fun write(b: LinearLayout, v: JSONObject, wide: Boolean, fresh: Boolean) = b.run {
        v.optJSONArray("place")?.let { p -> addView(text(p.optString(if (wide) 1 else 2), 12f, ink("faint"))) }
        addView(row(text(v.optString("tag"), 13f, ink("tag")), text(str(v, "seg") ?: "", 12f, ink("faint"))))
        addView(chalk(v.getJSONObject("head"), 22f).apply { setTypeface(typeface, android.graphics.Typeface.BOLD) })
        val (quiz, think) = v.optJSONObject("quiz") to v.optJSONObject("think")
        if (quiz != null) choices(b, quiz)
        if (think != null) think(b, think)
        objs(v.optJSONArray("items")).forEachIndexed { i, x -> addView(LinearLayout(act).apply {
            // 換到這一張：沒寫到的先淡淡的，一行一行寫亮（系統關掉動畫時直接是寫好的）
            if (fresh && ValueAnimator.areAnimatorsEnabled()) { alpha = .35f; animate().alpha(1f).setStartDelay(i * WRITE_MS).setDuration(WRITE_MS) }
            addView(text("•", 17f, ink("good")).apply { setPadding(0, 0, dp(8), 0) })
            addView(chalk(x, 17f), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            // 延伸閱讀在書庫的：點了開書
            x.optJSONObject("open")?.let { b ->
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(48); background = act.ripple(IN_R)
                addView(text("打開", 14f, ink("tag"), true).apply { setPadding(dp(8), 0, dp(4), 0) })
                setOnClickListener {
                    // 書架上的照書架開，不在書架的照書卡的格式；課停在這張，回來接著上
                    val got = act.shelfBook(b.optLong("id")) ?: b.takeUnless { it.isNull("kind") }
                    if (got == null) act.toast("這本不在書架上，請先到書庫把它加進書架") else act.openBookTab(got)
                }
            }
        }) }
    }

    /** 選擇題：先標有把握／用猜的（可以不標），點選項立刻揭曉 */
    private fun choices(b: LinearLayout, q: JSONObject) {
        val done = q.optBoolean("done")
        val sure = if (q.isNull("sure")) null else q.optBoolean("sure")
        if (!done) b.addView(text("先標有沒有把握（不標也行），再點答案", 13f, ink("faint")))
        if (!done) b.addView(row(pill("有把握", sure == true) { tap("sure", 1) }, pill("用猜的", sure == false) { tap("sure", 0) }))
        objs(q.optJSONArray("choices")).forEachIndexed { i, x ->
            val (c, mark, told) = when (x.optString("is")) {
                "ok" -> Triple(ink("good"), "✓", "，正確答案")
                "bad" -> Triple(ink("wrong"), "✗", "，你選的，不對")
                "off" -> Triple(ink("faint"), "", "")
                else -> Triple(ink("ink"), "", "")
            }
            b.addView(LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; minimumHeight = dp(52)
                background = frame(8, 0, c); setPadding(dp(14), dp(10), dp(14), dp(10))
                addView(text("${i + 1}.", 16f, c).apply { setPadding(0, 0, dp(10), 0) })
                addView(chalk(x, 16f, c), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
                if (mark.isNotEmpty()) addView(text(mark, 16f, c, true).apply { setPadding(dp(10), 0, 0, 0) })
                contentDescription = "${i + 1}. ${x.optString("text")}$told"
                if (!done) setOnClickListener { pick(i) }
            })
        }
    }

    /** 回顧、照範例做、先預測：先想 → 翻開 → 三格自評 */
    private fun think(b: LinearLayout, t: JSONObject) {
        b.addView(chalk(t.getJSONObject("ask"), 17f))
        if (!t.optBoolean("open")) return b.addView(row(pill("想好了，翻開", false) { tap("reveal") }))
        t.optJSONObject("body")?.let { x ->
            b.addView(LinearLayout(act).apply {
                addView(View(act).apply { setBackgroundColor(ink("good")) }, LinearLayout.LayoutParams(dp(2), MATCH_PARENT).apply { rightMargin = dp(12) })
                addView(chalk(x, 16f, ink("good")), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            })
        }
        val l = t.optJSONArray("labels") ?: return
        // 字放大時三格排不下就左右捲
        b.addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(row(*Array(l.length()) { i -> pill(l.getString(i), t.optInt("graded", -1) == i) { tap("grade", i) } }))
        })
    }

    /** 老師的動畫：蓋滿畫面放一段沒有聲音的短片，點一下出控制列；離開 App、換課就關 */
    private fun playFilm(a: JSONObject) {
        film?.dismiss()
        val video = VideoView(act)
        val hint = text("動畫載入中…", 15f, Color.WHITE) // 拿不到時系統會先重試約 30 秒，才說失敗
        val body = FrameLayout(act).apply {
            addView(video, FrameLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT, Gravity.CENTER))
            addView(hint, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT, Gravity.CENTER))
        }
        val d = fullPage(act, a.optString("caption"), "關掉動畫", body) { video.stopPlayback(); if (film === it) film = null }
        film = d
        video.setAudioFocusRequest(AudioManager.AUDIOFOCUS_NONE) // 沒有聲音，不搶老師念稿、音樂的
        // 網址有簽章，不寫 log
        video.setOnErrorListener { _, _, _ -> video.visibility = View.GONE; hint.text = "這段動畫播不出來，關掉再按一次試試"; hint.visibility = View.VISIBLE; true }
        video.setOnPreparedListener { hint.visibility = View.GONE }
        video.setMediaController(MediaController(d.context).apply { setAnchorView(video) })
        video.setVideoURI(Uri.parse(a.optString("url")))
        d.show(); video.start()
    }

    /** 後端算好的圖：Rust 轉成點陣圖（背景做）；沒有圖就寫它畫什麼 */
    private fun figure(b: LinearLayout, v: JSONObject, wide: Boolean) {
        val what = str(v, "what")
        val told = "（圖：${what ?: "畫不出來"}）"
        if (!v.optBoolean("fig")) { if (what != null) b.addView(text(told, 13f, ink("faint"))); return }
        val (w, tall) = figSize(wide)
        val at = v.optInt("at")
        val key = "$at/$w/$tall"
        val moves = v.optBoolean("deep") && ValueAnimator.areAnimatorsEnabled()
        val img = figView("圖：${what ?: v.optJSONObject("head")?.optString("text")}", tall, if (moves) DeepView(act) else ImageView(act))
        b.addView(img, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        val had = pic?.takeIf { it.first == key }?.second
        if (v.optBoolean("paint")) {
            // 畫好的圖：不墊黑板色，下面寫圖說；還沒到先留位子，到了字不會往下跳
            img.background = null; img.setPadding(0, 0, 0, 0)
            if (had == null) img.minimumHeight = tall
            what?.let { b.addView(text(it, 13f, ink("faint"))) }
        }
        if (had != null) { img.setImageBitmap(had); return deepen(img, at, had) }
        figDraw(img, { NativeNook.lessonFigure(at, w, tall) }) { got ->
            img.minimumHeight = 0
            if (got != null && drawnAt == at) { pic = key to got; deepen(img, at, got) }
            if (got == null) figLost(img, if (v.optBoolean("paint")) "（圖拿不到，翻到別張再翻回來會再試一次）" else told, ink("faint"))
        }
    }

    /** 可以轉的立體模型，下面寫它是什麼（模型上沒印「AI 做的」） */
    private fun prop(b: LinearLayout, what: String, at: Int) {
        val lost = "（立體模型拿不到，翻到別張再翻回來會再試一次）"
        val had = spin?.takeIf { it.first == at && (it.second?.no ?: spinNo) == spinNo }
        if (had != null && had.second == null) return b.addView(text(lost, 13f, ink("faint")))
        val side = dp(if (roomW >= 800) 200 else 240) // 分兩欄時一欄放得下
        val img = SpinView(act).apply { contentDescription = "$what，拖著可以轉"; background = act.round(ROW_R, NativeNook.propPaper()) }
        val told = text(if (had == null) "$what（載入中…）" else "$what（拖著可以轉）", 13f, ink("faint"))
        b.addView(img, LinearLayout.LayoutParams(side, side).apply { gravity = Gravity.CENTER_HORIZONTAL })
        b.addView(told)
        if (had != null) { img.spin = had.second; return }
        val e = epoch
        val no = NativeNook.propNext().also { spinNo = it }
        act.pics.execute {
            val got = if (NativeNook.propOpen(no, at, side)) Spin(no, side) else null
            act.ui.post {
                if (act.isDestroyed || e != epoch || drawnAt != at || no != spinNo) return@post
                spin = at to got
                if (got == null) { img.visibility = View.GONE; told.text = lost } else { img.spin = got; told.text = "$what（拖著可以轉）" }
            }
        }
    }

    /** 平面圖先出來了，再去拿深度圖；拿不到就一直是平面的 */
    private fun deepen(img: ImageView, at: Int, flat: Bitmap) {
        if (img !is DeepView) return
        deep?.takeIf { it.first == at && it.second.no == deepNo }?.let { img.deep = it.second; return }
        val e = epoch
        val no = NativeNook.deepNext().also { deepNo = it }
        act.pics.execute {
            val d = NativeNook.lessonDepth(at)?.let { Deep.open(no, flat, it) } ?: return@execute
            act.ui.post {
                if (act.isDestroyed || e != epoch || drawnAt != at || no != deepNo) return@post
                deep = at to d; img.deep = d
            }
        }
    }

    /** 圖最多多寬、多高（像素）；矮的螢幕留地方給字幕 */
    private fun figSize(wide: Boolean) = dp(roomW * (if (wide) 60 else 100) / 100) to dp((act.resources.configuration.screenHeightDp * 3 / 10).coerceIn(200, 320))

    private fun figView(told: String, tall: Int, v: ImageView = ImageView(act)) = v.apply {
        scaleType = ImageView.ScaleType.FIT_CENTER; adjustViewBounds = true; maxHeight = tall
        contentDescription = told
        if (!act.look.getBoolean("dark")) { background = act.round(ROW_R, CHALKBOARD); setPadding(dp(12), dp(12), dp(12), dp(12)) }
    }

    /** 背景畫好放進 img；換課、離開了就丟掉 */
    private fun figDraw(img: ImageView, load: () -> ByteArray?, done: (Bitmap?) -> Unit) {
        val e = epoch
        act.pics.execute {
            val got = load()?.let { BitmapFactory.decodeByteArray(it, 0, it.size) }
            act.ui.post {
                if (act.isDestroyed || e != epoch) return@post
                if (got != null) img.setImageBitmap(got)
                done(got)
            }
        }
    }

    /** 畫不出來：圖換成一行字 */
    private fun figLost(img: ImageView, told: String, c: Int) {
        val p = img.parent as? LinearLayout ?: return
        val i = p.indexOfChild(img)
        p.removeView(img)
        p.addView(text(told, 13f, c), i)
    }

    /** 黑板旁邊的講解：每一格全文、出處；選擇題選了才講 */
    private fun explain(x: JSONObject) = box(10).apply {
        background = act.round(CARD_R, act.tone("card"))
        setPadding(dp(16), dp(14), dp(16), dp(14))
        explainFill(this, x)
    }.also { talkBox = it }

    private fun explainFill(b: LinearLayout, x: JSONObject) = b.run {
        talkSaid = null
        val items = x.getJSONArray("items")
        // 只有出處的不寫「講解」：底下沒有東西可以講
        if (items.length() > 0 || x.has("say") || x.has("ok")) addView(text("講解", 15f, col(R.color.fg), true))
        str(x, "say")?.let { addView(text(it, 13f, col(R.color.muted))) }
        if (x.has("ok")) addView(text(verdict(x), 15f, col(if (x.optBoolean("ok")) R.color.ok else R.color.warn), true))
        for (i in 0 until items.length()) items.getJSONArray(i).let { it ->
            if (!it.isNull(0)) addView(text(it.getString(0), 12f, col(R.color.accent)))
            val w = it.getJSONObject(1)
            val t = Rich(act).line(w, 15f, said = marking).also(::addView)
            if (marking) w.optJSONArray("spans")?.let { a -> (0 until a.length()).map(a::getJSONArray).firstOrNull { it.getString(2) == "said" } }?.let { p -> talkSaid = Triple(t, p.getInt(0), p.getInt(1)) }
        }
        // 出處就是一頁 Wiki，點了開（同網頁）
        str(x, "source")?.let { s -> addView(text(s, 12f, col(R.color.accent)).apply {
            setPadding(0, dp(8), 0, dp(8))
            str(x, "wiki")?.let { w -> setOnClickListener { act.openWikiTab(w) } }
        }, LinearLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT)) }
    }

    /** 翻到最後一張的那一行 */
    private fun end(e: JSONObject) = box(4).apply {
        background = act.round(CARD_R, act.tone("card"))
        setPadding(dp(16), dp(12), dp(16), dp(12))
        addView(text(e.optString("head"), 15f, col(R.color.accent), true))
        for (k in listOf("skills", "next")) str(e, k)?.let { addView(text(it, 13f, col(R.color.muted))) }
        if (e.optBoolean("ready")) addView(row(act.button("去下一堂", true) { load() }))
    }

    /** 最下面：分段（點了跳到那段第一張）＋上一張／下一張 */
    private fun bar(v: JSONObject) = LinearLayout(act).apply {
        gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(4), dp(16), dp(8))
        val (at, n) = v.optInt("at") to v.optInt("n")
        val segs = v.getJSONArray("segs")
        var on: View? = null
        val chips = row(*Array(segs.length()) { i ->
            val s = segs.getJSONArray(i)
            act.chip(s.getString(0), s.getBoolean(2)) { go(s.getInt(1)) }.also { c -> if (c.isSelected) on = c }
        })
        addView(HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(chips)
            post { on?.let { scrollTo(it.left - dp(40), 0) } }
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { rightMargin = dp(8) })
        fun turn(res: Int, told: String, main: Boolean, ok: Boolean, to: Int) = act.iconButton(res, told, if (main) act.tone("on_accent") else col(R.color.fg)) { go(to) }.apply {
            if (main) background = act.ripple(24, act.round(24, col(R.color.accent)))
            isEnabled = ok; if (!ok) alpha = .4f
        }
        addView(turn(R.drawable.ic_chevron_left, "上一張", false, at > 0, at - 1))
        addView(text("${at + 1}/$n", 13f, col(R.color.muted)).apply { setPadding(dp(4), 0, dp(8), 0); contentDescription = "第 ${at + 1} 張，共 $n 張" })
        addView(turn(R.drawable.ic_chevron_right, "下一張", true, at + 1 < n, at + 1))
    }
}
