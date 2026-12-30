package org.quarktech.nook

import android.graphics.Typeface
import android.text.Editable
import android.text.InputType
import android.text.SpannableStringBuilder
import android.text.Spanned
import android.text.TextWatcher
import android.text.style.BackgroundColorSpan
import android.text.style.ForegroundColorSpan
import android.text.style.StyleSpan
import android.view.Gravity
import android.view.ViewGroup.LayoutParams.MATCH_PARENT
import android.view.ViewGroup.LayoutParams.WRAP_CONTENT
import android.view.inputmethod.EditorInfo
import android.view.inputmethod.InputMethodManager
import android.widget.EditText
import android.widget.FrameLayout
import android.widget.HorizontalScrollView
import android.widget.LinearLayout
import org.json.JSONArray

/** 寫 Verilog 的框（練習題、我的晶片）：行號＋等寬字，不自動校正、不自動大寫、不換行（行號才對得上） */
internal class CodeBox(private val act: NookActivity, code: String, typed: (String) -> Unit) {
    /** 行號那欄現在寫到第幾行 */
    var lines = 0
        private set

    private val nums = act.text("", 13f, act.col(R.color.muted)).apply {
        typeface = Typeface.MONOSPACE; gravity = Gravity.END; setPadding(act.dp(8), act.dp(10), act.dp(6), act.dp(10))
        // 行高寫死：有中文註解的那行不會比較高，行號才對得上
        // （光寫 lineHeight 不夠：中文換字型的那行系統會自己加高，要關掉）
        lineHeight = act.dp(21); isFallbackLineSpacing = false
    }

    val edit = EditText(act).apply {
        typeface = Typeface.MONOSPACE; textSize = 13f; setTextColor(act.col(R.color.fg)); lineHeight = act.dp(21); isFallbackLineSpacing = false
        inputType = InputType.TYPE_CLASS_TEXT or InputType.TYPE_TEXT_FLAG_MULTI_LINE or InputType.TYPE_TEXT_FLAG_NO_SUGGESTIONS
        imeOptions = EditorInfo.IME_FLAG_NO_EXTRACT_UI or EditorInfo.IME_FLAG_NO_PERSONALIZED_LEARNING
        // 不折行、外面包左右捲（下面）：EditText 自己左右捲只跟著游標，手指拖不動，長行後半看不到
        setHorizontallyScrolling(false)
        gravity = Gravity.TOP or Gravity.START; minLines = 12
        background = null; setPadding(act.dp(4), act.dp(10), act.dp(10), act.dp(10))
        contentDescription = "Verilog 程式"
        setText(code)
        addTextChangedListener(object : TextWatcher {
            override fun beforeTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun onTextChanged(s: CharSequence?, a: Int, b: Int, c: Int) {}
            override fun afterTextChanged(e: Editable?) = typed(e?.toString() ?: "")
        })
    }

    val view = LinearLayout(act).apply {
        background = act.round(8, act.tone("panel")).apply { setStroke(act.dp(1), act.col(R.color.line)) }
        addView(nums, LinearLayout.LayoutParams(WRAP_CONTENT, MATCH_PARENT))
        addView(HorizontalScrollView(act).apply {
            isFillViewport = true; isHorizontalScrollBarEnabled = false
            addView(edit, FrameLayout.LayoutParams(WRAP_CONTENT, WRAP_CONTENT))
        }, LinearLayout.LayoutParams(0, WRAP_CONTENT, 1f))
    }

    /** 行號（編不過的那幾行標紅）、框裡那幾行墊紅 */
    fun numbers(marks: JSONArray?) {
        val e = edit.text
        val bad = (0 until (marks?.length() ?: 0)).map { marks!!.optInt(it) }.toSet()
        val n = e.count { it == '\n' } + 1
        val warn = act.col(R.color.warn)
        nums.text = SpannableStringBuilder().apply {
            for (i in 1..n) {
                val at = length
                append(i.toString()); if (i < n) append('\n')
                if (i in bad) { setSpan(ForegroundColorSpan(warn), at, at + i.toString().length, 0); setSpan(StyleSpan(Typeface.BOLD), at, at + i.toString().length, 0) }
            }
        }
        lines = n
        e.getSpans(0, e.length, BackgroundColorSpan::class.java).forEach(e::removeSpan)
        if (bad.isEmpty()) return
        var (line, start) = 1 to 0
        for (i in 0..e.length) {
            if (i == e.length || e[i] == '\n') {
                if (line in bad) e.setSpan(BackgroundColorSpan((warn and 0xFFFFFF) or 0x38000000), start, i, Spanned.SPAN_EXCLUSIVE_EXCLUSIVE)
                line++; start = i + 1
            }
        }
    }

    fun hideKeys() { act.getSystemService(InputMethodManager::class.java).hideSoftInputFromWindow(edit.windowToken, 0) }
}
