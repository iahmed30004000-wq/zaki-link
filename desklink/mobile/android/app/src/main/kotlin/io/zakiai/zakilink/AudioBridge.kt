package io.zakiai.zakilink

import android.Manifest
import android.app.Activity
import android.content.pm.PackageManager
import android.media.AudioAttributes
import android.media.AudioFormat
import android.media.AudioPlaybackCaptureConfiguration
import android.media.AudioRecord
import android.media.AudioTrack
import android.media.MediaRecorder
import android.media.audiofx.AcousticEchoCanceler
import android.media.audiofx.NoiseSuppressor
import android.os.Build
import android.os.Handler
import android.os.HandlerThread
import android.os.Looper
import android.os.Process
import io.flutter.plugin.common.EventChannel
import io.flutter.plugin.common.MethodCall
import io.flutter.plugin.common.MethodChannel
import java.util.concurrent.atomic.AtomicInteger

/**
 * Sound for lib/core/audio/: the voice call (microphone <-> Opus <-> speaker) and the device sound (what this phone plays, for the person
 * looking at it; or what the other device plays, for us). Nothing here opens by itself: the app calls it only after the person said yes
 * (a call is answered, sound is switched on), and the microphone permission is asked from Android only at that moment.
 * The microphone runs behind other apps only inside [VoiceService] (a foreground service with a visible notification) and only while a call lasts.
 */
class AudioBridge(private val activity: Activity) : EventChannel.StreamHandler {
    @Volatile private var sink: EventChannel.EventSink? = null
    private val main = Handler(Looper.getMainLooper())
    private val thread = HandlerThread("zl-audio", Process.THREAD_PRIORITY_URGENT_AUDIO).also { it.start() }
    private val h = Handler(thread.looper)
    private var permission: MethodChannel.Result? = null

    // voice
    @Volatile private var mic: AudioRecord? = null
    @Volatile private var micOn = false
    @Volatile private var muted = false
    private var micEnc: OpusEnc? = null
    private var aec: AcousticEchoCanceler? = null
    private var ns: NoiseSuppressor? = null
    @Volatile private var voiceDec: OpusDec? = null
    @Volatile private var voiceOut: AudioTrack? = null

    // device sound, to listen to
    @Volatile private var soundDec: OpusDec? = null
    @Volatile private var soundOut: AudioTrack? = null

    // device sound, to give (this phone is the host)
    @Volatile private var cap: AudioRecord? = null
    @Volatile private var capOn = false
    private var capEnc: OpusEnc? = null

    override fun onListen(arguments: Any?, events: EventChannel.EventSink?) {
        sink = events
    }

    override fun onCancel(arguments: Any?) {
        sink = null
    }

    // late sound is worse than none: if the main thread falls behind, packets are dropped here, never queued up
    private val outPending = AtomicInteger(0)
    private val inPending = AtomicInteger(0)

    private fun emit(m: Map<String, Any>, droppable: Boolean = true) {
        if (droppable && outPending.get() > MAX_PENDING) return
        outPending.incrementAndGet()
        main.post {
            outPending.decrementAndGet()
            sink?.success(m)
        }
    }

    /** the slow starts (codecs, AudioRecord, AudioTrack) run on the audio thread, never on the screen's; the answer goes back on the main one */
    private fun later(result: MethodChannel.Result, f: () -> Boolean) {
        h.post {
            val r = try {
                f()
            } catch (_: Throwable) {
                false
            }
            main.post { result.success(r) }
        }
    }

    fun handle(call: MethodCall, result: MethodChannel.Result) {
        when (call.method) {
            "supported" -> later(result) { OpusCodec.available }
            "captureSupported" -> later(result) { Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q && OpusCodec.available }
            "permission" -> permission(result)
            "micStart" -> later(result) { startMic() }
            "micStop" -> {
                stopMic()
                result.success(true)
            }
            "mute" -> {
                muted = call.argument<Boolean>("on") ?: false
                result.success(true)
            }
            "voiceStart" -> later(result) { startVoice() }
            "voiceStop" -> {
                stopVoice()
                result.success(true)
            }
            "soundStart" -> later(result) { startSound() }
            "soundStop" -> {
                stopSound()
                result.success(true)
            }
            "play" -> {
                val b = call.argument<ByteArray>("b")
                val sound = call.argument<Boolean>("sound") ?: false
                if (b != null && b.size in 1..1500 && inPending.get() <= MAX_PENDING) {
                    inPending.incrementAndGet()
                    h.post {
                        inPending.decrementAndGet()
                        play(sound, b)
                    }
                }
                result.success(true)
            }
            "captureStart" -> later(result) { startCapture() }
            "captureStop" -> {
                stopCapture()
                result.success(true)
            }
            else -> result.notImplemented()
        }
    }

    // ------------------------------------------------------------ permission
    private fun permission(result: MethodChannel.Result) {
        // the microphone, and (Android 13+) the notifications: without them the call's notification, which is what shows that the
        // microphone is open behind other apps, would be hidden. Only the microphone decides the answer.
        val missing = buildList {
            if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) != PackageManager.PERMISSION_GRANTED) add(Manifest.permission.RECORD_AUDIO)
            if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.TIRAMISU &&
                activity.checkSelfPermission(Manifest.permission.POST_NOTIFICATIONS) != PackageManager.PERMISSION_GRANTED
            ) {
                add(Manifest.permission.POST_NOTIFICATIONS)
            }
        }
        if (missing.isEmpty()) return result.success(true)
        if (permission != null) return result.success(false)
        permission = result
        activity.requestPermissions(missing.toTypedArray(), REQUEST_CODE)
    }

    fun onRequestPermissionsResult(requestCode: Int, grantResults: IntArray): Boolean {
        if (requestCode != REQUEST_CODE) return false
        permission?.success(granted())
        permission = null
        return true
    }

    private fun granted() = activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED

    // ------------------------------------------------------------ the microphone (voice call)
    @Synchronized
    private fun startMic(): Boolean {
        if (micOn) return true
        if (!granted() || !OpusCodec.available) return false
        return try {
            val min = AudioRecord.getMinBufferSize(OpusCodec.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT)
            val r = AudioRecord(
                MediaRecorder.AudioSource.VOICE_COMMUNICATION, OpusCodec.RATE, AudioFormat.CHANNEL_IN_MONO, AudioFormat.ENCODING_PCM_16BIT,
                maxOf(min, OpusCodec.FRAME * 2 * 4)
            )
            if (r.state != AudioRecord.STATE_INITIALIZED) {
                r.release()
                return false
            }
            if (AcousticEchoCanceler.isAvailable()) aec = AcousticEchoCanceler.create(r.audioSessionId)?.also { it.enabled = true }
            if (NoiseSuppressor.isAvailable()) ns = NoiseSuppressor.create(r.audioSessionId)?.also { it.enabled = true }
            val enc = OpusEnc(1, 32000)
            micEnc = enc
            mic = r
            micOn = true
            r.startRecording()
            // the call keeps the microphone alive behind other apps, with its notification; no service = no call (never a hidden microphone)
            VoiceService.onRefused = { emit(mapOf("e" to "micfail"), droppable = false) }
            if (!VoiceService.start(activity)) {
                stopMic()
                return false
            }
            Thread({
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
                val pcm = ByteArray(OpusCodec.FRAME * 2)
                while (micOn && mic === r) {
                    var n = 0
                    while (n < pcm.size && micOn && mic === r) {
                        val k = r.read(pcm, n, pcm.size - n)
                        if (k <= 0) break
                        n += k
                    }
                    if (n < pcm.size) {
                        if (micOn && mic === r) {
                            // the microphone was taken away (a phone call, another app): the app is told and the call ends
                            micOn = false
                            emit(mapOf("e" to "micfail"), droppable = false)
                        }
                        break
                    }
                    if (muted) continue
                    try {
                        enc.encode(pcm) { p -> emit(mapOf("e" to "mic", "b" to p)) }
                    } catch (_: Exception) {
                    }
                }
            }, "zl-mic").start()
            true
        } catch (_: Throwable) {
            stopMic()
            false
        }
    }

    @Synchronized
    private fun stopMic() {
        micOn = false
        muted = false
        try {
            mic?.stop()
        } catch (_: Exception) {
        }
        mic?.release()
        mic = null
        aec?.release()
        aec = null
        ns?.release()
        ns = null
        micEnc?.close()
        micEnc = null
        VoiceService.stop(activity)
    }

    // ------------------------------------------------------------ playing what arrives
    private fun track(stereo: Boolean, voice: Boolean): AudioTrack {
        val mask = if (stereo) AudioFormat.CHANNEL_OUT_STEREO else AudioFormat.CHANNEL_OUT_MONO
        val min = AudioTrack.getMinBufferSize(OpusCodec.RATE, mask, AudioFormat.ENCODING_PCM_16BIT)
        val t = AudioTrack.Builder()
            .setAudioAttributes(
                AudioAttributes.Builder()
                    .setUsage(if (voice) AudioAttributes.USAGE_VOICE_COMMUNICATION else AudioAttributes.USAGE_MEDIA)
                    .setContentType(if (voice) AudioAttributes.CONTENT_TYPE_SPEECH else AudioAttributes.CONTENT_TYPE_MUSIC)
                    .build()
            )
            .setAudioFormat(AudioFormat.Builder().setSampleRate(OpusCodec.RATE).setChannelMask(mask).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build())
            .setBufferSizeInBytes(maxOf(min, OpusCodec.FRAME * 2 * (if (stereo) 2 else 1) * 6))
            .setTransferMode(AudioTrack.MODE_STREAM)
            .also {
                if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.O) {
                    it.setPerformanceMode(if (voice) AudioTrack.PERFORMANCE_MODE_LOW_LATENCY else AudioTrack.PERFORMANCE_MODE_POWER_SAVING)
                }
            }
            .build()
        t.play()
        return t
    }

    private fun startVoice(): Boolean = try {
        if (!OpusCodec.available) false else {
            if (voiceDec == null) voiceDec = OpusDec(1)
            if (voiceOut == null) voiceOut = track(stereo = false, voice = true)
            setCommunicationMode(true)
            true
        }
    } catch (_: Throwable) {
        stopVoice()
        false
    }

    // the stops and the starts all run on the audio thread, in the order they were asked; the objects are taken out of the fields first,
    // so a start that follows right away gets fresh ones and nothing of the new call is closed by the old stop
    private fun stopVoice() {
        h.post {
            val d = voiceDec
            val o = voiceOut
            voiceDec = null
            voiceOut = null
            d?.close()
            try {
                o?.stop()
            } catch (_: Exception) {
            }
            o?.release()
            setCommunicationMode(false)
        }
    }

    /** the phone's audio mode for a call (the echo canceller works best in it); put back when the call ends */
    private fun setCommunicationMode(on: Boolean) {
        try {
            val am = activity.getSystemService(android.content.Context.AUDIO_SERVICE) as android.media.AudioManager
            am.mode = if (on) android.media.AudioManager.MODE_IN_COMMUNICATION else android.media.AudioManager.MODE_NORMAL
        } catch (_: Throwable) {
        }
    }

    private fun startSound(): Boolean = try {
        if (!OpusCodec.available) false else {
            if (soundDec == null) soundDec = OpusDec(2)
            if (soundOut == null) soundOut = track(stereo = true, voice = false)
            true
        }
    } catch (_: Throwable) {
        stopSound()
        false
    }

    private fun stopSound() {
        h.post {
            val d = soundDec
            val o = soundOut
            soundDec = null
            soundOut = null
            d?.close()
            try {
                o?.stop()
            } catch (_: Exception) {
            }
            o?.release()
        }
    }

    private fun play(sound: Boolean, opus: ByteArray) {
        val dec = (if (sound) soundDec else voiceDec) ?: return
        val out = (if (sound) soundOut else voiceOut) ?: return
        try {
            dec.decode(opus) { pcm ->
                // late sound is worse than none: if the buffer is full the piece is dropped, never queued
                out.write(pcm, 0, pcm.size, AudioTrack.WRITE_NON_BLOCKING)
            }
        } catch (_: Exception) {
        }
    }

    // ------------------------------------------------------------ what this phone plays (host)
    @Synchronized
    private fun startCapture(): Boolean {
        if (capOn) return true
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q || !granted() || !OpusCodec.available) return false
        val p = HostCapture.projectionOrNull() ?: return false
        return try {
            val cfg = AudioPlaybackCaptureConfiguration.Builder(p)
                .addMatchingUsage(AudioAttributes.USAGE_MEDIA)
                .addMatchingUsage(AudioAttributes.USAGE_GAME)
                .addMatchingUsage(AudioAttributes.USAGE_UNKNOWN)
                .excludeUid(Process.myUid()) // not this app's own playback: the sound we listen to must not be sent on to a third device
                .build()
            val fmt = AudioFormat.Builder().setSampleRate(OpusCodec.RATE).setChannelMask(AudioFormat.CHANNEL_IN_STEREO).setEncoding(AudioFormat.ENCODING_PCM_16BIT).build()
            val r = AudioRecord.Builder().setAudioFormat(fmt).setAudioPlaybackCaptureConfig(cfg).setBufferSizeInBytes(OpusCodec.FRAME * 4 * 6).build()
            if (r.state != AudioRecord.STATE_INITIALIZED) {
                r.release()
                return false
            }
            val enc = OpusEnc(2, 96000)
            capEnc = enc
            cap = r
            capOn = true
            r.startRecording()
            Thread({
                Process.setThreadPriority(Process.THREAD_PRIORITY_URGENT_AUDIO)
                val pcm = ByteArray(OpusCodec.FRAME * 4)
                while (capOn && cap === r) {
                    var n = 0
                    while (n < pcm.size && capOn && cap === r) {
                        val k = r.read(pcm, n, pcm.size - n)
                        if (k <= 0) break
                        n += k
                    }
                    if (n < pcm.size) {
                        // the capture ended by itself (the screen sharing was stopped): the app is told, so nobody is left «sharing» in silence
                        if (capOn && cap === r) {
                            capOn = false
                            emit(mapOf("e" to "capfail"), droppable = false)
                        }
                        break
                    }
                    try {
                        enc.encode(pcm) { p2 -> emit(mapOf("e" to "dev", "b" to p2)) }
                    } catch (_: Exception) {
                    }
                }
            }, "zl-capture-audio").start()
            true
        } catch (_: Throwable) {
            stopCapture()
            false
        }
    }

    @Synchronized
    private fun stopCapture() {
        capOn = false
        try {
            cap?.stop()
        } catch (_: Exception) {
        }
        cap?.release()
        cap = null
        capEnc?.close()
        capEnc = null
    }

    /** the app screen is closed: nothing keeps recording or playing */
    fun shutdown() {
        stopMic()
        stopCapture()
        stopVoice()
        stopSound()
        h.postDelayed({ thread.quitSafely() }, 500)
    }

    companion object {
        private const val REQUEST_CODE = 4109
        private const val MAX_PENDING = 8
    }
}
