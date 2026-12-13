//! Dati di un post e regole di validazione, uguali per tutte le piattaforme.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;

#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug, Serialize, Deserialize)]
pub enum Platform {
    Instagram,
    TikTok,
    YouTube,
}

impl Platform {
    pub const ALL: [Platform; 3] = [Platform::Instagram, Platform::TikTok, Platform::YouTube];

    pub fn name(self) -> &'static str {
        match self {
            Platform::Instagram => "Instagram",
            Platform::TikTok => "TikTok",
            Platform::YouTube => "YouTube",
        }
    }

    /// Tipo di contenuto pubblicato.
    pub fn kind(self) -> &'static str {
        match self {
            Platform::Instagram => "Reel",
            Platform::TikTok => "Video",
            Platform::YouTube => "Short",
        }
    }

    pub fn color(self) -> [u8; 3] {
        match self {
            Platform::Instagram => [0xe1, 0x30, 0x6c],
            Platform::TikTok => [0x25, 0xf4, 0xee],
            Platform::YouTube => [0xff, 0x00, 0x00],
        }
    }

    /// Lunghezza massima della didascalia.
    pub fn caption_max(self) -> usize {
        match self {
            Platform::Instagram => 2200,
            Platform::TikTok => 2000,
            Platform::YouTube => 5000,
        }
    }

    pub fn hashtags_max(self) -> usize {
        match self {
            Platform::Instagram => 30,
            Platform::TikTok => 30,
            Platform::YouTube => 15,
        }
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Deserialize, Debug)]
pub enum Privacy {
    Public,
    Unlisted,
    Private,
}

impl Privacy {
    pub fn label(self) -> &'static str {
        match self {
            Privacy::Public => "Pubblico",
            Privacy::Unlisted => "Non in elenco",
            Privacy::Private => "Privato",
        }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct YouTubeOpts {
    pub title: String,
    pub made_for_kids: bool,
    pub privacy: Privacy,
    pub category: String,
    pub playlist: String,
    pub tags: String,
    pub ai_generated: bool,
}

impl Default for YouTubeOpts {
    fn default() -> Self {
        Self { title: String::new(), made_for_kids: false, privacy: Privacy::Public, category: "Sport".into(), playlist: String::new(), tags: String::new(), ai_generated: false }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct TikTokOpts {
    /// Valore di TikTok (PUBLIC_TO_EVERYONE, SELF_ONLY…); vuoto finché l'utente non sceglie.
    pub privacy: String,
    pub comments: bool,
    pub duet: bool,
    pub stitch: bool,
    pub ai_generated: bool,
    /// «Divulgazione dei contenuti»: se attiva va scelto almeno uno fra i due tipi.
    pub commercial: bool,
    pub your_brand: bool,
    pub branded: bool,
}

// Le regole di TikTok vogliono tutto spento finché l'utente non sceglie.
impl Default for TikTokOpts {
    fn default() -> Self {
        Self { privacy: String::new(), comments: false, duet: false, stitch: false, ai_generated: false, commercial: false, your_brand: false, branded: false }
    }
}

#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct InstagramOpts {
    pub collaborators: String,
    pub audio_name: String,
    pub show_on_feed: bool,
    pub ai_generated: bool,
}

impl Default for InstagramOpts {
    fn default() -> Self {
        Self { collaborators: String::new(), audio_name: String::new(), show_on_feed: true, ai_generated: false }
    }
}

/// Bozza di post, condivisa dalle tre piattaforme.
#[derive(Clone, Serialize, Deserialize, Debug)]
pub struct Draft {
    pub video: Option<PathBuf>,
    pub caption: String,
    pub enabled: [bool; 3],
    pub youtube: YouTubeOpts,
    pub tiktok: TikTokOpts,
    pub instagram: InstagramOpts,
    /// Data e ora di pubblicazione «AAAA-MM-GG HH:MM»; vuoto = subito.
    pub when: String,
}

impl Default for Draft {
    fn default() -> Self {
        Self { video: None, caption: String::new(), enabled: [true; 3], youtube: YouTubeOpts::default(), tiktok: TikTokOpts::default(), instagram: InstagramOpts::default(), when: String::new() }
    }
}

impl Draft {
    pub fn is_on(&self, p: Platform) -> bool {
        self.enabled[p as usize]
    }

    pub fn set_on(&mut self, p: Platform, on: bool) {
        self.enabled[p as usize] = on;
    }

    pub fn hashtags(&self) -> Vec<&str> {
        self.caption.split_whitespace().filter(|w| w.starts_with('#') && w.len() > 1).collect()
    }

    /// Problemi che impediscono la pubblicazione, con la piattaforma a cui si riferiscono.
    pub fn errors(&self) -> Vec<(Platform, String)> {
        let mut e = Vec::new();
        for p in Platform::ALL.into_iter().filter(|p| self.is_on(*p)) {
            match &self.video {
                None => e.push((p, "Aggiungi almeno 1 video.".to_string())),
                Some(v) if !v.is_file() => e.push((p, "Il file video non esiste più.".to_string())),
                _ => {}
            }
            let n = self.caption.chars().count();
            if n > p.caption_max() {
                e.push((p, format!("La didascalia supera i {} caratteri ({n}).", p.caption_max())));
            }
            if self.hashtags().len() > p.hashtags_max() {
                e.push((p, format!("Massimo {} hashtag.", p.hashtags_max())));
            }
        }
        if self.is_on(Platform::YouTube) {
            let t = self.youtube.title.trim();
            if t.is_empty() || t.chars().count() > 100 || t.contains(['<', '>']) {
                e.push((Platform::YouTube, "Il titolo dello short è obbligatorio e deve contenere meno di 100 caratteri. I caratteri < o > non sono consentiti.".into()));
            }
        }
        if self.is_on(Platform::TikTok) {
            let t = &self.tiktok;
            if t.privacy.is_empty() {
                e.push((Platform::TikTok, "TikTok: scegli chi può vedere il post.".into()));
            }
            if t.commercial && !t.your_brand && !t.branded {
                e.push((Platform::TikTok, "TikTok: con i contenuti commerciali scegli «Il tuo brand» o «Contenuto di marca».".into()));
            }
            if t.commercial && t.branded && t.privacy == "SELF_ONLY" {
                e.push((Platform::TikTok, "TikTok: i contenuti di marca non possono essere privati.".into()));
            }
        }
        if !self.when.trim().is_empty() && (parse_when(&self.when).is_none() || is_past(&self.when)) {
            e.push((Platform::YouTube, "L'orario di pubblicazione scelto è già passato.".into()));
        }
        if !Platform::ALL.iter().any(|p| self.is_on(*p)) {
            e.push((Platform::YouTube, "Seleziona almeno una piattaforma.".into()));
        }
        e
    }
}

/// «AAAA-MM-GG HH:MM» → (anno, mese, giorno, ore, minuti).
pub fn parse_when(s: &str) -> Option<(i32, u32, u32, u32, u32)> {
    let (d, t) = s.trim().split_once(' ')?;
    let mut d = d.split('-');
    let mut t = t.split(':');
    let (y, mo, da) = (d.next()?.parse().ok()?, d.next()?.parse().ok()?, d.next()?.parse().ok()?);
    let (h, mi) = (t.next()?.parse().ok()?, t.next()?.parse().ok()?);
    ((1..=12).contains(&mo) && (1..=31).contains(&da) && h < 24 && mi < 60).then_some((y, mo, da, h, mi))
}

/// Data e ora programmate, in ora locale.
pub fn when_local(s: &str) -> Option<chrono::DateTime<chrono::Local>> {
    use chrono::{Local, NaiveDate, TimeZone};
    let (y, mo, d, h, mi) = parse_when(s)?;
    Local.from_local_datetime(&NaiveDate::from_ymd_opt(y, mo, d)?.and_hms_opt(h, mi, 0)?).single()
}

/// True se la data programmata è già passata (o fra meno di 5 minuti).
pub fn is_past(s: &str) -> bool {
    use chrono::{Local, NaiveDate, TimeZone};
    let Some((y, mo, d, h, mi)) = parse_when(s) else { return false };
    let Some(dt) = NaiveDate::from_ymd_opt(y, mo, d).and_then(|n| n.and_hms_opt(h, mi, 0)).and_then(|n| Local.from_local_datetime(&n).single()) else { return true };
    dt <= Local::now() + chrono::Duration::minutes(5)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn youtube_title_rules() {
        let mut d = Draft::default();
        d.enabled = [false, false, true];
        assert!(d.errors().iter().any(|(_, m)| m.contains("titolo")));
        d.youtube.title = "Ciao <b>".into();
        assert!(d.errors().iter().any(|(_, m)| m.contains("titolo")));
        d.youtube.title = "Ciao".into();
        assert!(!d.errors().iter().any(|(_, m)| m.contains("titolo")));
    }

    #[test]
    fn when_parsing() {
        assert_eq!(parse_when("2026-12-01 23:49"), Some((2026, 12, 1, 23, 49)));
        assert!(parse_when("domani").is_none());
        assert!(parse_when("2026-13-01 10:00").is_none());
    }

    #[test]
    fn past_dates_are_rejected() {
        assert!(is_past("2020-01-01 10:00"));
        assert!(!is_past("2999-01-01 10:00"));
    }

    #[test]
    fn hashtags_counted() {
        let mut d = Draft::default();
        d.caption = "Ford GT #v8 #racing e # basta".into();
        assert_eq!(d.hashtags(), vec!["#v8", "#racing"]);
    }
}
