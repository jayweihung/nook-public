package org.quarktech.nook

import android.view.View
import android.view.ViewGroup
import android.webkit.WebResourceRequest
import android.webkit.WebResourceResponse
import android.webkit.WebView
import android.webkit.WebViewClient
import org.json.JSONObject
import java.io.ByteArrayInputStream

/**
 * 整頁都是字和數學式的那幾頁（#1452）：範例的「從原理推」「實際接」、晶片課的「從原理推」。
 * 跟 Wiki 頁同一種排法（樣式、CSP、不開 JS）。排好的留著，換分頁回來還在讀到的地方。
 */
class LeafPage(private val act: NookActivity) {
    private var web: WebView? = null
    /** 排的是哪一頁、什麼外觀 */
    private var of = ""

    fun drop() { web?.let(act::drop); web = null; of = "" }

    /** [load] 在背景跑，回 {"html","csp"}，沒有是 null → [gone]；網頁程序死了 → [again] 重畫 */
    fun view(id: String, load: () -> String, gone: () -> Unit, again: () -> Unit): View {
        val key = "$id\n${act.wikiDoc("", "")}"
        web?.takeIf { of == key }?.let { (it.parent as? ViewGroup)?.removeView(it); return it }
        drop(); of = key
        val w = WebView(act).apply {
            settings.javaScriptEnabled = false; settings.allowFileAccess = false; settings.allowContentAccess = false
            with(act) { scaleText() }
            setBackgroundColor(act.col(R.color.bg))
        }.also { web = it }
        act.load.execute {
            val j = load().takeIf { it != "null" }?.let(::JSONObject)
            act.ui.post {
                if (web !== w) return@post
                if (j == null) return@post gone()
                val page = act.wikiDoc(j.optString("html"), "").toByteArray()
                w.webViewClient = object : WebViewClient() {
                    override fun shouldInterceptRequest(v: WebView, r: WebResourceRequest) =
                        if (r.isForMainFrame && r.url.toString() == URL) WebResourceResponse("text/html", "utf-8", 200, "OK",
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
                        if (web === v) drop() else act.drop(v)
                        again(); return true
                    }
                }
                w.loadUrl(URL)
            }
        }
        return w
    }

    private companion object { const val URL = "https://appassets.androidplatform.net/leaf" }
}
