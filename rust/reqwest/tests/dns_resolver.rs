//! A resolver the host supplies decides where the client connects. The `.invalid`
//! names have no other address, so a client that did not ask it would fail.
use dynamic_openapi_client::{Cancellation, Document, Limits, Outcome, diagnostics::Code};
use dynamic_openapi_client_reqwest::{
    Client, advanced,
    dns::{Addrs, Name, Resolve, Resolving},
    proxy::Proxy,
};
use std::{
    net::{Ipv4Addr, SocketAddr},
    sync::{Arc, Mutex},
    time::Duration,
};
use tokio::{
    io::{AsyncReadExt, AsyncWriteExt},
    net::TcpListener,
};

/// Leads each name to this computer, except those that begin with `no`.
#[derive(Default)]
struct Here(Mutex<Vec<String>>);
impl Here {
    fn asked(&self) -> Vec<String> {
        std::mem::take(&mut self.0.lock().unwrap())
    }
}
impl Resolve for Here {
    fn resolve(&self, name: Name) -> Resolving {
        self.0.lock().unwrap().push(name.as_str().to_owned());
        let known = !name.as_str().starts_with("no");
        Box::pin(async move {
            if !known {
                return Err("an address that this host does not want".into());
            }
            let here = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            Ok(Box::new([here].into_iter()) as Addrs)
        })
    }
}

/// A service that gives this answer to each request and keeps the request lines
/// and hosts.
struct Service {
    port: u16,
    seen: Arc<Mutex<Vec<String>>>,
}
impl Service {
    async fn new(answer: String) -> Self {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = Arc::<Mutex<Vec<String>>>::default();
        let kept = seen.clone();
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                let mut head = Vec::new();
                while !head.ends_with(b"\r\n\r\n") {
                    head.push(stream.read_u8().await.unwrap());
                }
                let head = String::from_utf8(head).unwrap();
                let host = head.lines().find(|line| line.starts_with("host: "));
                let line = head.lines().next().unwrap();
                kept.lock()
                    .unwrap()
                    .push(format!("{line}, {}", host.unwrap()));
                stream.write_all(answer.as_bytes()).await.unwrap();
            }
        });
        Self { port, seen }
    }
    async fn ok() -> Self {
        Self::new("HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n".into()).await
    }
    fn seen(&self) -> Vec<String> {
        std::mem::take(&mut self.seen.lock().unwrap())
    }
}

/// A GET of `/` there, with each redirect followed.
async fn get(client: &Client, origin: &str) -> Outcome {
    let source = serde_json::json!({
        "openapi": "3.1.0", "info": {"title": "t", "version": "1"},
        "servers": [{"url": origin}],
        "paths": {"/": {"get": {"operationId": "read", "responses": {"200": {"description": "ok"}}}}}
    });
    let source = serde_json::to_vec(&source).unwrap();
    let document = Document::parse(source, None, Limits::default()).unwrap();
    let operation = document.operation_id("read").unwrap();
    let mut request = operation.request().prepare().unwrap();
    let work = async {
        loop {
            let outcome = advanced::execute(client, &request, Cancellation::default()).await;
            match request.follow_redirect(&outcome).unwrap() {
                Some(next) => request = next,
                None => return outcome,
            }
        }
    };
    let limit = Duration::from_secs(10);
    tokio::time::timeout(limit, work).await.expect("it ends")
}
fn client(resolver: &Arc<Here>) -> Client {
    let builder = Client::builder().dns_resolver(resolver.clone());
    builder.build().unwrap()
}

#[tokio::test]
async fn the_resolver_decides_where_a_name_leads() {
    let (resolver, service) = (Arc::<Here>::default(), Service::ok().await);
    let client = client(&resolver);
    let host = format!("api.invalid:{}", service.port);
    let outcome = get(&client, &format!("http://{host}")).await;
    assert_eq!(outcome.status(), Some(200), "{outcome:?}");
    assert_eq!(resolver.asked(), ["api.invalid"]);
    assert_eq!(service.seen(), [format!("GET / HTTP/1.1, host: {host}")]);

    let outcome = get(&client, &format!("http://no.invalid:{}", service.port)).await;
    assert_eq!(outcome.error().unwrap().code(), Code::NotSent);
    assert_eq!(outcome.host_error_detail(), Some("DNS resolution failed"));
    assert_eq!(resolver.asked(), ["no.invalid"]);
    assert!(service.seen().is_empty());
}

#[tokio::test]
async fn a_followed_redirect_asks_the_resolver_too() {
    let (resolver, last) = (Arc::<Here>::default(), Service::ok().await);
    let client = client(&resolver);
    for (name, reached) in [("next.invalid", 1), ("no.invalid", 0)] {
        let to = format!("http://{name}:{}/", last.port);
        let first = Service::new(format!(
            "HTTP/1.1 302 Found\r\nLocation: {to}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
        ))
        .await;
        let outcome = get(&client, &format!("http://api.invalid:{}", first.port)).await;
        assert_eq!(first.seen().len(), 1);
        assert_eq!(resolver.asked(), ["api.invalid", name]);
        assert_eq!(last.seen().len(), reached, "{outcome:?}");
        assert_eq!(outcome.status().is_some(), reached == 1, "{outcome:?}");
    }
}

/// A host that limits destinations has to check these in the URL.
#[tokio::test]
async fn an_address_and_localhost_need_no_resolver() {
    let (resolver, service) = (Arc::<Here>::default(), Service::ok().await);
    let client = client(&resolver);
    for host in ["127.0.0.1", "localhost"] {
        let outcome = get(&client, &format!("http://{host}:{}", service.port)).await;
        assert_eq!(outcome.status(), Some(200), "{outcome:?}");
    }
    assert!(resolver.asked().is_empty());
    assert_eq!(service.seen().len(), 2);
}

#[tokio::test]
async fn through_a_proxy_only_its_own_name_is_resolved() {
    let (resolver, proxy) = (Arc::<Here>::default(), Service::ok().await);
    let to = format!("http://proxy.invalid:{}", proxy.port);
    let client = Client::builder()
        .dns_resolver(resolver.clone())
        .proxy(Proxy::http(&to).unwrap())
        .build()
        .unwrap();
    let outcome = get(&client, "http://no.invalid").await;
    assert_eq!(outcome.status(), Some(200), "{outcome:?}");
    assert_eq!(resolver.asked(), ["proxy.invalid"]);
    let seen = proxy.seen();
    assert_eq!(seen, ["GET http://no.invalid/ HTTP/1.1, host: no.invalid"]);
}
