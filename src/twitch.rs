//! Leitura anônima do chat da Twitch (IRC sobre WebSocket).

use std::io::ErrorKind;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use tungstenite::{Error, Message};

use crate::chat::{ChatMessage, End, Platform, ReadResult, Shared, NET_TIMEOUT};

const HOST: &str = "irc-ws.chat.twitch.tv";
/// Tempo em silêncio até perguntarmos ao servidor se ele ainda está lá.
const IDLE_TIMEOUT: Duration = Duration::from_secs(60);

/// Conecta e lê mensagens até a conexão cair (ou ser encerrada).
pub fn read_chat(
    shared: &Shared,
    channel: &str,
    on_message: &impl Fn(ChatMessage),
    joined: &mut bool,
) -> ReadResult {
    let channel = normalize_channel(channel);
    let tcp = shared.connect(HOST)?;
    let control = tcp.try_clone()?;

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
                "RECONNECT" => return Ok(End::Dropped),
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
    Ok(End::Dropped)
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
        Some(ChatMessage { platform: Some(Platform::Twitch), user, color, text })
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
        assert_eq!(m, ChatMessage { platform: Some(Platform::Twitch), user: "João".into(), color: Some(0xFF7F50), text: "oi :) tudo bem?".into() });
    }

    #[test]
    fn sem_cor_e_sem_nome_de_exibicao() {
        let m = message("@color=;display-name= :fulano!f@f PRIVMSG #canal :a");
        assert_eq!(m, ChatMessage { platform: Some(Platform::Twitch), user: "fulano".into(), color: None, text: "a".into() });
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
}
