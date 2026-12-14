//! HTTP: the JSON API, login, downloads and the web app itself.

use std::path::PathBuf;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use hmac::{Hmac, Mac};
use include_dir::{include_dir, Dir};
use regex::Regex;
use serde_json::{json, Value};
use sha2::Sha256;
use zb_httpd::{Handler, Request, Response};

use crate::export::{export_markdown, export_zip, local_now, trip_csv, trip_csv_name};
use crate::store::{ascii_name, Store, CATEGORIES};
use crate::{num, ApiError, ApiResult, APP_ID, MAX_JSON, MAX_UPLOAD, VERSION};

/// The web app, built into the binary.
pub static WEB: Dir<'_> = include_dir!("$CARGO_MANIFEST_DIR/../web");

pub struct App {
    pub store: Store,
    /// Serve the web app from here instead of the built-in copy (OBIDII_WEB).
    pub web_dir: Option<PathBuf>,
    pub password: String,
    token: String,
    fail_times: Mutex<Vec<Instant>>,
    cookie_re: Regex,
}

impl App {
    pub fn new(store: Store, web_dir: Option<PathBuf>, password: &str) -> Arc<App> {
        let token = if password.is_empty() {
            String::new()
        } else {
            let mut mac = Hmac::<Sha256>::new_from_slice(&store.secret).expect("hmac key");
            mac.update(format!("login:{password}").as_bytes());
            mac.finalize().into_bytes().iter().map(|b| format!("{b:02x}")).collect()
        };
        Arc::new(App {
            store,
            web_dir,
            password: password.to_string(),
            token,
            fail_times: Mutex::new(Vec::new()),
            cookie_re: Regex::new(r"(?:^|;\s*)obidii=([0-9a-f]{64})").unwrap(),
        })
    }

    pub fn handler(self: &Arc<Self>) -> Handler {
        let app = self.clone();
        Arc::new(move |req: Request| app.route(&req))
    }

    fn authed(&self, req: &Request) -> bool {
        if self.password.is_empty() {
            return true;
        }
        let cookie = req.header("Cookie").unwrap_or("");
        self.cookie_re.captures(cookie).is_some_and(|c| ct_eq(c[1].as_bytes(), self.token.as_bytes()))
    }

    fn https(req: &Request) -> bool {
        req.tls || req.header("X-Forwarded-Proto") == Some("https")
    }

    fn base_url(req: &Request) -> String {
        format!("{}://{}", if Self::https(req) { "https" } else { "http" }, req.header("Host").unwrap_or("localhost"))
    }

    pub fn route(&self, req: &Request) -> Response {
        let path = req.path().to_string();
        let result = if let Some(p) = path.strip_prefix("/api/") {
            if matches!(req.method.as_str(), "POST" | "PUT" | "DELETE") {
                if let Some(origin) = req.header("Origin") {
                    if netloc(origin) != req.header("Host").unwrap_or("") {
                        return api_error(&ApiError::new(403, "Cross-site request blocked"));
                    }
                }
            }
            self.api(req, p)
        } else if req.method != "GET" && req.method != "HEAD" {
            Err(ApiError::new(405, "Method not allowed"))
        } else {
            self.static_file(&path)
        };
        match result {
            Ok(r) => r,
            Err(e) if path.starts_with("/api/") => api_error(&e),
            Err(e) => send_bytes(e.status, e.message.into_bytes(), "text/plain; charset=utf-8"),
        }
    }

    fn static_file(&self, path: &str) -> ApiResult<Response> {
        let path = if path.is_empty() || path == "/" { "/index.html" } else { path };
        let rel = zb_httpd::percent_decode(path).trim_start_matches('/').to_string();
        let safe = !rel.split('/').any(|seg| seg == ".." || seg.is_empty() || seg.contains('\\'));
        let mut found = if safe { self.read_web(&rel) } else { None };
        let mut name = rel.clone();
        if found.is_none() {
            let last = rel.rsplit('/').next().unwrap_or("");
            if !last.contains('.') {
                // client-side route: serve the app
                found = self.read_web("index.html");
                name = "index.html".into();
            } else {
                return Err(ApiError::new(404, "Not found"));
            }
        }
        let body = found.ok_or_else(|| ApiError::new(404, "Not found"))?;
        let ext = name.rsplit('.').next().unwrap_or("").to_lowercase();
        let mut ctype = mime_for(&ext).to_string();
        if ctype.starts_with("text/") || ctype == "application/javascript" || ctype == "application/json" {
            ctype.push_str("; charset=utf-8");
        }
        let cache = if ["html", "js", "css", "webmanifest"].contains(&ext.as_str()) { "no-cache" } else { "max-age=86400" };
        let mut r = send_bytes(200, body, &ctype).header("Cache-Control", cache);
        if name.rsplit('/').next() == Some("sw.js") {
            r = r.header("Service-Worker-Allowed", "/");
        }
        Ok(r)
    }

    fn read_web(&self, rel: &str) -> Option<Vec<u8>> {
        match &self.web_dir {
            Some(dir) => {
                let target = dir.join(rel).canonicalize().ok()?;
                let root = dir.canonicalize().ok()?;
                (target.starts_with(&root) && target.is_file()).then(|| std::fs::read(&target).ok()).flatten()
            }
            None => WEB.get_file(rel).map(|f| f.contents().to_vec()),
        }
    }

    fn body_json(req: &Request) -> ApiResult<Value> {
        if req.body.len() > MAX_JSON {
            return Err(ApiError::new(413, format!("Too big (max {} MB)", MAX_JSON / (1024 * 1024))));
        }
        if req.body.is_empty() {
            return Ok(json!({}));
        }
        serde_json::from_slice(&req.body).map_err(|_| ApiError::new(400, "Invalid JSON"))
    }

    fn api(&self, req: &Request, p: &str) -> ApiResult<Response> {
        let m = req.method.as_str();
        let get = m == "GET" || m == "HEAD";
        let qs = req.query();
        let q = |k: &str| qs.get(k).cloned().unwrap_or_default();
        let store = &self.store;

        if p == "status" && get {
            return Ok(json_resp(&json!({
                "app": APP_ID, "version": VERSION, "auth": !self.password.is_empty(), "authed": self.authed(req),
                "categories": CATEGORIES, "https": Self::https(req),
            })));
        }
        if p == "login" && m == "POST" {
            if self.password.is_empty() {
                return Ok(json_resp(&json!({"ok": true})));
            }
            let now = Instant::now();
            {
                let mut ft = self.fail_times.lock().unwrap();
                ft.retain(|t| now.duration_since(*t).as_secs() < 60);
                if ft.len() >= 10 {
                    return Err(ApiError::new(429, "Too many tries. Wait a minute."));
                }
            }
            let b = Self::body_json(req)?;
            let given = b.get("password").and_then(Value::as_str).unwrap_or("");
            if !ct_eq(given.as_bytes(), self.password.as_bytes()) {
                self.fail_times.lock().unwrap().push(now);
                return Err(ApiError::new(401, "Wrong password"));
            }
            let secure = if req.tls { "; Secure" } else { "" };
            return Ok(json_resp(&json!({"ok": true}))
                .header("Set-Cookie", format!("obidii={}; Path=/; HttpOnly; SameSite=Lax; Max-Age=31536000{secure}", self.token)));
        }
        if p == "logout" && m == "POST" {
            return Ok(json_resp(&json!({"ok": true})).header("Set-Cookie", "obidii=; Path=/; Max-Age=0"));
        }
        if !self.authed(req) {
            return Err(ApiError::new(401, "Login required"));
        }

        let parts: Vec<&str> = p.trim_matches('/').split('/').collect();
        let first = parts[0];
        match (first, parts.len(), m) {
            // settings
            ("settings", 1, "GET") => return Ok(json_resp(&json!(store.settings()?))),
            ("settings", 1, "PUT") => return Ok(json_resp(&json!(store.put_settings(&Self::body_json(req)?)?))),
            // records
            ("records", 1, "GET") => return Ok(json_resp(&json!(store.list_records(&q("q"), &q("category"))?))),
            ("records", 1, "POST") => return Ok(json_status(201, &json!(store.save_record(&Self::body_json(req)?, None)?))),
            ("records", 2, _) => {
                let rid = int_or_404(parts[1])?;
                match m {
                    "GET" | "HEAD" => return Ok(json_resp(&json!(store.get_record(rid)?))),
                    "PUT" => return Ok(json_resp(&json!(store.save_record(&Self::body_json(req)?, Some(rid))?))),
                    "DELETE" => {
                        store.delete_record(rid)?;
                        return Ok(json_resp(&json!({"ok": true})));
                    }
                    _ => {}
                }
            }
            ("records", 3, "POST") if parts[2] == "receipts" => {
                let rid = int_or_404(parts[1])?;
                if req.body.len() > MAX_UPLOAD {
                    return Err(ApiError::new(413, format!("Too big (max {} MB)", MAX_UPLOAD / (1024 * 1024))));
                }
                let name = qs
                    .get("filename")
                    .cloned()
                    .filter(|s| !s.is_empty())
                    .or_else(|| req.header("X-Filename").map(str::to_string))
                    .unwrap_or_else(|| "receipt".into());
                let rc = store.add_receipt(rid, &name, req.header("Content-Type").unwrap_or(""), &req.body)?;
                return Ok(json_status(201, &rc));
            }
            // receipts
            ("receipts", n, _) if n >= 2 => {
                let rcid = int_or_404(parts[1])?;
                if get {
                    let (row, path) = store.receipt(rcid)?;
                    let disp = if qs.get("download").is_some_and(|v| !v.is_empty()) { "attachment" } else { "inline" };
                    let fname = row["filename"].as_str().unwrap_or("receipt");
                    return Ok(send_bytes(200, std::fs::read(path)?, row["mime"].as_str().unwrap_or("application/octet-stream"))
                        .header("Cache-Control", "private, max-age=86400")
                        .header(
                            "Content-Disposition",
                            format!("{disp}; filename=\"{}\"; filename*=UTF-8''{}", ascii_name(fname), zb_httpd::percent_encode(fname)),
                        )
                        .header("Content-Security-Policy", "default-src 'none'; img-src 'self'; style-src 'unsafe-inline'; sandbox"));
                }
                if m == "DELETE" {
                    store.delete_receipt(rcid)?;
                    return Ok(json_resp(&json!({"ok": true})));
                }
            }
            // exports
            ("export.md", 1, _) if get => {
                let tzo = num(&json!(q("tzo"))).unwrap_or(0.0) as i64;
                let md = export_markdown(store, &Self::base_url(req), false, tzo)?;
                let stamp = local_now(tzo).format("%Y-%m-%d");
                return Ok(send_bytes(200, md.into_bytes(), "text/markdown; charset=utf-8")
                    .header("Content-Disposition", format!("attachment; filename=\"0BIDII-maintenance-log-{stamp}.md\""))
                    .header("Cache-Control", "no-store"));
            }
            ("export.zip", 1, _) if get => {
                let tzo = num(&json!(q("tzo"))).unwrap_or(0.0) as i64;
                let stamp = local_now(tzo).format("%Y-%m-%d");
                return Ok(send_bytes(200, export_zip(store, tzo)?, "application/zip")
                    .header("Content-Disposition", format!("attachment; filename=\"0BIDII-maintenance-log-{stamp}.zip\""))
                    .header("Cache-Control", "no-store"));
            }
            // link / telemetry
            ("link", 1, "GET") => return Ok(json_resp(&store.link()?)),
            ("snapshot", 1, "POST") => return Ok(json_resp(&store.update_snapshot(&Self::body_json(req)?)?)),
            ("telemetry", 1, "POST") => return Ok(json_resp(&store.ingest(&Self::body_json(req)?)?)),
            ("trips", 1, "GET") => {
                let limit = num(&json!(q("limit"))).filter(|l| *l != 0.0).unwrap_or(100.0) as i64;
                return Ok(json_resp(&json!(store.trips(limit)?)));
            }
            ("trips", 2, _) => {
                let tid = int_or_404(parts[1])?;
                match m {
                    "DELETE" => {
                        store.delete_trip(tid)?;
                        return Ok(json_resp(&json!({"ok": true})));
                    }
                    "GET" => return Ok(json_resp(&json!(store.trip_samples(tid)?))),
                    _ => {}
                }
            }
            ("trips", 3, _) if parts[2] == "csv" && get => {
                let tid = int_or_404(parts[1])?;
                let tzo = num(&json!(q("tzo"))).unwrap_or(0.0) as i64;
                let samples = store.trip_samples(tid)?;
                let name = trip_csv_name(&samples, tid, tzo);
                return Ok(send_bytes(200, trip_csv(&samples), "text/csv; charset=utf-8")
                    .header("Content-Disposition", format!("attachment; filename=\"{name}\"")));
            }
            ("dtc", 1, "GET") => {
                let limit = num(&json!(q("limit"))).filter(|l| *l != 0.0).unwrap_or(50.0) as i64;
                return Ok(json_resp(&json!(store.dtc_events(limit)?)));
            }
            ("dtc", 1, "POST") => return Ok(json_status(201, &store.add_dtc_event(&Self::body_json(req)?)?)),
            ("hunt", 1, "GET") => return Ok(json_resp(&store.hunt()?)),
            ("hunt", 1, "PUT") => return Ok(json_resp(&store.put_hunt(&Self::body_json(req)?)?)),
            ("hunt", 2, _) if parts[1] == "samples" => match m {
                "GET" => return Ok(json_resp(&json!(store.hunt_samples()))),
                "POST" => return Ok(json_resp(&store.add_hunt_samples(&Self::body_json(req)?)?)),
                "DELETE" => {
                    store.clear_hunt_samples();
                    return Ok(json_resp(&json!({"ok": true})));
                }
                _ => {}
            },
            _ => {}
        }
        Err(ApiError::new(404, "Unknown API route"))
    }
}

/// `urlparse(origin).netloc`
fn netloc(origin: &str) -> &str {
    let rest = origin.split_once("://").map(|(_, r)| r).unwrap_or("");
    rest.split(['/', '?', '#']).next().unwrap_or("")
}

fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    a.len() == b.len() && a.iter().zip(b).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

fn int_or_404(s: &str) -> ApiResult<i64> {
    if s.is_empty() || !s.bytes().all(|b| b.is_ascii_digit()) {
        return Err(ApiError::new(404, "Not found"));
    }
    s.parse().map_err(|_| ApiError::new(404, "Not found"))
}

fn send_bytes(status: u16, data: Vec<u8>, ctype: &str) -> Response {
    Response::new(status, ctype, data).header("X-Content-Type-Options", "nosniff").header("Referrer-Policy", "same-origin")
}

fn json_status(status: u16, v: &Value) -> Response {
    send_bytes(status, v.to_string().into_bytes(), "application/json").header("Cache-Control", "no-store")
}

fn json_resp(v: &Value) -> Response {
    json_status(200, v)
}

fn api_error(e: &ApiError) -> Response {
    json_status(e.status, &json!({"error": e.message}))
}

pub fn mime_for(ext: &str) -> &'static str {
    match ext {
        "html" | "htm" => "text/html",
        "js" | "mjs" => "text/javascript",
        "css" => "text/css",
        "json" => "application/json",
        "webmanifest" => "application/manifest+json",
        "png" => "image/png",
        "jpg" | "jpeg" => "image/jpeg",
        "gif" => "image/gif",
        "webp" => "image/webp",
        "svg" => "image/svg+xml",
        "ico" => "image/vnd.microsoft.icon",
        "txt" | "md" => "text/plain",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "pdf" => "application/pdf",
        _ => "application/octet-stream",
    }
}
