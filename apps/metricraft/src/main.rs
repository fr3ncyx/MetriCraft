#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

mod instagram;
mod model;
mod store;
mod thumb;
mod tiktok;
mod youtube;

use craft_theme::{ACCENT_METRICRAFT as ACCENT, Palette};
use egui::{Align2, Color32, CornerRadius, FontId, Frame, Margin, Rect, RichText, Sense, Stroke, StrokeKind, TextureHandle, Ui, pos2, vec2};
use model::{Draft, Platform, Privacy};
use std::sync::mpsc::{Receiver, Sender, channel};
use store::Accounts;

#[derive(PartialEq, Clone, Copy)]
enum View {
    Compose,
    Accounts,
}

enum JobState {
    Waiting,
    Progress(f32),
    Done(String),
    Failed(String),
}

enum Msg {
    Progress(Platform, f32),
    Done(Platform, String),
    Failed(Platform, String),
    /// Account TikTok con i token rinnovati durante la pubblicazione, da salvare.
    TikTokAccount(store::TikTokAccount),
}

const APP: &str = "MetriCraft";
const ICON_PNG: &[u8] = include_bytes!("../../../assets/icon.png");
const CATEGORIES: [&str; 8] = ["Sport", "Auto e veicoli", "Intrattenimento", "Musica", "Gaming", "Istruzione", "Comicità", "Persone e blog"];

/// Segoe UI (testo, simboli, emoji) come font principale su Windows.
fn install_fonts(ctx: &egui::Context) {
    use egui::{FontData, FontDefinitions, FontFamily};
    use std::sync::Arc;
    let mut fonts = FontDefinitions::default();
    let dir = std::path::Path::new(r"C:\Windows\Fonts");
    let mut front = Vec::new();
    for (key, file) in [("segoe", "segoeui.ttf"), ("segoe-sym", "seguisym.ttf"), ("segoe-emoji", "seguiemj.ttf")] {
        if let Ok(bytes) = std::fs::read(dir.join(file)) {
            fonts.font_data.insert(key.into(), Arc::new(FontData::from_owned(bytes)));
            front.push(key.to_string());
        }
    }
    if let Some(list) = fonts.families.get_mut(&FontFamily::Proportional) {
        for (i, k) in front.iter().enumerate() {
            list.insert(i, k.clone());
        }
    }
    ctx.set_fonts(fonts);
}

/// Campo di una credenziale: occhio per mostrarla o nasconderla, ✕ per svuotarla in un clic.
/// Nascosta di default; ricorda la scelta finché l'app è aperta.
fn credential(ui: &mut Ui, id: &str, text: &mut String, hint: &str, secret: bool, width: f32) -> egui::Response {
    let p = pal();
    let key = egui::Id::unique(("show-credential", id));
    let mut show = !secret || ui.data(|d| d.get_temp::<bool>(key)).unwrap_or(false);
    let mut resp = None;
    ui.horizontal(|ui| {
        ui.spacing_mut().item_spacing.x = 4.0;
        let r = ui.add(egui::TextEdit::singleline(text).password(secret && !show).desired_width(width - 64.0).hint_text(hint));
        if secret {
            let (rect, b) = ui.allocate_exact_size(vec2(28.0, 24.0), Sense::click());
            let b = b.on_hover_text(if show { "Nascondi" } else { "Mostra" });
            if b.hovered() {
                ui.painter().rect_filled(rect, CornerRadius::same(4), p.panel_raised);
            }
            let c = rect.center();
            let stroke = Stroke::new(1.6, p.text);
            ui.painter().add(egui::Shape::ellipse_stroke(c, vec2(9.0, 5.5), stroke));
            ui.painter().circle_filled(c, 2.6, p.text);
            if !show {
                ui.painter().line_segment([c + vec2(-8.0, 8.0), c + vec2(8.0, -8.0)], Stroke::new(2.0, Color32::from_rgb(0xe8, 0x6a, 0x6a)));
            }
            if b.clicked() {
                show = !show;
                ui.data_mut(|d| d.insert_temp(key, show));
            }
        }
        let (rect, b) = ui.allocate_exact_size(vec2(26.0, 24.0), Sense::click());
        let b = b.on_hover_text("Svuota il campo");
        if b.hovered() {
            ui.painter().rect_filled(rect, CornerRadius::same(4), p.panel_raised);
        }
        ui.painter().text(rect.center(), Align2::CENTER_CENTER, "✕", FontId::proportional(13.0), if text.is_empty() { p.text_dim } else { p.text });
        if b.clicked() && !text.is_empty() {
            text.clear();
            ui.memory_mut(|m| m.request_focus(r.id));
            resp = Some(r.clone());
            ui.ctx().request_repaint();
        }
        resp.get_or_insert(r);
    });
    resp.unwrap()
}

fn pal() -> Palette {
    craft_theme::palette(ACCENT)
}

fn rgb(c: [u8; 3]) -> Color32 {
    Color32::from_rgb(c[0], c[1], c[2])
}

struct MetriCraft {
    draft: Draft,
    logo: Option<TextureHandle>,
    /// Piattaforma mostrata nell'anteprima.
    preview: Platform,
    /// Sezione delle impostazioni aperta.
    open: Option<Platform>,
    message: Option<String>,
    accounts: Accounts,
    view: View,
    connect_rx: Option<Receiver<Result<String, String>>>,
    ig_rx: Option<Receiver<Result<store::InstagramAccount, String>>>,
    ig_manual_id: String,
    ig_msg: Option<(bool, String)>,
    account_msg: Option<(bool, String)>,
    tt_connect_rx: Option<Receiver<Result<store::TikTokAccount, String>>>,
    tt_msg: Option<(bool, String)>,
    tt_creator: Option<tiktok::Creator>,
    tt_creator_rx: Option<Receiver<Result<(tiktok::Creator, store::TikTokAccount), String>>>,
    tt_creator_err: Option<String>,
    jobs: Vec<(Platform, JobState)>,
    tx: Sender<Msg>,
    rx: Receiver<Msg>,
    /// Miniatura del video scelto e percorso a cui si riferisce.
    thumb: Option<TextureHandle>,
    thumb_path: Option<std::path::PathBuf>,
    thumb_rx: Option<Receiver<(std::path::PathBuf, Result<thumb::Thumb, String>)>>,
}

impl MetriCraft {
    fn new(cc: &eframe::CreationContext<'_>) -> Self {
        install_fonts(&cc.egui_ctx);
        craft_theme::load_mode(APP);
        craft_theme::apply_mode(&cc.egui_ctx, ACCENT);
        let logo = image::load_from_memory(ICON_PNG).ok().map(|img| {
            let img = img.to_rgba8();
            let size = [img.width() as usize, img.height() as usize];
            cc.egui_ctx.load_texture("logo", egui::ColorImage::from_rgba_unmultiplied(size, img.as_raw()), Default::default())
        });
        let (tx, rx) = channel();
        let mut draft = Draft::default();
        // Un video passato da riga di comando (o trascinato sull'icona) è già scelto.
        if let Some(v) = std::env::args_os().nth(1).map(std::path::PathBuf::from).filter(|p| p.is_file()) {
            draft.youtube.title = v.file_stem().map(|n| n.to_string_lossy().chars().take(100).collect()).unwrap_or_default();
            draft.video = Some(v);
        }
        Self { draft, logo, preview: Platform::YouTube, open: Some(Platform::YouTube), message: None, accounts: Accounts::load(), view: if std::env::var("METRICRAFT_VIEW").is_ok_and(|v| v == "accounts") { View::Accounts } else { View::Compose }, connect_rx: None, ig_rx: None, ig_manual_id: String::new(), ig_msg: None, account_msg: None, tt_connect_rx: None, tt_msg: None, tt_creator: None, tt_creator_rx: None, tt_creator_err: None, jobs: Vec::new(), tx, rx, thumb: None, thumb_path: None, thumb_rx: None }
    }

    fn top_bar(&mut self, ui: &mut Ui) {
        let p = pal();
        let rect = ui.max_rect();
        let painter = ui.painter();
        let mut x = rect.min.x + 18.0;
        if let Some(logo) = &self.logo {
            let r = Rect::from_center_size(pos2(x + 15.0, rect.center().y), vec2(30.0, 30.0));
            egui::Image::new((logo.id(), r.size())).paint_at(ui, r);
            x += 40.0;
        }
        let w = painter.text(pos2(x, rect.center().y), Align2::LEFT_CENTER, "Metri", FontId::proportional(20.0), p.text).width();
        painter.text(pos2(x + w, rect.center().y), Align2::LEFT_CENTER, "Craft", FontId::proportional(20.0), ACCENT);
        painter.line_segment([rect.left_bottom(), rect.right_bottom()], Stroke::new(1.0, p.border));
        let tr = Rect::from_center_size(pos2(rect.max.x - 34.0, rect.center().y), vec2(36.0, 32.0));
        let resp = ui.interact(tr, egui::Id::unique("theme"), Sense::click()).on_hover_text(if p.dark { "Modalità chiara" } else { "Modalità scura" });
        ui.painter().text(tr.center(), Align2::CENTER_CENTER, if p.dark { "☀" } else { "🌙" }, FontId::proportional(17.0), p.text);
        if resp.clicked() {
            craft_theme::save_mode(APP, !p.dark);
            craft_theme::apply_mode(ui.ctx(), ACCENT);
        }
        for (i, (v, name)) in [(View::Compose, "Nuovo post"), (View::Accounts, "Account")].into_iter().enumerate() {
            let r = Rect::from_center_size(pos2(rect.max.x - 90.0 - 130.0 + i as f32 * 100.0 - 20.0 + 100.0 * 0.0, rect.center().y), vec2(92.0, 30.0));
            let on = self.view == v;
            let resp = ui.interact(r, egui::Id::unique(("tab", i)), Sense::click());
            if on || resp.hovered() {
                ui.painter().rect_filled(r, CornerRadius::same(6), if on { p.soft } else { p.panel_raised });
            }
            ui.painter().text(r.center(), Align2::CENTER_CENTER, name, FontId::proportional(14.0), if on { ACCENT } else { p.text });
            if resp.clicked() {
                self.view = v;
            }
        }
    }

    /// Controlla i messaggi dei thread (collegamento account e pubblicazioni).
    fn poll(&mut self, ctx: &egui::Context) {
        if let Some(rx) = &self.connect_rx
            && let Ok(r) = rx.try_recv()
        {
            self.connect_rx = None;
            match r {
                Ok(tok) => {
                    self.accounts.youtube.refresh_token = tok;
                    self.account_msg = Some(match self.accounts.save() {
                        Ok(()) => (true, "YouTube collegato.".into()),
                        Err(e) => (false, format!("Collegato, ma non riesco a salvare: {e}")),
                    });
                }
                Err(e) => self.account_msg = Some((false, e)),
            }
        }
        if let Some(rx) = &self.ig_rx
            && let Ok(r) = rx.try_recv()
        {
            self.ig_rx = None;
            self.ig_msg = Some(match r {
                Ok(acc) => {
                    let name = acc.username.clone();
                    self.accounts.instagram = acc;
                    match self.accounts.save() {
                        Ok(()) => (true, format!("Instagram collegato{}.", if name.is_empty() { String::new() } else { format!(" (@{name})") })),
                        Err(e) => (false, format!("Collegato, ma non riesco a salvare: {e}")),
                    }
                }
                Err(e) => (false, e),
            });
        }
        if let Some(rx) = &self.tt_connect_rx
            && let Ok(r) = rx.try_recv()
        {
            self.tt_connect_rx = None;
            self.tt_msg = Some(match r {
                Ok(acc) => {
                    let name = acc.display_name.clone();
                    self.accounts.tiktok = acc;
                    self.tt_creator = None;
                    self.tt_creator_err = None;
                    match self.accounts.save() {
                        Ok(()) => (true, format!("TikTok collegato{}.", if name.is_empty() { String::new() } else { format!(" ({name})") })),
                        Err(e) => (false, format!("Collegato, ma non riesco a salvare: {e}")),
                    }
                }
                Err(e) => (false, e),
            });
        }
        if let Some(rx) = &self.tt_creator_rx
            && let Ok(r) = rx.try_recv()
        {
            self.tt_creator_rx = None;
            match r {
                Ok((c, acc)) => {
                    self.tt_creator = Some(c);
                    self.accounts.tiktok = acc;
                    let _ = self.accounts.save();
                }
                Err(e) => self.tt_creator_err = Some(e),
            }
        }
        if self.ig_rx.is_some() || self.tt_connect_rx.is_some() || self.tt_creator_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
        if self.draft.video != self.thumb_path {
            self.thumb_path = self.draft.video.clone();
            self.thumb = None;
            self.thumb_rx = None;
            if let Some(v) = self.thumb_path.clone() {
                let (tx, rx) = channel();
                self.thumb_rx = Some(rx);
                std::thread::spawn(move || {
                    let r = thumb::load(&v, 720);
                    let _ = tx.send((v, r));
                });
            }
        }
        if let Some(rx) = &self.thumb_rx
            && let Ok((v, r)) = rx.try_recv()
        {
            self.thumb_rx = None;
            if Some(&v) == self.thumb_path.as_ref()
                && let Ok((w, h, px)) = r
            {
                self.thumb = Some(ctx.load_texture("thumb", egui::ColorImage::from_rgba_unmultiplied([w as usize, h as usize], &px), Default::default()));
            }
        }
        if self.thumb_rx.is_some() {
            ctx.request_repaint_after(std::time::Duration::from_millis(150));
        }
        while let Ok(m) = self.rx.try_recv() {
            let (pf, st) = match m {
                Msg::Progress(pf, f) => (pf, JobState::Progress(f)),
                Msg::Done(pf, u) => (pf, JobState::Done(u)),
                Msg::Failed(pf, e) => (pf, JobState::Failed(e)),
                Msg::TikTokAccount(acc) => {
                    self.accounts.tiktok = acc;
                    let _ = self.accounts.save();
                    continue;
                }
            };
            if let Some(j) = self.jobs.iter_mut().find(|j| j.0 == pf) {
                j.1 = st;
            }
        }
        if self.connect_rx.is_some() || self.jobs.iter().any(|j| matches!(j.1, JobState::Waiting | JobState::Progress(_))) {
            ctx.request_repaint_after(std::time::Duration::from_millis(200));
        }
    }

    /// Menu «giorno» (in italiano) e «orario» (ogni 15 minuti); scrive il risultato in `draft.when`.
    fn schedule_picker(&mut self, ui: &mut Ui) {
        use chrono::{Datelike, Duration, Local, NaiveDate, Timelike};
        const GIORNI: [&str; 7] = ["lun", "mar", "mer", "gio", "ven", "sab", "dom"];
        const MESI: [&str; 12] = ["gen", "feb", "mar", "apr", "mag", "giu", "lug", "ago", "set", "ott", "nov", "dic"];
        let now = Local::now();
        let today = now.date_naive();
        let label = |d: NaiveDate| {
            let base = format!("{} {}", d.day(), MESI[d.month0() as usize]);
            if d == today {
                format!("Oggi · {base}")
            } else if d == today + Duration::days(1) {
                format!("Domani · {base}")
            } else {
                format!("{} {base}", GIORNI[d.weekday().num_days_from_monday() as usize])
            }
        };
        // Primo orario ancora nel futuro per oggi (con un margine di 5 minuti).
        let first_valid = ((now.hour() * 60 + now.minute() + 5) / 15 + 1) as usize;
        let cur = model::parse_when(&self.draft.when);
        let before_day = cur.and_then(|(y, m, d, _, _)| NaiveDate::from_ymd_opt(y, m, d));
        let mut day = before_day;
        let mut slot = cur.map(|(_, _, _, h, mi)| (h * 4 + mi / 15) as usize).unwrap_or(0);
        ui.label("Quando");
        egui::ComboBox::from_id_salt("when_day").width(150.0).selected_text(day.map(label).unwrap_or_else(|| "Subito".into())).show_ui(ui, |ui| {
            ui.selectable_value(&mut day, None, "Subito");
            for i in 0..120 {
                let d = today + Duration::days(i);
                if i == 0 && first_valid >= 96 {
                    continue; // oggi non restano orari liberi
                }
                ui.selectable_value(&mut day, Some(d), label(d));
            }
        });
        if let Some(d) = day {
            if before_day.is_none() {
                slot = if d == today { first_valid } else { 48 }; // 12:00 per i giorni futuri
            }
            if d == today && slot < first_valid {
                slot = first_valid;
            }
            egui::ComboBox::from_id_salt("when_time").width(70.0).selected_text(format!("{:02}:{:02}", slot / 4, slot % 4 * 15)).show_ui(ui, |ui| {
                for s in 0..96usize {
                    if d == today && s < first_valid {
                        continue;
                    }
                    ui.selectable_value(&mut slot, s, format!("{:02}:{:02}", s / 4, s % 4 * 15));
                }
            });
            self.draft.when = format!("{:04}-{:02}-{:02} {:02}:{:02}", d.year(), d.month(), d.day(), slot / 4, slot % 4 * 15);
        } else {
            self.draft.when.clear();
        }
    }

    fn publish(&mut self) {
        self.message = None;
        let Some(video) = self.draft.video.clone() else { return };
        self.jobs = Platform::ALL.into_iter().filter(|p| self.draft.is_on(*p)).map(|p| (p, JobState::Waiting)).collect();
        for (pf, st) in self.jobs.iter_mut() {
            match pf {
                Platform::YouTube if self.accounts.youtube.connected() => {
                    let (acc, draft, tx, video) = (self.accounts.youtube.clone(), self.draft.clone(), self.tx.clone(), video.clone());
                    std::thread::spawn(move || {
                        let mut last = -1.0f32;
                        let r = youtube::upload(&acc, &draft, &video, &mut |d, t| {
                            let f = if t == 0 { 0.0 } else { d as f32 / t as f32 };
                            if f - last >= 0.01 || f >= 1.0 {
                                last = f;
                                let _ = tx.send(Msg::Progress(Platform::YouTube, f));
                            }
                        });
                        let _ = tx.send(match r {
                            Ok(u) => Msg::Done(Platform::YouTube, u),
                            Err(e) => Msg::Failed(Platform::YouTube, e),
                        });
                    });
                }
                Platform::YouTube => *st = JobState::Failed("YouTube non è collegato: apri la scheda Account.".into()),
                Platform::Instagram if self.accounts.instagram.connected() => {
                    let (acc, draft, tx, video) = (self.accounts.instagram.clone(), self.draft.clone(), self.tx.clone(), video.clone());
                    std::thread::spawn(move || {
                        // Instagram non ha una programmazione propria: l'app aspetta l'ora scelta (deve restare aperta).
                        if let Some(at) = model::when_local(&draft.when) {
                            while chrono::Local::now() < at {
                                std::thread::sleep(std::time::Duration::from_secs(1));
                            }
                        }
                        let tx2 = tx.clone();
                        let mut last = -1.0f32;
                        let r = instagram::publish(&acc, &draft, &video, Box::new(move |d, t| {
                            let f = if t == 0 { 0.0 } else { d as f32 / t as f32 };
                            if f - last >= 0.01 || f >= 1.0 {
                                last = f;
                                let _ = tx2.send(Msg::Progress(Platform::Instagram, f));
                            }
                        }));
                        let _ = tx.send(match r {
                            Ok(u) => Msg::Done(Platform::Instagram, u),
                            Err(e) => Msg::Failed(Platform::Instagram, e),
                        });
                    });
                }
                Platform::Instagram => *st = JobState::Failed("Instagram non è collegato: apri la scheda Account.".into()),
                Platform::TikTok if self.accounts.tiktok.connected() => {
                    let (acc, draft, tx, video) = (self.accounts.tiktok.clone(), self.draft.clone(), self.tx.clone(), video.clone());
                    std::thread::spawn(move || {
                        // TikTok non ha una programmazione propria: l'app aspetta l'ora scelta (deve restare aperta).
                        if let Some(at) = model::when_local(&draft.when) {
                            while chrono::Local::now() < at {
                                std::thread::sleep(std::time::Duration::from_secs(1));
                            }
                        }
                        let tx2 = tx.clone();
                        let mut last = -1.0f32;
                        let r = tiktok::publish(&acc, &draft, &video, &mut |f| {
                            if f - last >= 0.01 || f >= 1.0 {
                                last = f;
                                let _ = tx2.send(Msg::Progress(Platform::TikTok, f));
                            }
                        });
                        let _ = tx.send(match r {
                            Ok((m, acc)) => {
                                let _ = tx.send(Msg::TikTokAccount(acc));
                                Msg::Done(Platform::TikTok, m)
                            }
                            Err(e) => Msg::Failed(Platform::TikTok, e),
                        });
                    });
                }
                Platform::TikTok => *st = JobState::Failed("TikTok non è collegato: apri la scheda Account.".into()),
            }
        }
    }

    fn instagram_card(&mut self, ui: &mut Ui) {
        let p = pal();
        Frame::new().fill(p.panel_raised).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("Instagram").strong().size(16.0));
                let a = &self.accounts.instagram;
                let (txt, col) = if a.connected() { (format!("Collegato{}", if a.username.is_empty() { String::new() } else { format!(" · @{}", a.username) }), Color32::from_rgb(0x2e, 0xa0, 0x5a)) } else { ("Non collegato".to_string(), p.text_dim) };
                ui.label(RichText::new(txt).color(col));
            });
            ui.add_space(6.0);
            let busy = self.ig_rx.is_some();
            egui::Grid::new("ig_acc").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label("Token di accesso");
                credential(ui, "ig_token", &mut self.accounts.instagram.token, "incolla qui il token generato su Meta", true, 420.0);
                ui.end_row();
                ui.label("ID account (facoltativo)");
                credential(ui, "ig_id", &mut self.ig_manual_id, "solo se il collegamento non lo trova da solo", false, 420.0);
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if busy { "Controllo…" } else { "Verifica e collega" };
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(label).color(Color32::from_rgb(0x1a, 0x1c, 0x10))).fill(ACCENT).min_size(vec2(150.0, 30.0))).clicked() {
                    let (tok, id) = (self.accounts.instagram.token.clone(), self.ig_manual_id.clone());
                    let (tx, rx) = channel();
                    self.ig_rx = Some(rx);
                    self.ig_msg = None;
                    std::thread::spawn(move || {
                        let _ = tx.send(instagram::verify(&tok, &id));
                    });
                }
                if self.accounts.instagram.connected() && ui.button("Scollega").clicked() {
                    self.accounts.instagram = store::InstagramAccount::default();
                    let _ = self.accounts.save();
                    self.ig_msg = Some((true, "Instagram scollegato.".into()));
                }
            });
            if let Some((ok, m)) = &self.ig_msg {
                ui.label(RichText::new(m).color(if *ok { Color32::from_rgb(0x2e, 0xa0, 0x5a) } else { Color32::from_rgb(0xe8, 0x6a, 0x6a) }));
            }
        });
    }

    fn accounts_view(&mut self, ui: &mut Ui) {
        let p = pal();
        ui.heading("Account");
        ui.label(RichText::new("Le credenziali restano solo su questo PC (%APPDATA%\\MetriCraft).").color(p.text_dim));
        ui.add_space(10.0);
        ui.horizontal(|ui| {
            ui.label("Nome mostrato nell'anteprima");
            if ui.add(egui::TextEdit::singleline(&mut self.accounts.handle).hint_text("@il_tuo_account").desired_width(220.0)).changed() {
                let _ = self.accounts.save();
            }
        });
        ui.add_space(12.0);
        Frame::new().fill(p.panel_raised).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("YouTube").strong().size(16.0));
                let (txt, col) = if self.accounts.youtube.connected() { ("Collegato", Color32::from_rgb(0x2e, 0xa0, 0x5a)) } else { ("Non collegato", p.text_dim) };
                ui.label(RichText::new(txt).color(col));
            });
            ui.add_space(6.0);
            let busy = self.connect_rx.is_some();
            egui::Grid::new("yt_acc").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label("ID client");
                credential(ui, "yt_id", &mut self.accounts.youtube.client_id, "xxxx.apps.googleusercontent.com", true, 420.0);
                ui.end_row();
                ui.label("Segreto client");
                credential(ui, "yt_secret", &mut self.accounts.youtube.client_secret, "", true, 420.0);
                ui.end_row();
            });
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if busy { "In attesa del browser…" } else if self.accounts.youtube.connected() { "Ricollega" } else { "Collega YouTube" };
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(label).color(Color32::from_rgb(0x1a, 0x1c, 0x10))).fill(ACCENT).min_size(vec2(150.0, 30.0))).clicked() {
                    let (id, sec) = (self.accounts.youtube.client_id.clone(), self.accounts.youtube.client_secret.clone());
                    let (tx, rx) = channel();
                    self.connect_rx = Some(rx);
                    self.account_msg = None;
                    let _ = self.accounts.save();
                    std::thread::spawn(move || {
                        let _ = tx.send(youtube::connect(&id, &sec));
                    });
                }
                if self.accounts.youtube.connected() && ui.button("Scollega").clicked() {
                    self.accounts.youtube.refresh_token.clear();
                    let _ = self.accounts.save();
                    self.account_msg = Some((true, "YouTube scollegato.".into()));
                }
            });
            if busy {
                ui.label(RichText::new("Completa l'accesso nella finestra del browser. Se compare «Google non ha verificato questa app»: Avanzate → Vai a MetriCraft.").small().color(p.text_dim));
            }
            if let Some((ok, m)) = &self.account_msg {
                ui.label(RichText::new(m).color(if *ok { Color32::from_rgb(0x2e, 0xa0, 0x5a) } else { Color32::from_rgb(0xe8, 0x6a, 0x6a) }));
            }
        });
        ui.add_space(8.0);
        self.instagram_card(ui);
        ui.add_space(8.0);
        self.tiktok_card(ui);
    }

    fn tiktok_card(&mut self, ui: &mut Ui) {
        let p = pal();
        Frame::new().fill(p.panel_raised).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(14)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                ui.label(RichText::new("TikTok").strong().size(16.0));
                let a = &self.accounts.tiktok;
                let (txt, col) = if a.connected() { (format!("Collegato{}", if a.display_name.is_empty() { String::new() } else { format!(" · {}", a.display_name) }), Color32::from_rgb(0x2e, 0xa0, 0x5a)) } else { ("Non collegato".to_string(), p.text_dim) };
                ui.label(RichText::new(txt).color(col));
            });
            ui.add_space(6.0);
            let busy = self.tt_connect_rx.is_some();
            egui::Grid::new("tt_acc").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                ui.label("Chiave client");
                credential(ui, "tt_key", &mut self.accounts.tiktok.client_key, "la «Client key» del portale TikTok for Developers", true, 420.0);
                ui.end_row();
                ui.label("Segreto client");
                credential(ui, "tt_secret", &mut self.accounts.tiktok.client_secret, "", true, 420.0);
                ui.end_row();
                ui.label("Redirect URI");
                ui.add(egui::TextEdit::singleline(&mut tiktok::REDIRECT.to_string()).desired_width(420.0));
                ui.end_row();
            });
            ui.label(RichText::new("Il Redirect URI va registrato tale e quale nell'app su TikTok for Developers.").small().color(p.text_dim));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                let label = if busy { "In attesa del browser…" } else if self.accounts.tiktok.connected() { "Ricollega" } else { "Collega TikTok" };
                if ui.add_enabled(!busy, egui::Button::new(RichText::new(label).color(Color32::from_rgb(0x1a, 0x1c, 0x10))).fill(ACCENT).min_size(vec2(150.0, 30.0))).clicked() {
                    let (key, sec) = (self.accounts.tiktok.client_key.clone(), self.accounts.tiktok.client_secret.clone());
                    let (tx, rx) = channel();
                    self.tt_connect_rx = Some(rx);
                    self.tt_msg = None;
                    let _ = self.accounts.save();
                    std::thread::spawn(move || {
                        let _ = tx.send(tiktok::connect(&key, &sec));
                    });
                }
                if self.accounts.tiktok.connected() && ui.button("Scollega").clicked() {
                    let (k, s) = (self.accounts.tiktok.client_key.clone(), self.accounts.tiktok.client_secret.clone());
                    self.accounts.tiktok = store::TikTokAccount { client_key: k, client_secret: s, ..Default::default() };
                    self.tt_creator = None;
                    let _ = self.accounts.save();
                    self.tt_msg = Some((true, "TikTok scollegato.".into()));
                }
            });
            if busy {
                ui.label(RichText::new("Completa l'accesso nella finestra del browser, poi torna qui.").small().color(p.text_dim));
            }
            if let Some((ok, m)) = &self.tt_msg {
                ui.label(RichText::new(m).color(if *ok { Color32::from_rgb(0x2e, 0xa0, 0x5a) } else { Color32::from_rgb(0xe8, 0x6a, 0x6a) }));
            }
        });
    }

    /// Carica nome e opzioni del profilo TikTok (una volta), serve per la sezione «Preimpostazioni TikTok».
    fn load_tiktok_creator(&mut self) {
        if !self.accounts.tiktok.connected() || self.tt_creator.is_some() || self.tt_creator_rx.is_some() || self.tt_creator_err.is_some() {
            return;
        }
        let acc = self.accounts.tiktok.clone();
        let (tx, rx) = channel();
        self.tt_creator_rx = Some(rx);
        std::thread::spawn(move || {
            let _ = tx.send(tiktok::creator(&acc));
        });
    }

    fn tiktok_section(&mut self, ui: &mut Ui) {
        let p = pal();
        if !self.accounts.tiktok.connected() {
            ui.label(RichText::new("TikTok non è collegato: apri la scheda Account.").color(p.text_dim));
            return;
        }
        let Some(c) = self.tt_creator.clone() else {
            if let Some(e) = self.tt_creator_err.clone() {
                ui.label(RichText::new(e).color(Color32::from_rgb(0xe8, 0x6a, 0x6a)));
                if ui.button("Riprova").clicked() {
                    self.tt_creator_err = None;
                }
            } else {
                ui.label(RichText::new("Carico le impostazioni del tuo profilo TikTok…").color(p.text_dim));
            }
            return;
        };
        let o = &mut self.draft.tiktok;
        ui.label(RichText::new(format!("Pubblichi come: {}{}", c.nickname, if c.username.is_empty() { String::new() } else { format!(" (@{})", c.username) })).strong());
        if c.max_duration_sec > 0 {
            ui.label(RichText::new(format!("Durata massima del video sul tuo profilo: {} secondi.", c.max_duration_sec)).small().color(p.text_dim));
        }
        ui.add_space(6.0);
        ui.horizontal(|ui| {
            ui.label("Chi può visualizzare il tuo post?");
            let shown = if o.privacy.is_empty() { "Seleziona…" } else { tiktok::privacy_label(&o.privacy) };
            egui::ComboBox::from_id_salt("tt_priv").selected_text(shown).show_ui(ui, |ui| {
                for opt in &c.privacy_options {
                    // I contenuti di marca non possono essere privati.
                    let blocked = o.commercial && o.branded && opt == "SELF_ONLY";
                    ui.add_enabled_ui(!blocked, |ui| {
                        ui.selectable_value(&mut o.privacy, opt.clone(), tiktok::privacy_label(opt));
                    });
                }
            });
        });
        ui.add_space(4.0);
        ui.label("Consenti agli utenti di:");
        ui.horizontal(|ui| {
            ui.add_enabled(!c.comment_disabled, egui::Checkbox::new(&mut o.comments, "Commentare"));
            ui.add_enabled(!c.duet_disabled, egui::Checkbox::new(&mut o.duet, "Duetto"));
            ui.add_enabled(!c.stitch_disabled, egui::Checkbox::new(&mut o.stitch, "Stitch"));
        });
        if c.comment_disabled || c.duet_disabled || c.stitch_disabled {
            ui.label(RichText::new("Alcune opzioni sono disattivate nelle impostazioni del tuo profilo TikTok.").small().color(p.text_dim));
        }
        ui.add_space(4.0);
        ui.checkbox(&mut o.commercial, "Divulgazione dei contenuti commerciali");
        ui.label(RichText::new("Attiva se il video promuove un brand, un prodotto o un servizio (tuo o di terzi).").small().color(p.text_dim));
        if o.commercial {
            ui.indent("tt_comm", |ui| {
                ui.checkbox(&mut o.your_brand, "Il tuo brand: promuovi la tua attività");
                ui.checkbox(&mut o.branded, "Contenuto di marca: promuovi un altro brand o un terzo");
                if o.branded && o.privacy == "SELF_ONLY" {
                    o.privacy.clear();
                }
                let tag = match (o.your_brand, o.branded) {
                    (_, true) => "Il video sarà etichettato «Collaborazione a pagamento».",
                    (true, false) => "Il video sarà etichettato «Promozione».",
                    _ => "Seleziona almeno un'opzione.",
                };
                ui.label(RichText::new(tag).small().color(p.text_dim));
            });
        }
        ui.checkbox(&mut o.ai_generated, "Contenuto generato dall'IA");
        ui.add_space(4.0);
        let terms = if o.commercial && o.branded { "Pubblicando accetti la Branded Content Policy e la Music Usage Confirmation di TikTok." } else { "Pubblicando accetti la Music Usage Confirmation di TikTok." };
        ui.label(RichText::new(terms).small().color(p.text_dim));
        ui.label(RichText::new("Dopo il caricamento TikTok può impiegare qualche minuto a elaborare il video. Finché l'app non è verificata da TikTok si può pubblicare solo da un account TikTok privato, e i post sono visibili solo a te.").small().color(p.text_dim));
    }

    fn platform_chip(&mut self, ui: &mut Ui, pf: Platform) {
        let p = pal();
        let on = self.draft.is_on(pf);
        let c = rgb(pf.color());
        let text = RichText::new(format!("{}  ·  {}", pf.name(), pf.kind())).color(if on { p.text } else { p.text_dim });
        let btn = egui::Button::new(text).fill(if on { craft_theme::mix(p.panel_raised, c, 0.18) } else { p.panel_raised }).stroke(Stroke::new(1.0, if on { c } else { p.border })).corner_radius(CornerRadius::same(14));
        if ui.add(btn).clicked() {
            self.draft.set_on(pf, !on);
        }
    }

    fn section(&mut self, ui: &mut Ui, pf: Platform, body: impl FnOnce(&mut Self, &mut Ui)) {
        let p = pal();
        let is_open = self.open == Some(pf);
        Frame::new().fill(p.panel_raised).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            let head = ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(rgb(pf.color())));
                ui.label(RichText::new(format!("Preimpostazioni {}", pf.name())).strong());
                ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| ui.label(if is_open { "▲" } else { "▼" }));
            });
            if ui.interact(head.response.rect, head.response.id.with(("sec", pf as u8)), Sense::click()).clicked() {
                self.open = if is_open { None } else { Some(pf) };
            }
            if is_open {
                ui.add_space(8.0);
                body(self, ui);
            }
        });
        ui.add_space(6.0);
    }

    fn privacy_combo(ui: &mut Ui, id: &str, v: &mut Privacy) {
        egui::ComboBox::from_id_salt(id).selected_text(v.label()).show_ui(ui, |ui| {
            for o in [Privacy::Public, Privacy::Unlisted, Privacy::Private] {
                ui.selectable_value(v, o, o.label());
            }
        });
    }

    fn composer(&mut self, ui: &mut Ui) {
        let p = pal();
        ui.horizontal_wrapped(|ui| {
            for pf in Platform::ALL {
                self.platform_chip(ui, pf);
            }
        });
        ui.add_space(10.0);

        // Video
        Frame::new().fill(p.field).stroke(Stroke::new(1.0, p.border)).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(12)).show(ui, |ui| {
            ui.set_width(ui.available_width());
            ui.horizontal(|ui| {
                if ui.button("Scegli il video…").clicked()
                    && let Some(f) = rfd::FileDialog::new().add_filter("Video", &["mp4", "mov", "webm", "m4v"]).pick_file()
                {
                    if self.draft.youtube.title.is_empty() {
                        self.draft.youtube.title = f.file_stem().map(|s| s.to_string_lossy().chars().take(100).collect()).unwrap_or_default();
                    }
                    self.draft.video = Some(f);
                }
                match &self.draft.video {
                    Some(v) => ui.label(RichText::new(v.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()).color(p.text)),
                    None => ui.label(RichText::new("Nessun video scelto").color(p.text_dim)),
                };
            });
        });
        ui.add_space(8.0);

        // Didascalia
        let n = self.draft.caption.chars().count();
        ui.add(egui::TextEdit::multiline(&mut self.draft.caption).desired_rows(5).desired_width(f32::INFINITY).hint_text("Scrivi la didascalia e gli #hashtag…"));
        ui.horizontal(|ui| {
            ui.label(RichText::new(format!("{} / 30 #", self.draft.hashtags().len())).small().color(p.text_dim));
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                ui.label(RichText::new(format!("{n} / 2000")).small().color(p.text_dim));
            });
        });
        ui.add_space(10.0);

        if self.draft.is_on(Platform::Instagram) {
            self.section(ui, Platform::Instagram, |s, ui| {
                let o = &mut s.draft.instagram;
                egui::Grid::new("ig").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label("Collaboratori");
                    ui.add(egui::TextEdit::singleline(&mut o.collaborators).hint_text("@account, @account").desired_width(260.0));
                    ui.end_row();
                    ui.label("Audio del reel");
                    ui.add(egui::TextEdit::singleline(&mut o.audio_name).hint_text("Nome del brano").desired_width(260.0));
                    ui.end_row();
                });
                ui.checkbox(&mut o.show_on_feed, "Mostra Reel sul feed");
                ui.checkbox(&mut o.ai_generated, "Contenuto generato dall'IA");
            });
        }
        if self.draft.is_on(Platform::TikTok) {
            self.load_tiktok_creator();
            self.section(ui, Platform::TikTok, |s, ui| s.tiktok_section(ui));
        }
        if self.draft.is_on(Platform::YouTube) {
            self.section(ui, Platform::YouTube, |s, ui| {
                let o = &mut s.draft.youtube;
                ui.label("Video o titolo breve");
                ui.add(egui::TextEdit::singleline(&mut o.title).desired_width(f32::INFINITY));
                ui.label(RichText::new(format!("{} / 100", o.title.chars().count())).small().color(pal().text_dim));
                egui::Grid::new("yt").num_columns(2).spacing([14.0, 8.0]).show(ui, |ui| {
                    ui.label("Configurazione del pubblico");
                    egui::ComboBox::from_id_salt("yt_kids").selected_text(if o.made_for_kids { "Sì, è un video per bambini" } else { "No, non è un video destinato ai bambini" }).show_ui(ui, |ui| {
                        ui.selectable_value(&mut o.made_for_kids, false, "No, non è un video destinato ai bambini");
                        ui.selectable_value(&mut o.made_for_kids, true, "Sì, è un video per bambini");
                    });
                    ui.end_row();
                    ui.label("Configurazione della privacy");
                    Self::privacy_combo(ui, "yt_priv", &mut o.privacy);
                    ui.end_row();
                    ui.label("Categoria");
                    egui::ComboBox::from_id_salt("yt_cat").selected_text(o.category.clone()).show_ui(ui, |ui| {
                        for c in CATEGORIES {
                            ui.selectable_value(&mut o.category, c.to_string(), c);
                        }
                    });
                    ui.end_row();
                    ui.label("Aggiungi alla playlist (non ancora attivo)");
                    ui.add(egui::TextEdit::singleline(&mut o.playlist).desired_width(260.0));
                    ui.end_row();
                    ui.label("Etichette");
                    ui.add(egui::TextEdit::singleline(&mut o.tags).hint_text("separate da virgola").desired_width(260.0));
                    ui.end_row();
                });
                ui.checkbox(&mut o.ai_generated, "Contenuto generato dall'IA");
            });
        }

        // Errori
        let errors = self.draft.errors();
        if !errors.is_empty() {
            Frame::new().fill(Color32::from_rgb(0x4a, 0x1f, 0x22).gamma_multiply(if p.dark { 1.0 } else { 0.25 })).stroke(Stroke::new(1.0, Color32::from_rgb(0xd0, 0x4a, 0x4a))).corner_radius(CornerRadius::same(8)).inner_margin(Margin::same(10)).show(ui, |ui| {
                ui.set_width(ui.available_width());
                ui.label(RichText::new(format!("⚠ {} errori", errors.len())).strong().color(Color32::from_rgb(0xe8, 0x6a, 0x6a)));
                for (pf, m) in errors {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new("●").color(rgb(pf.color())));
                        ui.label(m);
                    });
                }
            });
            ui.add_space(8.0);
        }

        // Pubblicazione
        ui.horizontal(|ui| {
            self.schedule_picker(ui);
            ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
                let ok = self.draft.errors().is_empty();
                let label = if self.draft.when.trim().is_empty() { "Pubblica ora" } else { "Programma" };
                if ui.add_enabled(ok, egui::Button::new(RichText::new(label).strong().color(Color32::from_rgb(0x1a, 0x1c, 0x10))).fill(ACCENT).min_size(vec2(130.0, 32.0))).clicked() {
                    self.publish();
                }
            });
        });
        if !self.draft.when.is_empty() && self.draft.is_on(Platform::YouTube) {
            ui.label(RichText::new("Programmato: su YouTube il video resta privato fino all'ora scelta, poi diventa pubblico.").small().color(p.text_dim));
        }
        for (pf, st) in &self.jobs {
            ui.add_space(6.0);
            ui.horizontal(|ui| {
                ui.label(RichText::new("●").color(rgb(pf.color())));
                ui.label(RichText::new(pf.name()).strong());
                match st {
                    JobState::Waiting => {
                        ui.label("In attesa…");
                    }
                    JobState::Progress(f) => {
                        ui.add(egui::ProgressBar::new(*f).desired_width(220.0).show_percentage());
                    }
                    JobState::Done(u) => {
                        ui.label(RichText::new("Pubblicato").color(Color32::from_rgb(0x2e, 0xa0, 0x5a)));
                        ui.add(egui::TextEdit::singleline(&mut u.as_str()).desired_width(260.0));
                    }
                    JobState::Failed(e) => {
                        ui.label(RichText::new(e).color(Color32::from_rgb(0xe8, 0x6a, 0x6a)));
                    }
                }
            });
        }
    }

    fn preview(&mut self, ui: &mut Ui) {
        let p = pal();
        ui.horizontal(|ui| {
            for pf in Platform::ALL {
                if ui.selectable_label(self.preview == pf, pf.name()).clicked() {
                    self.preview = pf;
                }
            }
        });
        ui.add_space(8.0);
        let h = (ui.available_height() - 60.0).clamp(300.0, 640.0);
        let size = vec2(h * 9.0 / 16.0, h);
        let (rect, _) = ui.allocate_exact_size(size, Sense::hover());
        let round = CornerRadius::same(14);
        let painter = ui.painter();
        painter.rect(rect, round, Color32::from_rgb(0x1b, 0x1d, 0x22), Stroke::new(1.0, p.border), StrokeKind::Inside);
        match &self.thumb {
            Some(tex) => {
                // «Cover»: riempie il telefono tagliando i lati del fotogramma.
                let (ta, ia) = (rect.width() / rect.height(), tex.size()[0] as f32 / tex.size()[1] as f32);
                let uv = if ia > ta {
                    let f = ta / ia;
                    Rect::from_min_max(pos2((1.0 - f) / 2.0, 0.0), pos2((1.0 + f) / 2.0, 1.0))
                } else {
                    let f = ia / ta;
                    Rect::from_min_max(pos2(0.0, (1.0 - f) / 2.0), pos2(1.0, (1.0 + f) / 2.0))
                };
                egui::Image::new((tex.id(), rect.size())).uv(uv).corner_radius(round).paint_at(ui, rect);
            }
            None => {
                let msg = if self.draft.video.is_none() { "Scegli un video" } else if self.thumb_rx.is_some() { "Carico l'anteprima…" } else { "Anteprima non disponibile" };
                ui.painter().text(rect.center(), Align2::CENTER_CENTER, msg, FontId::proportional(14.0), Color32::from_gray(200));
            }
        }
        let painter = ui.painter();
        // Sfumatura scura in basso per leggere il testo.
        let g = Rect::from_min_max(pos2(rect.min.x + 1.0, rect.max.y - 190.0), pos2(rect.max.x - 1.0, rect.max.y - 1.0));
        let mut mesh = egui::Mesh::default();
        let (top, bot) = (Color32::TRANSPARENT, Color32::from_black_alpha(200));
        mesh.colored_vertex(g.left_top(), top);
        mesh.colored_vertex(g.right_top(), top);
        mesh.colored_vertex(g.right_bottom(), bot);
        mesh.colored_vertex(g.left_bottom(), bot);
        mesh.add_triangle(0, 1, 2);
        mesh.add_triangle(0, 2, 3);
        painter.add(mesh);

        let white = Color32::WHITE;
        let handle = if self.accounts.handle.trim().is_empty() { "@il_tuo_account".to_string() } else { self.accounts.handle.trim().to_string() };
        // Colonna dei pulsanti a destra.
        let icons: &[&str] = match self.preview {
            Platform::YouTube => &["👍", "👎", "💬", "↪"],
            _ => &["♡", "💬", "➤", "⋯"],
        };
        for (i, ic) in icons.iter().enumerate() {
            let c = pos2(rect.max.x - 26.0, rect.max.y - 190.0 + i as f32 * 38.0);
            painter.text(c, Align2::CENTER_CENTER, *ic, FontId::proportional(21.0), white);
            if self.preview != Platform::YouTube && i < 3 {
                painter.text(c + vec2(0.0, 17.0), Align2::CENTER_CENTER, "0", FontId::proportional(10.0), white);
            }
        }
        // Testo in basso: account e didascalia (due righe al massimo).
        let text_w = rect.width() - 76.0;
        let caption = match self.preview {
            Platform::YouTube => self.draft.youtube.title.clone(),
            _ => self.draft.caption.clone(),
        };
        let mut job = egui::text::LayoutJob::simple(caption, FontId::proportional(12.5), white, text_w);
        job.wrap.max_rows = 2;
        job.wrap.break_anywhere = true;
        let galley = painter.layout_job(job);
        let mut y = rect.max.y - 16.0;
        let sub = match self.preview {
            Platform::Instagram => format!("♪ {}", if self.draft.instagram.audio_name.trim().is_empty() { "Audio originale".to_string() } else { self.draft.instagram.audio_name.trim().to_string() }),
            Platform::TikTok => format!("♪ Suono originale - {}", handle.trim_start_matches('@')),
            Platform::YouTube => String::new(),
        };
        if !sub.is_empty() {
            painter.text(pos2(rect.min.x + 14.0, y), Align2::LEFT_BOTTOM, sub, FontId::proportional(11.0), Color32::from_gray(225));
            y -= 20.0;
        }
        y -= galley.size().y;
        painter.galley(pos2(rect.min.x + 14.0, y), galley, white);
        y -= 8.0;
        // Riga dell'account, con il pulsante «Segui» / «Iscriviti».
        let cy = y - 14.0;
        painter.circle_filled(pos2(rect.min.x + 26.0, cy), 12.0, ACCENT);
        let name = painter.text(pos2(rect.min.x + 44.0, cy), Align2::LEFT_CENTER, &handle, FontId::proportional(12.5), white);
        let btn = if self.preview == Platform::YouTube { "Iscriviti" } else { "Segui" };
        let bx = name.max.x + 10.0;
        let br = Rect::from_min_size(pos2(bx, cy - 11.0), vec2(if self.preview == Platform::YouTube { 62.0 } else { 46.0 }, 22.0));
        if br.max.x < rect.max.x - 48.0 {
            if self.preview == Platform::YouTube {
                painter.rect_filled(br, CornerRadius::same(11), white);
                painter.text(br.center(), Align2::CENTER_CENTER, btn, FontId::proportional(11.0), Color32::BLACK);
            } else {
                painter.rect_stroke(br, CornerRadius::same(5), Stroke::new(1.0, white), StrokeKind::Inside);
                painter.text(br.center(), Align2::CENTER_CENTER, btn, FontId::proportional(11.0), white);
            }
        }
        ui.add_space(8.0);
        ui.label(RichText::new("Le anteprime sono un'approssimazione di come apparirà il post quando pubblicato.").small().color(p.text_dim));
    }
}

impl eframe::App for MetriCraft {
    fn ui(&mut self, ui: &mut Ui, _frame: &mut eframe::Frame) {
        let p = pal();
        self.poll(ui.ctx());
        egui::Panel::top("top").exact_size(52.0).frame(Frame::new().fill(p.bar)).show(ui, |ui| self.top_bar(ui));
        egui::Panel::right("preview").exact_size(380.0).frame(Frame::new().fill(p.panel_raised).inner_margin(Margin::same(18))).show(ui, |ui| self.preview(ui));
        egui::CentralPanel::default().frame(Frame::new().fill(p.panel).inner_margin(Margin::symmetric(24, 16))).show(ui, |ui| {
            egui::ScrollArea::vertical().auto_shrink(false).show(ui, |ui| match self.view {
                View::Compose => self.composer(ui),
                View::Accounts => self.accounts_view(ui),
            });
        });
    }
}

fn main() -> eframe::Result {
    let mut viewport = egui::ViewportBuilder::default().with_title(APP).with_inner_size([1200.0, 780.0]).with_min_inner_size([940.0, 620.0]);
    if let Ok(img) = image::load_from_memory(ICON_PNG) {
        let img = img.to_rgba8();
        let (width, height) = img.dimensions();
        viewport = viewport.with_icon(egui::IconData { rgba: img.into_raw(), width, height });
    }
    eframe::run_native(APP, eframe::NativeOptions { viewport, ..Default::default() }, Box::new(|cc| Ok(Box::new(MetriCraft::new(cc)))))
}

#[cfg(test)]
mod edit_tests {
    use egui::{Event, Key, Modifiers};

    /// Come arriva da Windows: Ctrl premuto vale anche come «command».
    const CTRL: Modifiers = Modifiers { ctrl: true, command: true, alt: false, shift: false, mac_cmd: false };

    /// Esegue un fotogramma con i tasti dati su un campo di testo (anche a pallini).
    fn type_keys(password: bool, start: &str, keys: &[(Key, Modifiers)]) -> String {
        let ctx = egui::Context::default();
        let mut text = start.to_string();
        let id = egui::Id::unique("t");
        let frame = |ctx: &egui::Context, text: &mut String, events: Vec<Event>| {
            let raw = egui::RawInput { events, ..Default::default() };
            let mut out = ctx.run_ui(raw, |ui| {
                let r = ui.add(egui::TextEdit::singleline(text).password(password).id(id));
                if !r.has_focus() {
                    r.request_focus();
                }
            });
            out.textures_delta.clear();
        };
        frame(&ctx, &mut text, vec![]);
        frame(&ctx, &mut text, vec![]);
        for (k, m) in keys {
            frame(&ctx, &mut text, vec![Event::Key { key: *k, physical_key: Some(*k), pressed: true, repeat: false, modifiers: *m }]);
        }
        text
    }

    #[test]
    fn select_all_and_word_delete_work() {
        for pw in [false, true] {
            assert_eq!(type_keys(pw, "abc def", &[(Key::A, CTRL), (Key::Backspace, Modifiers::NONE)]), "", "ctrl+A poi Canc (password={pw})");
            assert_eq!(type_keys(pw, "abc def", &[(Key::End, Modifiers::NONE), (Key::Backspace, CTRL)]), "abc ", "ctrl+Backspace (password={pw})");
            assert_eq!(type_keys(pw, "abc def", &[(Key::Home, Modifiers::NONE), (Key::Delete, CTRL)]), " def", "ctrl+Canc (password={pw})");
        }
    }
}
