//! Configurações do usuário, salvas em `%APPDATA%\HrzChat\config.ini`.

use std::path::PathBuf;
use std::{env, fs, io};

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Position {
    TopLeft,
    TopRight,
    BottomLeft,
    BottomRight,
}

/// Opções do painel, na ordem em que aparecem: (valor, chave salva, texto).
pub const POSITIONS: [(Position, &str, &str); 4] = [
    (Position::TopLeft, "top-left", "Canto Sup. Esquerdo"),
    (Position::TopRight, "top-right", "Canto Sup. Direito"),
    (Position::BottomLeft, "bottom-left", "Canto Inf. Esquerdo"),
    (Position::BottomRight, "bottom-right", "Canto Inf. Direito"),
];

pub const FONT_SIZES: [(u32, &str); 5] = [
    (12, "Pequena (12px)"),
    (14, "Média (14px)"),
    (16, "Padrão (16px)"),
    (18, "Grande (18px)"),
    (22, "Gigante (22px)"),
];

pub const DEFAULT_WIDTH: u32 = 350;
pub const DEFAULT_HEIGHT: u32 = 600;
const MAX_SIZE: u32 = 8000;

impl Position {
    pub fn is_top(self) -> bool {
        matches!(self, Position::TopLeft | Position::TopRight)
    }

    pub fn is_right(self) -> bool {
        matches!(self, Position::TopRight | Position::BottomRight)
    }
}

#[derive(Clone, Debug, PartialEq)]
pub struct Config {
    /// Canal da Twitch; vazio se não for usar.
    pub channel: String,
    /// Usuário do TikTok; vazio se não for usar.
    pub tiktok: String,
    pub position: Position,
    pub font_size: u32,
    pub width: u32,
    pub height: u32,
}

impl Default for Config {
    fn default() -> Self {
        Config {
            channel: String::new(),
            tiktok: String::new(),
            position: Position::BottomLeft,
            font_size: 16,
            width: DEFAULT_WIDTH,
            height: DEFAULT_HEIGHT,
        }
    }
}

/// Lê um tamanho em pixels; vazio, zero ou inválido vira o padrão.
pub fn parse_size(text: &str, default: u32) -> u32 {
    match text.trim().parse::<u32>() {
        Ok(0) | Err(_) => default,
        Ok(n) => n.min(MAX_SIZE),
    }
}

impl Config {
    fn path() -> Option<PathBuf> {
        Some(PathBuf::from(env::var_os("APPDATA")?).join("HrzChat").join("config.ini"))
    }

    fn legacy_path() -> Option<PathBuf> {
        Some(PathBuf::from(env::var_os("APPDATA")?).join("Twitch Chat Overlay").join("config.ini"))
    }

    pub fn load() -> Config {
        Self::path()
            .and_then(|p| fs::read_to_string(p).ok())
            .or_else(|| Self::legacy_path().and_then(|p| fs::read_to_string(p).ok()))
            .map(|text| Self::parse(&text))
            .unwrap_or_default()
    }

    pub fn save(&self) -> io::Result<()> {
        let path = Self::path().ok_or(io::ErrorKind::NotFound)?;
        if let Some(dir) = path.parent() {
            fs::create_dir_all(dir)?;
        }
        fs::write(path, self.serialize())
    }

    fn parse(text: &str) -> Config {
        let mut config = Config::default();
        for (key, value) in text.lines().filter_map(|line| line.split_once('=')) {
            let value = value.trim();
            match key.trim() {
                "channel" => config.channel = value.to_string(),
                "tiktok" => config.tiktok = value.to_string(),
                "position" => {
                    if let Some(p) = POSITIONS.iter().find(|p| p.1 == value) {
                        config.position = p.0;
                    }
                }
                "font_size" => {
                    if let Some(f) = FONT_SIZES.iter().find(|f| f.0.to_string() == value) {
                        config.font_size = f.0;
                    }
                }
                "width" => config.width = parse_size(value, DEFAULT_WIDTH),
                "height" => config.height = parse_size(value, DEFAULT_HEIGHT),
                _ => {}
            }
        }
        config
    }

    fn serialize(&self) -> String {
        let position = POSITIONS.iter().find(|p| p.0 == self.position).map_or("", |p| p.1);
        format!(
            "channel={}\ntiktok={}\nposition={}\nfont_size={}\nwidth={}\nheight={}\n",
            self.channel, self.tiktok, position, self.font_size, self.width, self.height
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn salva_e_le_de_volta() {
        let config = Config {
            channel: "gaules".into(),
            tiktok: "fulano.x".into(),
            position: Position::TopRight,
            font_size: 22,
            width: 400,
            height: 500,
        };
        assert_eq!(Config::parse(&config.serialize()), config);
    }

    #[test]
    fn le_configuracao_de_antes_do_tiktok() {
        let config = Config::parse("channel=gaules\nposition=top-left\n");
        assert_eq!((config.channel.as_str(), config.tiktok.as_str()), ("gaules", ""));
    }

    #[test]
    fn valores_invalidos_viram_padrao() {
        let text = "position=meio\nfont_size=99\nwidth=abc\nheight=0\nlixo";
        assert_eq!(Config::parse(text), Config::default());
    }
}
