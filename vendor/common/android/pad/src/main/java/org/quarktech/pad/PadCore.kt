package org.quarktech.pad

/** crates/pad-jni：板子放在 Rust，這裡只有 key。座標、寬高都是 dp。說明在那邊的 bridge.rs */
object PadCore {
    external fun open(key: String, id: String)
    external fun down(key: String, x: Float, y: Float, t: Long, w: Float, eraser: Boolean): Boolean
    /** at：一點三個數，x、y、比 t 早幾毫秒 */
    external fun drag(key: String, at: FloatArray, t: Long, w: Float): Boolean
    external fun act(key: String, what: Int)
    external fun setOff(key: String, off: Boolean)
    external fun asked(key: String)
    /** 這一份（[freeze] 的號碼）跟著問出去了：再寫之前 [state] 沒有 FRESH。ok 是 false：沒送成，放開讓他再按 */
    external fun told(no: Long, ok: Boolean)
    external fun state(key: String): Int
    external fun height(key: String, w: Float): Float
    external fun hersTall(key: String, w: Float): Float
    external fun reveal(key: String, w: Float, top: Float, view: Float, hers: Boolean): Float
    external fun draw(key: String, w: Float, dpr: Float, me: Int, her: Int, still: Boolean): ByteArray?
    external fun freeze(key: String): Long
    external fun picture(no: Long): ByteArray?

    const val UP = 0; const val CANCEL = 1; const val UNDO = 2; const val CLEAR = 3
    const val INK = 1; const val CAN_UNDO = 2; const val OFF = 4; const val FRESH = 8
}
