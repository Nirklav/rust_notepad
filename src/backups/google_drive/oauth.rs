use std::io;
use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;
use std::time::{Duration, Instant};
use reqwest::blocking::Client;
use reqwest::{header};
use reqwest::header::HeaderMap;
use uuid::Uuid;
use crate::AppError;
use crate::backups::google_drive::credentials::Credentials;
use crate::backups::google_drive::GoogleDrive;
use crate::backups::google_drive::token::RawToken;
use super::REQUEST_TIMEOUT;

pub const TOKEN_ENDPOINT: &str = "https://oauth2.googleapis.com/token";
pub const REDIRECT_ADDR : &str = "127.0.0.1:12675";
pub const SCOPES : &str = "https://www.googleapis.com/auth/drive.file";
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
        let listener = TcpListener::bind(REDIRECT_ADDR)?;
        let user_consent_url = self.user_consent_url();
        open::that(user_consent_url)?;
        let redirect = Redirect::receive(listener, AUTHORIZATION_TIMEOUT)?;
        self.access_token(&redirect.code, &redirect.state)?;
        Ok(())
    }

    fn user_consent_url(&self) -> String {
        format!("https://accounts.google.com/o/oauth2/v2/auth?client_id={}&response_type=code&redirect_uri=http://{}&state={}&scope={}",
            self.credentials.client_id(),
            REDIRECT_ADDR,
            Uuid::new_v4(),
            SCOPES)
    }

    fn access_token(&mut self, code: &str, state: &str) -> Result<(), AppError> {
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
            ("redirect_uri", &format!("http://{}", REDIRECT_ADDR)),
            ("state", state),
        ];

        let resp = self.client
            .post(TOKEN_ENDPOINT)
            .headers(headers)
            .form(&params)
            .basic_auth(creds.client_id(), Some(creds.client_secret()))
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
            ("redirect_uri", &format!("http://{}", REDIRECT_ADDR)),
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

struct Redirect {
    pub code: String,
    pub state: String
}

impl Redirect {
    fn receive(listener: TcpListener, timeout: Duration) -> Result<Self, AppError> {
        listener.set_nonblocking(true)?;
        let deadline = Instant::now() + timeout;
        while let Some(remaining) = time_left(deadline) {
            match listener.accept() {
                Ok((mut stream, _)) => {
                    stream.set_nonblocking(false)?;
                    let callback_deadline = deadline.min(Instant::now() + CALLBACK_TIMEOUT);
                    let request = Self::read(&mut stream, callback_deadline)?;
                    // The small browser response is best effort once the callback has arrived.
                    if let Some(remaining) = time_left(callback_deadline) {
                        if stream.set_write_timeout(Some(remaining)).is_ok() {
                            let _ = Self::write(&mut stream);
                        }
                    }
                    return Self::parse(request);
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

    fn read(stream: &mut TcpStream, deadline: Instant) -> Result<Vec<u8>, AppError> {
        let mut request = Vec::new();
        let mut buf = [0; 4096];
        while let Some(remaining) = time_left(deadline) {
            stream.set_read_timeout(Some(remaining))?;
            match stream.read(&mut buf) {
                Ok(0) => return Err(AppError::internal("The authorization callback closed early")),
                Ok(count) => request.extend_from_slice(&buf[..count]),
                Err(error) if error.kind() == io::ErrorKind::Interrupted => continue,
                Err(error) if matches!(error.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut) => break,
                Err(error) => return Err(error.into()),
            }
            if request.len() > MAX_CALLBACK_HEADER {
                return Err(AppError::internal("The authorization callback was too large"));
            }
            if request.windows(4).any(|bytes| bytes == b"\r\n\r\n") {
                return Ok(request);
            }
        }
        Err(io::Error::new(io::ErrorKind::TimedOut, "Google Drive authorization callback timed out").into())
    }

    fn write(stream: &mut TcpStream) -> Result<(), AppError> {
        let _ = stream.write(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nOK")?;
        Ok(())
    }

    fn parse(request: Vec<u8>) -> Result<Self, AppError> {
        let request = String::from_utf8(request)?;

        let get_line = request.split("\r\n")
            .find(|l| l.starts_with("GET"))
            .ok_or(AppError::internal("GET not found"))?;

        let query = get_line.split(' ')
            .find(|l| l.starts_with("/?"))
            .ok_or(AppError::internal("Query not found"))?;

        let mut code = None;
        let mut state = None;

        for pair in query[2..].split('&') {
            let mut split = pair.split('=');

            match split.next() {
                Some("code") => code = split.next(),
                Some("state") => state = split.next(),
                Some("error") if split.next() == Some("access_denied") => {
                    return Err(AppError::internal("Google Drive authorization was canceled"));
                }
                _ => { }
            }

            if let Some(code) = code {
                if let Some(state) = state {
                    return Ok(Redirect {
                        code: code.to_string(),
                        state: state.to_string()
                    })
                }
            }
        }

        Err(AppError::internal("code and state not found"))
    }
}

fn time_left(deadline: Instant) -> Option<Duration> {
    let remaining = deadline.saturating_duration_since(Instant::now());
    (!remaining.is_zero()).then_some(remaining)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn authorization_times_out_without_a_browser_callback() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let result = Redirect::receive(listener, Duration::from_millis(30));
        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::TimedOut));
    }

    #[test]
    fn incomplete_callback_times_out() {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let mut browser = TcpStream::connect(listener.local_addr().unwrap()).unwrap();
        browser.write_all(b"GET / HTTP/1.1\r\n").unwrap();
        let result = Redirect::receive(listener, Duration::from_millis(100));
        assert!(matches!(result, Err(AppError::Io(error)) if error.kind() == io::ErrorKind::TimedOut));
    }
}
