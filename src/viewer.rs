//! Lado de quem assiste: recebe, decodifica, mostra numa janela própria e envia mouse e teclado.
//! A janela é do Windows, sem a biblioteca de interface: a imagem vai do decodificador à
//! tela sem sair da placa e sem esperar a atualização do monitor.
use crate::audio::Player;
use crate::bar::{Action, Bar, Button};
use crate::clip::Clip;
use crate::p2p::{self, Link};
use crate::proto::{self, Control, Format, ToHost, ToViewer};
use crate::tunnel::{Assembler, Event, Frame, SOUND, VIDEO};
use crate::video::capture::Pointer;
use crate::video::convert::Convert;
use crate::video::decode::{accepts, Decoder};
use crate::video::{fail, Codec, Free, Gpu};
use iroh::endpoint::{Connection, ConnectionError};
use std::cell::{Cell, RefCell};
use std::collections::HashSet;
use std::sync::atomic::{AtomicBool, AtomicIsize, Ordering::Relaxed};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use tokio::runtime::Handle;
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;
use windows::core::{w, Interface, Result, BOOL, HSTRING};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Input::*;
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Debug, PartialEq, Default)]
pub enum Phase {
    #[default]
    Connecting,
    /// Falta a outra pessoa aceitar.
    Asking,
    Watching(String),
    Ended(String),
}

#[derive(Default)]
pub struct Shared {
    pub phase: Mutex<Phase>,
    pub info: Mutex<String>,
    /// Quadros mostrados, para os testes.
    pub shown: AtomicIsize,
}

pub struct Viewer {
    pub shared: Arc<Shared>,
    task: JoinHandle<()>,
    conn: Arc<Mutex<Option<Connection>>>,
}

impl Viewer {
    pub fn start(rt: &Handle, link: Link, name: String) -> Viewer {
        let (shared, conn) = (Arc::<Shared>::default(), Arc::<Mutex<Option<Connection>>>::default());
        let (sh, slot) = (shared.clone(), conn.clone());
        let task = rt.spawn(async move {
            let why = session(&sh, &slot, link, name).await.unwrap_or_else(|e| e);
            *sh.phase.lock().unwrap() = Phase::Ended(why);
        });
        Viewer { shared, task, conn }
    }
}

impl Drop for Viewer {
    fn drop(&mut self) {
        if let Some(c) = self.conn.lock().unwrap().take() {
            c.close(0u32.into(), b"");
        }
        self.task.abort();
    }
}

enum ToScreen {
    Frame(Frame, Instant),
    Redraw,
}

/// O que a janela, o desenho e a rede dividem.
struct Link2 {
    out: UnboundedSender<ToHost>,
    conn: Connection,
    window: AtomicIsize,
    /// O jogo do outro lado tomou o mouse.
    grabbed: AtomicBool,
    pointer: Mutex<Option<Pointer>>,
    /// Onde a pessoa do outro lado pôs o ponteiro.
    theirs: Mutex<Option<(f32, f32)>>,
    /// Tamanho da imagem, para achar as faixas pretas.
    picture: Mutex<(u32, u32)>,
    /// Tamanho da tela remota, que dá a escala do ponteiro.
    remote: Mutex<(u32, u32)>,
    /// A pessoa quer dividir a área de transferência.
    clip: AtomicBool,
    title: Mutex<String>,
}

impl Link2 {
    fn post(&self, msg: u32) {
        let h = self.window.load(Relaxed);
        if h != 0 {
            // SAFETY: se a janela já fechou, o Windows só devolve erro.
            unsafe {
                let _ = PostMessageW(Some(HWND(h as _)), msg, WPARAM(0), LPARAM(0));
            }
        }
    }
}

const GONE: &str = "A conexão caiu.";

async fn session(sh: &Arc<Shared>, slot: &Mutex<Option<Connection>>, link: Link, name: String) -> std::result::Result<String, String> {
    // A placa é testada antes: diz ao outro lado o que este PC consegue abrir.
    let codecs: Vec<Codec> = tokio::task::spawn_blocking(|| Gpu::new(None).map(|g| accepts(&g))).await.ok().and_then(|r| r.ok()).ok_or("A placa de vídeo deste computador não tem suporte a DirectX 11.")?;
    let (ep, conn) = p2p::join(link.pc).await?;
    *slot.lock().unwrap() = Some(conn.clone());
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| GONE)?;
    // A maior tela daqui: a janela pode ir para qualquer uma.
    let screen = crate::video::capture::monitors().iter().map(|m| ((m.rect.right - m.rect.left) as u32, (m.rect.bottom - m.rect.top) as u32)).max_by_key(|s| s.0 * s.1).unwrap_or_default();
    proto::write(&mut tx, &proto::json(&ToHost::Hello { senha: link.senha, name, accepts: codecs, screen })).await.ok_or(GONE)?;
    *sh.phase.lock().unwrap() = Phase::Asking;
    let who = match proto::read_control::<ToViewer>(&mut rx).await {
        Some(Control::Msg(ToViewer::Welcome { name })) => name,
        Some(Control::Msg(ToViewer::Refused(why))) => return Err(why),
        _ => return Err(GONE.into()),
    };
    *sh.phase.lock().unwrap() = Phase::Watching(who.clone());

    let (out, queue) = unbounded_channel();
    let l = Arc::new(Link2 {
        out,
        conn: conn.clone(),
        window: AtomicIsize::new(0),
        grabbed: AtomicBool::new(false),
        pointer: Mutex::default(),
        theirs: Mutex::default(),
        picture: Mutex::new((16, 9)),
        remote: Mutex::default(),
        clip: AtomicBool::new(true),
        title: Mutex::new(who.clone()),
    });
    let writer = tokio::spawn(write_all(tx, queue));
    let (screen, frames) = channel();
    let (l2, sh2, who2, s2) = (l.clone(), sh.clone(), who, screen.clone());
    std::thread::spawn(move || {
        if let Err(e) = window(&l2, &sh2, &who2, s2, frames) {
            eprintln!("janela: {}", e.message());
        }
        l2.conn.close(0u32.into(), b"");
    });
    let sound = sound_thread(conn.clone());
    let l4 = l.clone();
    let clip = Clip::watch(move |t| {
        if l4.clip.load(Relaxed) {
            let _ = l4.out.send(ToHost::Clip(t));
        }
    });
    let l3 = l.clone();
    let control = tokio::spawn(async move {
        while let Some(m) = proto::read_control::<ToViewer>(&mut rx).await {
            match m {
                Control::Msg(ToViewer::PointerVisible(v)) => {
                    l3.grabbed.store(!v, Relaxed);
                    l3.post(WM_MODE);
                }
                Control::Msg(ToViewer::PointerAt(x, y)) if x.is_finite() && y.is_finite() => {
                    *l3.theirs.lock().unwrap() = Some((x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)));
                    l3.post(WM_THEIRS);
                }
                Control::Msg(ToViewer::Clip(t)) if l3.clip.load(Relaxed) => clip.set(t),
                Control::Pointer(p) => {
                    *l3.pointer.lock().unwrap() = Some(p);
                    l3.post(WM_POINTER_SHAPE);
                }
                _ => {}
            }
        }
    });
    let why = receive(&conn, &l, &screen, &sound).await;
    control.abort();
    writer.abort();
    l.post(WM_CLOSE);
    ep.close().await;
    Ok(match why {
        ConnectionError::ApplicationClosed(c) if !c.reason.is_empty() => String::from_utf8_lossy(&c.reason).into_owned(),
        ConnectionError::LocallyClosed => "Você encerrou a sessão.".into(),
        _ => GONE.into(),
    })
}

async fn receive(conn: &Connection, l: &Link2, screen: &Sender<ToScreen>, sound: &Sender<Vec<u8>>) -> ConnectionError {
    let mut a = Assembler::default();
    let mut tick = tokio::time::interval(Duration::from_millis(4));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut second = Instant::now();
    loop {
        tokio::select! {
            d = conn.read_datagram() => match d {
                Ok(b) if b.first() == Some(&VIDEO) => a.push(b, Instant::now()),
                Ok(b) => {
                    if b.first() == Some(&SOUND) {
                        let _ = sound.send(b[1..].to_vec());
                    }
                    continue;
                }
                Err(e) => return e,
            },
            _ = tick.tick() => {}
        }
        let now = Instant::now();
        for e in a.poll(p2p::path(conn).0, now) {
            let _ = match e {
                // Confirmado só depois de decodificar: um PC lento também conta como fila.
                Event::Ready(f) => {
                    let _ = screen.send(ToScreen::Frame(f, now));
                    Ok(())
                }
                Event::Ask(n, which) => l.out.send(ToHost::Ask(n, which)),
                Event::NeedKey => l.out.send(ToHost::NeedKey),
            };
        }
        if second.elapsed() > Duration::from_secs(1) {
            second = now;
            let _ = l.out.send(ToHost::Loss(a.loss()));
        }
    }
}

/// Junta os movimentos que se acumularam: um mouse de 1000 Hz não pode formar fila.
async fn write_all(mut tx: iroh::endpoint::SendStream, mut rx: UnboundedReceiver<ToHost>) {
    let mut batch = vec![];
    while rx.recv_many(&mut batch, 256).await > 0 {
        let mut merged: Vec<ToHost> = vec![];
        for m in batch.drain(..) {
            match (merged.last_mut(), &m) {
                (Some(ToHost::Move(x, y)), ToHost::Move(a, b)) => (*x, *y) = (*a, *b),
                (Some(ToHost::Slide(x, y)), ToHost::Slide(a, b)) => (*x, *y) = (*x + a, *y + b),
                _ => merged.push(m),
            }
        }
        let bytes: Vec<u8> = merged.iter().flat_map(proto::json).collect();
        if proto::write(&mut tx, &bytes).await.is_none() {
            return;
        }
    }
}

fn sound_thread(conn: Connection) -> Sender<Vec<u8>> {
    let (tx, rx) = channel::<Vec<u8>>();
    std::thread::spawn(move || {
        // O aparelho só é aberto se chegar som.
        let Ok(first) = rx.recv() else { return };
        match Player::open() {
            Ok((mut p, _keep)) => {
                p.push(&first);
                while conn.close_reason().is_none() {
                    if let Ok(b) = rx.recv_timeout(Duration::from_millis(200)) {
                        p.push(&b);
                    }
                }
            }
            Err(e) => eprintln!("som: {e}"),
        }
    });
    tx
}

// ---- desenho ----

struct Screen {
    gpu: Gpu,
    chain: IDXGISwapChain1,
    hwnd: HWND,
    size: (u32, u32),
    tearing: bool,
    /// Último quadro, para redesenhar quando a janela muda e a tela remota está parada.
    last: Option<(ID3D11Texture2D, u32, u32)>,
    conv: Option<(Convert, [u32; 4])>,
}

impl Screen {
    fn new(gpu: Gpu, hwnd: HWND) -> Result<Screen> {
        // SAFETY: a janela vive mais que o desenho; veja o fim de `window`.
        unsafe {
            let dxgi: IDXGIDevice = gpu.dev.cast()?;
            let f: IDXGIFactory5 = dxgi.GetAdapter()?.GetParent()?;
            let mut t = BOOL(0);
            let _ = f.CheckFeatureSupport(DXGI_FEATURE_PRESENT_ALLOW_TEARING, &mut t as *mut _ as _, 4);
            let size = client(hwnd);
            let d = DXGI_SWAP_CHAIN_DESC1 {
                Width: size.0,
                Height: size.1,
                Format: DXGI_FORMAT_B8G8R8A8_UNORM,
                SampleDesc: DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
                BufferUsage: DXGI_USAGE_RENDER_TARGET_OUTPUT,
                BufferCount: 2,
                SwapEffect: DXGI_SWAP_EFFECT_FLIP_DISCARD,
                Flags: if t.as_bool() { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING.0 as u32 } else { 0 },
                ..Default::default()
            };
            let chain = f.CreateSwapChainForHwnd(&gpu.dev, hwnd, &d, None, None)?;
            let _ = f.MakeWindowAssociation(hwnd, DXGI_MWA_NO_ALT_ENTER | DXGI_MWA_NO_WINDOW_CHANGES);
            Ok(Screen { gpu, chain, hwnd, size, tearing: t.as_bool(), last: None, conv: None })
        }
    }

    /// Guarda o quadro: a textura do decodificador será reaproveitada por ele.
    fn keep(&mut self, t: &ID3D11Texture2D, slice: u32, area: RECT) -> Result<()> {
        let (w, h) = (area.right as u32, area.bottom as u32);
        if !self.last.as_ref().is_some_and(|l| (l.1, l.2) == (w, h)) {
            self.last = Some((self.gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET)?, w, h));
        }
        let b = D3D11_BOX { left: 0, top: 0, front: 0, right: w, bottom: h, back: 1 };
        // SAFETY: as duas texturas são NV12 e o recorte cabe em ambas.
        unsafe { self.gpu.ctx.CopySubresourceRegion(&self.last.as_ref().unwrap().0, 0, 0, 0, 0, t, slice, Some(&b)) };
        Ok(())
    }

    fn draw(&mut self) -> Result<()> {
        let Some((t, w, h)) = &self.last else { return Ok(()) };
        // SAFETY: a imagem do fundo é solta antes de redimensionar.
        unsafe {
            let size = client(self.hwnd);
            let flag = if self.tearing { DXGI_SWAP_CHAIN_FLAG_ALLOW_TEARING } else { DXGI_SWAP_CHAIN_FLAG(0) };
            if size != self.size {
                self.gpu.ctx.ClearState();
                self.chain.ResizeBuffers(0, size.0, size.1, DXGI_FORMAT_UNKNOWN, flag)?;
                self.size = size;
            }
            let key = [*w, *h, size.0, size.1];
            if self.conv.as_ref().is_none_or(|c| c.1 != key) {
                self.conv = Some((Convert::new(&self.gpu, (*w, *h), size, false)?, key));
            }
            let back: ID3D11Texture2D = self.chain.GetBuffer(0)?;
            self.conv.as_ref().unwrap().0.run(t, 0, &back, None, Some(place((*w, *h), size)))?;
            // Mostra já, sem esperar o monitor: é a menor demora que o Windows permite.
            let how = if self.tearing { DXGI_PRESENT_ALLOW_TEARING } else { DXGI_PRESENT(0) };
            self.chain.Present(0, how).ok()
        }
    }
}

/// Espera a placa terminar, sem ocupar o processador.
struct Gate(ID3D11Query, ID3D11DeviceContext);

impl Gate {
    fn new(gpu: &Gpu) -> Result<Gate> {
        let mut q = None;
        // SAFETY: consulta de evento simples.
        unsafe { gpu.dev.CreateQuery(&D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 }, Some(&mut q))? };
        Ok(Gate(q.unwrap(), gpu.ctx.clone()))
    }

    fn wait(&self) {
        // SAFETY: a consulta pertence a este contexto.
        unsafe {
            self.1.End(&self.0);
            self.1.Flush();
            let (mut done, t) = (0i32, Instant::now());
            while t.elapsed() < Duration::from_millis(200) {
                let _ = self.1.GetData(&self.0, Some(&mut done as *mut _ as _), 4, 0);
                if done != 0 {
                    return;
                }
                std::thread::sleep(Duration::from_micros(300));
            }
        }
    }
}

fn client(h: HWND) -> (u32, u32) {
    let mut r = RECT::default();
    // SAFETY: estrutura local.
    unsafe {
        let _ = GetClientRect(h, &mut r);
    }
    (r.right.max(8) as u32, r.bottom.max(8) as u32)
}

/// Onde a imagem fica na janela, sem distorcer.
fn place(pic: (u32, u32), win: (u32, u32)) -> RECT {
    let k = (win.0 as f64 / pic.0.max(1) as f64).min(win.1 as f64 / pic.1.max(1) as f64);
    let (w, h) = ((pic.0 as f64 * k).round() as i32, (pic.1 as f64 * k).round() as i32);
    let (x, y) = ((win.0 as i32 - w) / 2, (win.1 as i32 - h) / 2);
    RECT { left: x, top: y, right: x + w, bottom: y + h }
}

fn draw_loop(l: &Link2, sh: &Shared, gpu: Gpu, hwnd: HWND, rx: Receiver<ToScreen>) -> Result<()> {
    let _smooth = crate::Smooth::new();
    let mut s = Screen::new(gpu.clone(), hwnd)?;
    let mut dec: Option<(Decoder, Format)> = None;
    let (mut soft, mut errors) = (false, 0);
    let (mut second, mut shown, mut bytes, mut delay) = (Instant::now(), 0, 0, 0f32);
    let gate = Gate::new(&gpu)?;
    let mut busy = 0;
    let mut waiting = rx.recv().ok();
    while let Some(m) = waiting.take() {
        let mut stamp = None;
        match m {
            ToScreen::Redraw => {}
            ToScreen::Frame(f, at) => {
                let start = Instant::now();
                bytes += f.data.len();
                let data = if f.kind == 2 {
                    let Some((format, data)) = proto::split_format(&f.data) else { return Err(fail("quadro inválido")) };
                    if dec.as_ref().is_none_or(|d| d.1 != format) {
                        *l.picture.lock().unwrap() = (format.w, format.h);
                        *l.remote.lock().unwrap() = format.screen;
                        l.post(WM_POINTER_SHAPE);
                        busy = 0;
                        dec = Some((Decoder::new(&gpu, format.codec, !soft)?, format));
                    }
                    data
                } else {
                    &f.data
                };
                let Some((d, _)) = &mut dec else {
                    let _ = l.out.send(ToHost::Got(f.number));
                    waiting = rx.recv().ok();
                    continue;
                };
                let mut kept = Ok(());
                let r = d.decode(data, |p| kept = s.keep(p.texture, p.slice, p.area));
                kept?;
                gate.wait();
                let _ = l.out.send(ToHost::Got(f.number));
                // Mais de 14 ms por quadro, sempre: não dá 60 por segundo.
                busy = if start.elapsed() > Duration::from_millis(14) { busy + 1 } else { (busy - 1i32).max(0) };
                if busy > 90 {
                    busy = 0;
                    let _ = l.out.send(ToHost::Slow);
                }
                if r.is_err() || (!soft && !d.hardware) {
                    if let Err(e) = &r {
                        eprintln!("quadro: {}", e.message());
                    }
                    errors += 1;
                    // A placa não deu conta: segue no processador.
                    soft |= !d.hardware || errors >= 3;
                    dec = None;
                    let _ = l.out.send(ToHost::NeedKey);
                } else {
                    stamp = Some((f.host_ms, at));
                }
            }
        }
        // Se já chegou outro, decodifica primeiro e mostra só o mais novo.
        waiting = rx.try_recv().ok();
        if waiting.is_none() {
            s.draw()?;
            if let Some((host, at)) = stamp {
                shown += 1;
                sh.shown.fetch_add(1, Relaxed);
                let (rtt, _) = p2p::path(&l.conn);
                let now = host + rtt.as_secs_f32() * 500.0 + at.elapsed().as_secs_f32() * 1000.0;
                delay = if delay == 0.0 { now } else { delay + (now - delay) * 0.1 };
            }
        }
        if second.elapsed() >= Duration::from_secs(1) {
            let t = second.elapsed().as_secs_f32();
            let (rtt, direct) = p2p::path(&l.conn);
            let name = dec.as_ref().map_or(String::new(), |d| format!("{}×{} · {}", d.1.w, d.1.h, d.1.name));
            let text = format!(
                "{:.0} qps · {:.1} Mbps · atraso ~{delay:.0} ms (rede {} ms, {}) · {name}",
                shown as f32 / t,
                bytes as f32 * 8.0 / t / 1e6,
                rtt.as_millis(),
                if direct { "direta" } else { "por retransmissor" },
            );
            *l.title.lock().unwrap() = text.clone();
            *sh.info.lock().unwrap() = text;
            l.post(WM_TITLE);
            (second, shown, bytes) = (Instant::now(), 0, 0);
        }
        if waiting.is_none() {
            waiting = rx.recv().ok();
        }
    }
    Ok(())
}

// ---- janela ----

const WM_MODE: u32 = WM_APP + 1;
const WM_POINTER_SHAPE: u32 = WM_APP + 2;
const WM_TITLE: u32 = WM_APP + 3;
const WM_THEIRS: u32 = WM_APP + 4;

#[derive(Clone, Copy, PartialEq)]
enum Mouse {
    /// Segue o que o jogo faz com o ponteiro.
    Auto,
    Game,
    Desk,
}

struct Win {
    l: Arc<Link2>,
    who: String,
    screen: Sender<ToScreen>,
    mode: Cell<Mouse>,
    /// O mouse está preso na janela e só o deslocamento é enviado.
    captured: Cell<bool>,
    focused: Cell<bool>,
    cursor: Cell<HCURSOR>,
    /// Desenho original do ponteiro, para refazê-lo quando a janela muda de tamanho.
    shape: RefCell<Option<Pointer>>,
    scale: Cell<f64>,
    hot: Cell<(i32, i32)>,
    bar: RefCell<Option<std::rc::Rc<Bar>>>,
    /// Janelinha que mostra o ponteiro do outro lado por cima da imagem.
    ghost: Cell<HWND>,
    /// Última posição enviada.
    last: Cell<(f32, f32)>,
    /// Onde o mouse daqui está, na tela.
    mouse: Cell<(i32, i32)>,
    placement: Cell<Option<WINDOWPLACEMENT>>,
    /// Teclas apertadas, para reconhecer os atalhos daqui.
    down: RefCell<HashSet<u32>>,
    buttons: Cell<u32>,
}

thread_local! {
    static WIN: RefCell<Option<std::rc::Rc<Win>>> = const { RefCell::new(None) };
}

fn win() -> Option<std::rc::Rc<Win>> {
    WIN.with(|w| w.try_borrow().ok().and_then(|w| w.clone()))
}

fn window(l: &Arc<Link2>, sh: &Arc<Shared>, who: &str, screen: Sender<ToScreen>, frames: Receiver<ToScreen>) -> Result<()> {
    // SAFETY: a janela, o gancho e o ponteiro são criados, usados e desfeitos nesta thread.
    unsafe {
        let inst: HINSTANCE = GetModuleHandleW(None)?.into();
        let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("AssistenciaRemotaTela"), hbrBackground: HBRUSH(GetStockObject(BLACK_BRUSH).0), ..Default::default() };
        RegisterClassW(&class); // na segunda sessão já existe, e tudo bem
        let state = std::rc::Rc::new(Win {
            l: l.clone(),
            who: who.into(),
            screen,
            mode: Cell::new(Mouse::Auto),
            captured: Cell::new(false),
            focused: Cell::new(false),
            cursor: Cell::new(LoadCursorW(None, IDC_ARROW)?),
            shape: RefCell::default(),
            scale: Cell::new(0.0),
            hot: Cell::default(),
            bar: RefCell::default(),
            ghost: Cell::default(),
            last: Cell::new((0.5, 0.5)),
            mouse: Cell::new((i32::MIN, 0)),
            placement: Cell::new(None),
            down: RefCell::default(),
            buttons: Cell::new(0),
        });
        WIN.with(|w| *w.borrow_mut() = Some(state.clone()));
        let (sw, sh_) = (GetSystemMetrics(SM_CXSCREEN), GetSystemMetrics(SM_CYSCREEN));
        let (ww, wh) = (sw * 3 / 4, sh_ * 3 / 4);
        let title = HSTRING::from(who);
        let hwnd = CreateWindowExW(WINDOW_EX_STYLE(0), class.lpszClassName, &title, WS_OVERLAPPEDWINDOW | WS_VISIBLE, (sw - ww) / 2, (sh_ - wh) / 2, ww, wh, None, None, Some(inst), None)?;
        l.window.store(hwnd.0 as isize, Relaxed);
        let raw = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 2, dwFlags: RAWINPUTDEVICE_FLAGS(0), hwndTarget: hwnd };
        RegisterRawInputDevices(&[raw], size_of::<RAWINPUTDEVICE>() as u32)?;
        // A biblioteca da janela principal registra o teclado assim, e aí o Windows não chama
        // o gancho abaixo para o próprio programa.
        let keys = RAWINPUTDEVICE { usUsagePage: 1, usUsage: 6, dwFlags: RIDEV_REMOVE, hwndTarget: HWND::default() };
        let _ = RegisterRawInputDevices(&[keys], size_of::<RAWINPUTDEVICE>() as u32);
        // O gancho entrega à outra máquina também Alt+Tab e a tecla Windows, só com esta janela em foco.
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(keyboard), Some(inst), 0)?;
        let bar = Bar::new(hwnd, Box::new(|a| {
            if let Some(w) = win() {
                w.act(a);
            }
        }))?;
        let ex = WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
        state.ghost.set(CreateWindowExW(ex, w!("Static"), w!(""), WS_POPUP, 0, 0, 1, 1, Some(hwnd), None, Some(inst), None)?);
        // O desenho do ponteiro pode ter chegado antes da janelinha.
        state.scale.set(0.0);
        state.pointer(hwnd);
        *state.bar.borrow_mut() = Some(bar.clone());
        state.full_screen(hwnd);
        let _ = SetForegroundWindow(hwnd);
        state.refresh_bar();
        // Aparece no começo, para a pessoa saber que existe.
        bar.show(Duration::from_secs(5));
        SetTimer(Some(hwnd), 1, 200, None);

        let gpu = Gpu::new(None)?;
        let far = Free(hwnd);
        let (l2, sh2) = (l.clone(), sh.clone());
        let draw = std::thread::spawn(move || {
            let far = far;
            if let Err(e) = draw_loop(&l2, &sh2, gpu, far.0, frames) {
                eprintln!("desenho: {}", e.message());
                l2.conn.close(0u32.into(), b"");
            }
        });
        let mut m = MSG::default();
        while GetMessageW(&mut m, None, 0, 0).0 > 0 {
            DispatchMessageW(&m);
        }
        let _ = UnhookWindowsHookEx(hook);
        l.window.store(0, Relaxed);
        l.conn.close(0u32.into(), b"");
        // Solta o canal do desenho, que termina sozinho.
        WIN.with(|w| w.borrow_mut().take());
        drop(state);
        drop(bar);
        let _ = ClipCursor(None);
        let _ = draw.join();
        Ok(())
    }
}

impl Win {
    fn send(&self, m: ToHost) {
        let _ = self.l.out.send(m);
    }

    unsafe fn act(&self, a: Action) {
        let h = HWND(self.l.window.load(Relaxed) as _);
        match a {
            Action::Mouse => {
                self.mode.set(match self.mode.get() {
                    Mouse::Auto => Mouse::Game,
                    Mouse::Game => Mouse::Desk,
                    Mouse::Desk => Mouse::Auto,
                });
                self.update(h);
            }
            Action::Clip => {
                self.l.clip.fetch_xor(true, Relaxed);
            }
            Action::Monitor => self.send(ToHost::NextMonitor),
            Action::FullScreen => self.full_screen(h),
            Action::Close => {
                let _ = PostMessageW(Some(h), WM_CLOSE, WPARAM(0), LPARAM(0));
                return;
            }
        }
        self.refresh_bar();
    }

    fn refresh_bar(&self) {
        let bar = self.bar.borrow().clone();
        let Some(bar) = bar else { return };
        // SAFETY: leitura simples do tamanho guardado.
        let full = {
            let p = self.placement.take();
            self.placement.set(p);
            p.is_some()
        };
        let mouse = match self.mode.get() {
            Mouse::Auto => "Mouse automático",
            Mouse::Game => "Mouse de jogo",
            Mouse::Desk => "Mouse normal",
        };
        let clip = self.l.clip.load(Relaxed);
        let b = |action, icon, text: &str, on| Button { action, icon, text: text.into(), on };
        bar.set(
            format!("{} · {}", self.who, self.l.title.lock().unwrap()),
            vec![
                b(Action::Mouse, 0xe33a, mouse, self.mode.get() == Mouse::Game),
                b(Action::Clip, 0xe198, if clip { "Copiar e colar ligado" } else { "Copiar e colar desligado" }, clip),
                b(Action::Monitor, 0xe32e, "Outro monitor", false),
                b(Action::FullScreen, 0xe1d0, if full { "Sair da tela cheia" } else { "Tela cheia" }, false),
                b(Action::Close, 0xe4f6, "Encerrar", false),
            ],
        );
    }

    /// Refaz o ponteiro no tamanho em que a imagem aparece aqui.
    unsafe fn pointer(&self, h: HWND) {
        if let Some(p) = self.l.pointer.lock().unwrap().take() {
            *self.shape.borrow_mut() = Some(p);
            self.scale.set(0.0);
        }
        let (from, r) = (*self.l.remote.lock().unwrap(), place(*self.l.picture.lock().unwrap(), client(h)));
        let k = if from.0 == 0 { 1.0 } else { ((r.right - r.left) as f64 / from.0 as f64).clamp(0.2, 2.0) };
        if (self.scale.get() - k).abs() < 0.01 {
            return;
        }
        let small = self.shape.borrow().as_ref().map(|p| resize(p, k));
        if let Some((p, c)) = small.and_then(|p| cursor(&p).map(|c| (p, c))) {
            self.scale.set(k);
            paint_ghost(self.ghost.get(), &p);
            self.hot.set(p.hot);
            self.theirs(h);
            let old = self.cursor.replace(c);
            if !self.captured.get() {
                SetCursor(Some(c));
            }
            let _ = DestroyCursor(old); // o do sistema não é destruído, só recusa
        }
    }

    /// Põe o ponteiro do outro lado no lugar, ou o esconde.
    unsafe fn theirs(&self, h: HWND) {
        let at = *self.l.theirs.lock().unwrap();
        let hide = self.l.grabbed.load(Relaxed) || IsIconic(h).as_bool() || !self.focused.get();
        match at.filter(|_| !hide) {
            Some((x, y)) => {
                let (r, hot) = (place(*self.l.picture.lock().unwrap(), client(h)), self.hot.get());
                let on = |v: f32, a: i32, b: i32| a + (v * (b - a - 1) as f32).round() as i32;
                let mut p = [POINT { x: on(x, r.left, r.right) - hot.0, y: on(y, r.top, r.bottom) - hot.1 }];
                MapWindowPoints(Some(h), None, &mut p);
                let _ = SetWindowPos(self.ghost.get(), Some(HWND_TOP), p[0].x, p[0].y, 0, 0, SWP_NOSIZE | SWP_NOACTIVATE | SWP_SHOWWINDOW);
            }
            None => {
                let _ = ShowWindow(self.ghost.get(), SW_HIDE);
            }
        }
    }

    /// Move o ponteiro de lá para onde está o daqui; os dois voltam a ser um só.
    unsafe fn point(&self, h: HWND, (x, y): (i32, i32)) {
        let r = place(*self.l.picture.lock().unwrap(), client(h));
        let at = |v: i32, a: i32, b: i32| ((v - a) as f32 / (b - a - 1).max(1) as f32).clamp(0.0, 1.0);
        self.last.set((at(x, r.left, r.right), at(y, r.top, r.bottom)));
        self.meet();
    }

    fn meet(&self) {
        if !self.captured.get() {
            self.send(ToHost::Move(self.last.get().0, self.last.get().1));
        }
        if self.l.theirs.lock().unwrap().take().is_some() {
            self.l.post(WM_THEIRS);
        }
    }

    /// Uma tecla, venha do gancho ou da janela.
    unsafe fn key(&self, vk: u32, scan: u32, ext: bool, down: bool) {
        // AltGr gera um Ctrl falso, com código fora da faixa; o outro lado gera o dele.
        if scan == 0 || scan > 0xFF {
            return;
        }
        let held = |v: [VIRTUAL_KEY; 3]| v.iter().any(|v| self.down.borrow().contains(&(v.0 as u32)));
        let (ctrl, alt) = (held([VK_CONTROL, VK_LCONTROL, VK_RCONTROL]), held([VK_MENU, VK_LMENU, VK_RMENU]));
        let again = self.down.borrow().contains(&vk);
        if down && ctrl && alt && !again && self.shortcut(vk) {
            return;
        }
        if down { self.down.borrow_mut().insert(vk) } else { self.down.borrow_mut().remove(&vk) };
        // O Windows marca o Shift direito como estendido, mas o teclado não.
        self.send(ToHost::Key(scan as u16, ext && scan != 0x36, down));
    }

    /// Prende ou solta o mouse conforme o modo, o foco e o que o jogo pediu.
    unsafe fn update(&self, h: HWND) {
        let game = match self.mode.get() {
            Mouse::Auto => self.l.grabbed.load(Relaxed),
            Mouse::Game => true,
            Mouse::Desk => false,
        };
        let want = game && self.focused.get();
        if want {
            let mut r = RECT::default();
            let _ = GetClientRect(h, &mut r);
            let mut p = [POINT { x: r.left, y: r.top }, POINT { x: r.right, y: r.bottom }];
            MapWindowPoints(Some(h), None, &mut p);
            let _ = ClipCursor(Some(&RECT { left: p[0].x, top: p[0].y, right: p[1].x, bottom: p[1].y }));
        } else if self.captured.get() {
            let _ = ClipCursor(None);
        }
        self.captured.set(want);
        SetCursor(if want { None } else { Some(self.cursor.get()) });
    }

    unsafe fn full_screen(&self, h: HWND) {
        match self.placement.take() {
            None => {
                let mut p = WINDOWPLACEMENT { length: size_of::<WINDOWPLACEMENT>() as u32, ..Default::default() };
                let _ = GetWindowPlacement(h, &mut p);
                self.placement.set(Some(p));
                let mut m = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
                let _ = GetMonitorInfoW(MonitorFromWindow(h, MONITOR_DEFAULTTONEAREST), &mut m);
                let r = m.rcMonitor;
                SetWindowLongPtrW(h, GWL_STYLE, (WS_POPUP | WS_VISIBLE).0 as isize);
                let _ = SetWindowPos(h, Some(HWND_TOP), r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_FRAMECHANGED);
            }
            Some(p) => {
                SetWindowLongPtrW(h, GWL_STYLE, (WS_OVERLAPPEDWINDOW | WS_VISIBLE).0 as isize);
                let _ = SetWindowPlacement(h, &p);
                let _ = SetWindowPos(h, None, 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
            }
        }
    }

    unsafe fn title(&self, h: HWND) {
        let mode = match self.mode.get() {
            Mouse::Auto => "automático",
            Mouse::Game => "jogo",
            Mouse::Desk => "área de trabalho",
        };
        let t = format!("{} · {} · mouse: {mode} — Ctrl+Alt+Enter tela cheia · +M mouse · +N monitor · +Q sair", self.who, self.l.title.lock().unwrap());
        let _ = SetWindowTextW(h, &HSTRING::from(t));
    }

    /// Atalhos daqui, com Ctrl+Alt. `true` se a tecla era um deles.
    unsafe fn shortcut(&self, vk: u32) -> bool {
        self.act(match VIRTUAL_KEY(vk as u16) {
            VK_RETURN => Action::FullScreen,
            VK_M => Action::Mouse,
            VK_N => Action::Monitor,
            VK_Q => Action::Close,
            _ => return false,
        });
        if let Some(b) = self.bar.borrow().as_ref() {
            b.show(Duration::from_millis(1500));
        }
        // As teclas do atalho já foram enviadas como apertadas.
        self.send(ToHost::ReleaseAll);
        true
    }

    fn button(&self, h: HWND, b: u8, down: bool) {
        let bit = 1 << b;
        let now = if down { self.buttons.get() | bit } else { self.buttons.get() & !bit };
        self.buttons.set(now);
        // SAFETY: captura do mouse enquanto houver botão apertado, para arrastar até fora da janela.
        unsafe {
            if now != 0 {
                SetCapture(h);
            } else {
                let _ = ReleaseCapture();
            }
        }
        // A pessoa de lá pode ter mexido o ponteiro: o clique tem de cair onde o daqui está.
        self.meet();
        self.send(ToHost::Button(b, down));
    }
}

unsafe extern "system" fn keyboard(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let pass = || CallNextHookEx(None, code, wp, lp);
    let Some(w) = win() else { return pass() };
    let k = &*(lp.0 as *const KBDLLHOOKSTRUCT);
    if code != HC_ACTION as i32 || !w.focused.get() || k.dwExtraInfo == crate::input::MARK || GetForegroundWindow().0 as isize != w.l.window.load(Relaxed) {
        return pass();
    }
    let down = matches!(wp.0 as u32, WM_KEYDOWN | WM_SYSKEYDOWN);
    w.key(k.vkCode, k.scanCode, k.flags.0 & LLKHF_EXTENDED.0 != 0, down);
    LRESULT(1)
}

/// Pinta a janelinha com o desenho do ponteiro, com transparência ponto a ponto.
unsafe fn paint_ghost(h: HWND, p: &Pointer) {
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: -(p.h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    let Ok(bmp) = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0) else { return };
    // O Windows quer as cores já multiplicadas pela transparência.
    let ready: Vec<u8> = p.bgra.chunks_exact(4).flat_map(|q| [0, 1, 2, 3].map(|i| if i == 3 { q[3] } else { (q[i] as u32 * q[3] as u32 / 255) as u8 })).collect();
    std::ptr::copy_nonoverlapping(ready.as_ptr(), bits as *mut u8, ready.len());
    let dc = CreateCompatibleDC(None);
    let old = SelectObject(dc, bmp.into());
    let blend = BLENDFUNCTION { BlendOp: AC_SRC_OVER as u8, SourceConstantAlpha: 255, AlphaFormat: AC_SRC_ALPHA as u8, ..Default::default() };
    let (size, from) = (SIZE { cx: p.w as i32, cy: p.h as i32 }, POINT::default());
    let _ = UpdateLayeredWindow(h, None, None, Some(&size), Some(dc), Some(&from), COLORREF(0), Some(&blend), ULW_ALPHA);
    SelectObject(dc, old);
    let _ = DeleteDC(dc);
    let _ = DeleteObject(bmp.into());
}

/// Muda o tamanho do ponteiro pela média dos pontos, para não serrilhar.
fn resize(p: &Pointer, k: f64) -> Pointer {
    // Nunca tão pequeno que suma.
    let k = k.max(12.0 / p.h.max(1) as f64).min(k.max(1.0));
    let size = |v: u32| ((v as f64 * k).round() as u32).max(1);
    let (w, h) = (size(p.w), size(p.h));
    let mut bgra = Vec::with_capacity((w * h * 4) as usize);
    let span = |i: u32, n: u32, of: u32| {
        let a = (i as u64 * of as u64 / n as u64) as u32;
        a..(((i + 1) as u64 * of as u64).div_ceil(n as u64) as u32).clamp(a + 1, of)
    };
    for y in 0..h {
        for x in 0..w {
            let (mut c, mut a, mut n) = ([0u32; 3], 0u32, 0u32);
            for sy in span(y, h, p.h) {
                for sx in span(x, w, p.w) {
                    let q = &p.bgra[((sy * p.w + sx) * 4) as usize..][..4];
                    // Pontos transparentes não podem escurecer a borda.
                    (0..3).for_each(|i| c[i] += q[i] as u32 * q[3] as u32);
                    a += q[3] as u32;
                    n += 1;
                }
            }
            bgra.extend(c.map(|v| (v / a.max(1)) as u8));
            bgra.push((a / n) as u8);
        }
    }
    Pointer { w, h, hot: ((p.hot.0 as f64 * k) as i32, (p.hot.1 as f64 * k) as i32), bgra }
}

/// Monta o ponteiro do Windows com o desenho que veio do outro lado.
unsafe fn cursor(p: &Pointer) -> Option<HCURSOR> {
    let mut bi = BITMAPINFO::default();
    bi.bmiHeader = BITMAPINFOHEADER { biSize: size_of::<BITMAPINFOHEADER>() as u32, biWidth: p.w as i32, biHeight: -(p.h as i32), biPlanes: 1, biBitCount: 32, ..Default::default() };
    let mut bits = std::ptr::null_mut();
    let color = CreateDIBSection(None, &bi, DIB_RGB_COLORS, &mut bits, None, 0).ok()?;
    std::ptr::copy_nonoverlapping(p.bgra.as_ptr(), bits as *mut u8, (p.w * p.h * 4) as usize);
    let mask = CreateBitmap(p.w as i32, p.h as i32, 1, 1, None);
    let info = ICONINFO { fIcon: false.into(), xHotspot: p.hot.0.clamp(0, p.w as i32) as u32, yHotspot: p.hot.1.clamp(0, p.h as i32) as u32, hbmMask: mask, hbmColor: color };
    let c = CreateIconIndirect(&info).ok();
    let _ = DeleteObject(color.into());
    let _ = DeleteObject(mask.into());
    c.map(|i| HCURSOR(i.0))
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let other = || DefWindowProcW(h, msg, wp, lp);
    let Some(w) = win() else {
        return if msg == WM_DESTROY {
            PostQuitMessage(0);
            LRESULT(0)
        } else {
            other()
        };
    };
    let xy = || ((lp.0 as i16) as i32, ((lp.0 >> 16) as i16) as i32);
    match msg {
        WM_DESTROY => PostQuitMessage(0),
        WM_SETFOCUS => {
            w.focused.set(true);
            w.update(h);
        }
        WM_KILLFOCUS => {
            w.focused.set(false);
            w.down.borrow_mut().clear();
            w.buttons.set(0);
            w.send(ToHost::ReleaseAll);
            w.update(h);
            w.theirs(h);
            if let Some(b) = w.bar.borrow().as_ref() {
                b.hide();
            }
        }
        WM_SIZE | WM_MOVE => {
            w.update(h);
            w.pointer(h);
            w.theirs(h);
            if let Some(b) = w.bar.borrow().as_ref() {
                b.place();
            }
            let _ = w.screen.send(ToScreen::Redraw);
        }
        WM_MODE => {
            w.update(h);
            w.theirs(h);
        }
        WM_THEIRS => w.theirs(h),
        WM_TITLE => {
            w.title(h);
            w.refresh_bar();
        }
        WM_TIMER => {
            if let Some(b) = w.bar.borrow().as_ref() {
                b.tick();
            }
        }
        // Só chegam aqui se o gancho não as pegou.
        WM_KEYDOWN | WM_KEYUP | WM_SYSKEYDOWN | WM_SYSKEYUP => {
            if GetMessageExtraInfo().0 as usize != crate::input::MARK {
                w.key(wp.0 as u32, (lp.0 >> 16 & 0xFF) as u32, lp.0 >> 24 & 1 == 1, matches!(msg, WM_KEYDOWN | WM_SYSKEYDOWN));
            }
        }
        WM_POINTER_SHAPE => w.pointer(h),
        WM_SETCURSOR if lp.0 as u32 & 0xFFFF == HTCLIENT => {
            SetCursor(if w.captured.get() { None } else { Some(w.cursor.get()) });
            return LRESULT(1);
        }
        WM_MOUSEMOVE if !w.captured.get() => {
            let (x, y) = xy();
            // Encostar no alto, perto do meio, chama os controles.
            let (ww, _) = client(h);
            if y <= 2 && w.buttons.get() == 0 && (x - ww as i32 / 2).abs() < ww as i32 / 4 {
                if let Some(b) = w.bar.borrow().as_ref() {
                    b.show(Duration::from_millis(1200));
                }
            }
            // O Windows repete este aviso quando uma janela muda sob o ponteiro parado.
            let mut at = [POINT { x, y }];
            MapWindowPoints(Some(h), None, &mut at);
            if w.mouse.replace((at[0].x, at[0].y)) != (at[0].x, at[0].y) {
                w.point(h, (x, y));
            }
        }
        WM_INPUT => {
            if w.captured.get() {
                let (mut raw, mut n) = (RAWINPUT::default(), size_of::<RAWINPUT>() as u32);
                if GetRawInputData(HRAWINPUT(lp.0 as _), RID_INPUT, Some(&mut raw as *mut _ as _), &mut n, size_of::<RAWINPUTHEADER>() as u32) != u32::MAX && raw.header.dwType == RIM_TYPEMOUSE.0 {
                    let m = raw.data.mouse;
                    if m.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 == 0 && (m.lLastX, m.lLastY) != (0, 0) {
                        w.send(ToHost::Slide(m.lLastX, m.lLastY));
                    }
                }
            }
            return other();
        }
        WM_LBUTTONDOWN | WM_LBUTTONUP => w.button(h, 0, msg == WM_LBUTTONDOWN),
        WM_RBUTTONDOWN | WM_RBUTTONUP => w.button(h, 1, msg == WM_RBUTTONDOWN),
        WM_MBUTTONDOWN | WM_MBUTTONUP => w.button(h, 2, msg == WM_MBUTTONDOWN),
        WM_XBUTTONDOWN | WM_XBUTTONUP => {
            w.button(h, 2 + (wp.0 >> 16) as u8, msg == WM_XBUTTONDOWN);
            return LRESULT(1);
        }
        WM_MOUSEWHEEL => {
            w.meet();
            w.send(ToHost::Wheel((wp.0 >> 16) as i16 as i32, 0));
        }
        WM_MOUSEHWHEEL => w.send(ToHost::Wheel(0, (wp.0 >> 16) as i16 as i32)),
        _ => return other(),
    }
    LRESULT(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ponteiro_diminui_junto_com_a_imagem() {
        let p = Pointer { w: 96, h: 96, hot: (48, 24), bgra: [10, 20, 30, 255].repeat(96 * 96) };
        let s = resize(&p, 1366.0 / 3840.0);
        assert_eq!((s.w, s.h, s.hot), (34, 34, (17, 8)));
        assert_eq!(s.bgra.len(), 34 * 34 * 4);
        assert_eq!(s.bgra[..4], [10, 20, 30, 255]);
        assert_eq!(resize(&Pointer { w: 32, h: 32, ..p.clone() }, 0.1).h, 12);
    }

    #[test]
    fn imagem_centralizada_sem_distorcer() {
        let r = place((1920, 1080), (1000, 1000));
        assert_eq!((r.left, r.right, r.bottom - r.top), (0, 1000, 563));
        let r = place((1080, 1920), (1920, 1080));
        assert_eq!((r.top, r.bottom), (0, 1080));
    }
}
