use std::collections::HashMap;
use std::io::{self, Read, Write};
use std::net::{TcpListener, TcpStream};
use std::sync::mpsc;
use std::thread;
use std::time::{Duration, Instant};
use base64::{engine::general_purpose::URL_SAFE_NO_PAD, Engine};
use crypto::digest::Digest;
use crypto::sha2::Sha256;
use crypto::util::fixed_time_eq;
use reqwest::blocking::Client;
use reqwest::{header, Url};
use reqwest::header::HeaderMap;
use zeroize::Zeroizing;
use crate::AppError;
use crate::backups::google_drive::credentials::Credentials;
use crate::backups::google_drive::GoogleDrive;
use crate::backups::google_drive::token::RawToken;
use super::REQUEST_TIMEOUT;

pub const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const SCOPES : &str = "https://www.googleapis.com/auth/drive.file";
const AUTHORIZATION_ENDPOINT: &str = "https://accounts.google.com/o/oauth2/v2/auth";
const AUTHORIZATION_TIMEOUT: Duration = Duration::from_secs(90);
const CALLBACK_TIMEOUT: Duration = Duration::from_secs(5);
const MAX_CALLBACK_HEADER: usize = 16 * 1024;

impl GoogleDrive {
    pub fn new() -> Result<Self, AppError> {
        let mut drive = GoogleDrive {
            credentials: Credentials::load()?,
            client: Client::builder()
                .connect_timeout(Duration::from_secs(10))
                .timeout(REQUEST_TIMEOUT)
                .build()?,
        };

        if drive.credentials.is_token_empty() {
            drive.authenticate()?;
        } else {
            match drive.refresh_access_token() {
                Ok(()) => (),
                Err(AppError::GoogleDriveClientError(_)) => drive.authenticate()?,
                Err(error) => return Err(error),
            }
        }

        Ok(drive)
    }

    fn authenticate(&mut self) -> Result<(), AppError> {
        let deadline = Instant::now() + AUTHORIZATION_TIMEOUT;
        let listener = TcpListener::bind("127.0.0.1:0")?;
        let redirect_uri = Url::parse(&format!("http://{}/", listener.local_addr()?))
            .map_err(|_| AppError::internal("Invalid Google Drive redirect URI"))?;
        let state = random_oauth_value()?;
        let verifier = Zeroizing::new(random_oauth_value()?);
        let user_consent_url = consent_url(
            self.credentials.client_id(),
            &redirect_uri,
            &state,
            &verifier,
        )?;
        let code = Callback::receive(listener, &redirect_uri, &state, deadline, move || {
            open::that(user_consent_url.as_str())
        })?;
        self.access_token(&code, &redirect_uri, &verifier)
    }

    fn access_token(&mut self, code: &str, redirect_uri: &Url, verifier: &str) -> Result<(), AppError> {
        let mut headers = HeaderMap::new();
        headers.append(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        );

        let creds = &self.credentials;
        let params = [
            ("grant_type", "authorization_code"),
            ("code", code),
            ("client_id", creds.client_id()),
            ("client_secret", creds.client_secret()),
            ("redirect_uri", redirect_uri.as_str()),
            ("code_verifier", verifier),
        ];

        let resp = self.client
            .post(TOKEN_ENDPOINT)
            .headers(headers)
            .form(&params)
            .send()?;

        Self::assert_success(&resp)?;

        let raw: RawToken = resp.json()?;
        let token = raw.token().ok_or(AppError::internal("Receive: Token in response is empty"))?;
        self.credentials.update(token)?;
        Ok(())
    }

    pub fn refresh_access_token(&mut self) -> Result<(), AppError> {
        if self.credentials.is_token_empty() {
            return Err(AppError::internal("Token must be set in credentials to refresh token"));
        }

        if !self.credentials.is_token_expired() {
            return Ok(());
        }

        let mut headers = HeaderMap::new();
        headers.append(
            header::ACCEPT,
            header::HeaderValue::from_static("application/json"),
        );

        let creds = &self.credentials;
        let params = [
            ("grant_type", "refresh_token"),
            ("refresh_token", creds.refresh_token()),
            ("client_id", creds.client_id()),
            ("client_secret", creds.client_secret()),
        ];
        let resp = self.client
            .post(TOKEN_ENDPOINT)
            .headers(headers)
            .form(&params)
            .basic_auth(creds.client_id(), Some(creds.client_secret()))
            .send()?;

        Self::assert_success(&resp)?;

        let raw: RawToken = resp.json()?;
        let access_token = raw.access_token.ok_or(AppError::internal("Access token is empty"))?;
        self.credentials.update_access_token(access_token, raw.expires_in)?;
        Ok(())
    }
}

fn random_oauth_value() -> Result<String, AppError> {
    let mut entropy = Zeroizing::new([0; 32]);
    getrandom::getrandom(&mut *entropy)?;
    Ok(URL_SAFE_NO_PAD.encode(&*entropy))
}

fn pkce_challenge(verifier: &str) -> String {
    let mut digest = Sha256::new();
    digest.input(verifier.as_bytes());
    let mut hash = [0; 32];
    digest.result(&mut hash);
    URL_SAFE_NO_PAD.encode(hash)
}

fn consent_url(
    client_id: &str,
    redirect_uri: &Url,
    state: &str,
    verifier: &str,
) -> Result<Url, AppError> {
    let mut url = Url::parse(AUTHORIZATION_ENDPOINT)
        .map_err(|_| AppError::internal("Invalid Google Drive authorization URL"))?;
    url.query_pairs_mut().extend_pairs([
        ("client_id", client_id),
        ("response_type", "code"),
        ("redirect_uri", redirect_uri.as_str()),
        ("state", state),
        ("scope", SCOPES),
        ("code_challenge", pkce_challenge(verifier).as_str()),
        ("code_challenge_method", "S256"),
    ]);
    Ok(url)
}

enum Callback {
    Code(String),
    Denied,
    Failed,
}

impl Callback {
    fn receive(
        listener: TcpListener,
        redirect_uri: &Url,
        expected_state: &str,
        deadline: Instant,
        launch_browser: impl FnOnce() -> io::Result<()> + Send + 'static,
    ) -> Result<String, AppError> {
        listener.set_nonblocking(true)?;
        let (launch_error_tx, launch_error_rx) = mpsc::channel();
        thread::Builder::new().spawn(move || {
            if let Err(error) = launch_browser() {
                let _ = launch_error_tx.send(error);
            }
        })?;

        while let Some(remaining) = time_left(deadline) {
            if let Ok(error) = launch_error_rx.try_recv() {
                return Err(error.into());
            }
            match listener.accept() {
                Ok((mut stream, _)) => {
                    let callback_deadline = deadline.min(Instant::now() + CALLBACK_TIMEOUT);
                    if stream.set_nonblocking(false).is_err() {
                        continue;
                    }
                    let callback = Self::read(&mut stream, callback_deadline)
                        .and_then(|request| Self::parse(&request, redirect_uri, expected_state));
                    if time_left(callback_deadline).is_none() {
                        continue;
                    }
                    Self::respond(&mut stream, callback.as_ref());
                    match callback {
                        Some(Self::Code(code)) => return Ok(code),
                        Some(Self::Denied) => {
                            return Err(AppError::internal("Google Drive authorization was canceled"));
                        }
                        Some(Self::Failed) => {
                            return Err(AppError::internal("Google Drive authorization failed"));
                        }
                        None => (),
                    }
                }
                Err(error) if error.kind() == io::ErrorKind::WouldBlock => {
                    thread::sleep(remaining.min(Duration::from_millis(50)));
                }
                Err(error) if error.kind() == io::ErrorKind::Interrupted => (),
                Err(error) => return Err(error.into()),
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "Google Drive authorization timed out").into())
    }

    fn read(stream: &mut TcpStream, deadline: Instant) -> Option<Vec<u8>> {
        let mut request = Vec::new();
        let mut buf = [0; 4096];
        while request.len() < MAX_CALLBACK_HEADER {
            stream.set_read_timeout(Some(time_left(deadline)?)).ok()?;
            let capacity = buf.len().min(MAX_CALLBACK_HEADER - request.len());
            let scan_start = request.len().saturating_sub(3);
            match stream.read(&mut buf[..capacity]) {
                Ok(0) => return None,
                Ok(count) => request.extend_from_slice(&buf[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(_) => return None,
            }
            if let Some(end) = request[scan_start..].windows(4).position(|bytes| bytes == b"\r\n\r\n") {
                request.truncate(scan_start + end + 4);
                return Some(request);
            }
        }
        None
    }

    fn respond(stream: &mut TcpStream, callback: Option<&Self>) {
        let (status, message) = match callback {
            Some(Self::Code(_)) => ("200 OK", "Authorization received. Return to Notepad to finish connecting Google Drive."),
            Some(Self::Denied) => ("200 OK", "Google Drive authorization was canceled. You can return to Notepad."),
            Some(Self::Failed) => ("400 Bad Request", "Google Drive authorization failed. You can return to Notepad."),
            None => ("400 Bad Request", "Invalid Google Drive authorization callback."),
        };
        let response = format!(
            "HTTP/1.1 {status}\r\nContent-Type: text/plain; charset=utf-8\r\nContent-Length: {}\r\nCache-Control: no-store\r\nReferrer-Policy: no-referrer\r\nConnection: close\r\n\r\n{message}",
            message.len(),
        );
        // A browser that stops reading must not hold up the authorization attempt.
        if stream.set_nonblocking(true).is_ok() {
            let _ = stream.write_all(response.as_bytes());
        }
    }

    fn parse(request: &[u8], redirect_uri: &Url, expected_state: &str) -> Option<Self> {
        let line_end = request.windows(2).position(|bytes| bytes == b"\r\n")?;
        let line = std::str::from_utf8(&request[..line_end]).ok()?;
        let mut parts = line.split(' ');
        let (Some("GET"), Some(target), Some("HTTP/1.1" | "HTTP/1.0"), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        let (path, query) = target.split_once('?')?;
        if path != redirect_uri.path()
            || !query.bytes().all(|byte| byte.is_ascii_graphic() && byte != b'#')
            || !query.as_bytes().split(|byte| *byte == b'%').skip(1).all(|escape| {
                escape.get(..2).is_some_and(|digits| digits.iter().all(u8::is_ascii_hexdigit))
            })
        {
            return None;
        }

        let mut url = redirect_uri.clone();
        url.set_query(Some(query));
        let mut params = HashMap::new();
        for (key, value) in url.query_pairs() {
            // Reject controls and the replacement character used for invalid UTF-8.
            if key.is_empty()
                || key.chars().chain(value.chars()).any(|ch| ch.is_control() || ch == '\u{fffd}')
                || params.insert(key, value).is_some()
            {
                return None;
            }
        }
        let state = params.remove("state")?;
        if state.is_empty() || !fixed_time_eq(state.as_bytes(), expected_state.as_bytes()) {
            return None;
        }
        match (params.remove("code"), params.remove("error")) {
            (Some(code), None) if !code.is_empty() => Some(Self::Code(code.into_owned())),
            (None, Some(error)) if error == "access_denied" => Some(Self::Denied),
            (None, Some(error)) if !error.is_empty() => Some(Self::Failed),
            _ => None,
        }
    }
}

fn time_left(deadline: Instant) -> Option<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    (!remaining.is_zero()).then_some(remaining)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::net::SocketAddr;

    const VERIFIER: &str = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    const CHALLENGE: &str = "E9Melhoa2OwvFrEMTJguCHaoeK1t8URWbuGJSstw-cM";

    fn listener() -> (TcpListener, SocketAddr, Url) {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let addr = listener.local_addr().unwrap();
        let uri = Url::parse(&format!("http://{addr}/")).unwrap();
        (listener, addr, uri)
    }

    fn callback(addr: SocketAddr, request_line: &str) -> String {
        let mut browser = TcpStream::connect(addr).unwrap();
        browser.set_read_timeout(Some(Duration::from_secs(2))).unwrap();
        write!(browser, "{request_line}\r\nHost: {addr}\r\n\r\n").unwrap();
        let mut response = String::new();
        browser.read_to_string(&mut response).unwrap();
        response
    }

    #[test]
    fn authorization_url_uses_rfc_7636_s256_challenge() {
        assert_eq!(pkce_challenge(VERIFIER), CHALLENGE);
        let (_, _, uri) = listener();
        let url = consent_url("client&one", &uri, "state=one", VERIFIER).unwrap();
        let params: HashMap<_, _> = url.query_pairs().collect();
        assert_eq!(params["client_id"], "client&one");
        assert_eq!(params["redirect_uri"], uri.as_str());
        assert_eq!(params["response_type"], "code");
        assert_eq!(params["scope"], SCOPES);
        assert_eq!(params["state"], "state=one");
        assert_eq!(params["code_challenge_method"], "S256");
        assert_eq!(params["code_challenge"], CHALLENGE);
        assert!(!url.as_str().contains(VERIFIER));
    }

    #[test]
    fn malformed_and_unbound_callbacks_do_not_end_authorization() {
        let (listener, addr, uri) = listener();
        let browser = thread::spawn(move || {
            for request_line in [
                "GET /?code=ignored&state=wrong HTTP/1.1",
                "GET /?code=ignored HTTP/1.1",
                "GET /?error=access_denied&state=wrong HTTP/1.1",
                "GET /?error=access_denied HTTP/1.1",
                "GET /?code=ignored&state=expected&%73tate=expected HTTP/1.1",
                "GET /?code=ignored&state=expected&code=duplicate HTTP/1.1",
                "GET /?code=ignored&state=expected&error=access_denied HTTP/1.1",
                "GET /?code=%2&state=expected HTTP/1.1",
                "GET /?code=%FF&state=expected HTTP/1.1",
                "POST /?code=ignored&state=expected HTTP/1.1",
                "GET /other?code=ignored&state=expected HTTP/1.1",
            ] {
                assert!(callback(addr, request_line).starts_with("HTTP/1.1 400"));
            }
            let response = callback(addr, "GET /?code=a%2Bb%3D%26&state=%65xpected HTTP/1.1");
            assert!(response.starts_with("HTTP/1.1 200"));
            assert!(response.contains("Authorization received."));
        });
        let deadline = Instant::now() + Duration::from_secs(5);
        let code = Callback::receive(listener, &uri, "expected", deadline, || Ok(())).unwrap();
        browser.join().unwrap();
        assert_eq!(code, "a+b=&");
    }

    #[test]
    fn matching_denial_cancels_authorization() {
        let (listener, addr, uri) = listener();
        let browser = thread::spawn(move || {
            let response = callback(addr, "GET /?error=access_denied&state=expected HTTP/1.1");
            assert!(response.contains("authorization was canceled"));
        });
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = Callback::receive(listener, &uri, "expected", deadline, || Ok(()));
        browser.join().unwrap();
        assert!(matches!(result, Err(AppError::Internal("Google Drive authorization was canceled"))));
    }

    #[test]
    fn authorization_times_out_without_waiting_for_browser_launcher() {
        let (listener, _, uri) = listener();
        let (finish, wait) = mpsc::channel();
        let deadline = Instant::now() + Duration::from_millis(100);
        let result = Callback::receive(listener, &uri, "expected", deadline, move || {
            wait.recv_timeout(Duration::from_secs(2)).unwrap();
            Ok(())
        });
        finish.send(()).unwrap();
        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::TimedOut));
    }

    #[test]
    fn browser_launch_error_is_reported() {
        let (listener, _, uri) = listener();
        let deadline = Instant::now() + Duration::from_secs(2);
        let result = Callback::receive(listener, &uri, "expected", deadline, || {
            Err(io::Error::new(io::ErrorKind::NotFound, "No browser"))
        });
        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::NotFound));
    }

    #[test]
    fn incomplete_callback_does_not_extend_the_deadline() {
        let (listener, addr, uri) = listener();
        let mut browser = TcpStream::connect(addr).unwrap();
        browser.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        let deadline = Instant::now() + Duration::from_millis(100);
        let result = Callback::receive(listener, &uri, "expected", deadline, || Ok(()));
        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::TimedOut));
        assert!(Instant::now() - deadline < Duration::from_secs(2));
    }
}
