package io.zakiai.zakilink

import android.media.MediaCodec
import android.media.MediaFormat
import java.nio.ByteBuffer
import java.nio.ByteOrder

/**
 * Opus through Android's own MediaCodec (no library added). The wire format is the one the Windows app speaks: raw Opus packets of 20 ms at
 * 48 kHz (device sound: stereo, voice: mono), nothing around them. A phone without an Opus encoder or decoder simply says «not supported»
 * ([available]) and the call or the sound is declined, never left hanging.
 */
object OpusCodec {
    const val RATE = 48000
    const val FRAME = 960 // samples per channel in 20 ms

    /** can this phone both encode and decode Opus? (probed once) */
    val available: Boolean by lazy {
        try {
            val e = OpusEnc(1, 24000)
            e.close()
            val d = OpusDec(1)
            d.close()
            true
        } catch (_: Throwable) {
            false
        }
    }

    /** csd-0 of an Opus decoder: the «OpusHead» identification header (no pre-skip, so no sample is dropped). */
    fun head(channels: Int): ByteBuffer {
        val b = ByteBuffer.allocate(19).order(ByteOrder.LITTLE_ENDIAN)
        b.put("OpusHead".toByteArray(Charsets.US_ASCII))
        b.put(1) // version
        b.put(channels.toByte())
        b.putShort(0) // pre-skip
        b.putInt(RATE) // the rate of the original input
        b.putShort(0) // gain
        b.put(0) // mapping family
        b.flip()
        return b
    }

    private fun nanos(v: Long): ByteBuffer = ByteBuffer.allocate(8).order(ByteOrder.nativeOrder()).putLong(v).also { it.flip() }
    fun csd1(): ByteBuffer = nanos(0L)
    fun csd2(): ByteBuffer = nanos(80_000_000L)
}

/** PCM 16-bit (one 20 ms frame per call) -> one Opus packet. */
class OpusEnc(private val channels: Int, bitrate: Int) {
    private val codec: MediaCodec = MediaCodec.createEncoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
    private var tsUs = 0L

    init {
        val f = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, OpusCodec.RATE, channels)
        f.setInteger(MediaFormat.KEY_BIT_RATE, bitrate)
        f.setInteger(MediaFormat.KEY_MAX_INPUT_SIZE, OpusCodec.FRAME * 2 * channels)
        codec.configure(f, null, null, MediaCodec.CONFIGURE_FLAG_ENCODE)
        codec.start()
    }

    /** [pcm] is exactly one frame (FRAME * channels * 2 bytes). Every packet that comes out is handed to [out]. */
    fun encode(pcm: ByteArray, out: (ByteArray) -> Unit) {
        val i = codec.dequeueInputBuffer(10_000)
        if (i >= 0) {
            val b = codec.getInputBuffer(i) ?: return
            b.clear()
            b.put(pcm, 0, minOf(pcm.size, b.capacity()))
            codec.queueInputBuffer(i, 0, minOf(pcm.size, b.capacity()), tsUs, 0)
            tsUs += 20_000
        }
        drain(out)
    }

    private fun drain(out: (ByteArray) -> Unit) {
        val info = MediaCodec.BufferInfo()
        while (true) {
            val o = codec.dequeueOutputBuffer(info, 0)
            if (o == MediaCodec.INFO_TRY_AGAIN_LATER) break
            if (o < 0) continue // the format / buffers changed: look again
            val b = codec.getOutputBuffer(o)
            if (b != null && info.size > 0 && (info.flags and MediaCodec.BUFFER_FLAG_CODEC_CONFIG) == 0) {
                val bytes = ByteArray(info.size)
                b.position(info.offset)
                b.get(bytes, 0, info.size)
                out(bytes)
            }
            codec.releaseOutputBuffer(o, false)
        }
    }

    fun close() {
        try {
            codec.stop()
        } catch (_: Exception) {
        }
        try {
            codec.release()
        } catch (_: Exception) {
        }
    }
}

/** One Opus packet -> PCM 16-bit. */
class OpusDec(channels: Int) {
    private val codec: MediaCodec = MediaCodec.createDecoderByType(MediaFormat.MIMETYPE_AUDIO_OPUS)
    private var tsUs = 0L

    init {
        val f = MediaFormat.createAudioFormat(MediaFormat.MIMETYPE_AUDIO_OPUS, OpusCodec.RATE, channels)
        f.setByteBuffer("csd-0", OpusCodec.head(channels))
        f.setByteBuffer("csd-1", OpusCodec.csd1())
        f.setByteBuffer("csd-2", OpusCodec.csd2())
        codec.configure(f, null, null, 0)
        codec.start()
    }

    fun decode(opus: ByteArray, out: (ByteArray) -> Unit) {
        val i = codec.dequeueInputBuffer(10_000)
        if (i >= 0) {
            val b = codec.getInputBuffer(i) ?: return
            b.clear()
            val n = minOf(opus.size, b.capacity())
            b.put(opus, 0, n)
            codec.queueInputBuffer(i, 0, n, tsUs, 0)
            tsUs += 20_000
        }
        val info = MediaCodec.BufferInfo()
        while (true) {
            val o = codec.dequeueOutputBuffer(info, 0)
            if (o == MediaCodec.INFO_TRY_AGAIN_LATER) break
            if (o < 0) continue // the format / buffers changed: look again
            val b = codec.getOutputBuffer(o)
            if (b != null && info.size > 0) {
                val bytes = ByteArray(info.size)
                b.position(info.offset)
                b.get(bytes, 0, info.size)
                out(bytes)
            }
            codec.releaseOutputBuffer(o, false)
        }
    }

    fun close() {
        try {
            codec.stop()
        } catch (_: Exception) {
        }
        try {
            codec.release()
        } catch (_: Exception) {
        }
    }
}
