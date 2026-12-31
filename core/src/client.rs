//! Lado de quem assiste, sem a parte da tela: entra pelo link, junta os quadros e entrega
//! tudo ao app, que os mostra e devolve mouse, teclado e controles.
use crate::p2p::{self, Link};
use crate::proto::{self, Codec, Control, Pointer, ToHost, ToViewer};
use crate::tunnel::{Assembler, Event, Frame, SOUND, VIDEO};
use bytes::Bytes;
use iroh::endpoint::{Connection, ConnectionError, RecvStream};
use iroh::Endpoint;
use std::sync::Mutex;
use std::time::{Duration, Instant};
use tokio::sync::mpsc::{unbounded_channel, UnboundedReceiver, UnboundedSender};
use tokio::task::JoinHandle;

const GONE: &str = "A conexão caiu.";

pub struct Me {
    pub name: String,
    pub accepts: Vec<Codec>,
    /// Maior tela deste aparelho: não adianta receber imagem maior.
    pub screen: (u32, u32),
}

pub enum In {
    Msg(ToViewer),
    Pointer(Pointer),
    Frame(Frame, Instant),
    /// Pacote de som, sem a classe.
    Sound(Bytes),
}

pub struct Session {
    ep: Endpoint,
    rx: RecvStream,
    writer: JoinHandle<()>,
    pub conn: Connection,
    pub out: UnboundedSender<ToHost>,
    /// Nome de quem compartilha.
    pub who: String,
    /// Se o outro lado aceita controle de jogo; `None` se é de uma versão que não conhece isso.
    pub pads: Option<bool>,
}

/// Volta quando a outra pessoa aceita. `slot` recebe a conexão assim que ela existe, para dar para desistir.
pub async fn connect(link: Link, me: Me, slot: &Mutex<Option<Connection>>, asking: impl FnOnce()) -> Result<Session, String> {
    let (ep, conn) = p2p::join(link.pc).await?;
    *slot.lock().unwrap() = Some(conn.clone());
    let (mut tx, mut rx) = conn.open_bi().await.map_err(|_| GONE)?;
    proto::write(&mut tx, &proto::json(&ToHost::Hello { senha: link.senha, name: me.name, accepts: me.accepts, screen: me.screen })).await.ok_or(GONE)?;
    asking();
    let (who, pads) = match proto::read_control::<ToViewer>(&mut rx).await {
        Some(Control::Msg(ToViewer::Welcome { name, pads })) => (name, pads),
        Some(Control::Msg(ToViewer::Refused(why))) => return Err(why),
        _ => return Err(GONE.into()),
    };
    let (out, queue) = unbounded_channel();
    Ok(Session { ep, rx, writer: tokio::spawn(write_all(tx, queue)), conn, out, who, pads })
}

impl Session {
    /// Entrega o que chega até a ligação acabar; devolve o motivo.
    pub async fn run(self, on: impl Fn(In)) -> String {
        let Session { ep, mut rx, writer, conn, out, .. } = self;
        let control = async {
            while let Some(m) = proto::read_control::<ToViewer>(&mut rx).await {
                on(match m {
                    Control::Msg(m) => In::Msg(m),
                    Control::Pointer(p) => In::Pointer(p),
                });
            }
            // Sem o canal de controle, quem diz por que acabou é a própria conexão.
            conn.closed().await
        };
        let why = tokio::select! {
            e = control => e,
            e = receive(&conn, &out, &on) => e,
        };
        writer.abort();
        ep.close().await;
        match why {
            ConnectionError::ApplicationClosed(c) if !c.reason.is_empty() => String::from_utf8_lossy(&c.reason).into_owned(),
            ConnectionError::LocallyClosed => "Você encerrou a sessão.".into(),
            _ => GONE.into(),
        }
    }
}

async fn receive(conn: &Connection, out: &UnboundedSender<ToHost>, on: &impl Fn(In)) -> ConnectionError {
    let mut a = Assembler::default();
    let mut tick = tokio::time::interval(Duration::from_millis(4));
    tick.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Skip);
    let mut second = Instant::now();
    loop {
        tokio::select! {
            d = conn.read_datagram() => match d {
                Ok(b) if b.first() == Some(&VIDEO) => a.push(b, Instant::now()),
                Ok(b) => {
                    if b.first() == Some(&SOUND) {
                        on(In::Sound(b.slice(1..)));
                    }
                    continue;
                }
                Err(e) => return e,
            },
            _ = tick.tick() => {}
        }
        let now = Instant::now();
        for e in a.poll(p2p::path(conn).0, now) {
            let _ = match e {
                // Confirmado só depois de decodificar: um aparelho lento também conta como fila.
                Event::Ready(f) => {
                    on(In::Frame(f, now));
                    Ok(())
                }
                Event::Ask(n, which) => out.send(ToHost::Ask(n, which)),
                Event::NeedKey => out.send(ToHost::NeedKey),
            };
        }
        if second.elapsed() > Duration::from_secs(1) {
            second = now;
            let _ = out.send(ToHost::Loss(a.loss()));
        }
    }
}

/// Junta os movimentos que se acumularam: um mouse de 1000 Hz não pode formar fila.
fn merge(batch: impl Iterator<Item = ToHost>) -> Vec<ToHost> {
    let mut merged: Vec<ToHost> = vec![];
    for m in batch {
        match (merged.last_mut(), &m) {
            (Some(ToHost::Move(x, y)), ToHost::Move(a, b)) => (*x, *y) = (*a, *b),
            (Some(ToHost::Slide(x, y)), ToHost::Slide(a, b)) => (*x, *y) = (*x + a, *y + b),
            // Só com os mesmos botões: um toque rápido não pode sumir.
            (Some(ToHost::Pad(old)), ToHost::Pad(new)) if (old.id, old.buttons) == (new.id, new.buttons) => *old = *new,
            _ => merged.push(m),
        }
    }
    merged
}

async fn write_all(mut tx: iroh::endpoint::SendStream, mut rx: UnboundedReceiver<ToHost>) {
    let mut batch = vec![];
    while rx.recv_many(&mut batch, 256).await > 0 {
        let bytes: Vec<u8> = merge(batch.drain(..)).iter().flat_map(proto::json).collect();
        if proto::write(&mut tx, &bytes).await.is_none() {
            return;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::proto::Pad;

    #[test]
    fn junta_movimentos_sem_perder_botoes() {
        let p = |id, buttons, lx| ToHost::Pad(Pad { id, buttons, lx, ..Default::default() });
        let got = merge([p(0, 0, 1), p(0, 0, 2), p(0, 0x1000, 2), p(0, 0, 2), p(1, 0, 9), ToHost::Slide(1, 2), ToHost::Slide(3, 4)].into_iter());
        assert_eq!(got, [p(0, 0, 2), p(0, 0x1000, 2), p(0, 0, 2), p(1, 0, 9), ToHost::Slide(4, 6)]);
    }
}
