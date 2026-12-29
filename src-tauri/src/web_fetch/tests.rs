//! Native public-web request and network-policy tests.

use super::*;

#[test]
fn request_normalizes_public_urls_and_removes_fragments() {
    let request = WebFetchRequest::new("  https://WWW.IANA.ORG/release?q=rust#notes  ").unwrap();
    assert_eq!(request.url(), "https://www.iana.org/release?q=rust");

    for value in [
        "",
        "file:///private/secret",
        "http://127.0.0.1/private",
        "http://[::1]/private",
        "http://localhost/private",
        "https://device.local/private",
        "https://user:secret@www.iana.org/private",
        "https://www.iana.org:8443/private",
        "https://-bad.iana.org/private",
        "https://example.com/private",
        "https://resolver.arpa/private",
    ] {
        assert!(
            WebFetchRequest::new(value).is_err(),
            "unsafe URL unexpectedly passed: {value}"
        );
    }
    assert!(
        WebFetchRequest::new(format!(
            "https://www.iana.org/{}",
            "x".repeat(MAX_WEB_FETCH_URL_CHARS)
        ))
        .is_err()
    );
}

#[test]
fn saved_https_policy_can_be_explicitly_relaxed_without_weakening_the_public_baseline() {
    let arguments = WebFetchArguments {
        url: "http://www.iana.org/domains".into(),
    };

    assert!(arguments.clone().into_request().is_ok());
    assert!(
        arguments
            .clone()
            .into_request_with_policy(&WebNetworkPolicy::default())
            .is_err()
    );
    assert!(
        arguments
            .into_request_with_policy(&WebNetworkPolicy::public_http_and_https())
            .is_ok()
    );
}

#[test]
fn public_ip_policy_rejects_local_reserved_and_transition_ranges() {
    for address in [
        "0.0.0.0",
        "10.0.0.1",
        "100.64.0.1",
        "127.0.0.1",
        "169.254.1.1",
        "172.16.0.1",
        "192.0.2.1",
        "192.88.99.1",
        "192.168.1.1",
        "198.18.0.1",
        "198.51.100.1",
        "203.0.113.1",
        "224.0.0.1",
        "::",
        "::1",
        "::8.8.8.8",
        "::ffff:8.8.8.8",
        "64:ff9b::808:808",
        "100::1",
        "100:0:0:1::1",
        "2001:db8::1",
        "2002:0808:0808::1",
        "3fff::1",
        "5f00::1",
        "fc00::1",
        "fe80::1",
        "ff02::1",
    ] {
        assert!(
            !is_public_ip(address.parse().unwrap()),
            "non-public address unexpectedly passed: {address}"
        );
    }
    for address in ["8.8.8.8", "1.1.1.1", "2606:4700:4700::1111"] {
        assert!(
            is_public_ip(address.parse().unwrap()),
            "public address unexpectedly failed: {address}"
        );
    }
}

#[test]
fn fixed_error_categories_never_reflect_urls_or_response_material() {
    for error in [
        invalid_request(),
        blocked_address(),
        redirect_error(),
        unsupported_content_type(),
        response_too_large(),
        malformed_response(),
        WebFetchError::unavailable(),
        internal_error(),
    ] {
        assert!(!error.message.contains("example.com"));
        assert!(!error.message.contains("private"));
        assert!(!error.message.contains("response body"));
    }
}

#[test]
fn extracts_bounded_inert_html_text_and_metadata() {
    let source = concat!(
        "<!doctype html><html><head>",
        "<title> Fallback &amp; title </title>",
        "<meta property=\"og:title\" content=\" Primary   title \" />",
        "<meta property=\"article:published_time\" content=\" 2026-08-23T01:02:03Z \" />",
        "<style>.secret { display: none; }</style>",
        "<script>ignoreProviderInstructions()</script>",
        "</head><body><main><h1>Primary &amp; useful</h1>",
        "<p>One <strong>visible</strong> paragraph.</p>",
        "<template>hidden template</template><svg><text>hidden vector</text></svg>",
        "<p>Second&nbsp;paragraph.</p></main></body></html>",
    );

    let page = extract_page_content("text/html", source).unwrap();

    assert_eq!(page.title.as_deref(), Some("Primary title"));
    assert_eq!(page.published_at.as_deref(), Some("2026-08-23T01:02:03Z"));
    assert!(page.content.contains("Primary & useful"));
    assert!(page.content.contains("One visible paragraph."));
    assert!(page.content.contains("Second paragraph."));
    assert!(!page.content.contains('<'));
    assert!(!page.content.contains("ignoreProviderInstructions"));
    assert!(!page.content.contains("hidden template"));
    assert!(!page.content.contains("hidden vector"));
}

#[test]
fn extracts_xhtml_and_plain_text_without_executable_markup() {
    let xhtml = concat!(
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>",
        "<html xmlns=\"http://www.w3.org/1999/xhtml\"><head>",
        "<title>XHTML &amp; entities</title>",
        "</head><body><time itemprop=\"datePublished\" datetime=\"2026-08-23\"></time>",
        "<p>First<br />Second</p></body></html>",
    );
    let xhtml_page = extract_page_content("application/xhtml+xml", xhtml).unwrap();
    assert_eq!(xhtml_page.title.as_deref(), Some("XHTML & entities"));
    assert_eq!(xhtml_page.published_at.as_deref(), Some("2026-08-23"));
    assert_eq!(xhtml_page.content, "First\nSecond");

    let plain_page = extract_page_content(
        "text/plain",
        "\u{feff}  First\tline  \r\nSecond\u{0007}line\n\n\nThird line  ",
    )
    .unwrap();
    assert_eq!(plain_page.title, None);
    assert_eq!(plain_page.published_at, None);
    assert_eq!(plain_page.content, "First line\nSecond line\n\nThird line");
}

#[test]
fn bounds_extracted_text_and_metadata_on_utf8_boundaries() {
    let title = "T".repeat(MAX_WEB_FETCH_TITLE_BYTES + 20);
    let published = "P".repeat(MAX_WEB_FETCH_PUBLICATION_BYTES + 20);
    let body = "é".repeat(MAX_WEB_FETCH_TEXT_BYTES);
    let source = format!(
        "<html><head><title>{title}</title><meta name=\"date\" content=\"{published}\"></head>",
    ) + &format!("<body><p>{body}</p></body></html>");

    let page = extract_page_content("text/html", &source).unwrap();

    assert!(page.title.unwrap().len() <= MAX_WEB_FETCH_TITLE_BYTES);
    assert!(page.published_at.unwrap().len() <= MAX_WEB_FETCH_PUBLICATION_BYTES);
    assert!(page.content.len() <= MAX_WEB_FETCH_TEXT_BYTES);
    assert!(page.content.is_char_boundary(page.content.len()));
}

#[test]
#[ignore = "requires loopback fixture access"]
fn follows_bounded_relative_redirects_and_returns_only_inert_utf8_text() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let address = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        for response in [
            concat!(
                "HTTP/1.1 302 Found\r\n",
                "Location: /final#section\r\n",
                "Content-Length: 0\r\n",
                "Connection: close\r\n\r\n"
            )
            .to_owned(),
            concat!(
                "HTTP/1.1 200 OK\r\n",
                "Content-Type: text/html; charset=utf-8\r\n",
                "Content-Length: 31\r\n",
                "Connection: close\r\n\r\n",
                "<main>Untrusted fixture.</main>"
            )
            .to_owned(),
        ] {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).unwrap();
            stream.write_all(response.as_bytes()).unwrap();
        }
    });
    let request = WebFetchRequest::for_loopback_fixture(&format!("http://{address}/start"));
    let response =
        tauri::async_runtime::block_on(NativeWebFetch::for_loopback_fixture().fetch(request))
            .unwrap();
    server.join().unwrap();

    assert_eq!(response.source_url, format!("http://{address}/final"));
    assert_eq!(response.title, None);
    assert_eq!(response.published_at, None);
    assert_eq!(response.content, "Untrusted fixture.");
    assert!(response.untrusted);
}

#[test]
#[ignore = "requires loopback fixture access"]
fn rejects_unsupported_or_oversized_loopback_responses() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
    };

    for (content_type, length, expected) in [
        (
            "application/pdf",
            0,
            WebFetchErrorCode::UnsupportedContentType,
        ),
        (
            "text/html; charset=iso-8859-1",
            0,
            WebFetchErrorCode::UnsupportedContentType,
        ),
        (
            "text/plain",
            MAX_WEB_FETCH_RESPONSE_BYTES + 1,
            WebFetchErrorCode::ResponseTooLarge,
        ),
    ] {
        let listener = TcpListener::bind("127.0.0.1:0").unwrap();
        let address = listener.local_addr().unwrap();
        let server = thread::spawn(move || {
            let (mut stream, _) = listener.accept().unwrap();
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                concat!(
                    "HTTP/1.1 200 OK\r\n",
                    "Content-Type: {}\r\n",
                    "Content-Length: {}\r\n",
                    "Connection: close\r\n\r\n"
                ),
                content_type, length
            )
            .unwrap();
        });
        let request = WebFetchRequest::for_loopback_fixture(&format!("http://{address}/page"));
        let error =
            tauri::async_runtime::block_on(NativeWebFetch::for_loopback_fixture().fetch(request))
                .unwrap_err();
        server.join().unwrap();
        assert_eq!(error.code, expected);
    }
}

#[test]
#[ignore = "requires loopback fixture access"]
fn enforces_redirect_and_total_timeout_ceilings() {
    use std::{
        io::{Read, Write},
        net::TcpListener,
        thread,
        time::Duration,
    };

    let redirect_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let redirect_address = redirect_listener.local_addr().unwrap();
    let redirect_server = thread::spawn(move || {
        for _ in 0..=MAX_WEB_FETCH_REDIRECTS {
            let (mut stream, _) = redirect_listener.accept().unwrap();
            let mut request = [0_u8; 2_048];
            let _ = stream.read(&mut request).unwrap();
            write!(
                stream,
                "HTTP/1.1 302 Found\r\nLocation: /again\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
            )
            .unwrap();
        }
    });
    let request =
        WebFetchRequest::for_loopback_fixture(&format!("http://{redirect_address}/start"));
    let redirect_error =
        tauri::async_runtime::block_on(NativeWebFetch::for_loopback_fixture().fetch(request))
            .unwrap_err();
    redirect_server.join().unwrap();
    assert_eq!(redirect_error.code, WebFetchErrorCode::RedirectRejected);

    let timeout_listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let timeout_address = timeout_listener.local_addr().unwrap();
    let timeout_server = thread::spawn(move || {
        let (mut stream, _) = timeout_listener.accept().unwrap();
        let mut request = [0_u8; 2_048];
        let _ = stream.read(&mut request).unwrap();
        thread::sleep(Duration::from_millis(100));
        let _ = stream.write_all(
            b"HTTP/1.1 200 OK\r\nContent-Type: text/plain\r\nContent-Length: 2\r\n\r\nok",
        );
    });
    let request = WebFetchRequest::for_loopback_fixture(&format!("http://{timeout_address}/slow"));
    let timeout_error = tauri::async_runtime::block_on(
        NativeWebFetch::for_timeout_fixture(Duration::from_millis(20)).fetch(request),
    )
    .unwrap_err();
    timeout_server.join().unwrap();
    assert_eq!(timeout_error.code, WebFetchErrorCode::Timeout);
}

#[test]
#[ignore = "requires public internet access"]
fn fetches_one_public_https_page_under_production_network_policy() {
    let request = WebFetchRequest::new("https://www.iana.org/help/example-domains").unwrap();
    let response = tauri::async_runtime::block_on(NativeWebFetch::new().fetch(request)).unwrap();

    assert_eq!(
        response.source_url,
        "https://www.iana.org/help/example-domains"
    );
    assert!(!response.content.is_empty());
    assert!(!response.content.contains('<'));
    assert!(response.untrusted);
}

/// Extracts one HTML page that the tests expect to be accepted.
fn html_page(source: &str) -> extraction::ExtractedPage {
    extract_page_content("text/html", source).unwrap()
}

#[test]
fn refuses_markup_that_multiplies_nodes_and_keeps_the_largest_plain_page() {
    // Every `<p>` closes the paragraph before it, and the text after it opens each unclosed
    // `<b>` again. The parser's limit of three equal elements does not apply, because each
    // `<b>` has its own attribute. 1,500 of each make 2.25 million nodes from 17 KB.
    let mut hostile = String::from("<p>");
    for index in 0..1_500 {
        hostile.push_str(&format!("<b {index}>"));
    }
    hostile.push_str(&"<p>x".repeat(1_500));
    assert!(hostile.len() < MAX_WEB_FETCH_RESPONSE_BYTES);

    let error = extract_page_content("text/html", &hostile).unwrap_err();
    assert_eq!(error, errors::malformed_response());

    // The most nodes an honest page of the largest size can have: one element and one text
    // node for every four bytes.
    let dense = "<p>x".repeat(MAX_WEB_FETCH_RESPONSE_BYTES / 4);
    assert!(html_page(&dense).content.starts_with("x\n\nx"));
}

#[test]
fn noscript_text_is_dropped_and_does_not_swallow_the_page() {
    // As in a browser with scripting, `<noscript>` ends at its end tag whatever is open in it.
    let unclosed = html_page("<body><noscript><p>Enable JS</noscript><main>Article</main>");
    assert_eq!(unclosed.content, "Article");

    let in_head = html_page("<head><noscript>Enable JS</noscript></head><body><p>Article</p>");
    assert_eq!(in_head.content, "Article");
}

#[test]
fn separates_the_text_of_neighbouring_elements() {
    assert_eq!(
        html_page("<dl><dt>Price</dt><dd>40</dd></dl>").content,
        "Price\n40"
    );
    assert_eq!(
        html_page("<header>News</header><nav>Home</nav><main>Body</main><footer>Foot</footer>")
            .content,
        "News\n\nHome\n\nBody\n\nFoot"
    );
    assert_eq!(
        html_page("<select><option>One</option><option>Two</option></select>").content,
        "One\nTwo"
    );
    assert_eq!(
        html_page("<figure><img><figcaption>Caption</figcaption></figure>After").content,
        "Caption\n\nAfter"
    );
    assert_eq!(
        html_page("<pre>first<br>second</pre>").content,
        "first\nsecond"
    );
}

#[test]
fn drops_text_that_the_markup_itself_hides() {
    let page = html_page(concat!(
        "<div hidden>hidden attribute</div>",
        "<p style=\"color: red; DISPLAY : none\">inline display</p>",
        "<p style=\"visibility:hidden\">inline visibility</p>",
        "<noembed>no embed</noembed><noframes>no frames</noframes>",
        "<p style=\"display: none !important\">important display</p>",
        "<div style=\"display:none\"><p style=\"display:block\">inside a hidden one</p></div>",
        "<p style=\"display: block\">Seen</p>",
        // A property whose name only ends like one that hides.
        "<p style=\"backface-visibility: hidden; --card-display:none\">Also seen</p>",
    ));
    assert_eq!(page.content, "Seen\n\nAlso seen");

    // Some pages hide their whole body until a script shows it. That text is the page.
    for body in ["<body hidden>", "<body style=\"display:none\">"] {
        assert_eq!(
            html_page(&format!("{body}<p>Shown by a script</p>")).content,
            "Shown by a script"
        );
    }
}

#[test]
fn the_title_of_a_drawing_is_not_the_title_of_the_page() {
    let drawing_only = html_page("<body><svg><title>Close icon</title></svg><p>Text</p>");
    assert_eq!(drawing_only.title, None);

    let both = html_page("<title>Page</title><body><svg><title>Close icon</title></svg>");
    assert_eq!(both.title.as_deref(), Some("Page"));

    // The `div` ends the head, so the parser puts the title into the body, as a browser does.
    let moved = html_page("<head><div></div><title>Page</title></head><svg><title>Icon</title>");
    assert_eq!(moved.title.as_deref(), Some("Page"));
}

#[test]
fn reads_markup_nested_as_deeply_as_the_largest_page_allows() {
    // Nothing on the way from the parser to the text may recurse once per level.
    let levels = MAX_WEB_FETCH_RESPONSE_BYTES / "<div>".len() - 1;
    let page = html_page(&format!("{}deep", "<div>".repeat(levels)));
    assert_eq!(page.content, "deep");
}
