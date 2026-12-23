use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::thread;

use super::*;

mod manifests;
mod packages;

const EMPTY: &str = r#"{"repositories":[]}"#;

type Reply<'a> = (&'a str, u16, &'a str, &'a str);

fn catalog(replies: &[Reply<'_>]) -> io::Result<Vec<String>> {
    serve("/v2/_catalog", replies, ZotClient::catalog)
}

fn tags(replies: &[Reply<'_>]) -> io::Result<BTreeSet<String>> {
    serve("/v2/team/cpp/vendor/lib/tags/list", replies, |client| {
        let name = "vendor/lib".parse().unwrap();
        client.event_tags(&name, NonZeroUsize::new(2).unwrap())
    })
}

fn serve<T>(
    path: &str,
    replies: &[Reply<'_>],
    request: impl FnOnce(&ZotClient) -> io::Result<T>,
) -> io::Result<T> {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind local registry");
    let address = listener.local_addr().unwrap();
    let client = ZotClient {
        cache: None,
        trust: Some(trust::fixture().into()),
        credentials: None,
        registry: format!("http://{address}/team/cpp").parse().unwrap(),
        http: Some(
            Client::builder()
                .no_proxy()
                .redirect(Policy::none())
                .timeout(Duration::from_secs(3))
                .build()
                .unwrap(),
        ),
    };

    thread::scope(|scope| {
        let server = scope.spawn(move || {
            for (query, status, headers, body) in replies {
                let (mut socket, _) = listener.accept().expect("receive GET");
                let mut lines = BufReader::new(&socket).lines().map(Result::unwrap);
                assert_eq!(lines.next().unwrap(), format!("GET {path}{query} HTTP/1.1"));

                let mut accepts_manifest = false;

                for header in lines.take_while(|line| !line.is_empty()) {
                    accepts_manifest |=
                        header.eq_ignore_ascii_case(&format!("accept: {}", manifest::MEDIA));
                    assert!(!header.to_ascii_lowercase().starts_with("authorization:"));
                }

                if path.contains("/manifests/") || query.contains("/manifests/") {
                    assert!(accepts_manifest, "expected OCI manifest Accept header");
                }

                let size = body.len();
                write!(
                    socket,
                    "HTTP/1.1 {status} Test\r\nConnection: close\r\n\
                     {headers}Content-Length: {size}\r\n\r\n{body}"
                )
                .expect("respond to client");
            }
        });

        let result = request(&client);
        // Wake accept if a regression stops the client before the last request.
        drop(TcpStream::connect(address));
        server.join().unwrap();
        result
    })
}

#[test]
fn requires_https_and_preserves_nested_prefix() {
    assert!(ZotClient::new("http://localhost/team").is_err());
    let client = ZotClient::new("https://example.org:8443/team/cpp").unwrap();
    assert_eq!(client.prefix(), "team/cpp");
}

#[test]
fn follows_next_across_empty_pages_before_filtering() {
    let paths = catalog(&[
        (
            "",
            200,
            "Link: <?last=a>; rel=\"next\"\r\n",
            r#"{"repositories":["other/one"]}"#,
        ),
        (
            "?last=a",
            200,
            "Link: <_catalog>; rel=prev, </v2/_catalog?last=b>; rel=next\r\n",
            EMPTY,
        ),
        (
            "?last=b",
            200,
            "Link: <?last=a>; rel=prev\r\n",
            r#"{"repositories":["team/cpp/vendor/lib"]}"#,
        ),
    ])
    .unwrap();
    assert_eq!(paths, ["other/one", "team/cpp/vendor/lib"]);
}

#[test]
fn aborts_on_cycles_and_invalid_pages() {
    for body in [
        "{}",
        "null",
        r#"[["repo"]]"#,
        r#"{"repositories":[1]}"#,
        r#"{"repositories":[],"repositories":[]}"#,
    ] {
        assert_eq!(
            catalog(&[("", 200, "", body)]).unwrap_err().kind(),
            io::ErrorKind::InvalidData
        );
    }

    let cycle = catalog(&[("", 200, "Link: </v2/_catalog>; rel=next\r\n", EMPTY)]);
    assert_eq!(cycle.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn reports_second_page_failure_without_partial_results() {
    use io::ErrorKind;

    for (status, kind) in [
        (401, ErrorKind::PermissionDenied),
        (403, ErrorKind::PermissionDenied),
        (404, ErrorKind::NotFound),
        (302, ErrorKind::InvalidData),
        (206, ErrorKind::InvalidData),
        (500, ErrorKind::InvalidData),
    ] {
        let result = catalog(&[
            (
                "",
                200,
                "Link: <?page=2>; rel=next\r\n",
                r#"{"repositories":["team/cpp/vendor/lib"]}"#,
            ),
            ("?page=2", status, "Location: /v2/_catalog\r\n", EMPTY),
        ]);
        assert_eq!(result.unwrap_err().kind(), kind, "HTTP {status}");
    }
}

#[test]
fn validates_next_before_sending_another_request() {
    let current = Url::parse("https://example.org/v2/_catalog").unwrap();

    for value in [
        "<//other.org/v2/_catalog>; rel=next",
        "<http://example.org/v2/_catalog>; rel=next",
        "<https://example.org:8443/v2/_catalog>; rel=next",
        "<https://user@example.org/v2/_catalog>; rel=next",
        "</other>; rel=next",
        "<#fragment>; rel=next",
        "<?a>; rel=next, <?b>; rel=next",
        "<?a>; rel=prev; rel=next",
        "<broken",
    ] {
        let mut headers = HeaderMap::new();
        headers.insert(LINK, value.parse().unwrap());
        assert!(next_page(&current, &headers).is_err(), "{value}");
    }

    let mut headers = HeaderMap::new();
    headers.append(LINK, "<?a>; rel=prev".parse().unwrap());
    headers.append(
        LINK,
        "<?last=a,b>; title=\"a,b\"; rel=\"next\"".parse().unwrap(),
    );
    assert_eq!(
        next_page(&current, &headers).unwrap().unwrap().query(),
        Some("last=a,b")
    );
}

fn tag_page(values: &[&str]) -> String {
    serde_json::json!({"name":"team/cpp/vendor/lib","tags":values}).to_string()
}

#[test]
fn uses_link_then_raw_last_tag_until_empty_page() {
    let first = format!("v1-{}", "a".repeat(64));
    let second = format!("v1-{}", "b".repeat(64));
    let found = tags(&[
        (
            "?n=2",
            200,
            "Link: <?n=2&last=cursor>; rel=\"next\"\r\n",
            &tag_page(&[&first, &second]),
        ),
        (
            "?n=2&last=cursor",
            200,
            "",
            &tag_page(&[&second, "z-other"]),
        ),
        ("?n=2&last=z-other", 200, "", &tag_page(&[])),
    ])
    .unwrap();
    assert_eq!(found, BTreeSet::from([first, second]));
}

#[test]
fn advances_past_unrelated_tags_and_stops_on_short_page() {
    let event = format!("v1-{}", "01af".repeat(16));
    let found = tags(&[
        ("?n=2", 200, "", &tag_page(&["a", "b"])),
        ("?n=2&last=b", 200, "", &tag_page(&[&event])),
    ])
    .unwrap();
    assert_eq!(found, BTreeSet::from([event]));
}

#[test]
fn checks_repository_and_shape_on_every_page() {
    for body in [
        r#"{"name":"other/vendor/lib","tags":[]}"#,
        r#"{"name":"team/cpp/vendor/lib","tags":null}"#,
        r#"{"name":"team/cpp/vendor/lib"}"#,
        r#"{"tags":[]}"#,
    ] {
        let result = tags(&[
            ("?n=2", 200, "", &tag_page(&["a", "b"])),
            ("?n=2&last=b", 200, "", body),
        ]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn rejects_malformed_reserved_tags_after_pagination() {
    for hex in [
        "".to_owned(),
        "0".repeat(63),
        "0".repeat(65),
        "A".repeat(64),
        "g".repeat(64),
    ] {
        let page = tag_page(&[&format!("v1-{hex}"), "z"]);
        let result = tags(&[
            ("?n=2", 200, "", &page),
            ("?n=2&last=z", 200, "", &tag_page(&[])),
        ]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}

#[test]
fn rejects_repeated_last_cursor() {
    let page = tag_page(&["a", "b"]);
    let result = tags(&[("?n=2", 200, "", &page), ("?n=2&last=b", 200, "", &page)]);
    assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
}

#[test]
fn uses_changed_link_page_size_for_fallback() {
    let found = tags(&[
        (
            "?n=2",
            200,
            "Link: <?n=1&last=a>; rel=next\r\n",
            &tag_page(&["a"]),
        ),
        ("?n=1&last=a", 200, "", &tag_page(&["b"])),
        ("?n=1&last=b", 200, "", &tag_page(&[])),
    ])
    .unwrap();
    assert!(found.is_empty());

    for link in ["?n=0", "?n=1&n=2", "?n=oops"] {
        let header = format!("Link: <{link}>; rel=next\r\n");
        let result = tags(&[("?n=2", 200, &header, &tag_page(&[]))]);
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::InvalidData);
    }
}
