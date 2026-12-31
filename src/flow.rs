//! Controle de fila. Atraso em transmissão ao vivo é, quase sempre, quadro esperando a vez
//! na rede. Aqui medimos quanto cada quadro demora a ser confirmado: se passa do normal,
//! a taxa cai; se a fila cresce demais, pulamos quadros *antes* de codificar, o que não
//! estraga os seguintes.
use std::collections::VecDeque;
use std::time::{Duration, Instant};

const MIN_BITS: f64 = 1_500_000.0;
/// Fila aceitável antes de baixar a taxa.
const HIGH: f64 = 0.030;

pub struct Flow {
    waiting: VecDeque<(u32, Instant)>,
    /// Menor demora vista em cada um dos últimos períodos: é a rede sem fila.
    floor: [f64; 2],
    floor_at: Instant,
    queue: f64,
    bits: f64,
    max: f64,
    changed: Instant,
}

impl Flow {
    pub fn new(max_bits: u32, now: Instant) -> Flow {
        let max = max_bits as f64;
        Flow { waiting: VecDeque::new(), floor: [f64::MAX; 2], floor_at: now, queue: 0.0, bits: max.min(20e6), max, changed: now }
    }

    pub fn sent(&mut self, n: u32, now: Instant) {
        self.waiting.push_back((n, now));
    }

    pub fn got(&mut self, n: u32, now: Instant) {
        let mut at = None;
        while self.waiting.front().is_some_and(|w| w.0 <= n) {
            at = self.waiting.pop_front().map(|w| w.1);
        }
        let Some(at) = at else { return };
        let took = (now - at).as_secs_f64();
        if now - self.floor_at > Duration::from_secs(10) {
            (self.floor, self.floor_at) = ([took, self.floor[0]], now);
        }
        self.floor[0] = self.floor[0].min(took);
        self.queue += (took - self.base() - self.queue) * 0.2;
        let since = now - self.changed;
        if self.queue > HIGH && since > Duration::from_millis(400) {
            self.bits = (self.bits * 0.7).max(MIN_BITS);
            self.changed = now;
        } else if self.queue < HIGH / 2.0 && since > Duration::from_secs(2) {
            self.bits = (self.bits * 1.12).min(self.max);
            self.changed = now;
        }
    }

    /// Perda alta sem fila também é sinal de rede no limite.
    pub fn lost(&mut self, part: f32, now: Instant) {
        if part > 0.06 && now - self.changed > Duration::from_millis(400) {
            self.bits = (self.bits * 0.8).max(MIN_BITS);
            self.changed = now;
        }
    }

    /// Quadros antigos que ninguém vai confirmar: quem recebe já os abandonou.
    pub fn forget(&mut self) {
        self.waiting.clear();
    }

    fn base(&self) -> f64 {
        self.floor[0].min(self.floor[1])
    }

    /// Há quadros demais a caminho: o próximo só aumentaria o atraso.
    pub fn full(&self, now: Instant) -> bool {
        let base = if self.base() == f64::MAX { 0.5 } else { self.base() };
        self.waiting.front().is_some_and(|w| (now - w.1).as_secs_f64() > base + 0.08)
    }

    pub fn bits(&self) -> u32 {
        self.bits as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Rede simulada: 10 ms de ida e volta e `link` bits por segundo. Devolve a taxa final,
    /// a pior espera depois de acomodar e quantos quadros foram pulados.
    fn run(max: u32, link: f64) -> (u32, f64, u32) {
        let t0 = Instant::now();
        let at = |s: f64| t0 + Duration::from_secs_f64(s);
        let mut f = Flow::new(max, t0);
        let (mut busy, mut acks, mut worst, mut skipped) = (0.0f64, VecDeque::new(), 0.0f64, 0);
        for i in 0..3600u32 {
            let now = i as f64 / 60.0;
            while acks.front().is_some_and(|a: &(u32, f64)| a.1 <= now) {
                let (n, t) = acks.pop_front().unwrap();
                f.got(n, at(t));
            }
            if f.full(at(now)) {
                skipped += 1;
                continue;
            }
            busy = busy.max(now) + f.bits() as f64 / 60.0 / link;
            f.sent(i, at(now));
            acks.push_back((i, busy + 0.010));
            if now > 20.0 {
                worst = worst.max(busy - now);
            }
        }
        (f.bits(), worst, skipped)
    }

    #[test]
    fn rede_boa_usa_o_maximo() {
        let (bits, worst, skipped) = run(40_000_000, 200e6);
        assert_eq!((bits, skipped), (40_000_000, 0));
        assert!(worst < 0.01);
    }

    #[test]
    fn rede_ruim_baixa_a_taxa_e_nao_acumula() {
        let (bits, worst, _) = run(40_000_000, 8e6);
        assert!((2_000_000..11_000_000).contains(&bits), "{bits}");
        assert!(worst < 0.15, "{worst}");
    }
}
