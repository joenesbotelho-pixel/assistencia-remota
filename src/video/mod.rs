//! Caminho do vídeo: captura → NV12 → codificador e, do outro lado, decodificador → tela.
//! Quando a placa codifica e decodifica, a imagem crua nunca sai dela. Quando não, o
//! FFmpeg faz o mesmo trabalho no processador.
pub mod capture;
pub mod convert;
pub mod decode;
pub mod encode;
pub mod measure;

use ffmpeg_sys_next as ff;
use serde::{Deserialize, Serialize};
use std::ffi::{c_void, CStr};
use windows::core::{Interface, Result};
use windows::Win32::Foundation::{E_FAIL, HMODULE};
use windows::Win32::Graphics::Direct3D::*;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::*;

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Codec {
    /// Metade dos bits para a mesma imagem; só entra se os dois lados o fazem na placa.
    Hevc,
    /// Qualquer computador abre.
    H264,
}

impl Codec {
    pub const ALL: [Codec; 2] = [Codec::Hevc, Codec::H264];

    pub fn name(self) -> &'static str {
        match self {
            Codec::H264 => "H.264",
            Codec::Hevc => "HEVC",
        }
    }
}

/// Leva para outra thread um objeto que só uma thread usa por vez, ou o D3D11 com
/// proteção de multithread ligada.
pub struct Free<T>(pub T);
// SAFETY: veja acima; é a condição para usar este tipo.
unsafe impl<T> Send for Free<T> {}

#[derive(Clone)]
pub struct Gpu {
    pub dev: ID3D11Device,
    pub ctx: ID3D11DeviceContext,
    /// Fabricante, pelo código PCI.
    pub vendor: u32,
}

impl Gpu {
    /// Na placa pedida ou, sem pedido, na padrão do Windows.
    pub fn new(adapter: Option<&IDXGIAdapter1>) -> Result<Gpu> {
        // SAFETY: chamadas de criação com ponteiros locais válidos.
        unsafe {
            let (mut dev, mut ctx) = (None, None);
            let base: Option<IDXGIAdapter> = adapter.map(|a| a.cast()).transpose()?;
            let kind = if base.is_some() { D3D_DRIVER_TYPE_UNKNOWN } else { D3D_DRIVER_TYPE_HARDWARE };
            let flags = D3D11_CREATE_DEVICE_BGRA_SUPPORT | D3D11_CREATE_DEVICE_VIDEO_SUPPORT;
            let levels = [D3D_FEATURE_LEVEL_11_1, D3D_FEATURE_LEVEL_11_0];
            D3D11CreateDevice(base.as_ref(), kind, HMODULE::default(), flags, Some(&levels), D3D11_SDK_VERSION, Some(&mut dev), None, Some(&mut ctx))?;
            let (dev, ctx) = (dev.unwrap(), ctx.unwrap());
            let _ = dev.cast::<ID3D11Multithread>()?.SetMultithreadProtected(true);
            let dxgi: IDXGIDevice1 = dev.cast()?;
            // Com um jogo ocupando a placa, a captura não pode ficar no fim da fila.
            let _ = dxgi.SetGPUThreadPriority(7);
            let _ = dxgi.SetMaximumFrameLatency(1);
            let vendor = dxgi.GetAdapter()?.GetDesc()?.VendorId;
            Ok(Gpu { dev, ctx, vendor })
        }
    }

    pub fn texture(&self, w: u32, h: u32, format: Common::DXGI_FORMAT, bind: D3D11_BIND_FLAG) -> Result<ID3D11Texture2D> {
        self.any_texture(w, h, format, D3D11_USAGE_DEFAULT, bind.0 as u32, 0)
    }

    /// Textura que o processador lê ou escreve, para o caminho sem codificador na placa.
    pub fn staging(&self, w: u32, h: u32, access: D3D11_CPU_ACCESS_FLAG) -> Result<ID3D11Texture2D> {
        self.any_texture(w, h, Common::DXGI_FORMAT_NV12, D3D11_USAGE_STAGING, 0, access.0 as u32)
    }

    fn any_texture(&self, w: u32, h: u32, format: Common::DXGI_FORMAT, usage: D3D11_USAGE, bind: u32, cpu: u32) -> Result<ID3D11Texture2D> {
        let d = D3D11_TEXTURE2D_DESC {
            Width: w,
            Height: h,
            MipLevels: 1,
            ArraySize: 1,
            Format: format,
            SampleDesc: Common::DXGI_SAMPLE_DESC { Count: 1, Quality: 0 },
            Usage: usage,
            BindFlags: bind,
            CPUAccessFlags: cpu,
            ..Default::default()
        };
        let mut t = None;
        // SAFETY: descrição e saída são locais.
        unsafe { self.dev.CreateTexture2D(&d, None, Some(&mut t))? };
        Ok(t.unwrap())
    }

    /// Apresenta este dispositivo ao FFmpeg.
    unsafe fn for_ffmpeg(&self) -> Result<Buf> {
        // Início de `AVD3D11VADeviceContext`; o resto o FFmpeg preenche.
        #[repr(C)]
        struct D3d11 {
            device: *mut c_void,
        }
        let b = Buf(ff::av_hwdevice_ctx_alloc(ff::AVHWDeviceType::AV_HWDEVICE_TYPE_D3D11VA));
        if b.0.is_null() {
            return Err(fail("sem memória"));
        }
        let c = &mut *((*b.0).data as *mut ff::AVHWDeviceContext);
        (*(c.hwctx as *mut D3d11)).device = self.dev.clone().into_raw(); // o FFmpeg solta no fim
        check(ff::av_hwdevice_ctx_init(b.0), "D3D11 no FFmpeg")?;
        Ok(b)
    }
}

/// Referência contada do FFmpeg.
struct Buf(*mut ff::AVBufferRef);

impl Drop for Buf {
    fn drop(&mut self) {
        // SAFETY: somos donos desta referência.
        unsafe { ff::av_buffer_unref(&mut self.0) }
    }
}

struct Frame(*mut ff::AVFrame);

impl Frame {
    fn new() -> Frame {
        // SAFETY: só falha sem memória.
        let f = unsafe { ff::av_frame_alloc() };
        assert!(!f.is_null(), "sem memória");
        Frame(f)
    }
}

impl Drop for Frame {
    fn drop(&mut self) {
        // SAFETY: somos donos deste quadro.
        unsafe { ff::av_frame_free(&mut self.0) }
    }
}

struct Context(*mut ff::AVCodecContext);

impl Drop for Context {
    fn drop(&mut self) {
        // SAFETY: somos donos deste contexto.
        unsafe { ff::avcodec_free_context(&mut self.0) }
    }
}

pub fn fail(msg: impl AsRef<str>) -> windows::core::Error {
    windows::core::Error::new(E_FAIL, msg.as_ref())
}

fn check(r: i32, what: &str) -> Result<i32> {
    if r >= 0 {
        return Ok(r);
    }
    let mut b = [0; 128];
    // SAFETY: o texto cabe e termina em zero.
    let text = unsafe {
        ff::av_strerror(r, b.as_mut_ptr(), b.len());
        CStr::from_ptr(b.as_ptr()).to_string_lossy().into_owned()
    };
    Err(fail(format!("{what}: {text}")))
}

/// Cabe em `max` mantendo a proporção, sem ampliar; os codecs exigem lados pares.
pub fn fit(w: u32, h: u32, max: (u32, u32)) -> (u32, u32) {
    let k = (max.0 as f64 / w as f64).min(max.1 as f64 / h as f64).min(1.0);
    let even = |x: f64| ((x.round() as u32) & !1).max(16);
    (even(w as f64 * k), even(h as f64 * k))
}

#[cfg(test)]
mod tests {
    use super::convert::Convert;
    use super::decode::Decoder;
    use super::encode::{choices, Encoder, Settings};
    use super::*;
    use std::time::Instant;

    const W: u32 = 1280;
    const H: u32 = 720;
    /// Vermelho, verde, azul e cinza, um por quadrante, em BGRA.
    const COLORS: [[u8; 4]; 4] = [[20, 20, 220, 255], [30, 200, 30, 255], [220, 40, 40, 255], [128, 128, 128, 255]];

    /// Desenha, codifica, decodifica e lê de volta a cor do meio de cada quadrante.
    unsafe fn trip(gpu: &Gpu, codec: Codec, id: &'static str, hardware: bool) -> Result<[[u8; 4]; 4]> {
        let bgra = Common::DXGI_FORMAT_B8G8R8A8_UNORM;
        let (from, to) = (gpu.texture(W, H, bgra, D3D11_BIND_RENDER_TARGET)?, gpu.texture(W, H, bgra, D3D11_BIND_RENDER_TARGET)?);
        let px: Vec<u8> = (0..W * H).flat_map(|i| COLORS[((i % W >= W / 2) as usize) + 2 * ((i / W >= H / 2) as usize)]).collect();
        gpu.ctx.UpdateSubresource(&from, 0, None, px.as_ptr() as _, W * 4, 0);
        let mut enc = Encoder::open(gpu, codec, id, id, &Settings { w: W, h: H, fps: 60, bitrate: 10_000_000 })?;
        let (conv, back) = (Convert::new(gpu, (W, H), (W, H), true)?, Convert::new(gpu, (W, H), (W, H), false)?);
        let mut dec = Decoder::new(gpu, codec, hardware)?;
        let mut shown = 0;
        for i in 0..5 {
            conv.run(&from, 0, &enc.canvas()?, None, None)?;
            let mut out = vec![];
            enc.encode(i == 0, Instant::now(), |p| out.push(p))?;
            assert!(i > 0 || out[0].key, "o primeiro quadro tem de ser chave");
            for p in out {
                dec.decode(&p.data, |pic| {
                    assert_eq!((pic.area.right, pic.area.bottom), (W as i32, H as i32));
                    back.run(pic.texture, pic.slice, &to, Some(pic.area), None).unwrap();
                    shown += 1;
                })?;
            }
        }
        assert_eq!(shown, 5, "cada quadro tem de sair na hora");
        let read = gpu.any_texture(W, H, bgra, D3D11_USAGE_STAGING, 0, D3D11_CPU_ACCESS_READ.0 as u32)?;
        gpu.ctx.CopyResource(&read, &to);
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        gpu.ctx.Map(&read, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
        let at = |x: u32, y: u32| *((m.pData as *const u8).add((y * m.RowPitch + x * 4) as usize) as *const [u8; 4]);
        let got = [at(W / 4, H / 4), at(W * 3 / 4, H / 4), at(W / 4, H * 3 / 4), at(W * 3 / 4, H * 3 / 4)];
        gpu.ctx.Unmap(&read, 0);
        Ok(got)
    }

    #[test]
    fn cores_chegam_certas_em_cada_codificador() {
        let gpu = Gpu::new(None).unwrap();
        let mut worked = vec![];
        for codec in Codec::ALL {
            for (id, ..) in choices(codec) {
                for hardware in [true, false] {
                    // SAFETY: tudo local e desta thread.
                    let Ok(got) = (unsafe { trip(&gpu, codec, id, hardware) }) else { continue };
                    let far = got.iter().zip(&COLORS).flat_map(|(a, b)| (0..3).map(move |i| a[i].abs_diff(b[i]))).max().unwrap();
                    println!("{id} placa={hardware}: maior diferença {far}");
                    assert!(far <= 8, "{id}: {got:?}");
                    worked.push(*id);
                }
            }
        }
        assert!(worked.contains(&"libx264"), "o processador tem de funcionar em qualquer PC");
    }

    /// Memória só deste processo, em MB.
    fn memory() -> f64 {
        use windows::Win32::System::ProcessStatus::*;
        let mut c = PROCESS_MEMORY_COUNTERS_EX { cb: size_of::<PROCESS_MEMORY_COUNTERS_EX>() as u32, ..Default::default() };
        // SAFETY: estrutura local com o tamanho informado.
        unsafe { GetProcessMemoryInfo(windows::Win32::System::Threading::GetCurrentProcess(), &mut c as *mut _ as _, c.cb).unwrap() };
        c.PrivateUsage as f64 / 1e6
    }

    /// Demorado: `cargo test memoria -- --ignored --nocapture --test-threads=1`.
    #[test]
    #[ignore]
    fn memoria_nao_cresce() {
        let gpu = Gpu::new(None).unwrap();
        for (codec, id) in [(Codec::Hevc, "hevc_amf"), (Codec::Hevc, "hevc_qsv:mem"), (Codec::H264, "h264_qsv:mem"), (Codec::H264, "libx264")] {
            let s = Settings { w: W, h: H, fps: 60, bitrate: 10_000_000 };
            let Ok(mut enc) = Encoder::open(&gpu, codec, id, id, &s) else { continue };
            let conv = Convert::new(&gpu, (W, H), (W, H), true).unwrap();
            let back = Convert::new(&gpu, (W, H), (W, H), false).unwrap();
            let bgra = Common::DXGI_FORMAT_B8G8R8A8_UNORM;
            let (from, to) = (gpu.texture(W, H, bgra, D3D11_BIND_RENDER_TARGET).unwrap(), gpu.texture(W, H, bgra, D3D11_BIND_RENDER_TARGET).unwrap());
            let mut dec = Decoder::new(&gpu, codec, true).unwrap();
            let mut marks = vec![];
            for i in 0..1500 {
                if i % 300 == 0 {
                    marks.push(memory().round());
                }
                conv.run(&from, 0, &enc.canvas().unwrap(), None, None).unwrap();
                enc.encode(i == 0, Instant::now(), |p| dec.decode(&p.data, |pic| back.run(pic.texture, pic.slice, &to, Some(pic.area), None).unwrap()).unwrap()).unwrap();
            }
            println!("{id}: 1500 quadros {marks:?} MB");
            let mut marks = vec![];
            for i in 0..40 {
                if i % 8 == 0 {
                    marks.push(memory().round());
                }
                enc.set_bitrate(5_000_000 + i * 200_000).unwrap();
                conv.run(&from, 0, &enc.canvas().unwrap(), None, None).unwrap();
                enc.encode(true, Instant::now(), |_| ()).unwrap();
            }
            println!("{id}: 40 trocas de taxa {marks:?} MB");
        }
    }
}
