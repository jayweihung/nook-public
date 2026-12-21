package org.quarktech.qt;

import java.nio.ByteBuffer;
import java.nio.ByteOrder;
import java.nio.charset.StandardCharsets;

/** 讀 NativeChart.render／renderCursor 的 byte[]（格式見 common-chart 的 src/render/wire.rs；靜態圖用 wire::figure），照順序呼叫 Painter。 */
public final class FrameReader {
    /** Android 那邊用 Canvas＋Path 實作。顏色是 ARGB；座標是螢幕像素，各層從該層左上角起算。 */
    public interface Painter {
        /** 下一個 pane（主圖 0、副圖 1…）的上緣，CSS 像素；之後的 layout、layer 都在這個 pane 裡 */
        default void paneTop(float top) {}
        void layout(float paneW, float paneH, float priceAxisW, float timeAxisH, float leftAxisW);
        /** 0 pane 1 price_axis 2 time_axis 3 pane_top 4 price_axis_top 5 time_axis_top 6 left_axis 7 left_axis_top 8 overlay */
        void layer(int id);
        void rect(float x, float y, float w, float h, int argb);
        void clear(float x, float y, float w, float h);
        /** 之後的 path 指令到 stroke／fill 為止是同一條 */
        void beginPath();
        void moveTo(float x, float y);
        void lineTo(float x, float y);
        void roundRect(float x, float y, float w, float h, float[] radii);
        void arcTo(float x1, float y1, float x2, float y2, float r);
        void arc(float x, float y, float r, float start, float end, boolean ccw);
        void ellipse(float cx, float cy, float rx, float ry, float rot, float start, float end, boolean ccw);
        void closePath();
        /** cap 0 butt 1 round 2 square；dash 空的是實線 */
        void stroke(int argb, float width, float[] dash, int cap);
        void fill(int argb);
        /** 垂直漸層 top→bottom，positions 是 0～1（可能有兩個同位置，基線那裡硬切換） */
        void fillGradient(float top, float bottom, float[] positions, int[] colors);
        void strokeGradient(float top, float bottom, float[] positions, int[] colors, float width, float[] dash, int cap);
        /** sizePx 已是螢幕像素；rotDeg 順時針度數、繞 (x, y) 轉（0 不轉）；align 0 start 1 left 2 right 3 center；baseline 0 alphabetic 1 middle 2 bottom */
        void text(String s, float x, float y, float sizePx, int weight, boolean mono, int argb, int align, int baseline, float rotDeg);
    }

    private FrameReader() {}

    /** render／renderCursor 的整個 stack：主圖、副圖一個一個 pane 讀 */
    public static void read(byte[] bytes, Painter p) {
        ByteBuffer b = ByteBuffer.wrap(bytes).order(ByteOrder.LITTLE_ENDIAN);
        int panes = b.get() & 0xff;
        for (int i = 0; i < panes; i++) {
            p.paneTop(b.getFloat());
            int len = b.getInt();
            int end = b.position() + len;
            frame(b, p);
            if (b.position() != end) throw new IllegalStateException("pane " + i + " 長度不對");
        }
        if (b.hasRemaining()) throw new IllegalStateException("多了 " + b.remaining() + " bytes");
    }

    private static void frame(ByteBuffer b, Painter p) {
        p.layout(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat());
        int layers = b.get() & 0xff;
        for (int i = 0; i < layers; i++) {
            p.layer(b.get() & 0xff);
            int n = b.getInt();
            for (int k = 0; k < n; k++) prim(b, p);
        }
    }

    private static void prim(ByteBuffer b, Painter p) {
        int tag = b.get() & 0xff;
        switch (tag) {
            case 1: p.rect(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.getInt()); break;
            case 2: p.clear(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat()); break;
            case 3: path(b, p); p.stroke(b.getInt(), b.getFloat(), dash(b), b.get()); break;
            case 4: path(b, p); p.fill(b.getInt()); break;
            case 5: {
                path(b, p);
                float top = b.getFloat(), bottom = b.getFloat();
                int n = b.get() & 0xff;
                float[] pos = new float[n];
                int[] col = new int[n];
                for (int i = 0; i < n; i++) { pos[i] = b.getFloat(); col[i] = b.getInt(); }
                p.fillGradient(top, bottom, pos, col);
                break;
            }
            case 6: {
                path(b, p);
                float top = b.getFloat(), bottom = b.getFloat();
                int n = b.get() & 0xff;
                float[] pos = new float[n];
                int[] col = new int[n];
                for (int i = 0; i < n; i++) { pos[i] = b.getFloat(); col[i] = b.getInt(); }
                p.strokeGradient(top, bottom, pos, col, b.getFloat(), dash(b), b.get());
                break;
            }
            case 7: {
                byte[] s = new byte[b.getInt()];
                b.get(s);
                p.text(new String(s, StandardCharsets.UTF_8), b.getFloat(), b.getFloat(), b.getFloat(),
                       b.getShort(), b.get() != 0, b.getInt(), b.get(), b.get(), 0f);
                break;
            }
            case 8: { // 7 Text 後面多一個 rot:f32（度，順時針）
                byte[] s = new byte[b.getInt()];
                b.get(s);
                p.text(new String(s, StandardCharsets.UTF_8), b.getFloat(), b.getFloat(), b.getFloat(),
                       b.getShort(), b.get() != 0, b.getInt(), b.get(), b.get(), b.getFloat());
                break;
            }
            default: throw new IllegalStateException("不認得的圖形 " + tag);
        }
    }

    private static float[] dash(ByteBuffer b) {
        float[] d = new float[b.get() & 0xff];
        for (int i = 0; i < d.length; i++) d[i] = b.getFloat();
        return d;
    }

    private static void path(ByteBuffer b, Painter p) {
        p.beginPath();
        int n = b.getInt();
        for (int i = 0; i < n; i++) {
            int op = b.get() & 0xff;
            switch (op) {
                case 1: p.moveTo(b.getFloat(), b.getFloat()); break;
                case 2: p.lineTo(b.getFloat(), b.getFloat()); break;
                case 3: {
                    float x = b.getFloat(), y = b.getFloat(), w = b.getFloat(), h = b.getFloat();
                    p.roundRect(x, y, w, h, new float[] {b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat()});
                    break;
                }
                case 4: p.arcTo(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat()); break;
                case 5: p.arc(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.get() != 0); break;
                case 6: p.closePath(); break;
                case 7: p.ellipse(b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(), b.getFloat(),
                                  b.getFloat(), b.getFloat(), b.get() != 0); break;
                default: throw new IllegalStateException("不認得的路徑指令 " + op);
            }
        }
    }
}
