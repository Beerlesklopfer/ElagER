// SPDX-FileCopyrightText: 2026 ElageR contributors
// SPDX-License-Identifier: AGPL-3.0-only
//! Requests to the ElageR server (JSON over HTTPS, the session as bearer).

use crate::CliError;
use anyhow::Result;
use serde_json::Value as J;
use std::path::PathBuf;
use std::time::Duration;

/// Timeout of one request.
pub const TIMEOUT: Duration = Duration::from_secs(20);

#[derive(Clone, Debug)]
pub struct Server {
    /// `https://host[:port]`, no trailing slash
    pub base: String,
    /// CA file for HTTPS (see `Settings::ca_file`)
    pub ca: Option<PathBuf>,
    /// session secret
    pub token: Option<String>,
    /// workstation label (header `X-ElageR-Workstation`)
    pub workstation: Option<String>,
}

/// The message of an error answer (`{"error": …}`), else the status.
fn message(status: u16, v: &J) -> String {
    v.get("error").and_then(|e| e.as_str()).map(String::from).unwrap_or_else(|| format!("Server antwortet mit Status {status}"))
}

impl Server {
    pub fn new(base: &str, ca: Option<PathBuf>) -> Server {
        Server { base: base.trim_end_matches('/').to_string(), ca, token: None, workstation: None }
    }

    pub fn with_token(mut self, t: &str) -> Server {
        self.token = Some(t.to_string());
        self
    }

    /// One request; Ok((status, JSON)) for every answer, Err only when the
    /// server was not reached.
    pub async fn raw(&self, method: &str, path: &str, body: Option<&J>, timeout: Duration) -> Result<(u16, J)> {
        let url = format!("{}{path}", self.base);
        let mut headers: Vec<(&str, String)> = vec![("accept", "application/json".into())];
        if let Some(t) = &self.token {
            headers.push(("authorization", format!("Bearer {t}")));
        }
        if let Some(w) = &self.workstation {
            headers.push(("x-elager-workstation", w.clone()));
        }
        let data = body.map(|b| {
            headers.push(("content-type", "application/json".into()));
            b.to_string().into_bytes()
        });
        let opts = crate::httpc::Opts { timeout, ca: self.ca.as_deref() };
        let (status, bytes) = crate::httpc::request(method, &url, &headers, data, opts)
            .await
            .map_err(|e| CliError::Unreachable(format!("Server {} nicht erreichbar: {e:#}", self.base)))?;
        let v = serde_json::from_slice(&bytes).unwrap_or(J::Null);
        Ok((status, v))
    }

    /// A request whose error answers become errors with their exit code:
    /// 401 → not logged in / session over, 403 → no right.
    pub async fn call(&self, method: &str, path: &str, body: Option<&J>) -> Result<J> {
        let (status, v) = self.raw(method, path, body, TIMEOUT).await?;
        check(status, v)
    }
}

/// Maps an answer to Ok(JSON) or the error with its exit code.
pub fn check(status: u16, v: J) -> Result<J> {
    match status {
        200..=299 => Ok(v),
        401 => Err(CliError::NotLoggedIn(format!("{} – bitte anmelden: elager-cli login", message(status, &v).trim_end_matches(" – bitte neu anmelden (elager-cli login)"))).into()),
        403 => Err(CliError::Forbidden(message(status, &v)).into()),
        _ => Err(anyhow::anyhow!(message(status, &v))),
    }
}

/// Name of this workstation (host name), for the session and folder locks.
pub fn workstation() -> String {
    whoami::fallible::hostname().ok().filter(|h| !h.trim().is_empty()).unwrap_or_else(|| "unbekannt".into())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn answers_map_to_exit_codes() {
        assert_eq!(check(200, json!({"a": 1})).unwrap()["a"], 1);
        let e = check(401, json!({"error": "Sitzung abgelaufen oder unbekannt – bitte neu anmelden (elager-cli login)", "code": "session_expired"})).unwrap_err();
        assert_eq!(crate::exit_code(&e), 3);
        assert_eq!(e.to_string(), "Sitzung abgelaufen oder unbekannt – bitte anmelden: elager-cli login");
        let e = check(403, json!({"error": "Keine Berechtigung"})).unwrap_err();
        assert_eq!((crate::exit_code(&e), e.to_string()), (4, "Keine Berechtigung".to_string()));
        let e = check(500, J::Null).unwrap_err();
        assert_eq!((crate::exit_code(&e), e.to_string()), (1, "Server antwortet mit Status 500".to_string()));
    }

    #[tokio::test]
    async fn unreachable_server() {
        // a port nobody listens on (bound and closed again)
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        let s = Server::new(&format!("http://127.0.0.1:{port}"), None);
        let e = s.call("GET", "/api/info", None).await.unwrap_err();
        assert_eq!(crate::exit_code(&e), 5, "{e}");
    }
}
