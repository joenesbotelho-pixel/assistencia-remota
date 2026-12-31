//! Lado de quem compartilha: espera a conexão, pede licença, envia tela e som e aplica o controle.
use crate::flow::Flow;
use crate::input::Input;
use crate::pads::Pads;
use crate::p2p::{self, Link};
use crate::proto::{self, Control, Format, ToHost, ToViewer};
use crate::tunnel::{Frame, Pace, Packer, SOUND};
use crate::video::capture::{monitors, Capture, Grab, Monitor};
use crate::video::convert::Convert;
use crate::video::mode::Fitted;
use crate::video::encode::{Encoder, Settings};
use crate::video::{fit, Codec, Gpu};
use crate::audio;
use crate::clip::Clip;
use bytes::Bytes;
use iroh::endpoint::{Connection, RecvStream, SendStream};
use iroh::Endpoint;
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering::Relaxed};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::{mpsc, oneshot};
use tokio::task::JoinHandle;
use windows::Win32::Foundation::{POINT, RECT};
use windows::Win32::System::Power::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug)]
pub struct Options {
    pub name: String,
    pub size: (u32, u32),
    pub fps: u32,
    pub max_bits: u32,
    pub sound: bool,
    /// Pôr o monitor na resolução de quem assiste.
    pub adapt: bool,
}

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Opening,
    Waiting,
    /// Alguém com o link pede para entrar.
    Asking(String),
    Connected(String),
    Failed(String),
}

#[derive(Default)]
pub struct Shared {
    pub phase: Mutex<Phase>,
    pub link: Mutex<Option<Link>>,
    pub offline: AtomicBool,
    /// Linha com o que está sendo enviado.
    pub info: Mutex<String>,
    pub control: AtomicBool,
    pub clip: AtomicBool,
    /// Teclas recebidas, para os testes.
    pub keys: AtomicUsize,
    pub monitor: AtomicUsize,
    answer: Mutex<Option<oneshot::Sender<bool>>>,
    current: Mutex<Option<Connection>>,
    busy: AtomicBool,
}

impl Shared {
    pub fn answer(&self, yes: bool) {
        if let Some(a) = self.answer.lock().unwrap().take() {
            let _ = a.send(yes);
        }
    }

    /// Desliga quem está vendo; o link continua valendo.
    pub fn kick(&self) {
        if let Some(c) = self.current.lock().unwrap().take() {
            c.close(1u32.into(), "O compartilhamento foi encerrado.".as_bytes());
        }
    }

    fn set(&self, p: Phase) {
        *self.phase.lock().unwrap() = p;
    }
}

pub struct Host {
    pub shared: Arc<Shared>,
    task: JoinHandle<()>,
    ep: Arc<Mutex<Option<Endpoint>>>,
    rt: Handle,
}

impl Host {
    pub fn start(rt: &Handle, o: Options, control: bool, clip: bool, monitor: usize) -> Host {
        let shared = Arc::new(Shared { control: control.into(), clip: clip.into(), monitor: monitor.into(), ..Default::default() });
        let slot = Arc::new(Mutex::new(None));
        let (sh, keep) = (shared.clone(), slot.clone());
        let task = rt.spawn(async move {
            let pace = Pace::default();
            let (ep, online) = match p2p::host(pace.clone()).await {
                Ok(e) => e,
                Err(e) => return sh.set(Phase::Failed(e)),
            };
            *keep.lock().unwrap() = Some(ep.clone());
            let link = Link { pc: ep.id(), senha: p2p::new_password() };
            sh.offline.store(!online, Relaxed);
            *sh.link.lock().unwrap() = Some(link.clone());
            sh.set(Phase::Waiting);
            while let Some(incoming) = ep.accept().await {
                let (sh, o, senha, pace) = (sh.clone(), o.clone(), link.senha.clone(), pace.clone());
                tokio::spawn(async move {
                    if let Ok(conn) = incoming.await {
                        greet(conn, &sh, o, &senha, pace).await;
                    }
                });
            }
        });
        Host { shared, task, ep: slot, rt: rt.clone() }
    }
}

impl Drop for Host {
    fn drop(&mut self) {
        self.shared.kick();
        self.shared.answer(false);
        self.task.abort();
        if let Some(ep) = self.ep.lock().unwrap().take() {
            self.rt.spawn(async move { ep.close().await });
        }
    }
}

async fn greet(conn: Connection, sh: &Arc<Shared>, o: Options, senha: &str, pace: Pace) {
    let hello = async {
        let (tx, mut rx) = conn.accept_bi().await.ok()?;
        match proto::read_control::<ToHost>(&mut rx).await? {
            Control::Msg(ToHost::Hello { senha, name, accepts, screen }) => Some((tx, rx, senha, name, (accepts, screen))),
            _ => None,
        }
    };
    let Ok(Some((mut tx, rx, got, name, able))) = tokio::time::timeout(Duration::from_secs(10), hello).await else { return };
    let refuse = |why: &str| proto::json(&ToViewer::Refused(why.into()));
    // Compara tudo sempre, para o tempo de resposta não dar pistas.
    let same = got.len() == senha.len() && got.bytes().zip(senha.bytes()).fold(0, |d, (a, b)| d | (a ^ b)) == 0;
    let why = if !same {
        Some("Esse link não vale mais. Peça um novo.")
    } else if sh.busy.swap(true, Relaxed) {
        Some("Já há alguém conectado a este computador.")
    } else {
        None
    };
    if let Some(why) = why {
        let _ = proto::write(&mut tx, &refuse(why)).await;
        let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
        return;
    }
    // O nome vem de fora: sem quebras de linha nem textos enormes na tela de permissão.
    let name: String = name.chars().filter(|c| !c.is_control()).take(40).collect();
    let (ask, answer) = oneshot::channel();
    *sh.answer.lock().unwrap() = Some(ask);
    sh.set(Phase::Asking(name.clone()));
    let yes = tokio::select! {
        a = answer => a.unwrap_or(false),
        _ = conn.closed() => false,
        _ = tokio::time::sleep(Duration::from_secs(90)) => false,
    };
    if yes {
        *sh.current.lock().unwrap() = Some(conn.clone());
        sh.set(Phase::Connected(name));
        serve(&conn, sh, o, tx, rx, able, pace).await;
        sh.current.lock().unwrap().take();
        conn.close(1u32.into(), "O compartilhamento foi encerrado.".as_bytes());
    } else {
        let _ = proto::write(&mut tx, &refuse("O pedido não foi aceito.")).await;
        let _ = tokio::time::timeout(Duration::from_secs(3), conn.closed()).await;
    }
    sh.info.lock().unwrap().clear();
    sh.answer.lock().unwrap().take();
    sh.set(Phase::Waiting);
    sh.busy.store(false, Relaxed);
}

/// O que as threads de uma sessão dividem.
struct Session {
    conn: Connection,
    shared: Arc<Shared>,
    out: mpsc::UnboundedSender<Vec<u8>>,
    flow: Mutex<Flow>,
    packer: Mutex<Packer>,
    screen: Arc<Mutex<RECT>>,
    moved: crate::input::Moved,
    need_key: AtomicBool,
    slow: AtomicBool,
    pace: Pace,
}

async fn serve(conn: &Connection, sh: &Arc<Shared>, o: Options, mut tx: SendStream, mut rx: RecvStream, (accepts, screen): (Vec<Codec>, (u32, u32)), pace: Pace) {
    let pads = Pads::open();
    let (out, mut queue) = mpsc::unbounded_channel::<Vec<u8>>();
    let _ = out.send(proto::json(&ToViewer::Welcome { name: o.name.clone(), pads: Some(pads.is_some()) }));
    let writer = tokio::spawn(async move {
        while let Some(m) = queue.recv().await {
            if proto::write(&mut tx, &m).await.is_none() {
                return;
            }
        }
    });
    let s = Arc::new(Session {
        conn: conn.clone(),
        shared: sh.clone(),
        out,
        flow: Mutex::new(Flow::new(o.max_bits, Instant::now())),
        packer: Mutex::default(),
        screen: Arc::default(),
        moved: Arc::default(),
        need_key: AtomicBool::new(true),
        slow: AtomicBool::new(false),
        pace,
    });
    let (keys, events) = std::sync::mpsc::channel::<ToHost>();
    let (c, sh2) = (s.out.clone(), sh.clone());
    let clip = Clip::watch(move |t| {
        if sh2.clip.load(Relaxed) {
            let _ = c.send(proto::json(&ToViewer::Clip(t)));
        }
    });
    let (place, moved) = (s.screen.clone(), s.moved.clone());
    std::thread::spawn(move || {
        let mut i = Input::new(place, moved);
        events.iter().for_each(|e| i.apply(&e));
    });
    // Ligar um controle demora: em thread própria, para o mouse não esperar.
    let (to_pads, events) = std::sync::mpsc::channel::<ToHost>();
    if let Some(mut p) = pads {
        let c = s.out.clone();
        std::thread::spawn(move || {
            let buzz = Arc::new(move |id, big, small| drop(c.send(proto::json(&ToViewer::Rumble(id, big, small)))));
            events.iter().for_each(|e| p.apply(&e, &buzz));
        });
    }
    let sound = o.sound;
    let (v, a) = (s.clone(), conn.clone());
    std::thread::spawn(move || video(&v, &o, &accepts, screen));
    if sound {
        std::thread::spawn(move || {
            let c = a.clone();
            let stream = audio::capture(move |p| {
                let _ = c.send_datagram([&[SOUND], &p[..]].concat().into());
            });
            match stream {
                Ok(_keep) => {
                    while a.close_reason().is_none() {
                        std::thread::sleep(Duration::from_millis(200));
                    }
                }
                Err(e) => eprintln!("som: {e}"),
            }
        });
    }
    let mut allowed = true;
    while let Some(Control::Msg(m)) = proto::read_control::<ToHost>(&mut rx).await {
        let now = Instant::now();
        match m {
            ToHost::Got(n) => s.flow.lock().unwrap().got(n, now),
            ToHost::Ask(n, which) => {
                for b in s.packer.lock().unwrap().again(n, &which) {
                    let _ = conn.send_datagram(b);
                }
            }
            ToHost::Loss(l) if l.is_finite() => {
                let l = l.clamp(0.0, 1.0);
                let mut p = s.packer.lock().unwrap();
                p.loss = p.loss * 0.5 + l * 0.5;
                s.flow.lock().unwrap().lost(l, now);
            }
            ToHost::NeedKey => {
                s.flow.lock().unwrap().forget();
                s.need_key.store(true, Relaxed);
            }
            ToHost::NextMonitor => {
                let n = monitors().len().max(1);
                sh.monitor.store((sh.monitor.load(Relaxed) + 1) % n, Relaxed);
            }
            ToHost::Clip(t) => {
                if sh.clip.load(Relaxed) {
                    clip.set(t);
                }
            }
            ToHost::Slow => s.slow.store(true, Relaxed),
            ToHost::Hello { .. } => {}
            m => {
                #[cfg(debug_assertions)]
                if std::env::var_os("VER_ENTRADA").is_some() {
                    println!("chegou: {m:?}");
                }
                if matches!(m, ToHost::Key(..)) {
                    sh.keys.fetch_add(1, Relaxed);
                }
                let now_allowed = sh.control.load(Relaxed);
                if allowed && !now_allowed {
                    let _ = keys.send(ToHost::ReleaseAll);
                    let _ = to_pads.send(ToHost::ReleaseAll);
                }
                allowed = now_allowed;
                if allowed {
                    let to = if matches!(m, ToHost::Pad(_) | ToHost::PadGone(_)) { &to_pads } else { &keys };
                    let _ = to.send(m);
                }
            }
        }
    }
    writer.abort();
}

/// Captura, codifica e envia até a conexão fechar.
fn video(s: &Session, o: &Options, accepts: &[Codec], screen: (u32, u32)) {
    let _smooth = crate::Smooth::new();
    // SAFETY: pede ao Windows para não apagar a tela; vale só para esta thread.
    unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_DISPLAY_REQUIRED | ES_SYSTEM_REQUIRED) };
    let mut st = Stream { number: 0, bad: vec![], max: o.size, screen, visible: true, hidden_since: None, seen: (0, 0), shape: None };
    // Monitor já ajustado à tela de quem assiste; ao sair daqui, volta ao que era.
    let mut fitted: Option<(usize, Option<Fitted>)> = None;
    while s.conn.close_reason().is_none() {
        let list = monitors();
        let index = s.shared.monitor.load(Relaxed);
        let Some(m) = list.get(index).or(list.first()) else {
            std::thread::sleep(Duration::from_millis(500));
            continue;
        };
        if o.adapt && fitted.as_ref().is_none_or(|f| f.0 != index) {
            drop(fitted.take()); // o monitor anterior volta antes de mexer no próximo
            let f = Fitted::new(m, screen);
            let changed = f.is_some();
            fitted = Some((index, f));
            if changed {
                std::thread::sleep(Duration::from_millis(300));
                continue;
            }
        }
        *s.screen.lock().unwrap() = m.rect;
        // Troca de resolução, bloqueio e o aviso do Windows de administrador derrubam a
        // captura por um instante: recomeça até voltar.
        if let Err(e) = st.run(s, o, accepts, m, index) {
            eprintln!("vídeo: {}", e.message());
            *s.shared.info.lock().unwrap() = format!("Imagem em pausa: {}", e.message());
            std::thread::sleep(Duration::from_millis(250));
        }
    }
}

struct Stream {
    number: u32,
    /// Codificadores que falharam nesta sessão.
    bad: Vec<&'static str>,
    max: (u32, u32),
    /// Tela de quem assiste: mais pontos que ela mostra seriam só atraso.
    screen: (u32, u32),
    visible: bool,
    hidden_since: Option<Instant>,
    /// Último desenho do ponteiro enviado.
    shape: Option<crate::video::capture::Pointer>,
    /// Última posição do ponteiro.
    seen: (i32, i32),
}

/// Depois que a tela para, repete a imagem algumas vezes para ela ganhar nitidez.
const POLISH: u32 = 15;

impl Stream {
    fn run(&mut self, s: &Session, o: &Options, accepts: &[Codec], m: &Monitor, index: usize) -> windows::core::Result<()> {
        let gpu = Gpu::new(Some(&m.adapter))?;
        let mut cap = Capture::new(&gpu, m)?;
        let (mut w, mut h) = fit(cap.w, cap.h, self.max);
        if self.screen.0 >= 640 && self.screen.1 >= 480 {
            (w, h) = fit(w, h, self.screen);
        }
        let bits = s.flow.lock().unwrap().bits();
        let mut enc = Encoder::best(&gpu, accepts, &self.bad, &Settings { w, h, fps: o.fps, bitrate: bits })?;
        let conv = Convert::new(&gpu, (cap.w, cap.h), (enc.w, enc.h), true)?;
        conv.rotate(cap.rotation);
        let format = Format { codec: enc.codec, w: enc.w, h: enc.h, screen: (cap.w, cap.h), name: enc.name.clone() };
        s.need_key.store(true, Relaxed);
        let step = Duration::from_secs_f64(1.0 / o.fps as f64);
        let mut due = Instant::now();
        let (mut have, mut polish, mut pending) = (false, 0, false);
        let (mut slow, mut second, mut frames, mut bytes) = (0u32, Instant::now(), 0u32, 0usize);
        while s.conn.close_reason().is_none() && s.shared.monitor.load(Relaxed) == index {
            // Um programa pode atualizar a tela mais vezes que o monitor mostra.
            std::thread::sleep(due.saturating_duration_since(Instant::now()));
            self.pointer(s);
            let wait = if polish > 0 || pending { step } else { Duration::from_millis(50) };
            // O Windows repete o desenho mesmo sem ele mudar.
            let shape = &mut self.shape;
            let grab = cap.next(wait, |p| {
                if shape.as_ref() != Some(&p) {
                    let _ = s.out.send(proto::pointer(&p));
                    *shape = Some(p);
                }
            });
            match grab {
                Grab::Lost => return Ok(()),
                Grab::Frame => (have, polish, pending) = (true, POLISH, true),
                Grab::Nothing => {}
            }
            let born = Instant::now();
            if second.elapsed() >= Duration::from_secs(1) {
                let t = second.elapsed().as_secs_f64();
                *s.shared.info.lock().unwrap() = format!("{}×{} · {:.0} qps · {:.1} de {:.0} Mbps · {}", enc.w, enc.h, frames as f64 / t, bytes as f64 * 8.0 / t / 1e6, enc.bitrate as f64 / 1e6, enc.name);
                (second, frames, bytes) = (born, 0, 0);
            }
            let need = s.need_key.load(Relaxed);
            if !have || (!pending && polish == 0 && !need) {
                continue;
            }
            let (full, want) = {
                let f = s.flow.lock().unwrap();
                (f.full(born), f.bits())
            };
            if full {
                pending = true;
                std::thread::sleep(Duration::from_millis(2));
                continue;
            }
            // Mudar a taxa pode reabrir o codificador, então só em passos que valham a pena.
            let mut key = s.need_key.swap(false, Relaxed);
            if (want as f64 / enc.bitrate as f64 - 1.0).abs() > 0.2 {
                key |= enc.set_bitrate(want)?;
                s.pace.0.store(want as u64, Relaxed);
            }
            if !pending {
                polish = polish.saturating_sub(1);
            }
            pending = false;
            due = (due + step).max(born - step / 2);
            conv.run(&cap.image, 0, &enc.canvas()?, None, None)?;
            let mut sent = 0;
            let r = enc.encode(key, born, |p| {
                self.number += 1;
                let data = if p.key { proto::with_format(&format, &p.data) } else { p.data };
                sent += data.len();
                let f = Frame { kind: 1 + p.key as u8, number: self.number, host_ms: p.born.elapsed().as_secs_f32() * 1000.0, data };
                let now = Instant::now();
                s.flow.lock().unwrap().sent(self.number, now);
                let max = s.conn.max_datagram_size().unwrap_or(1200);
                let parts: Vec<Bytes> = s.packer.lock().unwrap().pack(&f, max, now);
                for b in parts {
                    let _ = s.conn.send_datagram(b);
                }
            });
            if let Err(e) = r {
                self.bad.push(enc.choice);
                return Err(e);
            }
            frames += 1;
            bytes += sent;
            // Se este PC não acompanha, menos pontos na tela é melhor que atraso.
            slow = if born.elapsed() > step.mul_f64(1.15) { slow + 1 } else { slow.saturating_sub(1) };
            let far = s.slow.swap(false, Relaxed);
            if (slow > o.fps || far) && enc.h > 540 {
                self.max = fit(enc.w, enc.h, (enc.w * 3 / 4, enc.h * 3 / 4));
                return Ok(());
            }
        }
        Ok(())
    }

    /// Avisa quando um jogo esconde o ponteiro, para o mouse do outro lado virar "mira".
    fn pointer(&mut self, s: &Session) {
        let mut c = CURSORINFO { cbSize: size_of::<CURSORINFO>() as u32, ptScreenPos: POINT::default(), ..Default::default() };
        // SAFETY: estrutura local com o tamanho informado.
        if unsafe { GetCursorInfo(&mut c) }.is_err() {
            return;
        }
        // Se não fomos nós que o levamos para lá, foi a pessoa daqui: mostra ao outro lado.
        let ours = s.moved.lock().unwrap().is_some_and(|t| t.elapsed() < Duration::from_millis(150));
        let (at, r) = ((c.ptScreenPos.x, c.ptScreenPos.y), *s.screen.lock().unwrap());
        let inside = at.0 >= r.left && at.0 < r.right && at.1 >= r.top && at.1 < r.bottom;
        if at != self.seen && inside {
            self.seen = at;
            if !ours {
                let part = |v: i32, a: i32, b: i32| (v - a) as f32 / (b - a - 1).max(1) as f32;
                let _ = s.out.send(proto::json(&ToViewer::PointerAt(part(at.0, r.left, r.right), part(at.1, r.top, r.bottom))));
            }
        }
        let shown = c.flags.0 & CURSOR_SHOWING.0 != 0;
        // Alguns programas o escondem por um instante; só vale se durar.
        let hidden = !shown && self.hidden_since.get_or_insert_with(Instant::now).elapsed() > Duration::from_millis(150);
        if shown {
            self.hidden_since = None;
        }
        if self.visible == hidden {
            self.visible = !hidden;
            let _ = s.out.send(proto::json(&ToViewer::PointerVisible(self.visible)));
        }
    }
}
