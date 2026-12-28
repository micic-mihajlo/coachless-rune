//! Coachless sign-in. Coachless trades an email and password for a short-lived access token and a
//! refresh token, and replaces both on every refresh. The password is used once and dropped. The
//! refresh token reaches Windows Credential Manager only when the player asks to stay signed in.
//!
//! Everything that takes a lock or touches the network or the credential store blocks, so it runs
//! on worker threads. The UI thread only calls the accessors, which never wait.

use std::fmt;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};

use base64::Engine;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use reqwest::StatusCode;
use reqwest::blocking::Response;
use rune::credentials::Credentials;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::api::{OFFLINE, client};
use crate::shell::INSTANCE_ID;

/// Refresh this long before the access token expires, so it can't lapse mid-request.
const EXPIRY_MARGIN: u64 = 30;
const UNREADABLE: &str = "Coachless sent a response this version can't read.";

struct Tokens {
    access: String,
    refresh: String,
    expires: u64,
}

struct Login {
    email: String,
    api: String,
    /// Where to keep the refresh token; `None` when the player didn't ask to stay signed in.
    store: Option<Credentials>,
    tokens: Mutex<Tokens>,
    pro: AtomicBool,
    ended: AtomicBool,
}

/// The signed-in Coachless account, or nobody. Clones share one set of tokens.
#[derive(Clone, Default)]
pub struct Account(Option<Arc<Login>>);

impl fmt::Debug for Account {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Account").field("signed_in", &self.0.is_some()).finish_non_exhaustive()
    }
}

impl Account {
    pub fn email(&self) -> Option<&str> {
        self.0.as_ref().map(|l| l.email.as_str())
    }

    pub fn has_pro(&self) -> bool {
        self.0.as_ref().is_some_and(|l| l.pro.load(Ordering::Relaxed) && !l.ended.load(Ordering::Relaxed))
    }

    /// Whether Coachless stopped accepting this sign-in.
    pub fn ended(&self) -> bool {
        self.0.as_ref().is_some_and(|l| l.ended.load(Ordering::Relaxed))
    }

    /// A token for the next request, refreshed first if it has expired or is the `refused` one.
    /// `None` when nobody is signed in.
    pub fn bearer(&self, refused: Option<&str>) -> Result<Option<String>, String> {
        let Some(login) = &self.0 else {
            return Ok(None);
        };
        // Held across the refresh: each refresh token works once, so parallel requests must share it.
        let mut tokens = login.lock();
        if login.ended.load(Ordering::Relaxed) {
            return Ok(None);
        }
        if now() + EXPIRY_MARGIN >= tokens.expires || refused == Some(tokens.access.as_str()) {
            let resp = send(&login.api, "refresh", &json!({ "refreshToken": tokens.refresh }))?;
            if resp.status() == StatusCode::UNAUTHORIZED {
                login.ended.store(true, Ordering::Relaxed);
                login.forget(&tokens);
                return Ok(None);
            }
            let (fresh, claims) = read_tokens(&answer(resp)?)?;
            *tokens = fresh;
            login.pro.store(claims.pro, Ordering::Relaxed);
            login.save(&tokens);
        }
        Ok(Some(tokens.access.clone()))
    }

    /// Ends the sign-in on this PC and removes its saved token.
    pub fn sign_out(&self) {
        if let Some(login) = &self.0 {
            login.ended.store(true, Ordering::Relaxed);
            login.forget(&login.lock());
        }
    }

    /// A signed-in account for snapshots; it never expires, so it never refreshes.
    pub fn preview(email: &str, pro: bool) -> Self {
        let tokens = Tokens { access: String::new(), refresh: String::new(), expires: u64::MAX };
        Self::new("", email, tokens, pro, None)
    }

    fn new(api: &str, email: &str, tokens: Tokens, pro: bool, store: Option<Credentials>) -> Self {
        Self(Some(Arc::new(Login {
            email: email.into(),
            api: api.into(),
            store,
            tokens: Mutex::new(tokens),
            pro: AtomicBool::new(pro),
            ended: AtomicBool::new(false),
        })))
    }
}

impl Login {
    fn lock(&self) -> MutexGuard<'_, Tokens> {
        self.tokens.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// `false` when the player asked to stay signed in and the token couldn't be kept.
    fn save(&self, tokens: &Tokens) -> bool {
        self.store
            .as_ref()
            .is_none_or(|s| s.write(INSTANCE_ID, &self.email, tokens.refresh.as_bytes()).is_ok())
    }

    /// Removes the saved token, unless a newer sign-in has already replaced it.
    fn forget(&self, tokens: &Tokens) {
        if let Some(store) = &self.store
            && let Ok(Some(saved)) = store.read(INSTANCE_ID)
            && saved.secret() == tokens.refresh.as_bytes()
        {
            let _ = store.delete(INSTANCE_ID);
        }
    }
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct Answer {
    #[serde(default)]
    action_result: i64,
    access_token: Option<String>,
    refresh_token: Option<String>,
}

struct Claims {
    pro: bool,
    expires: u64,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs())
}

fn send(api: &str, action: &str, body: &Value) -> Result<Response, String> {
    client()?
        .post(format!("{api}/Auth/{action}"))
        .json(body)
        .send()
        .map_err(|_| OFFLINE.to_string())
}

fn answer(resp: Response) -> Result<Answer, String> {
    match resp.status() {
        StatusCode::TOO_MANY_REQUESTS => Err("Too many attempts. Try again in a few minutes.".into()),
        s if !s.is_success() => Err(format!("Coachless returned an error ({s}).")),
        _ => resp.json().map_err(|_| UNREADABLE.to_string()),
    }
}

fn read_tokens(answer: &Answer) -> Result<(Tokens, Claims), String> {
    let token = |t: &Option<String>| t.as_deref().map(str::trim).filter(|t| !t.is_empty()).map(String::from);
    let (Some(access), Some(refresh)) = (token(&answer.access_token), token(&answer.refresh_token)) else {
        return Err(UNREADABLE.into());
    };
    let claims = read_claims(&access).ok_or(UNREADABLE)?;
    Ok((Tokens { access, refresh, expires: claims.expires }, claims))
}

/// The two facts the app needs from the access token. Coachless checks the signature, not us.
fn read_claims(jwt: &str) -> Option<Claims> {
    let payload = BASE64_URL_SAFE_NO_PAD.decode(jwt.split('.').nth(1)?.trim_end_matches('=')).ok()?;
    let claims: Value = serde_json::from_slice(&payload).ok()?;
    Some(Claims { pro: claims["isSubscribed"] == "1", expires: claims["exp"].as_u64()? })
}

/// Signs in. The flag is `false` when `remember` was set but the token couldn't be saved.
pub fn sign_in(
    api: &str,
    store: Credentials,
    email: &str,
    password: &str,
    remember: bool,
) -> Result<(Account, bool), String> {
    let body = json!({ "email": email, "password": password, "rememberMe": remember });
    let answer = answer(send(api, "login", &body)?)?;
    match answer.action_result {
        0 => {}
        1 => return Err("That email and password don't match.".into()),
        2 => return Err("Confirm your email first. Coachless sent you a link.".into()),
        3 => return Err("Too many attempts. Try again in a few minutes.".into()),
        _ => return Err("Coachless couldn't sign you in. Try again.".into()),
    }
    let (tokens, claims) = read_tokens(&answer)?;
    let account = Account::new(api, email, tokens, claims.pro, remember.then_some(store));
    let saved = account.0.as_ref().is_some_and(|l| l.save(&l.lock()));
    Ok((account, saved))
}

/// Picks up a saved sign-in. If Coachless no longer accepts it, the account comes back ended.
pub fn restore(api: &str, store: Credentials) -> Account {
    let Ok(Some(saved)) = store.read(INSTANCE_ID) else {
        return Account::default();
    };
    let Ok(refresh) = String::from_utf8(saved.secret().to_vec()) else {
        return Account::default();
    };
    // Already expired, so the first use refreshes it and learns whether the plan is still Pro.
    let tokens = Tokens { access: String::new(), refresh, expires: 0 };
    let account = Account::new(api, saved.account(), tokens, true, Some(store));
    // Offline is fine: the next request tries again.
    let _ = account.bearer(None);
    account
}

#[cfg(test)]
pub mod tests {
    use super::*;
    use std::io::{BufRead, BufReader, Read, Write};
    use std::net::TcpListener;

    pub fn jwt(pro: bool, expires: u64, id: &str) -> String {
        let claims = json!({ "isSubscribed": if pro { "1" } else { "0" }, "exp": expires, "id": id });
        format!("h.{}.s", BASE64_URL_SAFE_NO_PAD.encode(claims.to_string()))
    }

    type Log = Arc<Mutex<Vec<String>>>;

    /// A stand-in Coachless. `reply` gets the request number, path, authorization and body.
    pub fn server(reply: impl Fn(usize, &str, &str, &Value) -> (u16, Value) + Send + 'static) -> (String, Log) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let url = format!("http://{}", listener.local_addr().unwrap());
        let log = Log::default();
        let seen = log.clone();
        std::thread::spawn(move || {
            for (n, stream) in listener.incoming().enumerate() {
                let mut stream = stream.unwrap();
                let mut reader = BufReader::new(stream.try_clone().unwrap());
                let (mut path, mut auth, mut length) = (String::new(), String::new(), 0);
                loop {
                    let mut line = String::new();
                    if reader.read_line(&mut line).unwrap() == 0 || line == "\r\n" {
                        break;
                    }
                    if path.is_empty() {
                        path = line.split_whitespace().nth(1).unwrap_or_default().into();
                    } else if let Some((name, value)) = line.split_once(':') {
                        match name.to_ascii_lowercase().as_str() {
                            "content-length" => length = value.trim().parse().unwrap(),
                            "authorization" => auth = value.trim().into(),
                            _ => {}
                        }
                    }
                }
                let mut body = vec![0; length];
                reader.read_exact(&mut body).unwrap();
                seen.lock().unwrap().push(path.clone());
                let (status, body) = reply(n, &path, &auth, &serde_json::from_slice(&body).unwrap_or_default());
                let body = body.to_string();
                write!(
                    stream,
                    "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                    body.len()
                )
                .unwrap();
            }
        });
        (url, log)
    }

    fn pair(access: String, refresh: &str) -> Value {
        json!({ "actionResult": 0, "accessToken": access, "refreshToken": refresh })
    }

    fn saved(store: &Credentials) -> Option<Vec<u8>> {
        store.read(INSTANCE_ID).unwrap().map(|c| c.secret().to_vec())
    }

    #[test]
    fn signing_in_saves_a_token_only_when_asked() {
        let (url, _) = server(|_, _, _, body| {
            assert_eq!((&body["email"], &body["password"]), (&json!("me@x.gg"), &json!("pw")));
            (200, pair(jwt(true, now() + 900, "a"), "r1"))
        });
        let store = Credentials::memory();
        let (account, ok) = sign_in(&url, store.clone(), "me@x.gg", "pw", false).unwrap();
        assert!(ok && account.has_pro());
        assert_eq!((account.email(), saved(&store)), (Some("me@x.gg"), None));

        let (account, ok) = sign_in(&url, store.clone(), "me@x.gg", "pw", true).unwrap();
        assert!(ok);
        assert_eq!(saved(&store).as_deref(), Some(&b"r1"[..]));
        account.sign_out();
        assert!(!account.has_pro());
        assert_eq!((account.bearer(None), saved(&store)), (Ok(None), None));
    }

    #[test]
    fn refusals_explain_what_to_do_and_free_accounts_are_not_pro() {
        for (code, word) in [(1, "match"), (2, "Confirm"), (3, "minutes"), (9, "Try again")] {
            let (url, _) = server(move |_, _, _, _| {
                (200, json!({ "actionResult": code, "accessToken": null, "refreshToken": null }))
            });
            let error = sign_in(&url, Credentials::memory(), "a", "b", true).unwrap_err();
            assert!(error.contains(word), "{error}");
        }
        let (url, _) = server(|_, _, _, _| (200, pair(jwt(false, now() + 900, "a"), "r1")));
        let (free, _) = sign_in(&url, Credentials::memory(), "a", "b", false).unwrap();
        assert!(free.email().is_some() && !free.has_pro());
    }

    #[test]
    fn parallel_requests_share_one_refresh_and_keep_the_new_token() {
        let (url, log) = server(|_, _, _, body| {
            assert_eq!(body["refreshToken"], "old");
            (200, pair(jwt(true, now() + 900, "a"), "new"))
        });
        let store = Credentials::memory();
        store.write(INSTANCE_ID, "me@x.gg", b"old").unwrap();
        let account = restore(&url, store.clone());
        std::thread::scope(|s| {
            for _ in 0..6 {
                s.spawn(|| assert!(account.bearer(None).unwrap().is_some()));
            }
        });
        assert_eq!(log.lock().unwrap().len(), 1);
        assert_eq!(saved(&store).as_deref(), Some(&b"new"[..]));
    }

    #[test]
    fn a_refused_refresh_ends_the_sign_in_but_an_outage_does_not() {
        let store = Credentials::memory();
        store.write(INSTANCE_ID, "me@x.gg", b"old").unwrap();
        let (down, _) = server(|_, _, _, _| (503, json!({})));
        let account = restore(&down, store.clone());
        assert!(!account.ended() && account.bearer(None).is_err() && saved(&store).is_some());

        let (refuses, _) = server(|_, _, _, _| (401, json!("Invalid refresh token")));
        let account = restore(&refuses, store.clone());
        assert!(account.ended() && !account.has_pro());
        assert_eq!(saved(&store), None);
    }

    #[test]
    fn signing_out_keeps_a_newer_saved_sign_in() {
        let (url, _) = server(|_, _, _, _| (200, pair(jwt(true, now() + 900, "a"), "first")));
        let store = Credentials::memory();
        let (account, _) = sign_in(&url, store.clone(), "a", "b", true).unwrap();
        store.write(INSTANCE_ID, "a", b"second").unwrap();
        account.sign_out();
        assert_eq!(saved(&store).as_deref(), Some(&b"second"[..]));
    }

    #[test]
    fn debug_output_never_contains_tokens_or_the_email() {
        let tokens = Tokens { access: "sekret".into(), refresh: "hush".into(), expires: 0 };
        let shown = format!("{:?}", Account::new("", "me@x.gg", tokens, true, None));
        assert!(!shown.contains("sekret") && !shown.contains("hush") && !shown.contains("me@x"));
    }
}
