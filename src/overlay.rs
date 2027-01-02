//! Janela do chat: transparente, sempre no topo e atravessável pelo mouse.
//!
//! Cada mensagem é desenhada uma única vez (texto, contorno e sombra) e guardada
//! como imagem; mostrar o chat é só copiar essas imagens. Sem mensagens novas,
//! o overlay não consome processamento.

use std::cell::RefCell;
use std::sync::mpsc::{channel, Receiver};
use std::time::{Duration, Instant};

use windows::core::{w, Interface, Result};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Direct2D::Common::*;
use windows::Win32::Graphics::Direct2D::*;
use windows::Win32::Graphics::DirectWrite::*;
use windows::Win32::Graphics::Dxgi::Common::DXGI_FORMAT_B8G8R8A8_UNORM;
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::chat::{ChatClient, ChatMessage, Platform};
use crate::config::Config;
use crate::gdi::{instance, Canvas};

// Aparência do chat. Medidas em pixels a 100% de escala do Windows.
const MAX_MESSAGES: usize = 25;
const PADDING: f32 = 15.0;
const MESSAGE_GAP: f32 = 8.0;
const NAME_GAP: f32 = 5.0;
const TEXT_COLOR: u32 = 0xFFFFFF;
/// Com os dois chats juntos, este símbolo antes do nome diz de onde veio a mensagem.
const TWITCH_MARK: (&str, u32) = ("■", 0x9146FF);
const TIKTOK_MARK: (&str, u32) = ("♪", 0xFE2C55);
const OUTLINE: f32 = 1.5;
const GLOW_RADIUS: f32 = 5.0;
const GLOW_OPACITY: f32 = 0.8;
const FADE_IN: Duration = Duration::from_millis(300);
const FADE_IN_SHIFT: f32 = 10.0;

const WM_CHAT: u32 = WM_APP + 1;
const FADE_TIMER: usize = 1;

thread_local! {
    static OVERLAY: RefCell<Option<Overlay>> = const { RefCell::new(None) };
}

pub fn start(config: &Config) -> Result<()> {
    stop();
    let overlay = Overlay::new(config)?;
    let hwnd = overlay.hwnd;
    OVERLAY.with(|slot| *slot.borrow_mut() = Some(overlay));
    with_overlay(hwnd, |overlay| {
        if !config.channel.is_empty() {
            overlay.add(ChatMessage::system(format!("Conectado ao canal {}! Boa live! 🚀", config.channel)));
        }
        if !config.tiktok.is_empty() {
            overlay.add(ChatMessage::system(format!("Procurando a live de @{} no TikTok...", config.tiktok)));
        }
        overlay.refresh();
    });
    unsafe {
        let _ = ShowWindow(hwnd, SW_SHOWNOACTIVATE);
    }
    Ok(())
}

pub fn stop() {
    let overlay = OVERLAY.with(|slot| slot.borrow_mut().take());
    if let Some(overlay) = overlay {
        unsafe {
            let _ = DestroyWindow(overlay.hwnd);
        }
    }
}

fn with_overlay(hwnd: HWND, action: impl FnOnce(&mut Overlay)) {
    OVERLAY.with(|slot| {
        if let Ok(mut slot) = slot.try_borrow_mut() {
            if let Some(overlay) = slot.as_mut().filter(|o| o.hwnd == hwnd) {
                action(overlay);
            }
        }
    });
}

struct Shown {
    image: MessageImage,
    since: Instant,
}

struct Overlay {
    hwnd: HWND,
    scale: f32,
    top: bool,
    right: bool,
    canvas: Canvas,
    painter: TextPainter,
    messages: Vec<Shown>,
    incoming: Receiver<ChatMessage>,
    _chats: Vec<ChatClient>,
}

impl Overlay {
    fn new(config: &Config) -> Result<Overlay> {
        unsafe {
            let monitor = MonitorFromPoint(POINT::default(), MONITOR_DEFAULTTOPRIMARY);
            let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
            let _ = GetMonitorInfoW(monitor, &mut info);
            let (mut dpi, mut dpi_y) = (96, 96);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut dpi_y);
            let scale = dpi as f32 / 96.0;

            let area = info.rcWork;
            let width = (config.width as f32 * scale).round() as i32;
            let height = (config.height as f32 * scale).round() as i32;
            let x = if config.position.is_right() { area.right - width } else { area.left };
            let y = if config.position.is_top() { area.top } else { area.bottom - height };

            let both = !config.channel.is_empty() && !config.tiktok.is_empty();
            let canvas = Canvas::new(width, height)?;
            let text_width = (width as f32 - 2.0 * PADDING * scale).max(1.0);
            let painter = TextPainter::new(config.font_size as f32 * scale, text_width, scale, both)?;

            let class = WNDCLASSEXW {
                cbSize: size_of::<WNDCLASSEXW>() as u32,
                lpfnWndProc: Some(window_proc),
                hInstance: instance(),
                lpszClassName: w!("HrzChatOverlay"),
                ..Default::default()
            };
            RegisterClassExW(&class); // falha sem problemas se já registrada
            let hwnd = CreateWindowExW(
                WS_EX_LAYERED | WS_EX_TRANSPARENT | WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE,
                class.lpszClassName,
                w!("HrzChat Overlay"),
                WS_POPUP,
                x, y, width, height,
                None, None, Some(class.hInstance), None,
            )?;

            let (sender, incoming) = channel();
            let target = hwnd.0 as isize;
            let chats = [(Platform::Twitch, &config.channel), (Platform::TikTok, &config.tiktok)]
                .into_iter()
                .filter(|(_, channel)| !channel.is_empty())
                .map(|(platform, channel)| {
                    let sender = sender.clone();
                    ChatClient::start(platform, channel, move |message| {
                        if sender.send(message).is_ok() {
                            let _ = PostMessageW(Some(HWND(target as _)), WM_CHAT, WPARAM(0), LPARAM(0));
                        }
                    })
                })
                .collect();

            Ok(Overlay {
                hwnd,
                scale,
                top: config.position.is_top(),
                right: config.position.is_right(),
                canvas,
                painter,
                messages: Vec::new(),
                incoming,
                _chats: chats,
            })
        }
    }

    fn receive(&mut self) {
        let mut new: Vec<ChatMessage> = self.incoming.try_iter().collect();
        if new.is_empty() {
            return;
        }
        // Em chats muito rápidos, nem desenha o que já sairia da tela.
        for message in new.drain(new.len().saturating_sub(MAX_MESSAGES)..) {
            self.add(message);
        }
        self.refresh();
    }

    fn add(&mut self, message: ChatMessage) {
        if let Ok(image) = self.painter.paint(&message) {
            self.messages.push(Shown { image, since: Instant::now() });
            if self.messages.len() > MAX_MESSAGES {
                self.messages.remove(0);
            }
        }
    }

    /// Mostra as mensagens novas e liga a animação de entrada.
    fn refresh(&mut self) {
        unsafe {
            SetTimer(Some(self.hwnd), FADE_TIMER, USER_TIMER_MINIMUM, None);
            let flags = SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE;
            let _ = SetWindowPos(self.hwnd, Some(HWND_TOPMOST), 0, 0, 0, 0, flags);
        }
        self.draw();
    }

    fn draw(&mut self) {
        let px = |v: f32| (v * self.scale).round() as i32;
        let (padding, gap) = (px(PADDING), px(MESSAGE_GAP));
        let view = self.canvas.height - 2 * padding;

        let total: i32 = self.messages.iter().map(|m| m.image.text_height + gap).sum();
        let mut y = if self.top && total <= view { 0 } else { view - total };
        // Uma mensagem maior que o overlay aparece a partir do começo.
        if let Some(last) = self.messages.last() {
            y = y.max(-(total - last.image.text_height));
        }

        let (width, height) = (self.canvas.width, self.canvas.height);
        let pixels = self.canvas.pixels();
        pixels.fill(0);
        let mut fading = false;
        for Shown { image, since } in &self.messages {
            y += gap;
            let t = since.elapsed().as_secs_f32() / FADE_IN.as_secs_f32();
            fading |= t < 1.0;
            let t = t.min(1.0);
            let eased = t * t * (3.0 - 2.0 * t);
            let x = if self.right { width - padding - image.text_width } else { padding };
            let shift = ((1.0 - eased) * FADE_IN_SHIFT * self.scale).round() as i32;
            image.blend(
                pixels, width, height, padding,
                x - image.margin,
                padding + y + shift - image.margin,
                (eased * 256.0) as u32,
            );
            y += image.text_height;
        }

        unsafe {
            if !fading {
                let _ = KillTimer(Some(self.hwnd), FADE_TIMER);
            }
            let blend = BLENDFUNCTION {
                BlendOp: AC_SRC_OVER as u8,
                SourceConstantAlpha: 255,
                AlphaFormat: AC_SRC_ALPHA as u8,
                ..Default::default()
            };
            let _ = UpdateLayeredWindow(
                self.hwnd, None, None,
                Some(&SIZE { cx: width, cy: height }),
                Some(self.canvas.dc),
                Some(&POINT::default()),
                COLORREF(0),
                Some(&blend),
                ULW_ALPHA,
            );
        }
    }
}

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    match message {
        WM_CHAT => with_overlay(hwnd, Overlay::receive),
        WM_TIMER => with_overlay(hwnd, Overlay::draw),
        _ => return unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
    LRESULT(0)
}

/// Mensagem já desenhada, em BGRA pré-multiplicado.
struct MessageImage {
    pixels: Vec<u32>,
    width: i32,
    height: i32,
    /// Espaço em volta do texto, ocupado pelo contorno e pela sombra.
    margin: i32,
    text_width: i32,
    text_height: i32,
}

impl MessageImage {
    /// Copia a imagem para `(x, y)` do destino, sem desenhar acima de `clip_top`.
    fn blend(&self, target: &mut [u32], width: i32, height: i32, clip_top: i32, x: i32, y: i32, opacity: u32) {
        let (left, right) = (x.max(0), (x + self.width).min(width));
        let (top, bottom) = (y.max(clip_top), (y + self.height).min(height));
        if left >= right || opacity == 0 {
            return;
        }
        let count = (right - left) as usize;
        for row in top..bottom {
            let from = ((row - y) * self.width + left - x) as usize;
            let to = (row * width + left) as usize;
            for (dst, src) in target[to..to + count].iter_mut().zip(&self.pixels[from..from + count]) {
                if *src != 0 {
                    let src = scale_pixel(*src, opacity);
                    *dst = src + scale_pixel(*dst, 256 - (src >> 24) - (src >> 31));
                }
            }
        }
    }
}

/// Multiplica os quatro canais por `amount / 256`.
fn scale_pixel(pixel: u32, amount: u32) -> u32 {
    let rb = (pixel & 0xFF00FF) * amount >> 8 & 0xFF00FF;
    let ag = (pixel >> 8 & 0xFF00FF) * amount & 0xFF00FF00;
    rb | ag
}

struct TextPainter {
    write: IDWriteFactory,
    format: IDWriteTextFormat,
    target: ID2D1DCRenderTarget,
    max_width: f32,
    scale: f32,
    /// Mostra de qual plataforma veio cada mensagem.
    marks: bool,
}

impl TextPainter {
    fn new(font_size: f32, max_width: f32, scale: f32, marks: bool) -> Result<TextPainter> {
        unsafe {
            let write: IDWriteFactory = DWriteCreateFactory(DWRITE_FACTORY_TYPE_SHARED)?;
            let format = write.CreateTextFormat(
                w!("Segoe UI"),
                None,
                DWRITE_FONT_WEIGHT_BOLD,
                DWRITE_FONT_STYLE_NORMAL,
                DWRITE_FONT_STRETCH_NORMAL,
                font_size,
                w!("pt-BR"),
            )?;
            format.SetWordWrapping(DWRITE_WORD_WRAPPING_EMERGENCY_BREAK)?;

            let factory: ID2D1Factory = D2D1CreateFactory(D2D1_FACTORY_TYPE_SINGLE_THREADED, None)?;
            // Por software: não disputa a placa de vídeo com o jogo nem carrega o driver dela.
            let target = factory.CreateDCRenderTarget(&D2D1_RENDER_TARGET_PROPERTIES {
                r#type: D2D1_RENDER_TARGET_TYPE_SOFTWARE,
                pixelFormat: D2D1_PIXEL_FORMAT {
                    format: DXGI_FORMAT_B8G8R8A8_UNORM,
                    alphaMode: D2D1_ALPHA_MODE_PREMULTIPLIED,
                },
                dpiX: 96.0,
                dpiY: 96.0,
                ..Default::default()
            })?;
            target.SetTextAntialiasMode(D2D1_TEXT_ANTIALIAS_MODE_GRAYSCALE);
            Ok(TextPainter { write, format, target, max_width, scale, marks })
        }
    }

    fn paint(&self, message: &ChatMessage) -> Result<MessageImage> {
        let (mark, mark_color) = match message.platform.filter(|_| self.marks) {
            Some(Platform::Twitch) => TWITCH_MARK,
            Some(Platform::TikTok) => TIKTOK_MARK,
            None => ("", 0),
        };
        let space = if mark.is_empty() { "" } else { " " };
        let text: Vec<u16> = format!("{mark}{space}{}: {}", message.user, message.text).encode_utf16().collect();
        let mark_len = (mark.encode_utf16().count() + space.len()) as u32;
        let name_len = message.user.encode_utf16().count() as u32 + 1;
        let mark = DWRITE_TEXT_RANGE { startPosition: 0, length: mark_len };
        let name = DWRITE_TEXT_RANGE { startPosition: mark_len, length: name_len };
        let colon = DWRITE_TEXT_RANGE { startPosition: mark_len + name_len - 1, length: 1 };

        unsafe {
            let layout = self.write.CreateTextLayout(&text, &self.format, self.max_width, f32::MAX)?;
            layout.SetFontWeight(DWRITE_FONT_WEIGHT_BLACK, name)?;
            layout.cast::<IDWriteTextLayout1>()?.SetCharacterSpacing(0.0, NAME_GAP * self.scale, 0.0, colon)?;
            let name_brush = self.brush(message.color.unwrap_or(TEXT_COLOR))?;
            layout.SetDrawingEffect(&name_brush, name)?;
            if mark_len > 0 {
                layout.SetDrawingEffect(&self.brush(mark_color)?, mark)?;
            }

            let mut metrics = DWRITE_TEXT_METRICS::default();
            layout.GetMetrics(&mut metrics)?;
            // Texto em várias linhas ocupa a largura toda, como um bloco HTML.
            let text_width = if metrics.lineCount > 1 { self.max_width } else { metrics.width };
            let (text_width, text_height) = (text_width.ceil() as i32, metrics.height.round() as i32);

            let margin = (GLOW_RADIUS * 1.5 * self.scale).ceil() as i32;
            let mut canvas = Canvas::new(text_width + 2 * margin, text_height + 2 * margin)?;
            let bounds = RECT { left: 0, top: 0, right: canvas.width, bottom: canvas.height };
            self.target.BindDC(canvas.dc, &bounds)?;
            self.target.BeginDraw();
            self.target.Clear(None);
            self.target.DrawTextLayout(
                windows_numerics::Vector2 { x: margin as f32, y: margin as f32 },
                &layout,
                &self.brush(TEXT_COLOR)?,
                D2D1_DRAW_TEXT_OPTIONS_ENABLE_COLOR_FONT,
            );
            self.target.EndDraw(None, None)?;

            let (width, height) = (canvas.width, canvas.height);
            let mut pixels = canvas.pixels().to_vec();
            add_shadow(&mut pixels, width as usize, self.scale);
            Ok(MessageImage { pixels, width, height, margin, text_width, text_height })
        }
    }

    fn brush(&self, rgb: u32) -> Result<ID2D1SolidColorBrush> {
        let channel = |shift: u32| (rgb >> shift & 0xFF) as f32 / 255.0;
        let color = D2D1_COLOR_F { r: channel(16), g: channel(8), b: channel(0), a: 1.0 };
        unsafe { self.target.CreateSolidColorBrush(&color, None) }
    }
}

/// Coloca atrás do texto o contorno preto (quatro cópias deslocadas na diagonal)
/// e a sombra difusa que o mantêm legível sobre qualquer fundo.
fn add_shadow(pixels: &mut [u32], width: usize, scale: f32) {
    let alpha: Vec<f32> = pixels.iter().map(|p| (p >> 24) as f32 / 255.0).collect();

    let sigma = GLOW_RADIUS * scale / 2.0;
    let radius = (sigma * 3.0).ceil() as i32;
    let mut glow_kernel: Vec<f32> =
        (-radius..=radius).map(|i| (-((i * i) as f32) / (2.0 * sigma * sigma)).exp()).collect();
    let sum: f32 = glow_kernel.iter().sum();
    glow_kernel.iter_mut().for_each(|k| *k /= sum);
    let glow = convolve(&convolve(&alpha, width, 1, &glow_kernel), width, width, &glow_kernel);

    // Deslocamento fracionário: divide o peso entre os dois pixels vizinhos.
    let offset = OUTLINE * scale;
    let (whole, part) = (offset.floor() as i32, offset.fract());
    let shift = |sign: i32| -> Vec<f32> {
        (-whole - 1..=whole + 1)
            .map(|i| match i * sign {
                i if i == whole => 1.0 - part,
                i if i == whole + 1 => part,
                _ => 0.0,
            })
            .collect()
    };
    let mut clear: Vec<f32> = glow.iter().map(|g| 1.0 - g * GLOW_OPACITY).collect();
    for sx in [-1, 1] {
        let moved = convolve(&alpha, width, 1, &shift(sx));
        for sy in [-1, 1] {
            for (clear, copy) in clear.iter_mut().zip(convolve(&moved, width, width, &shift(sy))) {
                *clear *= 1.0 - copy;
            }
        }
    }

    // A sombra é preta: atrás do texto, só o alfa muda.
    for ((pixel, text), clear) in pixels.iter_mut().zip(&alpha).zip(&clear) {
        let a = 1.0 - (1.0 - text) * clear;
        *pixel = *pixel & 0xFF_FFFF | ((a * 255.0).round() as u32) << 24;
    }
}

/// Convolução 1D ao longo de `step` (1 = horizontal, `width` = vertical).
fn convolve(source: &[f32], width: usize, step: usize, kernel: &[f32]) -> Vec<f32> {
    let height = source.len() / width;
    let radius = (kernel.len() / 2) as i32;
    let mut out = vec![0.0; source.len()];
    for (index, value) in out.iter_mut().enumerate() {
        let (position, limit) = if step == 1 { (index % width, width) } else { (index / width, height) };
        for (k, weight) in kernel.iter().enumerate() {
            let at = position as i32 + k as i32 - radius;
            if *weight != 0.0 && at >= 0 && at < limit as i32 {
                let neighbor = index as isize + (k as isize - radius as isize) * step as isize;
                *value += weight * source[neighbor as usize];
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mistura_de_pixels() {
        assert_eq!(scale_pixel(0xFF8040FF, 256), 0xFF8040FF);
        assert_eq!(scale_pixel(0xFF8040FF, 0), 0);
        let image = MessageImage { pixels: vec![0xFF112233; 4], width: 2, height: 2, margin: 0, text_width: 2, text_height: 2 };
        let mut target = vec![0xFFFFFFFF; 9];
        image.blend(&mut target, 3, 3, 0, 2, 2, 256); // só um pixel cabe
        assert_eq!(target.iter().filter(|p| **p == 0xFF112233).count(), 1);
        assert_eq!(target[8], 0xFF112233);
        image.blend(&mut target, 3, 3, 0, -5, -5, 256); // totalmente fora
    }

    #[test]
    fn desenha_mensagens_incomuns() {
        let painter = TextPainter::new(16.0, 320.0, 1.0, true).unwrap();
        let paint = |user: &str, text: &str| {
            painter.paint(&ChatMessage { platform: None, user: user.into(), color: None, text: text.into() }).unwrap()
        };
        let line = paint("ana", "oi");
        assert!(line.text_width < 320 && line.pixels.iter().any(|p| *p != 0));
        let long = paint("ana", &"a".repeat(500)); // palavra enorme quebra em linhas
        assert!(long.text_width == 320 && long.text_height > line.text_height * 5);
        paint("", "");
        let marked = ChatMessage { platform: Some(Platform::TikTok), user: "ana".into(), color: None, text: "oi".into() };
        assert!(painter.paint(&marked).unwrap().text_width > line.text_width);
        paint("名前", "🚀👨‍👩‍👧 مرحبا");
    }

    #[test]
    fn contorno_envolve_o_texto() {
        let mut pixels = vec![0u32; 21 * 21];
        pixels[10 * 21 + 10] = 0xFFFFFFFF;
        add_shadow(&mut pixels, 21, 1.0);
        assert_eq!(pixels[10 * 21 + 10], 0xFFFFFFFF);
        let around = [pixels[9 * 21 + 9], pixels[9 * 21 + 11], pixels[11 * 21 + 9], pixels[11 * 21 + 11]];
        assert!(around.iter().all(|p| *p == around[0] && p >> 24 > 60 && p & 0xFFFFFF == 0));
    }
}
