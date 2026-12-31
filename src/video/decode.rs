//! Decodificação pelo FFmpeg: na placa por D3D11VA, ou no processador se ela não abrir
//! o formato. Não depende das extensões de vídeo da loja do Windows.
use super::*;
use windows::Win32::Foundation::RECT;

pub struct Decoder {
    cx: Context,
    pkt: *mut ff::AVPacket,
    gpu: Gpu,
    /// Caminho do processador: textura de escrita e a que vai para a tela.
    upload: Option<(u32, u32, ID3D11Texture2D, ID3D11Texture2D)>,
    pub hardware: bool,
}

/// Vale só durante a chamada: depois, o decodificador reaproveita a textura.
pub struct Picture<'a> {
    pub texture: &'a ID3D11Texture2D,
    pub slice: u32,
    pub area: RECT,
}

const MAX_SIDE: i32 = 8192;

unsafe extern "C" fn choose(_: *mut ff::AVCodecContext, list: *const ff::AVPixelFormat) -> ff::AVPixelFormat {
    use ff::AVPixelFormat::*;
    let all: Vec<_> = (0..).map(|i| *list.add(i)).take_while(|f| *f != AV_PIX_FMT_NONE).collect();
    [AV_PIX_FMT_D3D11, AV_PIX_FMT_YUV420P, AV_PIX_FMT_YUVJ420P].into_iter().find(|f| all.contains(f)).unwrap_or(AV_PIX_FMT_NONE)
}

impl Decoder {
    pub fn new(gpu: &Gpu, codec: Codec, hardware: bool) -> Result<Decoder> {
        // SAFETY: segue a ordem de criação da libavcodec; tudo é solto pelos tipos donos.
        unsafe {
            let c = ff::avcodec_find_decoder(match codec {
                Codec::H264 => ff::AVCodecID::AV_CODEC_ID_H264,
                Codec::Hevc => ff::AVCodecID::AV_CODEC_ID_HEVC,
            });
            if c.is_null() {
                return Err(fail("formato desconhecido"));
            }
            let d = Decoder { cx: Context(ff::avcodec_alloc_context3(c)), pkt: ff::av_packet_alloc(), gpu: gpu.clone(), upload: None, hardware };
            if d.cx.0.is_null() || d.pkt.is_null() {
                return Err(fail("sem memória"));
            }
            let x = &mut *d.cx.0;
            x.flags |= ff::AV_CODEC_FLAG_LOW_DELAY as i32;
            x.thread_type = ff::FF_THREAD_SLICE as i32;
            x.thread_count = if hardware { 1 } else { 0 };
            if hardware {
                let dev = gpu.for_ffmpeg()?;
                x.hw_device_ctx = ff::av_buffer_ref(dev.0);
                x.get_format = Some(choose);
                // A imagem que está na tela segura uma textura a mais.
                x.extra_hw_frames = 4;
            }
            check(ff::avcodec_open2(d.cx.0, c, std::ptr::null_mut()), "abrir decodificador")?;
            Ok(d)
        }
    }

    pub fn decode(&mut self, data: &[u8], mut on: impl FnMut(Picture)) -> Result<()> {
        // SAFETY: `av_new_packet` reserva também a folga que os leitores de bits exigem.
        unsafe {
            check(ff::av_new_packet(self.pkt, data.len() as i32), "pacote")?;
            std::ptr::copy_nonoverlapping(data.as_ptr(), (*self.pkt).data, data.len());
            let r = ff::avcodec_send_packet(self.cx.0, self.pkt);
            ff::av_packet_unref(self.pkt);
            check(r, "decodificar")?;
            loop {
                let f = Frame::new();
                let r = ff::avcodec_receive_frame(self.cx.0, f.0);
                if r == -ff::EAGAIN || r == ff::AVERROR_EOF {
                    return Ok(());
                }
                check(r, "decodificar")?;
                let q = &*f.0;
                if q.width < 2 || q.height < 2 || q.width > MAX_SIDE || q.height > MAX_SIDE {
                    return Err(fail("tamanho de imagem inválido"));
                }
                let area = RECT { left: 0, top: 0, right: q.width & !1, bottom: q.height & !1 };
                if q.format == ff::AVPixelFormat::AV_PIX_FMT_D3D11 as i32 {
                    let raw = q.data[0] as *mut c_void;
                    let texture = ID3D11Texture2D::from_raw_borrowed(&raw).ok_or_else(|| fail("quadro sem textura"))?;
                    on(Picture { texture, slice: q.data[1] as usize as u32, area });
                } else {
                    self.hardware = false;
                    on(Picture { texture: self.upload(q)?, slice: 0, area });
                }
            }
        }
    }

    /// Leva à placa um quadro decodificado no processador, juntando U e V.
    unsafe fn upload(&mut self, q: &ff::AVFrame) -> Result<&ID3D11Texture2D> {
        use ff::AVPixelFormat::*;
        if q.format != AV_PIX_FMT_YUV420P as i32 && q.format != AV_PIX_FMT_YUVJ420P as i32 {
            return Err(fail("formato de cor não suportado"));
        }
        let (w, h) = (q.width as u32 & !1, q.height as u32 & !1);
        if !self.upload.as_ref().is_some_and(|u| (u.0, u.1) == (w, h)) {
            let write = self.gpu.staging(w, h, D3D11_CPU_ACCESS_WRITE)?;
            self.upload = Some((w, h, write, self.gpu.texture(w, h, Common::DXGI_FORMAT_NV12, D3D11_BIND_RENDER_TARGET)?));
        }
        let (_, _, write, show) = self.upload.as_ref().unwrap();
        let mut m = D3D11_MAPPED_SUBRESOURCE::default();
        self.gpu.ctx.Map(write, 0, D3D11_MAP_WRITE, 0, Some(&mut m))?;
        let (w, h, pitch) = (w as usize, h as usize, m.RowPitch as usize);
        let line = |plane: usize, y: usize, n: usize| std::slice::from_raw_parts(q.data[plane].offset(y as isize * q.linesize[plane] as isize), n);
        for y in 0..h {
            std::slice::from_raw_parts_mut((m.pData as *mut u8).add(y * pitch), w).copy_from_slice(line(0, y, w));
        }
        for y in 0..h / 2 {
            let to = std::slice::from_raw_parts_mut((m.pData as *mut u8).add((h + y) * pitch), w);
            for ((o, u), v) in to.chunks_exact_mut(2).zip(line(1, y, w / 2)).zip(line(2, y, w / 2)) {
                (o[0], o[1]) = (*u, *v);
            }
        }
        self.gpu.ctx.Unmap(write, 0);
        self.gpu.ctx.CopyResource(show, write);
        Ok(show)
    }
}

impl Drop for Decoder {
    fn drop(&mut self) {
        // SAFETY: somos donos do pacote.
        unsafe { ff::av_packet_free(&mut self.pkt) }
    }
}

/// Formatos que vale a pena receber. H.264 sempre; HEVC só com ajuda da placa, porque
/// em 4K o processador não acompanha.
pub fn accepts(gpu: &Gpu) -> Vec<Codec> {
    // SAFETY: consultas simples ao driver.
    let hevc = unsafe {
        gpu.dev.cast::<ID3D11VideoDevice>().and_then(|v| v.CheckVideoDecoderFormat(&D3D11_DECODER_PROFILE_HEVC_VLD_MAIN, Common::DXGI_FORMAT_NV12)).is_ok_and(|b| b.as_bool())
    };
    if hevc { vec![Codec::Hevc, Codec::H264] } else { vec![Codec::H264] }
}
