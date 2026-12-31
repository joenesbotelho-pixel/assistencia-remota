//! Ponte entre o app Android (Kotlin, `Native.kt`) e o núcleo comum.
//!
//! O Kotlin chama funções que não esperam e recebe tudo por duas filas: `event` (JSON) e
//! `video` (quadros). Cada fila é lida por uma thread própria dele.
use assistencia_core::client::{connect, In, Me};
use assistencia_core::p2p::{self, Link};
use assistencia_core::proto::{self, Codec, Format, Pad, Pointer, ToHost, ToViewer};
use assistencia_core::sound::{Buffer, Unpacker};
use iroh::endpoint::Connection;
use jni::objects::{JClass, JFloatArray, JObject, JString, ReleaseMode};
use jni::sys::{jboolean, jbyteArray, jint, jlong, jstring};
use jni::JNIEnv;
use serde_json::{json, Value};
use std::collections::VecDeque;
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender, TrySendError};
use std::sync::{Arc, LazyLock, Mutex, MutexGuard};
use std::time::Instant;
use tokio::runtime::Runtime;
use tokio::sync::mpsc::UnboundedSender;

/// Uma sessão aberta.
struct Live {
    epoch: i64,
    conn: Arc<Mutex<Option<Connection>>>,
    out: Option<UnboundedSender<ToHost>>,
    /// Quadros entregues ao decodificador: número, atraso até aqui e chegada.
    waiting: VecDeque<(u32, f32, Instant)>,
    format: Option<Format>,
    delay: f32,
    shown: u32,
    bytes: usize,
    second: Instant,
}

struct Core {
    rt: Runtime,
    live: Mutex<Option<Live>>,
    pointer: Mutex<Option<Pointer>>,
    sound: Mutex<Buffer>,
    events: (Sender<String>, Mutex<Receiver<String>>),
    video: (SyncSender<Vec<u8>>, Mutex<Receiver<Vec<u8>>>),
}

static CORE: LazyLock<Core> = LazyLock::new(|| {
    let ((etx, erx), (vtx, vrx)) = (channel(), sync_channel(60));
    Core { rt: Runtime::new().expect("runtime"), live: Mutex::new(None), pointer: Mutex::new(None), sound: Mutex::default(), events: (etx, Mutex::new(erx)), video: (vtx, Mutex::new(vrx)) }
});

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

/// Cada aviso leva a época em que nasceu, para o Kotlin descartar os de uma sessão já deixada.
fn tell(epoch: i64, kind: &str, v: Value) {
    let _ = CORE.events.0.send(json!({ "epoch": epoch, "kind": kind, "v": v }).to_string());
}

/// Mexe na sessão aberta, se ainda for a da época pedida.
fn with<T>(epoch: Option<i64>, f: impl FnOnce(&mut Live) -> T) -> Option<T> {
    lock(&CORE.live).as_mut().filter(|l| epoch.is_none_or(|e| e == l.epoch)).map(f)
}

fn send(m: ToHost) {
    with(None, |l| l.out.as_ref().map(|o| o.send(m)));
}

fn text(env: &mut JNIEnv, s: &JString) -> String {
    env.get_string(s).map(Into::into).unwrap_or_default()
}

/// Uma vez por processo, antes de tudo: o iroh lê o DNS do aparelho por aqui.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_start(env: JNIEnv, _: JClass, context: JObject) {
    #[cfg(target_os = "android")]
    if let (Ok(vm), Ok(ctx)) = (env.get_java_vm(), env.new_global_ref(context)) {
        // SAFETY: a VM e a referência global (esquecida de propósito) valem até o processo acabar.
        unsafe { iroh::dns::install_android_jni_context(vm.get_java_vm_pointer().cast(), ctx.as_obj().as_raw().cast()) };
        std::mem::forget(ctx);
    }
    #[cfg(not(target_os = "android"))]
    let _ = (env, context);
}

#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_valid(mut env: JNIEnv, _: JClass, link: JString) -> jboolean {
    Link::parse(&text(&mut env, &link)).is_some() as jboolean
}

/// Avisa por "asking", "on", "end" e, durante a sessão, "visible", "at", "pointer", "clip", "rumble" e "info".
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_join(mut env: JNIEnv, _: JClass, epoch: jlong, link: JString, name: JString, hevc: jboolean, w: jint, h: jint) {
    let [link, name] = [&link, &name].map(|s| text(&mut env, s));
    leave();
    let Some(link) = Link::parse(&link) else { return tell(epoch, "end", json!("Esse link não é válido.")) };
    let accepts = if hevc != 0 { Codec::ALL.to_vec() } else { vec![Codec::H264] };
    let me = Me { name, accepts, screen: (w.max(0) as u32, h.max(0) as u32) };
    let conn = Arc::new(Mutex::new(None));
    *lock(&CORE.live) = Some(Live { epoch, conn: conn.clone(), out: None, waiting: VecDeque::new(), format: None, delay: 0.0, shown: 0, bytes: 0, second: Instant::now() });
    CORE.rt.spawn(async move {
        let s = match connect(link, me, &conn, || tell(epoch, "asking", Value::Null)).await {
            Ok(s) => s,
            Err(e) => return tell(epoch, "end", json!(e)),
        };
        if with(Some(epoch), |l| l.out = Some(s.out.clone())).is_none() {
            return s.conn.close(0u32.into(), b""); // desistiram enquanto procurava
        }
        tell(epoch, "on", json!({ "who": s.who, "pads": s.pads }));
        let sound = Mutex::new(Unpacker::new().ok());
        let why = s
            .run(|m| match m {
                In::Frame(f, at) => frame(epoch, f, at),
                In::Sound(b) => {
                    if let Some(u) = &mut *lock(&sound) {
                        u.push(&b, &CORE.sound);
                    }
                }
                In::Pointer(p) => {
                    *lock(&CORE.pointer) = Some(p);
                    tell(epoch, "pointer", Value::Null);
                }
                In::Msg(m) => match m {
                    ToViewer::PointerVisible(v) => tell(epoch, "visible", json!(v)),
                    ToViewer::PointerAt(x, y) if x.is_finite() && y.is_finite() => tell(epoch, "at", json!([x.clamp(0.0, 1.0), y.clamp(0.0, 1.0)])),
                    ToViewer::Clip(t) => tell(epoch, "clip", json!(t)),
                    ToViewer::Rumble(id, big, small) => tell(epoch, "rumble", json!([id, big, small])),
                    _ => {}
                },
            })
            .await;
        tell(epoch, "end", json!(why));
    });
}

/// Para o decodificador: u32 número, u8 é-chave, u8 é-HEVC, u16 largura, u16 altura e o vídeo.
fn frame(epoch: i64, f: assistencia_core::tunnel::Frame, at: Instant) {
    let key = f.kind == 2;
    let ready = with(Some(epoch), |l| {
        l.bytes += f.data.len();
        let mut data = &f.data[..];
        if key {
            let (format, rest) = proto::split_format(data)?;
            (l.format, data) = (Some(format), rest);
        }
        let v = l.format.as_ref()?;
        let rtt = lock(&l.conn).as_ref().map_or(0.0, |c| p2p::path(c).0.as_secs_f32() * 500.0);
        l.waiting.push_back((f.number, f.host_ms + rtt, at));
        let mut b = f.number.to_le_bytes().to_vec();
        b.extend([key as u8, (v.codec == Codec::Hevc) as u8]);
        b.extend((v.w as u16).to_le_bytes());
        b.extend((v.h as u16).to_le_bytes());
        b.extend_from_slice(data);
        Some(b)
    });
    // Fila cheia: o app está parado. O Kotlin pede um quadro-chave quando voltar.
    if let Some(Some(b)) = ready {
        if let Err(TrySendError::Full(_)) = CORE.video.0.try_send(b) {
            send(ToHost::NeedKey);
        }
    }
}

/// O decodificador aceitou este quadro. É aqui que ele conta como recebido: os decodificadores
/// de celular seguram a imagem por um tempo que varia, e isso não é fila na rede.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_took(_: JNIEnv, _: JClass, number: jint) {
    send(ToHost::Got(number as u32));
}

/// O decodificador terminou os quadros até este número; `shown` diz se foi para a tela.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_done(_: JNIEnv, _: JClass, number: jint, shown: jboolean) {
    let number = number as u32;
    with(None, |l| {
        let mut last = None;
        while l.waiting.front().is_some_and(|w| w.0 <= number) {
            last = l.waiting.pop_front();
        }
        if let (Some((_, before, at)), true) = (last, shown != 0) {
            let now = before + at.elapsed().as_secs_f32() * 1000.0;
            l.delay = if l.delay == 0.0 { now } else { l.delay + (now - l.delay) * 0.1 };
            l.shown += 1;
        }
        let t = l.second.elapsed().as_secs_f32();
        if t >= 1.0 {
            let (rtt, direct) = lock(&l.conn).as_ref().map(p2p::path).unwrap_or_default();
            let f = l.format.as_ref().map_or(String::new(), |f| format!("{}×{} · {}", f.w, f.h, f.codec.name()));
            tell(l.epoch, "info", json!(format!("{:.0} qps · {:.1} Mbps · atraso ~{:.0} ms (rede {} ms, {}) · {f}", l.shown as f32 / t, l.bytes as f32 * 8.0 / t / 1e6, l.delay, rtt.as_millis(), if direct { "direta" } else { "por retransmissor" })));
            (l.shown, l.bytes, l.second) = (0, 0, Instant::now());
        }
    });
}

fn leave() {
    if let Some(l) = lock(&CORE.live).take() {
        if let Some(c) = lock(&l.conn).take() {
            c.close(0u32.into(), b"");
        }
    }
    *lock(&CORE.sound) = Buffer::default();
    *lock(&CORE.pointer) = None;
}

#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_leave(_: JNIEnv, _: JClass) {
    leave();
}

/// Um `ToHost` em JSON, na forma do serde: `{"Move":[0.5,0.5]}` ou `"NeedKey"`.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_send(mut env: JNIEnv, _: JClass, m: JString) {
    if let Ok(m) = serde_json::from_str(&text(&mut env, &m)) {
        send(m);
    }
}

#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_pad(_: JNIEnv, _: JClass, id: jint, buttons: jint, lt: jint, rt: jint, lx: jint, ly: jint, rx: jint, ry: jint) {
    let axis = |v: jint| v.clamp(-32767, 32767) as i16;
    send(ToHost::Pad(Pad { id: id as u8, buttons: buttons as u16, lt: lt.clamp(0, 255) as u8, rt: rt.clamp(0, 255) as u8, lx: axis(lx), ly: axis(ly), rx: axis(rx), ry: axis(ry) }));
}

/// Espera o próximo aviso. Só uma thread chama.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_event(env: JNIEnv, _: JClass) -> jstring {
    let e = lock(&CORE.events.1).recv();
    e.ok().and_then(|s| env.new_string(s).ok()).map_or(std::ptr::null_mut(), |s| s.into_raw())
}

/// Espera o próximo quadro. Só uma thread chama.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_video(env: JNIEnv, _: JClass) -> jbyteArray {
    let b = lock(&CORE.video.1).recv();
    b.ok().and_then(|b| env.byte_array_from_slice(&b).ok()).map_or(std::ptr::null_mut(), |b| b.into_raw())
}

/// Desenho do ponteiro: quatro i32 (largura, altura e ponto quente) e as cores em RGBA.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_pointer(env: JNIEnv, _: JClass) -> jbyteArray {
    let Some(p) = lock(&CORE.pointer).take() else { return std::ptr::null_mut() };
    let mut b: Vec<u8> = [p.w as i32, p.h as i32, p.hot.0, p.hot.1].iter().flat_map(|v| v.to_le_bytes()).collect();
    b.extend(p.bgra.chunks_exact(4).flat_map(|q| [q[2], q[1], q[0], q[3]]));
    env.byte_array_from_slice(&b).map_or(std::ptr::null_mut(), |b| b.into_raw())
}

/// Som para tocar agora, estéreo a 48 kHz.
#[no_mangle]
pub extern "system" fn Java_app_assistencia_Native_play(mut env: JNIEnv, _: JClass, out: JFloatArray) {
    // SAFETY: a matriz é só desta thread durante a chamada, e nada aqui dentro chama o Java.
    if let Ok(mut o) = unsafe { env.get_array_elements_critical(&out, ReleaseMode::CopyBack) } {
        let mut b = lock(&CORE.sound);
        o.chunks_exact_mut(2).for_each(|s| s.copy_from_slice(&b.pull()));
    }
}
