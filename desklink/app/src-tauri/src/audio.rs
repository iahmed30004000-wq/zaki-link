//! Host audio: captures what the PC is playing (WASAPI loopback of the default output device),
//! converts it to 48 kHz stereo f32 and hands it to the UI in 20 ms chunks. The UI encodes it
//! with Opus (WebCodecs) and sends it to the viewers that asked for sound.

use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use cpal::{FromSample, Sample, SampleFormat, SizedSample};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::Duration;
use tauri::ipc::{Channel, InvokeResponseBody};

const OUT_RATE: f64 = 48_000.0;
const CHUNK_FRAMES: usize = 960; // 20 ms

#[derive(Default)]
pub struct Audio {
    generation: AtomicU64,
}

struct Resampler {
    step: f64,
    frac: f64,
    prev: (f32, f32),
    out: Vec<f32>,
}

impl Resampler {
    fn new(in_rate: f64) -> Self {
        Self { step: in_rate / OUT_RATE, frac: 0.0, prev: (0.0, 0.0), out: Vec::with_capacity(CHUNK_FRAMES * 2 * 2) }
    }
    fn push(&mut self, cur: (f32, f32), emit: &mut impl FnMut(Vec<u8>)) {
        while self.frac < 1.0 {
            let f = self.frac as f32;
            self.out.push(self.prev.0 + (cur.0 - self.prev.0) * f);
            self.out.push(self.prev.1 + (cur.1 - self.prev.1) * f);
            self.frac += self.step;
            if self.out.len() >= CHUNK_FRAMES * 2 {
                let bytes: Vec<u8> = self.out.drain(..CHUNK_FRAMES * 2).flat_map(|s| s.to_le_bytes()).collect();
                emit(bytes);
            }
        }
        self.frac -= 1.0;
        self.prev = cur;
    }
}

fn build<T>(
    device: &cpal::Device,
    config: &cpal::StreamConfig,
    on_pcm: Channel<InvokeResponseBody>,
) -> Result<cpal::Stream, cpal::BuildStreamError>
where
    T: SizedSample,
    f32: FromSample<T>,
{
    let channels = config.channels as usize;
    let mut rs = Resampler::new(config.sample_rate.0 as f64);
    device.build_input_stream(
        config,
        move |data: &[T], _| {
            let mut emit = |b: Vec<u8>| {
                let _ = on_pcm.send(InvokeResponseBody::Raw(b));
            };
            for frame in data.chunks_exact(channels) {
                let l = f32::from_sample(frame[0]);
                let r = if channels > 1 { f32::from_sample(frame[1]) } else { l };
                rs.push((l, r), &mut emit);
            }
        },
        |_e| {},
        None,
    )
}

impl Audio {
    /// Returns an error string when the PC has no usable output device. On success the bool says
    /// whether this app's own sound is left out of the capture (`exclude_self`, needed while a voice
    /// chat is open so the other side does not hear their own voice back); false = normal capture.
    pub fn start(self: &Arc<Self>, on_pcm: Channel<InvokeResponseBody>, exclude_self: bool) -> Result<bool, String> {
        let gen = self.generation.fetch_add(1, Ordering::SeqCst) + 1;
        let me = self.clone();
        let (tx, rx) = std::sync::mpsc::channel::<Result<bool, String>>();
        std::thread::Builder::new()
            .name("zakilink-audio".into())
            .spawn(move || {
                if exclude_self {
                    let alive = || me.generation.load(Ordering::SeqCst) == gen;
                    let txr = tx.clone();
                    if crate::audio_excl::run(on_pcm.clone(), alive, move || { let _ = txr.send(Ok(true)); }).is_ok() {
                        return;
                    }
                    // could not isolate (older Windows, API refused): fall through to the normal capture
                }
                // cpal streams are not Send: the thread that builds one also owns it.
                let host = cpal::default_host();
                let built = (|| {
                    let device = host.default_output_device().ok_or("no output device")?;
                    let supported = device.default_output_config().map_err(|e| e.to_string())?;
                    let fmt = supported.sample_format();
                    let config: cpal::StreamConfig = supported.into();
                    let stream = match fmt {
                        SampleFormat::F32 => build::<f32>(&device, &config, on_pcm),
                        SampleFormat::I16 => build::<i16>(&device, &config, on_pcm),
                        SampleFormat::U16 => build::<u16>(&device, &config, on_pcm),
                        SampleFormat::I32 => build::<i32>(&device, &config, on_pcm),
                        _ => return Err("unsupported audio format".to_string()),
                    }
                    .map_err(|e| e.to_string())?;
                    stream.play().map_err(|e| e.to_string())?;
                    Ok::<_, String>(stream)
                })();
                match built {
                    Ok(stream) => {
                        let _ = tx.send(Ok(false));
                        while me.generation.load(Ordering::SeqCst) == gen {
                            std::thread::sleep(Duration::from_millis(100));
                        }
                        drop(stream);
                    }
                    Err(e) => {
                        let _ = tx.send(Err(e));
                    }
                }
            })
            .map_err(|e| e.to_string())?;
        rx.recv_timeout(Duration::from_secs(5)).map_err(|_| "audio start timed out".to_string())?
    }

    pub fn stop(&self) {
        self.generation.fetch_add(1, Ordering::SeqCst);
    }
}

#[allow(dead_code)]
fn _assert_sample_used() {
    let _ = 0f32.to_sample::<f32>();
}
