//! Cores, tipografia e as peças básicas da interface.
use crate::icons::Icon;
use eframe::egui::epaint::{Mesh, Vertex, WHITE_UV};
use eframe::egui::{self, pos2, vec2, Align2, Color32, CornerRadius, FontFamily, FontId, Frame, Margin, Painter, Rect, Response, RichText, Sense, Shape, Stroke, StrokeKind, Ui};

const fn rgb(c: u32) -> Color32 {
    Color32::from_rgb((c >> 16) as u8, (c >> 8) as u8, c as u8)
}
// Do fundo para a frente: cada camada é um passo mais clara.
pub const BASE: Color32 = rgb(0x091214);
pub const SURFACE: Color32 = rgb(0x111F22);
pub const CARD: Color32 = rgb(0x192C30);
pub const LIFT: Color32 = rgb(0x243D42);
pub const TEXT: Color32 = rgb(0xEEF4F0);
pub const DIM: Color32 = rgb(0x8FA9A5);
pub const INK: Color32 = rgb(0x141816);
pub const AMBER: Color32 = rgb(0xFFC062);
pub const EMBER: Color32 = rgb(0xF09234);
pub const RED: Color32 = rgb(0xF26D62);
pub const GREEN: Color32 = rgb(0x63D69E);

pub fn semi(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("semi".into()))
}
pub fn bold(size: f32) -> FontId {
    FontId::new(size, FontFamily::Name("bold".into()))
}
pub fn body(size: f32) -> FontId {
    FontId::proportional(size)
}
pub fn strong(t: impl Into<String>, size: f32) -> RichText {
    RichText::new(t).font(semi(size))
}
pub fn dim(t: impl Into<String>) -> RichText {
    RichText::new(t).color(DIM)
}

pub fn install(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, TextStyle};
    let mut f = FontDefinitions::default();
    let fallback = f.families.get(&FontFamily::Proportional).cloned().unwrap_or_default();
    let fonts: [(&str, FontFamily, &'static [u8]); 5] = [
        ("corpo", FontFamily::Proportional, include_bytes!("../assets/Figtree-Medium.ttf")),
        ("semi", FontFamily::Name("semi".into()), include_bytes!("../assets/Figtree-SemiBold.ttf")),
        ("bold", FontFamily::Name("bold".into()), include_bytes!("../assets/Figtree-Bold.ttf")),
        ("icones", FontFamily::Name("icones".into()), include_bytes!("../assets/Phosphor-Bold.ttf")),
        ("cheios", FontFamily::Name("cheios".into()), include_bytes!("../assets/Phosphor-Fill.ttf")),
    ];
    for (name, family, bytes) in fonts {
        f.font_data.insert(name.into(), FontData::from_static(bytes).into());
        f.families.insert(family, [vec![name.to_string()], fallback.clone()].concat());
    }
    ctx.set_fonts(f);
    ctx.set_theme(egui::Theme::Dark);
    ctx.send_viewport_cmd(egui::ViewportCommand::SetTheme(egui::SystemTheme::Dark));
    ctx.all_styles_mut(|s| {
        s.text_styles = [
            (TextStyle::Heading, bold(24.0)),
            (TextStyle::Body, body(15.0)),
            (TextStyle::Button, semi(14.5)),
            (TextStyle::Small, body(13.0)),
            (TextStyle::Monospace, FontId::monospace(13.0)),
        ]
        .into();
        s.spacing.item_spacing = vec2(8.0, 8.0);
        s.spacing.button_padding = vec2(14.0, 8.0);
        s.spacing.interact_size.y = 36.0;
        s.spacing.menu_margin = Margin::same(8);
        s.spacing.slider_rail_height = 5.0;
        s.interaction.selectable_labels = false;
        let v = &mut s.visuals;
        *v = egui::Visuals::dark();
        v.panel_fill = BASE;
        v.window_fill = CARD;
        v.window_stroke = Stroke::new(1.0, LIFT);
        v.extreme_bg_color = BASE;
        v.text_edit_bg_color = Some(CARD);
        v.weak_text_color = Some(DIM.gamma_multiply(0.75));
        v.menu_corner_radius = CornerRadius::same(12);
        v.selection.bg_fill = AMBER.gamma_multiply(0.30);
        v.selection.stroke = Stroke::new(1.5, AMBER);
        v.slider_trailing_fill = true;
        v.handle_shape = egui::style::HandleShape::Circle;
        v.popup_shadow = shadow();
        for (w, bg, fg, line) in [
            (&mut v.widgets.noninteractive, SURFACE, TEXT, CARD),
            (&mut v.widgets.inactive, LIFT, TEXT, Color32::TRANSPARENT),
            (&mut v.widgets.hovered, mix(LIFT, TEXT, 0.10), Color32::WHITE, Color32::TRANSPARENT),
            (&mut v.widgets.active, mix(LIFT, TEXT, 0.16), Color32::WHITE, AMBER),
            (&mut v.widgets.open, LIFT, TEXT, Color32::TRANSPARENT),
        ] {
            (w.bg_fill, w.weak_bg_fill, w.corner_radius, w.expansion) = (bg, bg, CornerRadius::same(10), 0.0);
            (w.fg_stroke, w.bg_stroke) = (Stroke::new(1.5, fg), Stroke::new(1.0, line));
        }
    });
}

pub fn shadow() -> egui::Shadow {
    egui::Shadow { offset: [0, 10], blur: 32, spread: 0, color: Color32::from_black_alpha(120) }
}

pub fn mix(a: Color32, b: Color32, t: f32) -> Color32 {
    let f = |x: u8, y: u8| (x as f32 + (y as f32 - x as f32) * t) as u8;
    Color32::from_rgb(f(a.r(), b.r()), f(a.g(), b.g()), f(a.b(), b.b()))
}

/// Retângulo arredondado com degradê vertical.
pub fn gradient(p: &Painter, r: Rect, radius: f32, top: Color32, bottom: Color32) {
    // O anel de fora, transparente, dá a borda suave que a malha não tem.
    let half = 0.5 / p.pixels_per_point();
    let radius = radius.min(r.width() / 2.0).min(r.height() / 2.0);
    let at = |q: egui::Pos2| Vertex { pos: q, uv: WHITE_UV, color: mix(top, bottom, (q.y - r.top()) / r.height()) };
    let mut m = Mesh::default();
    m.vertices.push(at(r.center()));
    let corners = [(r.right() - radius, r.bottom() - radius), (r.left() + radius, r.bottom() - radius), (r.left() + radius, r.top() + radius), (r.right() - radius, r.top() + radius)];
    for (i, (x, y)) in corners.into_iter().enumerate() {
        for s in 0..=12 {
            let a = (i as f32 + s as f32 / 12.0) * std::f32::consts::FRAC_PI_2;
            let edge = |d: f32| at(pos2(x + (radius + d) * a.cos(), y + (radius + d) * a.sin()));
            m.vertices.push(edge(-half));
            m.vertices.push(Vertex { color: Color32::TRANSPARENT, ..edge(half) });
        }
    }
    let n = (m.vertices.len() as u32 - 1) / 2;
    for i in 0..n {
        let (a, b) = (1 + 2 * i, 1 + 2 * ((i + 1) % n));
        m.add_triangle(0, a, b);
        m.add_triangle(a, a + 1, b);
        m.add_triangle(b, a + 1, b + 1);
    }
    p.add(Shape::mesh(m));
}

pub fn icon(p: &Painter, at: egui::Pos2, i: Icon, size: f32, color: Color32, filled: bool) {
    // Cheios, estes viram caixas e perdem o desenho.
    let filled = filled && !matches!(i, Icon::Link | Icon::Check | Icon::Close);
    let family = FontFamily::Name(if filled { "cheios" } else { "icones" }.into());
    p.text(at, Align2::CENTER_CENTER, i.glyph(), FontId::new(size, family), color);
}

fn announce(resp: &Response, label: &str, selected: Option<bool>) {
    resp.widget_info(|| match selected {
        Some(s) => egui::WidgetInfo::selected(egui::Role::Button, true, s, label),
        None => egui::WidgetInfo::labeled(egui::Role::Button, true, label),
    });
}

fn focus_ring(ui: &Ui, resp: &Response, r: Rect, radius: f32) {
    if resp.has_focus() {
        ui.painter().rect_stroke(r.expand(2.0), radius + 2.0, Stroke::new(1.5, AMBER), StrokeKind::Outside);
    }
}

#[derive(Clone, Copy, PartialEq)]
pub enum Tone {
    /// Só o ícone; ganha fundo ao passar o mouse.
    Quiet,
    Plain,
    Accent,
    Go,
    Danger,
    /// Opção escolhida entre outras.
    Picked,
}

impl Tone {
    /// Topo e base do degradê, e a cor do conteúdo.
    fn colors(self) -> (Color32, Color32, Color32) {
        match self {
            Tone::Quiet => (Color32::TRANSPARENT, Color32::TRANSPARENT, DIM),
            Tone::Plain => (LIFT, LIFT, TEXT),
            Tone::Accent => (AMBER, EMBER, INK),
            Tone::Picked => (rgb(0x2F4D53), rgb(0x2F4D53), AMBER),
            Tone::Go => (rgb(0x7BE3B0), rgb(0x46BC83), INK),
            Tone::Danger => (rgb(0xF98579), rgb(0xDB5148), Color32::WHITE),
        }
    }
}

fn plate(ui: &Ui, r: Rect, radius: f32, tone: Tone, hover: f32) {
    let (a, b, _) = tone.colors();
    if tone == Tone::Quiet {
        ui.painter().rect_filled(r, radius, LIFT.gamma_multiply(hover));
    } else if a == b {
        ui.painter().rect_filled(r, radius, mix(a, Color32::WHITE, 0.09 * hover));
    } else {
        gradient(ui.painter(), r, radius, mix(a, Color32::WHITE, 0.16 * hover), mix(b, Color32::WHITE, 0.16 * hover));
    }
}

/// Botão com texto e ícone opcional; `width` 0 usa o necessário.
pub fn button(ui: &mut Ui, i: Option<Icon>, text: &str, tone: Tone, width: f32) -> Response {
    let color = if tone == Tone::Quiet { TEXT } else { tone.colors().2 };
    let g = ui.painter().layout_no_wrap(text.into(), semi(14.5), color);
    let inner = g.size().x + if i.is_some() { 26.0 } else { 0.0 };
    let (r, resp) = ui.allocate_exact_size(vec2(if width > 0.0 { width } else { inner + 32.0 }, 40.0), Sense::click());
    announce(&resp, text, None);
    let h = ui.ctx().animate_bool(resp.id, resp.hovered());
    plate(ui, r, 12.0, tone, h);
    focus_ring(ui, &resp, r, 12.0);
    let mut x = r.center().x - inner / 2.0;
    if let Some(i) = i {
        icon(ui.painter(), pos2(x + 9.0, r.center().y), i, 18.0, color, true);
        x += 26.0;
    }
    ui.painter().galley(pos2(x, r.center().y - g.size().y / 2.0), g, color);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Escolha entre poucas opções, lado a lado.
pub fn segments<T: PartialEq + Copy>(ui: &mut Ui, now: &mut T, list: &[(T, &str, Option<Icon>)], width: f32) -> bool {
    let mut changed = false;
    Frame::new().fill(CARD).corner_radius(15).inner_margin(Margin::same(4)).show(ui, |ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let w = (width - 8.0 - 4.0 * (list.len() - 1) as f32) / list.len() as f32;
        ui.horizontal(|ui| {
            for (v, text, i) in list {
                let on = now == v;
                if button(ui, *i, text, if on { Tone::Picked } else { Tone::Quiet }, w).clicked() && !on {
                    (*now, changed) = (*v, true);
                }
            }
        });
    });
    changed
}

pub fn switch(ui: &mut Ui, on: &mut bool, text: &str) -> Response {
    let g = ui.painter().layout(text.into(), body(15.0), TEXT, ui.available_width() - 60.0);
    let (r, mut resp) = ui.allocate_exact_size(vec2(56.0 + g.size().x, g.size().y.max(32.0)), Sense::click());
    if resp.clicked() {
        *on = !*on;
        resp.mark_changed();
    }
    resp.widget_info(|| egui::WidgetInfo::selected(egui::Role::CheckBox, true, *on, text));
    let t = ui.ctx().animate_bool(resp.id, *on);
    let track = Rect::from_min_size(pos2(r.left(), r.center().y - 12.0), vec2(44.0, 24.0));
    ui.painter().rect_filled(track, 12.0, mix(LIFT, EMBER, t));
    ui.painter().circle_filled(pos2(track.left() + 12.0 + 20.0 * t, r.center().y), 8.5, mix(DIM, Color32::WHITE, t));
    focus_ring(ui, &resp, track, 12.0);
    ui.painter().galley(pos2(r.left() + 56.0, r.center().y - g.size().y / 2.0), g, TEXT);
    resp.on_hover_cursor(egui::CursorIcon::PointingHand)
}

/// Campo de texto com o nome em cima.
pub fn field(ui: &mut Ui, label: &str, text: &mut String, hint: &str) -> Response {
    ui.vertical(|ui| {
        ui.spacing_mut().item_spacing.y = 6.0;
        let l = ui.label(RichText::new(label).font(semi(13.0)).color(DIM));
        let e = egui::TextEdit::singleline(text).hint_text(hint).margin(Margin::symmetric(14, 11)).desired_width(f32::INFINITY);
        ui.add(e).labelled_by(l.id)
    })
    .inner
}

/// Marca do app: uma tela com o ponteiro dentro.
pub fn mark(p: &Painter, r: Rect) {
    gradient(p, r, r.width() * 0.32, AMBER, EMBER);
    icon(p, r.center(), Icon::Monitor, r.width() * 0.62, INK, true);
}

/// Painel em destaque.
pub fn sheet() -> Frame {
    Frame::new().fill(SURFACE).corner_radius(18)
}
