use std::collections::BTreeSet;
use std::convert::Infallible;
use std::error::Error as StdError;
use std::io;
use std::pin::Pin;
use std::sync::Arc;
use std::task::{Context, Poll, ready};
use std::time::Duration;

use bytes::Bytes;
use http::header::{self, HeaderMap, HeaderName, HeaderValue};
use http::{Method, Request, Response, StatusCode, Uri};
use http_body::{Body, Frame, SizeHint};
use http_body_util::{BodyExt, Full, combinators::UnsyncBoxBody};
use hyper::body::Incoming;
use hyper::service::service_fn;
use hyper_util::rt::{TokioIo, TokioTimer};
use tokio::sync::Semaphore;
use url::Url;

use crate::peer;
use crate::redact::{Forms, Redactor};
use crate::serve::{AFTER_A_FAILED_ACCEPT, Allowed, Broker, Pass};
use crate::service::ServiceConfig;
use crate::source::Value;

const MOST_CONNECTIONS: usize = 256;
const CONNECT_BOUND: Duration = Duration::from_secs(15);
const OF_ONE_CONNECTION: [&str; 9] = [
    "connection",
    "keep-alive",
    "proxy-authenticate",
    "proxy-authorization",
    "proxy-connection",
    "te",
    "trailer",
    "transfer-encoding",
    "upgrade",
];
const NOT_PASSED_ON: [HeaderName; 6] = [
    header::HOST,
    header::AUTHORIZATION,
    header::ACCEPT_ENCODING,
    header::EXPECT,
    header::RANGE,
    header::COOKIE,
];

const ACCESS_IS_OVER: &str = "the access ended while the request ran";

type Closed = Pin<Box<dyn Future<Output = ()> + Send>>;
type AnyError = Box<dyn StdError + Send + Sync>;
type Callers = Arc<BTreeSet<String>>;
type AnyBody = UnsyncBoxBody<Bytes, AnyError>;

struct Refused(StatusCode, String);

pub fn start(listener: std::net::TcpListener, broker: Arc<Broker>) -> io::Result<()> {
    let clients = Clients::new().map_err(io::Error::other)?;
    listener.set_nonblocking(true)?;
    let runtime = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()?;
    std::thread::spawn(move || {
        if let Err(e) = runtime.block_on(accept(listener, broker, clients)) {
            eprintln!("broker: {e}");
            std::process::exit(1);
        }
    });
    Ok(())
}

#[derive(Clone)]
struct Clients {
    outside: reqwest::Client,
    this_machine: reqwest::Client,
}

impl Clients {
    fn new() -> reqwest::Result<Clients> {
        let client = || {
            reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .connect_timeout(CONNECT_BOUND)
        };
        Ok(Clients {
            outside: client().https_only(true).build()?,
            this_machine: client().no_proxy().build()?,
        })
    }

    fn to(&self, url: &Url) -> &reqwest::Client {
        if url.scheme() == "https" {
            &self.outside
        } else {
            &self.this_machine
        }
    }
}

async fn accept(
    listener: std::net::TcpListener,
    broker: Arc<Broker>,
    clients: Clients,
) -> io::Result<()> {
    let listener = tokio::net::TcpListener::from_std(listener)?;
    let room = Arc::new(Semaphore::new(MOST_CONNECTIONS));
    loop {
        let place = room.clone().acquire_owned().await;
        let (stream, from) = match listener.accept().await {
            Ok(accepted) => accepted,
            Err(e) => {
                eprintln!("broker: {e}");
                tokio::time::sleep(AFTER_A_FAILED_ACCEPT).await;
                continue;
            }
        };
        let (broker, clients) = (broker.clone(), clients.clone());
        tokio::spawn(async move {
            let _place = place;
            let to = broker.port;
            let look = move || peer::task_uids(from.port(), to);
            let callers: Callers = match tokio::task::spawn_blocking(look).await {
                Ok(Ok(callers)) => Arc::new(callers),
                Ok(Err(why)) => return eprintln!("broker: closed a connection: {why}"),
                Err(_) => return,
            };
            let service = service_fn(move |request| {
                let (broker, clients) = (broker.clone(), clients.clone());
                let callers = callers.clone();
                async move {
                    let answer = answer(request, broker, clients, callers).await;
                    Ok::<_, Infallible>(answer.unwrap_or_else(refusal))
                }
            });
            let _ = hyper::server::conn::http1::Builder::new()
                .timer(TokioTimer::new())
                .serve_connection(TokioIo::new(stream), service)
                .await;
        });
    }
}

fn refusal(Refused(status, why): Refused) -> Response<AnyBody> {
    let text = format!("fleet broker: {why}\n");
    let body = Full::new(Bytes::from(text))
        .map_err(|never: Infallible| match never {})
        .boxed_unsync();
    let mut response = Response::new(body);
    *response.status_mut() = status;
    response
}

fn forbidden(why: impl Into<String>) -> Refused {
    Refused(StatusCode::FORBIDDEN, why.into())
}

fn no_answer(why: impl Into<String>) -> Refused {
    Refused(StatusCode::BAD_GATEWAY, why.into())
}

async fn answer(
    request: Request<Incoming>,
    broker: Arc<Broker>,
    clients: Clients,
    callers: Callers,
) -> Result<Response<AnyBody>, Refused> {
    let (pass, rest) = split_pass(request.uri());
    let pass = broker
        .pass(pass)
        .ok_or_else(|| forbidden("this address is no longer good; run `fleet grant use` again"))?;
    let closed = pass.clone().closes();
    let (method, rest) = (request.method().clone(), rest.to_string());
    let query = request.uri().query().map(str::to_string);
    let decide = move || {
        only_from(&broker, &pass, &callers, &method)?;
        decide(&broker, &pass, &method, &rest, query.as_deref())
    };
    let going = tokio::task::spawn_blocking(decide)
        .await
        .map_err(|e| no_answer(e.to_string()))??;
    let sending = clients
        .to(&going.url)
        .request(request.method().clone(), going.url.clone())
        .headers(headers_out(request.headers(), &going)?)
        .body(reqwest::Body::wrap(request.into_body()))
        .send();
    let mut closed: Closed = Box::pin(closed);
    let sent = tokio::select! {
        biased;
        () = &mut closed => return Err(forbidden(ACCESS_IS_OVER)),
        sent = sending => sent.map_err(|e| no_answer(why_of(&e.without_url())))?,
    };
    cleaned(sent.into(), going.forms, closed)
}

fn only_from(
    broker: &Broker,
    pass: &Pass,
    callers: &BTreeSet<String>,
    method: &Method,
) -> Result<(), Refused> {
    let mut uids = callers.iter();
    let (first, second) = (uids.next(), uids.next());
    if (first, second) == (Some(&pass.caller_uid), None) {
        return Ok(());
    }
    let why = "this address belongs to another Task";
    let mut used = pass.used(None, Some(why.into()));
    used.caller_uid = callers.iter().find(|uid| **uid != pass.caller_uid).cloned();
    used.method = Some(method.to_string());
    broker.note(used).map_err(unlogged)?;
    Err(forbidden(why))
}

fn unlogged(error: io::Error) -> Refused {
    no_answer(format!("could not write the log of uses: {error}"))
}

struct Going {
    url: Url,
    header: HeaderName,
    header_value: HeaderValue,
    forms: Forms,
}

fn decide(
    broker: &Broker,
    pass: &Pass,
    method: &Method,
    rest: &str,
    query: Option<&str>,
) -> Result<Going, Refused> {
    let (allowed, value) = match broker.allowed_by(pass) {
        Ok(found) => found,
        Err(refusal) => {
            let mut used = pass.used(None, Some(refusal.why.clone()));
            used.method = Some(method.to_string());
            broker.note(used).map_err(unlogged)?;
            return Err(forbidden(refusal.why));
        }
    };
    let forms = Forms::of(value.expose());
    let going = going(&allowed, &value, forms.clone(), method, rest, query);
    let why = going.as_ref().err().map(|Refused(_, why)| why.clone());
    let mut used = pass.used(Some(&allowed), why);
    used.method = Some(method.to_string());
    if let Ok(going) = &going {
        used.host = going.url.host_str().map(str::to_string);
        used.path = Some(forms.masked(going.url.path()));
    }
    broker.note(used).map_err(unlogged)?;
    going
}

fn going(
    allowed: &Allowed,
    value: &Value,
    forms: Forms,
    method: &Method,
    rest: &str,
    query: Option<&str>,
) -> Result<Going, Refused> {
    if [Method::TRACE, Method::CONNECT].contains(method) {
        return Err(forbidden(format!("{method} is not passed on")));
    }
    let (name, template) = allowed.service.header_parts().map_err(no_answer)?;
    let header = HeaderName::try_from(name).map_err(|e| no_answer(e.to_string()))?;
    let text = ServiceConfig::header_value(&template, value.expose());
    let mut header_value = HeaderValue::from_str(&text).map_err(|e| no_answer(e.to_string()))?;
    header_value.set_sensitive(true);
    Ok(Going {
        url: inside(&allowed.service, rest, query)?,
        header,
        header_value,
        forms,
    })
}

fn split_pass(uri: &Uri) -> (&str, &str) {
    let path = uri.path().trim_start_matches('/');
    path.find('/').map_or((path, ""), |at| path.split_at(at))
}

fn inside(service: &ServiceConfig, rest: &str, query: Option<&str>) -> Result<Url, Refused> {
    let base = service.base().map_err(no_answer)?;
    let climbs = decoded(rest)
        .split(['/', '\\'])
        .any(|part| part.split(';').next() == Some(".."));
    if climbs {
        return Err(forbidden("a path with .. is not passed on"));
    }
    let root = base.path().trim_end_matches('/').to_string();
    let mut url = base.clone();
    if !rest.is_empty() {
        url.set_path(&format!("{root}{rest}"));
    }
    url.set_query(query);
    let stays = url.origin() == base.origin()
        && url
            .path()
            .strip_prefix(root.as_str())
            .is_some_and(|below| below.is_empty() || below.starts_with('/'));
    if !stays {
        return Err(forbidden("the path leaves the service's address"));
    }
    Ok(url)
}

fn decoded(path: &str) -> String {
    let mut text = path.to_string();
    loop {
        let next = decoded_once(&text);
        if next == text {
            return text;
        }
        text = next;
    }
}

fn decoded_once(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut at = 0;
    while at < bytes.len() {
        let code = bytes
            .get(at + 1..at + 3)
            .filter(|_| bytes[at] == b'%')
            .and_then(|hex| std::str::from_utf8(hex).ok())
            .and_then(|hex| u8::from_str_radix(hex, 16).ok());
        out.push(code.unwrap_or(bytes[at]));
        at += if code.is_some() { 3 } else { 1 };
    }
    String::from_utf8_lossy(&out).into_owned()
}

fn headers_out(from: &HeaderMap, going: &Going) -> Result<HeaderMap, Refused> {
    let mut headers = without_connection_headers(from);
    for name in NOT_PASSED_ON {
        headers.remove(name);
    }
    headers.insert(
        header::ACCEPT_ENCODING,
        HeaderValue::from_static("identity"),
    );
    headers.insert(going.header.clone(), going.header_value.clone());
    Ok(headers)
}

fn without_connection_headers(from: &HeaderMap) -> HeaderMap {
    let named: Vec<String> = from
        .get_all(header::CONNECTION)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(','))
        .map(|name| name.trim().to_ascii_lowercase())
        .collect();
    let mut headers = from.clone();
    for name in OF_ONE_CONNECTION {
        headers.remove(name);
    }
    for name in named {
        headers.remove(name.as_str());
    }
    headers
}

fn is_packed(headers: &HeaderMap) -> bool {
    let other_than = |name: HeaderName, plain: &'static str| {
        let mut values = headers.get_all(name).iter();
        values.any(move |v| !v.as_bytes().eq_ignore_ascii_case(plain.as_bytes()))
    };
    other_than(header::CONTENT_ENCODING, "identity")
        || other_than(header::TRANSFER_ENCODING, "chunked")
}

fn cleaned(
    response: Response<reqwest::Body>,
    forms: Forms,
    closed: Closed,
) -> Result<Response<AnyBody>, Refused> {
    let (mut parts, body) = response.into_parts();
    if is_packed(&parts.headers) {
        return Err(no_answer(
            "the service packed its answer, so the broker cannot check it for the secret",
        ));
    }
    let mut headers = without_connection_headers(&parts.headers);
    headers.remove(header::SET_COOKIE);
    for held in headers.values_mut() {
        let mut bytes = held.as_bytes().to_vec();
        forms.mask(&mut bytes);
        *held = HeaderValue::from_bytes(&bytes).map_err(|e| no_answer(e.to_string()))?;
    }
    parts.headers = headers;
    parts.extensions.clear();
    let body = Redacted {
        size: body.size_hint(),
        inner: body,
        redactor: Redactor::new(forms),
        closed,
        ended: false,
    };
    Ok(Response::from_parts(parts, body.boxed_unsync()))
}

struct Redacted {
    inner: reqwest::Body,
    redactor: Redactor,
    closed: Closed,
    size: SizeHint,
    ended: bool,
}

impl Body for Redacted {
    type Data = Bytes;
    type Error = AnyError;

    fn poll_frame(
        mut self: Pin<&mut Self>,
        cx: &mut Context<'_>,
    ) -> Poll<Option<Result<Frame<Bytes>, AnyError>>> {
        if !self.ended && self.closed.as_mut().poll(cx).is_ready() {
            self.ended = true;
            return Poll::Ready(Some(Err(ACCESS_IS_OVER.into())));
        }
        while !self.ended {
            let data = match ready!(Pin::new(&mut self.inner).poll_frame(cx)) {
                Some(Ok(frame)) => match frame.into_data() {
                    Ok(chunk) => self.redactor.next(&chunk),
                    Err(_trailers) => continue,
                },
                Some(Err(e)) => return Poll::Ready(Some(Err(why_of(&e.without_url()).into()))),
                None => {
                    self.ended = true;
                    self.redactor.rest()
                }
            };
            if !data.is_empty() {
                return Poll::Ready(Some(Ok(Frame::data(data))));
            }
        }
        Poll::Ready(None)
    }

    fn size_hint(&self) -> SizeHint {
        self.size
    }
}

fn why_of(error: &reqwest::Error) -> String {
    let mut text = error.to_string();
    let mut cause = error.source();
    while let Some(next) = cause {
        text = format!("{text}: {next}");
        cause = next.source();
    }
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    fn at(url: &str, rest: &str) -> Result<String, String> {
        let service = ServiceConfig {
            url: url.into(),
            header: "X-Key: {secret}".into(),
            env: Default::default(),
        };
        inside(&service, rest, None)
            .map(|u| u.to_string())
            .map_err(|Refused(_, why)| why)
    }

    #[test]
    fn a_request_stays_below_the_address_of_its_service() {
        let api = "https://api.example.com/v1";
        assert_eq!(at(api, "/a").unwrap(), "https://api.example.com/v1/a");
        assert_eq!(at(api, "").unwrap(), "https://api.example.com/v1");
        let with_slash = "https://api.example.com/v1/";
        assert_eq!(at(with_slash, "").unwrap(), with_slash);
        assert_eq!(
            at(with_slash, "/a").unwrap(),
            "https://api.example.com/v1/a"
        );
        assert_eq!(
            at(api, "//b.example.com/a").unwrap(),
            "https://api.example.com/v1//b.example.com/a"
        );
        assert_eq!(
            at("https://api.example.com", "/a%2Fb").unwrap(),
            "https://api.example.com/a%2Fb"
        );
        for bad in [
            "/../v2",
            "/%2e%2e/v2",
            "/a/.%2E/../v2",
            "/%252e%252e/v2",
            "/..%5cv2",
            "/..",
        ] {
            assert!(at(api, bad).is_err(), "{bad}");
        }
    }

    #[test]
    fn a_header_that_a_client_names_in_connection_is_not_passed_on() {
        let mut headers = HeaderMap::new();
        headers.insert(
            header::CONNECTION,
            HeaderValue::from_static("close, X-Mine"),
        );
        headers.insert("x-mine", HeaderValue::from_static("1"));
        headers.insert("x-other", HeaderValue::from_static("1"));
        let left = without_connection_headers(&headers);
        assert_eq!(left.len(), 1);
        assert!(left.contains_key("x-other"));
    }
}
