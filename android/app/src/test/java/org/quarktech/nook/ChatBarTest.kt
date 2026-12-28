package org.quarktech.nook

import org.junit.Assert.assertEquals
import org.junit.Test

class ChatBarTest {
    @Test fun voiceBarFollowsClaim() {
        assertEquals("在叫她", thinkingWord(false, false, "在叫她"))
        assertEquals("送出中", thinkingWord(false, false, null))
        assertEquals("她在想", thinkingWord(false, false, "她在想"))
        assertEquals("暫停中", thinkingWord(false, false, "暫停中"))
        assertEquals("老師在想", thinkingWord(true, false, "在叫她"))
        assertEquals("她在想", thinkingWord(false, true, "在叫她"))
    }
}
