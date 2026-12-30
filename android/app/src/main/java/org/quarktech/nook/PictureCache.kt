package org.quarktech.nook

/** 同 nook-jni lesson.rs。暫時圖號是 INK 減凍結編號，正式附件用後端的正數。 */
internal const val INK = -(1L shl 40)

/** 由主執行緒管理。清板後即使同名重開，凍結編號也不會沿用。 */
internal class PictureCache {
    val seen = HashMap<Long, Any>()
    private val boards = HashMap<Long, String>()
    private val moved = HashMap<Long, Long>()

    fun track(key: String, no: Long) { if (no > 0) boards[INK - no] = key }
    fun pending(no: Long) = (INK - no).takeIf { it in boards }
    fun visible(id: Long) = id >= INK || id in boards

    fun revoke(key: String?) {
        boards.entries.removeAll { (id, owner) ->
            if (key != null && owner != key) return@removeAll false
            seen.remove(id)
            true
        }
    }

    fun sent(was: Long, id: Long) {
        if (!visible(was)) return
        boards.remove(was)
        moved[was] = id
        seen.remove(was)?.let { seen[id] = it }
    }

    /** 圖回來前可能已經送達，或板子已撤權。 */
    fun loaded(id: Long, image: Any): Boolean {
        val dest = moved.remove(id) ?: id
        if (!visible(dest)) return false
        seen[dest] = image
        return true
    }

    fun clear() { boards.clear(); seen.clear(); moved.clear() }
}
