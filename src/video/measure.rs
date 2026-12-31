//! `AssistenciaRemota medir`: testa neste PC todos os codificadores e decodificadores
//! que o app pode usar, com a tela de verdade, e mostra o atraso de cada um.
use super::capture::{monitors, Capture};
use super::convert::Convert;
use super::decode::{accepts, Decoder};
use super::encode::{choices, Encoder, Settings};
use super::*;
use std::time::{Duration, Instant};

struct Probe(ID3D11Query, ID3D11DeviceContext);

impl Probe {
    fn new(gpu: &Gpu) -> Result<Probe> {
        let mut q = None;
        let d = D3D11_QUERY_DESC { Query: D3D11_QUERY_EVENT, MiscFlags: 0 };
        // SAFETY: consulta de evento simples.
        unsafe { gpu.dev.CreateQuery(&d, Some(&mut q))? };
        Ok(Probe(q.unwrap(), gpu.ctx.clone()))
    }

    /// Espera a placa terminar tudo o que foi pedido até aqui.
    fn wait(&self) {
        // SAFETY: a consulta pertence a este contexto.
        unsafe {
            self.1.End(&self.0);
            self.1.Flush();
            let mut done = 0i32;
            let t = Instant::now();
            while t.elapsed() < Duration::from_millis(500) && done == 0 {
                let _ = self.1.GetData(&self.0, Some(&mut done as *mut _ as _), 4, 0);
                std::hint::spin_loop();
            }
        }
    }
}

fn stats(v: &mut [f64]) -> String {
    if v.is_empty() {
        return "sem dados".into();
    }
    v.sort_by(f64::total_cmp);
    let at = |p: f64| v[((v.len() - 1) as f64 * p) as usize];
    format!("mediana {:5.1}  p95 {:5.1}  pior {:5.1} ms", at(0.5), at(0.95), at(1.0))
}

fn one(gpu: &Gpu, image: &ID3D11Texture2D, from: (u32, u32), codec: Codec, id: &'static str, s: &Settings) -> Result<()> {
    let mut enc = Encoder::open(gpu, codec, id, id, s)?;
    let size = (enc.w, enc.h);
    let (conv, back) = (Convert::new(gpu, from, size, true)?, Convert::new(gpu, size, size, false)?);
    let screen = gpu.texture(size.0, size.1, Common::DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET)?;
    let probe = Probe::new(gpu)?;
    let mut decs = [Decoder::new(gpu, codec, true)?, Decoder::new(gpu, codec, false)?];
    let (mut enc_ms, mut dec_ms) = (vec![], [vec![], vec![]]);
    let (mut bytes, mut missing) = (0, 0);
    let n = 180;
    for i in 0..n {
        let start = Instant::now();
        // Move a imagem para o codificador ter o que fazer, como numa rolagem.
        let shift = (i * 8 % 200) as i32;
        let src = RECT { left: shift, top: 0, right: from.0 as i32, bottom: from.1 as i32 };
        conv.run(image, 0, &enc.canvas()?, Some(src), None)?;
        if i == n / 2 {
            enc.set_bitrate(s.bitrate / 2)?;
        }
        let mut got = vec![];
        enc.canvas().and_then(|_| enc.encode(i == 0, start, |p| got.push(p)))?;
        enc_ms.push(start.elapsed().as_secs_f64() * 1000.0);
        for p in &got {
            bytes += p.data.len();
            for (d, ms) in decs.iter_mut().zip(&mut dec_ms) {
                let (t, mut shown) = (Instant::now(), false);
                let mut bad = None;
                d.decode(&p.data, |pic| {
                    bad = back.run(pic.texture, pic.slice, &screen, Some(pic.area), None).err();
                    probe.wait();
                    shown = true;
                })?;
                if let Some(e) = bad {
                    return Err(e);
                }
                missing += !shown as usize;
                ms.push(t.elapsed().as_secs_f64() * 1000.0);
            }
        }
        missing += got.is_empty() as usize;
        std::thread::sleep((Duration::from_secs(1) / s.fps).saturating_sub(start.elapsed()));
    }
    println!("\n{id}  {}x{}", size.0, size.1);
    println!("  codificar                {}", stats(&mut enc_ms));
    println!("  decodificar ({})   {}", if decs[0].hardware { "placa" } else { "proc." }, stats(&mut dec_ms[0]));
    println!("  decodificar (proc.)   {}", stats(&mut dec_ms[1]));
    println!("  {:.1} Mbps em média, {missing} quadros atrasados", bytes as f64 * 8.0 * s.fps as f64 / n as f64 / 1e6);
    Ok(())
}

use windows::Win32::Foundation::RECT;

pub fn run() {
    // SAFETY: ajuste global simples.
    unsafe { ff::av_log_set_level(ff::AV_LOG_FATAL as i32) };
    let all = monitors();
    let Some(m) = all.first() else { return println!("Nenhum monitor.") };
    // SAFETY: enumeração simples.
    let adapters: Vec<IDXGIAdapter1> = unsafe { CreateDXGIFactory1::<IDXGIFactory1>().map(|f| (0..).map_while(|i| f.EnumAdapters1(i).ok()).collect()).unwrap_or_default() };
    for a in &adapters {
        let Ok(gpu) = Gpu::new(Some(a)) else { continue };
        // SAFETY: consulta simples.
        let name = unsafe { a.GetDesc1() }.map(|d| String::from_utf16_lossy(&d.Description).trim_end_matches('\0').to_string()).unwrap_or_default();
        println!("\n===== {name} — aceita {:?}", accepts(&gpu));
        // Só a placa ligada ao monitor o captura; nas outras a imagem começa vazia.
        let mut from = (1920, 1080);
        let mut image = None;
        if let Ok(mut c) = Capture::new(&gpu, m) {
            for _ in 0..20 {
                c.next(Duration::from_millis(50), |_| {});
            }
            from = (c.w, c.h);
            image = Some(c.image.clone());
        }
        let Some(image) = image.or_else(|| gpu.texture(from.0, from.1, Common::DXGI_FORMAT_B8G8R8A8_UNORM, D3D11_BIND_RENDER_TARGET).ok()) else { continue };
        let s = Settings { w: from.0, h: from.1, fps: 60, bitrate: 30_000_000 };
        for codec in Codec::ALL {
            for (id, ..) in choices(codec) {
                if let Err(e) = one(&gpu, &image, from, codec, id, &s) {
                    println!("\n{id}: {}", e.message());
                }
            }
        }
        match Encoder::best(&gpu, &accepts(&gpu), &[], &s) {
            Ok(e) => println!("\nescolhido: {}", e.name),
            Err(e) => println!("\nsem codificador: {}", e.message()),
        }
    }
}
