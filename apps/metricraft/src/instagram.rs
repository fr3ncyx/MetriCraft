//! Instagram: verifica del token e pubblicazione di un Reel con caricamento diretto del video.
//! Il caricamento diretto (rupload) funziona con i token di Facebook Login / accesso unificato;
//! i token «Instagram Login» richiedono invece un indirizzo pubblico e non sono supportati.

use crate::model::Draft;
use crate::store::InstagramAccount;
use std::io::Read;
use std::path::Path;
use std::sync::Arc;
use std::time::{Duration, Instant};

const VERSION: &str = "v22.0";

fn agent() -> Result<ureq::Agent, String> {
    let tls = native_tls::TlsConnector::new().map_err(|e| e.to_string())?;
    Ok(ureq::AgentBuilder::new().tls_connector(Arc::new(tls)).timeout_connect(Duration::from_secs(20)).timeout_read(Duration::from_secs(300)).timeout_write(Duration::from_secs(300)).user_agent("MetriCraft").build())
}

fn api_error(e: ureq::Error) -> String {
    match e {
        ureq::Error::Status(code, r) => {
            let body = r.into_string().unwrap_or_default();
            let v: serde_json::Value = serde_json::from_str(&body).unwrap_or_default();
            let msg = v["error"]["error_user_msg"].as_str().or_else(|| v["error"]["message"].as_str()).or_else(|| v["debug_info"]["message"].as_str()).unwrap_or(body.trim());
            format!("Instagram ha risposto {code}: {msg}")
        }
        other => format!("connessione non riuscita: {other}"),
    }
}

fn get_json(url: &str) -> Result<serde_json::Value, String> {
    agent()?.get(url).call().map_err(api_error)?.into_json().map_err(|e| e.to_string())
}

/// Controlla il token e trova l'account Instagram. `manual_id` serve se non si riesce a rilevarlo.
pub fn verify(token: &str, manual_id: &str) -> Result<InstagramAccount, String> {
    let token = token.trim();
    if token.is_empty() {
        return Err("Incolla il token di accesso".into());
    }
    // 1) Token «Instagram Login»: risponde su graph.instagram.com. Non supportato per il caricamento diretto.
    if get_json(&format!("https://graph.instagram.com/{VERSION}/me?fields=user_id,username&access_token={token}")).is_ok_and(|v| v["username"].is_string()) {
        return Err("Questo è un token «Instagram Login»: per i Reel richiede un indirizzo pubblico del video, non ancora supportato da MetriCraft. Serve il token dell'accesso con Facebook Login / unificato.".into());
    }
    // 2) Token di Facebook: cerca l'account Instagram collegato alle Pagine.
    let pages = get_json(&format!("https://graph.facebook.com/{VERSION}/me/accounts?fields=name,instagram_business_account%7Bid,username%7D&limit=50&access_token={token}"));
    match pages {
        Ok(v) => {
            let found = v["data"].as_array().into_iter().flatten().find_map(|p| {
                let ig = &p["instagram_business_account"];
                Some((ig["id"].as_str()?.to_string(), ig["username"].as_str().unwrap_or("").to_string()))
            });
            if let Some((id, username)) = found {
                return Ok(InstagramAccount { token: token.into(), user_id: id, username });
            }
        }
        Err(_) => {}
    }
    let id = manual_id.trim();
    if id.is_empty() {
        return Err("Token riconosciuto ma non trovo l'account Instagram collegato alle Pagine. Inserisci a mano l'ID dell'account Instagram e riprova.".into());
    }
    let v = get_json(&format!("https://graph.facebook.com/{VERSION}/{id}?fields=username&access_token={token}"))?;
    Ok(InstagramAccount { token: token.into(), user_id: id.into(), username: v["username"].as_str().unwrap_or("").into() })
}

struct Counting<R> {
    inner: R,
    sent: u64,
    total: u64,
    cb: Box<dyn FnMut(u64, u64) + Send>,
}

impl<R: Read> Read for Counting<R> {
    fn read(&mut self, buf: &mut [u8]) -> std::io::Result<usize> {
        let n = self.inner.read(buf)?;
        self.sent += n as u64;
        (self.cb)(self.sent, self.total);
        Ok(n)
    }
}

/// Pubblica il Reel; `progress` riceve (inviati, totali) durante il caricamento. Restituisce il link del post.
pub fn publish(acc: &InstagramAccount, draft: &Draft, path: &Path, progress: Box<dyn FnMut(u64, u64) + Send>) -> Result<String, String> {
    let ag = agent()?;
    let token = acc.token.trim();
    let file = std::fs::File::open(path).map_err(|e| format!("video non leggibile: {e}"))?;
    let total = file.metadata().map_err(|e| e.to_string())?.len();

    // 1) Contenitore del Reel con caricamento «resumable».
    let init: serde_json::Value = ag
        .post(&format!("https://graph.facebook.com/{VERSION}/{}/media", acc.user_id))
        .send_form(&[("media_type", "REELS"), ("upload_type", "resumable"), ("caption", &draft.caption), ("share_to_feed", if draft.instagram.show_on_feed { "true" } else { "false" }), ("access_token", token)])
        .map_err(api_error)?
        .into_json()
        .map_err(|e| e.to_string())?;
    let container = init["id"].as_str().ok_or("Instagram non ha creato il contenitore del Reel")?.to_string();
    let uri = init["uri"].as_str().map(str::to_string).unwrap_or_else(|| format!("https://rupload.facebook.com/ig-api-upload/{VERSION}/{container}"));

    // 2) Invio del video.
    let body = Counting { inner: file, sent: 0, total, cb: progress };
    ag.post(&uri).set("Authorization", &format!("OAuth {token}")).set("offset", "0").set("file_size", &total.to_string()).set("Content-Length", &total.to_string()).send(body).map_err(api_error)?;

    // 3) Attesa dell'elaborazione (fino a 10 minuti).
    let start = Instant::now();
    loop {
        let v = get_json(&format!("https://graph.facebook.com/{VERSION}/{container}?fields=status_code,status&access_token={token}"))?;
        match v["status_code"].as_str().unwrap_or("") {
            "FINISHED" => break,
            "ERROR" | "EXPIRED" => return Err(format!("Instagram ha rifiutato il video: {}", v["status"].as_str().unwrap_or("errore di elaborazione"))),
            _ => {}
        }
        if start.elapsed() > Duration::from_secs(600) {
            return Err("Instagram non ha finito di elaborare il video entro 10 minuti".into());
        }
        std::thread::sleep(Duration::from_secs(4));
    }

    // 4) Pubblicazione.
    let done: serde_json::Value = ag
        .post(&format!("https://graph.facebook.com/{VERSION}/{}/media_publish", acc.user_id))
        .send_form(&[("creation_id", &container), ("access_token", token)])
        .map_err(api_error)?
        .into_json()
        .map_err(|e| e.to_string())?;
    let id = done["id"].as_str().ok_or("Instagram non ha restituito l'ID del post")?;
    let link = get_json(&format!("https://graph.facebook.com/{VERSION}/{id}?fields=permalink&access_token={token}")).ok().and_then(|v| v["permalink"].as_str().map(str::to_string));
    Ok(link.unwrap_or_else(|| "Pubblicato su Instagram".into()))
}
