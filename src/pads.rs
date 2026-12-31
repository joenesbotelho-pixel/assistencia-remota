//! Controles de jogo. Quem compartilha cria controles de Xbox 360 virtuais, pelo driver
//! ViGEmBus, e os jogos os veem como se estivessem ligados no PC. Quem assiste lê os
//! controles ligados aqui, por cabo ou Bluetooth.
use crate::proto::{Pad, ToHost, PADS};
use gilrs::{Axis, Button, Gamepad, GamepadId, Gilrs};
use std::collections::HashMap;
use std::sync::Arc;
use std::time::Duration;
use tokio::sync::mpsc::UnboundedSender;
use vigem_rust::target::Ready;
use vigem_rust::{Client, TargetHandle, X360Button, X360Report, Xbox360};

/// Página oficial do driver.
pub const DRIVER: &str = "https://github.com/nefarius/ViGEmBus/releases/tag/v1.22.0";

pub struct Pads {
    bus: Client,
    on: HashMap<u8, TargetHandle<Xbox360, Ready>>,
}

impl Pads {
    /// `None` sem o driver instalado.
    pub fn open() -> Option<Pads> {
        Client::connect().ok().map(|bus| Pads { bus, on: HashMap::new() })
    }

    pub fn apply(&mut self, m: &ToHost, buzz: &Arc<impl Fn(u8, u8, u8) + Send + Sync + 'static>) {
        match m {
            ToHost::Pad(p) if p.id < PADS => {
                if !self.on.contains_key(&p.id) {
                    match self.plug(p.id, buzz) {
                        Ok(t) => drop(self.on.insert(p.id, t)),
                        Err(e) => return eprintln!("controle: {e}"),
                    }
                }
                // "Não está pronto" quer dizer que ninguém estava lendo; o próximo resolve.
                let _ = self.on[&p.id].update(&report(p));
            }
            // Tirar da lista desliga o controle virtual.
            ToHost::PadGone(id) => drop(self.on.remove(id)),
            ToHost::ReleaseAll => self.on.clear(),
            _ => {}
        }
    }

    fn plug(&self, id: u8, buzz: &Arc<impl Fn(u8, u8, u8) + Send + Sync + 'static>) -> Result<TargetHandle<Xbox360, Ready>, vigem_rust::ClientError> {
        let t = self.bus.new_x360_target().plug()?.wait_for_ready()?;
        if let Ok(n) = t.register_notification() {
            let buzz = buzz.clone();
            std::thread::spawn(move || {
                while let Ok(n) = n.recv() {
                    buzz(id, n.large_motor, n.small_motor);
                }
            });
        }
        Ok(t)
    }
}

fn report(p: &Pad) -> X360Report {
    let mut r = X360Report::default();
    r.buttons = X360Button::from_bits_truncate(p.buttons);
    (r.left_trigger, r.right_trigger) = (p.lt, p.rt);
    (r.thumb_lx, r.thumb_ly, r.thumb_rx, r.thumb_ry) = (p.lx, p.ly, p.rx, p.ry);
    r
}

/// Lê os controles ligados neste PC enquanto `alive`; só valem com a janela remota em foco.
pub fn read(out: &UnboundedSender<ToHost>, alive: impl Fn() -> bool, focused: impl Fn() -> bool) {
    let Ok(mut g) = Gilrs::new() else { return };
    let mut slots: [Option<(GamepadId, Pad)>; PADS as usize] = Default::default();
    while alive() {
        g.next_event_blocking(Some(Duration::from_millis(100)));
        while g.next_event().is_some() {}
        let focused = focused();
        for (i, s) in slots.iter_mut().enumerate() {
            if s.as_ref().is_some_and(|(id, _)| g.connected_gamepad(*id).is_none()) {
                *s = None;
                let _ = out.send(ToHost::PadGone(i as u8));
            }
        }
        for (id, pad) in g.gamepads() {
            let Some(i) = slots.iter().position(|s| s.as_ref().is_some_and(|s| s.0 == id)).or_else(|| slots.iter().position(Option::is_none)) else { continue };
            let now = if focused { state(i as u8, &pad) } else { Pad { id: i as u8, ..Default::default() } };
            if slots[i].as_ref().is_none_or(|s| s.1 != now) {
                slots[i] = Some((id, now));
                let _ = out.send(ToHost::Pad(now));
            }
        }
    }
}

const BUTTONS: [(Button, u16); 15] = [
    (Button::DPadUp, 0x1), (Button::DPadDown, 0x2), (Button::DPadLeft, 0x4), (Button::DPadRight, 0x8),
    (Button::Start, 0x10), (Button::Select, 0x20), (Button::LeftThumb, 0x40), (Button::RightThumb, 0x80),
    (Button::LeftTrigger, 0x100), (Button::RightTrigger, 0x200), (Button::Mode, 0x400),
    (Button::South, 0x1000), (Button::East, 0x2000), (Button::West, 0x4000), (Button::North, 0x8000),
];

fn state(id: u8, g: &Gamepad) -> Pad {
    let axis = |a| (g.value(a).clamp(-1.0, 1.0) * 32767.0) as i16;
    let trigger = |b| g.button_data(b).map_or(0, |d| (d.value().clamp(0.0, 1.0) * 255.0) as u8);
    Pad {
        id,
        buttons: BUTTONS.iter().filter(|b| g.is_pressed(b.0)).fold(0, |all, b| all | b.1),
        lt: trigger(Button::LeftTrigger2),
        rt: trigger(Button::RightTrigger2),
        lx: axis(Axis::LeftStickX),
        ly: axis(Axis::LeftStickY),
        rx: axis(Axis::RightStickX),
        ry: axis(Axis::RightStickY),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn botoes_na_ordem_do_xbox() {
        let r = report(&Pad { buttons: 0x1000 | 0x1 | 0x200, rt: 9, ly: -5, ..Default::default() });
        assert_eq!(r.buttons, X360Button::A | X360Button::DPAD_UP | X360Button::RIGHT_SHOULDER);
        assert_eq!((r.right_trigger, r.thumb_ly), (9, -5));
    }

    /// Precisa do ViGEmBus: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn controle_virtual_liga_e_desliga() {
        let mut p = Pads::open().expect("ViGEmBus instalado");
        let buzz = Arc::new(|_, _, _| ());
        p.apply(&ToHost::Pad(Pad { buttons: 0x1000, ..Default::default() }), &buzz);
        assert_eq!(p.on.len(), 1);
        p.apply(&ToHost::PadGone(0), &buzz);
        assert!(p.on.is_empty());
    }
}
