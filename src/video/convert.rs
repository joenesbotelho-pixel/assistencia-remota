//! Conversão de cor, giro e escala pelo processador de vídeo da placa.
use super::Gpu;
use std::mem::ManuallyDrop;
use windows::core::{Interface, Result};
use windows::Win32::Foundation::RECT;
use windows::Win32::Graphics::Direct3D11::*;
use windows::Win32::Graphics::Dxgi::Common::*;

pub struct Convert {
    dev: ID3D11VideoDevice,
    ctx: ID3D11VideoContext1,
    list: ID3D11VideoProcessorEnumerator,
    vp: ID3D11VideoProcessor,
}

impl Convert {
    /// `to_yuv`: da tela (RGB) para o codificador; ao contrário, do vídeo para a janela.
    pub fn new(gpu: &Gpu, from: (u32, u32), to: (u32, u32), to_yuv: bool) -> Result<Convert> {
        // SAFETY: criação de objetos com descrições locais.
        unsafe {
            let dev: ID3D11VideoDevice = gpu.dev.cast()?;
            let ctx: ID3D11VideoContext1 = gpu.ctx.cast()?;
            let d = D3D11_VIDEO_PROCESSOR_CONTENT_DESC {
                InputFrameFormat: D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE,
                InputWidth: from.0,
                InputHeight: from.1,
                OutputWidth: to.0,
                OutputHeight: to.1,
                Usage: D3D11_VIDEO_USAGE_PLAYBACK_NORMAL,
                ..Default::default()
            };
            let list = dev.CreateVideoProcessorEnumerator(&d)?;
            let vp = dev.CreateVideoProcessor(&list, 0)?;
            let (rgb, yuv) = (DXGI_COLOR_SPACE_RGB_FULL_G22_NONE_P709, DXGI_COLOR_SPACE_YCBCR_STUDIO_G22_LEFT_P709);
            let (i, o) = if to_yuv { (rgb, yuv) } else { (yuv, rgb) };
            ctx.VideoProcessorSetStreamColorSpace1(&vp, 0, i);
            ctx.VideoProcessorSetOutputColorSpace1(&vp, o);
            // Os "melhoramentos" do driver custam tempo e mudam a imagem.
            ctx.VideoProcessorSetStreamAutoProcessingMode(&vp, 0, false);
            ctx.VideoProcessorSetStreamFrameFormat(&vp, 0, D3D11_VIDEO_FRAME_FORMAT_PROGRESSIVE);
            Ok(Convert { dev, ctx, list, vp })
        }
    }

    pub fn rotate(&self, r: DXGI_MODE_ROTATION) {
        let r = match r {
            DXGI_MODE_ROTATION_ROTATE90 => D3D11_VIDEO_PROCESSOR_ROTATION_90,
            DXGI_MODE_ROTATION_ROTATE180 => D3D11_VIDEO_PROCESSOR_ROTATION_180,
            DXGI_MODE_ROTATION_ROTATE270 => D3D11_VIDEO_PROCESSOR_ROTATION_270,
            _ => return,
        };
        // SAFETY: o processador pertence a este contexto.
        unsafe { self.ctx.VideoProcessorSetStreamRotation(&self.vp, 0, true, r) }
    }

    /// `slice` é a posição no conjunto de texturas; `src` e `dst` são recortes opcionais.
    pub fn run(&self, from: &ID3D11Texture2D, slice: u32, to: &ID3D11Texture2D, src: Option<RECT>, dst: Option<RECT>) -> Result<()> {
        // SAFETY: as vistas vivem até o fim do Blt; o driver guarda as referências de que precisa.
        unsafe {
            let id = D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC {
                ViewDimension: D3D11_VPIV_DIMENSION_TEXTURE2D,
                Anonymous: D3D11_VIDEO_PROCESSOR_INPUT_VIEW_DESC_0 { Texture2D: D3D11_TEX2D_VPIV { MipSlice: 0, ArraySlice: slice } },
                ..Default::default()
            };
            let od = D3D11_VIDEO_PROCESSOR_OUTPUT_VIEW_DESC { ViewDimension: D3D11_VPOV_DIMENSION_TEXTURE2D, ..Default::default() };
            let (mut iv, mut ov) = (None, None);
            self.dev.CreateVideoProcessorInputView(from, &self.list, &id, Some(&mut iv))?;
            self.dev.CreateVideoProcessorOutputView(to, &self.list, &od, Some(&mut ov))?;
            let ptr = |r: &Option<RECT>| r.as_ref().map(|r| r as *const RECT);
            self.ctx.VideoProcessorSetStreamSourceRect(&self.vp, 0, src.is_some(), ptr(&src));
            self.ctx.VideoProcessorSetStreamDestRect(&self.vp, 0, dst.is_some(), ptr(&dst));
            let mut s = [D3D11_VIDEO_PROCESSOR_STREAM { Enable: true.into(), pInputSurface: ManuallyDrop::new(iv), ..Default::default() }];
            let r = self.ctx.VideoProcessorBlt(&self.vp, &ov.unwrap(), 0, &s);
            ManuallyDrop::drop(&mut s[0].pInputSurface);
            r
        }
    }
}
