//! Barra de controles por cima da tela remota, como numa chamada. Desce quando o mouse
//! encosta no alto da janela e some sozinha.
use std::cell::{Cell, RefCell};
use std::rc::Rc;
use std::time::{Duration, Instant};
use windows::core::{w, Result, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::Controls::WM_MOUSELEAVE;
use windows::Win32::UI::HiDpi::GetDpiForWindow;
use windows::Win32::UI::Input::KeyboardAndMouse::{TrackMouseEvent, TME_LEAVE, TRACKMOUSEEVENT};
use windows::Win32::UI::WindowsAndMessaging::*;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Action {
    Mouse,
    Clip,
    Monitor,
    FullScreen,
    Close,
}

pub struct Button {
    pub action: Action,
    pub icon: u32,
    pub text: String,
    /// Aceso, como opção ligada.
    pub on: bool,
}

pub struct Bar {
    hwnd: Cell<HWND>,
    owner: HWND,
    title: RefCell<String>,
    buttons: RefCell<Vec<(Button, RECT)>>,
    hover: Cell<Option<usize>>,
    until: Cell<Instant>,
    visible: Cell<bool>,
    act: Box<dyn Fn(Action)>,
}

const fn rgb(c: u32) -> COLORREF {
    COLORREF((c >> 16) | (c & 0xFF00) | (c & 0xFF) << 16)
}
const BACK: COLORREF = rgb(0x111F22);
const LIFT: COLORREF = rgb(0x243D42);
const HOVER: COLORREF = rgb(0x35545A);
const TEXT: COLORREF = rgb(0xEEF4F0);
const DIM: COLORREF = rgb(0x8FA9A5);
const AMBER: COLORREF = rgb(0xFFC062);
const RED: COLORREF = rgb(0xDB5148);
const RED_HOVER: COLORREF = rgb(0xF26D62);

impl Bar {
    pub fn new(owner: HWND, act: Box<dyn Fn(Action)>) -> Result<Rc<Bar>> {
        // SAFETY: a barra vive e morre na thread da janela dona, que a segura até destruí-la.
        unsafe {
            for f in [include_bytes!("../assets/Figtree-SemiBold.ttf").as_slice(), include_bytes!("../assets/Phosphor-Fill.ttf"), include_bytes!("../assets/Phosphor-Bold.ttf")] {
                let mut n = 0;
                AddFontMemResourceEx(f.as_ptr() as _, f.len() as u32, None, &mut n);
            }
            let inst: HINSTANCE = GetModuleHandleW(None)?.into();
            let class = WNDCLASSW { lpfnWndProc: Some(proc), hInstance: inst, lpszClassName: w!("AssistenciaRemotaBarra"), hCursor: LoadCursorW(None, IDC_HAND)?, ..Default::default() };
            RegisterClassW(&class);
            // Sem ativar: o teclado continua com a tela remota.
            let ex = WS_EX_LAYERED | WS_EX_NOACTIVATE | WS_EX_TOOLWINDOW;
            let hwnd = CreateWindowExW(ex, class.lpszClassName, w!("Controles da Assistência Remota"), WS_POPUP, 0, 0, 10, 10, Some(owner), None, Some(inst), None)?;
            SetLayeredWindowAttributes(hwnd, COLORREF(0), 244, LWA_ALPHA)?;
            let b = Rc::new(Bar {
                hwnd: Cell::new(hwnd),
                owner,
                title: RefCell::default(),
                buttons: RefCell::default(),
                hover: Cell::new(None),
                until: Cell::new(Instant::now()),
                visible: Cell::new(false),
                act,
            });
            SetWindowLongPtrW(hwnd, GWLP_USERDATA, Rc::as_ptr(&b) as isize);
            Ok(b)
        }
    }

    fn scale(&self) -> f32 {
        // SAFETY: consulta simples.
        unsafe { GetDpiForWindow(self.owner) as f32 / 96.0 }.max(1.0)
    }

    pub fn set(&self, title: String, buttons: Vec<Button>) {
        *self.title.borrow_mut() = title;
        *self.buttons.borrow_mut() = buttons.into_iter().map(|b| (b, RECT::default())).collect();
        self.place();
    }

    /// Mostra por pelo menos este tempo.
    pub fn show(&self, time: Duration) {
        self.until.set(self.until.get().max(Instant::now() + time));
        self.visible.set(true);
        self.place();
    }

    /// Chame de tempos em tempos: esconde a barra quando ninguém a usa.
    pub fn tick(&self) {
        if !self.visible.get() {
            return;
        }
        // SAFETY: consultas simples.
        let over = unsafe {
            let (mut p, mut r) = (POINT::default(), RECT::default());
            let _ = GetCursorPos(&mut p);
            let _ = GetWindowRect(self.hwnd.get(), &mut r);
            PtInRect(&r, p).as_bool()
        };
        if over {
            self.until.set(Instant::now() + Duration::from_millis(900));
        } else if Instant::now() > self.until.get() {
            self.hide();
        }
    }

    pub fn hide(&self) {
        self.visible.set(false);
        self.until.set(Instant::now());
        // SAFETY: a janela é nossa.
        unsafe {
            let _ = ShowWindow(self.hwnd.get(), SW_HIDE);
        }
    }

    /// Mede os textos, posiciona no alto da janela dona e redesenha.
    pub fn place(&self) {
        if !self.visible.get() {
            return;
        }
        let k = self.scale();
        let px = |v: f32| (v * k) as i32;
        // SAFETY: o contexto de desenho é devolvido no fim.
        unsafe {
            let dc = GetDC(Some(self.hwnd.get()));
            let font = font(w!("Figtree SemiBold"), px(14.0));
            let old = SelectObject(dc, font.into());
            let wide = |t: &str| {
                let (u, mut s): (Vec<u16>, _) = (t.encode_utf16().collect(), SIZE::default());
                let _ = GetTextExtentPoint32W(dc, &u, &mut s);
                s.cx
            };
            let mut area = RECT::default();
            let _ = GetClientRect(self.owner, &mut area);
            let mut all = self.buttons.borrow_mut();
            let text: i32 = all.iter().map(|b| wide(&b.0.text) + px(20.0)).sum();
            // Se não cabe, os botões ficam só com o ícone.
            let icons = all.len() as i32 * px(44.0) + px(16.0);
            let small = icons + text > area.right - px(16.0);
            let top = wide(&self.title.borrow()) + px(32.0);
            let row = if small { icons } else { icons + text - px(4.0) };
            let width = row.max(top).min(area.right).max(px(120.0));
            let mut x = (width - row) / 2 + px(8.0);
            for (b, r) in all.iter_mut() {
                let w = px(40.0) + if small { 0 } else { wide(&b.text) + px(24.0) - px(8.0) };
                *r = RECT { left: x, top: px(32.0), right: x + w, bottom: px(70.0) };
                x += w + px(if small { 4.0 } else { 8.0 });
            }
            drop(all);
            SelectObject(dc, old);
            let _ = DeleteObject(font.into());
            ReleaseDC(Some(self.hwnd.get()), dc);
            let mut p = [POINT { x: (area.right - width) / 2, y: 0 }];
            MapWindowPoints(Some(self.owner), None, &mut p);
            let h = px(78.0);
            // Cantos de baixo arredondados; os de cima ficam fora.
            let shape = CreateRoundRectRgn(0, -px(20.0), width + 1, h + 1, px(28.0), px(28.0));
            SetWindowRgn(self.hwnd.get(), Some(shape), false);
            let _ = SetWindowPos(self.hwnd.get(), Some(HWND_TOP), p[0].x, p[0].y, width, h, SWP_NOACTIVATE | SWP_SHOWWINDOW);
            let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
        }
    }

    unsafe fn paint(&self) {
        let h = self.hwnd.get();
        let mut ps = PAINTSTRUCT::default();
        let screen = BeginPaint(h, &mut ps);
        let mut r = RECT::default();
        let _ = GetClientRect(h, &mut r);
        // Desenha fora da tela para não piscar.
        let dc = CreateCompatibleDC(Some(screen));
        let page = CreateCompatibleBitmap(screen, r.right, r.bottom);
        let old = SelectObject(dc, page.into());
        let k = self.scale();
        let px = |v: f32| (v * k) as i32;
        fill(dc, &r, BACK, 0);
        SetBkMode(dc, TRANSPARENT);
        let (small, normal, icons, cross) = (font(w!("Figtree SemiBold"), px(12.5)), font(w!("Figtree SemiBold"), px(14.0)), font(w!("Phosphor-Fill"), px(20.0)), font(w!("Phosphor-Bold"), px(18.0)));
        write(dc, small, DIM, &self.title.borrow(), RECT { left: px(8.0), top: px(6.0), right: r.right - px(8.0), bottom: px(28.0) }, DT_CENTER);
        for (i, (b, at)) in self.buttons.borrow().iter().enumerate() {
            let hot = self.hover.get() == Some(i);
            let back = match (b.action == Action::Close, hot) {
                (true, false) => RED,
                (true, true) => RED_HOVER,
                (false, true) => HOVER,
                (false, false) => LIFT,
            };
            fill(dc, at, back, px(20.0));
            let ink = if b.on { AMBER } else { TEXT };
            let glyph = char::from_u32(b.icon).unwrap_or(' ').to_string();
            // Cheio, o X vira uma caixa.
            write(dc, if b.action == Action::Close { cross } else { icons }, ink, &glyph, RECT { right: at.left + px(40.0), ..*at }, DT_CENTER);
            if at.right - at.left > px(44.0) {
                write(dc, normal, ink, &b.text, RECT { left: at.left + px(38.0), ..*at }, DT_LEFT);
            }
        }
        let _ = BitBlt(screen, 0, 0, r.right, r.bottom, Some(dc), 0, 0, SRCCOPY);
        SelectObject(dc, old);
        for o in [page.into(), small.into(), normal.into(), icons.into(), cross.into()] {
            let _ = DeleteObject(o);
        }
        let _ = DeleteDC(dc);
        let _ = EndPaint(h, &ps);
    }

    fn at(&self, lp: LPARAM) -> Option<usize> {
        let p = POINT { x: lp.0 as i16 as i32, y: (lp.0 >> 16) as i16 as i32 };
        // SAFETY: conta simples.
        self.buttons.borrow().iter().position(|b| unsafe { PtInRect(&b.1, p) }.as_bool())
    }

    fn set_hover(&self, h: Option<usize>) {
        if self.hover.replace(h) != h {
            // SAFETY: a janela é nossa.
            unsafe {
                let _ = InvalidateRect(Some(self.hwnd.get()), None, false);
            }
        }
    }
}

unsafe fn font(name: PCWSTR, size: i32) -> HFONT {
    CreateFontW(-size, 0, 0, 0, 600, 0, 0, 0, DEFAULT_CHARSET, OUT_TT_PRECIS, CLIP_DEFAULT_PRECIS, ANTIALIASED_QUALITY, 0, name)
}

unsafe fn fill(dc: HDC, r: &RECT, c: COLORREF, round: i32) {
    let b = CreateSolidBrush(c);
    if round == 0 {
        FillRect(dc, r, b);
    } else {
        let (ob, op) = (SelectObject(dc, b.into()), SelectObject(dc, GetStockObject(NULL_PEN)));
        let _ = RoundRect(dc, r.left, r.top, r.right + 1, r.bottom + 1, round, round);
        SelectObject(dc, ob);
        SelectObject(dc, op);
    }
    let _ = DeleteObject(b.into());
}

unsafe fn write(dc: HDC, f: HFONT, c: COLORREF, t: &str, mut r: RECT, align: DRAW_TEXT_FORMAT) {
    let old = SelectObject(dc, f.into());
    SetTextColor(dc, c);
    let mut u: Vec<u16> = t.encode_utf16().collect();
    DrawTextW(dc, &mut u, &mut r, align | DT_VCENTER | DT_SINGLELINE | DT_NOPREFIX | DT_END_ELLIPSIS);
    SelectObject(dc, old);
}

unsafe extern "system" fn proc(h: HWND, msg: u32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    let p = GetWindowLongPtrW(h, GWLP_USERDATA) as *const Bar;
    if p.is_null() {
        return DefWindowProcW(h, msg, wp, lp);
    }
    let b = &*p;
    match msg {
        WM_PAINT => b.paint(),
        WM_MOUSEACTIVATE => return LRESULT(MA_NOACTIVATE as isize),
        WM_MOUSEMOVE => {
            b.set_hover(b.at(lp));
            let mut t = TRACKMOUSEEVENT { cbSize: size_of::<TRACKMOUSEEVENT>() as u32, dwFlags: TME_LEAVE, hwndTrack: h, dwHoverTime: 0 };
            let _ = TrackMouseEvent(&mut t);
        }
        WM_MOUSELEAVE => b.set_hover(None),
        WM_LBUTTONUP => {
            let action = b.at(lp).map(|i| b.buttons.borrow()[i].0.action);
            if let Some(a) = action {
                (b.act)(a);
            }
        }
        WM_NCDESTROY => {
            SetWindowLongPtrW(h, GWLP_USERDATA, 0);
        }
        _ => return DefWindowProcW(h, msg, wp, lp),
    }
    LRESULT(0)
}
