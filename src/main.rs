use mod2026::lab::{Command, Lab};
use std::{
    fs::OpenOptions,
    path::PathBuf,
    sync::{
        Arc,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant},
};
use tiny_http::{Header, Method, Request, Response, Server, StatusCode};

const ADDRESS: &str = "127.0.0.1:7878";
const ORIGIN: &str = "http://127.0.0.1:7878";

fn header<'a>(r: &'a Request, name: &str) -> Option<&'a str> {
    r.headers()
        .iter()
        .find(|h| h.field.as_str().as_str().eq_ignore_ascii_case(name))
        .map(|h| h.value.as_str())
}
fn send(r: Request, code: u16, mime: &str, body: String) {
    let mut res = Response::from_string(body).with_status_code(StatusCode(code));
    for (k, v) in [
        ("Content-Type", mime),
        ("Cache-Control", "no-store"),
        ("X-Content-Type-Options", "nosniff"),
        ("X-Frame-Options", "DENY"),
        (
            "Content-Security-Policy",
            "default-src 'self'; script-src 'self'; style-src 'self' 'unsafe-inline'; frame-ancestors 'none'; base-uri 'none'; form-action 'none'",
        ),
    ] {
        res.add_header(Header::from_bytes(k, v).expect("static header"));
    }
    let _ = r.respond(res);
}
fn json(r: Request, code: u16, v: serde_json::Value) {
    send(r, code, "application/json; charset=utf-8", v.to_string());
}
fn download(r: Request, mime: &str, name: &str, body: impl Read + Send + 'static) {
    let headers = vec![
        Header::from_bytes("Content-Type", mime).unwrap(),
        Header::from_bytes(
            "Content-Disposition",
            format!("attachment; filename=\"{name}\""),
        )
        .unwrap(),
        Header::from_bytes("Cache-Control", "no-store").unwrap(),
        Header::from_bytes("X-Content-Type-Options", "nosniff").unwrap(),
    ];
    let _ = r.respond(Response::new(StatusCode(200), headers, body, None, None));
}
fn request(mut r: Request, lab: &mut Lab) -> bool {
    if header(&r, "Host") != Some(ADDRESS) {
        json(
            r,
            403,
            serde_json::json!({"error":"Use the loopback address shown in the console"}),
        );
        return false;
    }
    let path = r.url().to_owned();
    match (r.method(), path.as_str()) {
        (&Method::Get, "/") => send(
            r,
            200,
            "text/html; charset=utf-8",
            include_str!("../web/index.html").into(),
        ),
        (&Method::Get, "/app.js") => send(
            r,
            200,
            "text/javascript; charset=utf-8",
            include_str!("../web/app.js").into(),
        ),
        (&Method::Get, "/style.css") => send(
            r,
            200,
            "text/css; charset=utf-8",
            include_str!("../web/style.css").into(),
        ),
        (&Method::Get, "/api/state") => json(r, 200, lab.state()),
        (
            &Method::Get,
            p @ ("/api/export/summary" | "/api/export/all" | "/api/export/experiment"),
        ) => {
            let summary = p.ends_with("/summary");
            let current = p.ends_with("/experiment");
            match lab.export(summary, current) {
                Ok(reader) => download(
                    r,
                    "application/x-ndjson",
                    if summary {
                        "mod2026-summary.jsonl"
                    } else if current {
                        "mod2026-experiment.jsonl"
                    } else {
                        "mod2026-all.jsonl"
                    },
                    reader,
                ),
                Err(e) => json(r, 409, serde_json::json!({"error":e})),
            }
        }
        (&Method::Get, p) if p == "/api/export/agent" || p.starts_with("/api/export/agent/") => {
            let id = p.strip_prefix("/api/export/agent/");
            match lab.export_agent(id) {
                Ok(v) => download(
                    r,
                    "application/json",
                    "mod2026-agent.json",
                    std::io::Cursor::new(v.to_string().into_bytes()),
                ),
                Err(e) => json(r, 404, serde_json::json!({"error":e})),
            }
        }

        (&Method::Get, "/api/archives") => match lab.archives() {
            Ok(v) => json(r, 200, v),
            Err(e) => json(r, 500, serde_json::json!({"error":e})),
        },
        (&Method::Get, p) if p.starts_with("/api/archive/") => match lab.archive(&p[13..]) {
            Ok(v) => json(r, 200, v),
            Err(e) => json(r, 404, serde_json::json!({"error":e})),
        },

        (&Method::Post, "/api/command") => {
            // Browser requests must be same-origin JSON with a non-simple header.
            if header(&r, "Origin") != Some(ORIGIN)
                || header(&r, "X-MOD-Lab") != Some("1")
                || header(&r, "Content-Type") != Some("application/json")
            {
                json(
                    r,
                    403,
                    serde_json::json!({"error":"Origin or content type rejected"}),
                );
                return false;
            }
            if !matches!(r.body_length(),Some(n) if n<=4096) {
                json(r, 413, serde_json::json!({"error":"Body limit 4096 bytes"}));
                return false;
            }
            let mut body = Vec::new();
            if r.as_reader().take(4097).read_to_end(&mut body).is_err() || body.len() > 4096 {
                json(r, 400, serde_json::json!({"error":"Invalid request body"}));
                return false;
            }
            match serde_json::from_slice::<Command>(&body) {
                Ok(c) => match lab.command(c) {
                    Ok(stop) => {
                        json(r, 200, lab.state());
                        return stop;
                    }
                    Err(e) => json(r, 409, serde_json::json!({"error":e})),
                },
                Err(e) => json(r, 400, serde_json::json!({"error":e.to_string()})),
            }
        }
        _ => json(r, 404, serde_json::json!({"error":"Not found"})),
    }
    false
}
fn run() -> Result<(), String> {
    let mut args = std::env::args().skip(1);
    let mut dir = PathBuf::from("data/c0");
    while let Some(a) = args.next() {
        match a.as_str() {
            "--data" => dir = PathBuf::from(args.next().ok_or("--data requires a path")?),
            "--help" | "-h" => {
                println!(
                    "MOD-2026 C0 laboratory\nUsage: mod2026 [--data PATH]\nLocal UI: {ORIGIN}\nStarts paused. Use UI Save and exit or Ctrl+C."
                );
                return Ok(());
            }
            _ => return Err(format!("Unknown argument: {a}")),
        }
    }
    std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
    let lock = OpenOptions::new()
        .create(true)
        .truncate(false)
        .read(true)
        .write(true)
        .open(dir.join("worker.lock"))
        .map_err(|e| e.to_string())?;
    lock.try_lock()
        .map_err(|e| format!("Experiment already in use: {e}"))?;
    let mut lab = Lab::open(&dir)?;
    let server = Server::http(ADDRESS).map_err(|e| e.to_string())?;
    let stop = Arc::new(AtomicBool::new(false));
    let flag = stop.clone();
    ctrlc::set_handler(move || {
        flag.store(true, Ordering::Relaxed);
    })
    .map_err(|e| e.to_string())?;
    println!(
        "MOD-2026 C0 | experimental reconstruction\nOpen {ORIGIN}\nData: {}\nPaused on startup. Ctrl+C saves and exits.",
        dir.display()
    );
    let mut next = Instant::now();
    loop {
        if stop.load(Ordering::Relaxed) {
            lab.command(Command::Shutdown)?;
            break;
        }
        if lab.running() && Instant::now() >= next {
            let started = Instant::now();
            if let Err(e) = lab.step() {
                eprintln!("{e}");
                let _ = lab.command(Command::Pause);
            }
            // Rate cap plus at least 3x compute time idle (soft duty limit).
            let elapsed = started.elapsed();
            let period = Duration::from_secs_f64(1.0 / f64::from(lab.speed()));
            next = Instant::now()
                + period
                    .saturating_sub(elapsed)
                    .max(elapsed.saturating_mul(3));
        }
        if let Err(e) = lab.autosave() {
            eprintln!("{e}");
        }
        let timeout = if lab.running() {
            next.saturating_duration_since(Instant::now())
                .min(Duration::from_millis(100))
        } else {
            Duration::from_millis(100)
        };
        match server.recv_timeout(timeout).map_err(|e| e.to_string())? {
            Some(r) if stop.load(Ordering::Relaxed) => {
                json(r, 503, serde_json::json!({"error":"Stopping"}));
            }
            Some(r) => {
                if request(r, &mut lab) {
                    break;
                }
            }
            None => {}
        }
    }
    drop(lock);
    Ok(())
}
use std::io::Read;
fn main() {
    if let Err(e) = run() {
        eprintln!("MOD-2026: {e}");
        std::process::exit(1);
    }
}
