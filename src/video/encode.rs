//! Codificação pelo FFmpeg. Tenta a placa de vídeo, seja NVIDIA, AMD, Intel ou outra
//! que o Windows conheça, e termina no processador, que sempre funciona.
use super::*;
use std::ffi::CString;
use std::time::{Duration, Instant};
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_NV12;

pub struct Packet {
    pub key: bool,
    /// Instante da captura do quadro.
    pub born: Instant,
    pub data: Vec<u8>,
}

/// Codificador do FFmpeg, nome para mostrar e fabricante da placa do monitor (0 = qualquer).
/// Com `:mem`, a imagem passa pela memória: um pouco mais lento, mas serve quando a tela
/// está em uma placa e o codificador em outra, e em drivers que não dividem o dispositivo.
type Choice = (&'static str, &'static str, u32);
const HEVC: [Choice; 6] = [
    ("hevc_nvenc", "NVIDIA NVENC", 0x10DE),
    ("hevc_amf", "AMD AMF", 0x1002),
    ("hevc_qsv", "Intel QuickSync", 0x8086),
    ("hevc_nvenc:mem", "NVIDIA NVENC", 0),
    ("hevc_qsv:mem", "Intel QuickSync", 0),
    ("hevc_mf", "placa de vídeo", 0),
];
const H264: [Choice; 7] = [
    ("h264_nvenc", "NVIDIA NVENC", 0x10DE),
    ("h264_amf", "AMD AMF", 0x1002),
    ("h264_qsv", "Intel QuickSync", 0x8086),
    ("h264_nvenc:mem", "NVIDIA NVENC", 0),
    ("h264_qsv:mem", "Intel QuickSync", 0),
    ("h264_mf", "placa de vídeo", 0),
    ("libx264", "processador", 0),
];
/// No processador, mais que isto custa atraso e toma o lugar do jogo.
const SOFT_MAX: (u32, u32) = (1920, 1080);

pub struct Settings {
    pub w: u32,
    pub h: u32,
    pub fps: u32,
    /// Bits por segundo.
    pub bitrate: u32,
}

pub struct Encoder {
    cx: Context,
    pkt: *mut ff::AVPacket,
    kind: Kind,
    count: i64,
    pub codec: Codec,
    pub name: String,
    pub w: u32,
    pub h: u32,
    pub bitrate: u32,
    fps: u32,
    pub choice: &'static str,
    gpu: Gpu,
}

enum Kind {
    /// Quadros da própria placa; `qsv` é a vista deles para a Intel.
    Gpu { pool: Buf, qsv: Option<Buf>, now: Option<(Frame, ID3D11Texture2D)> },
    Cpu { canvas: ID3D11Texture2D, read: ID3D11Texture2D },
}

pub fn choices(codec: Codec) -> &'static [Choice] {
    if codec == Codec::Hevc { &HEVC } else { &H264 }
}

impl Encoder {
    /// O melhor codificador entre os formatos que quem assiste abre, em ordem de preferência.
    /// `skip` são os que já falharam nesta sessão.
    pub fn best(gpu: &Gpu, accepts: &[Codec], skip: &[&str], s: &Settings) -> Result<Encoder> {
        let mut last = fail("nenhum codificador disponível");
        for codec in Codec::ALL.into_iter().filter(|c| accepts.contains(c)) {
            for (id, label, vendor) in choices(codec) {
                if (*vendor != 0 && *vendor != gpu.vendor) || skip.contains(id) {
                    continue;
                }
                match Encoder::open(gpu, codec, id, label, s) {
                    Ok(e) => return Ok(e),
                    Err(e) => {
                        eprintln!("{id}: {}", e.message());
                        last = e;
                    }
                }
            }
        }
        Err(last)
    }

    /// Abre um codificador específico e confirma que ele entrega um quadro.
    pub fn open(gpu: &Gpu, codec: Codec, id: &'static str, label: &str, s: &Settings) -> Result<Encoder> {
        let mut e = Self::build(gpu, codec, id, label, s)?;
        // Há driver que abre sem erro e só falha ao codificar.
        e.canvas()?;
        let mut got = false;
        e.encode(true, Instant::now(), |_| got = true)?;
        if got { Ok(e) } else { Err(fail("não entregou o quadro de teste")) }
    }

    fn build(gpu: &Gpu, codec: Codec, id: &'static str, label: &str, s: &Settings) -> Result<Encoder> {
        let soft = id == "libx264";
        let (w, h) = if soft { fit(s.w, s.h, SOFT_MAX) } else { (s.w & !1, s.h & !1) };
        let (base, memory) = id.strip_suffix(":mem").map_or((id, soft), |b| (b, true));
        let ffname = CString::new(base).unwrap();
        // SAFETY: segue a ordem de criação da libavcodec; tudo é solto pelos tipos donos.
        unsafe {
            let c = ff::avcodec_find_encoder_by_name(ffname.as_ptr());
            if c.is_null() {
                return Err(fail("não existe nesta versão do FFmpeg"));
            }
            let cx = Context(ff::avcodec_alloc_context3(c));
            let pkt = ff::av_packet_alloc();
            if cx.0.is_null() || pkt.is_null() {
                return Err(fail("sem memória"));
            }
            let kind = if memory {
                Kind::Cpu { canvas: gpu.texture(w, h, DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET)?, read: gpu.staging(w, h, D3D11_CPU_ACCESS_READ)? }
            } else {
                gpu_frames(gpu, w, h, base.ends_with("_qsv"))?
            };
            // A partir daqui, o `Drop` do codificador cuida do pacote.
            let e = Encoder { cx, pkt, kind, count: 0, codec, name: format!("{} ({label})", codec.name()), w, h, bitrate: s.bitrate, fps: s.fps, choice: id, gpu: gpu.clone() };
            let x = &mut *e.cx.0;
            (x.width, x.height) = (w as i32, h as i32);
            x.time_base = ff::AVRational { num: 1, den: s.fps as i32 };
            x.framerate = ff::AVRational { num: s.fps as i32, den: 1 };
            // Quadro-chave só quando pedido: ele é grande e, se periódico, dá um soluço na rede.
            x.gop_size = i16::MAX as i32;
            x.max_b_frames = 0;
            x.flags |= ff::AV_CODEC_FLAG_LOW_DELAY as i32;
            x.colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
            x.color_primaries = ff::AVColorPrimaries::AVCOL_PRI_BT709;
            x.color_trc = ff::AVColorTransferCharacteristic::AVCOL_TRC_BT709;
            x.color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
            rate(x, s.bitrate, s.fps);
            match &e.kind {
                Kind::Cpu { .. } => {
                    x.pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_NV12;
                    // Fatias, e não quadros, em paralelo: quadros em paralelo atrasam.
                    x.thread_type = ff::FF_THREAD_SLICE as i32;
                }
                Kind::Gpu { pool, qsv, .. } => {
                    x.pix_fmt = if qsv.is_some() { ff::AVPixelFormat::AV_PIX_FMT_QSV } else { ff::AVPixelFormat::AV_PIX_FMT_D3D11 };
                    x.sw_pix_fmt = ff::AVPixelFormat::AV_PIX_FMT_NV12;
                    x.hw_frames_ctx = ff::av_buffer_ref(qsv.as_ref().unwrap_or(pool).0);
                }
            }
            let family = base.rsplit('_').next().unwrap_or(base);
            let options: &[(&str, &str)] = match family {
                "nvenc" => &[("preset", "p3"), ("tune", "ull"), ("rc", "cbr"), ("delay", "0"), ("zerolatency", "1"), ("forced-idr", "1")],
                "amf" => &[("usage", "ultralowlatency"), ("quality", "speed"), ("rc", "cbr"), ("latency", "1"), ("async_depth", "1"), ("forced_idr", "1"), ("filler_data", "0"), ("preanalysis", "0")],
                "qsv" => &[("preset", "veryfast"), ("async_depth", "1"), ("forced_idr", "1"), ("low_delay_brc", "1"), ("scenario", "remotegaming")],
                "mf" => &[("hw_encoding", "1"), ("rate_control", "cbr"), ("scenario", "display_remoting")],
                _ => &[("preset", "superfast"), ("tune", "zerolatency"), ("forced-idr", "1")],
            };
            for (k, v) in options {
                let (k, v) = (CString::new(*k).unwrap(), CString::new(*v).unwrap());
                // Uma opção que este codificador não conhece não impede o uso.
                ff::av_opt_set((*x).priv_data, k.as_ptr(), v.as_ptr(), 0);
            }
            check(ff::avcodec_open2(e.cx.0, c, std::ptr::null_mut()), "abrir")?;
            Ok(e)
        }
    }

    /// Textura NV12 onde desenhar o próximo quadro.
    pub fn canvas(&mut self) -> Result<ID3D11Texture2D> {
        match &mut self.kind {
            Kind::Cpu { canvas, .. } => Ok(canvas.clone()),
            Kind::Gpu { pool, now, .. } => {
                if now.is_none() {
                    let f = Frame::new();
                    // SAFETY: em quadros D3D11, `data[0]` é a textura; tomamos uma referência própria.
                    unsafe {
                        check(ff::av_hwframe_get_buffer(pool.0, f.0, 0), "quadro na placa")?;
                        let raw = (*f.0).data[0] as *mut c_void;
                        let t = ID3D11Texture2D::from_raw_borrowed(&raw).ok_or_else(|| fail("quadro sem textura"))?.clone();
                        *now = Some((f, t));
                    }
                }
                Ok(now.as_ref().unwrap().1.clone())
            }
        }
    }

    /// Codifica o que foi desenhado em `canvas` e espera o resultado.
    pub fn encode(&mut self, key: bool, born: Instant, mut on: impl FnMut(Packet)) -> Result<()> {
        // SAFETY: os quadros vivem até o fim da chamada; a libavcodec guarda as próprias referências.
        unsafe {
            let mut frame = match &mut self.kind {
                Kind::Gpu { now, qsv, .. } => {
                    let (f, _) = now.take().ok_or_else(|| fail("nada desenhado"))?;
                    self.gpu.ctx.Flush();
                    match qsv {
                        None => f,
                        Some(q) => {
                            let m = Frame::new();
                            (*m.0).format = ff::AVPixelFormat::AV_PIX_FMT_QSV as i32;
                            (*m.0).hw_frames_ctx = ff::av_buffer_ref(q.0);
                            check(ff::av_hwframe_map(m.0, f.0, ff::AV_HWFRAME_MAP_DIRECT as i32 | ff::AV_HWFRAME_MAP_READ as i32), "quadro para a Intel")?;
                            m
                        }
                    }
                }
                Kind::Cpu { canvas, read } => {
                    let f = Frame::new();
                    (*f.0).format = ff::AVPixelFormat::AV_PIX_FMT_NV12 as i32;
                    ((*f.0).width, (*f.0).height) = (self.w as i32, self.h as i32);
                    check(ff::av_frame_get_buffer(f.0, 0), "quadro na memória")?;
                    self.gpu.ctx.CopyResource(&*read, &*canvas);
                    let mut m = D3D11_MAPPED_SUBRESOURCE::default();
                    self.gpu.ctx.Map(&*read, 0, D3D11_MAP_READ, 0, Some(&mut m))?;
                    let (w, h, pitch) = (self.w as usize, self.h as usize, m.RowPitch as usize);
                    for y in 0..h * 3 / 2 {
                        let (plane, row) = if y < h { (0, y) } else { (1, y - h) };
                        let to = (*f.0).data[plane].add(row * (*f.0).linesize[plane] as usize);
                        std::ptr::copy_nonoverlapping((m.pData as *const u8).add(y * pitch), to, w);
                    }
                    self.gpu.ctx.Unmap(&*read, 0);
                    f
                }
            };
            let f = &mut *std::mem::replace(&mut frame.0, std::ptr::null_mut());
            let frame = Frame(f);
            f.pts = self.count;
            self.count += 1;
            f.colorspace = ff::AVColorSpace::AVCOL_SPC_BT709;
            f.color_range = ff::AVColorRange::AVCOL_RANGE_MPEG;
            f.pict_type = if key { ff::AVPictureType::AV_PICTURE_TYPE_I } else { ff::AVPictureType::AV_PICTURE_TYPE_NONE };
            check(ff::avcodec_send_frame(self.cx.0, frame.0), "enviar quadro")?;
            // Alguns drivers respondem "ainda não" em vez de esperar.
            let t = Instant::now();
            let again = -ff::EAGAIN;
            loop {
                let r = ff::avcodec_receive_packet(self.cx.0, self.pkt);
                if r == again {
                    if t.elapsed() > Duration::from_millis(200) {
                        return Ok(());
                    }
                    std::thread::sleep(Duration::from_micros(200));
                    continue;
                }
                check(r, "codificar")?;
                let p = &*self.pkt;
                let done = p.pts >= self.count - 1;
                let data = std::slice::from_raw_parts(p.data, p.size as usize).to_vec();
                on(Packet { key: p.flags & ff::AV_PKT_FLAG_KEY as i32 != 0, born, data });
                ff::av_packet_unref(self.pkt);
                if done {
                    return Ok(());
                }
            }
        }
    }

    /// Muda a taxa no meio da transmissão. Devolve `true` se o próximo quadro precisa ser chave.
    pub fn set_bitrate(&mut self, bits: u32) -> Result<bool> {
        if bits == self.bitrate {
            return Ok(false);
        }
        self.bitrate = bits;
        if self.choice.contains("_nvenc") || self.choice == "libx264" {
            // SAFETY: estes dois releem a taxa a cada quadro.
            unsafe { rate(&mut *self.cx.0, bits, self.fps) };
            return Ok(false);
        }
        // Os outros só leem a taxa ao abrir.
        let s = Settings { w: self.w, h: self.h, fps: self.fps, bitrate: bits };
        let mut new = Self::build(&self.gpu, self.codec, self.choice, "", &s)?;
        new.name = std::mem::take(&mut self.name);
        *self = new;
        Ok(true)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: somos donos do pacote.
        unsafe { ff::av_packet_free(&mut self.pkt) }
    }
}

/// Taxa constante com folga de dois quadros: um quadro grande não forma fila na rede.
fn rate(x: &mut ff::AVCodecContext, bits: u32, fps: u32) {
    x.bit_rate = bits as i64;
    x.rc_max_rate = bits as i64;
    x.rc_buffer_size = (bits / fps * 2) as i32;
}

unsafe fn gpu_frames(gpu: &Gpu, w: u32, h: u32, intel: bool) -> Result<Kind> {
    // Início de `AVD3D11VAFramesContext`.
    #[repr(C)]
    struct D3d11 {
        texture: *mut c_void,
        bind: u32,
        misc: u32,
    }
    let dev = gpu.for_ffmpeg()?;
    let pool = Buf(ff::av_hwframe_ctx_alloc(dev.0));
    if pool.0.is_null() {
        return Err(fail("sem memória"));
    }
    let c = &mut *((*pool.0).data as *mut ff::AVHWFramesContext);
    c.format = ff::AVPixelFormat::AV_PIX_FMT_D3D11;
    c.sw_format = ff::AVPixelFormat::AV_PIX_FMT_NV12;
    (c.width, c.height) = (w as i32, h as i32);
    // Zero: uma textura por quadro, e não um conjunto, que nem todo driver deixa desenhar.
    c.initial_pool_size = 0;
    (*(c.hwctx as *mut D3d11)).bind = D3D11_BIND_RENDER_TARGET.0 as u32;
    check(ff::av_hwframe_ctx_init(pool.0), "quadros na placa")?;
    let mut qsv = None;
    if intel {
        let (mut d, mut f) = (Buf(std::ptr::null_mut()), Buf(std::ptr::null_mut()));
        check(ff::av_hwdevice_ctx_create_derived(&mut d.0, ff::AVHWDeviceType::AV_HWDEVICE_TYPE_QSV, dev.0, 0), "QuickSync")?;
        check(ff::av_hwframe_ctx_create_derived(&mut f.0, ff::AVPixelFormat::AV_PIX_FMT_QSV, d.0, pool.0, ff::AV_HWFRAME_MAP_DIRECT as i32), "quadros para o QuickSync")?;
        qsv = Some(f);
    }
    Ok(Kind::Gpu { pool, qsv, now: None })
}
