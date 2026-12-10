//! In a file of an organization, agents always get its design system: with the design, as a
//! resource, in every prompt, and as findings after each change. A file of no organization gets
//! none of it.

use figcraft_mcp::{Backend, Headless, Server, call_tool};
use serde_json::{Value, json};

/// A real headless app whose `org.standards` answers as the organization's server would.
struct Org {
    inner: Headless,
    standards: Value,
}

impl Backend for Org {
    fn call(&mut self, method: &str, params: Value) -> Result<Value, String> {
        if method == "engine.execute" && params["command"] == "org.standards" {
            return Ok(self.standards.clone());
        }
        // The organization's own check, as the engine answers it for text with no text style
        // while the organization has an official library.
        if method == "engine.execute" && params["command"] == "org.check" {
            let mut unstyled = |id: &Value| {
                self.inner.call("node.get", json!({"id": id, "depth": 0})).is_ok_and(|n| {
                    let n = n.to_string();
                    n.contains("\"type\":\"TEXT\"") && !n.contains("textStyle")
                })
            };
            let ids: Vec<Value> = params["params"]["ids"].as_array().cloned().unwrap_or_default();
            let findings: Vec<Value> = ids.iter().filter(|id| unstyled(id)).map(|id| json!({"rule": "org.textStyle", "node": id})).collect();
            return Ok(json!({"org": self.standards["org"], "findings": findings}));
        }
        self.inner.call(method, params)
    }
    fn has_ui(&self) -> bool {
        false
    }
    fn describe(&self) -> String {
        "headless, in an organization".into()
    }
}

fn standards() -> Value {
    json!({
        "org": "o1",
        "docs": {"url": "https://design.example.test/kit", "label": "Kit"},
        "guidelines": "Buttons say what they do.",
        "library": {"file": "f1", "name": "Kit", "enabled": true, "id": "lib1", "components": [{"id": 7, "name": "Button"}], "styles": [{"id": "s1", "name": "Brand/Primary"}]},
    })
}

fn org_app() -> Org {
    Org { inner: Headless::new(), standards: standards() }
}

fn ok(b: &mut dyn Backend, tool: &str, args: Value) -> Value {
    let r = call_tool(b, tool, &args);
    assert!(!r.is_error, "{tool}: {}", r.first_text());
    serde_json::from_str(r.first_text()).unwrap()
}

#[test]
fn the_design_comes_with_the_organizations_standards() {
    let mut b = org_app();
    let ctx = ok(&mut b, "design_context", json!({}));
    assert_eq!(ctx["standards"]["docs"]["url"], "https://design.example.test/kit");
    assert_eq!(ctx["standards"]["library"]["components"][0]["name"], "Button");
    // A file of no organization: nothing added.
    let mut plain = Org { inner: Headless::new(), standards: json!({"org": null}) };
    assert!(ok(&mut plain, "design_context", json!({})).get("standards").is_none());
}

#[test]
fn a_change_that_leaves_the_organizations_library_reports_a_finding() {
    let mut b = org_app();
    let off = ok(&mut b, "create_node", json!({"type": "text", "text": "Hola", "x": 0, "y": 0}));
    let findings = off["standards"]["findings"].as_array().cloned().unwrap_or_default();
    assert!(findings.iter().any(|f| f["rule"] == "org.textStyle"), "{off}");
    // A rectangle has no text to style: no such finding.
    let shape = ok(&mut b, "create_node", json!({"type": "rectangle", "x": 0, "y": 60, "width": 40, "height": 40, "props": {"fill": "#FF0000"}}));
    assert!(shape["standards"]["findings"].as_array().is_some_and(|f| !f.iter().any(|x| x["rule"] == "org.textStyle")), "{shape}");
    // A file of no organization: no standards in the result.
    let mut plain = Org { inner: Headless::new(), standards: json!({"org": null}) };
    let made = ok(&mut plain, "create_node", json!({"type": "rectangle", "x": 0, "y": 0, "width": 40, "height": 40, "props": {"fill": "#FF0000"}}));
    assert!(made.get("standards").is_none(), "{made}");
}

#[test]
fn every_prompt_and_the_resource_carry_the_organizations_standards() {
    let mut s = Server::new(Box::new(org_app()));
    let mut ask = |msg: Value| -> Value { serde_json::from_str(&s.handle_line(&msg.to_string()).unwrap()).unwrap() };
    let prompt = ask(json!({"jsonrpc": "2.0", "id": 1, "method": "prompts/get", "params": {"name": "implement_design", "arguments": {}}}));
    let text = prompt["result"]["messages"][0]["content"]["text"].as_str().unwrap().to_string();
    assert!(
        text.contains("always follow its design system") && text.contains("https://design.example.test/kit") && text.contains("\"Button\""),
        "{text}"
    );
    assert!(text.contains("Buttons say what they do."), "{text}");
    let res = ask(json!({"jsonrpc": "2.0", "id": 2, "method": "resources/read", "params": {"uri": "figcraft://design-system"}}));
    let body: Value = serde_json::from_str(res["result"]["contents"][0]["text"].as_str().unwrap()).unwrap();
    assert_eq!(body["guidelines"], "Buttons say what they do.");
}
