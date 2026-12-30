//! An API key in the query is a query parameter (Security Scheme Object, `name`: "The
//! name of the header, query or cookie parameter to be used"), and OpenAPI limits no
//! query parameter's name. So a key goes out under any name that a parameter can have.
use dynamic_openapi_client::*;
use dynamic_openapi_client::{diagnostics::*, form::FormField};
use serde_json::{Value as Json, json};

const ORIGIN: &str = "https://api.example";
const VERSIONS: &[&str] = &["2.0", "3.0.0", "3.0.4", "3.1.0", "3.1.2", "3.2.0", "3.2.1"];
/// Names and what goes into the URL for each.
const NAMES: &[(&str, &str)] = &[
    ("api_key", "api_key"),
    ("access key", "access%20key"),
    ("access[key]:id", "access%5Bkey%5D%3Aid"),
    ("a b*~", "a%20b%2A~"),
    ("a+b", "a%2Bb"),
    ("a&b=c#d", "a%26b%3Dc%23d"),
    ("a/b?c'd\"e", "a%2Fb%3Fc%27d%22e"),
    ("schl\u{fc}ssel", "schl%C3%BCssel"),
    ("%", "%25"),
    ("100%", "100%25"),
    ("%41", "%2541"),
    ("%GG", "%25GG"),
    ("\n", "%0A"),
    ("", ""),
];

/// One operation whose only security alternative asks for all of these keys.
fn operation(
    version: &str,
    path: &str,
    location: &str,
    keys: &[(&str, &str)],
    parameters: Json,
) -> Operation {
    let schemes: serde_json::Map<String, Json> = keys
        .iter()
        .map(|(scheme, name)| {
            let key = json!({"type": "apiKey", "in": location, "name": name});
            (scheme.to_string(), key)
        })
        .collect();
    let needed: serde_json::Map<String, Json> = keys
        .iter()
        .map(|(scheme, _)| (scheme.to_string(), json!([])))
        .collect();
    let mut document = json!({
        "info": {"title": "Names", "version": "1"},
        "security": [needed],
        "paths": {path: {"get": {
            "parameters": parameters, "responses": {"200": {"description": "ok"}}
        }}}
    });
    if version == "2.0" {
        document["swagger"] = json!(version);
        document["schemes"] = json!(["https"]);
        document["host"] = json!("api.example");
        document["securityDefinitions"] = json!(schemes);
    } else {
        document["openapi"] = json!(version);
        document["servers"] = json!([{"url": ORIGIN}]);
        document["components"] = json!({"securitySchemes": schemes});
    }
    let document = Document::parse(document.to_string(), None, Limits::default()).unwrap();
    document.operations().next().unwrap()
}
fn parameter(version: &str, location: &str, name: &str) -> Json {
    if version == "2.0" {
        json!({"in": location, "name": name, "type": "string"})
    } else {
        json!({"in": location, "name": name, "schema": {"type": "string"}})
    }
}
fn key(value: &str) -> Credential {
    Credential::api_key(value, vec![ORIGIN.to_owned()])
}

#[test]
fn a_query_key_is_sent_like_a_parameter_of_the_same_name() {
    for version in VERSIONS {
        for (name, wire) in NAMES {
            let sent = format!("{ORIGIN}/send?{wire}=one%20%2B%25");
            let with_key = operation(version, "/send", "query", &[("Key", name)], json!([]))
                .request()
                .credential("Key", key("one +%"))
                .prepare()
                .unwrap();
            assert_eq!(with_key.target(), sent, "{version} {name:?}");
            assert_eq!(with_key.credential_schemes(), ["Key"]);

            let parameters = json!([parameter(version, "query", name)]);
            let with_parameter = operation(version, "/send", "query", &[], parameters)
                .request()
                .parameter(ParameterLocation::Query, *name, &"one +%")
                .prepare()
                .unwrap();
            assert_eq!(with_parameter.target(), sent, "{version} {name:?}");
        }
    }
}

#[test]
fn a_parameter_and_a_query_key_of_one_name_are_one_field() {
    for version in VERSIONS {
        for (name, wire) in NAMES {
            let parameters = json!([parameter(version, "query", name)]);
            let operation = operation(version, "/send", "query", &[("Key", name)], parameters);
            let description = operation.describe().unwrap();
            assert_eq!(
                description.parameters[0].api_keys,
                ["Key"],
                "{version} {name:?}"
            );
            // Without a value the key supplies the parameter. A supplied value goes first.
            for (value, credential, expected) in [
                (None, Some("one"), "one"),
                (Some("two"), None, "two"),
                (Some("two"), Some("one"), "two"),
            ] {
                let mut request = operation.request();
                if let Some(value) = value {
                    request = request.parameter(ParameterLocation::Query, *name, &value);
                }
                if let Some(credential) = credential {
                    request = request.credential("Key", key(credential));
                }
                let request = request.prepare().unwrap();
                assert_eq!(
                    request.target(),
                    format!("{ORIGIN}/send?{wire}={expected}"),
                    "{version} {name:?} {value:?} {credential:?}"
                );
                assert_eq!(request.credential_schemes(), ["Key"]);
            }
            let error = operation.request().prepare().unwrap_err();
            assert_eq!(error.code(), Code::MissingCredential, "{version} {name:?}");
        }
    }
}

#[test]
fn a_content_parameter_writes_the_key_of_its_name() {
    // The parameter form-urlencodes its pair, so the name differs from the key's own.
    for version in VERSIONS.iter().filter(|v| **v != "2.0") {
        let parameters = json!([
            {"in": "query", "name": "a b*~", "content": {"text/plain": {}}}
        ]);
        let request = operation(version, "/send", "query", &[("Key", "a b*~")], parameters)
            .request()
            .credential("Key", key("a b*~"))
            .prepare()
            .unwrap();
        assert_eq!(
            request.target(),
            format!("{ORIGIN}/send?a+b*%7E=a+b*%7E"),
            "{version}"
        );
        assert_eq!(request.credential_schemes(), ["Key"], "{version}");
    }
}

#[test]
fn two_query_keys_of_one_name_take_one_value() {
    for version in VERSIONS {
        for (name, wire) in NAMES {
            let keys = [("First", *name), ("Second", *name)];
            let operation = operation(version, "/send", "query", &keys, json!([]));
            let prepare = |second| {
                operation
                    .request()
                    .credential("First", key("one"))
                    .credential("Second", key(second))
                    .prepare()
            };
            assert_eq!(
                prepare("one").unwrap().target(),
                format!("{ORIGIN}/send?{wire}=one"),
                "{version} {name:?}"
            );
            let error = prepare("two").unwrap_err();
            assert_eq!(
                error.code(),
                Code::CredentialCollision,
                "{version} {name:?}"
            );
            assert_eq!(
                error.reason(),
                Some(&DiagnosticReason::ConflictingCredentials {
                    first: "First".into(),
                    second: "Second".into(),
                })
            );
        }
        // Names that differ only in case, or only once decoded, are two parameters.
        for (first, second, sent) in [
            ("A b", "a b", "A%20b=one&a%20b=two"),
            ("a b", "a%20b", "a%20b=one&a%2520b=two"),
            ("a b", "a+b", "a%20b=one&a%2Bb=two"),
        ] {
            let keys = [("First", first), ("Second", second)];
            let request = operation(version, "/send", "query", &keys, json!([]))
                .request()
                .credential("First", key("one"))
                .credential("Second", key("two"))
                .prepare()
                .unwrap();
            assert_eq!(
                request.target(),
                format!("{ORIGIN}/send?{sent}"),
                "{version}"
            );
        }
    }
}

#[test]
fn a_query_key_never_joins_a_pair_that_the_path_writes() {
    for version in VERSIONS {
        for (name, fixed) in [
            ("api_key", "api_key=fixed"),
            ("access key", "access%20key=fixed"),
            ("access key", "access+key=fixed"),
            ("access[key]", "access%5Bkey%5D=fixed"),
            ("%", "%25=fixed"),
            ("", "=fixed"),
        ] {
            let path = format!("/send?{fixed}");
            let keys = [("Key", name)];
            let error = operation(version, &path, "query", &keys, json!([]))
                .request()
                .credential("Key", key("one"))
                .prepare()
                .unwrap_err();
            assert_eq!(error.code(), Code::CredentialCollision, "{version} {fixed}");
            // Once it is declared, the description publishes the value and no key is needed.
            let parameters = json!([parameter(version, "query", name)]);
            let request = operation(version, &path, "query", &keys, parameters)
                .request()
                .prepare()
                .unwrap();
            assert_eq!(request.target(), format!("{ORIGIN}{path}"), "{version}");
            assert!(request.credential_schemes().is_empty());
        }
        // A `%` that starts no escape stands for itself beside an escape or a plus sign.
        for fixed in ["a%20b%=fixed", "a+b%=fixed", "a%20b%25=fixed"] {
            let path = format!("/send?{fixed}");
            let keys = [("Key", "a b%")];
            let error = operation(version, &path, "query", &keys, json!([]))
                .request()
                .credential("Key", key("one"))
                .prepare()
                .unwrap_err();
            assert_eq!(error.code(), Code::CredentialCollision, "{version} {fixed}");
            let parameters = json!([parameter(version, "query", "a b%")]);
            let request = operation(version, &path, "query", &keys, parameters)
                .request()
                .prepare()
                .unwrap();
            assert!(request.credential_schemes().is_empty());
            assert!(!request.target().contains('&'), "{version} {fixed}");
        }
        // The escape is not UTF-8, so this pair has another name than the key.
        let request = operation(
            version,
            "/send?%FF=fixed",
            "query",
            &[("Key", "%FF")],
            json!([]),
        )
        .request()
        .credential("Key", key("one"))
        .prepare()
        .unwrap();
        assert_eq!(
            request.target(),
            format!("{ORIGIN}/send?%FF=fixed&%25FF=one"),
            "{version}"
        );
        // A plus sign in the path is a space, so this key has another name.
        let request = operation(
            version,
            "/send?a+b=fixed",
            "query",
            &[("Key", "a+b")],
            json!([]),
        )
        .request()
        .credential("Key", key("one"))
        .prepare()
        .unwrap();
        assert_eq!(
            request.target(),
            format!("{ORIGIN}/send?a+b=fixed&a%2Bb=one"),
            "{version}"
        );
    }
}

#[test]
fn a_member_that_the_input_names_leaves_the_query_key_in_place() {
    for version in VERSIONS.iter().filter(|v| **v != "2.0") {
        for (config, name, member, wire) in [
            (json!({}), "token", "token", "token"),
            (json!({}), "a b", "a b", "a%20b"),
            (
                json!({"style": "deepObject", "explode": true}),
                "p[a]",
                "a",
                "p%5Ba%5D",
            ),
        ] {
            let mut parameter = config;
            parameter["in"] = json!("query");
            parameter["name"] = json!("p");
            parameter["schema"] = json!({"type": "object"});
            let request = operation(
                version,
                "/send",
                "query",
                &[("Key", name)],
                json!([parameter]),
            )
            .request()
            .parameter(ParameterLocation::Query, "p", &json!({member: "input"}))
            .credential("Key", key("one"))
            .prepare()
            .unwrap();
            assert_eq!(
                request.target(),
                format!("{ORIGIN}/send?{wire}=input&{wire}=one"),
                "{version}"
            );
        }
    }
}

/// An exploded `form` object writes its members' names, so it supplies a key only by a member
/// of the key's name.
#[test]
fn an_object_that_does_not_write_the_key_leaves_it_to_the_credential() {
    let form = json!({"style": "form", "explode": true});
    let deep = json!({"style": "deepObject", "explode": true});
    let joined = json!({"style": "form", "explode": false});
    for (style, value, sent, supplies) in [
        (&form, json!({"other": "1"}), "other=1", false),
        (&form, json!({"token[x]": "1"}), "token%5Bx%5D=1", false),
        (&form, json!({"tokens": "1"}), "tokens=1", false),
        (
            &form,
            json!({"other": "1", "token": null}),
            "other=1",
            false,
        ),
        (&form, json!({"token": "1"}), "token=1", true),
        (
            &form,
            json!({"other": "1", "token": "2"}),
            "other=1&token=2",
            true,
        ),
        (&form, json!("1"), "token=1", true),
        (&form, json!(["1", "2"]), "token=1&token=2", true),
        (&joined, json!({"other": "1"}), "token=other,1", true),
        (&deep, json!({"other": "1"}), "token%5Bother%5D=1", true),
    ] {
        for whole in [false, true] {
            for version in VERSIONS.iter().filter(|v| **v != "2.0") {
                if whole && !version.starts_with("3.2") {
                    continue;
                }
                let mut parameter = json!({"in": "query", "name": "token", "schema": {}});
                if whole {
                    parameter = json!({"in": "querystring", "name": "filter", "content": {
                        "application/x-www-form-urlencoded": {
                            "schema": {"type": "object", "properties": {"token": {}}},
                            "encoding": {"token": style}
                        }
                    }});
                } else {
                    for (key, setting) in style.as_object().unwrap() {
                        parameter[key] = setting.clone();
                    }
                }
                let keys = [("Key", "token")];
                let operation = operation(version, "/send", "query", &keys, json!([parameter]));
                let request = || {
                    if whole {
                        let field = FormField::value("token", &value, Limits::default());
                        let field = field.unwrap().named_properties();
                        operation.request().querystring_fields("filter", [field])
                    } else {
                        (operation.request()).parameter(ParameterLocation::Query, "token", &value)
                    }
                };
                let case = format!("{version} {whole} {style} {value}");
                let with = request().credential("Key", key("s")).prepare().unwrap();
                let key = if supplies { "" } else { "&token=s" };
                assert_eq!(
                    with.target(),
                    format!("{ORIGIN}/send?{sent}{key}"),
                    "{case}"
                );
                assert_eq!(with.credential_schemes(), ["Key"], "{case}");
                // Without a credential the call lacks the key, and says so.
                let without = request().prepare().map(|r| r.target().to_owned());
                let without = without.map_err(|error| error.code());
                let expected = if supplies {
                    Ok(format!("{ORIGIN}/send?{sent}"))
                } else {
                    Err(Code::MissingCredential)
                };
                assert_eq!(without, expected, "{case}");
            }
        }
    }
}

#[test]
fn a_whole_query_form_writes_the_key_that_it_declares() {
    for (name, wire) in [("access key", "access+key"), ("%", "%25"), ("", "")] {
        let parameters = json!([{"in": "querystring", "name": "filter", "content": {
            "application/x-www-form-urlencoded": {"schema": {
                "type": "object", "properties": {name: {"type": "string"}}
            }}
        }}]);
        let operation = operation("3.2.1", "/send", "query", &[("Key", name)], parameters);
        let filled = operation
            .request()
            .querystring_fields("filter", [])
            .credential("Key", key("one"))
            .prepare()
            .unwrap();
        assert_eq!(filled.target(), format!("{ORIGIN}/send?{wire}=one"));
        assert_eq!(filled.credential_schemes(), ["Key"]);
        let given = FormField::value(name, &"two", Limits::default())
            .unwrap()
            .named_properties();
        let given = operation
            .request()
            .querystring_fields("filter", [given])
            .credential("Key", key("one"))
            .prepare()
            .unwrap();
        assert_eq!(given.target(), format!("{ORIGIN}/send?{wire}=two"));
    }
}

#[test]
fn header_and_cookie_key_names_are_still_tokens() {
    for version in VERSIONS {
        for location in ["header", "cookie"] {
            if version == &"2.0" && location == "cookie" {
                continue;
            }
            for name in ["access key", "access[key]"] {
                for declared in [false, true] {
                    let parameters = if declared {
                        json!([parameter(version, location, name)])
                    } else {
                        json!([])
                    };
                    let keys = [("Key", name)];
                    let operation = operation(version, "/send", location, &keys, parameters);
                    for parameter in operation.describe().unwrap().parameters {
                        assert!(parameter.api_keys.is_empty(), "{version} {location}");
                    }
                    let error = operation
                        .request()
                        .credential("Key", key("one"))
                        .prepare()
                        .unwrap_err();
                    assert_eq!(
                        error.code(),
                        Code::InvalidHeader,
                        "{version} {location} {name:?}"
                    );
                }
            }
        }
    }
}
