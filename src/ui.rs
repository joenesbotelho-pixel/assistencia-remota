//! Janela principal: compartilhar esta tela ou acessar outro computador.
use crate::host::{self, Host, Options};
use crate::icons::Icon;
use crate::p2p::Link;
use crate::pads::{self, Pads};
use crate::update::{self, State, Updater};
use crate::theme::{self, button, dim, field, segments, strong, switch, Tone, AMBER, GREEN, RED};
use crate::video::capture::monitors;
use crate::viewer::{self, Viewer};
use eframe::egui::{self, vec2, Margin, Sense, Ui};
use std::sync::atomic::Ordering::Relaxed;
use std::time::{Duration, Instant};

#[derive(Clone, Copy, PartialEq)]
enum Tab {
    Share,
    Watch,
}

pub struct App {
    rt: tokio::runtime::Runtime,
    tab: Tab,
    name: String,
    admin: bool,
    screens: Vec<String>,
    screen: usize,
    size: (u32, u32),
    fps: u32,
    mbps: u32,
    sound: bool,
    control: bool,
    clip: bool,
    adapt: bool,
    host: Option<Host>,
    copied: Option<Instant>,
    link: String,
    viewer: Option<Viewer>,
    problem: String,
    updater: Updater,
    /// Se o driver de controle está instalado, e quando isso foi visto.
    pads: (bool, Instant),
}

const WIDTH: f32 = 560.0;

impl App {
    pub fn new(cc: &eframe::CreationContext) -> App {
        theme::install(&cc.egui_ctx);
        let (rt, updater) = (tokio::runtime::Runtime::new().expect("threads de rede"), Updater::default());
        updater.check(rt.handle(), true);
        App {
            rt,
            updater,
            pads: (Pads::open().is_some(), Instant::now()),
            tab: Tab::Share,
            name: std::env::var("USERNAME").unwrap_or_default(),
            admin: crate::is_admin(),
            screens: monitors().into_iter().map(|m| m.name).collect(),
            screen: 0,
            size: (8192, 8192),
            fps: 60,
            mbps: 30,
            sound: true,
            control: true,
            clip: true,
            adapt: true,
            host: None,
            copied: None,
            link: String::new(),
            viewer: None,
            problem: String::new(),
        }
    }

    /// Versão atual e, se houver, a nova.
    fn update(&mut self, ui: &mut Ui) {
        // Atualizar fecha o app: no meio de uma sessão, só avisa.
        let busy = self.host.is_some() || self.viewer.is_some();
        match self.updater.state() {
            State::Available(n) => {
                ui.label(strong(format!("Saiu a versão {}. Você tem a {}.", n.version, update::VERSION), 15.0).color(AMBER));
                ui.label(dim("Atualize os dois computadores, para ficarem com a mesma versão."));
                if button(ui, Some(Icon::Check), "Atualizar agora", Tone::Go, WIDTH).clicked() {
                    self.updater.download(self.rt.handle(), n);
                }
            }
            State::Downloading(p) => drop(ui.label(dim(format!("Baixando a versão nova… {:.0}%", p * 100.0)))),
            State::Ready(_) if busy => drop(ui.label(dim("Versão nova baixada. Ela será instalada quando você encerrar a sessão."))),
            State::Ready(file) => {
                ui.label(dim("Instalando. O app reabre em seguida."));
                match update::install(&file) {
                    Ok(()) => ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close),
                    Err(e) => self.updater.fail(e),
                }
            }
            s => {
                ui.horizontal(|ui| {
                    let text = match &s {
                        State::Checking => "procurando atualização…",
                        State::UpToDate => "é a mais nova",
                        State::Failed(e) => e,
                        _ => "",
                    };
                    ui.label(dim(format!("Versão {}  {text}", update::VERSION)).size(13.0));
                    if s != State::Checking && ui.link(dim("Procurar atualização").size(13.0).underline()).clicked() {
                        self.updater.check(self.rt.handle(), false);
                    }
                });
            }
        }
    }

    fn share(&mut self, ui: &mut Ui) {
        let Some(h) = &self.host else {
            ui.label(dim("Crie um link e mande para quem vai ver ou controlar este computador. Ninguém entra sem você aceitar."));
            field(ui, "Seu nome", &mut self.name, "Como você aparece para a outra pessoa");
            if self.screens.len() > 1 {
                let list: Vec<_> = self.screens.iter().enumerate().map(|(i, s)| (i, s.as_str(), None)).collect();
                segments(ui, &mut self.screen, &list, WIDTH);
            }
            if button(ui, Some(Icon::Screen), "Compartilhar esta tela", Tone::Accent, WIDTH).clicked() {
                let name = if self.name.trim().is_empty() { "Alguém".into() } else { self.name.trim().to_string() };
                let o = Options { name, size: self.size, fps: self.fps, max_bits: self.mbps * 1_000_000, sound: self.sound, adapt: self.adapt };
                self.host = Some(Host::start(self.rt.handle(), o, self.control, self.clip, self.screen));
            }
            ui.label(dim("Resolução"));
            segments(ui, &mut self.size, &[((8192, 8192), "Original", None), ((2560, 1440), "1440p", None), ((1920, 1080), "1080p", None), ((1280, 720), "720p", None)], WIDTH);
            ui.label(dim("Quadros por segundo"));
            segments(ui, &mut self.fps, &[(30, "30", None), (60, "60", None), (120, "120", None), (144, "144", None)], WIDTH);
            ui.label(dim("Limite de internet (baixa sozinho se a rede não aguentar)"));
            segments(ui, &mut self.mbps, &[(8, "8 Mbps", None), (15, "15", None), (30, "30", None), (60, "60", None), (100, "100", None)], WIDTH);
            switch(ui, &mut self.adapt, "Usar a resolução da tela de quem conectar");
            switch(ui, &mut self.sound, "Enviar o som deste computador");
            switch(ui, &mut self.control, "Permitir mouse, teclado e controle");
            switch(ui, &mut self.clip, "Copiar e colar texto entre os dois computadores");
            if self.control && !self.pads.0 {
                if self.pads.1.elapsed() > Duration::from_secs(5) {
                    self.pads = (Pads::open().is_some(), Instant::now());
                }
                ui.horizontal(|ui| {
                    ui.label(dim("Para jogar com controle, falta o driver ViGEmBus.").size(13.0));
                    if ui.link(dim("Baixar da página oficial").size(13.0).underline()).clicked() {
                        ui.ctx().open_url(egui::OpenUrl::new_tab(pads::DRIVER));
                    }
                });
            }
            return;
        };
        let sh = h.shared.clone();
        let phase = sh.phase.lock().unwrap().clone();
        match &phase {
            host::Phase::Opening => drop(ui.label(dim("Preparando a conexão…"))),
            host::Phase::Failed(e) => drop(ui.colored_label(RED, e)),
            host::Phase::Waiting => {
                ui.label(strong("Pronto. Mande este link:", 17.0));
                if sh.offline.load(Relaxed) {
                    ui.colored_label(AMBER, "Sem acesso à internet: o link pode não funcionar.");
                }
            }
            host::Phase::Asking(who) => {
                theme::sheet().inner_margin(Margin::same(18)).show(ui, |ui| {
                    ui.set_width(WIDTH - 36.0);
                    ui.label(strong(format!("{who} quer entrar neste computador"), 18.0));
                    let can = if sh.control.load(Relaxed) { "Vai ver sua tela e usar seu mouse, teclado e controle de jogo." } else { "Vai só ver sua tela." };
                    ui.label(dim(format!("{can} Aceite apenas se você conhece a pessoa e combinou isso com ela.")));
                    ui.horizontal(|ui| {
                        if button(ui, Some(Icon::Check), "Aceitar", Tone::Go, 0.0).clicked() {
                            sh.answer(true);
                        }
                        if button(ui, Some(Icon::Close), "Recusar", Tone::Plain, 0.0).clicked() {
                            sh.answer(false);
                        }
                    });
                });
            }
            host::Phase::Connected(who) => {
                ui.label(strong(format!("{who} está vendo sua tela"), 18.0).color(GREEN));
                ui.label(dim(sh.info.lock().unwrap().clone()));
                if button(ui, Some(Icon::Close), &format!("Desconectar {who}"), Tone::Danger, WIDTH).clicked() {
                    sh.kick();
                }
            }
        }
        let link = sh.link.lock().unwrap().as_ref().map(|l| l.to_string());
        if let (Some(link), host::Phase::Waiting) = (link, &phase) {
            theme::sheet().inner_margin(Margin::same(14)).show(ui, |ui| {
                ui.set_width(WIDTH - 28.0);
                ui.add(egui::Label::new(dim(&link).monospace()).wrap());
            });
            let done = self.copied.is_some_and(|t| t.elapsed() < Duration::from_secs(2));
            let (i, t) = if done { (Icon::Check, "Copiado") } else { (Icon::Copy, "Copiar link") };
            if button(ui, Some(i), t, Tone::Accent, WIDTH).clicked() {
                ui.ctx().copy_text(link);
                self.copied = Some(Instant::now());
            }
            ui.label(dim("O link vale até você parar de compartilhar."));
        }
        let mut control = sh.control.load(Relaxed);
        if switch(ui, &mut control, "Permitir mouse, teclado e controle").changed() {
            sh.control.store(control, Relaxed);
            self.control = control;
        }
        let mut clip = sh.clip.load(Relaxed);
        if switch(ui, &mut clip, "Copiar e colar texto entre os dois computadores").changed() {
            sh.clip.store(clip, Relaxed);
            self.clip = clip;
        }
        if !self.admin && control {
            ui.label(dim("Janelas abertas como administrador só obedecem se este app também for aberto assim."));
            // Reiniciar troca o link; por isso só antes de alguém entrar.
            if phase == host::Phase::Waiting && button(ui, Some(Icon::Shield), "Reabrir como administrador", Tone::Plain, 0.0).clicked() && crate::reopen_as_admin() {
                ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
            }
        }
        if button(ui, None, "Parar de compartilhar", Tone::Plain, WIDTH).clicked() {
            self.host = None;
        }
    }

    fn watch(&mut self, ui: &mut Ui) {
        if let Some(v) = &self.viewer {
            let phase = v.shared.phase.lock().unwrap().clone();
            match phase {
                viewer::Phase::Connecting => drop(ui.label(strong("Procurando o outro computador…", 17.0))),
                viewer::Phase::Asking => drop(ui.label(strong("Conectado. Falta a outra pessoa aceitar.", 17.0))),
                viewer::Phase::Watching(who) => {
                    ui.label(strong(format!("Você está vendo a tela de {who}"), 17.0).color(GREEN));
                    ui.label(dim(v.shared.info.lock().unwrap().clone()));
                    ui.label(dim("Leve o mouse ao alto da tela para ver os controles, ou use:  Ctrl+Alt+Enter  tela cheia  ·  Ctrl+Alt+M  modo do mouse  ·  Ctrl+Alt+N  outro monitor  ·  Ctrl+Alt+Q  sair"));
                }
                viewer::Phase::Ended(why) => {
                    self.problem = why;
                    self.viewer = None;
                    return;
                }
            }
            if button(ui, Some(Icon::Close), "Encerrar", Tone::Danger, WIDTH).clicked() {
                self.viewer = None;
            }
            return;
        }
        ui.label(dim("Cole o link que a outra pessoa mandou. Ela precisa aceitar você."));
        field(ui, "Seu nome", &mut self.name, "Quem compartilha vai ver este nome");
        let go = field(ui, "Link", &mut self.link, "assistencia:?pc=…").lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
        if button(ui, Some(Icon::Link), "Conectar", Tone::Accent, WIDTH).clicked() || go {
            match Link::parse(&self.link) {
                Some(l) => {
                    self.problem.clear();
                    self.viewer = Some(Viewer::start(self.rt.handle(), l, self.name.trim().to_string()));
                }
                None => self.problem = "Esse link não é válido. Copie-o inteiro, começando por “assistencia:”.".into(),
            }
        }
        if !self.problem.is_empty() {
            ui.colored_label(AMBER, &self.problem);
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut Ui, _: &mut eframe::Frame) {
        // O pedido de entrada precisa aparecer mesmo com a janela atrás de outras.
        let asking = self.host.as_ref().is_some_and(|h| matches!(*h.shared.phase.lock().unwrap(), host::Phase::Asking(_)));
        if asking && !ui.input(|i| i.focused) {
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Minimized(false));
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::RequestUserAttention(egui::UserAttentionType::Critical));
        }
        if asking {
            self.tab = Tab::Share;
        }
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical().show(ui, |ui| {
                ui.vertical_centered(|ui| {
                    ui.set_max_width(WIDTH);
                    ui.with_layout(egui::Layout::top_down(egui::Align::Min), |ui| {
                        ui.spacing_mut().item_spacing.y = 11.0;
                        ui.add_space(10.0);
                        ui.horizontal(|ui| {
                            let (r, _) = ui.allocate_exact_size(vec2(44.0, 44.0), Sense::hover());
                            theme::mark(ui.painter(), r);
                            ui.label(egui::RichText::new("Assistência Remota").font(theme::bold(24.0)));
                        });
                        segments(ui, &mut self.tab, &[(Tab::Share, "Compartilhar esta tela", Some(Icon::Screen)), (Tab::Watch, "Acessar outro computador", Some(Icon::Link))], WIDTH);
                        match self.tab {
                            Tab::Share => self.share(ui),
                            Tab::Watch => self.watch(ui),
                        }
                        ui.add_space(6.0);
                        self.update(ui);
                    });
                });
            });
        });
        if self.host.is_some() || self.viewer.is_some() || self.copied.is_some() || matches!(self.updater.state(), State::Checking | State::Downloading(_) | State::Ready(_)) {
            ui.ctx().request_repaint_after(Duration::from_millis(250));
        }
    }
}
