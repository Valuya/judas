package be.valuya.judas.tv

/**
 * What a decoder has to know first, in the order it wants it: SPS and PPS for H.264; VPS, SPS and
 * PPS for H.265. Each keeps its start code. Empty when the frame holds none.
 */
fun parameterSets(frame: ByteArray, from: Int, isH265: Boolean): List<ByteArray> {
    val starts = (from..frame.size - 4).filter {
        frame[it] == 0.toByte() && frame[it + 1] == 0.toByte() && frame[it + 2] == 1.toByte()
    }
    val wanted = if (isH265) listOf(32, 33, 34) else listOf(7, 8)
    val units = starts.zip(starts.drop(1) + frame.size) { start, end ->
        val header = frame[start + 3].toInt()
        val type = if (isH265) header shr 1 and 0x3F else header and 0x1F
        type to byteArrayOf(0) + frame.copyOfRange(start, end)
    }
    return wanted.mapNotNull { type -> units.firstOrNull { it.first == type }?.second }
}
