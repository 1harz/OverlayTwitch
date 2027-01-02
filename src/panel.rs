//! Janela de controle: canais, posição, fonte, tamanho e o botão de iniciar/parar.

use std::cell::Cell;

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::*;
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_IMMERSIVE_DARK_MODE};
use windows::Win32::Graphics::Gdi::*;
use windows::Win32::UI::Controls::*;
use windows::Win32::UI::HiDpi::{AdjustWindowRectExForDpi, GetDpiForWindow};
use windows::Win32::UI::Input::KeyboardAndMouse::*;
use windows::Win32::UI::Shell::{DefSubclassProc, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::*;

use crate::config::{parse_size, Config, DEFAULT_HEIGHT, DEFAULT_WIDTH, FONT_SIZES, POSITIONS};
use crate::gdi::{color, draw_text, font, instance, round_rect, wide, Canvas};
use crate::overlay;
use crate::tiktok::normalize_user;

const BACKGROUND: u32 = 0x18181B;
const FIELD: u32 = 0x0E0E10;
const BORDER: u32 = 0x3A3A3D;
const PURPLE: u32 = 0x9146FF;
const PURPLE_HOVER: u32 = 0x772CE8;
const RED: u32 = 0xE02828;
const RED_HOVER: u32 = 0xC02020;
const WHITE: u32 = 0xFFFFFF;
const LABEL: u32 = 0xBFBFBF;
const HINT: u32 = 0x9B9B9B;
const DISABLED: u32 = 0x7A7A7E;

const WIDTH: i32 = 434;
const HEIGHT: i32 = 590;

const CHANNEL: usize = 101;
const POSITION: usize = 102;
const FONT_SIZE: usize = 103;
const OVERLAY_WIDTH: usize = 104;
const OVERLAY_HEIGHT: usize = 105;
const TOGGLE: usize = 106;
const TIKTOK: usize = 107;
const TEXT_FIELDS: [usize; 4] = [CHANNEL, TIKTOK, OVERLAY_WIDTH, OVERLAY_HEIGHT];
const INPUTS: [usize; 6] = [CHANNEL, TIKTOK, POSITION, FONT_SIZE, OVERLAY_WIDTH, OVERLAY_HEIGHT];

#[derive(Clone, Copy, Default)]
struct Fonts {
    title: HFONT,
    label: HFONT,
    input: HFONT,
    button: HFONT,
    hint: HFONT,
    hint_bold: HFONT,
}

impl Fonts {
    fn new(scale: f32) -> Fonts {
        Fonts {
            title: font(24.0 * scale, 700),
            label: font(14.0 * scale, 400),
            input: font(16.0 * scale, 400),
            button: font(16.0 * scale, 700),
            hint: font(12.0 * scale, 400),
            hint_bold: font(12.0 * scale, 700),
        }
    }

    fn delete(self) {
        for font in [self.title, self.label, self.input, self.button, self.hint, self.hint_bold] {
            unsafe {
                let _ = DeleteObject(font.into());
            }
        }
    }
}

#[derive(Default)]
struct Panel {
    fonts: Cell<Fonts>,
    field_brush: Cell<HBRUSH>,
    running: Cell<bool>,
    hover: Cell<bool>,
}

thread_local! {
    static PANEL: Panel = Panel::default();
}

pub fn run() -> Result<()> {
    unsafe {
        let icon = LoadImageW(
            Some(instance()),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXICON),
            GetSystemMetrics(SM_CYICON),
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .or_else(|_| LoadIconW(None, IDI_APPLICATION))?;
        let icon_sm = LoadImageW(
            Some(instance()),
            PCWSTR(1 as *const u16),
            IMAGE_ICON,
            GetSystemMetrics(SM_CXSMICON),
            GetSystemMetrics(SM_CYSMICON),
            LR_DEFAULTCOLOR,
        )
        .map(|h| HICON(h.0))
        .unwrap_or(icon);

        let class = WNDCLASSEXW {
            cbSize: size_of::<WNDCLASSEXW>() as u32,
            style: CS_HREDRAW | CS_VREDRAW,
            lpfnWndProc: Some(window_proc),
            hInstance: instance(),
            hIcon: icon,
            hIconSm: icon_sm,
            hCursor: LoadCursorW(None, IDC_ARROW)?,
            lpszClassName: w!("HrzChatPanel"),
            ..Default::default()
        };
        RegisterClassExW(&class);
        PANEL.with(|p| p.field_brush.set(CreateSolidBrush(color(FIELD))));

        let style = WS_OVERLAPPEDWINDOW | WS_CLIPCHILDREN;
        let hwnd = CreateWindowExW(
            WS_EX_CONTROLPARENT,
            class.lpszClassName,
            w!("HrzChat"),
            style,
            CW_USEDEFAULT, CW_USEDEFAULT, WIDTH, HEIGHT,
            None, None, Some(class.hInstance), None,
        )?;
        let dark = BOOL(1);
        let _ = DwmSetWindowAttribute(hwnd, DWMWA_USE_IMMERSIVE_DARK_MODE, (&raw const dark).cast(), 4);
        create_controls(hwnd, &Config::load())?;
        apply_dpi(hwnd);

        let size = window_size(hwnd);
        SetWindowPos(hwnd, None, 0, 0, size.cx, size.cy, SWP_NOMOVE | SWP_NOZORDER | SWP_NOACTIVATE)?;
        center(hwnd);
        let _ = ShowWindow(hwnd, SW_SHOWNORMAL);
        let _ = SetFocus(Some(control(hwnd, CHANNEL)));

        let mut message = MSG::default();
        while GetMessageW(&mut message, None, 0, 0).as_bool() {
            if !IsDialogMessageW(hwnd, &message).as_bool() {
                let _ = TranslateMessage(&message);
                DispatchMessageW(&message);
            }
        }
    }
    Ok(())
}

fn scale(hwnd: HWND) -> f32 {
    unsafe { GetDpiForWindow(hwnd) as f32 / 96.0 }
}

fn control(hwnd: HWND, id: usize) -> HWND {
    unsafe { GetDlgItem(Some(hwnd), id as i32) }.unwrap_or_default()
}

fn send(hwnd: HWND, message: u32, wparam: usize, lparam: isize) -> isize {
    unsafe { SendMessageW(hwnd, message, Some(WPARAM(wparam)), Some(LPARAM(lparam))).0 }
}

fn text_of(hwnd: HWND) -> String {
    let mut buffer = [0u16; 256];
    let len = unsafe { GetWindowTextW(hwnd, &mut buffer) };
    String::from_utf16_lossy(&buffer[..len as usize])
}

/// Tamanho externo da janela para que todo o conteúdo caiba.
fn window_size(hwnd: HWND) -> SIZE {
    let scale = scale(hwnd);
    let mut rect = RECT {
        left: 0,
        top: 0,
        right: (WIDTH as f32 * scale) as i32,
        bottom: (HEIGHT as f32 * scale) as i32,
    };
    unsafe {
        let _ = AdjustWindowRectExForDpi(&mut rect, WS_OVERLAPPEDWINDOW, false, WINDOW_EX_STYLE(0), GetDpiForWindow(hwnd));
    }
    SIZE { cx: rect.right - rect.left, cy: rect.bottom - rect.top }
}

fn center(hwnd: HWND) {
    unsafe {
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let mut rect = RECT::default();
        if GetMonitorInfoW(MonitorFromWindow(hwnd, MONITOR_DEFAULTTOPRIMARY), &mut info).as_bool()
            && GetWindowRect(hwnd, &mut rect).is_ok()
        {
            let area = info.rcWork;
            let x = (area.left + area.right - (rect.right - rect.left)) / 2;
            let y = (area.top + area.bottom - (rect.bottom - rect.top)) / 2;
            let _ = SetWindowPos(hwnd, None, x, y.max(area.top), 0, 0, SWP_NOSIZE | SWP_NOZORDER | SWP_NOACTIVATE);
        }
    }
}

unsafe fn create_controls(hwnd: HWND, config: &Config) -> Result<()> {
    let create = |class: PCWSTR, text: &str, style: u32, id: usize| {
        let text = wide(text);
        CreateWindowExW(
            WINDOW_EX_STYLE(0),
            class,
            PCWSTR(text.as_ptr()),
            WS_CHILD | WS_VISIBLE | WS_TABSTOP | WINDOW_STYLE(style),
            0, 0, 0, 0,
            Some(hwnd), Some(HMENU(id as _)), Some(instance()), None,
        )
    };
    let edit = (ES_CENTER | ES_AUTOHSCROLL) as u32;
    let number = edit | ES_NUMBER as u32;
    let list = (CBS_DROPDOWNLIST | CBS_OWNERDRAWFIXED | CBS_HASSTRINGS) as u32;

    for (value, id, example) in [(&config.channel, CHANNEL, w!("ex: gaules")), (&config.tiktok, TIKTOK, w!("ex: @usuario"))] {
        let field = create(w!("EDIT"), value, edit, id)?;
        send(field, EM_LIMITTEXT, 100, 0);
        send(field, EM_SETCUEBANNER, 1, example.as_ptr() as isize);
    }

    let selected = POSITIONS.iter().position(|p| p.0 == config.position);
    let position = create(w!("COMBOBOX"), "", list, POSITION)?;
    fill_list(position, POSITIONS.iter().map(|p| p.2), selected);
    let selected = FONT_SIZES.iter().position(|f| f.0 == config.font_size);
    let size = create(w!("COMBOBOX"), "", list, FONT_SIZE)?;
    fill_list(size, FONT_SIZES.iter().map(|f| f.1), selected);

    for (value, id) in [(config.width, OVERLAY_WIDTH), (config.height, OVERLAY_HEIGHT)] {
        let field = create(w!("EDIT"), &value.to_string(), number, id)?;
        send(field, EM_LIMITTEXT, 5, 0);
    }
    let toggle = create(w!("BUTTON"), "Iniciar Overlay", BS_OWNERDRAW as u32, TOGGLE)?;
    let _ = SetWindowSubclass(toggle, Some(button_proc), 0, 0);
    Ok(())
}

fn fill_list<'a>(list: HWND, items: impl Iterator<Item = &'a str>, selected: Option<usize>) {
    for item in items {
        send(list, CB_ADDSTRING, 0, wide(item).as_ptr() as isize);
    }
    send(list, CB_SETCURSEL, selected.unwrap_or(0), 0);
    unsafe {
        // Sem tema: quem desenha a caixa somos nós, em `combo_proc`.
        let _ = SetWindowTheme(list, w!(""), w!(""));
        let _ = SetWindowSubclass(list, Some(combo_proc), 0, 0);
    }
}

/// Recria as fontes na escala atual e reposiciona tudo.
fn apply_dpi(hwnd: HWND) {
    let scale = scale(hwnd);
    let fonts = Fonts::new(scale);
    for id in INPUTS {
        send(control(hwnd, id), WM_SETFONT, fonts.input.0 as usize, 0);
    }
    for id in [POSITION, FONT_SIZE] {
        let list = control(hwnd, id);
        send(list, CB_SETITEMHEIGHT, 0, (30.0 * scale) as isize);
        send(list, CB_SETITEMHEIGHT, usize::MAX, (40.0 * scale) as isize);
    }
    PANEL.with(|p| p.fonts.replace(fonts)).delete();
    layout(hwnd);
}

/// Retângulo externo (com borda) de cada controle, em pixels físicos.
fn bounds(hwnd: HWND, id: usize) -> RECT {
    let scale = scale(hwnd);
    let mut client = RECT::default();
    unsafe {
        let _ = GetClientRect(hwnd, &mut client);
    }
    let full = client.right as f32 / scale;
    let content = full - 40.0;
    let column = content * 0.45;
    let left = 20.0 + content * 0.025;
    let right = full - left - column;
    let (x, y, width) = match id {
        CHANNEL => (left, 113.0, column),
        TIKTOK => (right, 113.0, column),
        POSITION => (left, 212.0, column),
        FONT_SIZE => (right, 212.0, column),
        OVERLAY_WIDTH => (left, 311.0, column),
        OVERLAY_HEIGHT => (right, 311.0, column),
        _ => (full * 0.2, 389.0, full * 0.6),
    };
    let px = |v: f32| (v * scale).round() as i32;
    RECT { left: px(x), top: px(y), right: px(x + width), bottom: px(y + 46.0) }
}

fn layout(hwnd: HWND) {
    let scale = scale(hwnd);
    let px = |v: f32| (v * scale).round() as i32;
    for id in INPUTS.into_iter().chain([TOGGLE]) {
        let r = bounds(hwnd, id);
        let (mut x, mut y, mut width, mut height) = (r.left, r.top, r.right - r.left, r.bottom - r.top);
        if TEXT_FIELDS.contains(&id) {
            // O campo de texto fica dentro da caixa arredondada que desenhamos.
            (x, y) = (x + px(12.0), y + px(12.0));
            (width, height) = (width - px(24.0), height - px(24.0));
        }
        unsafe {
            let _ = MoveWindow(control(hwnd, id), x, y, width, height, true);
        }
    }
    unsafe {
        let _ = InvalidateRect(Some(hwnd), None, false);
    }
}

fn paint(hwnd: HWND, dc: HDC, client: RECT) {
    let scale = scale(hwnd);
    let px = |v: f32| (v * scale).round() as i32;
    let fonts = PANEL.with(|p| p.fonts.get());
    unsafe {
        let brush = CreateSolidBrush(color(BACKGROUND));
        FillRect(dc, &client, brush);
        let _ = DeleteObject(brush.into());
    }

    let line = |y: f32, height: f32| RECT { top: px(y), bottom: px(y + height), ..client };
    let center = DT_CENTER | DT_SINGLELINE | DT_VCENTER;
    draw_text(dc, "HrzChat", fonts.title, PURPLE, line(24.0, 36.0), center);

    let focused = unsafe { GetFocus() };
    for (id, label) in [
        (CHANNEL, "Canal da Twitch"),
        (TIKTOK, "Usuário do TikTok"),
        (POSITION, "Posição"),
        (FONT_SIZE, "Tamanho da Fonte"),
        (OVERLAY_WIDTH, "Largura Overlay (px)"),
        (OVERLAY_HEIGHT, "Altura Overlay (px)"),
    ] {
        let field = bounds(hwnd, id);
        let above = RECT { top: field.top - px(30.0), bottom: field.top - px(8.0), ..field };
        draw_text(dc, label, fonts.label, LABEL, above, center);
        if TEXT_FIELDS.contains(&id) {
            let border = if focused == control(hwnd, id) { PURPLE } else { BORDER };
            round_rect(dc, field, 6.0 * scale, BACKGROUND, FIELD, border, scale.round());
        }
    }

    let margin = px(20.0);
    let hint = |y: f32, height: f32| RECT { left: margin, right: client.right - margin, ..line(y, height) };
    let wrap = DT_CENTER | DT_WORDBREAK;
    draw_text(dc, "Preencha um deles, ou os dois para juntar os chats.", fonts.hint, HINT, hint(162.0, 18.0), wrap);
    draw_text(
        dc, "O chat é invisível e in-clicável para que você possa jogar 100% focado!",
        fonts.hint, HINT, hint(462.0, 36.0), wrap,
    );
    draw_text(dc, "Atenção:", fonts.hint_bold, HINT, hint(502.0, 18.0), wrap);
    draw_text(
        dc, "Deixe o seu jogo no modo \"Tela Cheia em Janela\" (Borderless Window) para que o overlay possa sobrepô-lo.",
        fonts.hint, HINT, hint(520.0, 54.0), wrap,
    );
}

fn read_form(hwnd: HWND) -> Config {
    let choice = |id| send(control(hwnd, id), CB_GETCURSEL, 0, 0).max(0) as usize;
    Config {
        channel: text_of(control(hwnd, CHANNEL)).trim().to_string(),
        tiktok: normalize_user(&text_of(control(hwnd, TIKTOK))),
        position: POSITIONS[choice(POSITION)].0,
        font_size: FONT_SIZES[choice(FONT_SIZE)].0,
        width: parse_size(&text_of(control(hwnd, OVERLAY_WIDTH)), DEFAULT_WIDTH),
        height: parse_size(&text_of(control(hwnd, OVERLAY_HEIGHT)), DEFAULT_HEIGHT),
    }
}

fn alert(hwnd: HWND, text: &str) {
    let text = wide(text);
    unsafe {
        MessageBoxW(Some(hwnd), PCWSTR(text.as_ptr()), w!("HrzChat"), MB_OK | MB_ICONWARNING);
    }
}

fn toggle(hwnd: HWND) {
    let running = PANEL.with(|p| p.running.get());
    if running {
        overlay::stop();
    } else {
        let config = read_form(hwnd);
        if config.channel.is_empty() && config.tiktok.is_empty() {
            alert(hwnd, "Por favor, informe o canal da Twitch ou o usuário do TikTok!");
            let _ = unsafe { SetFocus(Some(control(hwnd, CHANNEL))) };
            return;
        }
        // Não conseguir salvar as preferências não impede o uso.
        let _ = config.save();
        if let Err(error) = overlay::start(&config) {
            alert(hwnd, &format!("Não foi possível abrir o overlay: {error}"));
            return;
        }
    }
    PANEL.with(|p| p.running.set(!running));
    let button = control(hwnd, TOGGLE);
    unsafe {
        let _ = SetWindowTextW(button, if running { w!("Iniciar Overlay") } else { w!("Parar Overlay") });
        for id in INPUTS {
            let _ = EnableWindow(control(hwnd, id), running);
        }
        let _ = InvalidateRect(Some(button), None, false);
    }
}

fn has_state(item: &DRAWITEMSTRUCT, state: ODS_FLAGS) -> bool {
    item.itemState.0 & state.0 != 0
}

fn draw_button(item: &DRAWITEMSTRUCT) {
    let (running, hover, fonts) = PANEL.with(|p| (p.running.get(), p.hover.get(), p.fonts.get()));
    let fill = match (running, hover) {
        (false, false) => PURPLE,
        (false, true) => PURPLE_HOVER,
        (true, false) => RED,
        (true, true) => RED_HOVER,
    };
    let scale = scale(item.hwndItem);
    let border = if has_state(item, ODS_FOCUS) && !has_state(item, ODS_NOFOCUSRECT) { WHITE } else { fill };
    round_rect(item.hDC, item.rcItem, 6.0 * scale, BACKGROUND, fill, border, scale.round());
    let label = text_of(item.hwndItem);
    draw_text(item.hDC, &label, fonts.button, WHITE, item.rcItem, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

fn list_text(list: HWND, index: usize) -> String {
    let mut buffer = [0u16; 128];
    let len = send(list, CB_GETLBTEXT, index, buffer.as_mut_ptr() as isize).max(0) as usize;
    String::from_utf16_lossy(&buffer[..len])
}

fn draw_list_item(item: &DRAWITEMSTRUCT) {
    if has_state(item, ODS_COMBOBOXEDIT) || item.itemID == u32::MAX {
        unsafe {
            let _ = InvalidateRect(Some(item.hwndItem), None, false);
        }
        return;
    }
    let selected = has_state(item, ODS_SELECTED);
    unsafe {
        let brush = CreateSolidBrush(color(if selected { PURPLE } else { FIELD }));
        FillRect(item.hDC, &item.rcItem, brush);
        let _ = DeleteObject(brush.into());
    }
    let text = list_text(item.hwndItem, item.itemID as usize);
    let font = PANEL.with(|p| p.fonts.get()).input;
    draw_text(item.hDC, &text, font, WHITE, item.rcItem, DT_CENTER | DT_VCENTER | DT_SINGLELINE);
}

fn draw_combo(list: HWND, dc: HDC, rect: RECT) {
    unsafe {
        let scale = scale(list);
        let enabled = IsWindowEnabled(list).as_bool();
        let border = if GetFocus() == list { PURPLE } else { BORDER };
        round_rect(dc, rect, 6.0 * scale, BACKGROUND, FIELD, border, scale.round());

        let text = list_text(list, send(list, CB_GETCURSEL, 0, 0).max(0) as usize);
        let font = PANEL.with(|p| p.fonts.get()).input;
        let rgb = if enabled { WHITE } else { DISABLED };
        let arrow = (22.0 * scale) as i32;
        let area = RECT { left: rect.left + (6.0 * scale) as i32, right: rect.right - arrow, ..rect };
        draw_text(dc, &text, font, rgb, area, DT_CENTER | DT_VCENTER | DT_SINGLELINE | DT_END_ELLIPSIS);

        let (x, y) = (rect.right - arrow * 3 / 5, (rect.top + rect.bottom) / 2);
        let size = (4.0 * scale) as i32;
        let pen = CreatePen(PS_SOLID, scale.round() as i32 + 1, color(rgb));
        let previous = SelectObject(dc, pen.into());
        let points = [
            POINT { x: x - size, y: y - size / 2 },
            POINT { x, y: y + size / 2 },
            POINT { x: x + size, y: y - size / 2 },
        ];
        let _ = Polyline(dc, &points);
        SelectObject(dc, previous);
        let _ = DeleteObject(pen.into());
    }
}

/// Executa um WM_PAINT desenhando primeiro em memória, para não piscar.
fn buffered_paint(hwnd: HWND, draw: impl FnOnce(HDC, RECT)) {
    unsafe {
        let mut info = PAINTSTRUCT::default();
        let dc = BeginPaint(hwnd, &mut info);
        let mut client = RECT::default();
        let _ = GetClientRect(hwnd, &mut client);
        if let Ok(canvas) = Canvas::new(client.right, client.bottom) {
            draw(canvas.dc, client);
            let _ = BitBlt(dc, 0, 0, client.right, client.bottom, Some(canvas.dc), 0, 0, SRCCOPY);
        }
        let _ = EndPaint(hwnd, &info);
    }
}

extern "system" fn window_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => buffered_paint(hwnd, |dc, client| paint(hwnd, dc, client)),
            WM_ERASEBKGND => return LRESULT(1),
            WM_SIZE => layout(hwnd),
            WM_GETMINMAXINFO => {
                let size = window_size(hwnd);
                (*(lparam.0 as *mut MINMAXINFO)).ptMinTrackSize = POINT { x: size.cx, y: size.cy };
            }
            WM_DPICHANGED => {
                let r = *(lparam.0 as *const RECT);
                apply_dpi(hwnd);
                let _ = SetWindowPos(hwnd, None, r.left, r.top, r.right - r.left, r.bottom - r.top, SWP_NOZORDER | SWP_NOACTIVATE);
            }
            WM_SETFOCUS => {
                let id = if PANEL.with(|p| p.running.get()) { TOGGLE } else { CHANNEL };
                let _ = SetFocus(Some(control(hwnd, id)));
            }
            WM_LBUTTONDOWN => {
                // Clique na borda da caixa, fora do campo de texto em si.
                let point = POINT { x: lparam.0 as i16 as i32, y: (lparam.0 >> 16) as i16 as i32 };
                for id in TEXT_FIELDS {
                    let field = control(hwnd, id);
                    if PtInRect(&bounds(hwnd, id), point).as_bool() && IsWindowEnabled(field).as_bool() {
                        let _ = SetFocus(Some(field));
                    }
                }
            }
            WM_COMMAND => {
                let (id, code) = (wparam.0 & 0xFFFF, (wparam.0 >> 16) as u32);
                match (id, code) {
                    (TOGGLE, BN_CLICKED) => toggle(hwnd),
                    // Enter com o botão focado.
                    (1, _) if GetFocus() == control(hwnd, TOGGLE) => toggle(hwnd),
                    (CHANNEL | TIKTOK | OVERLAY_WIDTH | OVERLAY_HEIGHT, EN_SETFOCUS | EN_KILLFOCUS) => {
                        let _ = InvalidateRect(Some(hwnd), None, false);
                    }
                    _ => {}
                }
            }
            WM_CTLCOLOREDIT | WM_CTLCOLORSTATIC | WM_CTLCOLORLISTBOX => {
                let dc = HDC(wparam.0 as _);
                let enabled = IsWindowEnabled(HWND(lparam.0 as _)).as_bool();
                SetTextColor(dc, color(if enabled { WHITE } else { DISABLED }));
                SetBkColor(dc, color(FIELD));
                return LRESULT(PANEL.with(|p| p.field_brush.get()).0 as isize);
            }
            WM_DRAWITEM => {
                let item = &*(lparam.0 as *const DRAWITEMSTRUCT);
                if item.CtlID as usize == TOGGLE {
                    draw_button(item);
                } else {
                    draw_list_item(item);
                }
                return LRESULT(1);
            }
            WM_DESTROY => {
                overlay::stop();
                PostQuitMessage(0);
            }
            _ => return DefWindowProcW(hwnd, message, wparam, lparam),
        }
    }
    LRESULT(0)
}

extern "system" fn combo_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        match message {
            WM_PAINT => {
                buffered_paint(hwnd, |dc, client| draw_combo(hwnd, dc, client));
                LRESULT(0)
            }
            WM_ERASEBKGND => LRESULT(1),
            WM_SETFOCUS | WM_KILLFOCUS | WM_ENABLE => {
                let result = DefSubclassProc(hwnd, message, wparam, lparam);
                let _ = InvalidateRect(Some(hwnd), None, false);
                result
            }
            _ => DefSubclassProc(hwnd, message, wparam, lparam),
        }
    }
}

extern "system" fn button_proc(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
    unsafe {
        match message {
            WM_MOUSEMOVE if !PANEL.with(|p| p.hover.replace(true)) => {
                let mut track = TRACKMOUSEEVENT {
                    cbSize: size_of::<TRACKMOUSEEVENT>() as u32,
                    dwFlags: TME_LEAVE,
                    hwndTrack: hwnd,
                    dwHoverTime: 0,
                };
                let _ = TrackMouseEvent(&mut track);
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_MOUSELEAVE => {
                PANEL.with(|p| p.hover.set(false));
                let _ = InvalidateRect(Some(hwnd), None, false);
            }
            WM_ERASEBKGND => return LRESULT(1),
            WM_SETCURSOR => {
                SetCursor(LoadCursorW(None, IDC_HAND).ok());
                return LRESULT(1);
            }
            _ => {}
        }
        DefSubclassProc(hwnd, message, wparam, lparam)
    }
}
