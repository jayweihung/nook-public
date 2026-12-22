package org.quarktech.nook

import android.app.PendingIntent
import android.content.Intent
import android.os.Handler
import android.os.Looper
import android.util.Log
import androidx.media3.common.AudioAttributes
import androidx.media3.common.C
import androidx.media3.common.PlaybackException
import androidx.media3.common.Player
import androidx.media3.exoplayer.ExoPlayer
import androidx.media3.session.MediaSession
import androidx.media3.session.MediaSessionService
import org.json.JSONObject
import java.util.concurrent.Executors

/**
 * 影音（第 3 步）：播放在這個前景服務（Media3），App 關到背景、鎖屏也照播；通知列和鎖屏的控制、耳機拔掉暫停都由 Media3 做。
 * 存位置也在這裡：播放中每秒、開始和停下時報給 nook-jni（mediaTick），什麼時候真的存由 nook-core 的 Saver 決定（跟桌面同規則）。
 * 畫面（NookActivity）用 MediaController 接這個 session，只畫清單、控制鈕和逐字稿。
 */
class PlayerService : MediaSessionService() {
    private var session: MediaSession? = null
    private val ui = Handler(Looper.getMainLooper())
    // mediaTick、mediaUrl 會連網，照順序跑
    private val net = Executors.newSingleThreadExecutor()
    /** 已經重拿過網址的那集（簽好的網址過期、斷線時只重試一次） */
    private var retried: String? = null

    private val ticker = object : Runnable {
        override fun run() {
            if (session?.player?.isPlaying == true) report()
            ui.postDelayed(this, 1000)
        }
    }

    /** 循環（單句、A-B）到尾巴跳回去、跟讀念完一句就停：放在服務，App 在背景、鎖屏也照循環；只在播放中排，停了不耗電 */
    private val looping = object : Runnable {
        override fun run() {
            val p = session?.player ?: return
            if (!p.isPlaying) return
            NativeNook.mediaBack(p.currentPosition).takeIf { it >= 0 }?.let { p.seekTo(it) }
            // 跟讀：念完一句就停，跟著念完再按播放
            if (NativeNook.mediaShadowStop(p.currentPosition)) p.pause()
            ui.postDelayed(this, 50)
        }
    }

    override fun onCreate() {
        super.onCreate()
        val speech = AudioAttributes.Builder().setUsage(C.USAGE_MEDIA).setContentType(C.AUDIO_CONTENT_TYPE_SPEECH).build()
        val player = ExoPlayer.Builder(this)
            .setAudioAttributes(speech, true) // 讓系統管音訊焦點：來電、別的 App 播時暫停
            .setHandleAudioBecomingNoisy(true)
            .build()
        player.addListener(object : Player.Listener {
            override fun onIsPlayingChanged(playing: Boolean) {
                if (playing) retried = null
                ui.removeCallbacks(looping)
                if (playing) ui.post(looping)
                report()
            }
            override fun onPlayerError(e: PlaybackException) = retry(player)
            // 跟讀：跳了位置（點句子、拉進度條、通知列和鎖屏的進度條、循環跳回都走這裡）就重算，跳過句尾不算念完
            override fun onPositionDiscontinuity(oldPosition: Player.PositionInfo, newPosition: Player.PositionInfo, reason: Int) {
                if (reason == Player.DISCONTINUITY_REASON_SEEK) NativeNook.mediaSeeked()
            }
        })
        val open = PendingIntent.getActivity(this, 0, Intent(this, NookActivity::class.java), PendingIntent.FLAG_IMMUTABLE)
        session = MediaSession.Builder(this, player)
            .setSessionActivity(open)
            .setCallback(object : MediaSession.Callback {
                // 只給本 App 和系統（通知列、鎖屏、藍牙這些有 MEDIA_CONTENT_CONTROL 的）接；別的 App 拿不到在聽什麼、也控制不了
                override fun onConnect(s: MediaSession, c: MediaSession.ControllerInfo) =
                    if (c.isTrusted || c.packageName == packageName) super.onConnect(s, c) else MediaSession.ConnectionResult.reject()
            })
            .build()
        ui.post(ticker)
    }

    override fun onGetSession(c: MediaSession.ControllerInfo) = session

    /** 報一次位置（在主執行緒讀播放器，網路在 net） */
    private fun report() {
        val p = session?.player ?: return
        if (p.mediaItemCount == 0) return
        val pos = p.currentPosition
        val dur = p.duration // 還不知道是 C.TIME_UNSET（負的），Rust 當成沒有
        val playing = p.isPlaying
        net.execute { NativeNook.mediaTick(pos, dur, playing)?.let { Log.w(TAG, "播放位置沒存到：$it") } }
    }

    /** 播不了（網址過期、斷線）：重拿網址，從原本的位置接著播；同一集只試一次 */
    private fun retry(p: Player) {
        val item = p.currentMediaItem ?: return
        if (retried == item.mediaId) return
        retried = item.mediaId
        val pos = p.currentPosition
        net.execute {
            val u = runCatching { JSONObject(NativeNook.mediaUrl()).optString("url") }.getOrDefault("")
            ui.post {
                if (u.isEmpty() || p.currentMediaItem?.mediaId != item.mediaId) return@post
                // 不叫 play()：本來在播的會自己接著播，暫停時斷線的就照樣停著
                p.setMediaItem(item.buildUpon().setUri(u).build(), pos)
                p.prepare()
            }
        }
    }

    /** 從最近使用的 App 滑掉：沒在播就整個停掉，在播就照播（通知列還在） */
    override fun onTaskRemoved(i: Intent?) {
        val p = session?.player
        if (p == null || !p.playWhenReady || p.mediaItemCount == 0) stopSelf()
    }

    override fun onDestroy() {
        ui.removeCallbacks(ticker)
        ui.removeCallbacks(looping)
        session?.run {
            if (player.mediaItemCount > 0) {
                val pos = player.currentPosition; val dur = player.duration
                net.execute { NativeNook.mediaTick(pos, dur, false) } // 停下前存最後的位置
            }
            player.release()
            release()
        }
        session = null
        net.shutdown() // 排著的（存位置）跑完才停
        super.onDestroy()
    }

    private companion object {
        const val TAG = "nook"
    }
}
