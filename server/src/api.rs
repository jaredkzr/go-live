//! The HTTP side: the embedded dashboard, the JSON API, SSE, CSV in and out.
//!
//! Reads are open. Pushing readings takes a paired phone's token. Pairing,
//! managing phones and importing take admin: the config's token, or a
//! request through `tailscale serve` from a login in the config's `admins`.
//! Serve connects from loopback and sets `Tailscale-User-Login`, replacing
//! any copy the device sent; a LAN client connects from its own address, so
//! the header counts only from loopback.

use std::convert::Infallible;
use std::net::SocketAddr;
use std::sync::Arc;
use std::time::Duration;

use axum::body::{Body, Bytes};
use axum::extract::{ConnectInfo, DefaultBodyLimit, FromRequestParts, Path, Query, State};
use axum::http::request::Parts;
use axum::http::{HeaderMap, HeaderValue, StatusCode, header};
use axum::response::sse::{Event as SseEvent, KeepAlive, Sse};
use axum::response::{IntoResponse, Response};
use axum::routing::{get, patch, post};
use axum::{Json, Router};
use chrono::{DateTime, Local, NaiveDate};
use futures_util::{Stream, StreamExt};
use serde::Deserialize;
use serde_json::{Value, json};
use tokio_stream::wrappers::{BroadcastStream, ReceiverStream};

use crate::db::{Correction, Db, Phone, Reading, Receiver, Store};
use crate::live::{Event, Live};
use crate::metric::Metric;
use crate::trend::{self, DAY, HOUR};
use crate::{csv, daily, pairing, spec};

#[derive(Clone)]
pub struct AppState {
    pub db: Db,
    pub live: Arc<Live>,
    /// The admin token.
    pub token: Arc<str>,
    /// Tailscale logins that are admins through `tailscale serve`.
    pub admins: Arc<[String]>,
    /// Where phones send to, for pairing links; else the tailnet address in use.
    pub phone_url: Option<Arc<str>>,
}

pub fn router(state: AppState) -> Router {
    Router::new()
        .route("/", get(|| asset("index.html")))
        .route("/app.js", get(|| asset("app.js")))
        .route("/style.css", get(|| asset("style.css")))
        .route("/spec.css", get(|| asset("spec.css")))
        .route("/uplot.min.js", get(|| asset("uplot.min.js")))
        .route("/uplot.min.css", get(|| asset("uplot.min.css")))
        .route("/api/meta", get(meta))
        .route("/api/status", get(status))
        .route("/api/devices", get(devices))
        .route("/api/latest", get(latest))
        .route("/api/readings", get(readings).post(push))
        .route("/api/series", get(series))
        .route("/api/daily", get(daily_summary))
        .route("/api/export.csv", get(export))
        .route("/api/import", post(import).layer(DefaultBodyLimit::max(512 * 1024 * 1024)))
        .route("/api/live", get(live))
        .route("/api/me", get(me))
        .route("/api/phones", get(phones).post(add_phone))
        .route("/api/phones/{id}", patch(rename_phone).delete(remove_phone))
        .route("/api/phones/{id}/pair", post(repair_phone))
        .route("/api/changes", get(changes))
        .route("/api/devices/{address}/correction", post(report_correction))
        // gzip both ways: responses for clients that accept it (SSE excepted),
        // and request bodies sent with Content-Encoding: gzip (phone pushes).
        .layer(tower_http::compression::CompressionLayer::new())
        .layer(tower_http::decompression::RequestDecompressionLayer::new())
        .with_state(state)
}

// ---- errors -------------------------------------------------------------

pub struct ApiError(StatusCode, String);

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(json!({ "error": self.1 }))).into_response()
    }
}

impl From<rusqlite::Error> for ApiError {
    fn from(e: rusqlite::Error) -> Self {
        ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("database: {e}"))
    }
}

fn bad_request(msg: impl Into<String>) -> ApiError {
    ApiError(StatusCode::BAD_REQUEST, msg.into())
}

type ApiResult<T> = Result<T, ApiError>;

/// Runs blocking database work off the async threads.
async fn blocking<T: Send + 'static>(f: impl FnOnce() -> ApiResult<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f)
        .await
        .map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?
}

fn read(db: &Db) -> ApiResult<Store> {
    Ok(db.read()?)
}

/// The connection's peer address, when the server knows it (not in tests
/// that leave it out).
pub struct Peer(Option<SocketAddr>);

impl<S: Send + Sync> FromRequestParts<S> for Peer {
    type Rejection = Infallible;

    async fn from_request_parts(parts: &mut Parts, _: &S) -> Result<Self, Infallible> {
        Ok(Peer(parts.extensions.get::<ConnectInfo<SocketAddr>>().map(|c| c.0)))
    }
}

/// Who a request is from.
enum Who {
    /// Through `tailscale serve` as a listed login, or with the admin token.
    Admin,
    Phone(Phone),
    Nobody,
}

/// The Tailscale login, when the request came through `tailscale serve`.
fn tailnet_login<'a>(headers: &'a HeaderMap, peer: &Peer) -> Option<&'a str> {
    if !peer.0.is_some_and(|p| p.ip().is_loopback()) {
        return None;
    }
    headers.get("tailscale-user-login").and_then(|v| v.to_str().ok()).filter(|l| !l.is_empty())
}

fn bearer(headers: &HeaderMap) -> &str {
    headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or_default()
        .trim()
}

/// Compares in constant time.
fn same(a: &str, b: &str) -> bool {
    a.len() == b.len() && a.bytes().zip(b.bytes()).fold(0u8, |acc, (x, y)| acc | (x ^ y)) == 0
}

/// A valid token decides first: a paired phone comes through `tailscale serve`
/// as its owner's login too, and must still count as the phone. Without one,
/// a listed tailnet login is an admin.
async fn who(s: &AppState, headers: &HeaderMap, peer: &Peer) -> ApiResult<Who> {
    let token = bearer(headers);
    if !token.is_empty() && same(token, &s.token) {
        return Ok(Who::Admin);
    }
    if token.starts_with(pairing::TOKEN_PREFIX) {
        let (db, hash) = (s.db.clone(), pairing::hash(token));
        if let Some(phone) = blocking(move || Ok(read(&db)?.phone_by_token(&hash)?)).await? {
            return Ok(Who::Phone(phone));
        }
    }
    if tailnet_login(headers, peer).is_some_and(|l| s.admins.iter().any(|a| a.eq_ignore_ascii_case(l))) {
        return Ok(Who::Admin);
    }
    Ok(Who::Nobody)
}

async fn require_admin(s: &AppState, headers: &HeaderMap, peer: &Peer) -> ApiResult<()> {
    match who(s, headers, peer).await? {
        Who::Admin => Ok(()),
        Who::Phone(_) => Err(ApiError(StatusCode::FORBIDDEN, "a phone's token can only send readings".into())),
        Who::Nobody => Err(ApiError(
            StatusCode::UNAUTHORIZED,
            "admin is required: open the dashboard through Tailscale, or give the admin token".into(),
        )),
    }
}

fn now_ms() -> i64 {
    Local::now().timestamp_millis()
}

// ---- static files -------------------------------------------------------

async fn asset(name: &str) -> Response {
    let (body, kind): (&'static [u8], &str) = match name {
        "index.html" => (include_bytes!("../web/index.html"), "text/html; charset=utf-8"),
        "app.js" => (include_bytes!("../web/app.js"), "text/javascript; charset=utf-8"),
        "style.css" => (include_bytes!("../web/style.css"), "text/css; charset=utf-8"),
        "spec.css" => (spec::CSS.as_bytes(), "text/css; charset=utf-8"),
        "uplot.min.js" => (include_bytes!("../web/uplot.min.js"), "text/javascript; charset=utf-8"),
        "uplot.min.css" => (include_bytes!("../web/uplot.min.css"), "text/css; charset=utf-8"),
        _ => return StatusCode::NOT_FOUND.into_response(),
    };
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

// ---- parameters ---------------------------------------------------------

/// A time parameter: epoch ms, a local date (YYYY-MM-DD) or RFC 3339. A date
/// as an end means the end of that day.
fn parse_time(s: &str, end: bool) -> ApiResult<i64> {
    if let Ok(ms) = s.parse::<i64>() {
        return Ok(ms);
    }
    if let Ok(d) = NaiveDate::parse_from_str(s, "%Y-%m-%d") {
        let d = if end { d.succ_opt().ok_or_else(|| bad_request("date out of range"))? } else { d };
        return Ok(daily::midnight(&Local, d));
    }
    DateTime::parse_from_rfc3339(s)
        .map(|t| t.timestamp_millis())
        .map_err(|_| bad_request(format!("can't read the time {s:?}: use epoch ms, YYYY-MM-DD or RFC 3339")))
}

fn parse_metric(s: Option<&str>) -> ApiResult<Metric> {
    let s = s.ok_or_else(|| bad_request("metric is required"))?;
    Metric::from_key(s).ok_or_else(|| bad_request(format!("unknown metric {s:?}")))
}

fn local_date(ms: i64) -> NaiveDate {
    DateTime::from_timestamp_millis(ms).map(|t| t.with_timezone(&Local).date_naive()).unwrap_or_default()
}

#[derive(Deserialize, Default)]
struct Params {
    device: Option<String>,
    metric: Option<String>,
    range: Option<String>,
    from: Option<String>,
    to: Option<String>,
    bucket: Option<i64>,
    limit: Option<i64>,
    receiver: Option<String>,
    /// For `/api/changes`: the last sequence number already pulled.
    after: Option<i64>,
    /// With `range`: how many whole spans back the window ends (0: now).
    back: Option<i64>,
}

impl Params {
    fn receiver(&self) -> ApiResult<Receiver> {
        let s = self.receiver.as_deref().unwrap_or("");
        Receiver::parse(s).ok_or_else(|| bad_request(format!("receiver is all, desktop, phones or a phone's id, not {s:?}")))
    }

    fn device(&self) -> Option<String> {
        self.device.as_deref().filter(|d| !d.is_empty()).map(str::to_uppercase)
    }

    fn from(&self) -> ApiResult<Option<i64>> {
        self.from.as_deref().map(|s| parse_time(s, false)).transpose()
    }

    fn to(&self) -> ApiResult<Option<i64>> {
        self.to.as_deref().map(|s| parse_time(s, true)).transpose()
    }
}

// ---- read endpoints -----------------------------------------------------

async fn meta() -> Json<Value> {
    let metrics: Vec<Value> = Metric::ALL
        .iter()
        .map(|m| {
            json!({
                "key": m.key(),
                "label": m.label(),
                "unit": m.base_unit(),
                "decimals": m.decimals(),
                "guidance": m.guidance(),
                "bands": m.bands().iter().map(|b| json!({
                    "up_to": if b.up_to == f64::MAX { Value::Null } else { json!(b.up_to) },
                    "level": b.level.key(),
                    "label": b.label,
                    "range": b.range,
                    "aqi": b.aqi,
                    "color": b.level.hex(),
                })).collect::<Vec<_>>(),
            })
        })
        .collect();
    let ranges: Vec<Value> =
        trend::RANGES.iter().map(|(key, label, span)| json!({ "key": key, "label": label, "span": span })).collect();
    Json(json!({
        "metrics": metrics,
        "ranges": ranges,
        "aqi_pm25": spec::AQI_PM25,
        "gap": { "buckets": spec::GAP_BUCKETS, "min_ms": spec::GAP_MIN_MS },
        "receiver_slots": spec::RECEIVER_SLOTS,
    }))
}

async fn status(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let db = s.db.clone();
    let (count, first) = blocking(move || {
        let r = read(&db)?;
        Ok((r.count()?, r.first_time()?))
    })
    .await?;
    Ok(Json(json!({ "scanner": s.live.scanner(), "readings": count, "first": first, "now": now_ms() })))
}

async fn devices(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let db = s.db.clone();
    let devices = blocking(move || Ok(read(&db)?.devices()?)).await?;
    Ok(Json(json!(devices)))
}

/// The latest reading of each device (or of the one asked for).
async fn latest(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Json<Value>> {
    let db = s.db.clone();
    let want = p.device();
    let rx = p.receiver()?;
    let out = blocking(move || {
        let r = read(&db)?;
        let mut out = Vec::new();
        for d in r.devices()? {
            if want.as_ref().is_some_and(|w| *w != d.address) {
                continue;
            }
            let reading = r.latest(Some(&d.address), rx)?;
            out.push(json!({ "device": d, "reading": reading }));
        }
        Ok(out)
    })
    .await?;
    Ok(Json(json!(out)))
}

/// Raw readings, oldest first: the last hour unless from/to say otherwise.
async fn readings(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Json<Value>> {
    let now = now_ms();
    let from = p.from()?.unwrap_or(now - HOUR);
    let to = p.to()?.unwrap_or(now + DAY);
    let limit = p.limit.unwrap_or(5_000).clamp(1, 200_000);
    let db = s.db.clone();
    let device = p.device();
    let rx = p.receiver()?;
    let rows = blocking(move || Ok(read(&db)?.readings(device.as_deref(), rx, from, to, limit)?)).await?;
    Ok(Json(json!(rows)))
}

/// Average, min and max per bucket: `range` (1h … 1y, ending now) or from/to.
async fn series(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Json<Value>> {
    let metric = parse_metric(p.metric.as_deref())?;
    let now = now_ms();
    let window = match (&p.range, p.from()?, p.to()?) {
        (Some(r), _, _) => {
            let span = trend::range_span(r).ok_or_else(|| bad_request(format!("unknown range {r:?}")))?;
            let bucket = p.bucket.map(trend::nice_bucket).unwrap_or_else(|| trend::bucket_for(span));
            let back = p.back.unwrap_or(0);
            if !(0..=1000).contains(&back) {
                return Err(bad_request("back is 0 to 1000 spans"));
            }
            let end = now - back * span;
            trend::window_ending(end, span, bucket, trend::local_offset(end))
        }
        (None, Some(from), Some(to)) if to > from => trend::window_between(from, to, p.bucket, trend::local_offset(from)),
        _ => return Err(bad_request("give range, or from and to")),
    };
    let db = s.db.clone();
    let device = p.device();
    let rx = p.receiver()?;
    let points = blocking(move || Ok(read(&db)?.series(metric, device.as_deref(), rx, &window)?)).await?;
    // [start, avg, min, max, count, [[phone id or null, count], …]]
    let points: Vec<Value> =
        points.iter().map(|b| json!([b.start, b.avg, b.min, b.max, b.count, b.receivers])).collect();
    Ok(Json(json!({ "metric": metric.key(), "window": window, "points": points })))
}

/// Per local day: average, range and time in each band. Defaults to the last year.
async fn daily_summary(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Json<Value>> {
    let metric = parse_metric(p.metric.as_deref())?;
    let today = Local::now().date_naive();
    let date = |v: &Option<String>| -> ApiResult<Option<NaiveDate>> {
        v.as_deref()
            .map(|s| NaiveDate::parse_from_str(s, "%Y-%m-%d").map_err(|_| bad_request("dates are YYYY-MM-DD")))
            .transpose()
    };
    let last = date(&p.to)?.unwrap_or(today);
    let first = date(&p.from)?.unwrap_or(last - chrono::Duration::days(364));
    if first > last || (last - first).num_days() > 3 * 366 {
        return Err(bad_request("from must be before to, at most three years apart"));
    }
    let db = s.db.clone();
    let device = p.device();
    let rx = p.receiver()?;
    let days = blocking(move || {
        let bounds = daily::days(&Local, first, last);
        let (Some(start), Some(end)) = (bounds.first().map(|d| d.1), bounds.last().map(|d| d.2)) else {
            return Ok(Vec::new());
        };
        let values = read(&db)?.values(metric, device.as_deref(), rx, start, end)?;
        Ok(daily::summarize(metric, &values, &bounds))
    })
    .await?;
    Ok(Json(json!({
        "metric": metric.key(),
        "from": first.to_string(),
        "to": last.to_string(),
        "days": days,
    })))
}

/// Readings as CSV in Go Live's export format, streamed.
async fn export(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Response> {
    let from = p.from()?.unwrap_or(0);
    let to = p.to()?.unwrap_or(i64::MAX);
    let device = p.device();
    let receiver = p.receiver()?;
    let db = s.db.clone();
    let reader = read(&db)?;
    let names: std::collections::HashMap<i64, String> =
        reader.phones()?.into_iter().map(|p| (p.id, csv::field(&p.name))).collect();
    let (tx, rx) = tokio::sync::mpsc::channel::<Result<Bytes, Infallible>>(8);
    tokio::task::spawn_blocking(move || {
        let mut chunk = String::with_capacity(64 * 1024);
        chunk.push_str(csv::HEADER);
        chunk.push_str(",receiver\n");
        let result = reader.for_each(device.as_deref(), receiver, from, to, |r| {
            chunk.push_str(&csv::local_row(&r));
            chunk.push(',');
            chunk.push_str(match r.phone_id {
                None => "desktop",
                Some(id) => names.get(&id).map_or("phone", String::as_str),
            });
            chunk.push('\n');
            if chunk.len() >= 60 * 1024 {
                let full = std::mem::replace(&mut chunk, String::with_capacity(64 * 1024));
                return tx.blocking_send(Ok(Bytes::from(full))).is_ok();
            }
            true
        });
        if let Err(e) = result {
            eprintln!("export: {e}");
        }
        let _ = tx.blocking_send(Ok(Bytes::from(chunk)));
    });
    let name = format!(
        "golive-{}-{}.csv",
        if from == 0 { "start".to_string() } else { local_date(from).format("%Y%m%d").to_string() },
        local_date(to.min(now_ms())).format("%Y%m%d")
    );
    let mut response = Body::from_stream(ReceiverStream::new(rx)).into_response();
    let h = response.headers_mut();
    h.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/csv; charset=utf-8"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{name}\"")) {
        h.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(response)
}

/// New readings over Server-Sent Events, starting with the scanner's state.
async fn live(State(s): State<AppState>) -> Sse<impl Stream<Item = Result<SseEvent, Infallible>>> {
    let first = futures_util::stream::once(std::future::ready(Event::Scanner(s.live.scanner())));
    let rest = BroadcastStream::new(s.live.subscribe()).filter_map(|e| std::future::ready(e.ok()));
    let stream = first.chain(rest).map(|e| {
        let name = match &e {
            Event::Reading(_) => "reading",
            Event::Device(_) => "device",
            Event::Scanner(_) => "scanner",
            Event::Phone(_) => "phone",
        };
        Ok(SseEvent::default().event(name).json_data(&e).unwrap_or_default())
    });
    Sse::new(stream).keep_alive(KeepAlive::new().interval(Duration::from_secs(20)))
}

// ---- write endpoints ----------------------------------------------------

/// Readings newer than this go out to open dashboards when pushed.
const LIVE_PUSH_MS: i64 = 15 * 60 * 1000;

/// Checks and normalizes a pushed or imported reading from `phone` (None:
/// the desktop).
fn accept(mut r: Reading, phone: Option<i64>, now: i64) -> Result<Reading, String> {
    // Anything before 2020 or more than a day ahead is a broken clock.
    if r.time < 1_577_836_800_000 || r.time > now + DAY {
        return Err(format!("time {} is out of range", r.time));
    }
    r.device = r.device.trim().to_uppercase();
    if r.device.is_empty() || r.device.len() > 64 {
        return Err("device is required".into());
    }
    if !(0..=255).contains(&r.packet_id) {
        return Err(format!("packet_id {} is out of range", r.packet_id));
    }
    r.phone_id = phone;
    Ok(r)
}

/// Readings pushed by a paired phone: a JSON array (or one object).
async fn push(State(s): State<AppState>, peer: Peer, headers: HeaderMap, body: Bytes) -> ApiResult<Json<Value>> {
    let phone = match who(&s, &headers, &peer).await? {
        Who::Phone(p) => p,
        Who::Admin => {
            return Err(ApiError(StatusCode::FORBIDDEN, "readings come from a paired phone, with its own token".into()));
        }
        Who::Nobody => return Err(ApiError(StatusCode::UNAUTHORIZED, "a paired phone's token is required".into())),
    };
    let value: Value = serde_json::from_slice(&body).map_err(|e| bad_request(format!("bad JSON: {e}")))?;
    let items = match value {
        Value::Array(items) => items,
        one => vec![one],
    };
    let now = now_ms();
    let mut good = Vec::with_capacity(items.len());
    let mut rejected = Vec::new();
    for (i, item) in items.into_iter().enumerate() {
        match serde_json::from_value::<Reading>(item).map_err(|e| e.to_string()).and_then(|r| accept(r, Some(phone.id), now)) {
            Ok(r) => good.push(r),
            Err(e) => rejected.push(json!({ "index": i, "error": e })),
        }
    }
    let db = s.db.clone();
    let live = s.live.clone();
    let (new, dup) = blocking(move || {
        let mut fresh = Vec::new();
        let mut store = db.write();
        let counts = store.insert_all(&good, |r| {
            if now - r.time < LIVE_PUSH_MS {
                fresh.push(r.clone());
            }
        })?;
        store.touch_phone(phone.id, now)?;
        live.send(Event::Phone(Phone { last_push: Some(now), ..phone }));
        for r in fresh.into_iter().rev().take(50).rev() {
            live.send(Event::Reading(r));
        }
        Ok(counts)
    })
    .await?;
    Ok(Json(json!({ "accepted": new, "duplicates": dup, "rejected": rejected })))
}

/// A CSV export (Go Live on the phone, the desktop, or this server) as the
/// request body; `receiver` (desktop or a phone's id) says who heard it.
async fn import(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Query(p): Query<Params>,
    body: Bytes,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers, &peer).await?;
    let phone = match p.receiver()? {
        Receiver::Desktop => None,
        Receiver::Phone(id) => Some(id),
        _ => return Err(bad_request("say who heard these readings: receiver=desktop or a phone's id")),
    };
    let db = s.db.clone();
    let result = blocking(move || {
        if let Some(id) = phone
            && read(&db)?.phone(id)?.is_none()
        {
            return Err(bad_request(format!("there's no phone {id}")));
        }
        let text = std::str::from_utf8(&body).map_err(|_| bad_request("the file isn't UTF-8 text"))?;
        import_csv(&db, text, phone).map_err(bad_request)
    })
    .await?;
    Ok(Json(result))
}

/// Imports CSV text heard by `phone` (None: the desktop); shared with the
/// `import` command.
pub fn import_csv(db: &Db, text: &str, phone: Option<i64>) -> Result<Value, String> {
    let parsed = csv::parse(text)?;
    let now = now_ms();
    let mut errors: Vec<(usize, String)> = parsed.errors;
    let mut good = Vec::with_capacity(parsed.readings.len());
    // Line numbers of readings, for errors from `accept`: data starts on line 2.
    for (i, r) in parsed.readings.into_iter().enumerate() {
        match accept(r, phone, now) {
            Ok(r) => good.push(r),
            Err(e) => errors.push((i + 2, e)),
        }
    }
    let (new, dup) = db.write().insert_all(&good, |_| {}).map_err(|e| format!("database: {e}"))?;
    errors.sort();
    Ok(json!({
        "accepted": new,
        "duplicates": dup,
        "errors": errors.len(),
        "first_errors": errors.iter().take(5).map(|(line, e)| format!("line {line}: {e}")).collect::<Vec<_>>(),
    }))
}

/// Everything stored after sequence `after`, in the order it changed, for a
/// phone's copy of the whole history: `{readings, next, remaining, phones}`.
/// Each reading carries its `phone_id` (null: the desktop) and `seq`.
async fn changes(State(s): State<AppState>, Query(p): Query<Params>) -> ApiResult<Json<Value>> {
    let after = p.after.unwrap_or(0).max(0);
    let limit = p.limit.unwrap_or(5_000).clamp(1, 20_000);
    let db = s.db.clone();
    let (rows, remaining, phones) = blocking(move || {
        let r = read(&db)?;
        let rows = r.changes(after, limit)?;
        let next = rows.last().map_or(after, |(seq, _)| *seq);
        Ok((rows, r.changes_after(next)?, r.phones()?))
    })
    .await?;
    let next = rows.last().map_or(after, |(seq, _)| *seq);
    let readings: Vec<Value> = rows
        .into_iter()
        .map(|(seq, r)| {
            let mut v = json!(r);
            v["seq"] = json!(seq);
            v
        })
        .collect();
    Ok(Json(json!({ "readings": readings, "next": next, "remaining": remaining, "phones": phones })))
}

/// A Go's temperature correction, as a paired phone read or wrote it.
async fn report_correction(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Path(address): Path<String>,
    Json(c): Json<Correction>,
) -> ApiResult<Json<Value>> {
    if matches!(who(&s, &headers, &peer).await?, Who::Nobody) {
        return Err(ApiError(StatusCode::UNAUTHORIZED, "a paired phone's token is required".into()));
    }
    if !(c.scale.is_finite() && c.intercept.is_finite()) {
        return Err(bad_request("scale and intercept must be numbers"));
    }
    let address = address.trim().to_uppercase();
    let (db, live) = (s.db.clone(), s.live.clone());
    let device = blocking(move || {
        let store = db.write();
        store.set_correction(&address, &c)?;
        let d = store.devices()?.into_iter().find(|d| d.address == address);
        if let Some(d) = &d {
            live.send(Event::Device(d.clone()));
        }
        Ok(d)
    })
    .await?;
    Ok(Json(json!(device)))
}

// ---- phones -------------------------------------------------------------

/// Whether this browser has admin, and which phone a phone's token is.
async fn me(State(s): State<AppState>, peer: Peer, headers: HeaderMap) -> ApiResult<Json<Value>> {
    let tailnet = tailnet_login(&headers, &peer).is_some();
    Ok(Json(match who(&s, &headers, &peer).await? {
        Who::Admin => json!({ "admin": true, "tailnet": tailnet, "phone": null }),
        Who::Phone(p) => json!({ "admin": false, "tailnet": tailnet, "phone": p }),
        Who::Nobody => json!({ "admin": false, "tailnet": tailnet, "phone": null }),
    }))
}

/// Paired phones, removed ones included, so their readings keep a name.
async fn phones(State(s): State<AppState>) -> ApiResult<Json<Value>> {
    let db = s.db.clone();
    Ok(Json(json!(blocking(move || Ok(read(&db)?.phones()?)).await?)))
}

#[derive(Deserialize)]
struct NameBody {
    name: String,
}

/// The address a pairing link sends the phone to: the config's `phone_url`,
/// or the tailnet address this request came in at.
fn server_url(s: &AppState, headers: &HeaderMap, peer: &Peer) -> ApiResult<String> {
    if let Some(url) = &s.phone_url {
        return Ok(url.to_string());
    }
    let host = headers.get("x-forwarded-host").and_then(|v| v.to_str().ok());
    match (tailnet_login(headers, peer), host) {
        (Some(_), Some(host)) => Ok(format!("https://{host}")),
        _ => Err(bad_request(
            "open the dashboard at its Tailscale address to pair, or set phone_url in the server's config",
        )),
    }
}

/// A new token for phone `id`, as the pairing link and its QR code.
fn pairing_reply(phone: Phone, token: &str, server: &str) -> ApiResult<Json<Value>> {
    let url = pairing::pair_url(server, phone.id, &phone.name, token);
    let qr = pairing::qr_svg(&url).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    Ok(Json(json!({ "phone": phone, "url": url, "qr": qr })))
}

fn new_token() -> ApiResult<String> {
    pairing::new_token().map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("can't make a token: {e}")))
}

async fn add_phone(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Json(body): Json<NameBody>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers, &peer).await?;
    let name = pairing::clean_name(&body.name).map_err(bad_request)?;
    let server = server_url(&s, &headers, &peer)?;
    let token = new_token()?;
    let (db, live, hash) = (s.db.clone(), s.live.clone(), pairing::hash(&token));
    let phone = blocking(move || {
        let store = db.write();
        let id = store.add_phone(&name, &hash, now_ms())?;
        let phone = store.phone(id)?.ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "lost the phone".into()))?;
        live.send(Event::Phone(phone.clone()));
        Ok(phone)
    })
    .await?;
    pairing_reply(phone, &token, &server)
}

/// Pairs a phone again with a new token; the old one stops working.
async fn repair_phone(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers, &peer).await?;
    let server = server_url(&s, &headers, &peer)?;
    let token = new_token()?;
    let (db, live, hash) = (s.db.clone(), s.live.clone(), pairing::hash(&token));
    let phone = blocking(move || {
        let store = db.write();
        if !store.repair_phone(id, &hash, now_ms())? {
            return Err(ApiError(StatusCode::NOT_FOUND, format!("there's no phone {id}")));
        }
        let phone = store.phone(id)?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("there's no phone {id}")))?;
        live.send(Event::Phone(phone.clone()));
        Ok(phone)
    })
    .await?;
    pairing_reply(phone, &token, &server)
}

async fn rename_phone(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Path(id): Path<i64>,
    Json(body): Json<NameBody>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers, &peer).await?;
    let name = pairing::clean_name(&body.name).map_err(bad_request)?;
    let (db, live) = (s.db.clone(), s.live.clone());
    let phone = blocking(move || {
        let store = db.write();
        store.rename_phone(id, &name)?;
        let phone = store.phone(id)?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("there's no phone {id}")))?;
        live.send(Event::Phone(phone.clone()));
        Ok(phone)
    })
    .await?;
    Ok(Json(json!(phone)))
}

/// Removes a phone: its token stops working; its readings stay, under its name.
async fn remove_phone(
    State(s): State<AppState>,
    peer: Peer,
    headers: HeaderMap,
    Path(id): Path<i64>,
) -> ApiResult<Json<Value>> {
    require_admin(&s, &headers, &peer).await?;
    let (db, live) = (s.db.clone(), s.live.clone());
    let phone = blocking(move || {
        let store = db.write();
        store.revoke_phone(id, now_ms())?;
        let phone = store.phone(id)?.ok_or_else(|| ApiError(StatusCode::NOT_FOUND, format!("there's no phone {id}")))?;
        live.send(Event::Phone(phone.clone()));
        Ok(phone)
    })
    .await?;
    Ok(Json(json!(phone)))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::db::tests::{TempDb, temp_db};
    use axum::http::Request;
    use http_body_util::BodyExt;
    use tower::ServiceExt;

    const TOKEN: &str = "secret";
    const ADMIN_LOGIN: &str = "owner@example.com";
    const SERVER: &str = "https://host.example.ts.net";

    fn app() -> (Router, TempDb) {
        let t = temp_db();
        let state = AppState {
            db: t.db.clone(),
            live: Arc::new(Live::new()),
            token: TOKEN.into(),
            admins: vec![ADMIN_LOGIN.to_string()].into(),
            phone_url: Some(SERVER.into()),
        };
        (router(state), t)
    }

    async fn call(app: &Router, req: Request<Body>) -> (StatusCode, String) {
        let res = app.clone().oneshot(req).await.unwrap();
        let status = res.status();
        let body = res.into_body().collect().await.unwrap().to_bytes();
        (status, String::from_utf8_lossy(&body).into_owned())
    }

    async fn call_json(app: &Router, req: Request<Body>) -> (StatusCode, Value) {
        let (status, body) = call(app, req).await;
        (status, serde_json::from_str(&body).unwrap_or(Value::Null))
    }

    fn get(uri: &str) -> Request<Body> {
        Request::get(uri).body(Body::empty()).unwrap()
    }

    fn request(method: &str, uri: &str, token: Option<&str>, body: String) -> Request<Body> {
        let mut b = Request::builder().method(method).uri(uri).header(header::CONTENT_TYPE, "application/json");
        if let Some(t) = token {
            b = b.header(header::AUTHORIZATION, format!("Bearer {t}"));
        }
        b.body(Body::from(body)).unwrap()
    }

    fn post(uri: &str, token: Option<&str>, body: String) -> Request<Body> {
        request("POST", uri, token, body)
    }

    /// As `tailscale serve` (peer on loopback) or a LAN client sends it.
    fn from(mut req: Request<Body>, peer: &str, login: Option<&str>) -> Request<Body> {
        req.extensions_mut().insert(ConnectInfo(peer.parse::<SocketAddr>().unwrap()));
        if let Some(l) = login {
            req.headers_mut().insert("tailscale-user-login", HeaderValue::from_str(l).unwrap());
            req.headers_mut().insert("x-forwarded-host", HeaderValue::from_static("host.example.ts.net"));
        }
        req
    }

    fn pushed(time: i64, packet_id: i64) -> String {
        json!([{ "time": time, "device": "10:bd:a3:e5:10:1a", "packet_id": packet_id, "co2": 640, "pm25": 4, "phone_id": 99 }])
            .to_string()
    }

    /// Pairs a phone with the admin token; returns its id and token.
    async fn pair(app: &Router, name: &str) -> (i64, String) {
        let (status, v) = call_json(app, post("/api/phones", Some(TOKEN), json!({ "name": name }).to_string())).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        let url = v["url"].as_str().unwrap();
        let token = url.split("token=").nth(1).unwrap().to_string();
        (v["phone"]["id"].as_i64().unwrap(), token)
    }

    /// Shared with Go Live's VectorsTest: what a phone sends, and what the server answers.
    #[tokio::test]
    async fn shared_push_vectors() {
        let v = crate::vectors::load("api/push.json");
        let (app, _t) = app();
        let (_, token) = pair(&app, "Pixel").await;
        let (status, got) = call_json(&app, post("/api/readings", Some(&token), v["request"].to_string())).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got, v["response"]);
    }

    /// Shared with Go Live's VectorsTest: a page of changes, as the phone pulls it.
    #[tokio::test]
    async fn shared_changes_vectors() {
        let v = crate::vectors::load("api/changes.json");
        let (app, t) = app();
        for p in v["phones"].as_array().unwrap() {
            t.db.write().add_phone(p["name"].as_str().unwrap(), "hash", p["paired_at"].as_i64().unwrap()).unwrap();
        }
        for row in v["rows"].as_array().unwrap() {
            let r = Reading { phone_id: row["receiver"].as_i64(), ..crate::vectors::reading(&row["reading"]) };
            t.db.write().insert(&r).unwrap();
        }
        let (status, got) = call_json(&app, get("/api/changes?after=0&limit=2")).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(got, v["response"], "got {got}");
    }

    #[tokio::test]
    async fn only_paired_phones_push() {
        let (app, _t) = app();
        let now = now_ms();
        assert_eq!(call(&app, post("/api/readings", None, pushed(now, 1))).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&app, post("/api/readings", Some("wrong"), pushed(now, 1))).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&app, post("/api/readings", Some("glp_wrong"), pushed(now, 1))).await.0, StatusCode::UNAUTHORIZED);
        // The admin token pairs phones but doesn't send readings.
        assert_eq!(call(&app, post("/api/readings", Some(TOKEN), pushed(now, 1))).await.0, StatusCode::FORBIDDEN);

        let (id, token) = pair(&app, "Pixel 8").await;
        let (status, v) = call_json(&app, post("/api/readings", Some(&token), pushed(now, 1))).await;
        assert_eq!((status, v["accepted"].as_i64()), (StatusCode::OK, Some(1)), "{v}");
        // The same measurement again is a duplicate.
        let (_, v) = call_json(&app, post("/api/readings", Some(&token), pushed(now + 3_000, 1))).await;
        assert_eq!(v["duplicates"], 1, "{v}");
        // Stored as the phone's, whatever phone_id it claimed, and its sync recorded.
        let (_, v) = call_json(&app, get("/api/readings")).await;
        assert_eq!(v[0]["phone_id"], id);
        let (_, v) = call_json(&app, get("/api/phones")).await;
        assert_eq!((v[0]["name"].as_str(), v[0]["readings"].as_i64()), (Some("Pixel 8"), Some(1)));
        assert!(v[0]["last_push"].as_i64().is_some());
        // A phone's token can't pair or import.
        assert_eq!(
            call(&app, post("/api/phones", Some(&token), json!({ "name": "x" }).to_string())).await.0,
            StatusCode::FORBIDDEN
        );
        let (_, v) = call_json(&app, request("GET", "/api/me", Some(&token), String::new())).await;
        assert_eq!((v["admin"].as_bool(), v["phone"]["id"].as_i64()), (Some(false), Some(id)));

        // Removed: its token stops working, its readings stay.
        assert_eq!(call(&app, request("DELETE", &format!("/api/phones/{id}"), Some(TOKEN), String::new())).await.0, StatusCode::OK);
        assert_eq!(call(&app, post("/api/readings", Some(&token), pushed(now, 2))).await.0, StatusCode::UNAUTHORIZED);
        let (_, v) = call_json(&app, get("/api/phones")).await;
        assert_eq!(v[0]["readings"], 1);
        // Pairing again gives a working token for the same phone.
        let (_, v) = call_json(&app, post(&format!("/api/phones/{id}/pair"), Some(TOKEN), String::new())).await;
        let token = v["url"].as_str().unwrap().split("token=").nth(1).unwrap().to_string();
        assert_eq!(call(&app, post("/api/readings", Some(&token), pushed(now, 2))).await.0, StatusCode::OK);
    }

    #[tokio::test]
    async fn tailnet_admin_needs_serve_and_a_listed_login() {
        let (app, _t) = app();
        let body = || json!({ "name": "Pixel" }).to_string();
        // Through tailscale serve, as the owner: admin, and the link goes to the server.
        let (status, v) = call_json(&app, from(post("/api/phones", None, body()), "127.0.0.1:50000", Some(ADMIN_LOGIN))).await;
        assert_eq!(status, StatusCode::OK, "{v}");
        assert!(v["url"].as_str().unwrap().starts_with("golive://pair?v=1&url=https%3A%2F%2Fhost.example.ts.net&id=1&name=Pixel&token=glp_"));
        assert!(v["qr"].as_str().unwrap().contains("<svg"));
        // The same header from a LAN client counts for nothing.
        let lan = from(post("/api/phones", None, body()), "192.168.0.20:50000", Some(ADMIN_LOGIN));
        assert_eq!(call(&app, lan).await.0, StatusCode::UNAUTHORIZED);
        // Another tailnet user isn't an admin.
        let other = from(post("/api/phones", None, body()), "127.0.0.1:50000", Some("guest@example.com"));
        assert_eq!(call(&app, other).await.0, StatusCode::UNAUTHORIZED);
        let (_, v) = call_json(&app, from(get("/api/me"), "127.0.0.1:50000", Some(ADMIN_LOGIN))).await;
        assert_eq!((v["admin"].as_bool(), v["tailnet"].as_bool()), (Some(true), Some(true)));
        let (_, v) = call_json(&app, from(get("/api/me"), "192.168.0.20:50000", None)).await;
        assert_eq!(v["admin"], false);
    }

    #[tokio::test]
    async fn a_phone_through_tailscale_is_still_the_phone() {
        // The owner's phone comes through serve with the owner's login and its own token.
        let (app, _t) = app();
        let (id, token) = pair(&app, "Pixel").await;
        let me = from(request("GET", "/api/me", Some(&token), String::new()), "127.0.0.1:50000", Some(ADMIN_LOGIN));
        let (_, v) = call_json(&app, me).await;
        assert_eq!(v["phone"]["id"], id, "{v}");
        let push = from(post("/api/readings", Some(&token), pushed(now_ms(), 1)), "127.0.0.1:50000", Some(ADMIN_LOGIN));
        let (status, v) = call_json(&app, push).await;
        assert_eq!((status, v["accepted"].as_i64()), (StatusCode::OK, Some(1)), "{v}");
        // A stale or wrong token in the dashboard still leaves the owner an admin.
        let stale = from(request("GET", "/api/me", Some("glp_stale"), String::new()), "127.0.0.1:50000", Some(ADMIN_LOGIN));
        assert_eq!(call_json(&app, stale).await.1["admin"], true);
    }

    #[tokio::test]
    async fn phones_pull_changes_compressed_and_push_gzip() {
        use std::io::{Read, Write};
        let (app, _t) = app();
        let (id, token) = pair(&app, "Pixel").await;
        let now = now_ms();
        // A gzip-compressed push.
        let mut gz = flate2::write::GzEncoder::new(Vec::new(), flate2::Compression::default());
        gz.write_all(pushed(now, 1).as_bytes()).unwrap();
        let mut req = post("/api/readings", Some(&token), String::new());
        *req.body_mut() = Body::from(gz.finish().unwrap());
        req.headers_mut().insert(header::CONTENT_ENCODING, HeaderValue::from_static("gzip"));
        let (status, v) = call_json(&app, req).await;
        assert_eq!((status, v["accepted"].as_i64()), (StatusCode::OK, Some(1)), "{v}");
        // Pulling, gzip-compressed when asked.
        let mut req = get("/api/changes?after=0");
        req.headers_mut().insert(header::ACCEPT_ENCODING, HeaderValue::from_static("gzip"));
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.headers().get(header::CONTENT_ENCODING).unwrap(), "gzip");
        let bytes = res.into_body().collect().await.unwrap().to_bytes();
        let mut text = String::new();
        flate2::read::GzDecoder::new(&bytes[..]).read_to_string(&mut text).unwrap();
        let v: Value = serde_json::from_str(&text).unwrap();
        assert_eq!((v["readings"][0]["seq"].as_i64(), v["readings"][0]["phone_id"].as_i64()), (Some(1), Some(id)));
        assert_eq!((v["next"].as_i64(), v["remaining"].as_i64()), (Some(1), Some(0)));
        assert_eq!(v["phones"][0]["name"], "Pixel");
        let (_, v) = call_json(&app, get("/api/changes?after=1")).await;
        assert_eq!(v["readings"], json!([]));
        // The phone reports the Go's correction; the dashboard sees it.
        let c = json!({ "custom": true, "scale": 1.0, "intercept": -1.5, "checked_at": now }).to_string();
        assert_eq!(call(&app, post("/api/devices/10:bd:a3:e5:10:1a/correction", None, c.clone())).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&app, post("/api/devices/10:bd:a3:e5:10:1a/correction", Some(&token), c)).await.0, StatusCode::OK);
        let (_, v) = call_json(&app, get("/api/devices")).await;
        assert_eq!(v[0]["correction"]["intercept"], -1.5);
    }

    #[tokio::test]
    async fn rejects_readings_with_broken_clocks() {
        let (app, _t) = app();
        let (_, token) = pair(&app, "Pixel").await;
        let (_, body) = call(&app, post("/api/readings", Some(&token), pushed(1_000, 1))).await;
        assert!(body.contains("\"accepted\":0") && body.contains("out of range"), "{body}");
    }

    #[tokio::test]
    async fn csv_round_trips_through_import_and_export() {
        let (app, _t) = app();
        let now = now_ms();
        let rows: Vec<String> = (0..3)
            .map(|i| {
                csv::local_row(&Reading {
                    time: now - (3 - i) * 60_000,
                    device: "10:BD:A3:E5:10:1A".into(),
                    packet_id: i,
                    co2: Some(600.0 + i as f64),
                    temperature: Some(21.25),
                    ..Default::default()
                })
            })
            .collect();
        let text = format!("{}\n{}\n", csv::HEADER, rows.join("\n"));
        // Imports need admin and say who heard the readings.
        assert_eq!(call(&app, post("/api/import?receiver=desktop", None, text.clone())).await.0, StatusCode::UNAUTHORIZED);
        assert_eq!(call(&app, post("/api/import", Some(TOKEN), text.clone())).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(call(&app, post("/api/import?receiver=7", Some(TOKEN), text.clone())).await.0, StatusCode::BAD_REQUEST);
        let (status, body) = call(&app, post("/api/import?receiver=desktop", Some(TOKEN), text.clone())).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        assert!(body.contains("\"accepted\":3"), "{body}");
        let (status, exported) = call(&app, get("/api/export.csv")).await;
        assert_eq!(status, StatusCode::OK);
        let with_receiver: String = text.lines().enumerate().map(|(i, l)| {
            format!("{l},{}\n", if i == 0 { "receiver" } else { "desktop" })
        }).collect();
        assert_eq!(exported, with_receiver);
        let (_, body) = call(&app, post("/api/import?receiver=desktop", Some(TOKEN), exported)).await;
        assert!(body.contains("\"duplicates\":3"), "{body}");
    }

    #[tokio::test]
    async fn filters_by_receiver() {
        let (app, _t) = app();
        let now = now_ms();
        let (id, token) = pair(&app, "Pixel").await;
        call(&app, post("/api/readings", Some(&token), pushed(now - 120_000, 9))).await;
        let (_, v) = call_json(&app, get("/api/series?metric=co2&range=1h")).await;
        assert_eq!(v["points"][0][5], json!([[id, 1]]));
        let (_, v) = call_json(&app, get("/api/series?metric=co2&range=1h&receiver=desktop")).await;
        assert_eq!(v["points"], json!([]));
        let (_, v) = call_json(&app, get(&format!("/api/daily?metric=co2&receiver={id}"))).await;
        assert_eq!(v["days"][0]["receiver_ms"][0][0], id, "{v}");
        let (_, v) = call_json(&app, get("/api/latest?receiver=desktop")).await;
        assert_eq!(v[0]["reading"], Value::Null);
        let (_, csv) = call(&app, get("/api/export.csv?receiver=phones")).await;
        assert!(csv.lines().nth(1).unwrap().ends_with(",Pixel"), "{csv}");
        assert_eq!(call(&app, get("/api/readings?receiver=bogus")).await.0, StatusCode::BAD_REQUEST);
    }

    #[tokio::test]
    async fn serves_series_daily_latest_and_the_page() {
        let (app, _t) = app();
        let now = now_ms();
        let (_, token) = pair(&app, "Pixel").await;
        call(&app, post("/api/readings", Some(&token), pushed(now - 120_000, 9))).await;
        let (status, body) = call(&app, get("/api/series?metric=co2&range=1h")).await;
        assert_eq!(status, StatusCode::OK, "{body}");
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["points"][0][1], 640.0);
        assert_eq!(v["window"]["bucket"], 60_000);
        // A day back: the same span, ending a day earlier, without the reading.
        let (_, v) = call_json(&app, get("/api/series?metric=co2&range=24h&back=1")).await;
        let w = &v["window"];
        assert_eq!(w["to"].as_i64().unwrap() - w["from"].as_i64().unwrap(), 24 * 3_600_000);
        assert!(w["to"].as_i64().unwrap() <= now - 23 * 3_600_000, "{v}");
        assert_eq!(v["points"], json!([]));

        let (_, body) = call(&app, get("/api/daily?metric=co2")).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v["days"].as_array().unwrap().len(), 1, "{body}");

        let (_, body) = call(&app, get("/api/latest")).await;
        let v: Value = serde_json::from_str(&body).unwrap();
        assert_eq!(v[0]["device"]["address"], "10:BD:A3:E5:10:1A");
        assert_eq!(v[0]["reading"]["pm25"], 4.0);

        assert_eq!(call(&app, get("/api/series?metric=nope&range=1h")).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(call(&app, get("/api/series?metric=co2")).await.0, StatusCode::BAD_REQUEST);
        let (status, page) = call(&app, get("/")).await;
        assert_eq!(status, StatusCode::OK);
        assert!(page.contains("<!DOCTYPE html>"));
        let (_, meta) = call(&app, get("/api/meta")).await;
        assert!(meta.contains("\"pm25\"") && meta.contains("#0ca30c"));
    }
}
