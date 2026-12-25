package org.quarktech.nook

import android.content.Intent
import android.net.Uri
import android.view.Gravity
import android.view.View
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.widget.LinearLayout
import java.util.concurrent.Executors
import org.json.JSONObject

/**
 * 連結（#679，同桌面 links.rs）：home 的 agent 要連帳號時，上方一條「有一筆連結待你核准」（新機器是「有一台新機器要登記」）＋「去核准」開網站的核准頁
 * （Passkey 在網站上按，這裡沒有同意鈕）；設定頁列連著的機器、看紀錄、中止，「允許新機器登記」也開網站那頁。字和網址檢查在 nook-jni／nook-core，這裡只畫
 */
internal class Links(private val act: NookActivity) {
    private val net = Executors.newSingleThreadExecutor { Thread(it, "nook-links") }
    /** 提示條那筆 {"text","url","go","help"}；null 是沒有 */
    private var pending: JSONObject? = null
    /** 設定頁那組（NativeNook.links 回的）；null 是還沒讀 */
    private var list: JSONObject? = null
    /** 展開的那台機器：平常一台一列，點了才列它的連結 */
    private var host: String? = null
    /** 展開紀錄的那筆、它的紀錄（null 是讀取中） */
    private var open: String? = null
    private var log: List<String>? = null
    /** 第幾次讀紀錄：晚回來的丟掉 */
    private var logs = 0
    /** 登出一次加一：上一個帳號送出去的晚回來就丟掉 */
    private var epoch = 0
    private val poll = Runnable { check() }

    private fun col(id: Int) = act.col(id)
    private fun dp(n: Int) = act.dp(n)

    /** 開 App、回前景、核准頁回來時讀一次；有待核准就 30 秒後再讀，續期提醒和沒有都不再讀。拿不到當沒有（不報錯） */
    fun check() {
        act.ui.removeCallbacks(poll)
        if (!act.signedIn) return
        val e = epoch
        net.execute {
            val j = JSONObject(NativeNook.linkPending())
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                val now = j.takeIf { it.has("url") }
                val changed = now?.toString() != pending?.toString()
                pending = now
                if (now?.optBoolean("poll") == true) act.ui.postDelayed(poll, 30_000)
                if (changed) act.render()
            }
        }
    }

    /** 不在前景：不輪詢 */
    fun pause() = act.ui.removeCallbacks(poll)

    fun reset() {
        epoch++; pending = null; list = null; host = null; open = null; log = null
        act.ui.removeCallbacks(poll)
    }

    /** 畫面最上面那條；沒有待核准是 null */
    fun banner(): View? {
        val p = pending ?: return null
        return LinearLayout(act).apply {
            gravity = Gravity.CENTER_VERTICAL
            setBackgroundColor(act.tone("accent") and 0x22FFFFFF)
            setPadding(dp(16), dp(4), dp(8), dp(4))
            addView(act.text(p.getString("text"), 14f, col(R.color.fg)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
            addView(act.button(p.getString("go"), true) { go(p.getString("url")) }.apply { contentDescription = p.optString("help") })
        }
    }

    /** 網址 nook-core 核過是本站；開系統瀏覽器（同登入），回來 onStart 會再讀一次 */
    private fun go(url: String) {
        try { act.startActivity(Intent(Intent.ACTION_VIEW, Uri.parse(url))) } catch (e: Exception) { act.toast("開不了瀏覽器") }
    }

    /** 打開設定頁時讀連著的 */
    fun load() = send { NativeNook.links() }

    private fun send(what: () -> String) {
        if (!act.signedIn) return
        val e = epoch
        net.execute {
            val j = JSONObject(what())
            act.ui.post {
                if (e != epoch || act.isDestroyed) return@post
                list = j
                if (act.tab == 5) act.render()
            }
        }
    }

    private fun showLog(id: String) {
        if (open == id) { open = null; return act.render() }
        loadLog(id)
    }

    /** 每次自己一條：上一次卡著，再試一次照樣送出去 */
    private fun loadLog(id: String) {
        open = id; log = null; act.wait("linkLog"); act.render()
        val (e, n) = epoch to ++logs
        act.load.execute {
            val j = JSONObject(NativeNook.linkLog(id))
            act.ui.post {
                if (e != epoch || n != logs || open != id || act.isDestroyed) return@post
                log = j.optJSONArray("lines")?.let { a -> (0 until a.length()).map(a::getString) } ?: emptyList()
                if (act.tab == 5) act.render()
            }
        }
    }

    /** 展開後的一條：能做什麼、時間、看紀錄、中止 */
    private fun one(r: JSONObject, j: JSONObject): View {
        val id = r.getString("id")
        return LinearLayout(act).apply {
            orientation = LinearLayout.VERTICAL; setPadding(dp(32), dp(10), dp(12), dp(10))
            val sc = r.getJSONArray("scopes")
            for (k in 0 until sc.length()) sc.getJSONObject(k).let { s ->
                addView(act.text(s.getString("text"), 13f, col(if (s.optBoolean("danger")) R.color.warn else R.color.fg)))
            }
            addView(act.text(r.getString("times"), 13f, col(R.color.muted)))
            if (!r.isNull("note")) addView(act.text(r.getString("note"), 13f, col(R.color.warn)))
            if (open == id) log?.forEach { addView(act.text(it, 13f, col(R.color.muted))) }
                ?: addView(act.say("linkLog", j.getString("loading")) { loadLog(id) })
            addView(LinearLayout(act).apply {
                gravity = Gravity.END
                addView(act.button(j.getString(if (open == id) "hide" else "log"), false) { showLog(id) })
                // 中止在網站的連結頁按（Nook 金鑰只讀）
                if (!j.isNull("page")) addView(act.button(r.getString("revoke"), false) { go(j.getString("page")) }
                    .apply { setTextColor(col(R.color.warn)); contentDescription = r.optString("revokeHelp") })
            }, LinearLayout.LayoutParams(MATCH_PARENT, WRAP_CONTENT))
        }
    }

    /** 設定頁「連結」那組：組名和每一列（最後是「允許新機器登記」）；後端沒有這支是 null，整組不畫 */
    fun rows(): Pair<String, List<View>>? {
        val j = list ?: return null
        val hosts = j.optJSONArray("hosts") ?: return null
        val views = (0 until hosts.length()).flatMap { i ->
            val h = hosts.getJSONObject(i); val name = h.getString("name"); val on = host == name
            val rows = h.getJSONArray("rows")
            val flip = { host = if (on) null else name; open = null; act.render() }
            val head = LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(10), dp(12), dp(10))
                addView(LinearLayout(act).apply {
                    orientation = LinearLayout.VERTICAL
                    addView(act.text(name, 16f, col(R.color.fg)))
                    addView(act.text(h.getString("summary"), 13f, col(R.color.muted)))
                }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(12) })
                addView(act.button(if (on) "收起" else "看連結", false) { flip() }.apply { contentDescription = if (on) "收起 $name 的連結" else "看 $name 的連結" })
                setOnClickListener { flip() }
            }
            listOf(head) + if (on) (0 until rows.length()).map { one(rows.getJSONObject(it), j) } else emptyList()
        }
        val err = j.optString("error").takeIf { !j.isNull("error") && it.isNotEmpty() }
        // 允許新機器登記：開網站那頁（網址 nook-core 組好、核過是本站），Passkey 在那頁按
        val enroll = j.optJSONObject("enroll")?.let { e ->
            LinearLayout(act).apply {
                gravity = Gravity.CENTER_VERTICAL; setPadding(dp(16), dp(10), dp(12), dp(10))
                addView(act.text(e.getString("help"), 13f, col(R.color.muted)), LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f).apply { marginEnd = dp(12) })
                addView(act.button(e.getString("label"), false) { go(e.getString("url")) })
            }
        }
        val all = views + listOfNotNull(enroll, err?.let { act.text(it, 13f, col(R.color.warn)).apply { setPadding(dp(16), dp(10), dp(16), dp(10)) } })
        return j.getString("group") to all
    }

    fun destroy() = net.shutdownNow()
}
