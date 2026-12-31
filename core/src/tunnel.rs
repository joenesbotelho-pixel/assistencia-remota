//! Túnel de vídeo, feito para tempo real, por cima dos datagramas cifrados da conexão.
//!
//! Uma rede comum entrega tudo, em ordem, custe o tempo que custar. Vídeo ao vivo quer o
//! contrário: o quadro de agora, ou nada. Por isso, aqui:
//!  - cada quadro vai em pedaços, mais alguns de reparo (Reed-Solomon): quaisquer `k`
//!    pedaços refazem o quadro, sem esperar reenvio;
//!  - o que o reparo não cobre é pedido de novo, só os pedaços que faltam;
//!  - passado o prazo, o quadro é abandonado e pede-se um quadro-chave;
//!  - o ritmo de saída é o que o app manda, não o que a rede supõe.
//!
//! Pedaço: u8 classe (1 = vídeo, 2 = som), u8 tipo do quadro, u32 número, u32 tamanho,
//! u16 tempo em quem envia (0,1 ms), u16 índice, u16 k, u16 reparos e os dados.
use bytes::Bytes;
use iroh::endpoint::{Controller, ControllerFactory, ControllerMetrics};
use std::any::Any;
use std::collections::{BTreeMap, VecDeque};
use std::sync::atomic::{AtomicU64, Ordering::Relaxed};
use std::sync::Arc;
use std::time::{Duration, Instant};

pub const VIDEO: u8 = 1;
pub const SOUND: u8 = 2;
const HEAD: usize = 18;
const MAX_FRAME: usize = 16 << 20;
/// Quadros à frente do esperado que vale a pena guardar.
const AHEAD: u32 = 120;
/// Quadro de que ainda não chegou nenhum pedaço.
const UNKNOWN: usize = usize::MAX;

#[derive(Debug, PartialEq, Clone)]
pub struct Frame {
    /// 1 = comum, 2 = quadro-chave.
    pub kind: u8,
    pub number: u32,
    pub host_ms: f32,
    pub data: Vec<u8>,
}

// ---- quem envia ----

#[derive(Default)]
pub struct Packer {
    /// Últimos quadros, para reenviar pedaços.
    sent: VecDeque<(u32, Instant, Vec<Bytes>)>,
    /// Parte dos pacotes que se perde, segundo quem recebe.
    pub loss: f32,
}

impl Packer {
    /// Corta um quadro em pedaços de até `max` bytes, já com os de reparo.
    pub fn pack(&mut self, f: &Frame, max: usize, now: Instant) -> Vec<Bytes> {
        // O Reed-Solomon exige pedaços iguais, de tamanho par.
        let size = max.saturating_sub(HEAD).clamp(64, 8192) & !1;
        let k = f.data.len().div_ceil(size).max(1);
        // Um reparo sempre; com perdas, o dobro e meio do que costuma sumir.
        let m = (1 + (k as f32 * (self.loss * 2.5).min(0.5)).ceil() as usize).min(k.max(2));
        let mut shards: Vec<Vec<u8>> = f.data.chunks(size).map(<[u8]>::to_vec).collect();
        shards.resize(k, vec![]);
        shards.iter_mut().for_each(|s| s.resize(size, 0));
        let repair = reed_solomon_simd::encode(k, m, &shards).unwrap_or_default();
        let m = repair.len();
        let all: Vec<Bytes> = shards
            .iter()
            .chain(&repair)
            .enumerate()
            .map(|(i, s)| {
                let mut b = Vec::with_capacity(HEAD + size);
                b.extend([VIDEO, f.kind]);
                b.extend(f.number.to_le_bytes());
                b.extend((f.data.len() as u32).to_le_bytes());
                b.extend(((f.host_ms * 10.0) as u16).to_le_bytes());
                for v in [i, k, m] {
                    b.extend((v as u16).to_le_bytes());
                }
                b.extend_from_slice(s);
                b.into()
            })
            .collect();
        while self.sent.front().is_some_and(|s| now - s.1 > Duration::from_millis(600)) {
            self.sent.pop_front();
        }
        self.sent.push_back((f.number, now, all.clone()));
        all
    }

    /// Pedaços pedidos de novo.
    pub fn again(&self, number: u32, wanted: &[u16]) -> Vec<Bytes> {
        let Some((_, _, all)) = self.sent.iter().find(|s| s.0 == number) else { return vec![] };
        if wanted.is_empty() {
            return all.clone();
        }
        wanted.iter().filter_map(|i| all.get(*i as usize).cloned()).collect()
    }
}

// ---- quem recebe ----

struct Partial {
    kind: u8,
    host_ms: f32,
    len: usize,
    k: usize,
    m: usize,
    shards: BTreeMap<usize, Bytes>,
    first: Instant,
    last: Instant,
    asked: Option<Instant>,
    /// Pedaços que não vieram na primeira vez.
    missed: usize,
}

#[derive(Debug, PartialEq)]
pub enum Event {
    Ready(Frame),
    /// Reenvie estes pedaços deste quadro; lista vazia pede todos.
    Ask(u32, Vec<u16>),
    /// Perdeu-se algo de vez: só um quadro-chave recomeça.
    NeedKey,
}

pub struct Assembler {
    next: u32,
    parts: BTreeMap<u32, Partial>,
    wait_key: bool,
    key_asked: Option<Instant>,
    /// Pedaços recebidos e esperados desde a última leitura.
    seen: (u32, u32),
}

impl Default for Assembler {
    fn default() -> Self {
        Assembler { next: 1, parts: BTreeMap::new(), wait_key: true, key_asked: None, seen: (0, 0) }
    }
}

impl Assembler {
    pub fn push(&mut self, b: Bytes, now: Instant) {
        let Some(h) = b.first_chunk::<HEAD>() else { return };
        let u16_at = |i: usize| u16::from_le_bytes([h[i], h[i + 1]]) as usize;
        let u32_at = |i: usize| u32::from_le_bytes([h[i], h[i + 1], h[i + 2], h[i + 3]]);
        let (number, len, i, k, m, size) = (u32_at(2), u32_at(6) as usize, u16_at(12), u16_at(14), u16_at(16), b.len() - HEAD);
        if number < self.next && self.next - number < AHEAD {
            self.seen.0 += 1; // sobra de um quadro que já ficou pronto: não se perdeu
        }
        if number < self.next || number - self.next > AHEAD || k == 0 || i >= k + m || len > MAX_FRAME || size == 0 || len.div_ceil(size).max(1) != k {
            return;
        }
        let p = self.parts.entry(number).or_insert_with(|| Partial { kind: h[1], host_ms: u16_at(10) as f32 / 10.0, len, k, m, shards: BTreeMap::new(), first: now, last: now, asked: None, missed: 0 });
        if p.k == UNKNOWN {
            (p.kind, p.host_ms, p.len, p.k, p.m) = (h[1], u16_at(10) as f32 / 10.0, len, k, m);
        }
        // Todos os pedaços de um quadro têm de concordar entre si.
        if (p.k, p.m, p.len) != (k, m, len) || p.shards.values().next().is_some_and(|s| s.len() != size) {
            return;
        }
        p.last = now;
        p.shards.insert(i, b.slice(HEAD..));
    }

    /// Chame a cada pacote e a cada poucos milissegundos.
    pub fn poll(&mut self, rtt: Duration, now: Instant) -> Vec<Event> {
        let mut out = vec![];
        loop {
            // Um quadro-chave completo dispensa tudo o que vinha antes dele.
            if let Some(n) = self.parts.iter().filter(|(_, p)| p.kind == 2 && p.shards.len() >= p.k).map(|(n, _)| *n).next_back() {
                if self.wait_key || n > self.next {
                    self.parts = self.parts.split_off(&n);
                    self.next = n;
                    self.wait_key = false;
                    self.key_asked = None;
                }
            }
            let whole = !self.wait_key && self.parts.get(&self.next).is_some_and(|p| p.shards.len() >= p.k);
            if !whole {
                break;
            }
            let p = self.parts.remove(&self.next).unwrap();
            self.seen.0 += p.shards.len().saturating_sub(p.missed) as u32;
            self.seen.1 += (p.k + p.m) as u32;
            match p.join() {
                Some(data) => out.push(Event::Ready(Frame { kind: p.kind, number: self.next, host_ms: p.host_ms, data })),
                None => self.wait_key = true,
            }
            self.next += 1;
        }
        let newest = self.parts.keys().next_back().copied().unwrap_or(0);
        // O prazo cobre dois reenvios; além disso, melhor recomeçar que atrasar.
        let limit = Duration::from_millis(80).max(rtt * 3).min(Duration::from_millis(400));
        if !self.wait_key {
            let oldest = self.parts.values().map(|p| p.first).min();
            if oldest.is_some_and(|t| now - t > limit) {
                self.wait_key = true;
            }
        }
        for (n, p) in &mut self.parts {
            if p.shards.len() >= p.k || (self.wait_key && p.kind != 2) {
                continue;
            }
            // Só há falta se o resto já devia ter chegado.
            let quiet = now - p.last > Duration::from_millis(4) || *n < newest;
            let again = p.asked.is_none_or(|t| now - t > rtt + Duration::from_millis(10));
            if quiet && again {
                let first = p.asked.replace(now).is_none();
                let missing: Vec<u16> = if p.k == UNKNOWN { 0..0 } else { 0..p.k }.filter(|i| !p.shards.contains_key(i)).take(p.k.saturating_sub(p.shards.len())).map(|i| i as u16).collect();
                if first {
                    p.missed = missing.len();
                }
                out.push(Event::Ask(*n, missing));
            }
        }
        if !self.wait_key {
            // Quadros dos quais não chegou nem um pedaço.
            for n in (self.next..newest).filter(|n| !self.parts.contains_key(n)).collect::<Vec<_>>() {
                self.parts.insert(n, Partial { kind: 1, host_ms: 0.0, len: 0, k: UNKNOWN, m: 0, shards: BTreeMap::new(), first: now, last: now, asked: None, missed: 0 });
            }
        } else if self.key_asked.is_none_or(|t| now - t > rtt * 2 + Duration::from_millis(150)) {
            self.key_asked = Some(now);
            out.push(Event::NeedKey);
        }
        out
    }

    /// Parte dos pedaços que se perdeu desde a última chamada.
    pub fn loss(&mut self) -> f32 {
        let (got, all) = std::mem::take(&mut self.seen);
        if all == 0 { 0.0 } else { (1.0 - got as f32 / all as f32).max(0.0) }
    }
}

impl Partial {
    fn join(&self) -> Option<Vec<u8>> {
        let whole = self.shards.range(..self.k).count() == self.k;
        let fixed = if whole {
            BTreeMap::new()
        } else {
            let (o, r): (Vec<_>, Vec<_>) = self.shards.iter().map(|(i, s)| (*i, s)).partition(|(i, _)| *i < self.k);
            reed_solomon_simd::decode(self.k, self.m, o, r.into_iter().map(|(i, s)| (i - self.k, s))).ok()?
        };
        let mut data = Vec::with_capacity(self.len + 8192);
        for i in 0..self.k {
            data.extend_from_slice(self.shards.get(&i).map(|b| &b[..]).or_else(|| fixed.get(&i).map(|v| &v[..]))?);
        }
        data.truncate(self.len);
        Some(data)
    }
}

// ---- ritmo ----

/// Faz a conexão sair no ritmo que o app decide (veja `flow.rs`), em vez de frear a cada
/// pacote perdido. Quem cuida de não entupir a rede é o `Flow`.
#[derive(Debug, Clone)]
pub struct Pace(pub Arc<AtomicU64>);

/// Cada quadro sai bem mais rápido que a média, para chegar logo, mas não de uma vez só,
/// que é o que faz roteador doméstico derrubar pacotes.
const HURRY: u64 = 4;
/// Nem com a taxa no chão vale segurar um quadro mais que isto (bits por segundo).
const SLOWEST: u64 = 40_000_000;

impl Default for Pace {
    fn default() -> Self {
        Pace(Arc::new(AtomicU64::new(20_000_000)))
    }
}

impl ControllerFactory for Pace {
    fn build(self: Arc<Self>, _: Instant, _: u16) -> Box<dyn Controller> {
        Box::new((*self).clone())
    }
}

impl Controller for Pace {
    fn on_congestion_event(&mut self, _: Instant, _: Instant, _: bool, _: bool, _: u64, _: u64) {}
    fn on_mtu_update(&mut self, _: u16) {}
    fn window(&self) -> u64 {
        // Meio segundo de vídeo a caminho é o teto, em qualquer distância.
        (self.0.load(Relaxed) / 16).max(256 << 10)
    }
    fn metrics(&self) -> ControllerMetrics {
        let mut m = ControllerMetrics::default();
        m.congestion_window = self.window();
        m.pacing_rate = Some((self.0.load(Relaxed) * HURRY).max(SLOWEST) / 8);
        m
    }
    fn clone_box(&self) -> Box<dyn Controller> {
        Box::new(self.clone())
    }
    fn initial_window(&self) -> u64 {
        self.window()
    }
    fn into_any(self: Box<Self>) -> Box<dyn Any> {
        self
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Passa 1200 quadros por uma rede de 30 ms de ida e volta que perde `loss` dos pacotes.
    /// Devolve quadros entregues, reenvios pedidos, pedidos de quadro-chave e a pior espera.
    fn run(loss: f32) -> (usize, usize, usize, f64) {
        let mut seen = 0f32;
        let t0 = Instant::now();
        let at = |ms: f64| t0 + Duration::from_secs_f64(ms / 1000.0);
        let rtt = Duration::from_millis(30);
        let (mut tx, mut rx) = (Packer::default(), Assembler::default());
        let mut seed = 7u64;
        let mut lost = |p: f32| {
            seed = seed.wrapping_mul(6364136223846793005).wrapping_add(1442695040888963407);
            ((seed >> 40) as f32 / (1u64 << 24) as f32) < p
        };
        let mut wire: Vec<(f64, Bytes)> = vec![];
        let mut back: Vec<(f64, Event)> = vec![];
        let (mut n, mut key, mut got, mut asks, mut keys, mut worst) = (0u32, true, 0, 0, 0, 0f64);
        let mut born = BTreeMap::new();
        for ms in 0..20_100 {
            let now = ms as f64;
            for (_, e) in back.extract_if(.., |b| b.0 <= now) {
                match e {
                    Event::Ask(n, w) => wire.extend(tx.again(n, &w).into_iter().filter(|_| !lost(loss)).map(|b| (now + 15.0, b))),
                    _ => key = true,
                }
            }
            if ms % 1000 == 0 {
                tx.loss = tx.loss * 0.5 + rx.loss() * 0.5;
                seen = seen.max(if ms > 5000 { tx.loss } else { 0.0 });
            }
            if ms as f64 >= n as f64 * 16.667 && n < 1200 {
                n += 1;
                let f = Frame { kind: 1 + key as u8, number: n, host_ms: 6.0, data: (0..60_000 + n as usize).map(|i| (i as u32 * n) as u8).collect() };
                key = false;
                born.insert(n, now);
                wire.extend(tx.pack(&f, 1200, at(now)).into_iter().filter(|_| !lost(loss)).map(|b| (now + 15.0, b)));
            }
            for (_, b) in wire.extract_if(.., |w| w.0 <= now) {
                rx.push(b, at(now));
            }
            for e in rx.poll(rtt, at(now)) {
                match e {
                    Event::Ready(f) => {
                        assert_eq!(f.data.len(), 60_000 + f.number as usize);
                        assert!(f.data.iter().enumerate().all(|(i, b)| *b == (i as u32 * f.number) as u8), "quadro estragado");
                        worst = worst.max(now - born[&f.number] - 15.0);
                        got += 1;
                    }
                    e => {
                        if e == Event::NeedKey { keys += 1 } else { asks += 1 }
                        back.push((now + 15.0, e));
                    }
                }
            }
        }
        // A medida de perda decide a taxa: errar para mais estraga a imagem à toa.
        assert!((seen - loss).abs() < 0.03, "perda medida {seen}, real {loss}");
        (got, asks, keys, worst)
    }

    #[test]
    fn sem_perda_nada_e_pedido() {
        let (got, asks, _, worst) = run(0.0);
        assert_eq!((got, asks), (1200, 0));
        assert!(worst <= 1.0);
    }

    #[test]
    fn dois_por_cento_de_perda_quase_nao_se_nota() {
        let (got, asks, keys, worst) = run(0.02);
        println!("2%: {got} quadros, {asks} pedidos, {keys} chaves, pior espera {worst} ms");
        assert!(got >= 1195 && worst < 120.0);
        assert!(asks < 300);
    }

    #[test]
    fn dez_por_cento_de_perda_continua_andando() {
        let (got, asks, keys, worst) = run(0.10);
        println!("10%: {got} quadros, {asks} pedidos, {keys} chaves, pior espera {worst} ms");
        assert!(got > 1100 && worst < 250.0);
    }

    #[test]
    fn lixo_nao_derruba() {
        let (mut a, now) = (Assembler::default(), Instant::now());
        for n in 0..64 {
            a.push(vec![255u8; n].into(), now);
            a.push(vec![1u8; n].into(), now);
            a.push(vec![0u8; n].into(), now);
        }
        a.poll(Duration::ZERO, now);
    }
}
