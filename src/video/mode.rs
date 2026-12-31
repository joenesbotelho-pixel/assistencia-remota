//! Durante a sessão, põe o monitor na resolução da tela de quem assiste: a imagem chega
//! ponto a ponto, e a placa daqui trabalha menos. Depois volta ao que era.
use super::capture::Monitor;
use windows::core::PCWSTR;
use windows::Win32::Graphics::Gdi::*;

#[derive(Clone, Copy, PartialEq, Debug)]
struct Mode {
    w: u32,
    h: u32,
    hz: u32,
}

/// Enquanto existir, o monitor está na resolução escolhida.
pub struct Fitted {
    /// Nome do monitor para o Windows, como `\\.\DISPLAY1`.
    device: [u16; 32],
}

impl Fitted {
    /// `None` se já está na melhor resolução ou se o monitor não aceita outra.
    pub fn new(m: &Monitor, viewer: (u32, u32)) -> Option<Fitted> {
        // SAFETY: estruturas locais com o tamanho informado e nome terminado em zero.
        unsafe {
            let device = m.output.GetDesc().ok()?.DeviceName;
            let name = PCWSTR(device.as_ptr());
            let read = |which| {
                let mut d = DEVMODEW { dmSize: size_of::<DEVMODEW>() as u16, ..Default::default() };
                EnumDisplaySettingsExW(name, which, &mut d, ENUM_DISPLAY_SETTINGS_FLAGS(0)).as_bool().then_some(d)
            };
            let mode = |d: &DEVMODEW| Mode { w: d.dmPelsWidth, h: d.dmPelsHeight, hz: d.dmDisplayFrequency };
            let now = read(ENUM_CURRENT_SETTINGS)?;
            // Entrelaçado (2) treme; monitor em pé fica como está.
            if now.Anonymous1.Anonymous2.dmDisplayOrientation != DMDO_DEFAULT {
                return None;
            }
            let all: Vec<Mode> = (0..).map_while(|i| read(ENUM_DISPLAY_SETTINGS_MODE(i))).filter(|d| d.dmBitsPerPel == 32 && d.Anonymous2.dmDisplayFlags & 2 == 0).map(|d| mode(&d)).collect();
            let best = pick(&all, mode(&now), viewer)?;
            let mut d = now;
            (d.dmPelsWidth, d.dmPelsHeight, d.dmDisplayFrequency) = (best.w, best.h, best.hz);
            d.dmFields = DM_PELSWIDTH | DM_PELSHEIGHT | DM_DISPLAYFREQUENCY;
            // `FULLSCREEN` é troca temporária: não fica salva, e o Windows a desfaz se o app cair.
            for how in [CDS_TEST, CDS_FULLSCREEN] {
                if ChangeDisplaySettingsExW(name, Some(&d), None, how, None) != DISP_CHANGE_SUCCESSFUL {
                    return None;
                }
            }
            Some(Fitted { device })
        }
    }
}

impl Drop for Fitted {
    fn drop(&mut self) {
        // SAFETY: nome terminado em zero; sem modo, o Windows volta ao que está salvo.
        unsafe { ChangeDisplaySettingsExW(PCWSTR(self.device.as_ptr()), None, None, CDS_TYPE(0), None) };
    }
}

/// A resolução que ocupa a tela de quem assiste com menos aumento ou redução. Entre iguais,
/// a de formato mais parecido e, por fim, a de frequência mais perto da atual.
fn pick(all: &[Mode], now: Mode, (vw, vh): (u32, u32)) -> Option<Mode> {
    if vw < 640 || vh < 480 {
        return None;
    }
    let cost = |m: &Mode| {
        let (x, y) = (vw as f64 / m.w as f64, vh as f64 / m.h as f64);
        x.min(y).ln().abs() + 0.5 * (x / y).ln().abs()
    };
    let rank = |m: &Mode| (cost(m), m.hz.abs_diff(now.hz) as f64);
    let best = *all.iter().filter(|m| m.w >= 640 && m.h >= 480).min_by(|a, b| rank(a).partial_cmp(&rank(b)).unwrap())?;
    ((best.w, best.h) != (now.w, now.h) && cost(&best) < cost(&now)).then_some(best)
}

/// Troca por alguns segundos: `AssistenciaRemota tela 1280 720 [cair]`.
#[cfg(debug_assertions)]
pub fn try_out(w: u32, h: u32, crash: bool) {
    let show = |t: &str| println!("{t}: {}", super::capture::monitors()[0].name);
    show("antes");
    let f = Fitted::new(&super::capture::monitors()[0], (w, h));
    std::thread::sleep(std::time::Duration::from_secs(3));
    show("durante");
    if crash {
        std::process::abort();
    }
    drop(f);
    std::thread::sleep(std::time::Duration::from_secs(2));
    show("depois");
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn escolhe_a_tela_de_quem_assiste() {
        let m = |w, h, hz| Mode { w, h, hz };
        let all = [m(800, 600, 60), m(1280, 720, 60), m(1366, 768, 60), m(1440, 1080, 60), m(1920, 1080, 60), m(1920, 1080, 144), m(2560, 1440, 144), m(3840, 2160, 144)];
        let now = m(3840, 2160, 144);
        assert_eq!(pick(&all, now, (1366, 768)), Some(m(1366, 768, 60)));
        assert_eq!(pick(&all, now, (1280, 720)), Some(m(1280, 720, 60)));
        assert_eq!(pick(&all, now, (2560, 1600)), Some(m(2560, 1440, 144)), "tablet");
        assert_eq!(pick(&all, now, (2400, 1080)), Some(m(1920, 1080, 144)), "celular");
        assert_eq!(pick(&all, now, (3840, 2160)), None);
        assert_eq!(pick(&all, m(1920, 1080, 60), (3840, 2160)), Some(m(3840, 2160, 144)), "também sobe");
        assert_eq!(pick(&all[..5], m(1920, 1080, 60), (3840, 2160)), None, "o monitor não vai além");
        assert_eq!(pick(&all, now, (0, 0)), None, "versão antiga não diz o tamanho");
    }
}
