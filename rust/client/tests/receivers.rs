use dynamic_openapi_client::{
    Document, Limits,
    receivers::{CallbackStep, Catalog, Error},
};

const ORDERS: &str = r##"{
 "openapi":"3.1.2","info":{"title":"Orders","version":"1"},
 "paths":{"/orders":{"post":{"responses":{"201":{"description":"ok"}},"callbacks":{
   "one":{"$ref":"#/components/callbacks/onUpdate"},
   "two":{"$ref":"#/components/callbacks/onUpdate"}
 }}},"/empty":{}},
 "components":{"callbacks":{"onUpdate":{"{$request.body#/callbackUrl}":{"post":{
 "operationId":"receiveOrderUpdate","requestBody":{"content":{"application/json":{"schema":{"enum":[9007199254740993]}}}},
 "responses":{"204":{"description":"received"},"409":{"description":"declined","headers":{"X-Why":{"schema":{"type":"string"}}}}}
 }}}}}
}"##;

#[test]
fn same_contract_two_distinct_uses_and_an_exact_target_key() {
    for version in ["3.0.4", "3.1.2", "3.2.1"] {
        let source = ORDERS.replace("3.1.2", version);
        let doc = Document::parse(
            source,
            Some("https://source.invalid/root.json"),
            Limits::default(),
        )
        .unwrap();
        let view = Catalog::inspect(&doc, &Limits::default(), 1 << 20, &|| false).unwrap();
        assert!(view.rows().deferred.is_empty());
        assert_eq!(view.rows().methods.len(), 2);
        let first = CallbackStep {
            name: "one",
            expression: "{$request.body#/callbackUrl}",
            method: "POST",
        };
        let second = CallbackStep {
            name: "two",
            ..first
        };
        let a = view.select("/orders", "POST", &[first]).unwrap();
        let b = view.select("/orders", "POST", &[second]).unwrap();
        assert_ne!(a.declaration.site, b.declaration.site);
        assert_eq!(a.receiver.site, b.receiver.site);
        assert_eq!(
            a.expression_resource.retrieval_uri(),
            Some("https://source.invalid/root.json")
        );
        assert!(
            a.operation
                .get("responses")
                .unwrap()
                .get("204")
                .unwrap()
                .get("content")
                .is_none()
        );
        assert!(a.operation.pointer("/responses/409/headers/X-Why").is_ok());
        assert_eq!(
            a.operation
                .pointer("/requestBody/content/application~1json/schema/enum/0")
                .unwrap()
                .raw(),
            "9007199254740993"
        );
        for other in [
            CallbackStep {
                expression: "{$request.body#/alternateUrl}",
                ..first
            },
            CallbackStep {
                method: "GET",
                ..first
            },
            CallbackStep {
                name: "onUpdate",
                ..first
            },
        ] {
            assert!(view.select("/orders", "POST", &[other]).is_none());
        }
        assert!(view.select("/empty", "POST", &[first]).is_none());
        assert!(view.select("/orders", "GET", &[first]).is_none());
        assert!(view.select("/orders", "POST", &[first, second]).is_none());
        assert!(view.select("/orders", "POST", &[]).is_none());
        assert!(matches!(
            Catalog::inspect(&doc, &Limits::default(), 1 << 20, &|| true),
            Err(Error::Cancelled)
        ));
        assert!(matches!(
            Catalog::inspect(&doc, &Limits::default(), 0, &|| false),
            Err(Error::ResultLimit)
        ));
    }
}

#[test]
fn selected_use_reads_only_the_enclosing_exchange() {
    use dynamic_openapi_client::{
        exact::Value,
        receivers::{Exchange, Fields, TargetError},
    };
    let request=Value::parse(r#"{"callbackUrl":"https://merchant.invalid/a","dest/map":{"~url":"https://merchant.invalid/c"},"id":9007199254740993,"nil":null}"#,Default::default()).unwrap();
    let response = Value::parse(
        r#"{"next":["https://merchant.invalid/d","https://merchant.invalid/e"]}"#,
        Default::default(),
    )
    .unwrap();
    let mut facts = Exchange {
        method: Some("POST"),
        status: Some(201),
        request: Fields {
            body: Some(&request),
            ..Default::default()
        },
        response: Fields {
            body: Some(&response),
            headers: &[("lOCATION", "https://merchant.invalid/b")],
            ..Default::default()
        },
        ..Default::default()
    };
    for version in ["3.0.4", "3.1.2", "3.2.1"] {
        let target = |expression: &str, facts: &Exchange<'_>, limit| {
            let text = ORDERS
                .replace("3.1.2", version)
                .replace("{$request.body#/callbackUrl}", expression);
            let doc = Document::parse(
                text,
                Some("https://source.invalid/root.json"),
                Limits::default(),
            )
            .unwrap();
            let catalog = Catalog::inspect(&doc, &Limits::default(), 1 << 20, &|| false).unwrap();
            let step = CallbackStep {
                name: "one",
                expression,
                method: "POST",
            };
            catalog
                .select("/orders", "POST", &[step])
                .unwrap()
                .target(facts, limit)
        };
        for (expr, end) in [
            ("{$request.body#/callbackUrl}", "a"),
            ("{$response.header.Location}", "b"),
            ("{$request.body#/dest~1map/~0url}", "c"),
            ("{$response.body#/next/1}", "e"),
            (
                "https://merchant.invalid/receipt/{$request.body#/id}?s={$statusCode}",
                "receipt/9007199254740993?s=201",
            ),
        ] {
            let expected = format!("https://merchant.invalid/{end}");
            assert_eq!(target(expr, &facts, expected.len()), Ok(expected.clone()));
            assert_eq!(
                target(expr, &facts, expected.len() - 1),
                Err(TargetError::Limit)
            );
        }
        assert_eq!(
            target("{$request.body#/absent}", &facts, 100),
            Err(TargetError::Missing)
        );
        assert_eq!(
            target("{$request.body#/nil}", &facts, 100),
            Err(TargetError::Shape)
        );
        assert_eq!(
            target("{$request.body#/id}", &facts, 100),
            Err(TargetError::Shape)
        );
        assert_eq!(
            target("{$request.header.Location}", &facts, 100),
            Err(TargetError::Missing)
        );
        assert_eq!(
            target(
                "https://merchant.invalid/{$request.body#/callbackUrl}",
                &facts,
                100
            ),
            Err(TargetError::Encoding)
        );
        let original = facts.response.headers;
        facts.response.headers = &[
            ("Location", "https://a.invalid"),
            ("location", "https://b.invalid"),
        ];
        assert_eq!(
            target("{$response.header.Location}", &facts, 100),
            Err(TargetError::Multiple)
        );
        facts.response.headers = original;
    }
}
