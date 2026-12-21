package org.quarktech.qt;

/** common-chart 排版要量字（Android 用 Paint）。在呼叫 NativeChart 的同一個執行緒被呼叫。 */
public interface TextMeasurer {
    /**
     * @param sizePx 字的大小（CSS 像素＝dp，不是螢幕像素）
     * @param weight 400、600 或 700
     * @param mono   等寬字（價格軸膠囊，網站用 JetBrains Mono）
     * @return {寬, ascent, descent}，CSS 像素；ascent／descent 是 textBaseline=middle 時字形的上下緣
     *         （canvas 的 actualBoundingBoxAscent／Descent），從 em 中線算
     */
    float[] measure(String text, float sizePx, int weight, boolean mono);
}
