//! Minimal async JSON-RPC client for the local aria2c daemon.

use std::collections::HashMap;
use std::time::Duration;

use serde::Deserialize;
use serde_json::{json, Value};
use thiserror::Error;

const STATUS_KEYS: [&str; 8] = [
    "gid",
    "status",
    "totalLength",
    "completedLength",
    "downloadSpeed",
    "dir",
    "errorMessage",
    "files",
];

#[derive(Debug, Error)]
pub enum RpcError {
    #[error("aria2c injoignable : {0}")]
    Transport(String),
    #[error("aria2c a refusé la requête : {message} (code {code})")]
    Remote { code: i64, message: String },
    #[error("réponse inattendue de aria2c : {0}")]
    Decode(String),
}

/// Raw `aria2.tellStatus` payload.
#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Aria2Status {
    pub gid: String,
    pub status: String,
    pub total_length: String,
    pub completed_length: String,
    pub download_speed: String,
    pub dir: String,
    pub error_message: String,
    pub files: Vec<Aria2File>,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Aria2File {
    pub path: String,
    pub length: String,
    pub completed_length: String,
}

#[derive(Debug, Clone, Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct Aria2GlobalStat {
    pub download_speed: String,
    pub upload_speed: String,
    pub num_active: String,
    pub num_waiting: String,
    pub num_stopped: String,
}

impl Aria2GlobalStat {
    pub fn speed(&self) -> u64 {
        parse_u64(&self.download_speed)
    }
    pub fn upload_speed(&self) -> u64 {
        parse_u64(&self.upload_speed)
    }
    pub fn active(&self) -> u32 {
        parse_u64(&self.num_active) as u32
    }
    pub fn waiting(&self) -> u32 {
        parse_u64(&self.num_waiting) as u32
    }
    pub fn stopped(&self) -> u32 {
        parse_u64(&self.num_stopped) as u32
    }
}

impl Aria2Status {
    pub fn total(&self) -> u64 {
        parse_u64(&self.total_length)
    }
    pub fn completed(&self) -> u64 {
        parse_u64(&self.completed_length)
    }
    pub fn speed(&self) -> u64 {
        parse_u64(&self.download_speed)
    }
    /// Full output path, when aria2c already knows it.
    pub fn path(&self) -> Option<&str> {
        self.files
            .iter()
            .map(|f| f.path.as_str())
            .find(|p| !p.is_empty())
    }
    pub fn error(&self) -> Option<String> {
        if self.error_message.is_empty() {
            None
        } else {
            Some(self.error_message.clone())
        }
    }
}

pub fn parse_u64(raw: &str) -> u64 {
    raw.parse().unwrap_or(0)
}

#[derive(Clone)]
pub struct Aria2Rpc {
    http: reqwest::Client,
    endpoint: String,
    secret: String,
}

impl Aria2Rpc {
    pub fn new(port: u16, secret: impl Into<String>) -> Self {
        let http = reqwest::Client::builder()
            .timeout(Duration::from_secs(6))
            // One connection per call: a pooled socket points at a process
            // that a restart has killed, and the first call would fail.
            .pool_max_idle_per_host(0)
            // Localhost only: never route RPC through a system proxy.
            .no_proxy()
            .build()
            .unwrap_or_default();

        Self {
            http,
            endpoint: format!("http://127.0.0.1:{port}/jsonrpc"),
            secret: secret.into(),
        }
    }

    async fn call(&self, method: &str, params: Vec<Value>) -> Result<Value, RpcError> {
        let mut full_params = Vec::with_capacity(params.len() + 1);
        full_params.push(self.token());
        full_params.extend(params);
        self.request(method, Value::Array(full_params)).await
    }

    fn token(&self) -> Value {
        Value::String(format!("token:{}", self.secret))
    }

    /// Sends a fully built `params` array (the token is already placed).
    async fn request(&self, method: &str, params: Value) -> Result<Value, RpcError> {
        let body = json!({
            "jsonrpc": "2.0",
            "id": "siphon",
            "method": method,
            "params": params,
        });

        let response = self
            .http
            .post(&self.endpoint)
            .json(&body)
            .send()
            .await
            .map_err(|e| RpcError::Transport(e.to_string()))?;

        let payload: Value = response
            .json()
            .await
            .map_err(|e| RpcError::Decode(e.to_string()))?;

        if let Some(error) = payload.get("error") {
            let code = error.get("code").and_then(Value::as_i64).unwrap_or(0);
            let message = error
                .get("message")
                .and_then(Value::as_str)
                .unwrap_or("erreur inconnue")
                .to_string();
            return Err(RpcError::Remote { code, message });
        }

        Ok(payload.get("result").cloned().unwrap_or(Value::Null))
    }

    pub async fn global_stat(&self) -> Result<Aria2GlobalStat, RpcError> {
        let result = self.call("aria2.getGlobalStat", vec![]).await?;
        serde_json::from_value(result).map_err(|e| RpcError::Decode(e.to_string()))
    }

    /// Options the running daemon really uses (`aria2.getGlobalOption`).
    pub async fn global_option(&self) -> Result<Value, RpcError> {
        self.call("aria2.getGlobalOption", vec![]).await
    }

    /// Applies engine options on the running daemon (`aria2.changeGlobalOption`).
    pub async fn change_global_option(&self, options: Value) -> Result<(), RpcError> {
        self.call("aria2.changeGlobalOption", vec![options])
            .await
            .map(|_| ())
    }

    /// Asks aria2c to exit on its own. It flushes the transfer control files on
    /// the way out, so a restart costs less progress. Windows has no SIGTERM:
    /// this is the only clean stop there.
    pub async fn shutdown(&self) -> Result<(), RpcError> {
        self.call("aria2.shutdown", vec![]).await.map(|_| ())
    }

    /// Adds one URI. `filename` becomes the aria2c `out` option (the resolver's
    /// filename hint), so the file lands with the right name. With `paused`, the
    /// transfer waits for an explicit `unpause` instead of starting.
    pub async fn add_uri(
        &self,
        url: &str,
        filename: Option<&str>,
        headers: &[(String, String)],
        dir: &str,
        paused: bool,
    ) -> Result<String, RpcError> {
        let mut options = json!({ "dir": dir, "continue": "true" });
        if paused {
            options["pause"] = Value::String("true".to_string());
        }
        if let Some(name) = filename {
            if !name.trim().is_empty() {
                options["out"] = Value::String(name.to_string());
            }
        }
        if !headers.is_empty() {
            let lines: Vec<Value> = headers
                .iter()
                .map(|(name, value)| Value::String(format!("{name}: {value}")))
                .collect();
            options["header"] = Value::Array(lines);
        }

        let result = self
            .call("aria2.addUri", vec![json!([url]), options])
            .await?;

        result
            .as_str()
            .map(str::to_string)
            .ok_or_else(|| RpcError::Decode("gid manquant dans la réponse".to_string()))
    }

    /// One HTTP round-trip for the whole queue (`system.multicall`).
    /// Returns one entry per gid, `None` when aria2c no longer knows the gid.
    pub async fn tell_status_multi(
        &self,
        gids: &[String],
    ) -> Result<Vec<Option<Aria2Status>>, RpcError> {
        if gids.is_empty() {
            return Ok(Vec::new());
        }

        // aria2 requires the RPC token inside every sub-call of a multicall,
        // not as the first element of the outer params array.
        let calls: Vec<Value> = gids
            .iter()
            .map(|gid| {
                json!({
                    "methodName": "aria2.tellStatus",
                    "params": [self.token(), gid, STATUS_KEYS],
                })
            })
            .collect();

        let result = self
            .request("system.multicall", json!([calls]))
            .await?;

        let entries = result.as_array().cloned().unwrap_or_default();
        let mut out: Vec<Option<Aria2Status>> = Vec::with_capacity(gids.len());
        for entry in entries {
            let parsed = entry
                .as_array()
                .and_then(|values| values.first())
                .and_then(|value| serde_json::from_value::<Aria2Status>(value.clone()).ok());
            out.push(parsed);
        }
        while out.len() < gids.len() {
            out.push(None);
        }
        out.truncate(gids.len());
        Ok(out)
    }

    pub async fn force_pause(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.forcePause", vec![json!(gid)]).await.map(|_| ())
    }

    pub async fn unpause(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.unpause", vec![json!(gid)]).await.map(|_| ())
    }

    /// Stops the transfer, but aria2c keeps a stopped result entry for the gid.
    pub async fn force_remove(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.forceRemove", vec![json!(gid)])
            .await
            .map(|_| ())
    }

    /// Forgets a stopped result entry (a failed or removed transfer).
    pub async fn remove_download_result(&self, gid: &str) -> Result<(), RpcError> {
        self.call("aria2.removeDownloadResult", vec![json!(gid)])
            .await
            .map(|_| ())
    }

    /// Removes the transfer and its result entry from aria2c.
    pub async fn remove(&self, gid: &str) -> Result<(), RpcError> {
        // Errors are expected for already-finished entries, so both calls are
        // best-effort: what matters is that aria2c forgets the gid.
        let _ = self.force_remove(gid).await;
        let _ = self.remove_download_result(gid).await;
        Ok(())
    }

}

/// Convenience: gid -> status map.
impl Aria2Rpc {
    #[allow(dead_code)]
    pub async fn tell_status_map(
        &self,
        gids: &[String],
    ) -> Result<HashMap<String, Aria2Status>, RpcError> {
        let entries = self.tell_status_multi(gids).await?;
        let mut map = HashMap::new();
        for (gid, entry) in gids.iter().zip(entries) {
            if let Some(status) = entry {
                map.insert(gid.clone(), status);
            }
        }
        Ok(map)
    }
}
