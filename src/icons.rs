//! Ícones Phosphor (MIT, veja `assets/Phosphor-LICENSE.txt`), embutidos como fonte.
#[derive(Clone, Copy, PartialEq)]
#[repr(u32)]
pub enum Icon {
    Screen = 0xe58a,
    Monitor = 0xe32e,
    Link = 0xe2e6,
    Check = 0xe182,
    Close = 0xe4f6,
    Copy = 0xe1ca,
    Shield = 0xe40c,
}

impl Icon {
    pub fn glyph(self) -> String {
        char::from_u32(self as u32).unwrap_or(' ').to_string()
    }
}
