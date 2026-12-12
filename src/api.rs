//! Client configuration and the search call to the Server's HTTP API.

use std::path::PathBuf;

use anyhow::Context as _;
use serde_json::Value;

/// Where the CLI keeps `url` and `token` (owner-only file).
pub(crate) fn config_path() -> anyhow::Result<PathBuf> {
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .or_else(|| std::env::var_os("APPDATA").map(PathBuf::from))
        .or_else(|| std::env::var_os("HOME").map(|h| PathBuf::from(h).join(".config")))
        .context("no config folder (set XDG_CONFIG_HOME or HOME)")?;
    Ok(base.join("findex").join("cli.conf"))
}

/// Server URL and API Token: from `FINDEX_URL`/`FINDEX_TOKEN`, else the config file.
pub(crate) struct Client {
    url: String,
    token: String,
}

fn parse_conf(text: &str) -> (Option<String>, Option<String>) {
    let mut url = None;
    let mut token = None;
    for line in text.lines() {
        match line.split_once('=') {
            Some(("url", v)) => url = Some(v.trim().to_owned()),
            Some(("token", v)) => token = Some(v.trim().to_owned()),
            _ => {}
        }
    }
    (url, token)
}

impl Client {
    pub(crate) fn load() -> anyhow::Result<Self> {
        let file = config_path()
            .ok()
            .and_then(|p| std::fs::read_to_string(p).ok())
            .unwrap_or_default();
        let (file_url, file_token) = parse_conf(&file);
        let url = std::env::var("FINDEX_URL").ok().or(file_url);
        let token = std::env::var("FINDEX_TOKEN").ok().or(file_token);
        match (url, token) {
            (Some(url), Some(token)) => Ok(Self {
                url: url.trim_end_matches('/').to_owned(),
                token,
            }),
            _ => anyhow::bail!(
                "not logged in: run `findex login <server-url> <api-token>` (or set FINDEX_URL and FINDEX_TOKEN)"
            ),
        }
    }

    /// Saves URL and token to the config file, readable only by the owner.
    pub(crate) fn save(url: &str, token: &str) -> anyhow::Result<PathBuf> {
        let path = config_path()?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir)?;
        }
        let text = format!("url={url}\ntoken={token}\n");
        #[cfg(unix)]
        {
            use std::io::Write as _;
            use std::os::unix::fs::OpenOptionsExt as _;
            let mut f = std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(true)
                .mode(0o600)
                .open(&path)?;
            f.write_all(text.as_bytes())?;
        }
        #[cfg(not(unix))]
        std::fs::write(&path, text)?;
        Ok(path)
    }

    /// One search page: `(total, full paths)`.
    pub(crate) fn search(&self, req: &Search) -> anyhow::Result<(u64, Vec<String>)> {
        let (total, results) = self.search_raw(req)?;
        Ok((total, results.iter().map(full_path).collect()))
    }

    /// One search page as the Server sends it: `(total, results)`.
    pub(crate) fn search_raw(&self, req: &Search) -> anyhow::Result<(u64, Vec<Value>)> {
        let mut resp = ureq::get(&format!("{}/api/v1/search", self.url))
            .header("Authorization", &format!("Bearer {}", self.token))
            .query("q", &req.text)
            .query("sort", req.sort)
            .query("desc", if req.descending { "1" } else { "0" })
            .query("count", req.count.to_string())
            .call()
            .map_err(|e| match e {
                ureq::Error::StatusCode(401) => anyhow::anyhow!("the server rejected the API token (401); run `findex login` again"),
                ureq::Error::StatusCode(403) => anyhow::anyhow!("the server refused this host name (403); add it to FINDEX_ALLOWED_HOSTS on the server"),
                other => anyhow::anyhow!("search request failed: {other}"),
            })?;
        let body: Value = serde_json::from_str(&resp.body_mut().read_to_string()?)?;
        let total = body["total"].as_u64().unwrap_or(0);
        let results = body["results"].as_array().cloned().unwrap_or_default();
        Ok((total, results))
    }

    /// `GET /api/v1/<path>` as JSON.
    pub(crate) fn get_json(&self, path: &str) -> anyhow::Result<Value> {
        let mut resp = ureq::get(&format!("{}/api/v1/{path}", self.url))
            .header("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(|e| request_error(&e, path))?;
        Ok(serde_json::from_str(&resp.body_mut().read_to_string()?)?)
    }

    /// Downloads a Result's File from its Device into `dest`.
    pub(crate) fn download(&self, result: &Value, dest: &std::path::Path) -> anyhow::Result<u64> {
        let id: Vec<i64> = result["id"]
            .as_array()
            .map(|a| a.iter().filter_map(Value::as_i64).collect())
            .unwrap_or_default();
        let [d, v, l] = id.as_slice() else {
            anyhow::bail!("this Result has no id");
        };
        let path = format!("entries/{d}/{v}/{l}/content?download=1");
        let mut resp = ureq::get(&format!("{}/api/v1/{path}", self.url))
            .header("Authorization", &format!("Bearer {}", self.token))
            .call()
            .map_err(|e| request_error(&e, "the file"))?;
        let mut f = std::fs::File::create(dest)?;
        Ok(std::io::copy(&mut resp.body_mut().as_reader(), &mut f)?)
    }

    /// Asks the Server for an API Token with a user name and password, and saves it.
    pub(crate) fn login(url: &str, user: &str, password: &str) -> anyhow::Result<PathBuf> {
        let url = url.trim_end_matches('/');
        let host = std::env::var("HOSTNAME")
            .or_else(|_| std::env::var("COMPUTERNAME"))
            .unwrap_or_default();
        let mut resp = ureq::post(&format!("{url}/api/v1/tokens"))
            .header("Content-Type", "application/json")
            .send(serde_json::json!({ "user": user, "password": password, "name": format!("CLI {host}").trim() }).to_string())
            .map_err(|e| match e {
                ureq::Error::StatusCode(401) => anyhow::anyhow!("wrong user name or password"),
                ureq::Error::StatusCode(429) => anyhow::anyhow!("too many logins; try again in an hour"),
                other => anyhow::anyhow!("login failed: {other}"),
            })?;
        let body: Value = serde_json::from_str(&resp.body_mut().read_to_string()?)?;
        let token = body["token"].as_str().context("the server sent no token")?;
        Self::save(url, token)
    }
}

fn request_error(e: &ureq::Error, what: &str) -> anyhow::Error {
    match e {
        ureq::Error::StatusCode(401) => {
            anyhow::anyhow!("the server rejected the API token (401); run `findex login` again")
        }
        ureq::Error::StatusCode(403) => anyhow::anyhow!("the server refused {what} (403)"),
        ureq::Error::StatusCode(404) => anyhow::anyhow!("{what}: not found (404)"),
        ureq::Error::StatusCode(409) => anyhow::anyhow!(
            "{what} changed since it was indexed (409); try again after the next sync"
        ),
        ureq::Error::StatusCode(503) => anyhow::anyhow!("{what}: its device is offline (503)"),
        other => anyhow::anyhow!("request for {what} failed: {other}"),
    }
}

pub(crate) fn full_path(r: &Value) -> String {
    let parent = r["parent_path"].as_str().unwrap_or_default();
    let name = r["name"].as_str().unwrap_or_default();
    let sep = if parent.contains('\\') { '\\' } else { '/' };
    if parent.is_empty() {
        name.to_owned()
    } else if parent.ends_with(['/', '\\']) {
        format!("{parent}{name}")
    } else {
        format!("{parent}{sep}{name}")
    }
}

/// A search request as the tool front-ends build it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Search {
    pub(crate) text: String,
    pub(crate) sort: &'static str,
    pub(crate) descending: bool,
    pub(crate) count: usize,
}

impl Default for Search {
    fn default() -> Self {
        Self {
            text: String::new(),
            sort: "name",
            descending: false,
            count: 1000,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn conf_and_paths() {
        assert_eq!(
            parse_conf("url=https://x\ntoken= fdx_1 \n#x"),
            (Some("https://x".into()), Some("fdx_1".into()))
        );
        let r = serde_json::json!({ "parent_path": r"C:\Users", "name": "a.txt" });
        assert_eq!(full_path(&r), r"C:\Users\a.txt");
        assert_eq!(
            full_path(&serde_json::json!({ "parent_path": "/home", "name": "b" })),
            "/home/b"
        );
        assert_eq!(
            full_path(&serde_json::json!({ "parent_path": "/", "name": "usr" })),
            "/usr"
        );
        let r = serde_json::json!({ "parent_path": r"C:\", "name": "a.txt" });
        assert_eq!(full_path(&r), r"C:\a.txt");
    }
}
