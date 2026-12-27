package org.quarktech.nook

import android.media.AudioManager
import android.util.Log
import org.json.JSONObject
import org.quarktech.voice.Ear
import org.quarktech.voice.Line
import org.quarktech.voice.Recorder
import org.quarktech.voice.Speaker

// 錄音、一直聊、念稿在 common 的 android/voice（QuarkTech 同一份）；這裡接上 Nook 的核心（nook-jni）

internal const val CHAT_LOST = "別的地方要用聲音，或耳機拔掉了，先結束聊天了"
/** 問的時候和要念的時候接的耳機不一樣：不突然從喇叭念出來 */
internal const val EARS = "耳機、喇叭或麥克風換了，先不念，看字就好"
/** 還沒給麥克風權限 */
internal const val MIC_FIRST = "允許用麥克風後，再問一句或按「一直聊」就開始聊"
/** 這則寫好了、一句都沒念 */
internal const val UNREAD = "剛剛先停了，這則沒有念；要聽按「再念一次」"
/** 問老師的是上一張，聽寫回來前翻走了 */
internal const val MOVED = "翻到別張了，剛剛那句沒送"

internal fun note(s: String, e: Exception?) { if (e == null) Log.i("nook", s) else Log.w("nook", s, e) }

private object KeyEar : Ear {
    override fun hear(pcm: ByteArray, n: Int, first: Boolean) = NativeNook.voiceHear(pcm, n, first)
    override fun cut(pcm: ByteArray): ByteArray = NativeNook.voiceCut(pcm)
}

internal object ChatLine : Line {
    override fun start(barge: Boolean) = NativeNook.chatStart(barge)
    override fun hear(id: Long, pcm: ByteArray, n: Int, hers: Int) = NativeNook.chatHear(id, pcm, n, hers)
    override fun device(id: Long, name: String) = NativeNook.chatDevice(id, name)
    override fun silenced(id: Long, off: Boolean) = NativeNook.chatSilenced(id, off)
    override fun end() = NativeNook.chatEnd()
}

/** 說話鍵 */
internal fun recorder(am: AudioManager, onEnd: (Recorder, String?) -> Unit) = Recorder(am, KeyEar, ::note, onEnd)

/** 念 Natasha 的稿；老師的換 [open]。兩個共用一個念稿的槽 */
internal fun natVoice(am: AudioManager, onBusy: (JSONObject) -> Unit, open: (String) -> String = NativeNook::natashaTts, onFail: (JSONObject) -> Unit = {}) =
    Speaker(am, onBusy, open, NativeNook::natashaTtsRead, onFail = onFail, note = ::note, onStop = NativeNook::natashaTtsStop)
