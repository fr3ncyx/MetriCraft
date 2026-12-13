//! TikTok: accesso (Login Kit, PKCE) e pubblicazione diretta (Content Posting API, «Direct Post»).
//!
//! Il browser torna a una pagina di GitHub Pages (indirizzo https registrato nel portale TikTok),
//! che inoltra il codice al programma, in ascolto solo su questo PC.

use crate::model::Draft;
use crate::store::TikTokAccount;
use crate::youtube::{agent, open_browser, pct, random_bytes};
use base64::{Engine, engine::general_purpose::URL_SAFE_NO_PAD};
use sha2::{Digest, Sha256};
use std::io::{Read, Seek, SeekFrom, Write};
use std::net::TcpListener;
use std::path::Path;
use std::time::{Duration, Instant};

/// Da registrare tale e quale fra i «Redirect URI» dell'app su TikTok for Developers.
pub const REDIRECT: &str = "https://fr3ncyx.github.io/MetriCraft/tiktok-callback.html";
/// Porta locale a cui la pagina di ritorno inoltra il codice.
const LOCAL_PORT: u16 = 41879;
const SCOPE: &str = "user.info.basic,video.publish";
const API: &str = "https://open.tiktokapis.com";
const CHUNK: u64 = 10 * 1024 * 1024;

/// Impostazioni del profilo che TikTok impone di rispettare quando si pubblica.
#[derive(Clone, Default, Debug)]
pub struct Creator {
    pub username: String,
    pub nickname: String,
    pub privacy_options: Vec<String>,
    pub comment_disabled: bool,
    pub duet_disabled: bool,
    pub stitch_disabled: bool,
    pub max_duration_sec: u64,
}

pub fn privacy_label(v: &str) -> &'static str {
    match v {
        "PUBLIC_TO_EVERYONE" => "Tutti",
        "MUTUAL_FOLLOW_FRIENDS" => "Amici (follower reciproci)",
        "FOLLOWER_OF_CREATOR" => "Solo i tuoi follower",
        "SELF_ONLY" => "Solo io",
        _ => "Altro",
    }
}

fn explain(code: &str, msg: &str) -> String {
    let hint = match code {
        "unaudited_client_can_only_post_to_private_accounts" => " (l'app non è ancora verificata da TikTok: finché non lo è si può pubblicare solo da un account TikTok impostato come PRIVATO, con «Solo io». Su TikTok: Profilo → Impostazioni e privacy → Privacy → Account privato)",
        "access_token_invalid" | "access_token_expired" | "invalid_grant" => " (ricollega TikTok dalla scheda Account)",
        "scope_not_authorized" => " (manca un permesso: ricollega TikTok dalla scheda Account)",
        "spam_risk_too_many_posts" | "spam_risk_user_banned_from_posting" | "rate_limit_exceeded" => " (limite di pubblicazioni raggiunto: riprova più tardi)",
        "privacy_level_option_mismatch" => " (questa opzione di privacy non è consentita per il tuo profilo)",
        "reached_active_user_cap" => " (l'app ha raggiunto il limite di utenti in prova)",
        _ => "",
    };
    format!("TikTok: {msg} [{code}]{hint}")
}

fn api_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(status, r) => {
            let body = r.into_string().unwrap_or_default();
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            if let Some(code) = v["error"]["code"].as_str() {
                return explain(code, v["error"]["message"].as_str().unwrap_or(""));
            }
            if let Some(code) = v["error"].as_str() {
                return explain(code, v["error_description"].as_str().unwrap_or(""));
            }
            format!("TikTok ha risposto {status}")
        }
        other => format!("connessione non riuscita: {other}"),
    }
}

/// TikTok risponde 200 anche in caso di errore: il verdetto è in `error.code`.
fn data(v: serde_json::Value) -> Result<serde_json::Value, String> {
    let code = v["error"]["code"].as_str().unwrap_or("ok");
    if code == "ok" { Ok(v["data"].clone()) } else { Err(explain(code, v["error"]["message"].as_str().unwrap_or(""))) }
}

/// Riprova (fino a 4 volte) quando TikTok non risponde in tempo (502/503/504, 429) o la rete cade.
fn retrying<T>(what: &str, mut f: impl FnMut() -> Result<T, ureq::Error>) -> Result<T, String> {
    let mut attempt = 0;
    loop {
        attempt += 1;
        match f() {
            Ok(v) => return Ok(v),
            Err(e) => {
                let temporary = matches!(&e, ureq::Error::Status(502 | 503 | 504 | 429, _) | ureq::Error::Transport(_));
                if temporary && attempt < 4 {
                    std::thread::sleep(Duration::from_secs(2 * attempt));
                    continue;
                }
                let msg = api_error(e);
                return Err(if temporary { format!("{msg} durante «{what}» (i server di TikTok non rispondono: riprova fra qualche minuto)") } else { format!("{msg} durante «{what}»") });
            }
        }
    }
}

fn step_name(path: &str) -> &'static str {
    match path {
        p if p.contains("creator_info") => "lettura del profilo",
        p if p.contains("init") => "avvio della pubblicazione",
        p if p.contains("status") => "controllo dello stato",
        _ => "richiesta a TikTok",
    }
}

fn call(ag: &ureq::Agent, token: &str, path: &str, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let v = retrying(step_name(path), || ag.post(&format!("{API}{path}")).set("Authorization", &format!("Bearer {token}")).send_json(body.clone()))?.into_json().map_err(|e| e.to_string())?;
    data(v)
}

/// TikTok vuole la sfida PKCE in esadecimale (non in base64 come Google).
fn challenge(verifier: &str) -> String {
    Sha256::digest(verifier.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn unpct(s: &str) -> String {
    let b = s.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        if b[i] == b'%' && i + 2 < b.len() && let Some(v) = std::str::from_utf8(&b[i + 1..i + 3]).ok().and_then(|h| u8::from_str_radix(h, 16).ok()) {
            out.push(v);
            i += 3;
        } else {
            out.push(if b[i] == b'+' { b' ' } else { b[i] });
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn now() -> i64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs() as i64).unwrap_or(0)
}

fn apply_tokens(acc: &mut TikTokAccount, v: &serde_json::Value) -> Result<(), String> {
    let access = v["access_token"].as_str().ok_or_else(|| explain(v["error"].as_str().unwrap_or("token"), v["error_description"].as_str().unwrap_or("TikTok non ha restituito il token")))?;
    acc.access_token = access.to_string();
    acc.access_expires = now() + v["expires_in"].as_i64().unwrap_or(86_000);
    if let Some(r) = v["refresh_token"].as_str() {
        acc.refresh_token = r.to_string();
    }
    if let Some(o) = v["open_id"].as_str() {
        acc.open_id = o.to_string();
    }
    Ok(())
}

/// Apre il browser per l'accesso a TikTok e restituisce l'account collegato (con i token).
pub fn connect(client_key: &str, client_secret: &str) -> Result<TikTokAccount, String> {
    if client_key.trim().is_empty() || client_secret.trim().is_empty() {
        return Err("Inserisci la chiave client e il segreto client".into());
    }
    let listener = TcpListener::bind(("127.0.0.1", LOCAL_PORT)).map_err(|e| format!("la porta {LOCAL_PORT} di questo PC è occupata ({e}): chiudi l'altra finestra di collegamento e riprova"))?;
    listener.set_nonblocking(true).map_err(|e| e.to_string())?;
    let verifier = URL_SAFE_NO_PAD.encode(random_bytes(48));
    let state = URL_SAFE_NO_PAD.encode(random_bytes(16));
    let url = format!(
        "https://www.tiktok.com/v2/auth/authorize/?client_key={}&scope={}&response_type=code&redirect_uri={}&state={state}&code_challenge={}&code_challenge_method=S256&disable_auto_auth=1",
        pct(client_key.trim()),
        pct(SCOPE),
        pct(REDIRECT),
        challenge(&verifier)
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
                let get = |k: &str| query.split('&').find_map(|kv| kv.strip_prefix(&format!("{k}="))).map(unpct);
                let ok = get("code").is_some();
                let (title, text) = if ok { ("Fatto", "Account collegato. Puoi chiudere questa scheda e tornare a MetriCraft.") } else { ("Errore", "Collegamento non riuscito. Torna a MetriCraft e riprova.") };
                let body = format!("<!doctype html><meta charset=utf-8><title>MetriCraft</title><body style='font-family:Segoe UI,sans-serif;text-align:center;margin-top:18vh'><h2>{title}</h2><p>{text}</p>");
                let _ = write!(s, "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}", body.len());
                if let Some(err) = get("error") {
                    return Err(if err == "access_denied" { "Accesso negato (controlla di essere tra gli utenti di prova dell'app)".into() } else { format!("TikTok ha risposto: {err} {}", get("error_description").unwrap_or_default()) });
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
    let ag = agent()?;
    let v: serde_json::Value = ag
        .post(&format!("{API}/v2/oauth/token/"))
        .send_form(&[("client_key", client_key.trim()), ("client_secret", client_secret.trim()), ("code", &code), ("grant_type", "authorization_code"), ("redirect_uri", REDIRECT), ("code_verifier", &verifier)])
        .map_err(api_error)?
        .into_json()
        .map_err(|e| e.to_string())?;
    let mut acc = TikTokAccount { client_key: client_key.trim().into(), client_secret: client_secret.trim().into(), ..Default::default() };
    apply_tokens(&mut acc, &v)?;
    if acc.refresh_token.is_empty() || acc.open_id.is_empty() {
        return Err("TikTok non ha restituito tutti i dati dell'account: riprova".into());
    }
    acc.display_name = user_name(&ag, &acc.access_token).unwrap_or_default();
    Ok(acc)
}

fn user_name(ag: &ureq::Agent, token: &str) -> Result<String, String> {
    let v: serde_json::Value = ag.get(&format!("{API}/v2/user/info/?fields=open_id,display_name,avatar_url")).set("Authorization", &format!("Bearer {token}")).call().map_err(api_error)?.into_json().map_err(|e| e.to_string())?;
    let d = data(v)?;
    Ok(d["user"]["display_name"].as_str().unwrap_or("").to_string())
}

/// Access token valido: se è scaduto lo rinnova (e restituisce l'account aggiornato da salvare).
pub fn fresh(acc: &TikTokAccount) -> Result<TikTokAccount, String> {
    let mut acc = acc.clone();
    if !acc.access_token.is_empty() && acc.access_expires > now() + 120 {
        return Ok(acc);
    }
    let v: serde_json::Value = agent()?
        .post(&format!("{API}/v2/oauth/token/"))
        .send_form(&[("client_key", acc.client_key.trim()), ("client_secret", acc.client_secret.trim()), ("grant_type", "refresh_token"), ("refresh_token", &acc.refresh_token)])
        .map_err(api_error)?
        .into_json()
        .map_err(|e| e.to_string())?;
    apply_tokens(&mut acc, &v)?;
    Ok(acc)
}

/// Nome del profilo e opzioni consentite: vanno mostrati all'utente prima di pubblicare.
pub fn creator(acc: &TikTokAccount) -> Result<(Creator, TikTokAccount), String> {
    let acc = fresh(acc)?;
    let d = call(&agent()?, &acc.access_token, "/v2/post/publish/creator_info/query/", serde_json::json!({}))?;
    let list = |k: &str| d[k].as_array().map(|a| a.iter().filter_map(|x| x.as_str().map(str::to_string)).collect()).unwrap_or_default();
    Ok((
        Creator {
            username: d["creator_username"].as_str().unwrap_or("").into(),
            nickname: d["creator_nickname"].as_str().unwrap_or("").into(),
            privacy_options: list("privacy_level_options"),
            comment_disabled: d["comment_disabled"].as_bool().unwrap_or(false),
            duet_disabled: d["duet_disabled"].as_bool().unwrap_or(false),
            stitch_disabled: d["stitch_disabled"].as_bool().unwrap_or(false),
            max_duration_sec: d["max_video_post_duration_sec"].as_u64().unwrap_or(0),
        },
        acc,
    ))
}

/// (dimensione dei pezzi, numero di pezzi): minimo 5 MB, l'ultimo pezzo assorbe il resto.
fn chunk_plan(total: u64) -> (u64, u64) {
    if total <= CHUNK { (total, 1) } else { (CHUNK, total / CHUNK) }
}

/// Pubblica il video; `progress` riceve una frazione da 0 a 1. Restituisce un messaggio finale
/// e l'account con i token eventualmente rinnovati.
pub fn publish(acc: &TikTokAccount, draft: &Draft, path: &Path, progress: &mut dyn FnMut(f32)) -> Result<(String, TikTokAccount), String> {
    let (creator, acc) = creator(acc)?;
    let ag = agent()?;
    let o = &draft.tiktok;
    if !creator.privacy_options.iter().any(|p| *p == o.privacy) {
        return Err("TikTok non consente questa impostazione di privacy per il tuo profilo: scegline un'altra".into());
    }
    let mut file = std::fs::File::open(path).map_err(|e| format!("video non leggibile: {e}"))?;
    let total = file.metadata().map_err(|e| e.to_string())?.len();
    if total == 0 {
        return Err("il file video è vuoto".into());
    }
    let (chunk, count) = chunk_plan(total);
    let mime = if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("mov")) { "video/quicktime" } else if path.extension().is_some_and(|e| e.eq_ignore_ascii_case("webm")) { "video/webm" } else { "video/mp4" };

    let init = call(
        &ag,
        &acc.access_token,
        "/v2/post/publish/video/init/",
        serde_json::json!({
            "post_info": {
                "title": draft.caption.trim(),
                "privacy_level": o.privacy,
                "disable_comment": !o.comments || creator.comment_disabled,
                "disable_duet": !o.duet || creator.duet_disabled,
                "disable_stitch": !o.stitch || creator.stitch_disabled,
                "is_aigc": o.ai_generated,
                "brand_content_toggle": o.commercial && o.branded,
                "brand_organic_toggle": o.commercial && o.your_brand,
            },
            "source_info": { "source": "FILE_UPLOAD", "video_size": total, "chunk_size": chunk, "total_chunk_count": count },
        }),
    )?;
    let publish_id = init["publish_id"].as_str().ok_or("TikTok non ha restituito l'ID della pubblicazione")?.to_string();
    let upload_url = init["upload_url"].as_str().ok_or("TikTok non ha indicato dove caricare il video")?.to_string();

    progress(0.0);
    let mut start = 0u64;
    for i in 0..count {
        let len = if i + 1 == count { total - start } else { chunk };
        let mut buf = vec![0u8; len as usize];
        file.seek(SeekFrom::Start(start)).map_err(|e| e.to_string())?;
        file.read_exact(&mut buf).map_err(|e| e.to_string())?;
        let range = format!("bytes {start}-{}/{total}", start + len - 1);
        retrying("caricamento del video", || ag.put(&upload_url).set("Content-Type", mime).set("Content-Range", &range).send_bytes(&buf))?;
        start += len;
        progress(0.9 * start as f32 / total as f32);
    }

    // TikTok elabora il video dopo il caricamento: si controlla lo stato fino alla fine.
    let begun = Instant::now();
    loop {
        let d = call(&ag, &acc.access_token, "/v2/post/publish/status/fetch/", serde_json::json!({ "publish_id": publish_id }))?;
        match d["status"].as_str().unwrap_or("") {
            "PUBLISH_COMPLETE" => {
                progress(1.0);
                let id = d["publicaly_available_post_id"].as_array().and_then(|a| a.first()).and_then(|x| x.as_u64().map(|n| n.to_string()).or_else(|| x.as_str().map(str::to_string)));
                let msg = match id {
                    Some(id) if !creator.username.is_empty() => format!("https://www.tiktok.com/@{}/video/{id}", creator.username),
                    _ => format!("Inviato a TikTok ({})", privacy_label(&o.privacy).to_lowercase()),
                };
                return Ok((msg, acc));
            }
            "FAILED" => return Err(format!("TikTok non ha pubblicato il video: {}", d["fail_reason"].as_str().unwrap_or("motivo non indicato"))),
            _ => {}
        }
        if begun.elapsed() > Duration::from_secs(600) {
            return Err("TikTok sta ancora elaborando il video: controlla fra qualche minuto nell'app TikTok".into());
        }
        progress((0.9 + begun.elapsed().as_secs_f32() / 6000.0).min(0.99));
        std::thread::sleep(Duration::from_secs(3));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn challenge_is_hex_sha256() {
        // SHA-256 di «abc»
        assert_eq!(challenge("abc"), "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad");
    }

    #[test]
    fn percent_decoding() {
        assert_eq!(unpct("a%2Ab%21%2A"), "a*b!*");
        assert_eq!(unpct("x%"), "x%");
    }

    #[test]
    fn chunking() {
        assert_eq!(chunk_plan(3_000_000), (3_000_000, 1));
        assert_eq!(chunk_plan(25 * 1024 * 1024), (CHUNK, 2));
        let (c, n) = chunk_plan(29 * 1024 * 1024);
        assert!(c >= 5 * 1024 * 1024 && n == 2);
    }

    #[test]
    fn errors_are_explained() {
        let m = explain("unaudited_client_can_only_post_to_private_accounts", "x");
        assert!(m.contains("PRIVATO"));
        assert_eq!(data(serde_json::json!({"data": {"a": 1}, "error": {"code": "ok"}})).unwrap()["a"], 1);
        assert!(data(serde_json::json!({"error": {"code": "access_token_invalid", "message": "bad"}})).is_err());
    }
}
