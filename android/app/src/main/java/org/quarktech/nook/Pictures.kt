package org.quarktech.nook

import android.app.Activity
import android.content.ActivityNotFoundException
import android.content.Intent
import android.graphics.Bitmap
import android.graphics.Canvas
import android.graphics.Color
import android.graphics.ImageDecoder
import android.graphics.Outline
import android.net.Uri
import android.os.Build
import android.provider.MediaStore
import android.view.Gravity
import android.view.View
import android.view.ViewOutlineProvider
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.ImageView
import android.widget.LinearLayout
import android.widget.PopupWindow
import androidx.core.content.FileProvider
import org.json.JSONArray
import org.json.JSONObject
import org.quarktech.pad.PadCore
import java.io.ByteArrayOutputStream
import java.io.File
import java.util.concurrent.Executors
import kotlin.math.max
import kotlin.math.min
import kotlin.math.roundToInt

/**
 * 跟 Natasha 說話時附的圖（#1073，同電腦版 picture.rs）：選圖或拍照 → 縮小、轉正、重新編過（拍攝地點不會跟著出去）→
 * 放在輸入列上面等下一句 → 按送出才上傳。對話串裡附過的照 id 拿縮圖。全部在主執行緒叫，慢的自己丟背景。
 */
internal class Pictures(private val act: NookActivity, private val changed: () -> Unit, private val told: (String) -> Unit, private val ready: () -> Unit) {
    companion object {
        const val REQ_PICK = 43
        const val REQ_PHOTO = 44
        /** 這幾個同 nook_core::picture */
        private const val MAX = 3
        private const val SIDE = 2000
        private const val MAX_BYTES = 3_500_000
        const val NEED_WORDS = "跟圖一起打一句話再送"
        const val BOARD_TOO = "一次最多 3 張圖，手寫板也算一張：拿掉一張圖，或這句不帶板子"
        /** 還沒傳好的手寫板在對話串裡的編號：同 nook-jni lesson.rs 的 INK */
        private const val INK = -(1L shl 40)
        private const val TOO_MANY = "一次最多附 3 張圖"
        const val FITTING = "圖還在準備，等一下再送"
        private const val BAD = "這個檔不是能附的圖，請用 PNG 或 JPG"
    }

    /** 要附的一張：full 是送出去的 PNG 或 JPEG */
    class Shot(val full: ByteArray, val thumb: Bitmap)

    /** 跟一句話一起送的；ink：帶著哪一份手寫板（[Boards.freeze]），沒帶是 0，算在圖的最後一張 */
    class Along(val shots: List<Shot> = emptyList(), val ink: Long = 0)

    /** 要跟下一句一起送的；拿掉的從沒離開這支手機 */
    private val shots = ArrayList<Shot>()
    /** 還在縮的那幾批：這時按送出先不送，不然圖沒跟到 */
    var fitting = 0
        private set
    /** 對話串裡附過的圖：圖、「圖已過期」這類的字；剛送出、還沒拿到後端 id 的用負的編號 */
    private val seen = HashMap<Long, Any>()
    private var temp = 0L
    /** 傳好了、換成後端編號的：還在拿的那張回來時放對地方 */
    private val moved = HashMap<Long, Long>()
    /** 登出一次加一：上一個帳號的晚回來就丟掉 */
    @Volatile var epoch = 0; private set
    /** 一次縮一張：三張大照片一起解會吃掉太多記憶體 */
    private val work = Executors.newSingleThreadExecutor()
    private var row: LinearLayout? = null

    val any get() = shots.isNotEmpty()
    /** 再帶一塊手寫板就太多了 */
    val full get() = shots.size >= MAX
    fun take(ink: Long) = Along(shots.toList(), ink).also { shots.clear(); fill() }

    fun reset() { shots.clear(); seen.clear(); moved.clear(); fitting = 0; epoch++; photo.delete(); fill() }
    fun close() { work.shutdown() }

    // ---- 附圖 ----

    /** 拍的那張先放快取，縮好就刪；檔名固定，拍照時 App 被系統收掉再回來也找得到 */
    private val photo get() = File(File(act.cacheDir, "shot").apply { mkdirs() }, "photo.jpg")

    /** 附圖鈕按下去：選圖片、拍照 */
    fun menu(at: View) {
        lateinit var pw: PopupWindow
        fun item(icon: Int, s: String, go: () -> Unit) = act.text(s, 15f, act.col(R.color.fg)).apply {
            gravity = Gravity.CENTER_VERTICAL
            setCompoundDrawablesRelative(act.getDrawable(icon)!!.mutate().apply { setBounds(0, 0, act.dp(20), act.dp(20)); setTint(act.col(R.color.muted)) }, null, null, null)
            compoundDrawablePadding = act.dp(12)
            setPadding(act.dp(16), 0, act.dp(24), 0)
            minHeight = act.dp(48)
            background = act.ripple(ROW_R)
            setOnClickListener { pw.dismiss(); go() }
        }
        val box = LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL
            background = act.round(CARD_R, act.tone("card"))
            addView(item(R.drawable.ic_image, "選圖片", ::pick))
            addView(item(R.drawable.ic_camera, "拍照", ::shoot))
        }
        pw = PopupWindow(box, LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT, true).apply { elevation = act.dp(8).toFloat(); isOutsideTouchable = true }
        // 開在鈕的上面：輸入列在最底下
        box.measure(0, 0)
        pw.showAsDropDown(at, 0, -at.height - box.measuredHeight - act.dp(4))
    }

    private fun open(i: Intent, req: Int, none: String) = try {
        @Suppress("DEPRECATION") act.startActivityForResult(i, req)
    } catch (e: ActivityNotFoundException) { act.toast(none) }

    /** 系統的相片選擇器（不用權限，只拿得到選的那幾張）；Android 12 以前用檔案選擇器 */
    private fun pick() = open(
        if (Build.VERSION.SDK_INT >= 33) Intent(MediaStore.ACTION_PICK_IMAGES).setType("image/*").putExtra(MediaStore.EXTRA_PICK_IMAGES_MAX, MAX)
        else Intent(Intent.ACTION_GET_CONTENT).addCategory(Intent.CATEGORY_OPENABLE).setType("image/*").putExtra(Intent.EXTRA_ALLOW_MULTIPLE, true),
        REQ_PICK, "這支手機沒有可以選圖的地方")

    private fun shoot() = open(
        Intent(MediaStore.ACTION_IMAGE_CAPTURE)
            .putExtra(MediaStore.EXTRA_OUTPUT, FileProvider.getUriForFile(act, act.packageName + ".shot", photo))
            .addFlags(Intent.FLAG_GRANT_WRITE_URI_PERMISSION or Intent.FLAG_GRANT_READ_URI_PERMISSION),
        REQ_PHOTO, "這支手機沒有相機")

    /** 選圖、拍照回來（onActivityResult 轉過來） */
    fun back(req: Int, code: Int, data: Intent?) {
        if (code != Activity.RESULT_OK) { if (req == REQ_PHOTO) photo.delete(); return }
        if (req == REQ_PHOTO) return attach(listOf(ImageDecoder.createSource(photo))) { photo.delete() }
        val clip = data?.clipData
        val uris: List<Uri> = if (clip != null) (0 until clip.itemCount).mapNotNull { clip.getItemAt(it).uri } else listOfNotNull(data?.data)
        // 只收別的 App 給的：file:// 可以指到自己的私人檔
        attach(uris.filter { it.scheme == "content" }.map { ImageDecoder.createSource(act.contentResolver, it) }) {}
    }

    private fun attach(from: List<ImageDecoder.Source>, done: () -> Unit) {
        if (from.isEmpty() || !act.signedIn) return done()
        val e = epoch
        fitting++
        work.execute {
            // 多一張看得出超過就好，不用全縮
            for (s in from.take(MAX + 1)) {
                val got = runCatching { fit(s) }.getOrNull()
                act.ui.post {
                    if (act.isDestroyed || e != epoch) return@post
                    when {
                        got == null -> told(BAD)
                        shots.size >= MAX -> told(TOO_MANY)
                        else -> { shots.add(got); fill() }
                    }
                }
            }
            done()
            act.ui.post { if (!act.isDestroyed && e == epoch && --fitting == 0) ready() }
        }
    }

    /** 轉正（ImageDecoder 照 EXIF 做）、縮到長邊 [SIDE]、重新編過；截圖用 PNG（字才清楚），照片或 PNG 太大用 JPEG */
    private fun fit(src: ImageDecoder.Source): Shot? {
        var png = false
        val b = ImageDecoder.decodeBitmap(src) { d, info, _ ->
            png = info.mimeType == "image/png"
            d.allocator = ImageDecoder.ALLOCATOR_SOFTWARE
            val k = SIDE.toFloat() / max(info.size.width, info.size.height)
            if (k < 1) d.setTargetSize(max(1, (info.size.width * k).roundToInt()), max(1, (info.size.height * k).roundToInt()))
        }
        return Shot(encode(b, png) ?: return null, small(b))
    }

    private fun encode(b: Bitmap, png: Boolean): ByteArray? {
        fun go(b: Bitmap, f: Bitmap.CompressFormat, q: Int) = ByteArrayOutputStream().also { b.compress(f, q, it) }.toByteArray().takeIf { it.isNotEmpty() && it.size <= MAX_BYTES }
        if (png) go(b, Bitmap.CompressFormat.PNG, 100)?.let { return it }
        // JPEG 沒有透明：墊白底
        val flat = if (!b.hasAlpha()) b else Bitmap.createBitmap(b.width, b.height, Bitmap.Config.ARGB_8888).also { Canvas(it).apply { drawColor(Color.WHITE); drawBitmap(b, 0f, 0f, null) } }
        return listOf(88, 70, 50).firstNotNullOfOrNull { go(flat, Bitmap.CompressFormat.JPEG, it) }
    }

    /** 縮圖：最大 [w]×[h] dp，太窄太扁的留 24dp */
    private fun size(b: Bitmap, w: Int, h: Int): LinearLayout.LayoutParams {
        val k = min(act.dp(w).toFloat() / b.width, act.dp(h).toFloat() / b.height)
        return LinearLayout.LayoutParams(max(act.dp(24), (b.width * k).roundToInt()), max(act.dp(24), (b.height * k).roundToInt()))
    }

    private fun small(b: Bitmap): Bitmap {
        val k = act.dp(220).toFloat() / max(b.width, b.height)
        return if (k >= 1) b else Bitmap.createScaledBitmap(b, max(1, (b.width * k).roundToInt()), max(1, (b.height * k).roundToInt()), true)
    }

    private fun image(b: Bitmap, r: Int, say: String) = ImageView(act).apply {
        setImageBitmap(b); scaleType = ImageView.ScaleType.FIT_XY
        contentDescription = say
        clipToOutline = true
        outlineProvider = object : ViewOutlineProvider() { override fun getOutline(v: View, o: Outline) = o.setRoundRect(0, 0, v.width, v.height, act.dp(r).toFloat()) }
    }

    /** 輸入列上面那排待送的縮圖，沒有就收起來；點一下拿掉那張 */
    fun tray(): View {
        val r = LinearLayout(act).apply { gravity = Gravity.BOTTOM; setPadding(0, act.dp(10), 0, act.dp(2)) }
        row = r
        return HorizontalScrollView(act).apply { isHorizontalScrollBarEnabled = false; addView(r) }.also { fill() }
    }

    private fun fill() {
        val r = row ?: return
        r.removeAllViews()
        for (s in shots) r.addView(FrameLayout(act).apply {
            val at = size(s.thumb, 120, 72)
            addView(image(s.thumb, 12, ""), FrameLayout.LayoutParams(at.width, at.height))
            addView(ImageView(act).apply {
                setImageResource(R.drawable.ic_x); setColorFilter(Color.WHITE)
                background = act.round(ROW_R, 0xB0000000.toInt()); val p = act.dp(4); setPadding(p, p, p, p)
            }, FrameLayout.LayoutParams(act.dp(22), act.dp(22), Gravity.TOP or Gravity.END).apply { setMargins(0, act.dp(3), act.dp(3), 0) })
            contentDescription = "附的圖，點一下拿掉"
            minimumWidth = act.dp(48); minimumHeight = act.dp(48)
            setOnClickListener { shots.remove(s); fill() }
        }, LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { marginEnd = act.dp(8) })
        (r.parent as? View)?.visibility = if (shots.isEmpty()) View.GONE else View.VISIBLE
    }

    // ---- 送出、對話串裡的 ----

    /** 剛送出那句先用手上的圖：給暫時的編號 */
    fun hold(of: Along) = JSONArray(of.shots.map { s -> (--temp).also { seen[it] = s.thumb } } + listOf(INK - of.ink).filter { of.ink > 0 })

    /** 上傳（背景叫）：`{"ids":[…]}` 或後端回的 `{"error"}`。`login`：按送出那時的 [epoch]，傳到一半登出了就不傳、那句也不送 */
    fun send(of: Along, login: Int): JSONObject {
        val ids = JSONArray()
        for (up in of.shots.map { s -> { NativeNook.natashaSendPicture(s.full) } } + listOf({ NativeNook.natashaSendInk(of.ink) }).filter { of.ink > 0 }) {
            if (login != epoch) break
            val j = JSONObject(up())
            if (!j.has("id")) return j
            ids.put(j.getLong("id"))
        }
        if (login != epoch) return JSONObject().put("error", "登出了")
        return JSONObject().put("ids", ids)
    }

    /** 送到了：手上就有圖，暫時的編號換成後端的，不用再拿 */
    fun sent(line: JSONObject, ids: JSONArray) {
        val was = line.optJSONArray("pictures") ?: return
        for (i in 0 until min(was.length(), ids.length())) sent(was.getLong(i), ids.getLong(i))
        line.put("pictures", ids)
    }

    fun sent(was: Long, id: Long) { moved[was] = id; seen.remove(was)?.let { seen[id] = it } }

    /** 那句附的圖，排在那句上面；還沒拿的去拿。沒附回 null */
    fun views(ids: JSONArray?): View? {
        if (ids == null || ids.length() == 0) return null
        return HorizontalScrollView(act).apply {
            isHorizontalScrollBarEnabled = false
            addView(LinearLayout(act).apply {
                gravity = Gravity.BOTTOM
                for (i in 0 until ids.length()) {
                    val got = seen[ids.getLong(i)] ?: "載入中…".also { load(ids.getLong(i)) }
                    val at = if (got is Bitmap) size(got, 200, 150) else LinearLayout.LayoutParams(act.dp(120), act.dp(80))
                    if (i > 0) at.marginStart = act.dp(6)
                    addView(if (got is Bitmap) image(got, 14, "附的圖") else act.text(got as String, 12f, act.col(R.color.muted)).apply { gravity = Gravity.CENTER; background = act.round(CARD_R, act.tone("card")) }, at)
                }
            })
            layoutParams = LinearLayout.LayoutParams(LinearLayout.LayoutParams.WRAP_CONTENT, LinearLayout.LayoutParams.WRAP_CONTENT).apply { gravity = Gravity.END; topMargin = act.dp(4) }
        }
    }

    /** 對話串重新拿過：上次沒拿到的再拿一次 */
    fun again() { seen.values.removeAll { it == MISSED } }

    private fun load(id: Long) {
        seen[id] = "載入中…"
        val e = epoch
        act.pics.execute {
            val b = if (id < INK) PadCore.picture(INK - id) else NativeNook.natashaPicture(id)
            val got: Any = when {
                b == null -> MISSED
                b.isEmpty() -> "圖已過期"
                else -> act.shrink(b)?.let(::small) ?: MISSED
            }
            act.ui.post { if (!act.isDestroyed && e == epoch) { seen[moved[id] ?: id] = got; changed() } }
        }
    }
}

private const val MISSED = "圖拿不到"
