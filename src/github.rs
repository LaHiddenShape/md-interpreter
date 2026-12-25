//! Reads the notes repository through the GitHub API.
//!
//! Three calls are enough for the whole site: the list of files (REST), the raw
//! content of one file (REST), and the text and last commit date of many notes
//! at once (GraphQL, used by the index pages).

use std::env;
use std::sync::OnceLock;
use std::time::Duration;

use serde_json::Value;
use ureq::config::RedirectAuthHeaders;
use ureq::http::Response;
use ureq::{Agent, Body};

const API: &str = "https://api.github.com";
const TOKEN_ENV: &str = "GITHUB_TOKEN";
const REPO_ENV: &str = "NOTES_REPO";
/// A Vercel function cannot return more than 4.5 MB.
const MAX_BODY: u64 = 4 * 1024 * 1024;

pub struct GitHub {
    token: String,
    owner: String,
    name: String,
}

/// One HTTP client for the life of the process, so connections are reused
/// from one request to the next.
fn agent() -> &'static Agent {
    static AGENT: OnceLock<Agent> = OnceLock::new();
    AGENT.get_or_init(|| {
        Agent::config_builder()
            .timeout_global(Some(Duration::from_secs(10)))
            .http_status_as_error(false)
            // GitHub redirects renamed owners and repositories within
            // api.github.com: keep the token there, never on another host.
            .redirect_auth_headers(RedirectAuthHeaders::SameHost)
            .build()
            .into()
    })
}

impl GitHub {
    /// Reads the token and the repository name from the environment.
    pub fn from_env() -> Result<Self, String> {
        let var = |key: &str| {
            env::var(key)
                .ok()
                // Quotes pasted along with the value are not part of it.
                .map(|v| v.trim().trim_matches(['"', '\'']).trim().to_string())
                .filter(|v| !v.is_empty())
                .ok_or(format!("{key} is not set"))
        };
        let token = var(TOKEN_ENV)?;
        let repo = var(REPO_ENV)?;
        let (owner, name) = repo
            .split_once('/')
            .filter(|(o, n)| !o.is_empty() && !n.is_empty() && !n.contains('/'))
            .ok_or(format!("{REPO_ENV} must be owner/name"))?;
        Ok(GitHub {
            token,
            owner: owner.to_string(),
            name: name.to_string(),
        })
    }

    /// Paths of every file on the default branch.
    pub fn tree(&self) -> Result<Vec<String>, String> {
        let url = format!(
            "{API}/repos/{}/{}/git/trees/HEAD?recursive=1",
            self.owner, self.name
        );
        let body = self.get(&url, "application/vnd.github+json")?.ok_or_else(|| {
            format!(
                "{REPO_ENV}={}/{}: repository not found, or the token cannot read it",
                self.owner, self.name
            )
        })?;
        let tree: Value = serde_json::from_slice(&body).map_err(|e| format!("tree: {e}"))?;
        if tree["truncated"] == true {
            eprintln!("warning: the repository is too large, some files are missing");
        }
        Ok(tree["tree"]
            .as_array()
            .into_iter()
            .flatten()
            .filter(|entry| entry["type"] == "blob")
            .filter_map(|entry| entry["path"].as_str().map(str::to_string))
            .collect())
    }

    /// Raw content of a file; `None` if it does not exist.
    pub fn file(&self, path: &str) -> Result<Option<Vec<u8>>, String> {
        let url = format!(
            "{API}/repos/{}/{}/contents/{}",
            self.owner,
            self.name,
            crate::url_encode(path)
        );
        self.get(&url, "application/vnd.github.raw+json")
    }

    /// Text and last commit date (ISO 8601) of each note, in a single query.
    pub fn notes(&self, paths: &[&str]) -> Result<Vec<(String, String)>, String> {
        if paths.is_empty() {
            return Ok(Vec::new());
        }
        // A JSON string is also a valid GraphQL string literal.
        let lit = |s: &str| Value::from(s).to_string();
        let mut texts = String::new();
        let mut dates = String::new();
        for (i, path) in paths.iter().enumerate() {
            texts += &format!(
                "t{i}: object(expression: {}) {{ ... on Blob {{ text }} }}\n",
                lit(&format!("HEAD:{path}"))
            );
            dates += &format!(
                "d{i}: history(first: 1, path: {}) {{ nodes {{ committedDate }} }}\n",
                lit(path)
            );
        }
        let query = format!(
            "query {{ repository(owner: {}, name: {}) {{\n{texts}\
             defaultBranchRef {{ target {{ ... on Commit {{\n{dates}}} }} }} }} }}",
            lit(&self.owner),
            lit(&self.name)
        );
        let payload = serde_json::json!({ "query": query }).to_string();
        let response = self
            .request(agent().post(format!("{API}/graphql")), "application/json")
            .send(&payload)
            .map_err(|e| format!("GraphQL: {e}"))?;
        let body = read(response, "GraphQL")?.ok_or("GraphQL: not found")?;
        let reply: Value = serde_json::from_slice(&body).map_err(|e| format!("GraphQL: {e}"))?;
        if let Some(errors) = reply["errors"].as_array() {
            let messages: Vec<&str> = errors.iter().filter_map(|e| e["message"].as_str()).collect();
            return Err(format!("GraphQL: {}", messages.join("; ")));
        }
        let repo = &reply["data"]["repository"];
        let commit = &repo["defaultBranchRef"]["target"];
        Ok((0..paths.len())
            .map(|i| {
                let text = repo[format!("t{i}")]["text"].as_str().unwrap_or("");
                let date = commit[format!("d{i}")]["nodes"][0]["committedDate"]
                    .as_str()
                    .unwrap_or("");
                (text.to_string(), date.to_string())
            })
            .collect())
    }

    fn get(&self, url: &str, accept: &str) -> Result<Option<Vec<u8>>, String> {
        let response = self
            .request(agent().get(url), accept)
            .call()
            .map_err(|e| format!("{url}: {e}"))?;
        read(response, url)
    }

    fn request<B>(&self, req: ureq::RequestBuilder<B>, accept: &str) -> ureq::RequestBuilder<B> {
        req.header("Accept", accept)
            .header("Authorization", format!("Bearer {}", self.token))
            .header("User-Agent", "md-interpreter")
            .header("X-GitHub-Api-Version", "2022-11-28")
    }
}

/// Body of a successful response, `None` on 404, an error otherwise.
fn read(mut response: Response<Body>, what: &str) -> Result<Option<Vec<u8>>, String> {
    let status = response.status().as_u16();
    let body = response
        .body_mut()
        .with_config()
        .limit(MAX_BODY)
        .read_to_vec()
        .map_err(|e| format!("{what}: {e}"))?;
    match status {
        200 => Ok(Some(body)),
        404 => Ok(None),
        _ => {
            let detail: String = String::from_utf8_lossy(&body).chars().take(200).collect();
            Err(format!("{what}: HTTP {status}: {detail}"))
        }
    }
}
