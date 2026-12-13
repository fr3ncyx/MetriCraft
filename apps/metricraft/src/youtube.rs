//! Collegamento a YouTube (OAuth «app desktop» con PKCE) e caricamento di uno Short.

use crate::model::{Draft, Privacy, parse_when};
use crate::store::YouTubeAccount;
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const SCOPE: &str = "https://www.googleapis.com/auth/youtube.upload";
const CHUNK: usize = 8 * 1024 * 1024;

pub(crate) fn agent() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(120)).timeout_write(Duration::from_secs(120)).user_agent("MetriCraft").build())
}

pub(crate) fn pct(s: &str) -> String {
    s.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

pub(crate) fn random_bytes(n: usize) -> Vec<u8> {
    use std::hash::{BuildHasher, Hasher, RandomState};
    let mut out = Vec::new();
    while out.len() < n {
        let mut h = RandomState::new().build_hasher();
        h.write_u128(std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_nanos()).unwrap_or(0));
        out.extend(h.finish().to_le_bytes());
    }
    out.truncate(n);
    out
}

/// Messaggio di Google (`error_description`) dentro a una risposta d'errore.
fn api_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let msg = v["error_description"].as_str().or_else(|| v["error"]["message"].as_str()).or_else(|| v["error"].as_str()).unwrap_or("");
            let reason = v["error"]["errors"][0]["reason"].as_str().unwrap_or("");
            let hint = match reason {
                "quotaExceeded" | "dailyLimitExceeded" => " (limite giornaliero di YouTube raggiunto: riprova domani)",
                "uploadLimitExceeded" => " (limite di caricamenti del canale raggiunto)",
                _ => "",
            };
            format!("YouTube ha risposto {code}: {msg}{hint}")
        }
        other => format!("connessione non riuscita: {other}"),
    }
}

pub(crate) fn open_browser(url: &str) {
    // eframe è compilato senza la funzione «links»: il browser predefinito si apre tramite Windows.
    let mut c = std::process::Command::new("rundll32");
    c.args(["url.dll,FileProtocolHandler", url]);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        c.creation_flags(0x08000000);
    }
    let _ = c.spawn();
}

/// Apre il browser per l'accesso a Google e restituisce il refresh token.
pub fn connect(client_id: &str, client_secret: &str) -> Result<String, String> {
    if client_id.trim().is_empty() || client_secret.trim().is_empty() {
        return Err("Inserisci ID client e segreto client".into());
    }
    let listener = TcpListener::bind("127.0.0.1:0").map_err(|e| e.to_string())?;
    let port = listener.local_addr().map_err(|e| e.to_string())?.port();
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let redirect = format!("http://127.0.0.1:{port}");
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(48));
    let challenge = URL_SAFE_NO_PAD.encode(Sha256::digest(verifier.as_bytes()));
    let state = URL_SAFE_NO_PAD.encode(random_bytes(16));
    let url = format!(
        "https://accounts.google.com/o/oauth2/v2/auth?client_id={}&redirect_uri={}&response_type=code&scope={}&access_type=offline&prompt=consent&code_challenge={challenge}&code_challenge_method=S256&state={state}",
        pct(client_id.trim()),
        pct(&redirect),
        pct(SCOPE)
    );
    open_browser(&url);

    let start = Instant::now();
    let (code, got_state) = loop {
        match listener.accept() {
            Ok((mut s, _)) => {
                let _ = s.set_nonblocking(false);
                let _ = s.set_read_timeout(Some(Duration::from_secs(5)));
                let mut buf = [0u8; 4096];
                let n = s.read(&mut buf).unwrap_or(0);
                let req = String::from_utf8_lossy(&buf[..n]).into_owned();
                let line = req.lines().next().unwrap_or("");
                let query = line.split(' ').nth(1).and_then(|p| p.split_once('?')).map(|(_, q)| q.to_string()).unwrap_or_default();
                let get = |k: &str| query.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}="))).map(str::to_string);
                let (title, text) = if get("code").is_some() { ("Fatto", "Account collegato. Puoi chiudere questa scheda e tornare a MetriCraft.") } else { ("Errore", "Collegamento non riuscito. Torna a MetriCraft e riprova.") };
                let body = format!("<!doctype html><meta charset=utf-8><title>MetriCraft</title><body style='font-family:Segoe UI,sans-serif;text-align:center;margin-top:18vh'><h2>{title}</h2><p>{text}</p>");
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                if let Some(err) = get("error") {
                    return Err(if err == "access_denied" { "Accesso negato (controlla di essere tra gli utenti di prova)".into() } else { format!("Google ha risposto: {err}") });
                }
                if let Some(code) = get("code") {
                    break (code, get("state").unwrap_or_default());
                }
            }
            Err(e) if e.kind() == std::io::ErrorKind::WouldBlock => {
                if start.elapsed() > Duration::from_secs(300) {
                    return Err("Tempo scaduto: nessun accesso completato entro 5 minuti".into());
                }
                std::thread::sleep(Duration::from_millis(150));
            }
            Err(e) => return Err(e.to_string()),
        }
    };
    if got_state != state {
        return Err("Risposta non valida (state diverso)".into());
    }
    let v: serde_json::Value = agent()?
        .post("https://oauth2.googleapis.com/token")
        .send_form(&[("code", &code), ("client_id", client_id.trim()), ("client_secret", client_secret.trim()), ("redirect_uri", &redirect), ("grant_type", "authorization_code"), ("code_verifier", &verifier)])
        .map_err(api_error)?
        .into_json()
        .map_err(|e| e.to_string())?;
    v["refresh_token"].as_str().map(str::to_string).ok_or_else(|| "Google non ha restituito il token di accesso prolungato: riprova".into())
}

fn access_token(a: &YouTubeAccount) -> Result<String, String> {
    let v: serde_json::Value = agent()?
        .post("https://oauth2.googleapis.com/token")
        .send_form(&[("client_id", a.client_id.trim()), ("client_secret", a.client_secret.trim()), ("refresh_token", &a.refresh_token), ("grant_type", "refresh_token")])
        .map_err(|e| match e {
            ureq::Error::Status(400, _) | ureq::Error::Status(401, _) => "Accesso a YouTube scaduto: ricollega l'account dalla scheda Account".to_string(),
            other => api_error(other),
        })?
        .into_json()
        .map_err(|e| e.to_string())?;
    v["access_token"].as_str().map(str::to_string).ok_or_else(|| "token non ricevuto".into())
}

fn category_id(name: &str) -> &'static str {
    match name {
        "Sport" => "17",
        "Auto e veicoli" => "2",
        "Intrattenimento" => "24",
        "Musica" => "10",
        "Gaming" => "20",
        "Istruzione" => "27",
        "Comicità" => "23",
        _ => "22",
    }
}

/// «AAAA-MM-GG HH:MM» (ora locale) → data e ora RFC 3339 in UTC.
fn publish_at(when: &str) -> Option<String> {
    use chrono::{Local, NaiveDate, TimeZone, Utc};
    let (y, mo, d, h, mi) = parse_when(when)?;
    let local = Local.from_local_datetime(&NaiveDate::from_ymd_opt(y, mo, d)?.and_hms_opt(h, mi, 0)?).single()?;
    Some(local.with_timezone(&Utc).format("%Y-%m-%dT%H:%M:%SZ").to_string())
}

/// Carica il video come Short; `progress` riceve (byte inviati, byte totali). Restituisce l'indirizzo del video.
pub fn upload(acc: &YouTubeAccount, draft: &Draft, path: &Path, progress: &mut dyn FnMut(u64, u64)) -> Result<String, String> {
    let token = access_token(acc)?;
    let ag = agent()?;
    let mut file = std::fs::File::open(path).map_err(|e| format!("video non leggibile: {e}"))?;
    let total = file.metadata().map_err(|e| e.to_string())?.len();
    let o = &draft.youtube;

    let mut desc = draft.caption.clone();
    if !desc.to_lowercase().contains("#shorts") {
        desc.push_str("\n\n#Shorts");
    }
    let tags: Vec<&str> = o.tags.split(',').map(str::trim).filter(|t| !t.is_empty()).collect();
    let schedule = if draft.when.trim().is_empty() { None } else { Some(publish_at(&draft.when).ok_or("data di programmazione non valida")?) };
    let privacy = match (&schedule, o.privacy) {
        (Some(_), _) => "private", // la programmazione di YouTube richiede «privato» fino all'ora scelta
        (None, Privacy::Public) => "public",
        (None, Privacy::Unlisted) => "unlisted",
        (None, Privacy::Private) => "private",
    };
    let mut status = serde_json::json!({
        "privacyStatus": privacy,
        "selfDeclaredMadeForKids": o.made_for_kids,
        "containsSyntheticMedia": o.ai_generated,
    });
    if let Some(at) = schedule {
        status["publishAt"] = at.into();
    }
    let meta = serde_json::json!({
        "snippet": { "title": o.title.trim(), "description": desc, "tags": tags, "categoryId": category_id(&o.category) },
        "status": status,
    });

    let init = ag
        .post("https://www.googleapis.com/upload/youtube/v3/videos?uploadType=resumable&part=snippet,status")
        .set("Authorization", &format!("Bearer {token}"))
        .set("X-Upload-Content-Length", &total.to_string())
        .set("X-Upload-Content-Type", "video/*")
        .send_json(meta)
        .map_err(api_error)?;
    let location = init.header("Location").ok_or("YouTube non ha indicato dove caricare il video")?.to_string();

    let mut sent = 0u64;
    progress(0, total);
    let mut buf = vec![0u8; CHUNK];
    loop {
        file.seek(SeekFrom::Start(sent)).map_err(|e| e.to_string())?;
        let n = file.read(&mut buf).map_err(|e| e.to_string())?;
        let end = sent + n as u64;
        let range = if n == 0 { format!("bytes */{total}") } else { format!("bytes {sent}-{}/{total}", end - 1) };
        let resp = ag.put(&location).set("Content-Range", &range).set("Content-Type", "video/*").send_bytes(&buf[..n]);
        match resp {
            Ok(r) if r.status() == 200 || r.status() == 201 => {
                progress(total, total);
                let v: serde_json::Value = r.into_json().map_err(|e| e.to_string())?;
                let id = v["id"].as_str().ok_or("YouTube non ha restituito l'ID del video")?;
                return Ok(format!("https://youtube.com/shorts/{id}"));
            }
            // 308: pezzo ricevuto, l'intestazione Range dice fin dove.
            Ok(r) if r.status() == 308 => {
                sent = r.header("Range").and_then(|h| h.rsplit('-').next()).and_then(|n| n.parse::<u64>().ok()).map(|n| n + 1).unwrap_or(end);
                progress(sent.min(total), total);
            }
            Ok(r) => return Err(format!("risposta inattesa da YouTube ({})", r.status())),
            Err(ureq::Error::Status(308, r)) => {
                sent = r.header("Range").and_then(|h| h.rsplit('-').next()).and_then(|n| n.parse::<u64>().ok()).map(|n| n + 1).unwrap_or(end);
                progress(sent.min(total), total);
            }
            Err(e) => return Err(api_error(e)),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percent_encoding() {
        assert_eq!(pct("http://127.0.0.1:80"), "http%3A%2F%2F127.0.0.1%3A80");
    }

    #[test]
    fn categories_and_schedule() {
        assert_eq!(category_id("Sport"), "17");
        assert_eq!(category_id("altro"), "22");
        assert!(publish_at("2026-12-01 23:49").unwrap().ends_with('Z'));
        assert!(publish_at("boh").is_none());
    }

    #[test]
    fn pkce_challenge_is_url_safe() {
        let c = URL_SAFE_NO_PAD.encode(Sha256::digest(b"x"));
        assert_eq!(c.len(), 43);
    }
}
