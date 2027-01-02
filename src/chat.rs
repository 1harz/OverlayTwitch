//! Conexão com os chats: uma thread por plataforma, com reconexão automática.

use std::io::{self, ErrorKind};
use std::net::{Shutdown, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, Thread};
use std::time::Duration;

use crate::{tiktok, twitch};

pub const NET_TIMEOUT: Duration = Duration::from_secs(10);
const TWITCH_RETRY_MIN: Duration = Duration::from_secs(1);
/// O TikTok passa a responder vazio a quem consulta muitas vezes seguidas.
const TIKTOK_RETRY_MIN: Duration = Duration::from_secs(5);
const RETRY_MAX: Duration = Duration::from_secs(30);
/// Intervalo entre as consultas enquanto a live não começa.
const OFFLINE_RETRY: Duration = Duration::from_secs(30);
const SYSTEM_COLOR: u32 = 0x9146FF;

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Platform {
    Twitch,
    TikTok,
}

#[derive(Clone, Debug, PartialEq)]
pub struct ChatMessage {
    /// De onde veio; `None` nos avisos do próprio aplicativo.
    pub platform: Option<Platform>,
    pub user: String,
    /// Cor do nome em 0xRRGGBB; `None` se o usuário não escolheu uma.
    pub color: Option<u32>,
    pub text: String,
}

impl ChatMessage {
    pub fn system(text: String) -> ChatMessage {
        ChatMessage { platform: None, user: "Sistema".into(), color: Some(SYSTEM_COLOR), text }
    }
}

/// Por que a leitura de um chat terminou sem erro.
#[derive(Debug, PartialEq)]
pub enum End {
    Dropped,
    /// Não há live no momento (ou o usuário não existe).
    Offline,
}

pub type ReadResult = Result<End, Box<dyn std::error::Error>>;

#[derive(Default)]
pub struct Shared {
    stopped: AtomicBool,
    socket: Mutex<Option<TcpStream>>,
}

impl Shared {
    pub fn stopped(&self) -> bool {
        self.stopped.load(Ordering::SeqCst)
    }

    fn set_socket(&self, socket: Option<TcpStream>) {
        *self.socket.lock().unwrap() = socket;
    }

    /// Conecta na porta 443 de `host`. Encerrar o `ChatClient` derruba a conexão.
    pub fn connect(&self, host: &str) -> io::Result<TcpStream> {
        let tcp = connect_tcp(host)?;
        tcp.set_nodelay(true)?;
        tcp.set_read_timeout(Some(NET_TIMEOUT))?;
        tcp.set_write_timeout(Some(NET_TIMEOUT))?;
        self.set_socket(Some(tcp.try_clone()?));
        if self.stopped() {
            return Err(ErrorKind::ConnectionAborted.into());
        }
        Ok(tcp)
    }
}

fn connect_tcp(host: &str) -> io::Result<TcpStream> {
    let mut last_error = ErrorKind::NotFound.into();
    for addr in (host, 443).to_socket_addrs()? {
        match TcpStream::connect_timeout(&addr, NET_TIMEOUT) {
            Ok(tcp) => return Ok(tcp),
            Err(e) => last_error = e,
        }
    }
    Err(last_error)
}

/// Conexão com um chat. Ao ser descartada, encerra a thread e a conexão.
pub struct ChatClient {
    shared: Arc<Shared>,
    thread: Thread,
}

impl ChatClient {
    /// `on_message` é chamada na thread do chat.
    pub fn start(platform: Platform, channel: &str, on_message: impl Fn(ChatMessage) + Send + 'static) -> ChatClient {
        let channel = channel.to_string();
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let handle = thread::spawn(move || {
            let retry_min = match platform {
                Platform::Twitch => TWITCH_RETRY_MIN,
                Platform::TikTok => TIKTOK_RETRY_MIN,
            };
            let mut retry = retry_min;
            let mut status = None;
            while !worker.stopped() {
                let mut joined = false;
                let end = match platform {
                    Platform::Twitch => twitch::read_chat(&worker, &channel, &on_message, &mut joined),
                    Platform::TikTok => tiktok::read_chat(&worker, &channel, &on_message, &mut joined, &mut status),
                };
                worker.set_socket(None);
                if joined {
                    retry = retry_min;
                }
                if worker.stopped() {
                    break;
                }
                if matches!(end, Ok(End::Offline)) {
                    thread::park_timeout(OFFLINE_RETRY);
                } else {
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

#[cfg(test)]
mod tests {
    use super::*;

    /// Precisa de internet: `cargo test -- --ignored`.
    #[test]
    #[ignore]
    fn conecta_na_twitch_e_encerra() {
        let shared = Arc::new(Shared::default());
        let worker = shared.clone();
        let handle = thread::spawn(move || {
            let mut joined = false;
            let result = twitch::read_chat(&worker, "twitch", &|_| {}, &mut joined).map_err(|e| e.to_string());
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
        let client = ChatClient::start(Platform::Twitch, "twitch", |_| {});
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
