//! Som do computador: captura o que sai no fone de quem compartilha e toca no de quem assiste.
use crate::sound::{Buffer, Unpacker, BLOCK};
use bytes::Bytes;
use cpal::traits::{DeviceTrait, HostTrait, StreamTrait};
use opusic_c::{Application, Bitrate, Channels, Encoder, SampleRate};
use std::sync::mpsc::sync_channel;
use std::sync::{Arc, Mutex};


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

pub struct Player {
    buf: Arc<Mutex<Buffer>>,
    unpack: Unpacker,
}

impl Player {
    /// Toca até o `Stream` ser solto.
    pub fn open() -> Result<(Player, cpal::Stream), String> {
        let unpack = Unpacker::new()?;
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
                        let s = rs.next(|| Some(b.pull())).unwrap_or_default();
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
        Ok((Player { buf, unpack }, s))
    }

    pub fn push(&mut self, packet: &[u8]) {
        self.unpack.push(packet, &self.buf);
    }
}
