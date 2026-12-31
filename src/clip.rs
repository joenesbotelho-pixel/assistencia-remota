//! Área de transferência em comum: o texto copiado em um computador fica pronto para colar no outro.
use std::sync::{Arc, Mutex};
use std::time::Duration;
use windows::core::w;
use windows::Win32::Foundation::*;
use windows::Win32::System::DataExchange::*;
use windows::Win32::System::Memory::*;

const UNICODE_TEXT: u32 = 13;
/// Texto maior que isto fica só no computador de origem.
pub const MAX: usize = 300_000;

pub struct Clip {
    /// Último texto que nós mesmos colocamos, para não devolvê-lo.
    last: Arc<Mutex<Option<String>>>,
    stop: Arc<Mutex<bool>>,
}

impl Clip {
    /// Chama `on` a cada texto copiado daqui em diante; o que já estava copiado não sai.
    pub fn watch(on: impl Fn(String) + Send + 'static) -> Clip {
        let (last, stop) = (Arc::<Mutex<Option<String>>>::default(), Arc::<Mutex<bool>>::default());
        let (l, s) = (last.clone(), stop.clone());
        std::thread::spawn(move || {
            // SAFETY: consulta simples, sem abrir a área de transferência.
            let number = || unsafe { GetClipboardSequenceNumber() };
            let mut seen = number();
            while !*s.lock().unwrap() {
                std::thread::sleep(Duration::from_millis(120));
                let now = number();
                if now == seen {
                    continue;
                }
                seen = now;
                if let Some(t) = read() {
                    if l.lock().unwrap().as_deref() != Some(&t) && !t.is_empty() && t.len() <= MAX {
                        *l.lock().unwrap() = None;
                        on(t);
                    }
                }
            }
        });
        Clip { last, stop }
    }

    pub fn set(&self, text: String) {
        if text.len() > MAX {
            return;
        }
        *self.last.lock().unwrap() = Some(text.replace("\r\n", "\n").replace('\n', "\r\n"));
        write(&text.replace("\r\n", "\n").replace('\n', "\r\n"));
    }
}

impl Drop for Clip {
    fn drop(&mut self) {
        *self.stop.lock().unwrap() = true;
    }
}

/// Outro programa pode estar com ela aberta por um instante.
fn open() -> bool {
    // SAFETY: cada abertura com sucesso é fechada por quem chamou.
    (0..10).any(|i| {
        std::thread::sleep(Duration::from_millis(i * 5));
        unsafe { OpenClipboard(None) }.is_ok()
    })
}

fn read() -> Option<String> {
    if !open() {
        return None;
    }
    // SAFETY: o bloco pertence ao Windows e fica travado durante a leitura, dentro do tamanho dele.
    unsafe {
        // Gerenciadores de senha marcam assim o que não deve ser copiado por outros programas.
        let secret = [w!("ExcludeClipboardContentFromMonitorProcessing"), w!("Clipboard Viewer Ignore")].iter().any(|n| IsClipboardFormatAvailable(RegisterClipboardFormatW(*n)).is_ok());
        let text = (!secret).then(|| GetClipboardData(UNICODE_TEXT).ok()).flatten().and_then(|h| {
            let g = HGLOBAL(h.0);
            let p = GlobalLock(g) as *const u16;
            if p.is_null() {
                return None;
            }
            let all = std::slice::from_raw_parts(p, GlobalSize(g) / 2);
            let t = String::from_utf16_lossy(&all[..all.iter().position(|c| *c == 0).unwrap_or(all.len())]);
            let _ = GlobalUnlock(g);
            Some(t)
        });
        let _ = CloseClipboard();
        text
    }
}

fn write(text: &str) {
    let wide: Vec<u16> = text.encode_utf16().chain([0]).collect();
    if !open() {
        return;
    }
    // SAFETY: o bloco tem o tamanho exato e passa a ser do Windows se `SetClipboardData` aceitar.
    unsafe {
        let _ = EmptyClipboard();
        if let Ok(g) = GlobalAlloc(GMEM_MOVEABLE, wide.len() * 2) {
            let p = GlobalLock(g) as *mut u16;
            if !p.is_null() {
                std::ptr::copy_nonoverlapping(wide.as_ptr(), p, wide.len());
                let _ = GlobalUnlock(g);
                if SetClipboardData(UNICODE_TEXT, Some(HANDLE(g.0))).is_err() {
                    let _ = GlobalFree(Some(g));
                }
            }
        }
        let _ = CloseClipboard();
    }
}


#[cfg(test)]
mod tests {
    use super::*;

    /// Usa a área de transferência de verdade e devolve o texto que estava nela.
    #[test]
    #[ignore]
    fn copia_vai_e_nao_volta_em_eco() {
        // SAFETY: consultas simples.
        let (any, before) = (unsafe { CountClipboardFormats() }, read());
        if any > 0 && before.is_none() {
            return println!("há algo que não é texto copiado; não vou apagar");
        }
        let got = Arc::new(Mutex::new(vec![]));
        let g = got.clone();
        let c = Clip::watch(move |t| g.lock().unwrap().push(t));
        std::thread::sleep(Duration::from_millis(300));
        write("ação ✓");
        std::thread::sleep(Duration::from_millis(400));
        c.set("do outro\nlado".into());
        std::thread::sleep(Duration::from_millis(400));
        assert_eq!(read().as_deref(), Some("do outro\r\nlado"));
        drop(c);
        write(&before.unwrap_or_default());
        assert_eq!(*got.lock().unwrap(), ["ação ✓"]);
    }
}
