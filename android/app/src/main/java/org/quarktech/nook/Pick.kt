package org.quarktech.nook

import android.app.AlertDialog
import android.content.ClipData
import android.content.ClipboardManager
import android.os.Build
import android.view.HapticFeedbackConstants
import android.view.View
import android.view.ViewGroup
import android.widget.AdapterView
import android.widget.EditText
import android.widget.LinearLayout
import android.widget.PopupMenu
import android.widget.TextView

/**
 * 每個地方的字都能複製（任務 1492）。[NookActivity.text] 建的字接到畫面上時自己來登記，新的頁面不用另外寫：
 * - 一般的字：長按選字，系統的選單有「複製」
 * - 點了會動的一整列：點照舊；長按出「複製」，複製整列的字
 * - 按鈕（有底的那種）：不變，慢慢按也還是按
 */
internal class Pick(private val act: NookActivity) : View.OnAttachStateChangeListener {
    /** 正在選字：這時整頁重畫會把選到的收掉，等選完再畫 */
    var on = false

    // 接上去的當下，同一列後面才設的點擊還沒設好
    override fun onViewAttachedToWindow(v: View) { v.post { if (v.isAttachedToWindow) ready(v as TextView) } }
    override fun onViewDetachedFromWindow(v: View) {}

    private fun ready(v: TextView) {
        if (v.isTextSelectable || v.isLongClickable) return
        if (v.hasOnClickListeners()) { if (v.background == null) menu(v); return }
        var p = v.parent
        while (p is View) {
            val up: View = p
            if (up is AdapterView<*> && up.onItemClickListener != null) {
                if (up.onItemLongClickListener == null) up.setOnItemLongClickListener { _, row, _, _ -> ask(row, words(row)) }
                return
            }
            if (up.hasOnClickListeners()) { if (!up.isLongClickable) menu(up); return }
            p = up.parent
        }
        val links = v.movementMethod
        v.setTextIsSelectable(true)
        if (links != null) v.movementMethod = links // 連結照舊點得開
    }

    private fun menu(v: View) = v.setOnLongClickListener { ask(v, words(v)) }

    /** 「複製」；more 是這一列長按本來就會做的事，排在一起 */
    fun ask(at: View, s: String, more: Pair<String, () -> Unit>? = null): Boolean {
        if (s.isBlank() && more == null) return false
        at.performHapticFeedback(HapticFeedbackConstants.LONG_PRESS)
        PopupMenu(act, at).apply {
            if (s.isNotBlank()) menu.add("複製").setOnMenuItemClickListener { copy(s); true }
            more?.let { (name, go) -> menu.add(name).setOnMenuItemClickListener { go(); true } }
        }.show()
        return true
    }

    fun copy(s: String) {
        act.getSystemService(ClipboardManager::class.java).setPrimaryClip(ClipData.newPlainText("Nook", s))
        if (Build.VERSION.SDK_INT < 33) act.toast("已複製") // 13 起系統自己會說
    }

    /** 一列看得到的字，照排法接：橫的用空白、直的換行；裡面另外的按鈕、輸入框不算 */
    private fun words(v: View): String = when {
        v is EditText -> ""
        v is TextView -> v.text.toString().trim()
        v is ViewGroup -> (0 until v.childCount).map(v::getChildAt)
            .filter { it.visibility == View.VISIBLE && !it.hasOnClickListeners() }
            .map(::words).filter { it.isNotEmpty() }
            .joinToString(if (v is LinearLayout && v.orientation == LinearLayout.HORIZONTAL) " " else "\n")
        else -> ""
    }
}

/** 開對話框，裡面說明的字也能長按選（那一段是系統建的，不會自己來登記） */
internal fun AlertDialog.Builder.open(): AlertDialog =
    show().also { it.findViewById<TextView>(android.R.id.message)?.setTextIsSelectable(true) }
