//! `0bidii-zima`: the ZimaOS server. `0bidii-zima healthcheck` is for Docker's HEALTHCHECK.

use std::io::{Read, Write};
use std::net::TcpStream;
use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use obidii_zima::store::Store;
use obidii_zima::web::App;
use obidii_zima::VERSION;
use zb_httpd::Options;

fn env(name: &str, default: &str) -> String {
    std::env::var(name).ok().filter(|v| !v.is_empty()).unwrap_or_else(|| default.to_string())
}

fn log(msg: &str) {
    eprintln!("{} INFO {msg}", chrono::Local::now().format("%Y-%m-%d %H:%M:%S"));
}

fn healthcheck() -> i32 {
    let port: u16 = env("OBIDII_PORT", "8780").parse().unwrap_or(8780);
    let ok = (|| -> std::io::Result<bool> {
        let mut s = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), Duration::from_secs(3))?;
        s.set_read_timeout(Some(Duration::from_secs(3)))?;
        s.write_all(b"GET /api/status HTTP/1.1\r\nHost: 127.0.0.1\r\nConnection: close\r\n\r\n")?;
        let mut out = String::new();
        s.read_to_string(&mut out)?;
        Ok(out.starts_with("HTTP/1.1 200") && out.contains("\"0bidii\""))
    })()
    .unwrap_or(false);
    if ok {
        0
    } else {
        1
    }
}

fn tls_config(cert: &PathBuf, key: &PathBuf) -> Result<Arc<rustls::ServerConfig>, String> {
    use rustls_pki_types::pem::PemObject;
    use rustls_pki_types::{CertificateDer, PrivateKeyDer};
    let certs: Vec<CertificateDer<'static>> =
        CertificateDer::pem_file_iter(cert).map_err(|e| e.to_string())?.collect::<Result<_, _>>().map_err(|e| e.to_string())?;
    let key = PrivateKeyDer::from_pem_file(key).map_err(|e| e.to_string())?;
    let cfg = rustls::ServerConfig::builder_with_provider(Arc::new(rustls::crypto::ring::default_provider()))
        .with_safe_default_protocol_versions()
        .map_err(|e| e.to_string())?
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .map_err(|e| e.to_string())?;
    Ok(Arc::new(cfg))
}

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("healthcheck") => std::process::exit(healthcheck()),
        Some("--version" | "-V") => {
            println!("0bidii-zima {VERSION}");
            return;
        }
        Some("--help" | "-h") => {
            println!("0bidii-zima {VERSION}: 0BIDII on ZimaOS.\n\nEnv: OBIDII_PORT (8780), OBIDII_TLS_PORT (8781), OBIDII_DATA (/data), OBIDII_WEB, OBIDII_PASSWORD\nSubcommands: healthcheck");
            return;
        }
        _ => {}
    }
    let data_dir = PathBuf::from(env("OBIDII_DATA", "/data"));
    let web_dir = std::env::var("OBIDII_WEB").ok().filter(|v| !v.is_empty()).map(PathBuf::from);
    let port: u16 = env("OBIDII_PORT", "8780").parse().unwrap_or(8780);
    let tls_port: u16 = env("OBIDII_TLS_PORT", "8781").parse().unwrap_or(8781);
    let password = std::env::var("OBIDII_PASSWORD").unwrap_or_default();
    if let Err(e) = std::fs::create_dir_all(&data_dir) {
        eprintln!("0bidii: can't create {}: {e}", data_dir.display());
        std::process::exit(1);
    }
    let store = match Store::open(&data_dir) {
        Ok(s) => s,
        Err(e) => {
            eprintln!("0bidii: can't open the database in {}: {e}", data_dir.display());
            std::process::exit(1);
        }
    };
    let app = App::new(store, web_dir, &password);
    let opts =
        Options { max_body: obidii_zima::MAX_UPLOAD, keep_alive: true, server_name: format!("0BIDII/{VERSION}"), ..Default::default() };
    let _http = match zb_httpd::serve(("0.0.0.0", port), app.handler(), opts.clone()) {
        Ok(h) => h,
        Err(e) => {
            eprintln!("0bidii: can't listen on port {port}: {e}");
            std::process::exit(1);
        }
    };
    log(&format!(
        "0BIDII {VERSION} on http://0.0.0.0:{port}  (data: {}){}",
        data_dir.display(),
        if password.is_empty() { "" } else { "  [password on]" }
    ));
    let (cert, key) = (data_dir.join("tls/cert.pem"), data_dir.join("tls/key.pem"));
    let mut _https = None;
    if cert.is_file() && key.is_file() {
        match tls_config(&cert, &key).and_then(|cfg| {
            zb_httpd::serve(("0.0.0.0", tls_port), app.handler(), Options { tls: Some(cfg), ..opts.clone() }).map_err(|e| e.to_string())
        }) {
            Ok(h) => {
                log(&format!("HTTPS on https://0.0.0.0:{tls_port} (cert: {})", cert.display()));
                _https = Some(h);
            }
            Err(e) => eprintln!("0bidii: TLS cert found but could not start HTTPS: {e}"),
        }
    }
    loop {
        std::thread::park();
    }
}
