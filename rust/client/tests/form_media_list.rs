#[path = "support/declared_operation.rs"]
mod support;
use dynamic_openapi_client::{
    Limits, Operation,
    diagnostics::Code,
    exact::Value,
    form::{FormField, Part},
};
use serde_json::json;
use support::*;
#[test]
fn equivalent_form_media_share_the_representation() {
    let prepare = |list: &str, choice: Option<&str>| {
        let op = form(
            "application/x-www-form-urlencoded",
            json!({"type":"string"}),
            json!({"contentType":list}),
        );
        let mut part = Part::value(Value::parse(r#""x""#, Limits::default()).unwrap());
        if let Some(choice) = choice {
            part = part.media_type(choice);
        }
        op.request()
            .form_fields([FormField::part("icon", part)])
            .prepare()
    };
    assert_eq!(
        prepare("application/json, application/problem+json", None)
            .unwrap()
            .body()
            .unwrap()
            .as_ref(),
        b"icon=%22x%22"
    );
    assert!(prepare("text/plain, application/json", None).is_err());
    assert_eq!(
        prepare("text/plain, application/json", Some("text/plain"))
            .unwrap()
            .body()
            .unwrap()
            .as_ref(),
        b"icon=x"
    );
    assert!(prepare("application/*", None).is_err());
}

/// A string, number or boolean of `json` in the member `icon`, under `media`.
fn body(form_media: &str, media: &str, json: &str) -> Result<String, Code> {
    let op = form(
        form_media,
        json!({"type":"string"}),
        json!({"contentType":media}),
    );
    let value = Value::parse(json, Limits::default()).unwrap();
    sent(&op, Part::value(value))
}
fn sent(op: &Operation, part: Part<'static>) -> Result<String, Code> {
    let request = op.request().form_fields([FormField::part("icon", part)]);
    let request = request.prepare().map_err(|error| error.code())?;
    Ok(String::from_utf8(request.body().unwrap().to_vec()).unwrap())
}
fn one_part(disposition: &str, media: &str, content: &str) -> String {
    format!(
        "--openapi-boundary-0000000000000000\r\n\
         Content-Disposition: form-data; name=\"icon\"{disposition}\r\n\
         Content-Type: {media}\r\n\r\n{content}\r\n\
         --openapi-boundary-0000000000000000--\r\n"
    )
}
const MULTIPART: &str = "multipart/form-data";
const URL_ENCODED: &str = "application/x-www-form-urlencoded";

#[test]
fn a_type_with_a_charset_is_text() {
    let xml = "application/xml; charset=utf-8";
    for (json, text) in [
        (r#""QUJD""#, "QUJD"),
        (r#""<a/>""#, "<a/>"),
        (r#""\u00e9""#, "\u{e9}"),
        ("1e2", "100"),
        ("true", "true"),
    ] {
        for media in [xml, "image/svg+xml; charset=UTF-8"] {
            let expected = Ok(one_part("", media, text));
            assert_eq!(body(MULTIPART, media, json), expected, "{media} {json}");
        }
    }
    for (json, field) in [(r#""QUJD""#, "icon=QUJD"), (r#""<a/>""#, "icon=%3Ca%2F%3E")] {
        assert_eq!(body(URL_ENCODED, xml, json).as_deref(), Ok(field), "{json}");
    }
    // US-ASCII text, as under `text/*`.
    let ascii = "application/xml; charset=us-ascii";
    let expected = Ok(one_part("", ascii, "<a/>"));
    assert_eq!(body(MULTIPART, ascii, r#""<a/>""#), expected);
    let refused = Err(Code::UnsupportedValue);
    assert_eq!(body(MULTIPART, ascii, r#""\u00e9""#), refused);
    let other = "application/xml; charset=iso-8859-1";
    let refused = Err(Code::UnsupportedMedia);
    assert_eq!(body(MULTIPART, other, r#""<a/>""#), refused);
    // A JSON type stays JSON.
    let json = "application/problem+json; charset=utf-8";
    let expected = Ok(one_part("", json, r#""a""#));
    assert_eq!(body(MULTIPART, json, r#""a""#), expected);
}

#[test]
fn a_type_without_a_charset_still_takes_base64_and_bytes_go_under_any_type() {
    let blob = r#"; filename="blob""#;
    let expected = Ok(one_part(blob, "application/xml", "ABC"));
    assert_eq!(body(MULTIPART, "application/xml", r#""QUJD""#), expected);
    let refused = Err(Code::UnsupportedValue);
    assert_eq!(body(MULTIPART, "application/xml", r#""<a/>""#), refused);
    assert_eq!(body(URL_ENCODED, "application/xml", r#""<a/>""#), refused);
    let field = body(URL_ENCODED, "application/xml", r#""QUJD""#);
    assert_eq!(field.as_deref(), Ok("icon=QUJD"));
    let media = "application/xml; charset=utf-8";
    let op = form(
        MULTIPART,
        json!({"type":"string"}),
        json!({"contentType":media}),
    );
    let bytes = || Part::bytes(b"<a/>");
    assert_eq!(sent(&op, bytes()), Ok(one_part("", media, "<a/>")));
    let named = sent(&op, bytes().filename("a.xml"));
    let expected = one_part(r#"; filename="a.xml""#, media, "<a/>");
    assert_eq!(named, Ok(expected));
}

#[test]
fn encoded_text_under_a_type_with_a_charset_gets_no_filename() {
    let media = "application/xml; charset=utf-8";
    let op = form(
        MULTIPART,
        json!({"type":"string","contentEncoding":"base64"}),
        json!({"contentType":media}),
    );
    let value = Value::parse(r#""PGEvPg==""#, Limits::default()).unwrap();
    let coded = format!("{media}\r\nContent-Transfer-Encoding: base64");
    let expected = Ok(one_part("", &coded, "PGEvPg=="));
    assert_eq!(sent(&op, Part::value(value)), expected);
}

#[test]
fn a_list_of_types_with_and_without_a_charset() {
    let xml = "application/xml; charset=utf-8";
    let text = body(URL_ENCODED, &format!("text/plain, {xml}"), r#""<a/>""#);
    assert_eq!(text.as_deref(), Ok("icon=%3Ca%2F%3E"));
    let json = body(URL_ENCODED, "application/json, text/json", r#""a""#);
    assert_eq!(json.as_deref(), Ok("icon=%22a%22"));
    let mixed = body(URL_ENCODED, &format!("{xml}, image/png"), r#""QUJD""#);
    assert_eq!(mixed, Err(Code::AmbiguousSelection));
}
