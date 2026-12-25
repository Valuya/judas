package be.valuya.judas.tv

import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioTrack
import android.media.MediaCodec
import android.media.MediaFormat
import android.util.Log
import android.view.Surface
import java.nio.ByteBuffer
import org.json.JSONObject

/** Opens the camera and shows it on [surface], until [close] or a failure. */
class Player(
    private val vault: Vault,
    private val surface: Surface,
    private val highDefinition: Boolean,
    private val onPicture: (Player, Int, Int) -> Unit,
    private val onFailure: (Player, Int) -> Unit,
) : Thread("player") {
    private var handle: Long? = null
    private var isClosed = false
    private var video: MediaCodec? = null
    private var audio: AudioTrack? = null

    /** Returns once nothing draws on the surface any more. */
    fun close() {
        synchronized(this) {
            isClosed = true
            handle?.let(Native::close)
        }
        // While it still looks for the camera it has not touched the surface, and will not.
        if (handle != null) join()
    }

    override fun run() {
        val answer = JSONObject(Native.open(vault.address, vault.secret, highDefinition))
        answer.errorText()?.let { return onFailure(this, it) }
        val handle = answer.getLong("handle")
        synchronized(this) {
            if (isClosed) return Native.close(handle)
            this.handle = handle
        }
        vault.address = answer.getString("address")
        try {
            while (true) play(Native.next(handle) ?: break)
        } catch (error: IllegalStateException) {
            // The decoder gave up; MediaCodec.CodecException is one of these.
            Log.e("Judas", "player", error)
        } finally {
            Native.close(handle)
            video?.release()
            audio?.release()
        }
        if (!isClosed) onFailure(this, R.string.error_camera)
    }

    /** See `Packet` in `crates/android/src/live.rs`. */
    private fun play(packet: ByteArray) {
        val number = ByteBuffer.wrap(packet, 1, 8).long
        when (packet[0].toInt()) {
            SOUND -> hear(number.toInt(), packet)
            else -> show(packet[0].toInt() == H265, number, packet)
        }
        video?.let(::draw)
    }

    private fun hear(sampleRate: Int, packet: ByteArray) {
        val track = audio ?: newTrack(sampleRate).also { audio = it }
        // Late sound is dropped rather than holding the picture back.
        track.write(packet, HEADER, packet.size - HEADER, AudioTrack.WRITE_NON_BLOCKING)
    }

    private fun newTrack(sampleRate: Int) = AudioTrack.Builder()
        .setAudioAttributes(
            AudioAttributes.Builder()
                .setUsage(AudioAttributes.USAGE_MEDIA)
                .setContentType(AudioAttributes.CONTENT_TYPE_MOVIE)
                .build(),
        )
        .setAudioFormat(
            AudioFormat.Builder()
                .setSampleRate(sampleRate)
                .setEncoding(AudioFormat.ENCODING_PCM_16BIT)
                .setChannelMask(AudioFormat.CHANNEL_OUT_MONO)
                .build(),
        )
        .setBufferSizeInBytes(sampleRate) // Half a second.
        .build()
        .apply { play() }

    private fun show(isH265: Boolean, time: Long, packet: ByteArray) {
        val codec = video
            ?: newDecoder(isH265, packet)?.also { video = it }
            ?: return // Nothing can be decoded before a key frame.
        val index = codec.dequeueInputBuffer(PATIENCE_MICROS)
        if (index < 0) return
        val buffer = codec.getInputBuffer(index) ?: return
        val size = minOf(packet.size - HEADER, buffer.capacity())
        buffer.put(packet, HEADER, size)
        codec.queueInputBuffer(index, 0, size, time, 0)
    }

    private fun newDecoder(isH265: Boolean, packet: ByteArray): MediaCodec? {
        val units = parameterSets(packet, HEADER, isH265)
        if (units.size < if (isH265) 3 else 2) return null
        val type = if (isH265) MediaFormat.MIMETYPE_VIDEO_HEVC else MediaFormat.MIMETYPE_VIDEO_AVC
        // The real size is in the stream; this one only sizes the buffers.
        val format = MediaFormat.createVideoFormat(type, 2560, 1440)
        if (isH265) {
            format.setByteBuffer("csd-0", ByteBuffer.wrap(units.reduce(ByteArray::plus)))
        } else {
            units.forEachIndexed { index, unit ->
                format.setByteBuffer("csd-$index", ByteBuffer.wrap(unit))
            }
        }
        return MediaCodec.createDecoderByType(type).apply {
            configure(format, surface, null, 0)
            start()
        }
    }

    private fun draw(codec: MediaCodec) {
        val info = MediaCodec.BufferInfo()
        while (true) {
            val index = codec.dequeueOutputBuffer(info, 0)
            when {
                index >= 0 -> codec.releaseOutputBuffer(index, true)
                index == MediaCodec.INFO_OUTPUT_FORMAT_CHANGED -> {
                    val (width, height) = codec.outputFormat.pictureSize()
                    onPicture(this, width, height)
                }
                index == MediaCodec.INFO_TRY_AGAIN_LATER -> return
            }
        }
    }

    /** A decoder may round its buffers up: the crop tells what is picture. */
    private fun MediaFormat.pictureSize(): Pair<Int, Int> {
        fun size(low: String, high: String, whole: String) =
            if (containsKey(high)) getInteger(high) + 1 - getInteger(low) else getInteger(whole)
        return size("crop-left", "crop-right", MediaFormat.KEY_WIDTH) to
            size("crop-top", "crop-bottom", MediaFormat.KEY_HEIGHT)
    }

    private companion object {
        const val H265 = 1
        const val SOUND = 2
        const val HEADER = 9
        const val PATIENCE_MICROS = 200_000L
    }
}
