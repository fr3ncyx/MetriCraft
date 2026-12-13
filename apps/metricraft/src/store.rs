//! Credenziali e token, salvati solo su questo PC in `%APPDATA%\MetriCraft\accounts.json`.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct YouTubeAccount {
    pub client_id: String,
    pub client_secret: String,
    pub refresh_token: String,
}

impl YouTubeAccount {
    pub fn connected(&self) -> bool {
        !self.refresh_token.is_empty()
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct InstagramAccount {
    pub token: String,
    /// ID dell'account Instagram professionale (rilevato o inserito a mano).
    pub user_id: String,
    pub username: String,
}

impl InstagramAccount {
    pub fn connected(&self) -> bool {
        !self.token.is_empty() && !self.user_id.is_empty()
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct TikTokAccount {
    pub client_key: String,
    pub client_secret: String,
    pub access_token: String,
    /// Scadenza dell'access token (secondi Unix).
    #[serde(default)]
    pub access_expires: i64,
    pub refresh_token: String,
    pub open_id: String,
    /// Nome mostrato sul profilo TikTok collegato.
    #[serde(default)]
    pub display_name: String,
}

impl TikTokAccount {
    pub fn connected(&self) -> bool {
        !self.refresh_token.is_empty() && !self.open_id.is_empty()
    }
}

#[derive(Default, Clone, Serialize, Deserialize)]
pub struct Accounts {
    #[serde(default)]
    pub instagram: InstagramAccount,
    /// Nome mostrato nelle anteprime (es. @fmhmotorsport).
    #[serde(default)]
    pub handle: String,
    #[serde(default)]
    pub youtube: YouTubeAccount,
    #[serde(default)]
    pub tiktok: TikTokAccount,
}

fn path() -> Option<PathBuf> {
    Some(PathBuf::from(std::env::var_os("APPDATA")?).join("MetriCraft").join("accounts.json"))
}

impl Accounts {
    pub fn load() -> Self {
        let Some(p) = path() else { return Self::default() };
        let Ok(bytes) = std::fs::read(p) else { return Self::default() };
        let bytes = bytes.strip_prefix(&[0xef, 0xbb, 0xbf][..]).unwrap_or(&bytes);
        serde_json::from_slice(bytes).unwrap_or_default()
    }

    pub fn save(&self) -> Result<(), String> {
        let p = path().ok_or("cartella dei dati non trovata")?;
        std::fs::create_dir_all(p.parent().unwrap()).map_err(|e| e.to_string())?;
        std::fs::write(p, serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())
    }
}
