package org.quarktech.nook

import android.os.SystemClock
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
import android.util.Log
import org.json.JSONObject
import java.io.ByteArrayOutputStream
import java.util.concurrent.Executors
import java.util.concurrent.atomic.AtomicInteger
import kotlin.math.sqrt

/** 還沒有麥克風權限時說的 */
internal const val MIC_ASK = "允許用麥克風後，再按一次說話"
internal const val CHAT_LOST = "別的地方要用聲音，或耳機拔掉了，先結束聊天了"
/** 問的時候和要念的時候接的耳機不一樣：不突然從喇叭念出來 */
internal const val EARS = "耳機、喇叭或麥克風換了，先不念，看字就好"
/** 這則寫好了、一句都沒念 */
internal const val UNREAD = "剛剛先停了，這則沒有念；要聽按「再念一次」"
/** 問老師的是上一張，聽寫回來前翻走了 */
internal const val MOVED = "翻到別張了，剛剛那句沒送"
/** 一直聊：老師答完多久沒人說話就接著講課（同電腦版 GO_ON） */
internal const val GO_ON_MS = 4000L
/** 按一下說話，等了 6 秒沒聲音（麥克風開不了也是） */
private const val MIC_NOBODY = "沒聽到聲音，再按一次說話"
/** 來電話、別的 App 出聲 */
private const val MIC_LOST = "別的 App 要用聲音，剛剛那句沒送"

/** 念稿、錄音時拿短暫的音訊焦點：影音（PlayerService 讓 ExoPlayer 管焦點）先停，放掉後接著播；別的 App 的音樂也一樣 */
private class Focus(private val am: AudioManager, usage: Int, lost: () -> Unit = {}) {
    private val req = AudioFocusRequest.Builder(AudioManager.AUDIOFOCUS_GAIN_TRANSIENT)
        .setAudioAttributes(AudioAttributes.Builder().setUsage(usage).build())
        .setOnAudioFocusChangeListener { if (it < 0) lost() }.build()
    /** false：系統不給（通話中） */
    fun take() = am.requestAudioFocus(req) == AudioManager.AUDIOFOCUS_REQUEST_GRANTED
    fun drop() { am.abandonAudioFocusRequest(req) }
}

/** 念稿的串流只有一個槽（nook-jni natasha.rs 的 TTS，Natasha 和上課老師共用），兩個喇叭一次只念一個，不然互搶變雜音 */
private val SAY = java.util.concurrent.locks.ReentrantLock()
/** 現在拿著 SAY 在念的 Speaker：別的要開口時，它若在暫停就先停掉，不然暫停會一直占著槽（#775 審查 808fbf6） */
@Volatile private var sayHolder: Speaker? = null

/** 這一塊的音量（0–1，s16le），給人物外圈亮 */
private fun level(b: ByteArray, n: Int): Float {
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
class Recorder(am: AudioManager, private val onEnd: (Recorder, String?) -> Unit) {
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
        thread = Thread({ val ok = run(); over = true; if (free || lost) end(ok) }, "nook-rec").apply { start() }
    }

    @SuppressLint("MissingPermission") // 呼叫端先拿權限
    private fun run(): Boolean {
        val min = AudioRecord.getMinBufferSize(RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        val rec = try {
            AudioRecord(MediaRecorder.AudioSource.VOICE_RECOGNITION, RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, 8192))
        } catch (e: Exception) { Log.w("nook", "開不了麥克風", e); return false }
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
                val h = NativeNook.voiceHear(chunk, n, first)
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
            free -> NativeNook.voiceCut(all).let { if (it.isEmpty() && !ended.get()) all else it }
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
 * 一直聊：麥克風開到 [close]，切句在 Rust（nook-jni chat.rs），聲音只在記憶體。呼叫前要先拿到 RECORD_AUDIO。
 * [hers] 她在做什麼（0 沒事、1 在想、2 在念）；[on] 在錄音執行緒叫：NativeNook.chatHear 的 1–5（5 帶第幾次），或下面三種。
 * 耳機拔掉、系統不給是 [LOST]；開到一半別人要出聲是 [OTHER]（來電、別的 App，或 Nook 自己的影片）。暫停就是丟掉這份，回來再開一份。
 */
class Talk(private val ctx: Context, private val am: AudioManager, private val hers: () -> Int, private val on: (Talk, Int, Int) -> Unit) {
    private val focus = Focus(am, AudioAttributes.USAGE_VOICE_COMMUNICATION) { stop(OTHER) }
    private val call = CallMode(am)
    /** 正在用的那個耳機不見了（只有通話那種連線的藍牙不會有下面那個通知） */
    private val gone = object : AudioDeviceCallback() {
        override fun onAudioDevicesAdded(d: Array<out AudioDeviceInfo>) = call.pick()
        override fun onAudioDevicesRemoved(d: Array<out AudioDeviceInfo>) { if (d.any { it.id == call.device }) stop(LOST) }
    }
    /** 耳機拔掉、藍牙斷了：系統會改用喇叭，所以馬上停 */
    private val noisy = object : BroadcastReceiver() { override fun onReceive(c: Context, i: Intent) = stop(LOST) }
    private val phones = am.earphones()
    @Volatile private var open = true
    @Volatile var level = 0f; private set
    /** 他正在講 */
    @Volatile var talking = false; private set
    /** 她在念的時候也聽得到他；一直聽到她自己就改成她講完才聽（false） */
    @Volatile var barge = true; private set
    /** 這次聊的號碼，給 chatSay */
    @Volatile var id = 0L; private set

    init {
        ctx.registerReceiver(noisy, IntentFilter(AudioManager.ACTION_AUDIO_BECOMING_NOISY), Context.RECEIVER_NOT_EXPORTED)
        am.registerAudioDeviceCallback(gone, null)
        val mine = focus.take() // 聊的時候都拿著：她念稿不另外拿（Speaker.kept）
        Thread({ try { if (mine) run() else stop(LOST) } catch (e: Exception) { Log.w("nook", "麥克風停了", e); stop(BROKEN) } }, "nook-talk").start()
    }

    /** 出事了：麥克風先停，再說為什麼 */
    private fun stop(why: Int) { if (open) { open = false; on(this, why, 0) } }

    /** 結束：0.1 秒內關麥克風，手上的聲音丟掉 */
    fun close() {
        open = false
        NativeNook.chatEnd()
        call.end()
        focus.drop()
        am.unregisterAudioDeviceCallback(gone)
        runCatching { ctx.unregisterReceiver(noisy) }
    }

    @SuppressLint("MissingPermission") // 呼叫端先拿權限
    private fun run() {
        val calling = call.start()
        if (!open) return call.end() // 還沒開好就按了結束
        val min = AudioRecord.getMinBufferSize(Recorder.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
        // 通話用的音源才有回音消除：她外放念稿時不會聽成有人插話
        val rec = AudioRecord(MediaRecorder.AudioSource.VOICE_COMMUNICATION, Recorder.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT, maxOf(min, 8192))
        if (rec.state != AudioRecord.STATE_INITIALIZED) { rec.release(); return stop(BROKEN) }
        val aec = if (AcousticEchoCanceler.isAvailable()) AcousticEchoCanceler.create(rec.audioSessionId) else null
        try {
            val clean = aec != null && (aec.enabled || (aec.setEnabled(true) == AudioEffect.SUCCESS && aec.enabled))
            // 她在念時也聽：回音沒消乾淨、聽到的是她自己，nook-core 會認出來、把門檻調高。
            // 喇叭放的，回音消除或通話模式沒開成：她講完才聽，畫面有「換我說」。每次開麥克風都重新看
            Log.i("nook", "一直聊：耳機 $phones 回音消除 $clean 通話模式 $calling")
            id = NativeNook.chatStart(phones || clean && calling)
            rec.startRecording()
            val chunk = ByteArray(1920) // 0.06 秒
            while (open) {
                val n = rec.read(chunk, 0, chunk.size)
                if (n <= 0) return stop(BROKEN)
                if (!open) return
                level = level(chunk, n)
                val r = NativeNook.chatHear(id, chunk, n, hers())
                if (r < 0) return stop(BROKEN)
                talking = r and 16L != 0L
                barge = r and 32L != 0L
                val kind = (r and 15L).toInt()
                if (kind != 0) on(this, kind, (r shr 8).toInt())
            }
        } finally { aec?.release(); runCatching { rec.stop() }; rec.release(); level = 0f; talking = false }
    }

    companion object {
        const val LOST = 8
        const val BROKEN = 9
        const val OTHER = 10
    }
}

/**
 * 念稿：句子排隊，一句一句跟後端拿 L16 串流、邊拿邊放（nook-jni 的 natashaTts／natashaTtsRead）。
 * stop() 之後排著的、念到一半的都丟掉。[onBusy] 在念稿執行緒叫，給 natashaTts 的錯誤（念稿沒空、要重新登入），後面的句子不念。
 */
/** 預設念 Natasha 的稿；open／read 換成別的來源（Wiki 朗讀：wikiAudio／wikiAudioRead）。onFail 每次失敗都叫 */
class Speaker(
    private val am: AudioManager,
    private val onBusy: (JSONObject) -> Unit,
    private val open: (String) -> String = NativeNook::natashaTts,
    private val read: (ByteArray) -> Int = NativeNook::natashaTtsRead,
    /** 用念稿串流那個槽的（Natasha、老師）才要排 SAY；Wiki 朗讀有自己的槽，不用等 Natasha 念完 */
    private val shared: Boolean = true,
    private val onFail: (JSONObject) -> Unit = {},
) {
    private val focus = Focus(am, AudioAttributes.USAGE_ASSISTANT)
    private val worker = Executors.newSingleThreadExecutor { Thread(it, "nook-say") }
    private val round = AtomicInteger()
    private val pending = AtomicInteger()
    @Volatile var level = 0f; private set
    /** 正在念的那句（人物對嘴用），沒在念是空的 */
    @Volatile var words = ""; private set
    /** 正在念第幾句（say 給的 tag；念稿控制列照它標），都念完是 0 */
    @Volatile var now = 0; private set
    /** 暫停中：喇叭停、念稿執行緒停在這句等，繼續從停的地方接著念 */
    @Volatile var paused = false; private set
    @Volatile private var track: AudioTrack? = null
    /** 一直聊的時候音訊焦點由 [Talk] 拿著，這裡再拿會把它擠掉；聲音也走通話那條路，回音才消得掉 */
    @Volatile var kept = false
    private var usage = 0
    /** 好像有人插話：先小聲 */
    @Volatile var low = false
        set(v) { field = v; track?.let { runCatching { it.setVolume(if (v) .2f else 1f) } } }

    /** 還有句子在排或在念 */
    val speaking get() = pending.get() > 0
    /** 這句跟後端要了、聲音還沒來：從什麼時候等起，沒在等是 0 */
    @Volatile private var asked = 0L
    /** 聲音還在準備：等了幾秒，不到 2 秒不說（#1253） */
    val prep get() = asked.takeIf { it > 0 && speaking && !paused }?.let { ((SystemClock.uptimeMillis() - it) / 1000).toInt() }?.takeIf { it >= 2 } ?: 0

    fun say(text: String, tag: Int = 0) {
        val r = round.get()
        pending.incrementAndGet()
        worker.execute {
            try {
                val go = { if (r == round.get()) { words = text; now = tag; play(text, r) } }
                if (r == round.get()) {
                    if (shared) {
                        // 等槽：拿著的在暫停就停掉它（暫停不能一直占著）；等的時候自己被停掉就不等了
                        while (!SAY.tryLock(100, java.util.concurrent.TimeUnit.MILLISECONDS)) {
                            if (r != round.get()) return@execute
                            sayHolder?.takeIf { it !== this && it.paused }?.stop()
                        }
                        try { sayHolder = this; go() } finally { sayHolder = null; SAY.unlock() }
                    } else go()
                }
            }
            // AudioTrack 建不起來（原生的用完了）、寫的時候壞掉：這句不念，不能讓例外在執行緒裡把整個 App 帶走
            catch (e: Exception) { Log.w("nook", "念不出來", e); onFail(JSONObject().put("error", e.message ?: "播放器壞了")) }
            finally { if (pending.decrementAndGet() == 0) { focus.drop(); now = 0 }; level = 0f; words = ""; asked = 0 }
        }
    }

    /** 暫停／繼續（還沒念的照排，不丟） */
    fun pause(on: Boolean) {
        paused = on
        track?.let { runCatching { if (on) it.pause() else it.play() } }
        if (on) level = 0f
    }

    fun stop() {
        round.incrementAndGet()
        paused = false
        // 正在等後端的那句馬上放開，不擋下一句
        if (shared && sayHolder === this) NativeNook.natashaTtsStop()
        track?.let { runCatching { it.pause(); it.flush() } }
        level = 0f
    }

    /** 重建（換外觀、深淺色）時叫：原生的 AudioTrack 要 release，不然每次漏一個；排在 worker 上，正在念的那句停了才放 */
    fun close() {
        stop()
        runCatching { worker.execute { track?.release(); track = null } }
        worker.shutdown()
    }

    private fun play(text: String, r: Int) {
        asked = SystemClock.uptimeMillis()
        val j = JSONObject(open(text))
        if (!j.has("rate")) {
            asked = 0
            if (j.optBoolean("cut")) return
            // 已經停掉的那句出錯不算（登入過期除外）：不然 round+1 會把接著排的句子（暫停後繼續）一起取消
            if (r != round.get() && !j.optBoolean("login")) return
            Log.w("nook", "念不出來：" + j.optString("error"))
            onFail(j)
            if (j.optBoolean("busy") || j.optBoolean("login")) { round.incrementAndGet(); onBusy(j) }
            return
        }
        val rate = j.getInt("rate")
        if (!kept) focus.take() // 排著的句子念完才放（say 的 finally）
        val use = if (kept && am.mode == AudioManager.MODE_IN_COMMUNICATION) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_ASSISTANT
        val t = track?.takeIf { it.sampleRate == rate && usage == use } ?: run {
            track?.release()
            usage = use
            AudioTrack.Builder()
                .setAudioAttributes(AudioAttributes.Builder().setUsage(use).setContentType(AudioAttributes.CONTENT_TYPE_SPEECH).build())
                .setAudioFormat(AudioFormat.Builder().setSampleRate(rate).setChannelMask(AudioFormat.CHANNEL_OUT_MONO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
                .setTransferMode(AudioTrack.MODE_STREAM)
                .build().also { track = it }
        }
        hold(r)
        t.setVolume(if (low) .2f else 1f)
        t.play()
        val b = ByteArray(8193)
        val tmp = ByteArray(8192)
        var have = 0 // 上一塊剩一個 byte（s16 兩個一組）
        while (r == round.get()) {
            hold(r)
            val n = read(tmp)
            asked = 0
            if (n <= 0) break
            System.arraycopy(tmp, 0, b, have, n)
            val total = have + n
            val even = total - total % 2
            if (even > 0) { level = level(b, even); t.write(b, 0, even) }
            have = total % 2
            if (have == 1) b[0] = b[total - 1]
        }
        // 串流模式的 stop 會把寫進去的放完；被插話就直接丟
        if (r == round.get()) t.stop() else { t.pause(); t.flush() }
    }

    /** 暫停時停在這裡等（停掉、插話就放開） */
    private fun hold(r: Int) { while (paused && r == round.get()) Thread.sleep(50) }
}
