//! Leitura anônima do chat de uma live do TikTok.
//!
//! O TikTok não tem uma API oficial de chat; usamos o mesmo caminho da página
//! web: descobrir a sala da live, obter o cookie de visitante e abrir o
//! WebSocket, cujas mensagens são protobuf. O chat só existe durante a live.

use std::io::{ErrorKind, Read, Write};
use std::time::{Duration, Instant};

use serde_json::Value;
use tungstenite::client::IntoClientRequest;
use tungstenite::http::HeaderValue;
use tungstenite::{Error, Message};

use crate::chat::{ChatMessage, End, Platform, ReadResult, Shared, NET_TIMEOUT};

const WEB_HOST: &str = "www.tiktok.com";
const CHAT_HOST: &str = "webcast-ws.tiktok.com";
const USER_AGENT: &str = "Mozilla/5.0 (Windows NT 10.0; Win64; x64; rv:138.0) Gecko/20100101 Firefox/138.0";
const HEARTBEAT: Duration = Duration::from_secs(10);
/// O servidor responde aos sinais de vida; sem nada por esse tempo, a conexão morreu.
const SILENCE_LIMIT: Duration = Duration::from_secs(60);
/// No TikTok ninguém escolhe a cor do nome: usamos o ciano da marca.
const NAME_COLOR: u32 = 0x25F4EE;
const USER_NOT_FOUND: i64 = 19881007;
const LIVE_ON: i64 = 2;

/// Situação já avisada na tela, para não repetir o aviso a cada tentativa.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Status {
    Connected,
    Offline,
    NotFound,
    Unavailable,
}

#[derive(Debug, PartialEq)]
enum Room {
    Live(u64),
    Offline,
    NotFound,
}

/// Conecta e lê mensagens até a live acabar ou a conexão cair.
pub fn read_chat(
    shared: &Shared,
    user: &str,
    on_message: &impl Fn(ChatMessage),
    joined: &mut bool,
    status: &mut Option<Status>,
) -> ReadResult {
    let mut announce = |new: Status, text: String| {
        if status.replace(new) != Some(new) {
            on_message(ChatMessage::system(text));
        }
    };
    let end = read_live(shared, &normalize_user(user), on_message, joined, &mut announce);
    if end.is_err() && !*joined && !shared.stopped() {
        announce(Status::Unavailable, "O TikTok não respondeu. Tentando de novo...".into());
    }
    end
}

fn read_live(
    shared: &Shared,
    user: &str,
    on_message: &impl Fn(ChatMessage),
    joined: &mut bool,
    announce: &mut impl FnMut(Status, String),
) -> ReadResult {
    let path = format!(
        "/api-live/user/room?aid=1988&app_name=tiktok_web&device_platform=web_pc&app_language=pt\
         &browser_language=pt-BR&region=BR&user_is_login=false&uniqueId={user}&sourceType=54&staleTime=600000"
    );
    let room = match parse_room(&http_get(shared, &path, true)?.1)? {
        Room::Live(room) => room,
        Room::Offline => {
            announce(Status::Offline, format!("Aguardando a live de @{user} começar no TikTok..."));
            return Ok(End::Offline);
        }
        Room::NotFound => {
            announce(Status::NotFound, format!("O usuário @{user} não foi encontrado no TikTok."));
            return Ok(End::Offline);
        }
    };
    let (headers, _) = http_get(shared, "/live", false)?;
    let cookie = visitor_cookie(&headers).ok_or("sem cookie de visitante")?;

    let tcp = shared.connect(CHAT_HOST)?;
    let control = tcp.try_clone()?;
    let mut request = chat_url(room).into_client_request()?;
    let headers = request.headers_mut();
    headers.insert("User-Agent", HeaderValue::from_static(USER_AGENT));
    headers.insert("Origin", HeaderValue::from_static("https://www.tiktok.com"));
    headers.insert("Cookie", HeaderValue::from_str(&format!("ttwid={cookie}"))?);
    let (mut ws, _) = tungstenite::client_tls(request, tcp)?;
    ws.send(Message::binary(heartbeat(room)))?;
    ws.send(Message::binary(enter_room(room)))?;

    let mut last_beat = Instant::now();
    let mut last_data = Instant::now();
    while !shared.stopped() {
        let wait = HEARTBEAT.saturating_sub(last_beat.elapsed());
        if wait.is_zero() {
            ws.send(Message::binary(heartbeat(room)))?;
            last_beat = Instant::now();
            continue;
        }
        // Acorda a tempo do próximo sinal de vida.
        control.set_read_timeout(Some(wait.max(Duration::from_millis(1))))?;
        let frame = match ws.read() {
            Ok(frame) => frame,
            Err(Error::Io(e)) if matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) => {
                if last_data.elapsed() > SILENCE_LIMIT {
                    return Ok(End::Dropped);
                }
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        last_data = Instant::now();
        let Message::Binary(data) = frame else { continue };
        let Some(push) = PushFrame::parse(&data) else { continue };
        if !*joined {
            *joined = true;
            announce(Status::Connected, format!("Conectado à live de @{user} no TikTok! Boa live! 🚀"));
        }
        if push.kind != b"msg" {
            continue;
        }
        let batch = Batch::parse(push.payload);
        if let Some(ack) = batch.ack {
            ws.send(Message::binary(push_frame(push.log_id, b"ack", ack)))?;
        }
        for event in batch.events {
            match event {
                Event::Chat(message) => on_message(message),
                Event::LiveEnded => return Ok(End::Offline),
            }
        }
    }
    Ok(End::Dropped)
}

/// Aceita `usuario`, `@usuario` ou o link da live.
pub fn normalize_user(text: &str) -> String {
    text.rsplit('@')
        .next()
        .unwrap_or("")
        .trim()
        .chars()
        .take_while(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '.'))
        .collect::<String>()
        .to_ascii_lowercase()
}

/// GET simples; devolve (cabeçalhos, corpo). HTTP/1.0 dispensa tratar `chunked`.
fn http_get(shared: &Shared, path: &str, with_body: bool) -> Result<(String, Vec<u8>), Box<dyn std::error::Error>> {
    let tcp = shared.connect(WEB_HOST)?;
    let mut stream = native_tls::TlsConnector::new()?.connect(WEB_HOST, tcp)?;
    write!(
        stream,
        "GET {path} HTTP/1.0\r\nHost: {WEB_HOST}\r\nUser-Agent: {USER_AGENT}\r\n\
         Referer: https://{WEB_HOST}/\r\nAccept: */*\r\nConnection: close\r\n\r\n"
    )?;
    let started = Instant::now();
    let mut data = Vec::new();
    let mut chunk = [0u8; 8192];
    let mut body_start = None;
    while (body_start.is_none() || with_body) && started.elapsed() < NET_TIMEOUT {
        match stream.read(&mut chunk) {
            // Um corpo cortado no meio é recusado depois, ao ler o JSON.
            Ok(0) | Err(_) => break,
            Ok(n) => data.extend_from_slice(&chunk[..n]),
        }
        if body_start.is_none() {
            body_start = data.windows(4).position(|w| w == b"\r\n\r\n").map(|at| at + 4);
        }
    }
    let body = data.split_off(body_start.ok_or("resposta incompleta")?);
    Ok((String::from_utf8_lossy(&data).into_owned(), body))
}

fn parse_room(body: &[u8]) -> Result<Room, Box<dyn std::error::Error>> {
    let json: Value = serde_json::from_slice(body)?;
    match json["statusCode"].as_i64() {
        Some(0) => {}
        Some(USER_NOT_FOUND) => return Ok(Room::NotFound),
        code => return Err(format!("resposta inesperada do TikTok: {code:?}").into()),
    }
    let data = &json["data"];
    let status = data["liveRoom"]["status"].as_i64().or(data["user"]["status"].as_i64());
    let room = data["user"]["roomId"].as_str().and_then(|id| id.parse().ok()).unwrap_or(0);
    Ok(if room != 0 && status == Some(LIVE_ON) { Room::Live(room) } else { Room::Offline })
}

fn visitor_cookie(headers: &str) -> Option<&str> {
    headers
        .lines()
        .filter_map(|line| line.split_once(':'))
        .filter(|(name, _)| name.eq_ignore_ascii_case("set-cookie"))
        .filter_map(|(_, value)| value.trim().strip_prefix("ttwid=")?.split(';').next())
        .find(|value| !value.is_empty())
}

fn chat_url(room: u64) -> String {
    // `compress` vazio: recebe as mensagens sem gzip.
    format!(
        "wss://{CHAT_HOST}/webcast/im/ws_proxy/ws_reuse_supplement/?version_code=180800&device_platform=web\
         &cookie_enabled=true&screen_width=1920&screen_height=1080&browser_language=pt-BR&browser_platform=Win32\
         &browser_name=Mozilla&browser_version=5.0%20%28Windows%29&browser_online=true&tz_name=America%2FSao_Paulo\
         &app_name=tiktok_web&sup_ws_ds_opt=1&update_version_code=2.0.0&compress=&webcast_language=pt&ws_direct=1\
         &aid=1988&live_id=12&app_language=pt&client_enter=1&room_id={room}&identity=audience\
         &history_comment_count=0&last_rtt=120&heartbeat_duration=10000&resp_content_type=protobuf&did_rule=3"
    )
}

// Protobuf: só o necessário para as poucas mensagens que usamos.

enum Field<'a> {
    Number(u64),
    Bytes(&'a [u8]),
}

/// Percorre os campos `(número, valor)`; para no fim ou no primeiro dado inválido.
struct Fields<'a>(&'a [u8]);

impl<'a> Fields<'a> {
    fn varint(&mut self) -> Option<u64> {
        let mut value = 0;
        for shift in (0..64).step_by(7) {
            let (byte, rest) = self.0.split_first()?;
            self.0 = rest;
            value |= u64::from(byte & 0x7F) << shift;
            if byte & 0x80 == 0 {
                return Some(value);
            }
        }
        None
    }

    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        let (taken, rest) = self.0.split_at_checked(len)?;
        self.0 = rest;
        Some(taken)
    }
}

impl<'a> Iterator for Fields<'a> {
    type Item = (u64, Field<'a>);

    fn next(&mut self) -> Option<Self::Item> {
        let key = self.varint()?;
        let value = match key & 7 {
            0 => Field::Number(self.varint()?),
            1 => Field::Bytes(self.take(8)?),
            2 => {
                let len = self.varint()?;
                Field::Bytes(self.take(usize::try_from(len).ok()?)?)
            }
            5 => Field::Bytes(self.take(4)?),
            _ => return None,
        };
        Some((key >> 3, value))
    }
}

/// Envelope de tudo o que passa pelo WebSocket.
struct PushFrame<'a> {
    log_id: u64,
    kind: &'a [u8],
    payload: &'a [u8],
}

impl<'a> PushFrame<'a> {
    fn parse(data: &'a [u8]) -> Option<Self> {
        let mut frame = PushFrame { log_id: 0, kind: b"", payload: b"" };
        for field in Fields(data) {
            match field {
                (2, Field::Number(id)) => frame.log_id = id,
                (7, Field::Bytes(kind)) => frame.kind = kind,
                (8, Field::Bytes(payload)) => frame.payload = payload,
                _ => {}
            }
        }
        (!frame.kind.is_empty()).then_some(frame)
    }
}

#[derive(Debug, PartialEq)]
enum Event {
    Chat(ChatMessage),
    LiveEnded,
}

struct Batch<'a> {
    events: Vec<Event>,
    /// Conteúdo da confirmação de recebimento, se o servidor pediu uma.
    ack: Option<&'a [u8]>,
}

impl<'a> Batch<'a> {
    fn parse(payload: &'a [u8]) -> Self {
        let (mut events, mut ext, mut needs_ack) = (Vec::new(), &b""[..], false);
        for field in Fields(payload) {
            match field {
                (1, Field::Bytes(message)) => events.extend(parse_event(message)),
                (5, Field::Bytes(value)) => ext = value,
                (9, Field::Number(value)) => needs_ack = value != 0,
                _ => {}
            }
        }
        Batch { events, ack: (needs_ack && !ext.is_empty()).then_some(ext) }
    }
}

fn parse_event(message: &[u8]) -> Option<Event> {
    let (mut kind, mut payload, mut history) = (&b""[..], &b""[..], false);
    for field in Fields(message) {
        match field {
            (1, Field::Bytes(value)) => kind = value,
            (2, Field::Bytes(value)) => payload = value,
            (6, Field::Number(value)) => history = value != 0,
            _ => {}
        }
    }
    match kind {
        // O histórico se repetiria na tela a cada reconexão.
        b"WebcastChatMessage" if !history => parse_chat(payload).map(Event::Chat),
        // 3: live encerrada; 4: encerrada pela moderação.
        b"WebcastControlMessage" => Fields(payload)
            .any(|field| matches!(field, (2, Field::Number(3 | 4))))
            .then_some(Event::LiveEnded),
        _ => None,
    }
}

fn parse_chat(payload: &[u8]) -> Option<ChatMessage> {
    let (mut nickname, mut login, mut text) = (String::new(), String::new(), String::new());
    for field in Fields(payload) {
        match field {
            (2, Field::Bytes(user)) => {
                for field in Fields(user) {
                    match field {
                        (3, Field::Bytes(value)) => nickname = clean(value),
                        (38, Field::Bytes(value)) => login = clean(value),
                        _ => {}
                    }
                }
            }
            (3, Field::Bytes(value)) => text = clean(value),
            _ => {}
        }
    }
    if text.is_empty() {
        return None;
    }
    let user = if nickname.is_empty() { login } else { nickname };
    Some(ChatMessage { platform: Some(Platform::TikTok), user, color: Some(NAME_COLOR), text })
}

/// Como no HTML, espaços e quebras de linha repetidos viram um espaço só.
fn clean(text: &[u8]) -> String {
    String::from_utf8_lossy(text).split_whitespace().collect::<Vec<_>>().join(" ")
}

fn put_varint(out: &mut Vec<u8>, mut value: u64) {
    while value >= 0x80 {
        out.push(value as u8 | 0x80);
        value >>= 7;
    }
    out.push(value as u8);
}

fn put_number(out: &mut Vec<u8>, field: u64, value: u64) {
    put_varint(out, field << 3);
    put_varint(out, value);
}

fn put_bytes(out: &mut Vec<u8>, field: u64, value: &[u8]) {
    put_varint(out, field << 3 | 2);
    put_varint(out, value.len() as u64);
    out.extend_from_slice(value);
}

fn push_frame(log_id: u64, kind: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    if log_id != 0 {
        put_number(&mut out, 2, log_id);
    }
    put_bytes(&mut out, 6, b"pb");
    put_bytes(&mut out, 7, kind);
    put_bytes(&mut out, 8, payload);
    out
}

fn heartbeat(room: u64) -> Vec<u8> {
    let mut payload = Vec::new();
    put_number(&mut payload, 1, room);
    push_frame(0, b"hb", &payload)
}

fn enter_room(room: u64) -> Vec<u8> {
    let mut payload = Vec::new();
    put_number(&mut payload, 1, room);
    put_number(&mut payload, 4, 12);
    put_bytes(&mut payload, 5, b"audience");
    put_bytes(&mut payload, 9, b"0");
    push_frame(0, b"im_enter_room", &payload)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn event(kind: &str, payload: &[u8], history: bool) -> Vec<u8> {
        let mut out = Vec::new();
        put_bytes(&mut out, 1, kind.as_bytes());
        put_bytes(&mut out, 2, payload);
        put_number(&mut out, 6, history.into());
        out
    }

    fn chat(nickname: &str, login: &str, text: &str) -> Vec<u8> {
        let (mut user, mut out) = (Vec::new(), Vec::new());
        put_number(&mut user, 1, u64::MAX);
        put_bytes(&mut user, 3, nickname.as_bytes());
        put_bytes(&mut user, 38, login.as_bytes());
        put_bytes(&mut out, 2, &user);
        put_bytes(&mut out, 3, text.as_bytes());
        out
    }

    #[test]
    fn usuario_normalizado() {
        for text in ["fulano.x_1", " @Fulano.x_1 ", "https://www.tiktok.com/@fulano.x_1/live?lang=pt"] {
            assert_eq!(normalize_user(text), "fulano.x_1");
        }
        assert_eq!(normalize_user(" @ "), "");
    }

    #[test]
    fn situacao_da_live() {
        let room = |json: &str| parse_room(json.as_bytes()).unwrap();
        assert_eq!(room(r#"{"statusCode":0,"data":{"user":{"roomId":"77","status":2},"liveRoom":{"status":2}}}"#), Room::Live(77));
        assert_eq!(room(r#"{"statusCode":0,"data":{"user":{"roomId":"77","status":4},"liveRoom":{"status":4}}}"#), Room::Offline);
        assert_eq!(room(r#"{"statusCode":0,"data":{"user":{"roomId":""}}}"#), Room::Offline);
        assert_eq!(room(r#"{"statusCode":19881007}"#), Room::NotFound);
        assert!(parse_room(b"").is_err()); // limite de consultas do TikTok
    }

    #[test]
    fn cookie_de_visitante() {
        let headers = "HTTP/1.0 200 OK\r\nset-cookie: outro=1; Path=/\r\nSet-Cookie: ttwid=1%7Cabc; Domain=.tiktok.com\r\n";
        assert_eq!(visitor_cookie(headers), Some("1%7Cabc"));
        assert_eq!(visitor_cookie("HTTP/1.0 200 OK\r\n"), None);
    }

    #[test]
    fn le_mensagens_e_confirmacao() {
        let mut batch = Vec::new();
        put_bytes(&mut batch, 1, &event("WebcastChatMessage", &chat("João", "joao", "oi\n  tudo bem? 🚀"), false));
        put_bytes(&mut batch, 1, &event("WebcastChatMessage", &chat("", "ana", "a"), false));
        put_bytes(&mut batch, 1, &event("WebcastChatMessage", &chat("x", "x", "antiga"), true));
        put_bytes(&mut batch, 1, &event("WebcastLikeMessage", b"", false));
        put_bytes(&mut batch, 5, b"ext");
        put_number(&mut batch, 9, 1);
        let data = push_frame(300, b"msg", &batch);

        let frame = PushFrame::parse(&data).unwrap();
        assert_eq!((frame.log_id, frame.kind), (300, &b"msg"[..]));
        let batch = Batch::parse(frame.payload);
        assert_eq!(batch.ack, Some(&b"ext"[..]));
        let texts: Vec<_> = batch
            .events
            .iter()
            .map(|e| match e {
                Event::Chat(m) => (m.user.as_str(), m.text.as_str()),
                Event::LiveEnded => panic!(),
            })
            .collect();
        assert_eq!(texts, [("João", "oi tudo bem? 🚀"), ("ana", "a")]);
    }

    #[test]
    fn fim_da_live() {
        let control = |action| {
            let mut payload = Vec::new();
            put_number(&mut payload, 2, action);
            parse_event(&event("WebcastControlMessage", &payload, false))
        };
        assert_eq!(control(3), Some(Event::LiveEnded));
        assert_eq!(control(1), None);
    }

    #[test]
    fn dados_invalidos_nao_travam() {
        let data = push_frame(1, b"msg", &chat("a", "b", "c"));
        for end in 0..data.len() {
            if let Some(frame) = PushFrame::parse(&data[..end]) {
                Batch::parse(frame.payload);
            }
        }
        assert!(Fields(&[0xFF; 20]).next().is_none());
    }

    /// Precisa de internet e de alguém ao vivo:
    /// `$env:TIKTOK_USER="usuario"; cargo test tiktok -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn le_uma_live_de_verdade() {
        let Ok(user) = std::env::var("TIKTOK_USER") else { return };
        let (sender, messages) = std::sync::mpsc::channel();
        let client = crate::chat::ChatClient::start(Platform::TikTok, &user, move |m| {
            let _ = sender.send(m);
        });
        let deadline = Instant::now() + Duration::from_secs(45);
        let mut comments = 0;
        while comments < 3 {
            let Ok(m) = messages.recv_timeout(deadline.saturating_duration_since(Instant::now())) else { break };
            println!("{}: {}", m.user, m.text);
            comments += usize::from(m.platform.is_some());
        }
        drop(client);
        assert!(comments > 0, "nenhum comentário em 45 segundos");
    }
}
