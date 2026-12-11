//! HMAC-signed session cookies; the key is per process, so a restart signs everyone out.

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::http::{HeaderMap, HeaderValue, header};
use base64::Engine;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use hmac::{Hmac, KeyInit, Mac};
use sha2::{Digest, Sha256};

pub const SESSION_COOKIE: &str = "tiamat_ui";
pub const SESSION_TTL: Duration = Duration::from_secs(12 * 3600);
pub const CSRF_HEADER: &str = "x-tiamat-csrf";
pub const MAX_FAILURES: u32 = 5;
pub const FAILURE_WINDOW: Duration = Duration::from_secs(60);

pub struct Auth {
    password: [u8; 32],
    key: [u8; 32],
    fails: Mutex<HashMap<String, (u32, Instant)>>,
}

fn now_unix() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .unwrap_or_default()
        .as_secs() as i64
}

/// Constant-time comparison.
fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn secure(h: &HeaderMap) -> bool {
    h.get("x-forwarded-proto").is_some_and(|v| v == "https")
}

fn cookie(h: &HeaderMap, name: &str) -> Option<String> {
    h.get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|l| l.split(';'))
        .find_map(|p| {
            let (k, v) = p.trim().split_once('=')?;
            (k == name).then(|| v.trim_matches('"').to_owned())
        })
}

impl Auth {
    pub fn new(password: &str) -> Auth {
        let mut key = [0u8; 32];
        getrandom::fill(&mut key).expect("system random source");
        Auth {
            password: Sha256::digest(password.as_bytes()).into(),
            key,
            fails: Mutex::new(HashMap::new()),
        }
    }

    pub fn check_password(&self, p: &str) -> bool {
        ct_eq(&Sha256::digest(p.as_bytes()), &self.password)
    }

    fn sign(&self, payload: &str) -> String {
        let mut m = <Hmac<Sha256> as KeyInit>::new_from_slice(&self.key).expect("any key length");
        m.update(payload.as_bytes());
        B64.encode(m.finalize().into_bytes())
    }

    fn set_cookie(value: &str, max_age: i64, h: &HeaderMap) -> HeaderValue {
        let mut c = format!("{SESSION_COOKIE}={value}; Path=/; Max-Age={max_age}; HttpOnly");
        if secure(h) {
            c.push_str("; Secure");
        }
        c.push_str("; SameSite=Strict");
        HeaderValue::from_str(&c).expect("cookie is ASCII")
    }

    /// A Set-Cookie value for a new session.
    pub fn issue(&self, h: &HeaderMap) -> HeaderValue {
        let exp = (now_unix() + SESSION_TTL.as_secs() as i64).to_string();
        Self::set_cookie(
            &format!("{exp}.{}", self.sign(&exp)),
            SESSION_TTL.as_secs() as i64,
            h,
        )
    }

    pub fn clear(&self, h: &HeaderMap) -> HeaderValue {
        Self::set_cookie("", 0, h)
    }

    pub fn valid(&self, h: &HeaderMap) -> bool {
        let Some(c) = cookie(h, SESSION_COOKIE) else {
            return false;
        };
        let Some((exp, sig)) = c.split_once('.') else {
            return false;
        };
        if !ct_eq(sig.as_bytes(), self.sign(exp).as_bytes()) {
            return false;
        }
        exp.parse::<i64>().is_ok_and(|t| now_unix() < t)
    }

    pub fn blocked(&self, ip: &str) -> bool {
        let mut f = self.fails.lock().unwrap();
        match f.get(ip) {
            None => false,
            Some((_, since)) if since.elapsed() > FAILURE_WINDOW => {
                f.remove(ip);
                false
            }
            Some((n, _)) => *n >= MAX_FAILURES,
        }
    }

    pub fn fail(&self, ip: &str) {
        let mut f = self.fails.lock().unwrap();
        // Keep the map bounded.
        f.retain(|_, (_, since)| since.elapsed() <= FAILURE_WINDOW);
        f.entry(ip.to_owned()).or_insert((0, Instant::now())).0 += 1;
    }

    pub fn succeed(&self, ip: &str) {
        self.fails.lock().unwrap().remove(ip);
    }
}
