package org.quarktech.nook

import android.annotation.SuppressLint
import android.content.Context
import android.content.res.AssetManager
import android.graphics.Rect
import android.util.Log
import android.view.ActionMode
import android.view.Menu
import android.view.MenuItem
import android.view.View
import android.webkit.RenderProcessGoneDetail
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebSettings
import android.webkit.WebView
import android.webkit.WebViewClient
import androidx.webkit.WebViewAssetLoader
import androidx.webkit.WebViewCompat
import androidx.webkit.WebViewFeature
import org.json.JSONObject
import java.io.ByteArrayInputStream
import java.io.File
import java.io.FileInputStream
import java.io.FilterInputStream

/**
 * 閱讀器的 WebView（設計 1215-0040）：跑跟桌面版同一份 web/reader.html，放在 Google 保留給 App 的
 * https://appassets.androidplatform.net/ 底下，全部由 App 自己回、不往外連：
 * - `/`：WebViewAssetLoader，只回 nook-jni 的 ASSETS 表裡的檔（帶 CSP），其他 404
 * - `/book/<id>`：nook-jni 說快取裡有的那本才回（支援 Range，pdf.js 分段拿），其他 404
 * - 其他網域、http：一律 404
 * bridge 用 addWebMessageListener 注入 `window.ipc`（跟 wry 同名，reader.js 不用改），只准 appassets 來源；
 * 收到時再確認是主框架、閱讀器頁面。頂層導覽一律攔下，子框架只准 epub.js 的 srcdoc。不開檔案、content 存取。
 */
object Reader {
    const val HOST = "appassets.androidplatform.net"
    const val ORIGIN = "https://$HOST"
    private const val TAG = "nook"

    /** [onGone]：網頁程序死了（記憶體不夠、書太大），這個 WebView 不能再用。沒接的話整個 App 跟著閃退。
     * [look] 是頁面載好後換成 App 主題顏色的那句（nook-core 組的）；[onMessage] 在 UI 執行緒叫，收到的是閱讀器主頁送的訊息本文（白名單檢查在 Rust 的 NativeNook.message） */
    @SuppressLint("SetJavaScriptEnabled")
    fun create(ctx: Context, look: String, onGone: (WebView) -> Unit, onMessage: (String) -> Unit): WebView {
        val assets = ctx.assets
        val loader = WebViewAssetLoader.Builder()
            .addPathHandler("/", WebViewAssetLoader.PathHandler { path -> asset(assets, path) })
            .build()
        return Page(ctx).apply {
            settings.apply {
                javaScriptEnabled = true
                allowFileAccess = false
                allowContentAccess = false
                setSupportMultipleWindows(false)
                javaScriptCanOpenWindowsAutomatically = false
                mixedContentMode = WebSettings.MIXED_CONTENT_NEVER_ALLOW
                setGeolocationEnabled(false)
            }
            webViewClient = object : WebViewClient() {
                // App 自己用 loadUrl 開閱讀器，不會經過這裡；頁面或書要導去哪都擋
                override fun shouldOverrideUrlLoading(v: WebView, r: WebResourceRequest): Boolean {
                    if (!r.isForMainFrame && r.url.toString() == "about:srcdoc") return false
                    Log.w(TAG, "擋下導覽 ${r.url.toString().take(200)}")
                    return true
                }

                override fun onRenderProcessGone(v: WebView, d: RenderProcessGoneDetail): Boolean { onGone(v); return true }

                override fun onPageFinished(v: WebView, url: String) {
                    if (url.startsWith("$ORIGIN/reader.html")) v.evaluateJavascript(look, null)
                }

                override fun shouldInterceptRequest(v: WebView, r: WebResourceRequest): WebResourceResponse {
                    val u = r.url
                    if (u.scheme != "https" || u.host != HOST) return empty(404)
                    val path = u.path ?: ""
                    if (path.startsWith("/book/")) {
                        val range = r.requestHeaders.entries.firstOrNull { it.key.equals("range", true) }?.value
                        return book(path.removePrefix("/book/"), range)
                    }
                    return loader.shouldInterceptRequest(u) ?: empty(404)
                }
            }
            if (WebViewFeature.isFeatureSupported(WebViewFeature.WEB_MESSAGE_LISTENER)) {
                WebViewCompat.addWebMessageListener(this, "ipc", setOf(ORIGIN)) { view, msg, origin, main, _ ->
                    val body = msg.data
                    if (main && origin.toString() == ORIGIN && view.url?.startsWith("$ORIGIN/reader.html") == true && body != null) onMessage(body)
                    else Log.w(TAG, "丟掉不是閱讀器主頁送的訊息")
                }
            } else Log.w(TAG, "這台的 WebView 沒有 addWebMessageListener：進度、劃線存不回去")
        }
    }

    /** 選字只留頁面自己那排（顏色、筆記、講解、複製）：系統那排清空，選取和兩端的把手照舊。寫筆記的框照樣要能貼上 */
    private class Page(ctx: Context) : WebView(ctx) {
        override fun startActionMode(cb: ActionMode.Callback, type: Int): ActionMode? {
            if (hitTestResult.type == HitTestResult.EDIT_TEXT_TYPE) return super.startActionMode(cb, type)
            return super.startActionMode(object : ActionMode.Callback2() {
                override fun onCreateActionMode(m: ActionMode, menu: Menu) = cb.onCreateActionMode(m, menu).also { menu.clear() }
                override fun onPrepareActionMode(m: ActionMode, menu: Menu) = cb.onPrepareActionMode(m, menu).also { menu.clear() }
                override fun onActionItemClicked(m: ActionMode, i: MenuItem) = cb.onActionItemClicked(m, i)
                override fun onDestroyActionMode(m: ActionMode) = cb.onDestroyActionMode(m)
                override fun onGetContentRect(m: ActionMode, v: View, r: Rect) {
                    if (cb is ActionMode.Callback2) cb.onGetContentRect(m, v, r) else super.onGetContentRect(m, v, r)
                }
            }, type)
        }
    }

    private fun empty(status: Int, head: Map<String, String> = emptyMap()) = WebResourceResponse(
        "text/plain", "utf-8", status, if (status == 416) "Range Not Satisfiable" else "Not Found",
        head + ("X-Content-Type-Options" to "nosniff"), ByteArrayInputStream(ByteArray(0)),
    )

    private fun asset(assets: AssetManager, path: String): WebResourceResponse {
        val j = NativeNook.asset(path)?.let(::JSONObject) ?: return empty(404)
        val head = mapOf("Content-Security-Policy" to j.getString("csp"), "X-Content-Type-Options" to "nosniff")
        return WebResourceResponse(j.getString("mime"), "utf-8", 200, "OK", head, assets.open(j.getString("file")))
    }

    /** WebView 的 IO 執行緒叫；規則（id、快取對照表、Range）都在 Rust */
    private fun book(rest: String, range: String?): WebResourceResponse {
        val j = JSONObject(NativeNook.book(rest, range))
        val status = j.getInt("status")
        val head = mutableMapOf("Content-Security-Policy" to j.getString("csp"), "Accept-Ranges" to "bytes", "X-Content-Type-Options" to "nosniff")
        j.optString("range").takeIf { it.isNotEmpty() }?.let { head["Content-Range"] = it }
        if (status != 200 && status != 206) return empty(status, head)
        val data = Slice(File(j.getString("file")), j.getLong("start"), j.getLong("count"))
        return WebResourceResponse(j.getString("mime"), null, status, if (status == 206) "Partial Content" else "OK", head, data)
    }

    /**
     * 檔案從 start 開始的 count 個 byte。WebView 收到攔下來的回應時會照請求的 Range 先拿 available() 核長度、
     * 再自己 skip(start)（模擬器實測：不處理的話 start > 0 的分段全都 Failed to fetch），所以前 start 個 byte
     * 算進 available、skip 只記帳不動；不 skip 的 WebView 也照樣從 start 讀
     */
    private class Slice(f: File, start: Long, private var left: Long) :
        FilterInputStream(FileInputStream(f).also { it.channel.position(start) }) {
        private var virt = start
        override fun read(): Int = if (left <= 0) -1 else super.read().also { if (it >= 0) left-- }
        override fun read(b: ByteArray, off: Int, len: Int): Int {
            if (left <= 0) return -1
            val n = super.read(b, off, minOf(len.toLong(), left).toInt())
            if (n > 0) left -= n
            return n
        }
        override fun skip(n: Long): Long {
            val v = minOf(n, virt)
            virt -= v
            return v + super.skip(minOf(n - v, left)).also { left -= it }
        }
        // WebView 拿 available() 當整個長度核 Range（模擬器實測），所以算上還沒記帳跳過的前段
        override fun available(): Int = (virt + minOf(super.available().toLong(), left)).coerceAtMost(Int.MAX_VALUE.toLong()).toInt()
    }
}
