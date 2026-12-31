//! Mensagens entre os dois lados.
//!
//! Controle, nos dois sentidos: u32 tamanho, u8 tipo (0 = JSON, 1 = ponteiro) e dados.
//! O vídeo e o som vão em datagramas; veja `tunnel.rs`.
use iroh::endpoint::{RecvStream, SendStream};
use serde::{Deserialize, Serialize};

#[derive(Clone, Copy, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub enum Codec {
    /// Metade dos bits para a mesma imagem; só entra se os dois lados o fazem na placa.
    Hevc,
    /// Qualquer aparelho abre.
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

/// Desenho do ponteiro, em BGRA. Vai separado do vídeo para o ponteiro andar sem atraso.
#[derive(Clone, PartialEq, Debug)]
pub struct Pointer {
    pub w: u32,
    pub h: u32,
    pub hot: (i32, i32),
    pub bgra: Vec<u8>,
}

/// Quantos controles de jogo ao mesmo tempo: o limite do XInput.
pub const PADS: u8 = 4;

/// Tudo o que está apertado em um controle de jogo, na forma do Xbox (XInput).
#[derive(Serialize, Deserialize, Debug, Clone, Copy, PartialEq, Default)]
pub struct Pad {
    pub id: u8,
    pub buttons: u16,
    pub lt: u8,
    pub rt: u8,
    /// Para cima e para a direita são positivos.
    pub lx: i16,
    pub ly: i16,
    pub rx: i16,
    pub ry: i16,
}

/// De quem assiste para quem compartilha.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ToHost {
    Hello { senha: String, name: String, accepts: Vec<Codec>, #[serde(default)] screen: (u32, u32) },
    /// Posição na tela, de 0 a 1.
    Move(f32, f32),
    /// Deslocamento do mouse, para jogos.
    Slide(i32, i32),
    /// 0 esquerdo, 1 direito, 2 meio, 3 e 4 laterais.
    Button(u8, bool),
    /// Vertical e horizontal, em 1/120 de volta.
    Wheel(i32, i32),
    /// Código físico da tecla, se é estendida e se está apertada.
    Key(u16, bool, bool),
    /// Texto digitado em um teclado de celular, que não tem código de tecla.
    Text(String),
    Pad(Pad),
    /// O controle deste número foi desligado.
    PadGone(u8),
    ReleaseAll,
    /// Chegou inteiro o quadro deste número.
    Got(u32),
    /// Reenvie estes pedaços do quadro.
    Ask(u32, Vec<u16>),
    /// Parte dos pacotes que se perdeu no último segundo.
    Loss(f32),
    NeedKey,
    NextMonitor,
    /// Texto copiado.
    Clip(String),
    /// Este PC não decodifica a tempo: mande uma imagem menor.
    Slow,
}

/// De quem compartilha para quem assiste.
#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub enum ToViewer {
    /// `pads`: aceita controle de jogo? Versões antigas não dizem nada.
    Welcome { name: String, #[serde(default)] pads: Option<bool> },
    Refused(String),
    /// Vibração do controle: número, motor forte e motor fraco.
    Rumble(u8, u8, u8),
    /// O ponteiro some quando um jogo assume o mouse.
    PointerVisible(bool),
    /// Quem está no outro PC mexeu o mouse: onde ele está, de 0 a 1.
    PointerAt(f32, f32),
    /// Texto copiado.
    Clip(String),
}

#[derive(Serialize, Deserialize, Debug, Clone, PartialEq)]
pub struct Format {
    pub codec: Codec,
    pub w: u32,
    pub h: u32,
    /// Tamanho da tela de origem, para o ponteiro sair na mesma proporção da imagem.
    #[serde(default)]
    pub screen: (u32, u32),
    pub name: String,
}

/// Todo quadro-chave leva o formato na frente: quem recebe pode começar por qualquer um.
pub fn with_format(f: &Format, data: &[u8]) -> Vec<u8> {
    let j = serde_json::to_vec(f).unwrap_or_default();
    [&(j.len() as u16).to_le_bytes(), &j[..], data].concat()
}

pub fn split_format(b: &[u8]) -> Option<(Format, &[u8])> {
    let (n, rest) = b.split_first_chunk::<2>()?;
    let (j, data) = rest.split_at_checked(u16::from_le_bytes(*n) as usize)?;
    Some((serde_json::from_slice(j).ok()?, data))
}

const MAX_CONTROL: usize = 2 << 20;

pub fn json(m: &impl Serialize) -> Vec<u8> {
    control(0, &serde_json::to_vec(m).unwrap_or_default())
}

fn control(kind: u8, body: &[u8]) -> Vec<u8> {
    let mut b = (body.len() as u32).to_le_bytes().to_vec();
    b.push(kind);
    b.extend_from_slice(body);
    b
}

pub fn pointer(p: &Pointer) -> Vec<u8> {
    let mut b = vec![];
    for v in [p.w, p.h, p.hot.0 as u32, p.hot.1 as u32] {
        b.extend(v.to_le_bytes());
    }
    b.extend_from_slice(&p.bgra);
    control(1, &b)
}

fn parse_pointer(b: &[u8]) -> Option<Pointer> {
    let n = |i: usize| Some(u32::from_le_bytes(b.get(i * 4..i * 4 + 4)?.try_into().ok()?));
    let (w, h, bgra) = (n(0)?, n(1)?, b.get(16..)?);
    let ok = (1..=512).contains(&w) && (1..=512).contains(&h) && bgra.len() == (w * h * 4) as usize;
    ok.then(|| Pointer { w, h, hot: (n(2).unwrap() as i32, n(3).unwrap() as i32), bgra: bgra.to_vec() })
}

pub enum Control<T> {
    Msg(T),
    Pointer(Pointer),
}

/// `None` quando a ligação acaba ou o outro lado manda algo inválido. Um aviso que esta
/// versão não conhece é pulado.
pub async fn read_control<T: for<'a> Deserialize<'a>>(r: &mut RecvStream) -> Option<Control<T>> {
    loop {
        let mut head = [0; 5];
        r.read_exact(&mut head).await.ok()?;
        let n = u32::from_le_bytes(head[..4].try_into().unwrap()) as usize;
        if n > MAX_CONTROL {
            return None;
        }
        let mut b = vec![0; n];
        r.read_exact(&mut b).await.ok()?;
        match head[4] {
            0 => {
                if let Ok(m) = serde_json::from_slice(&b) {
                    return Some(Control::Msg(m));
                }
            }
            1 => return parse_pointer(&b).map(Control::Pointer),
            _ => {}
        }
    }
}

pub async fn write(w: &mut SendStream, b: &[u8]) -> Option<()> {
    w.write_all(b).await.ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ponteiro_invalido_nao_passa() {
        let p = Pointer { w: 2, h: 1, hot: (1, 0), bgra: vec![9; 8] };
        assert_eq!(parse_pointer(&pointer(&p)[5..]), Some(p));
        assert!(parse_pointer(&[0; 16]).is_none());
        assert!(parse_pointer(&[255; 40]).is_none());
    }
}
