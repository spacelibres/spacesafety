//! Single account per scheduler. The session cookie never enters the ledger.
use crate::{
    Result,
    diagnostics::{Settings, budget::Budget},
    schedule::{
        Endpoint,
        lease::{Claim, Lease},
    },
    transport::{Client, Validators},
};
use rusqlite::Connection;
use serde_json::{Value, json};
use sha2::{Digest, Sha256};
use std::{cell::RefCell, time::Duration};
use ureq::http::{HeaderValue, Response};
mod cdm;
#[cfg(test)]
mod tests;
const USER: &str = "SPACE_SAFETY_SPACETRACK_USER";
pub(crate) struct Session {
    user: String,
    password: String,
    budget: Budget,
    client: Client,
    cookie: RefCell<Option<HeaderValue>>,
    #[cfg(test)]
    base: String,
}
impl Session {
    pub(crate) fn new(config: &Settings) -> Option<Self> {
        let user = config.get(USER)?.trim().to_owned();
        let password = config.get("SPACE_SAFETY_SPACETRACK_PASS")?;
        if user.is_empty() || password.trim().is_empty() {
            return None;
        }
        let timeout = config
            .get("SPACE_SAFETY_SPACETRACK_TIMEOUT_MS")
            .and_then(|x| x.parse().ok())
            .filter(|x| (1..=120000).contains(x))
            .unwrap_or(45000);
        Some(Self {
            user,
            password,
            budget: Budget::new(config),
            client: Client::with_timeout(Duration::from_millis(timeout)),
            cookie: RefCell::default(),
            #[cfg(test)]
            base: "https://www.space-track.org".into(),
        })
    }
    fn url(&self, path: &str) -> String {
        #[cfg(test)]
        let base = &self.base;
        #[cfg(not(test))]
        let base = "https://www.space-track.org";
        format!("{base}/{path}")
    }
    fn body(&self, response: Response<ureq::Body>, limit: u64) -> Result<(Vec<u8>, i64)> {
        if response.status().as_u16() == 429 {
            self.budget.charge(true)?;
            return Err("rate limited".into());
        }
        let data = Client::consume(response, &Validators::default(), limit, |reader| {
            let mut bytes = vec![];
            reader.read_to_end(&mut bytes)?;
            Ok(bytes)
        })?;
        let bytes = data.body.ok_or("missing response")?;
        if String::from_utf8_lossy(&bytes[..bytes.len().min(2048)])
            .to_ascii_lowercase()
            .contains("rate limit")
        {
            self.budget.charge(true)?;
            return Err("rate limited".into());
        }
        Ok((bytes, data.bytes))
    }
    fn login(&self) -> Result<HeaderValue> {
        self.budget.charge(false)?;
        let response = self
            .client
            .agent()
            .post(self.url("ajaxauth/login"))
            .config()
            .http_status_as_error(false)
            .build()
            .send_form([("identity", &self.user), ("password", &self.password)])?;
        let pairs = response
            .headers()
            .get_all("set-cookie")
            .iter()
            .filter_map(|v| v.to_str().ok()?.split(';').next()?.split_once('='))
            .filter(|(k, v)| !k.is_empty() && !v.is_empty())
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join("; ");
        let (reply, _) = self.body(response, 65536)?;
        let msg = String::from_utf8_lossy(&reply);
        if pairs.is_empty()
            || msg.trim_start().starts_with('<')
            || msg.to_ascii_lowercase().contains("failed")
        {
            return Err("login rejected".into());
        }
        let mut cookie = HeaderValue::from_str(&pairs)?;
        cookie.set_sensitive(true);
        Ok(cookie)
    }
    fn query(&self) -> Result<(Vec<u8>, i64)> {
        for _ in 0..2 {
            if self.cookie.borrow().is_none() {
                self.cookie.replace(Some(self.login()?));
            }
            let cookie = self.cookie.borrow().clone().ok_or("missing session")?;
            self.budget.charge(false)?;
            let response = self
                .client
                .agent()
                .get(self.url("basicspacedata/query/class/cdm_public/format/json"))
                .config()
                .http_status_as_error(false)
                .build()
                .header("Cookie", cookie)
                .header("Accept-Encoding", "gzip, deflate")
                .call()?;
            if matches!(response.status().as_u16(), 401 | 403) {
                self.cookie.take();
                continue;
            }
            return self.body(response, 8 * 1024 * 1024);
        }
        Err("unauthorized".into())
    }
    pub(crate) fn poll(&self, db: &mut Connection) -> Result<Value> {
        db.execute_batch(include_str!("ledger.sql"))?;
        let lease =
            match Lease::acquire(db, Endpoint::PublicCdm, "Public CDM", "space-track", USER)? {
                Claim::Skip(status) => return Ok(json!({"status":status,"wire_bytes":0})),
                Claim::Start(l) => l,
            };
        let Ok((raw, bytes)) = self.query() else {
            return lease.fail(db, "request_or_budget_failed");
        };
        let Ok(batch) = cdm::Batch::parse(&raw) else {
            return lease.fail(db, "invalid_cdm");
        };
        let digest = format!("{:x}", Sha256::digest(&raw));
        lease
            .publish(db, bytes, &digest, |tx, _| batch.write(tx))
            .or_else(|_| lease.fail(db, "snapshot_rejected"))
    }
}
