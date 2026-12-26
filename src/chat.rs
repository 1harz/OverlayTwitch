//! Leitura anônima do chat da Twitch (IRC sobre WebSocket), numa thread própria.

use std::io::ErrorKind;
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tungstenite::{Error, Message};

const HOST: &str = "irc-ws.chat.twitch.tv";
const NET_TIMEOUT: Duration = Duration::from_secs(10);
/// Tempo em silêncio até perguntarmos ao servidor se ele ainda está lá.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);
const RETRY_MIN: Duration = Duration::from_secs(1);
const RETRY_MAX: Duration = Duration::from_secs(30);

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    pub user: String,
    /// Cor do nome em 0xRRGGBB; `None` se o usuário não escolheu uma.
    pub color: Option<u32>,
    pub text: String,
}

#[derive(Default)]
struct Shared {
    stopped: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl Shared {
    fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn set_socket(&self, socket: Option<TcpStream>) {
        *self.socket.lock().unwrap() = socket;
    }
}

/// Conexão com o chat. Ao ser descartada, encerra a thread e a conexão.
pub struct ChatClient {
    shared: Arc<Shared>,
    thread: Thread,
}

impl ChatClient {
    /// `on_message` é chamada na thread do chat.
    pub fn start(channel: &str, on_message: impl Fn(ChatMessage) + Send + 'static) -> ChatClient {
        let channel = normalize_channel(channel);
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let handle = thread::spawn(move || {
            let mut retry = RETRY_MIN;
            while !worker.stopped() {
                let mut joined = false;
                let _ = read_chat(&worker, &channel, &on_message, &mut joined);
                worker.set_socket(None);
                if joined {
                    retry = RETRY_MIN;
                }
                if !worker.stopped() {
                    thread::park_timeout(retry);
                    retry = retry.mul_f32(1.5).min(RETRY_MAX);
                }
            }
        });
        ChatClient { shared, thread: handle.thread().clone() }
    }
}

impl Drop for ChatClient {
    fn drop(&mut self) {
        self.shared.stopped.store(true, Ordering::SeqCst);
        // Fechar o socket acorda a thread se ela estiver esperando mensagens.
        if let Some(socket) = self.shared.socket.lock().unwrap().take() {
            let _ = socket.shutdown(Shutdown::Both);
        }
        self.thread.unpark();
    }
}

/// Conecta e lê mensagens até a conexão cair (ou ser encerrada).
fn read_chat(
    shared: &Shared,
    channel: &str,
    on_message: &impl Fn(ChatMessage),
    joined: &mut bool,
) -> Result<(), Box<dyn std::error::Error>> {
    let tcp = connect_tcp()?;
    tcp.set_nodelay(true)?;
    tcp.set_read_timeout(Some(NET_TIMEOUT))?;
    tcp.set_write_timeout(Some(NET_TIMEOUT))?;
    let control = tcp.try_clone()?;
    shared.set_socket(Some(tcp.try_clone()?));
    if shared.stopped() {
        return Ok(());
    }

    let (mut ws, _) = tungstenite::client_tls(format!("wss://{HOST}/"), tcp)?;
    let nick = SystemTime::now().duration_since(UNIX_EPOCH)?.subsec_nanos() % 80_000 + 1_000;
    ws.send(Message::text("CAP REQ :twitch.tv/tags"))?;
    ws.send(Message::text(format!("NICK justinfan{nick}")))?;
    ws.send(Message::text(format!("JOIN #{channel}")))?;

    control.set_read_timeout(Some(IDLE_TIMEOUT))?;
    let mut waiting_pong = false;
    while !shared.stopped() {
        let frame = match ws.read() {
            Ok(frame) => frame,
            Err(Error::Io(e))
                if !waiting_pong && matches!(e.kind(), ErrorKind::WouldBlock | ErrorKind::TimedOut) =>
            {
                ws.send(Message::text("PING"))?;
                control.set_read_timeout(Some(NET_TIMEOUT))?;
                waiting_pong = true;
                continue;
            }
            Err(e) => return Err(e.into()),
        };
        if waiting_pong {
            control.set_read_timeout(Some(IDLE_TIMEOUT))?;
            waiting_pong = false;
        }
        let Message::Text(text) = frame else { continue };
        for line in text.as_str().split("\r\n").filter(|l| !l.is_empty()) {
            let irc = IrcLine::parse(line);
            match irc.command {
                "PING" => ws.send(Message::text(format!("PONG :{}", irc.text)))?,
                // A Twitch avisa antes de derrubar o servidor atual.
                "RECONNECT" => return Ok(()),
                "001" => *joined = true,
                "PRIVMSG" => {
                    if let Some(message) = irc.chat_message() {
                        on_message(message);
                    }
                }
                _ => {}
            }
        }
    }
    Ok(())
}

fn connect_tcp() -> std::io::Result<TcpStream> {
    let mut last_error = ErrorKind::NotFound.into();
    for addr in (HOST, 443).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, NET_TIMEOUT) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

fn normalize_channel(channel: &str) -> String {
    channel
        .chars()
        .filter(|c| c.is_ascii_alphanumeric() || *c == '_')
        .collect::<String>()
        .to_ascii_lowercase()
}

/// Linha IRC: `[@tags] [:origem] COMANDO [parâmetros] [:texto]`.
struct IrcLine<'a> {
    tags: &'a str,
    prefix: &'a str,
    command: &'a str,
    text: &'a str,
}

impl<'a> IrcLine<'a> {
    fn parse(line: &'a str) -> Self {
        let mut rest = line;
        let mut take = |marker: char| match rest.strip_prefix(marker) {
            Some(after) => {
                let (part, tail) = after.split_once(' ').unwrap_or((after, ""));
                rest = tail.trim_start();
                part
            }
            None => "",
        };
        let tags = take('@');
        let prefix = take(':');
        let (head, text) = match rest.strip_prefix(':') {
            Some(text) => ("", text),
            None => rest.split_once(" :").unwrap_or((rest, "")),
        };
        let command = head.split(' ').next().unwrap_or("");
        IrcLine { tags, prefix, command, text }
    }

    fn tag(&self, name: &str) -> Option<&'a str> {
        self.tags
            .split(';')
            .filter_map(|t| t.split_once('='))
            .find(|(key, value)| *key == name && !value.is_empty())
            .map(|(_, value)| value)
    }

    fn chat_message(&self) -> Option<ChatMessage> {
        let login = self.prefix.split('!').next().unwrap_or("");
        if login == "jtv" {
            return None;
        }
        // "/me texto" chega como "\x01ACTION texto\x01".
        let text = self
            .text
            .strip_prefix("\u{1}ACTION ")
            .map_or(self.text, |t| t.trim_end_matches('\u{1}'));
        // Como no HTML, espaços repetidos viram um só. U+E0000 é um caractere
        // invisível que alguns clientes de chat usam para repetir mensagens.
        let text = text
            .replace('\u{E0000}', "")
            .split_whitespace()
            .collect::<Vec<_>>()
            .join(" ");
        let user = match self.tag("display-name") {
            Some(name) => name.replace("\\s", " ").trim().to_string(),
            None => login.to_string(),
        };
        let color = self
            .tag("color")
            .and_then(|c| u32::from_str_radix(c.strip_prefix('#')?, 16).ok())
            .map(|c| c & 0xFF_FFFF);
        Some(ChatMessage { user, color, text })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn message(line: &str) -> ChatMessage {
        let irc = IrcLine::parse(line);
        assert_eq!(irc.command, "PRIVMSG");
        irc.chat_message().unwrap()
    }

    #[test]
    fn mensagem_comum() {
        let m = message("@badges=;color=#FF7F50;display-name=João;mod=0 :joao!joao@joao.tmi.twitch.tv PRIVMSG #canal :oi :) tudo  bem?");
        assert_eq!(m, ChatMessage { user: "João".into(), color: Some(0xFF7F50), text: "oi :) tudo bem?".into() });
    }

    #[test]
    fn sem_cor_e_sem_nome_de_exibicao() {
        let m = message("@color=;display-name= :fulano!f@f PRIVMSG #canal :a");
        assert_eq!(m, ChatMessage { user: "fulano".into(), color: None, text: "a".into() });
    }

    #[test]
    fn acao_me() {
        assert_eq!(message(":a!a@a PRIVMSG #canal :\u{1}ACTION dança\u{1}").text, "dança");
    }

    #[test]
    fn ping_e_reconnect() {
        let ping = IrcLine::parse("PING :tmi.twitch.tv");
        assert_eq!((ping.command, ping.text), ("PING", "tmi.twitch.tv"));
        assert_eq!(IrcLine::parse(":tmi.twitch.tv RECONNECT").command, "RECONNECT");
        assert_eq!(IrcLine::parse(":tmi.twitch.tv 001 justinfan1 :Welcome").command, "001");
    }

    #[test]
    fn canal_normalizado() {
        assert_eq!(normalize_channel(" #Gaules\r\n"), "gaules");
    }

    /// Precisa de internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn conecta_na_twitch_e_encerra() {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let handle = thread::spawn(move || {
            let mut joined = false;
            let result = read_chat(&worker, "twitch", &|_| {}, &mut joined).map_err(|e| e.to_string());
            (joined, result)
        });
        thread::sleep(Duration::from_secs(5));
        let client = ChatClient { shared, thread: handle.thread().clone() };
        let started = std::time::Instant::now();
        drop(client);
        let (joined, result) = handle.join().unwrap();
        assert!(joined, "não conectou: {result:?}");
        assert!(started.elapsed() < Duration::from_secs(2), "demorou para encerrar");
    }

    /// Precisa de internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn reconecta_quando_a_conexao_cai() {
        let client = ChatClient::start("twitch", |_| {});
        let local_port = || {
            let socket = client.shared.socket.lock().unwrap();
            socket.as_ref().and_then(|s| s.local_addr().ok()).map(|a| a.port())
        };
        thread::sleep(Duration::from_secs(4));
        let first = local_port().expect("não conectou");
        client.shared.socket.lock().unwrap().as_ref().unwrap().shutdown(Shutdown::Both).unwrap();
        thread::sleep(Duration::from_secs(5));
        let second = local_port().expect("não reconectou");
        assert_ne!(first, second);
    }
}
