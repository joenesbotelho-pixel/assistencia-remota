//! Captura do monitor pela DXGI Desktop Duplication: o Windows entrega o quadro já
//! composto, como textura, assim que ele muda. Pega também jogos em tela cheia.
use super::Gpu;
use std::time::Duration;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;
use windows::Win32::Graphics::Dxgi::*;

pub struct Monitor {
    pub adapter: IDXGIAdapter1,
    pub output: IDXGIOutput1,
    pub name: String,
    /// Posição na área de trabalho do Windows.
    pub rect: RECT,
}

pub fn monitors() -> Vec<Monitor> {
    let mut all = vec![];
    // SAFETY: enumeração simples; os índices param no primeiro erro.
    unsafe {
        let Ok(f) = CreateDXGIFactory1::<IDXGIFactory1>() else { return all };
        for a in (0..).map_while(|i| f.EnumAdapters1(i).ok()) {
            for o in (0..).map_while(|i| a.EnumOutputs(i).ok()) {
                let (Ok(d), Ok(o1)) = (o.GetDesc(), o.cast::<IDXGIOutput1>()) else { continue };
                let r = d.DesktopCoordinates;
                let name = format!("Tela {} ({}×{})", all.len() + 1, r.right - r.left, r.bottom - r.top);
                all.push(Monitor { adapter: a.clone(), output: o1, name, rect: r });
            }
        }
    }
    all
}

/// Desenho do ponteiro, em BGRA. Vai separado do vídeo para o ponteiro andar sem atraso.
#[derive(Clone, PartialEq, Debug)]
pub struct Pointer {
    pub w: u32,
    pub h: u32,
    pub hot: (i32, i32),
    pub bgra: Vec<u8>,
}

pub struct Capture {
    dup: IDXGIOutputDuplication,
    /// Última imagem, guardada para reenviar quando a tela para.
    pub image: ID3D11Texture2D,
    pub w: u32,
    pub h: u32,
    pub rotation: DXGI_MODE_ROTATION,
    ctx: ID3D11DeviceContext,
}

pub enum Grab {
    /// Imagem nova, já copiada para `image`.
    Frame,
    Nothing,
    /// Mudou a resolução ou entrou outra área de trabalho: é preciso recriar.
    Lost,
}

impl Capture {
    pub fn new(gpu: &Gpu, m: &Monitor) -> Result<Capture> {
        // SAFETY: a duplicação pertence ao dispositivo criado na mesma placa do monitor.
        unsafe {
            // Pedir só BGRA de 8 bits faz o Windows converter as telas HDR.
            let dup = match m.output.cast::<IDXGIOutput5>() {
                Ok(o) => o.DuplicateOutput1(&gpu.dev, 0, &[DXGI_FORMAT_B8G8R8A8_UNORM]).or_else(|_| m.output.DuplicateOutput(&gpu.dev))?,
                Err(_) => m.output.DuplicateOutput(&gpu.dev)?,
            };
            let d = dup.GetDesc();
            // `ModeDesc` traz o tamanho em pé; a textura vem sempre deitada.
            let turned = matches!(d.Rotation, DXGI_MODE_ROTATION_ROTATE90 | DXGI_MODE_ROTATION_ROTATE270);
            let (w, h) = (d.ModeDesc.Width, d.ModeDesc.Height);
            let (tw, th) = if turned { (h, w) } else { (w, h) };
            let image = gpu.texture(tw, th, DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET | D3D11_BIND_SHADER_RESOURCE)?;
            Ok(Capture { dup, image, w, h, rotation: d.Rotation, ctx: gpu.ctx.clone() })
        }
    }

    pub fn next(&mut self, wait: Duration, mut on_pointer: impl FnMut(Pointer)) -> Grab {
        // SAFETY: a textura só é usada entre AcquireNextFrame e ReleaseFrame.
        unsafe {
            let (mut info, mut res) = (DXGI_OUTDUPL_FRAME_INFO::default(), None);
            match self.dup.AcquireNextFrame(wait.as_millis() as u32, &mut info, &mut res) {
                Ok(()) => {}
                Err(e) if e.code() == DXGI_ERROR_WAIT_TIMEOUT => return Grab::Nothing,
                Err(_) => return Grab::Lost,
            }
            if info.PointerShapeBufferSize > 0 {
                let mut buf = vec![0u8; info.PointerShapeBufferSize as usize];
                let (mut need, mut shape) = (0, DXGI_OUTDUPL_POINTER_SHAPE_INFO::default());
                if self.dup.GetFramePointerShape(buf.len() as u32, buf.as_mut_ptr() as _, &mut need, &mut shape).is_ok() {
                    if let Some(p) = pointer(&shape, &buf) {
                        on_pointer(p);
                    }
                }
            }
            let mut got = Grab::Nothing;
            if info.LastPresentTime != 0 {
                if let Some(t) = res.and_then(|r| r.cast::<ID3D11Texture2D>().ok()) {
                    self.ctx.CopyResource(&self.image, &t);
                    got = Grab::Frame;
                }
            }
            if self.dup.ReleaseFrame().is_err() {
                return Grab::Lost;
            }
            got
        }
    }
}

/// Converte os três formatos de ponteiro do Windows para BGRA com transparência.
fn pointer(s: &DXGI_OUTDUPL_POINTER_SHAPE_INFO, buf: &[u8]) -> Option<Pointer> {
    let (w, pitch) = (s.Width as usize, s.Pitch as usize);
    let mono = s.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32;
    let h = s.Height as usize / if mono { 2 } else { 1 };
    if w == 0 || h == 0 || w > 512 || h > 512 || buf.len() < pitch * s.Height as usize || pitch < if mono { w.div_ceil(8) } else { w * 4 } {
        return None;
    }
    let mut out = Vec::with_capacity(w * h * 4);
    for y in 0..h {
        for x in 0..w {
            if mono {
                let bit = |row: usize| buf[row * pitch + x / 8] >> (7 - x % 8) & 1 == 1;
                out.extend(match (bit(y), bit(y + h)) {
                    (false, false) => [0, 0, 0, 255],
                    (false, true) => [255; 4],
                    (true, false) => [0; 4],
                    // Inverte o fundo (cursor de texto); preto é o que mais se lê.
                    (true, true) => [0, 0, 0, 255],
                });
            } else {
                let p = &buf[y * pitch + x * 4..][..4];
                let masked = s.Type == DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MASKED_COLOR.0 as u32;
                out.extend(match (masked, p[3]) {
                    (false, _) => [p[0], p[1], p[2], p[3]],
                    (true, 0) => [p[0], p[1], p[2], 255],
                    (true, _) if p[..3] == [0, 0, 0] => [0; 4],
                    (true, _) => [0, 0, 0, 255],
                });
            }
        }
    }
    Some(Pointer { w: w as u32, h: h as u32, hot: (s.HotSpot.x, s.HotSpot.y), bgra: out })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ponteiro_monocromatico() {
        // 8x1: máscara E = 0b0011_0000…, máscara OU = 0b0101_0000…
        let s = DXGI_OUTDUPL_POINTER_SHAPE_INFO { Type: DXGI_OUTDUPL_POINTER_SHAPE_TYPE_MONOCHROME.0 as u32, Width: 8, Height: 2, Pitch: 1, ..Default::default() };
        let p = pointer(&s, &[0b0011_0000, 0b0101_0000]).unwrap();
        assert_eq!((p.w, p.h), (8, 1));
        assert_eq!(p.bgra[..16], [0, 0, 0, 255, 255, 255, 255, 255, 0, 0, 0, 0, 0, 0, 0, 255]);
        assert!(pointer(&s, &[0]).is_none(), "buffer curto não pode estourar");
    }
}
