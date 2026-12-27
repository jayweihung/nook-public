// 錄音、一直聊、念稿（從 Nook 的 Voice.kt 原樣搬來）。只靠 Android SDK：切句、聽寫、念稿的串流由 App 給函式；
// 這裡不連網、不碰金鑰、不寫檔、不寫 log（要記的叫 App 給的 note，裡面沒有內容）。
package org.quarktech.voice

import android.annotation.SuppressLint
import android.content.BroadcastReceiver
import android.content.Context
import android.content.Intent
import android.content.IntentFilter
import android.media.AudioAttributes
import android.media.AudioDeviceCallback
import android.media.AudioDeviceInfo
import android.media.AudioFocusRequest
import android.media.AudioFormat
import android.media.AudioManager
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.AudioEffect
import android.os.Build
import android.os.Process
import android.os.SystemClock
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.locks.ReentrantLock
import kotlin.concurrent.withLock
import kotlin.math.sqrt

/** 還沒有麥克風權限時說的 */
const val MIC_ASK = "允許用麥克風後，再按一次說話"
/** 按一下說話，等了 6 秒沒聲音（麥克風開不了也是） */
private const val MIC_NOBODY = "沒聽到聲音，再按一次說話"
/** 來電話、別的 App 出聲 */
private const val MIC_LOST = "別的 App 要用聲音，剛剛那句沒送"

/** 說話鍵的耳朵（common-voice 的 Ear）：[hear] 回 0 還沒開口、1 在講、2 講完了、3 沒人講話；[cut] 切掉前後沒人講話的 */
interface Ear {
    fun hear(pcm: ByteArray, n: Int, first: Boolean): Int
    fun cut(pcm: ByteArray): ByteArray
}

/** 一直聊的切句（common-voice 的 Live）：[start] 給這支麥克風在她念時能不能聽（消得掉回音、戴耳機），回這次的號碼；[hear] 回什麼見 [Talk] 的 on */
interface Line {
    fun start(barge: Boolean): Long
    fun hear(id: Long, pcm: ByteArray, n: Int, hers: Int): Long
    /** 第 [id] 次現在用哪組麥克風和喇叭（給 `Live::device`，不寫檔、不寫 log）：沒變就用上次量的回音，換了就重量；空的是分不出來。不接就每次開麥克風都重量 */
    fun device(id: Long, name: String) {}
    /** 系統說這個 App 現在收不收得到音（給 `Live::silenced`）：不接就要全 0 滿 10 秒才看得出來 */
    fun silenced(id: Long, off: Boolean) {}
    fun end()
}

/** 耳機拔掉、藍牙斷了：系統會改用喇叭，要馬上停 */
class Unplugged(private val ctx: Context, private val on: () -> Unit) {
    private val r = object : BroadcastReceiver() { override fun onReceive(c: Context, i: Intent) = on() }
    init { ctx.registerReceiver(r, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), Context.RECEIVER_NOT_EXPORTED) }
    fun close() { runCatching { ctx.unregisterReceiver(r) } }
}

/** 念稿、錄音時拿短暫的音訊焦點：影音（PlayerService 讓 ExoPlayer 管焦點）先停，放掉後接著播；別的 App 的音樂也一樣 */
private class Focus(private val am: AudioManager, usage: Int, lost: () -> Unit = {}) {
    private val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
        .setAudioAttributes(AudioAttributes.Builder().setUsage(usage).build())
        .setOnAudioFocusChangeListener { if (it < 0) lost() }.build()
    /** false：系統不給（通話中） */
    fun take() = am.requestAudioFocus(req) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
    fun drop() { am.abandonAudioFocusRequest(req) }
}

/** 別的 App 正在用麥克風（開會、通話）：不自己開始聽、暫停的也不接著聽（電腦版 `mic::others_listening`）。
 *  清單看不出是誰的：自己開著、剛關掉的時候不要問 */
fun othersListening(am: AudioManager) = am.mode == AudioManager.MODE_IN_CALL || am.mode == AudioManager.MODE_IN_COMMUNICATION || am.activeRecordingConfigurations.isNotEmpty()

/** 念稿的串流只有一個槽（App 的 Slot，Natasha 和上課老師共用），兩個喇叭一次只念一個，不然互搶變雜音 */
private val SAY = ReentrantLock()
/** 現在拿著 SAY 在念的 Speaker：別的要開口時，它若在暫停就先停掉，不然暫停會一直占著槽（#775 審查 808fbf6） */
@Volatile private var sayHolder: Speaker? = null
/** 上次拿的：收完就放掉 SAY，存著的可能還在放，別的要等它放完 */
@Volatile private var sayLast: Speaker? = null

/** 念稿放多大聲（1 是平常）。一直聊時她在念、麥克風有聲音就先小聲（common-voice 的 `Heard.less`，量過回音 0.1 秒內會小下去才會）：是她自己的回音就不用停 */
@Volatile private var gain = 1f
private fun soften(v: Float) { gain = v; sayHolder?.soft() }

/** 這一塊的音量（0–1，s16le），給人物外圈亮 */
internal fun level(b: ByteArray, n: Int): Float {
    var sum = 0.0
    var count = 0
    var i = 0
    while (i + 1 < n) {
        val s = ((b[i + 1].toInt() shl 8) or (b[i].toInt() and 0xff)).toShort() / 32768.0
        sum += s * s; count++; i += 2
    }
    return if (count == 0) 0f else sqrt(sum / count).toFloat() // 原始 RMS，跟電腦版同一把尺
}

/**
 * 說話鍵：16kHz 單聲道 s16le 錄在記憶體，最長 60 秒，交出去就丟（設計稿 §6：不寫檔）。
 * 按住的放開才停；只按一下的（[letGo]）講完自己停。停了叫 [onEnd]（錄音執行緒）：null 是講完了，不然是為什麼不送（沒人講話、來電話、別的 App 要出聲）。
 * 呼叫前要先拿到 RECORD_AUDIO。
 */
class Recorder(am: AudioManager, private val ear: Ear, private val note: (String, Exception?) -> Unit = { _, _ -> }, private val onEnd: (Recorder, String?) -> Unit) {
    private val focus = Focus(am, AudioAttributes.USAGE_ASSISTANT) { lost = true }
    /** 音訊焦點被拿走（來電）：這段不要了 */
    @Volatile private var lost = false
    /** 只按了一下：等講完自己停 */
    @Volatile var free = false; private set
    private val ended = java.util.concurrent.atomic.AtomicBoolean()
    private val buf = ByteArrayOutputStream()
    @Volatile private var on = true
    /** 錄音執行緒走完了：講完了沒 */
    @Volatile private var over = false
    @Volatile var level = 0f; private set
    private val thread: Thread

    init {
        thread = Thread({ val ok = run(); over = true; if (free || lost) end(ok) }, "voice-rec").apply { start() }
    }

    @SuppressLint("MissingPermission") // 呼叫端先拿權限
    private fun run(): Boolean {
        val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val rec = try {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, 8192))
        } catch (e: Exception) { note("開不了麥克風", e); return false }
        if (rec.state != AudioRecord.STATE_INITIALIZED) { rec.release(); return false }
        val chunk = ByteArray(3200) // 0.1 秒
        try {
            if (!focus.take()) lost = true // 錄音時影音先停，才不會錄進去；通話中拿不到，不錄
            rec.startRecording()
            var first = true
            while (on && !lost && buf.size() < MAX) {
                val n = rec.read(chunk, 0, chunk.size)
                if (n <= 0) break
                buf.write(chunk, 0, minOf(n, MAX - buf.size()))
                level = level(chunk, n)
                val h = ear.hear(chunk, n, first)
                first = false
                if (free && h >= 2) return h == 2
            }
            return !lost
        } finally {
            rec.stop(); rec.release(); level = 0f; focus.drop()
        }
    }

    /** 只按了一下就放開：接著聽，講完自己停 */
    fun letGo() {
        free = true
        if (over) end(false) // 麥克風開不了，早就停了
    }

    private fun end(ok: Boolean) { if (on && ended.compareAndSet(false, true)) onEnd(this, if (lost) MIC_LOST else MIC_NOBODY.takeIf { !ok }) }

    /** 停：錄到的（cancel 時丟掉回 null；只按一下的把前後沒人講話的切掉）；會等錄音執行緒停 */
    fun stop(cancel: Boolean = false): ByteArray? {
        on = false
        thread.join(1000)
        val all = buf.toByteArray()
        return when {
            cancel || lost -> null
            // 他自己再按一下送的：聲音小到沒算成開口，也整段送去聽寫
            free -> ear.cut(all).let { if (it.isEmpty() && !ended.get()) all else it }
            else -> all
        }
    }

    companion object {
        const val RATE = 16000
        const val MAX = RATE * 2 * 60
    }
}

/** 現在是戴著耳機聽的：喇叭的聲音不會進麥克風。一般藍牙分不出是耳機還是喇叭，不算（要靠回音消除） */
private fun AudioManager.earphones() = getDevices(AudioManager.GET_DEVICES_OUTPUTS).any {
    it.type in setOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_BLE_HEADSET)
}

/** 接著的麥克風、耳機、喇叭：一直聊暫停時記著，回來不一樣了就不自己接著聽 */
fun AudioManager.plugged() = getDevices(AudioManager.GET_DEVICES_ALL).map { it.type to it.productName.toString() }.toSet()

/**
 * 通話的聲音走法：回音消除要知道喇叭在放什麼，她的聲音得走通話那條路，麥克風才分得出誰在講。
 * 有耳機就用耳機，沒有就外放。通話音量不動：每個裝置各記一份，改了還不回去，下一通電話會太大聲。用完還原走法。
 */
private class CallMode(private val am: AudioManager) {
    /** 走哪個裝置；拔掉要停 */
    @Volatile var device = -1; private set
    private var on = false

    /** 系統給了沒 */
    @Synchronized fun start(): Boolean {
        // 只能聽音樂的藍牙耳機走不了通話：不改走法，不然她的聲音會從喇叭放出來給旁邊的人聽到
        if (am.getDevices(AudioManager.GET_DEVICES_OUTPUTS).any { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_A2DP } && !talks()) return false
        on = true
        am.mode = AudioManager.MODE_IN_COMMUNICATION
        pick()
        return am.mode == AudioManager.MODE_IN_COMMUNICATION
    }

    /** 挑裝置；聊到一半插上耳機也換過去 */
    @Synchronized fun pick() {
        if (!on) return
        if (Build.VERSION.SDK_INT >= 31) {
            val d = am.availableCommunicationDevices.minByOrNull { ORDER.indexOf(it.type).let { i -> if (i < 0) ORDER.size else i } }
            if (d != null && d.id != device && am.setCommunicationDevice(d)) device = d.id
        } else @Suppress("DEPRECATION") { am.isSpeakerphoneOn = !am.earphones() }
    }

    private fun talks() = Build.VERSION.SDK_INT >= 31 && am.availableCommunicationDevices.any { it.type == AudioDeviceInfo.TYPE_BLUETOOTH_SCO || it.type == AudioDeviceInfo.TYPE_BLE_HEADSET }

    @Synchronized fun end() {
        if (!on) return
        on = false
        if (Build.VERSION.SDK_INT >= 31) am.clearCommunicationDevice() else @Suppress("DEPRECATION") { am.isSpeakerphoneOn = false }
        am.mode = AudioManager.MODE_NORMAL
    }

    companion object {
        val ORDER = listOf(AudioDeviceInfo.TYPE_WIRED_HEADSET, AudioDeviceInfo.TYPE_WIRED_HEADPHONES, AudioDeviceInfo.TYPE_USB_HEADSET, AudioDeviceInfo.TYPE_BLE_HEADSET, AudioDeviceInfo.TYPE_BLUETOOTH_SCO, AudioDeviceInfo.TYPE_BUILTIN_SPEAKER)
    }
}

/**
 * 一直聊：麥克風開到 [close]，切句在 Rust（[line]），聲音只在記憶體。呼叫前要先拿到 RECORD_AUDIO。
 * [hers] 她在做什麼（0 沒事、1 在想、2 在念）；[on] 在錄音執行緒叫：[Line.hear] 的 1–7（5 帶第幾次），或下面三種。
 * 耳機拔掉、系統不給是 [LOST]；開到一半別人要出聲是 [OTHER]（來電、別的 App，或自己 App 的影片）。都不會自己接回去：要接著聽就再開一份。
 */
class Talk(ctx: Context, private val am: AudioManager, private val line: Line, private val note: (String, Exception?) -> Unit = { _, _ -> }, private val hers: () -> Int, private val on: (Talk, Int, Int) -> Unit) {
    private val focus = Focus(am, AudioAttributes.USAGE_VOICE_COMMUNICATION) { stop(OTHER) }
    private val call = CallMode(am)
    /** 正在用的那個耳機不見了（只有通話那種連線的藍牙不會有下面那個通知） */
    private val gone = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(d: Array<out AudioDeviceInfo>) = call.pick()
        override fun onAudioDevicesRemoved(d: Array<out AudioDeviceInfo>) { if (d.any { it.id == call.device }) stop(LOST) }
    }
    private val noisy = Unplugged(ctx) { stop(LOST) }
    private val phones = am.earphones()
    @Volatile private var open = true
    @Volatile var level = 0f; private set
    /** 他正在講 */
    @Volatile var talking = false; private set
    /** 她在念的時候也聽得到他；一直聽到她自己就改成她講完才聽（false） */
    @Volatile var barge = true; private set
    /** 麥克風沒有聲音進來：不要寫「在聽」「開口就能插話」 */
    @Volatile var dead = false; private set
    /** 全是 0，還不能說壞了：不要寫「開口就能插話」，要給「換我說」 */
    @Volatile var unsure = false; private set
    /** 沒聲音是系統關的（按了靜音、收起麥克風、別的 App 占著），不是麥克風自己 */
    @Volatile var off = false; private set
    /** 這次聊的號碼，給 chatSay */
    @Volatile var id = 0L; private set

    init {
        am.registerAudioDeviceCallback(gone, null)
        val mine = focus.take() // 聊的時候都拿著：她念稿不另外拿（Speaker.kept）
        Thread({ try { if (mine) run() else stop(LOST) } catch (e: Exception) { note("麥克風停了", e); stop(BROKEN) } }, "voice-talk").start()
    }

    /** 出事了：麥克風先停，再說為什麼 */
    private fun stop(why: Int) { if (open) { open = false; on(this, why, 0) } }

    /** 結束：0.1 秒內關麥克風，手上的聲音丟掉 */
    fun close() {
        open = false
        line.end()
        call.end()
        focus.drop()
        am.unregisterAudioDeviceCallback(gone)
        noisy.close()
    }

    /**
     * 現在用的麥克風和喇叭。拔掉再插，系統給的號碼不一樣，會重量。
     * Android 11 以前、通話模式沒開成：不知道她的聲音從哪出來，分不出有沒有換，回空的（每次開麥克風都重量）
     */
    private fun route(rec: AudioRecord, calling: Boolean): String {
        if (Build.VERSION.SDK_INT < 31 || !calling || call.device < 0) return ""
        return rec.routedDevice?.let { "${it.id} ${call.device}" } ?: ""
    }

    @SuppressLint("MissingPermission") // 呼叫端先拿權限
    private fun run() {
        // 連開兩次時，前一支晚開又關會把後一支的通話模式關掉：已經結束的就不開
        val calling = open && call.start()
        if (!open) return call.end() // 還沒開好就按了結束
        val min = AudioRecord.getMinBufferSize(Recorder.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        // 通話用的音源才有回音消除：她外放念稿時不會聽成有人插話
        val rec = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, Recorder.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, 8192))
        if (rec.state != AudioRecord.STATE_INITIALIZED) { rec.release(); return stop(BROKEN) }
        var soft = false
        var softs = 0
        var cuts = 0
        val aec = if (AcousticEchoCanceler.isAvailable()) AcousticEchoCanceler.create(rec.audioSessionId) else null
        try {
            val clean = aec != null && (aec.enabled || (aec.setEnabled(true) == AudioEffect.SUCCESS && aec.enabled))
            // 她在念時也聽：回音沒消乾淨、聽到的是她自己，common-voice 會認出來、把門檻調高。
            // 喇叭放的，回音消除或通話模式沒開成：她講完才聽。每次開麥克風都重新看
            note("一直聊：耳機 $phones 回音消除 $clean 通話模式 $calling", null)
            id = line.start(phones || clean && calling)
            rec.startRecording()
            var dev = ""
            var out = -1
            var at = 0
            var ticks = 0
            val chunk = ByteArray(640) // 0.02 秒：她自己的回音要在 0.1 秒內小下去才不會停，不多等
            while (open) {
                val n = rec.read(chunk, 0, chunk.size)
                if (n <= 0) return stop(BROKEN)
                if (!open) return
                level = level(chunk, n)
                // 剛開的那一下還問不到麥克風；之後每秒看一次，她的聲音換了地方就馬上看
                if (dev == "" || out != call.device || at++ % 50 == 0) {
                    out = call.device
                    val now = route(rec, calling)
                    if (now != dev) { dev = now; line.device(id, now) }
                }
                if (ticks++ % 25 == 0) { off = am.isMicrophoneMute || rec.activeRecordingConfiguration?.isClientSilenced == true; line.silenced(id, off) }
                val r = line.hear(id, chunk, n, hers())
                if (r < 0) return stop(BROKEN)
                talking = r and 16L != 0L
                barge = r and 32L != 0L
                dead = r and 64L != 0L
                unsure = r and 128L != 0L
                // 要小百分之幾；小聲的時候每次都設：剛換的 AudioTrack、前一份聊天晚收尾把它還原了，都會再設回來
                val less = ((r shr 40) and 127L).toInt()
                if (less > 0 || soft) soften(1f - less / 100f)
                if (less > 0 && !soft) softs++
                soft = less > 0
                val kind = (r and 15L).toInt()
                if (kind == CUT) cuts++
                if (kind != 0) on(this, kind, (r shr 8).toInt())
            }
        } finally { soften(1f); note("一直聊：她在念時小聲 $softs 次、停 $cuts 次", null); aec?.release(); runCatching { rec.stop() }; rec.release(); level = 0f; talking = false }
    }

    companion object {
        /** [Line.hear]：她在念，有人講話 */
        private const val CUT = 4
        const val LOST = 8
        const val BROKEN = 9
        const val OTHER = 10
    }
}

/**
 * 念稿：句子排隊，一句一句跟後端拿 L16 串流、存一小段（[Play]）就邊拿邊放；前一句快放完時先拿下一句。[open] 要一句，回 `{"rate"}` 或 `{"error","busy"?,"login"?,"cut"?}`（cut 是被 [onStop] 放開的，不算失敗）；
 * [read] 接著讀 s16le 單聲道，0 是完了。stop() 之後排著的、念到一半的都丟掉。[onBusy]、[onFail]、[onLost] 在念稿執行緒或主執行緒叫：
 * onBusy 是念稿沒空、要重新登入，後面的句子不念；onFail 每次失敗都叫；onLost 是來電、別的 App 拿走聲音（預設不管，接著念）；
 * [onStop] 在 stop() 裡叫：正在等後端的那句（卡在 [open]、[read]）馬上放開，不擋下一句。只有這份拿著念稿的槽時才叫。
 */
class Speaker(
    private val am: AudioManager,
    private val onBusy: (JSONObject) -> Unit,
    private val open: (String) -> String,
    private val read: (ByteArray) -> Int,
    /** 用念稿串流那個槽的（Natasha、老師）才要排 SAY；Wiki 朗讀有自己的槽，不用等 Natasha 念完 */
    private val shared: Boolean = true,
    private val onFail: (JSONObject) -> Unit = {},
    private val onLost: () -> Unit = {},
    private val note: (String, Exception?) -> Unit = { _, _ -> },
    private val onStop: () -> Unit = {},
) {
    private val focus = Focus(am, AudioAttributes.USAGE_ASSISTANT) { onLost() }
    private val worker = Executors.newSingleThreadExecutor { Thread(it, "voice-say") }
    private val round = AtomicInteger()
    private val pending = AtomicInteger()
    @Volatile var level = 0f; private set
    /** 正在念的那句（人物對嘴用），沒在念是空的 */
    @Volatile var words = ""; private set
    /** 正在念第幾句（say 給的 tag；念稿控制列照它標），都念完是 0 */
    @Volatile var now = 0; private set
    /** 暫停中：喇叭停、念稿執行緒停在這句等，繼續從停的地方接著念 */
    @Volatile var paused = false; private set
    /** 下面這些都拿著 [lock] 動。寫喇叭不會卡在裡面（WRITE_NON_BLOCKING），畫面執行緒叫 stop、pause 不用等 */
    private val lock = ReentrantLock()
    private val turn = lock.newCondition()
    private val sound = Play()
    @Volatile private var track: AudioTrack? = null
    private var pump: Thread? = null
    private var closed = false
    /** 喇叭在放（沒得放就歇著） */
    @Volatile private var going = false
    /** 正在拿的那句 */
    private var asking: Part? = null
    /** 交給喇叭的那一塊、寫到哪 */
    private var out = ByteArray(0)
    private var outAt = 0
    private var volume = -1f
    /** 喇叭上次往前走是什麼時候、走到哪；上次沒得放是什麼時候 */
    private var movedAt = 0L
    private var head = 0
    @Volatile private var dry = 0L
    private var told = 0
    /** 還有沒放完的 */
    private val busy get() = lock.withLock { going || !sound.idle }
    /** 一直聊的時候音訊焦點由 [Talk] 拿著，這裡再拿會把它擠掉；聲音也走通話那條路，回音才消得掉 */
    @Volatile var kept = false
    private var usage = 0

    /** 還有句子在排或在念 */
    val speaking get() = pending.get() > 0
    /** 這句跟後端要了、聲音還沒來：從什麼時候等起，沒在等是 0 */
    @Volatile private var asked = 0L
    /** 聲音還在準備：等了幾秒，不到 2 秒是 0（不用說）；前一句還在放的不算等 */
    val prep get() = asked.takeIf { it > 0 && speaking && !paused && !going }?.let { ((SystemClock.uptimeMillis() - maxOf(it, dry)) / 1000).toInt() }?.takeIf { it >= 2 } ?: 0

    fun say(text: String, tag: Int = 0) {
        val r = round.get()
        pending.incrementAndGet()
        worker.execute {
            try {
                val go = { if (r == round.get()) play(Part(tag, text), r) }
                if (r == round.get()) {
                    if (shared) {
                        // 等槽：拿著的在暫停就停掉它（暫停不能一直占著）；等的時候自己被停掉就不等了
                        while (!SAY.tryLock(100, TimeUnit.MILLISECONDS)) {
                            if (r != round.get()) return@execute
                            sayHolder?.takeIf { it !== this && it.paused }?.stop()
                        }
                        try {
                            while (r == round.get()) {
                                val l = sayLast?.takeIf { it !== this && it.busy } ?: break
                                if (l.paused) l.stop()
                                Thread.sleep(20)
                            }
                            sayHolder = this; sayLast = this; go()
                        } finally { sayHolder = null; SAY.unlock() }
                    } else go()
                }
            }
            // AudioTrack 建不起來（原生的用完了）、寫的時候壞掉：這句不念，不能讓例外在執行緒裡把整個 App 帶走
            catch (e: Exception) { note("念不出來", e); onFail(JSONObject().put("error", e.message ?: "播放器壞了")) }
            finally { asked = 0; if (pending.decrementAndGet() == 0) focus.drop(); lock.withLock { asking = null; show(); if (!speaking) tell() } }
        }
    }

    /** 暫停／繼續（還沒念的照排，不丟） */
    fun pause(on: Boolean) = lock.withLock {
        paused = on
        if (on) level = 0f
        if (going) track?.let { runCatching { if (on) it.pause() else it.play() } }
        movedAt = SystemClock.uptimeMillis()
        turn.signalAll()
    }

    /** 照 [gain] 放：系統會滑過去，不會喀一聲。一直聊只管念稿那個槽的 */
    internal fun soft() { if (shared) track?.let { runCatching { it.setVolume(gain) } } }

    fun stop() {
        round.incrementAndGet()
        lock.withLock {
            paused = false
            track?.let { runCatching { it.pause(); it.flush() } }
            still()
            sound.clear()
            level = 0f
        }
        if (shared && sayHolder === this) onStop()
    }

    /** 重建（換外觀、深淺色）時叫：原生的 AudioTrack 要 release，不然每次漏一個 */
    fun close() {
        stop()
        if (sayLast === this) sayLast = null
        lock.withLock { closed = true; turn.signalAll() } // 放聲音那條自己 release
        worker.shutdown()
    }

    private fun play(p: Part, r: Int) {
        lock.withLock { asking = p; show() }
        asked = SystemClock.uptimeMillis()
        val j = JSONObject(open(p.words))
        if (!j.has("rate")) {
            asked = 0
            if (j.optBoolean("cut")) return
            settle(r) // 前面念得出來的先放完再說
            // 已經停掉的那句出錯不算（登入過期除外）：不然 round+1 會把接著排的句子（暫停後繼續）一起取消
            if (r != round.get() && !j.optBoolean("login")) return
            note("念不出來：" + j.optString("error"), null)
            onFail(j)
            if (j.optBoolean("busy") || j.optBoolean("login")) { round.incrementAndGet(); onBusy(j) }
            return
        }
        val rate = j.getInt("rate")
        if (!kept && !focus.take()) onLost() // 排著的句子念完才放（say 的 finally）
        val use = if (kept && am.mode == AudioManager.MODE_IN_COMMUNICATION) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_ASSISTANT
        if (track?.sampleRate != rate || usage != use) {
            settle(r)
            if (r != round.get()) return
            speaker(rate, use)
        }
        try {
            val b = ByteArray(8193)
            val tmp = ByteArray(8192)
            var have = 0 // 上一塊剩一個 byte（s16 兩個一組）
            while (r == round.get()) {
                // 存夠了就先不拿（暫停時也會停在這裡）
                lock.withLock { while (r == round.get() && sound.secs >= AHEAD_S) turn.await(50, TimeUnit.MILLISECONDS) }
                val n = read(tmp)
                asked = 0
                if (n <= 0) break
                System.arraycopy(tmp, 0, b, have, n)
                val total = have + n
                val even = total - total % 2
                // 停掉的不排：拿著鎖看，不然 stop 剛清掉又排進去，會再放出一段
                lock.withLock { if (r == round.get() && track != null) { sound.feed(p, b, even); turn.signalAll() } }
                have = total % 2
                if (have == 1) b[0] = b[total - 1]
            }
        } finally { lock.withLock { sound.fed(); turn.signalAll() } }
        // 後面沒有排著的才等它放完；有就先去拿，兩句中間才不會空一段
        settle(r) { pending.get() == 1 }
    }

    /** 等存著的放完；停掉就不等了 */
    private fun settle(r: Int, on: () -> Boolean = { true }) { while (r == round.get() && busy && on()) Thread.sleep(20) }

    /** 換一個喇叭（取樣率、用途不一樣，或還沒有） */
    private fun speaker(rate: Int, use: Int) {
        // 多留一點：放聲音那條晚一下輪到也不會斷
        val size = maxOf(AudioTrack.getMinBufferSize(rate, AudioFormat.CHANNEL_OUT_MONO, AudioFormat.ENCODING_PCM_16BIT), rate / 10 * 2)
        lock.withLock {
            track?.release()
            track = null
            if (closed) return
            track = AudioTrack.Builder()
                .setAudioAttributes(AudioAttributes.Builder().setUsage(use).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
                .setTransferMode(AudioTrack.MODE_STREAM)
                .setBufferSizeInBytes(size)
                .build()
            usage = use
            sound.rate = rate
            out = ByteArray(rate / 50 * 2) // 0.02 秒一塊
            still()
            pump = pump ?: Thread(::run, "voice-out").apply { start() }
        }
    }

    /** 放聲音的執行緒：有得放才醒 */
    private fun run() {
        Process.setThreadPriority(Process.THREAD_PRIORITY_AUDIO)
        lock.withLock {
            while (!closed) {
                val more = try { step() } catch (e: Exception) { broke(e); false }
                if (more) turn.await(5, TimeUnit.MILLISECONDS) else turn.await()
            }
            track?.release()
            track = null
        }
    }

    /** 喇叭有空位就補，看它放到哪。回還要不要再來（沒得放、暫停中就不用） */
    private fun step(): Boolean {
        val t = track ?: return false
        if (paused) return false
        val at = SystemClock.uptimeMillis()
        if (!going) {
            if (!sound.ready) return false
            going = true
            movedAt = at
            t.play()
        }
        // 換句時沒有人拿著 SAY，soften 叫不到
        if (shared && volume != gain) { volume = gain; soft() }
        // 沒得放也補靜音，剩下的才推得到喇叭；都聽完了就歇著
        do {
            if (outAt == out.size) { sound.fill(out); outAt = 0 }
            val w = t.write(out, outAt, out.size - outAt, AudioTrack.WRITE_NON_BLOCKING)
            if (w < 0) { broke(null); return false }
            outAt += w
        } while (outAt == out.size)
        val h = t.playbackHeadPosition
        if (h != head) { head = h; movedAt = at }
        // 沒暫停卻一直不動（喇叭出事）：不卡住後面的
        else if (at - movedAt > 2000) { broke(null); return false }
        sound.heard(h)
        if (sound.idle) { t.pause(); t.flush(); still() }
        show()
        return going
    }

    /** 喇叭歇著，下次從頭數 */
    private fun still() { going = false; outAt = out.size; head = 0; volume = -1f; dry = SystemClock.uptimeMillis(); sound.rest() }

    /** 喇叭壞了：這句剩下的不念，下一句換一個新的 */
    private fun broke(e: Exception?) {
        note("喇叭沒在放，這句不念了", e)
        track?.release()
        track = null
        still()
        sound.clear()
        level = 0f
    }

    /** 畫面要的照喇叭真的放到哪裡，不是收到哪裡 */
    private fun show() {
        val p = sound.now ?: asking
        words = p?.words ?: ""
        if (p != null) now = p.tag else if (!speaking) now = 0
        level = if (going && !paused) sound.level else 0f
    }

    /** 念到一半等過聲音的記一筆（只有次數） */
    private fun tell() { if (sound.gaps > told) note("念稿：念到一半等聲音 ${sound.gaps - told} 次", null); told = sound.gaps }

    private companion object {
        /** 最多先存這麼多秒，再多就等放掉一些才拿 */
        const val AHEAD_S = 2f
    }
}
