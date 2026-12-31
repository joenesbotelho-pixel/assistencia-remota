//! Som do computador: captura o que sai no fone de quem compartilha e toca no de quem assiste.
use bytes::Bytes;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opusic_c::{Application, Bitrate, Channels, Decoder, Encoder, SampleRate};
use std::collections::VecDeque;
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};

/// 10 ms a 48 kHz.
const BLOCK: usize = 480;
/// Folga contra a variação da rede, e o ponto em que o excesso é jogado fora.
const START: usize = BLOCK * 3;
const LIMIT: usize = BLOCK * 8;

struct Resampler {
    step: f64,
    pos: f64,
    a: [f32; 2],
    b: [f32; 2],
}

impl Resampler {
    fn new(from: u32, to: u32) -> Self {
        Resampler { step: from as f64 / to as f64, pos: 1.0, a: [0.0; 2], b: [0.0; 2] }
    }
    /// Próxima amostra na taxa de saída; `None` se a entrada acabou.
    fn next(&mut self, mut pull: impl FnMut() -> Option<[f32; 2]>) -> Option<[f32; 2]> {
        while self.pos >= 1.0 {
            self.a = self.b;
            self.b = pull()?;
            self.pos -= 1.0;
        }
        let t = self.pos as f32;
        self.pos += self.step;
        Some([self.a[0] + (self.b[0] - self.a[0]) * t, self.a[1] + (self.b[1] - self.a[1]) * t])
    }
}

/// Captura até o `Stream` devolvido ser solto.
pub fn capture(mut on: impl FnMut(Bytes) + Send + 'static) -> Result<cpal::Stream, String> {
    let dev = cpal::default_host().default_output_device().ok_or("sem saída de som")?;
    let cfg = dev.default_output_config().map_err(|e| e.to_string())?.config();
    let (ch, rate) = (cfg.channels.max(1) as usize, cfg.sample_rate);
    let (tx, rx) = sync_channel::<Vec<[f32; 2]>>(64);
    std::thread::spawn(move || {
        let Ok(mut enc) = Encoder::new(Channels::Stereo, SampleRate::Hz48000, Application::LowDelay) else { return };
        let _ = enc.set_bitrate(Bitrate::Value(128_000));
        let mut rs = Resampler::new(rate, 48_000);
        let (mut pcm, mut packet, mut n) = (Vec::with_capacity(BLOCK * 2), [0u8; 1200], 0u32);
        for block in rx {
            let mut it = block.into_iter();
            while let Some(s) = rs.next(|| it.next()) {
                pcm.extend(s);
                if pcm.len() == BLOCK * 2 {
                    if let Ok(size) = enc.encode_float_to_slice(&pcm, &mut packet) {
                        on([&n.to_le_bytes(), &packet[..size]].concat().into());
                        n = n.wrapping_add(1);
                    }
                    pcm.clear();
                }
            }
        }
    });
    // Abrir um aparelho de saída como entrada é o "loopback" do Windows.
    let s = dev
        .build_input_stream::<f32, _, _>(
            cfg,
            move |d, _| {
                let _ = tx.try_send(d.chunks_exact(ch).map(|f| [f[0], *f.get(1).unwrap_or(&f[0])]).collect());
            },
            |e| eprintln!("captura de som: {e}"),
            None,
        )
        .map_err(|e| e.to_string())?;
    s.play().map_err(|e| e.to_string())?;
    Ok(s)
}

#[derive(Default)]
struct Buffer {
    pcm: VecDeque<[f32; 2]>,
    playing: bool,
}

pub struct Player {
    buf: Arc<Mutex<Buffer>>,
    dec: Decoder,
    next: Option<u32>,
}

impl Player {
    /// Toca até o `Stream` ser solto.
    pub fn open() -> Result<(Player, cpal::Stream), String> {
        let dec = Decoder::new(Channels::Stereo, SampleRate::Hz48000).map_err(|_| "decodificador de som")?;
        let dev = cpal::default_host().default_output_device().ok_or("sem saída de som")?;
        let cfg = dev.default_output_config().map_err(|e| e.to_string())?.config();
        let (ch, rate) = (cfg.channels.max(1) as usize, cfg.sample_rate);
        let buf = Arc::new(Mutex::new(Buffer::default()));
        let (shared, mut rs) = (buf.clone(), Resampler::new(48_000, rate));
        let s = dev
            .build_output_stream::<f32, _, _>(
                cfg,
                move |d: &mut [f32], _| {
                    let mut b = shared.lock().unwrap();
                    for f in d.chunks_exact_mut(ch) {
                        let s = rs
                            .next(|| {
                                Some(if b.playing {
                                    b.pcm.pop_front().unwrap_or_else(|| {
                                        b.playing = false; // acabou: junta folga de novo antes de voltar
                                        [0.0; 2]
                                    })
                                } else {
                                    [0.0; 2]
                                })
                            })
                            .unwrap_or_default();
                        match f {
                            [one] => *one = (s[0] + s[1]) / 2.0,
                            [l, r, rest @ ..] => {
                                (*l, *r) = (s[0], s[1]);
                                rest.fill(0.0);
                            }
                            _ => {}
                        }
                    }
                },
                |e| eprintln!("som: {e}"),
                None,
            )
            .map_err(|e| e.to_string())?;
        s.play().map_err(|e| e.to_string())?;
        Ok((Player { buf, dec, next: None }, s))
    }

    pub fn push(&mut self, packet: &[u8]) {
        let Some((n, data)) = packet.split_first_chunk::<4>() else { return };
        let n = u32::from_le_bytes(*n);
        // Atrasado ou repetido: a vez dele já passou.
        if self.next.is_some_and(|w| n.wrapping_sub(w) > u32::MAX / 2) {
            return;
        }
        self.next = Some(n.wrapping_add(1));
        let mut pcm = [0f32; 5760 * 2];
        let Ok(got) = self.dec.decode_float_to_slice(data, &mut pcm, false) else { return };
        let mut b = self.buf.lock().unwrap();
        b.pcm.extend(pcm[..got * 2].chunks_exact(2).map(|s| [s[0], s[1]]));
        if b.pcm.len() > LIMIT {
            let extra = b.pcm.len() - START;
            b.pcm.drain(..extra);
        }
        b.playing |= b.pcm.len() >= START;
    }
}
