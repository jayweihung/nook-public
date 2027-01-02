package org.quarktech.nook

import android.content.Context
import android.graphics.Rect
import android.view.FocusFinder
import android.view.KeyEvent
import android.view.View
import android.view.ViewGroup
import android.widget.ListView
import android.widget.TextView

/**
 * 一列有好幾個能按的清單，接鍵盤時用。系統的 ListView 以「一列」為單位：Tab 當成往下一列，同一列右邊的跳過、走到底又繞回來，
 * 從外面進來會跳過頁首，內容更新時焦點回到第一個。這裡以「能按的」為單位：Tab 照看到的順序，方向鍵找那個方向最近的，
 * 到邊先捲，整份走完才離開清單。清單本身不拿焦點；靠點整列（onItemClick）的清單不要用這個。
 */
internal class RowList(context: Context) : ListView(context) {
    init { itemsCanFocus = true; isFocusable = false }

    override fun onKeyDown(keyCode: Int, event: KeyEvent): Boolean {
        val dir = when {
            keyCode == KeyEvent.KEYCODE_TAB && event.hasNoModifiers() -> FOCUS_FORWARD
            keyCode == KeyEvent.KEYCODE_TAB && event.hasModifiers(KeyEvent.META_SHIFT_ON) -> FOCUS_BACKWARD
            !event.hasNoModifiers() -> return super.onKeyDown(keyCode, event)
            keyCode == KeyEvent.KEYCODE_DPAD_DOWN -> FOCUS_DOWN
            keyCode == KeyEvent.KEYCODE_DPAD_UP -> FOCUS_UP
            keyCode == KeyEvent.KEYCODE_DPAD_LEFT -> FOCUS_LEFT
            keyCode == KeyEvent.KEYCODE_DPAD_RIGHT -> FOCUS_RIGHT
            else -> return super.onKeyDown(keyCode, event)
        }
        val now = findFocus()?.takeIf { it !== this } ?: return false
        val step = when (dir) { FOCUS_FORWARD, FOCUS_DOWN -> 1; FOCUS_BACKWARD, FOCUS_UP -> -1; else -> 0 }
        var next = beside(now, dir)
        // 半頁半頁捲，現在這個還留在畫面上，焦點才不會掉
        while (next == null && step != 0 && childCount > 0 && canScrollList(step)) {
            val first = firstVisiblePosition
            val top = getChildAt(0).top
            scrollListBy(step * maxOf(1, minOf(height, now.height) / 2))
            if (!now.isAttachedToWindow || (first == firstVisiblePosition && top == getChildAt(0)?.top)) break
            next = beside(now, dir)
        }
        if (next == null || !next.requestFocus(dir)) return false
        next.requestRectangleOnScreen(Rect(0, 0, next.width, next.height), true)
        return true
    }

    private fun beside(now: View, dir: Int): View? {
        if (dir != FOCUS_FORWARD && dir != FOCUS_BACKWARD) return FocusFinder.getInstance().findNextFocus(this, now, dir)
        val all = getFocusables(FOCUS_FORWARD)
        val at = all.indexOf(now)
        return if (at < 0) null else all.getOrNull(at + if (dir == FOCUS_FORWARD) 1 else -1)
    }

    /** 整頁重畫會把清單拿下來再放回去，焦點在那時就沒了：先記在第幾列第幾個，畫完、排好再叫回傳的那個放回去 */
    fun spot(): (() -> Unit)? {
        val now = findFocus()?.takeIf { it !== this } ?: return null
        val row = getPositionForView(now)
        val nth = if (row < 0) -1 else getChildAt(row - firstVisiblePosition)?.getFocusables(FOCUS_FORWARD)?.indexOf(now) ?: -1
        val name = named(now)
        return if (nth < 0) null else { { back(row, nth, name) } }
    }

    /** 那一列可能多了或少了幾個：先認名字，名字也變了（整理中 3／8）才照順序 */
    private fun back(row: Int, nth: Int, name: String) {
        val all = (getChildAt(row - firstVisiblePosition) as? ViewGroup)?.getFocusables(FOCUS_FORWARD)?.takeIf { it.isNotEmpty() } ?: return
        (all.getOrNull(nth)?.takeIf { named(it) == name } ?: all.firstOrNull { name.isNotEmpty() && named(it) == name } ?: all.getOrNull(nth) ?: all.last()).requestFocus()
    }

    private fun named(v: View) = (v.contentDescription ?: (v as? TextView)?.text ?: "").toString()

    /** 內容更新會重做每一列：焦點放回同一列的同一個 */
    override fun layoutChildren() {
        val now = findFocus()?.takeIf { it !== this }
        val row = now?.let { getPositionForView(it) } ?: INVALID_POSITION
        val nth = if (row < 0) -1 else getChildAt(row - firstVisiblePosition)?.getFocusables(FOCUS_FORWARD)?.indexOf(now) ?: -1
        super.layoutChildren()
        if (nth < 0 || findFocus() === now && now?.let { getPositionForView(it) } == row) return
        val all = (getChildAt(row - firstVisiblePosition) as? ViewGroup)?.getFocusables(FOCUS_FORWARD) ?: return
        (all.getOrNull(nth) ?: all.lastOrNull())?.requestFocus()
    }
}
