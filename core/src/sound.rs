//! Som que chega: decodifica o Opus e guarda uma pequena folga contra a variação da rede.
use opusic_c::{Channels, Decoder, SampleRate};
use std::collections::VecDeque;

/// 10 ms a 48 kHz.
pub const BLOCK: usize = 480;
/// Folga contra a variação da rede, e o ponto em que o excesso é jogado fora.
const START: usize = BLOCK * 3;
const LIMIT: usize = BLOCK * 8;

#[derive(Default)]
pub struct Buffer {
    pcm: VecDeque<[f32; 2]>,
    playing: bool,
}

impl Buffer {
    /// Próxima amostra a 48 kHz; silêncio enquanto junta folga.
    pub fn pull(&mut self) -> [f32; 2] {
        if !self.playing {
            return [0.0; 2];
        }
        self.pcm.pop_front().unwrap_or_else(|| {
            self.playing = false; // acabou: junta folga de novo antes de voltar
            [0.0; 2]
        })
    }

    fn add(&mut self, pcm: &[f32]) {
        self.pcm.extend(pcm.chunks_exact(2).map(|s| [s[0], s[1]]));
        if self.pcm.len() > LIMIT {
            let extra = self.pcm.len() - START;
            self.pcm.drain(..extra);
        }
        self.playing |= self.pcm.len() >= START;
    }
}

pub struct Unpacker {
    dec: Decoder,
    next: Option<u32>,
}

impl Unpacker {
    pub fn new() -> Result<Unpacker, String> {
        Ok(Unpacker { dec: Decoder::new(Channels::Stereo, SampleRate::Hz48000).map_err(|_| "decodificador de som")?, next: None })
    }

    /// Pacote: u32 número e o Opus.
    pub fn push(&mut self, packet: &[u8], to: &std::sync::Mutex<Buffer>) {
        let Some((n, data)) = packet.split_first_chunk::<4>() else { return };
        let n = u32::from_le_bytes(*n);
        // Atrasado ou repetido: a vez dele já passou.
        if self.next.is_some_and(|w| n.wrapping_sub(w) > u32::MAX / 2) {
            return;
        }
        self.next = Some(n.wrapping_add(1));
        let mut pcm = [0f32; 5760 * 2];
        let Ok(got) = self.dec.decode_float_to_slice(data, &mut pcm, false) else { return };
        to.lock().unwrap().add(&pcm[..got * 2]);
    }
}
