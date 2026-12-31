//! Aplica mouse e teclado neste computador com o `SendInput` do próprio Windows.
use crate::proto::ToHost;
use std::collections::HashSet;
use std::sync::{Arc, Mutex};
use std::time::Instant;
use windows::Win32::Foundation::RECT;
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::WindowsAndMessaging::*;

/// Marca nos eventos que geramos, para a janela de quem assiste nunca os devolver.
pub const MARK: usize = 0x4153_5349;

pub type Moved = Arc<Mutex<Option<Instant>>>;

pub struct Input {
    /// Lugar, na área de trabalho, do monitor compartilhado.
    screen: Arc<Mutex<RECT>>,
    /// Quando *nós* mexemos o ponteiro pela última vez.
    moved: Moved,
    keys: HashSet<(u16, bool)>,
    buttons: HashSet<u8>,
}

impl Input {
    pub fn new(screen: Arc<Mutex<RECT>>, moved: Moved) -> Input {
        Input { screen, moved, keys: HashSet::new(), buttons: HashSet::new() }
    }

    pub fn apply(&mut self, m: &ToHost) {
        match *m {
            ToHost::Move(x, y) if x.is_finite() && y.is_finite() => {
                let r = *self.screen.lock().unwrap();
                // SAFETY: leitura simples.
                let v = [SM_XVIRTUALSCREEN, SM_YVIRTUALSCREEN, SM_CXVIRTUALSCREEN, SM_CYVIRTUALSCREEN].map(|i| unsafe { GetSystemMetrics(i) });
                *self.moved.lock().unwrap() = Some(Instant::now());
                let place = |p: f32, a: i32, b: i32, from: i32, size: i32| {
                    let px = a as f64 + p.clamp(0.0, 1.0) as f64 * (b - a - 1) as f64;
                    // O Windows espera de 0 a 65535 sobre todos os monitores; o meio do ponto evita erro de 1.
                    ((px.round() - from as f64 + 0.5) * 65536.0 / size.max(1) as f64) as i32
                };
                let (dx, dy) = (place(x, r.left, r.right, v[0], v[2]), place(y, r.top, r.bottom, v[1], v[3]));
                mouse(MOUSEEVENTF_MOVE | MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK, dx, dy, 0);
            }
            ToHost::Slide(dx, dy) => {
                *self.moved.lock().unwrap() = Some(Instant::now());
                mouse(MOUSEEVENTF_MOVE, dx.clamp(-10_000, 10_000), dy.clamp(-10_000, 10_000), 0);
            }
            ToHost::Button(b, down) => self.button(b, down),
            ToHost::Wheel(v, h) => {
                if v != 0 {
                    mouse(MOUSEEVENTF_WHEEL, 0, 0, v.clamp(-12_000, 12_000));
                }
                if h != 0 {
                    mouse(MOUSEEVENTF_HWHEEL, 0, 0, h.clamp(-12_000, 12_000));
                }
            }
            ToHost::Key(scan, ext, down) => {
                if down { self.keys.insert((scan, ext)) } else { self.keys.remove(&(scan, ext)) };
                key(scan, ext, down);
            }
            ToHost::Text(ref t) => t.chars().take(1000).for_each(type_char),
            ToHost::ReleaseAll => self.release(),
            _ => {}
        }
    }

    fn button(&mut self, b: u8, down: bool) {
        // O Windows troca os botões de quem os inverteu; aqui já chega o que a pessoa quis.
        // SAFETY: leitura simples.
        let b2 = if b < 2 && unsafe { GetSystemMetrics(SM_SWAPBUTTON) } != 0 { 1 - b } else { b };
        let (d, u, data) = match b2 {
            0 => (MOUSEEVENTF_LEFTDOWN, MOUSEEVENTF_LEFTUP, 0),
            1 => (MOUSEEVENTF_RIGHTDOWN, MOUSEEVENTF_RIGHTUP, 0),
            2 => (MOUSEEVENTF_MIDDLEDOWN, MOUSEEVENTF_MIDDLEUP, 0),
            3 | 4 => (MOUSEEVENTF_XDOWN, MOUSEEVENTF_XUP, b2 as i32 - 2),
            _ => return,
        };
        if down { self.buttons.insert(b) } else { self.buttons.remove(&b) };
        mouse(if down { d } else { u }, 0, 0, data);
    }

    /// Solta tudo: se a ligação cair no meio, nenhuma tecla fica presa.
    pub fn release(&mut self) {
        for (s, e) in std::mem::take(&mut self.keys) {
            key(s, e, false);
        }
        for b in std::mem::take(&mut self.buttons) {
            self.button(b, false);
        }
    }
}

impl Drop for Input {
    fn drop(&mut self) {
        self.release();
    }
}

fn send(i: INPUT) {
    // SAFETY: estrutura completa e do tamanho certo.
    unsafe { SendInput(&[i], size_of::<INPUT>() as i32) };
}

fn mouse(flags: MOUSE_EVENT_FLAGS, dx: i32, dy: i32, data: i32) {
    let mi = MOUSEINPUT { dx, dy, mouseData: data as u32, dwFlags: flags, time: 0, dwExtraInfo: MARK };
    send(INPUT { r#type: INPUT_MOUSE, Anonymous: INPUT_0 { mi } });
}

fn key(scan: u16, ext: bool, down: bool) {
    // Pelo código físico, que é o que os jogos leem; o texto sai no layout deste PC.
    let mut f = KEYEVENTF_SCANCODE;
    if ext {
        f |= KEYEVENTF_EXTENDEDKEY;
    }
    if !down {
        f |= KEYEVENTF_KEYUP;
    }
    let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: scan, dwFlags: f, time: 0, dwExtraInfo: MARK };
    send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
}

/// Letra pronta, sem depender do layout do teclado daqui.
fn type_char(c: char) {
    if c == '\n' {
        key(0x1C, false, true);
        return key(0x1C, false, false);
    }
    if c.is_control() {
        return;
    }
    let mut units = [0; 2];
    for up in [KEYBD_EVENT_FLAGS(0), KEYEVENTF_KEYUP] {
        for u in &*c.encode_utf16(&mut units) {
            let ki = KEYBDINPUT { wVk: VIRTUAL_KEY(0), wScan: *u, dwFlags: KEYEVENTF_UNICODE | up, time: 0, dwExtraInfo: MARK };
            send(INPUT { r#type: INPUT_KEYBOARD, Anonymous: INPUT_0 { ki } });
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use windows::Win32::Foundation::POINT;

    /// Mexe o mouse de verdade por um instante: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn move_o_mouse_no_ponto_certo() {
        // SAFETY: leitura e escrita simples da posição.
        unsafe {
            let _ = windows::Win32::UI::HiDpi::SetProcessDpiAwarenessContext(windows::Win32::UI::HiDpi::DPI_AWARENESS_CONTEXT_PER_MONITOR_AWARE_V2);
            let mut before = POINT::default();
            GetCursorPos(&mut before).unwrap();
            let r = crate::video::capture::monitors()[0].rect;
            let mut i = Input::new(Arc::new(Mutex::new(r)), Arc::default());
            for (x, y) in [(0.0, 0.0), (0.5, 0.25), (1.0, 1.0)] {
                i.apply(&ToHost::Move(x, y));
                std::thread::sleep(std::time::Duration::from_millis(30));
                let mut p = POINT::default();
                GetCursorPos(&mut p).unwrap();
                let want = ((x * (r.right - r.left - 1) as f32).round() as i32 + r.left, (y * (r.bottom - r.top - 1) as f32).round() as i32 + r.top);
                assert!((p.x - want.0).abs() <= 1 && (p.y - want.1).abs() <= 1, "{p:?} {want:?}");
            }
            let _ = SetCursorPos(before.x, before.y);
        }
    }
}
