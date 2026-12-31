#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]
mod audio;
mod flow;
mod host;
mod icons;
mod input;
mod p2p;
mod proto;
mod theme;
mod tunnel;
mod ui;
mod video;
mod viewer;

use eframe::egui;
use windows::core::{w, HSTRING};
use windows::Win32::Media::{timeBeginPeriod, timeEndPeriod};
use windows::Win32::System::Threading::*;
use windows::Win32::UI::HiDpi::*;
use windows::Win32::UI::Shell::{IsUserAnAdmin, ShellExecuteW};
use windows::Win32::UI::WindowsAndMessaging::SW_SHOWNORMAL;

/// Enquanto existir, a thread tem prioridade e o Windows conta o tempo de 1 em 1 ms.
pub struct Smooth;

impl Smooth {
    pub fn new() -> Smooth {
        // SAFETY: ajustes desta thread e do relógio, desfeitos no fim.
        unsafe {
            timeBeginPeriod(1);
            let _ = SetThreadPriority(GetCurrentThread(), THREAD_PRIORITY_HIGHEST);
        }
        Smooth
    }
}

impl Drop for Smooth {
    fn drop(&mut self) {
        // SAFETY: par do `timeBeginPeriod`.
        unsafe { timeEndPeriod(1) };
    }
}

pub fn is_admin() -> bool {
    // SAFETY: consulta simples.
    unsafe { IsUserAnAdmin().as_bool() }
}

/// O Windows mostra o próprio pedido de confirmação. `false` se a pessoa recusou.
pub fn reopen_as_admin() -> bool {
    let Ok(me) = std::env::current_exe() else { return false };
    // SAFETY: textos vivos durante a chamada.
    unsafe { ShellExecuteW(None, w!("runas"), &HSTRING::from(me.as_os_str()), None, None, SW_SHOWNORMAL).0 as isize > 32 }
}

/// Os dois lados neste PC, pela rede de verdade, sem som nem controle. Só na versão de
/// desenvolvimento, porque aceita a conexão sozinho.
#[cfg(debug_assertions)]
fn round_trip() {
    use std::sync::atomic::Ordering::Relaxed;
    use std::time::Duration;
    let rt = tokio::runtime::Runtime::new().unwrap();
    let o = host::Options { name: "Teste".into(), size: (8192, 8192), fps: 60, max_bits: 30_000_000, sound: false };
    let h = host::Host::start(rt.handle(), o, false, 0);
    let wait = |what: &str, f: &dyn Fn() -> bool| {
        for _ in 0..400 {
            if f() {
                return;
            }
            std::thread::sleep(Duration::from_millis(100));
        }
        println!("não aconteceu: {what} — {:?}", h.shared.phase.lock().unwrap());
        std::process::exit(1);
    };
    wait("link", &|| h.shared.link.lock().unwrap().is_some());
    let link = h.shared.link.lock().unwrap().clone().unwrap();
    println!("{link}\nlink lido de volta: {}", p2p::Link::parse(&link.to_string()) == Some(link.clone()));
    let bad = viewer::Viewer::start(rt.handle(), p2p::Link { senha: p2p::new_password(), ..link.clone() }, "Intruso".into());
    wait("recusa", &|| matches!(*bad.shared.phase.lock().unwrap(), viewer::Phase::Ended(_)));
    println!("senha errada: {:?}", bad.shared.phase.lock().unwrap());
    let v = viewer::Viewer::start(rt.handle(), link, "Visita".into());
    wait("pedido", &|| matches!(*h.shared.phase.lock().unwrap(), host::Phase::Asking(_)));
    println!("quem compartilha vê: {:?}", h.shared.phase.lock().unwrap());
    h.shared.answer(true);
    wait("imagem", &|| v.shared.shown.load(Relaxed) > 0);
    for _ in 0..12 {
        std::thread::sleep(Duration::from_secs(1));
        println!("envia:  {}\nrecebe: {}", h.shared.info.lock().unwrap(), v.shared.info.lock().unwrap());
    }
    h.shared.kick();
    wait("fim", &|| matches!(*v.shared.phase.lock().unwrap(), viewer::Phase::Ended(_)));
    println!("fim: {:?} / {:?}", v.shared.phase.lock().unwrap(), h.shared.phase.lock().unwrap());
}

fn main() -> eframe::Result {
    // SAFETY: antes de criar qualquer janela. Sem isto o Windows nega a captura moderna.
    unsafe {
        let _ = SetProcessDpiAwarenessContext(DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
        ffmpeg_sys_next::av_log_set_level(ffmpeg_sys_next::AV_LOG_FATAL as i32);
    }
    match std::env::args().nth(1).as_deref() {
        Some("medir") => {
            video::measure::run();
            return Ok(());
        }
        #[cfg(debug_assertions)]
        Some("laco") => {
            round_trip();
            return Ok(());
        }
        _ => {}
    }
    let options = eframe::NativeOptions {
        viewport: egui::ViewportBuilder::default().with_title("Assistência Remota").with_icon(eframe::icon_data::from_png_bytes(include_bytes!("../assets/icone.png")).unwrap_or_default()).with_inner_size([640.0, 760.0]).with_min_inner_size([620.0, 480.0]),
        ..Default::default()
    };
    eframe::run_native("Assistência Remota", options, Box::new(|cc| Ok(Box::new(ui::App::new(cc)))))
}
