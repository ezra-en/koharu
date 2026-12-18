//! Read-only HTTP bridge for the Mihon extension: scans workspace folders and
//! serves original pages plus translated pages rendered live from `.khr`
//! projects, cached on disk.

mod project;
mod scan;

use std::{
    collections::{HashMap, HashSet},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicUsize, Ordering},
        mpsc,
    },
    time::{Duration, Instant, SystemTime},
};

use anyhow::{Context as _, Result};
use axum::{
    Router,
    body::Body,
    extract::{Request, State},
    http::{StatusCode, header},
    response::Response,
};
use base64::Engine as _;
use base64::prelude::BASE64_URL_SAFE_NO_PAD;
use serde::Serialize;
use sha2::{Digest as _, Sha256};
use tokio::net::TcpListener;
use uuid::Uuid;

use crate::scan::{PageFile, ScannedChapter, ScannedSeries};

const BRIDGE_VERSION: u32 = 1;

/// The single-page interface served at `/`, `/series/<hex>` and `/chapter/<hex>[/<variant>]`.
const UI_HTML: &str = include_str!("ui.html");
const DEFAULT_PORT: u16 = 8787;
const DEFAULT_HOST: &str = "0.0.0.0";

fn usage() -> String {
    [
        "Usage: koharu-bridge [options]",
        "       koharu-bridge --check [--root <dir>]",
        "",
        "  --root <dir>    library root to scan (default: the current directory)",
        "  --port <n>      port to listen on (default: 8787; 0 = pick a free port)",
        "  --host <addr>   address to bind (default: 0.0.0.0)",
        "  --token <str>   bearer token (default: $KOHARU_BRIDGE_TOKEN, else random + printed;",
        "                  empty --token \"\" disables auth with a warning)",
        "  --cache <dir>   rendered page cache (default: <local data>/Koharu/bridge-cache)",
        "  --check         scan the library, print the library JSON to stdout and exit",
        "                  (no server, no rendering)",
        "  -h, --help      show this help",
    ]
    .join("\n")
}

#[derive(Debug)]
struct CliOptions {
    root: String,
    port: u16,
    host: String,
    token: Option<String>,
    cache: Option<PathBuf>,
    check: bool,
    help: bool,
}

fn take_value(
    argv: &[String],
    index: &mut usize,
    inline: Option<&str>,
    flag: &str,
) -> std::result::Result<String, String> {
    if let Some(value) = inline {
        return Ok(value.to_owned());
    }
    if *index + 1 >= argv.len() {
        return Err(format!("missing value for {flag}"));
    }
    *index += 1;
    Ok(argv[*index].clone())
}

fn parse_args(argv: &[String]) -> std::result::Result<CliOptions, String> {
    let mut opts = CliOptions {
        root: std::env::current_dir()
            .map(|path| path.to_string_lossy().into_owned())
            .unwrap_or_default(),
        port: DEFAULT_PORT,
        host: DEFAULT_HOST.to_owned(),
        token: None,
        cache: None,
        check: false,
        help: false,
    };
    let mut i = 0;
    while i < argv.len() {
        let raw = &argv[i];
        let (flag, inline) = if raw.starts_with("--") {
            match raw.split_once('=') {
                Some((flag, value)) => (flag, Some(value)),
                None => (raw.as_str(), None),
            }
        } else {
            (raw.as_str(), None)
        };
        match flag {
            "-h" | "--help" => opts.help = true,
            "--check" => opts.check = true,
            "--root" => opts.root = take_value(argv, &mut i, inline, flag)?,
            "--host" => opts.host = take_value(argv, &mut i, inline, flag)?,
            "--token" => opts.token = Some(take_value(argv, &mut i, inline, flag)?),
            "--cache" => {
                opts.cache = Some(PathBuf::from(take_value(argv, &mut i, inline, flag)?));
            }
            "--port" => {
                let value = take_value(argv, &mut i, inline, flag)?;
                let trimmed = value.trim();
                let port = trimmed.parse::<f64>().ok();
                match port {
                    Some(port)
                        if port.is_finite()
                            && port.fract() == 0.0
                            && (0.0..=65535.0).contains(&port) =>
                    {
                        opts.port = port as u16;
                    }
                    _ => return Err(format!("invalid --port: {value}")),
                }
            }
            _ => return Err(format!("unknown option or argument: {raw}")),
        }
        i += 1;
    }
    Ok(opts)
}

fn resolve_token(flag: Option<&str>) -> (String, &'static str) {
    if let Some(token) = flag {
        let token = token.trim();
        return (
            token.to_owned(),
            if token.is_empty() {
                "--token (empty)"
            } else {
                "--token"
            },
        );
    }
    if let Ok(env) = std::env::var("KOHARU_BRIDGE_TOKEN") {
        let token = env.trim();
        return (
            token.to_owned(),
            if token.is_empty() {
                "KOHARU_BRIDGE_TOKEN (empty)"
            } else {
                "KOHARU_BRIDGE_TOKEN"
            },
        );
    }
    (
        BASE64_URL_SAFE_NO_PAD.encode(Uuid::new_v4().as_bytes()),
        "generated for this run",
    )
}

fn default_cache_dir() -> Result<PathBuf> {
    Ok(dirs::data_local_dir()
        .context("the user's local data folder is unknown")?
        .join("Koharu")
        .join("bridge-cache"))
}

#[derive(Clone, PartialEq, Eq)]
struct Stamp {
    len: u64,
    modified: Option<SystemTime>,
}

fn stamp(path: &Path) -> Option<Stamp> {
    let metadata = std::fs::metadata(path).ok()?;
    Some(Stamp {
        len: metadata.len(),
        modified: metadata.modified().ok(),
    })
}

/// Each chapter's resolved pages keyed by its `.khr` file stamp, so a request
/// that finds no changed project never reopens SQLite projects or recomputes
/// their signatures. Invalidated when a background render finishes.
type Summaries = Arc<Mutex<HashMap<PathBuf, (Stamp, Vec<PageFile>)>>>;

/// Renders changed chapters one at a time off the request path, so a locked
/// chapter failing or a long render never holds up requests for other
/// chapters. One job per chapter is queued until its worker finishes.
struct RenderQueue {
    tx: mpsc::Sender<project::RenderJob>,
    pending: Arc<Mutex<HashSet<String>>>,
}

impl RenderQueue {
    fn new(cache_dir: PathBuf, summaries: Summaries) -> Self {
        let (tx, rx) = mpsc::channel::<project::RenderJob>();
        let pending = Arc::new(Mutex::new(HashSet::new()));
        let worker_pending = Arc::clone(&pending);
        std::thread::Builder::new()
            .name("koharu-bridge-render".into())
            .spawn(move || {
                while let Ok(job) = rx.recv() {
                    let result = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
                        project::render_chapter(&cache_dir, &job)
                    }));
                    match result {
                        Ok(Ok(_)) => {}
                        Ok(Err(error)) => eprintln!(
                            "warning: {}: background render failed: {error:#}",
                            job.khr.display()
                        ),
                        Err(_) => eprintln!(
                            "warning: {}: background render panicked",
                            job.khr.display()
                        ),
                    }
                    summaries
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .remove(&job.khr);
                    worker_pending
                        .lock()
                        .unwrap_or_else(|poison| poison.into_inner())
                        .remove(&job.chapter_id);
                }
            })
            .expect("the bridge render worker starts");
        Self { tx, pending }
    }

    fn enqueue(&self, job: project::RenderJob) {
        let mut pending = self
            .pending
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if !pending.insert(job.chapter_id.clone()) {
            return;
        }
        if let Err(error) = self.tx.send(job) {
            pending.remove(&error.0.chapter_id);
        }
    }
}

struct CachedScan {
    at: Instant,
    series: Vec<ScannedSeries>,
}

/// Bursts of requests (page listings followed by page images) reuse one scan;
/// a background render has time to replace a stale cache before the next one.
const SCAN_TTL: Duration = Duration::from_secs(2);

struct Bridge {
    root: PathBuf,
    token: String,
    cache_dir: PathBuf,
    scan_lock: Mutex<()>,
    scan_cache: Mutex<Option<CachedScan>>,
    summaries: Summaries,
    renders: RenderQueue,
    series_count: AtomicUsize,
}

impl Bridge {
    fn new(root: PathBuf, token: String, cache_dir: PathBuf) -> Self {
        let summaries: Summaries = Arc::new(Mutex::new(HashMap::new()));
        let renders = RenderQueue::new(cache_dir.clone(), Arc::clone(&summaries));
        Self {
            root,
            token,
            cache_dir,
            scan_lock: Mutex::new(()),
            scan_cache: Mutex::new(None),
            summaries,
            renders,
            series_count: AtomicUsize::new(0),
        }
    }

    fn scan(&self, render: bool) -> Vec<ScannedSeries> {
        let _guard = self
            .scan_lock
            .lock()
            .unwrap_or_else(|poison| poison.into_inner());
        if render {
            let cache = self
                .scan_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner());
            if let Some(cached) = cache
                .as_ref()
                .filter(|cached| cached.at.elapsed() < SCAN_TTL)
            {
                return cached.series.clone();
            }
        }
        let cache_dir = self.cache_dir.clone();
        let summaries = Arc::clone(&self.summaries);
        let mut jobs = Vec::new();
        let series = scan::scan_library(&self.root, |khr, chapter_id, folder_pages| {
            let file_stamp = stamp(khr);
            if render
                && let Some(file_stamp) = &file_stamp
            {
                let cached = summaries
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .get(khr)
                    .filter(|(cached_stamp, _)| cached_stamp == file_stamp)
                    .map(|(_, pages)| pages.clone());
                if let Some(pages) = cached {
                    return pages;
                }
            }
            let pages = project::resolve_translated(
                &cache_dir,
                khr,
                chapter_id,
                folder_pages,
                render,
                &mut jobs,
            );
            if render
                && let Some(file_stamp) = file_stamp
            {
                summaries
                    .lock()
                    .unwrap_or_else(|poison| poison.into_inner())
                    .insert(khr.to_path_buf(), (file_stamp, pages.clone()));
            }
            pages
        });
        for job in jobs {
            self.renders.enqueue(job);
        }
        self.series_count.store(series.len(), Ordering::Relaxed);
        if render {
            *self
                .scan_cache
                .lock()
                .unwrap_or_else(|poison| poison.into_inner()) = Some(CachedScan {
                at: Instant::now(),
                series: series.clone(),
            });
        }
        series
    }

    fn handle(
        &self,
        method: &str,
        path: &str,
        query: Option<&str>,
        authorization: Option<&str>,
    ) -> HttpResponse {
        if method != "GET" && method != "HEAD" {
            return HttpResponse::error(405, "method not allowed", &[("Allow", "GET, HEAD")]);
        }
        let mut parts = Vec::new();
        for segment in path.split('/').filter(|segment| !segment.is_empty()) {
            let Some(decoded) = percent_decode(segment) else {
                return HttpResponse::error(400, "bad request", &[]);
            };
            parts.push(decoded);
        }
        if parts.first().map(String::as_str) != Some("api") {
            // The interface is static and only reaches data through the authenticated API,
            // like the extension does; Cloudflare Access guards the host in front of it.
            let ui = matches!(parts.first().map(String::as_str), None | Some("index.html"))
                || (parts.len() >= 2 && matches!(parts[0].as_str(), "series" | "chapter"));
            if ui {
                return HttpResponse::html(UI_HTML);
            }
            return HttpResponse::error(404, "not found", &[]);
        }
        if !authorized(&self.token, authorization, query) {
            return HttpResponse::error(
                401,
                "unauthorized",
                &[("WWW-Authenticate", "Bearer realm=\"koharu-bridge\"")],
            );
        }
        let v1 = parts.get(1).map(String::as_str) == Some("v1");

        if v1 && parts.len() == 3 && parts[2] == "health" {
            return HttpResponse::json(
                &HealthJson {
                    ok: true,
                    version: BRIDGE_VERSION,
                    series: self.series_count.load(Ordering::Relaxed),
                },
                200,
                &[],
            );
        }
        if v1 && parts.len() == 3 && parts[2] == "library" {
            let series = self.scan(true);
            return HttpResponse::json(&library_json(&series), 200, &[]);
        }
        if v1 && parts.len() == 4 && parts[2] == "series" {
            let series = self.scan(true);
            let Some(found) = series.iter().find(|series| series.id == parts[3]) else {
                return HttpResponse::error(404, "no such series", &[]);
            };
            return HttpResponse::json(&series_json(found), 200, &[]);
        }
        if v1 && parts.len() == 5 && parts[2] == "chapters" && parts[4] == "pages" {
            let variant_param = query_param(query, "as");
            let request = resolve_variant(variant_param.as_deref());
            if request == VariantRequest::Invalid {
                return HttpResponse::error(400, "invalid variant", &[]);
            }
            let series = self.scan(true);
            let Some(chapter) = find_chapter(&series, &parts[3]) else {
                return HttpResponse::error(404, "no such chapter", &[]);
            };
            let Some((variant, pages)) = pick_variant(chapter, request) else {
                return HttpResponse::error(404, "no such pages", &[]);
            };
            let response = PagesJson {
                chapter_id: chapter.id.clone(),
                title: chapter.title.clone(),
                variant: variant.as_str(),
                pages: pages
                    .iter()
                    .enumerate()
                    .map(|(index, page)| PageJson {
                        i: index,
                        url: format!(
                            "/api/v1/pages/{}/{}?as={}",
                            chapter.id,
                            index,
                            variant.as_str()
                        ),
                        ext: page.ext.clone(),
                        width: None,
                        height: None,
                    })
                    .collect(),
            };
            return HttpResponse::json(&response, 200, &[]);
        }
        if v1 && parts.len() == 5 && parts[2] == "pages" {
            let variant_param = query_param(query, "as");
            let request = resolve_variant(variant_param.as_deref());
            if request == VariantRequest::Invalid {
                return HttpResponse::error(400, "invalid variant", &[]);
            }
            let index_str = &parts[4];
            if index_str.is_empty() || !index_str.bytes().all(|byte| byte.is_ascii_digit()) {
                return HttpResponse::error(404, "no such page", &[]);
            }
            let Some(index) = index_str.parse::<usize>().ok() else {
                return HttpResponse::error(404, "no such page", &[]);
            };
            let series = self.scan(true);
            let Some(chapter) = find_chapter(&series, &parts[3]) else {
                return HttpResponse::error(404, "no such chapter", &[]);
            };
            let Some((_, pages)) = pick_variant(chapter, request) else {
                return HttpResponse::error(404, "no such pages", &[]);
            };
            let Some(page) = pages.get(index) else {
                return HttpResponse::error(404, "no such page", &[]);
            };
            return page_response(page);
        }
        if v1 && parts.len() == 4 && parts[2] == "covers" {
            let series = self.scan(true);
            let Some(found) = series.iter().find(|series| series.id == parts[3]) else {
                return HttpResponse::error(404, "no such cover", &[]);
            };
            let Some(page) = pick_cover(found) else {
                return HttpResponse::error(404, "no such cover", &[]);
            };
            return page_response(page);
        }
        HttpResponse::error(404, "not found", &[])
    }
}

#[derive(Serialize)]
struct HealthJson {
    ok: bool,
    version: u32,
    series: usize,
}

#[derive(Serialize)]
struct LibraryJson {
    series: Vec<SeriesJson>,
}

#[derive(Serialize)]
struct SeriesJson {
    id: String,
    title: String,
    artist: Option<String>,
    description: Option<String>,
    source: Option<String>,
    cover: String,
    chapters: Vec<ChapterJson>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct ChapterJson {
    id: String,
    title: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    translated_title: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    label: Option<String>,
    number: Option<u64>,
    pages: usize,
    original_pages: usize,
    translated_pages: usize,
    has_original: bool,
    has_translated: bool,
    updated_at: Option<i64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct PagesJson {
    chapter_id: String,
    title: String,
    variant: &'static str,
    pages: Vec<PageJson>,
}

#[derive(Serialize)]
struct PageJson {
    i: usize,
    url: String,
    ext: String,
    width: Option<u32>,
    height: Option<u32>,
}

fn series_json(series: &ScannedSeries) -> SeriesJson {
    SeriesJson {
        id: series.id.clone(),
        title: series.title.clone(),
        artist: series.artist.clone(),
        description: series.description.clone(),
        source: series.source.clone(),
        cover: format!("/api/v1/covers/{}", series.id),
        chapters: series.chapters.iter().map(chapter_json).collect(),
    }
}

fn chapter_json(chapter: &ScannedChapter) -> ChapterJson {
    let original_pages = chapter.original.len();
    let translated_pages = chapter.translated.len();
    ChapterJson {
        id: chapter.id.clone(),
        title: chapter.title.clone(),
        translated_title: chapter.translated_title.clone(),
        label: chapter.label.clone(),
        number: chapter.number,
        pages: if original_pages > 0 {
            original_pages
        } else {
            translated_pages
        },
        original_pages,
        translated_pages,
        has_original: original_pages > 0,
        has_translated: translated_pages > 0,
        updated_at: chapter.updated_at,
    }
}

fn library_json(series: &[ScannedSeries]) -> LibraryJson {
    LibraryJson {
        series: series.iter().map(series_json).collect(),
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Variant {
    Original,
    Translated,
}

impl Variant {
    fn as_str(self) -> &'static str {
        match self {
            Self::Original => "original",
            Self::Translated => "translated",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum VariantRequest {
    Auto,
    Explicit(Variant),
    Invalid,
}

fn resolve_variant(as_: Option<&str>) -> VariantRequest {
    match as_ {
        None | Some("") => VariantRequest::Auto,
        Some(value) => match value.to_lowercase().as_str() {
            "translated" => VariantRequest::Explicit(Variant::Translated),
            "original" => VariantRequest::Explicit(Variant::Original),
            _ => VariantRequest::Invalid,
        },
    }
}

fn pick_variant(
    chapter: &ScannedChapter,
    request: VariantRequest,
) -> Option<(Variant, &[PageFile])> {
    match request {
        VariantRequest::Invalid => None,
        VariantRequest::Explicit(variant) => {
            let pages: &[PageFile] = match variant {
                Variant::Original => &chapter.original,
                Variant::Translated => &chapter.translated,
            };
            (!pages.is_empty()).then_some((variant, pages))
        }
        VariantRequest::Auto => {
            if !chapter.translated.is_empty() {
                Some((Variant::Translated, &chapter.translated))
            } else if !chapter.original.is_empty() {
                Some((Variant::Original, &chapter.original))
            } else {
                None
            }
        }
    }
}

fn find_chapter<'a>(series: &'a [ScannedSeries], id: &str) -> Option<&'a ScannedChapter> {
    series
        .iter()
        .filter_map(|series| series.chapters.iter().find(|chapter| chapter.id == id))
        .next()
}

fn pick_cover(series: &ScannedSeries) -> Option<&PageFile> {
    for chapter in &series.chapters {
        if let Some(page) = chapter.translated.first() {
            return Some(page);
        }
    }
    for chapter in &series.chapters {
        if let Some(page) = chapter.original.first() {
            return Some(page);
        }
    }
    None
}

fn percent_decode(input: &str) -> Option<String> {
    fn hex(byte: u8) -> Option<u8> {
        match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            b'A'..=b'F' => Some(byte - b'A' + 10),
            _ => None,
        }
    }
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            if i + 2 >= bytes.len() {
                return None;
            }
            let hi = hex(bytes[i + 1])?;
            let lo = hex(bytes[i + 2])?;
            out.push((hi << 4) | lo);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

fn query_param(query: Option<&str>, key: &str) -> Option<String> {
    let query = query?;
    url::form_urlencoded::parse(query.as_bytes())
        .find(|(name, _)| name.as_ref() == key)
        .map(|(_, value)| value.into_owned())
}

fn bearer_token(header: &str) -> Option<&str> {
    let trimmed = header.trim();
    let (scheme, rest) = trimmed.split_at_checked(6)?;
    if !scheme.eq_ignore_ascii_case("Bearer") {
        return None;
    }
    if !rest.starts_with(char::is_whitespace) {
        return None;
    }
    let token = rest.trim();
    (!token.is_empty()).then_some(token)
}

fn safe_equal(a: &str, b: &str) -> bool {
    let ha = Sha256::digest(a.as_bytes());
    let hb = Sha256::digest(b.as_bytes());
    let mut diff = 0u8;
    for (x, y) in ha.iter().zip(hb.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

fn authorized(token: &str, header: Option<&str>, query: Option<&str>) -> bool {
    if token.is_empty() {
        return true;
    }
    if let Some(header) = header
        && let Some(candidate) = bearer_token(header)
        && safe_equal(candidate, token)
    {
        return true;
    }
    query_param(query, "token").is_some_and(|candidate| safe_equal(&candidate, token))
}

fn content_type(ext: &str) -> &'static str {
    match ext {
        "jpg" | "jpeg" => "image/jpeg",
        "png" => "image/png",
        "webp" => "image/webp",
        "avif" => "image/avif",
        "jxl" => "image/jxl",
        _ => "application/octet-stream",
    }
}

pub struct HttpResponse {
    pub status: u16,
    pub headers: Vec<(String, String)>,
    pub body: Vec<u8>,
}

impl HttpResponse {
    fn json<T: Serialize>(value: &T, status: u16, extra: &[(&str, &str)]) -> Self {
        let body = serde_json::to_vec(value)
            .unwrap_or_else(|_| b"{\"error\":\"internal error\"}".to_vec());
        let mut headers = vec![
            (
                "Content-Type".to_owned(),
                "application/json; charset=utf-8".to_owned(),
            ),
            ("Content-Length".to_owned(), body.len().to_string()),
            ("Cache-Control".to_owned(), "no-store".to_owned()),
        ];
        for (name, value) in extra {
            headers.push(((*name).to_owned(), (*value).to_owned()));
        }
        Self {
            status,
            headers,
            body,
        }
    }

    fn error(status: u16, code: &str, extra: &[(&str, &str)]) -> Self {
        Self::json(&serde_json::json!({"error": code}), status, extra)
    }

    fn image(bytes: Vec<u8>, ext: &str) -> Self {
        Self {
            status: 200,
            headers: vec![
                ("Content-Type".to_owned(), content_type(ext).to_owned()),
                ("Content-Length".to_owned(), bytes.len().to_string()),
                ("Cache-Control".to_owned(), "no-store".to_owned()),
                ("X-Content-Type-Options".to_owned(), "nosniff".to_owned()),
            ],
            body: bytes,
        }
    }

    fn html(body: &'static str) -> Self {
        let body = body.as_bytes().to_vec();
        Self {
            status: 200,
            headers: vec![
                (
                    "Content-Type".to_owned(),
                    "text/html; charset=utf-8".to_owned(),
                ),
                ("Content-Length".to_owned(), body.len().to_string()),
                ("Cache-Control".to_owned(), "no-store".to_owned()),
                ("X-Content-Type-Options".to_owned(), "nosniff".to_owned()),
                ("Referrer-Policy".to_owned(), "no-referrer".to_owned()),
                (
                    "Content-Security-Policy".to_owned(),
                    "default-src 'none'; img-src 'self' blob: data:; style-src 'unsafe-inline'; script-src 'unsafe-inline'; connect-src 'self'; base-uri 'none'".to_owned(),
                ),
            ],
            body,
        }
    }
}

fn page_response(page: &PageFile) -> HttpResponse {
    match std::fs::read(&page.path) {
        Ok(bytes) => HttpResponse::image(bytes, &page.ext),
        Err(_) => HttpResponse::error(404, "no such page", &[]),
    }
}

fn encode_uri_component(value: &str) -> String {
    let mut out = String::new();
    for byte in value.bytes() {
        if byte.is_ascii_alphanumeric()
            || matches!(
                byte,
                b'-' | b'_' | b'.' | b'!' | b'~' | b'*' | b'\'' | b'(' | b')'
            )
        {
            out.push(byte as char);
        } else {
            out.push_str(&format!("%{byte:02X}"));
        }
    }
    out
}

fn log_as(value: &str) -> String {
    if value.bytes().all(|byte| byte.is_ascii_alphabetic()) {
        value.to_owned()
    } else {
        encode_uri_component(value)
    }
}

async fn serve_request(State(bridge): State<Arc<Bridge>>, request: Request) -> Response {
    let method = request.method().as_str().to_owned();
    let path = request.uri().path().to_owned();
    let query = request.uri().query().map(str::to_owned);
    let authorization = request
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let user_agent = request
        .headers()
        .get(header::USER_AGENT)
        .and_then(|value| value.to_str().ok())
        .map(str::to_owned);
    let started = Instant::now();
    let as_suffix = query_param(query.as_deref(), "as")
        .map(|value| format!("?as={}", log_as(&value)))
        .unwrap_or_default();
    let bridge_task = Arc::clone(&bridge);
    let method_task = method.clone();
    let path_task = path.clone();
    let response = tokio::task::spawn_blocking(move || {
        std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            bridge_task.handle(
                &method_task,
                &path_task,
                query.as_deref(),
                authorization.as_deref(),
            )
        }))
        .unwrap_or_else(|_| {
            eprintln!("[koharu-bridge] internal error: request handler panicked");
            HttpResponse::error(500, "internal error", &[])
        })
    })
    .await;
    let response = match response {
        Ok(response) => response,
        Err(error) => {
            eprintln!("[koharu-bridge] internal error: {error}");
            HttpResponse::error(500, "internal error", &[])
        }
    };
    let millis = started.elapsed().as_secs_f64() * 1000.0;
    println!(
        "{} {}{} {} {:.1}ms ua={}",
        method,
        path,
        as_suffix,
        response.status,
        millis,
        user_agent.as_deref().unwrap_or("-")
    );
    to_axum(response, method == "HEAD")
}

fn to_axum(response: HttpResponse, head: bool) -> Response {
    let status = StatusCode::from_u16(response.status).unwrap_or(StatusCode::INTERNAL_SERVER_ERROR);
    let mut builder = Response::builder().status(status);
    for (name, value) in &response.headers {
        builder = builder.header(name.as_str(), value.as_str());
    }
    let body = if head {
        Body::empty()
    } else {
        Body::from(response.body)
    };
    builder
        .body(body)
        .unwrap_or_else(|_| Response::new(Body::empty()))
}

async fn run_server(
    opts: CliOptions,
    root: PathBuf,
    cache_dir: PathBuf,
    token: String,
    token_source: &'static str,
) -> Result<()> {
    let listener = TcpListener::bind((opts.host.as_str(), opts.port))
        .await
        .with_context(|| format!("failed to bind {}:{}", opts.host, opts.port))?;
    let port = listener.local_addr()?.port();
    let bridge = Arc::new(Bridge::new(root.clone(), token.clone(), cache_dir.clone()));
    let series = bridge.scan(false);
    let chapter_count: usize = series.iter().map(|series| series.chapters.len()).sum();
    let bind_host = if opts.host.contains(':') {
        format!("[{}]", opts.host)
    } else {
        opts.host.clone()
    };
    let local_host = match opts.host.as_str() {
        "0.0.0.0" | "" => "127.0.0.1".to_owned(),
        "::" => "[::1]".to_owned(),
        _ => bind_host.clone(),
    };
    println!(
        "koharu-bridge v{BRIDGE_VERSION} listening on http://{bind_host}:{port} (local: http://{local_host}:{port})"
    );
    println!("  root   : {}", root.display());
    println!(
        "  library: {} series, {} chapters (re-scanned per request; .khr rendered on demand)",
        series.len(),
        chapter_count
    );
    println!("  cache  : {}", cache_dir.display());
    if token.is_empty() {
        eprintln!(
            "  WARNING: no token configured (empty) — /api/ is UNAUTHENTICATED; use only on a trusted network."
        );
    } else {
        println!("  token  : {token}  ({token_source})");
        println!(
            "  auth   : Authorization: Bearer <token>   or   ?token=<token>   [CF Access headers pass through]"
        );
    }
    println!(
        "  endpoints: /api/v1/health /api/v1/library /api/v1/series/:id /api/v1/chapters/:id/pages /api/v1/pages/:id/:i /api/v1/covers/:id"
    );
    let app = Router::new()
        .fallback(serve_request)
        .with_state(Arc::clone(&bridge));
    axum::serve(listener, app)
        .await
        .context("bridge server failed")?;
    Ok(())
}

fn main() {
    let argv: Vec<String> = std::env::args().skip(1).collect();
    let opts = match parse_args(&argv) {
        Ok(opts) => opts,
        Err(error) => {
            eprintln!("error: {error}\n\n{}", usage());
            std::process::exit(2);
        }
    };
    if opts.help {
        println!("{}", usage());
        return;
    }
    if opts.root.trim().is_empty() {
        eprintln!("error: --root must not be empty");
        std::process::exit(2);
    }
    let root_input = PathBuf::from(&opts.root);
    let root = std::path::absolute(&root_input).unwrap_or(root_input);
    let readable = root.is_dir() && std::fs::read_dir(&root).is_ok();
    if !readable {
        eprintln!(
            "error: library root is not a readable directory: {}",
            root.display()
        );
        std::process::exit(2);
    }
    let cache_dir = match opts.cache.clone().map(Ok).unwrap_or_else(default_cache_dir) {
        Ok(cache_dir) => cache_dir,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::exit(1);
        }
    };
    if opts.check {
        let bridge = Bridge::new(root, String::new(), cache_dir);
        let series = bridge.scan(false);
        match serde_json::to_string_pretty(&library_json(&series)) {
            Ok(json) => println!("{json}"),
            Err(error) => {
                eprintln!("error: {error:#}");
                std::process::exit(1);
            }
        }
        return;
    }
    let (token, token_source) = resolve_token(opts.token.as_deref());
    let runtime = match tokio::runtime::Builder::new_multi_thread()
        .enable_all()
        .build()
    {
        Ok(runtime) => runtime,
        Err(error) => {
            eprintln!("error: {error:#}");
            std::process::exit(1);
        }
    };
    if let Err(error) = runtime.block_on(run_server(opts, root, cache_dir, token, token_source)) {
        eprintln!("error: {error:#}");
        std::process::exit(1);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    #[test]
    fn auth_accepts_bearer_and_query_token() {
        assert!(authorized("", None, None));
        assert!(!authorized("tok", None, None));
        assert!(authorized("tok", Some("Bearer tok"), None));
        assert!(authorized("tok", Some("  bearer   tok  "), None));
        assert!(!authorized("tok", Some("Bearer nope"), None));
        assert!(!authorized("tok", Some("Basic tok"), None));
        assert!(authorized("tok", None, Some("token=tok")));
        assert!(authorized("tok", None, Some("as=translated&token=tok")));
        assert!(!authorized("tok", None, Some("token=")));
        assert!(!authorized("tok", None, Some("token=wrong")));
        assert!(authorized("tok", Some("Bearer wrong"), Some("token=tok")));
    }

    #[test]
    fn variant_requests_match_contract() {
        assert_eq!(resolve_variant(None), VariantRequest::Auto);
        assert_eq!(resolve_variant(Some("")), VariantRequest::Auto);
        assert_eq!(
            resolve_variant(Some("TRANSLATED")),
            VariantRequest::Explicit(Variant::Translated)
        );
        assert_eq!(
            resolve_variant(Some("original")),
            VariantRequest::Explicit(Variant::Original)
        );
        assert_eq!(resolve_variant(Some("bogus")), VariantRequest::Invalid);
        assert_eq!(resolve_variant(Some(" original ")), VariantRequest::Invalid);
    }

    #[test]
    fn routes_errors_and_library_shape() {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("root");
        let page_dir = root.join("Artist A (Pixiv)/Series One/originals/1 First");
        fs::create_dir_all(&page_dir).unwrap();
        fs::write(page_dir.join("01.jpg"), b"jpeg").unwrap();
        fs::write(page_dir.join("10.jpg"), b"jpeg").unwrap();
        fs::write(page_dir.join("notes.txt"), b"txt").unwrap();
        let bridge = Bridge::new(root, "tok".into(), tmp.path().join("cache"));
        bridge.scan(false);

        let response = bridge.handle("POST", "/api/v1/library", None, Some("Bearer tok"));
        assert_eq!(response.status, 405);
        assert!(
            response
                .headers
                .contains(&("Allow".into(), "GET, HEAD".into()))
        );
        assert_eq!(response.body, br#"{"error":"method not allowed"}"#);

        let response = bridge.handle("GET", "/api/v1/library", None, None);
        assert_eq!(response.status, 401);
        assert_eq!(response.body, br#"{"error":"unauthorized"}"#);

        let response = bridge.handle("GET", "/elsewhere", None, None);
        assert_eq!(response.status, 404);
        assert_eq!(response.body, br#"{"error":"not found"}"#);

        let response = bridge.handle("GET", "/api/v1/health", Some("token=tok"), None);
        assert_eq!(response.status, 200);
        assert_eq!(response.body, br#"{"ok":true,"version":1,"series":1}"#);

        let response = bridge.handle("GET", "/api/v1/library", None, Some("Bearer tok"));
        assert_eq!(response.status, 200);
        let text = String::from_utf8(response.body).unwrap();
        assert!(text.contains(r#""id":"d7789d852b41fff612791838d3c2aac6faee6290""#));
        assert!(
            text.contains(r#""cover":"/api/v1/covers/d7789d852b41fff612791838d3c2aac6faee6290""#)
        );
        assert!(text.contains(r#""id":"d7789d852b41fff612791838d3c2aac6faee6290:MSBGaXJzdA""#));
        assert!(text.contains(r#""pages":2"#));
        assert!(text.contains(r#""number":1"#));
        assert!(text.contains(r#""description":null"#));

        let chapter_id = "d7789d852b41fff612791838d3c2aac6faee6290:MSBGaXJzdA";
        let response = bridge.handle(
            "GET",
            &format!("/api/v1/chapters/{chapter_id}/pages"),
            Some("as=bogus"),
            Some("Bearer tok"),
        );
        assert_eq!(response.status, 400);
        assert_eq!(response.body, br#"{"error":"invalid variant"}"#);

        let response = bridge.handle(
            "GET",
            &format!("/api/v1/chapters/{chapter_id}/pages"),
            None,
            Some("Bearer tok"),
        );
        assert_eq!(response.status, 200);
        let text = String::from_utf8(response.body).unwrap();
        assert!(text.contains(r#""variant":"original""#));
        assert!(text.contains(r#""ext":"jpg""#));
        assert!(text.contains(r#""width":null"#));

        let response = bridge.handle(
            "GET",
            &format!("/api/v1/pages/{chapter_id}/1"),
            None,
            Some("Bearer tok"),
        );
        assert_eq!(response.status, 200);
        assert_eq!(response.body, b"jpeg");

        let response = bridge.handle(
            "GET",
            &format!("/api/v1/pages/{chapter_id}/1"),
            Some("as=translated"),
            Some("Bearer tok"),
        );
        assert_eq!(response.status, 404);
        assert_eq!(response.body, br#"{"error":"no such pages"}"#);

        let response = bridge.handle(
            "GET",
            "/api/v1/chapters/..%2F..%2Fetc%2Fpasswd/pages",
            None,
            Some("Bearer tok"),
        );
        assert_eq!(response.status, 404);
        assert_eq!(response.body, br#"{"error":"no such chapter"}"#);

        let response = bridge.handle("GET", "/api/%ZZ", None, Some("Bearer tok"));
        assert_eq!(response.status, 400);
        assert_eq!(response.body, br#"{"error":"bad request"}"#);
    }

    #[test]
    fn ui_pages_serve_html_without_bearer() {
        let tmp = tempfile::tempdir().unwrap();
        let bridge = Bridge::new(
            tmp.path().join("root"),
            "tok".into(),
            tmp.path().join("cache"),
        );
        for path in [
            "/",
            "/index.html",
            "/series/d7789d852b41fff612791838d3c2aac6faee6290",
            "/chapter/00",
            "/chapter/00/translated",
        ] {
            let response = bridge.handle("GET", path, None, None);
            assert_eq!(response.status, 200, "{path}");
            assert!(
                response
                    .headers
                    .contains(&("Content-Type".into(), "text/html; charset=utf-8".into())),
                "{path}"
            );
            let body = String::from_utf8(response.body).unwrap();
            assert!(body.contains("<title>Koharu bridge</title>"), "{path}");
        }
        let head = bridge.handle("HEAD", "/", None, None);
        assert_eq!(head.status, 200);
        assert!(
            head.headers
                .contains(&("Content-Type".into(), "text/html; charset=utf-8".into()))
        );
        let post = bridge.handle("POST", "/", None, None);
        assert_eq!(post.status, 405);
        assert_eq!(bridge.handle("GET", "/nope", None, None).status, 404);
        assert_eq!(
            bridge.handle("GET", "/api/v1/health", None, None).status,
            401
        );
    }
}
