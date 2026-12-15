//! Accounts against a real server: a token signed by the identity provider's key opens an account
//! connection as that person, whose files are theirs (listed and managed from any connection they
//! sign in on, also after a restart) and nobody else's; tokens for another server, expired or
//! forged ones are refused, and a server without accounts says so.

use std::collections::HashMap;

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD;
use figcraft_collab::message::{Accounts, Admin, AdminReply, ClientMsg, OpenAccount, PROTOCOL, ServerMsg};
use ring::rand::SystemRandom;
use ring::signature::{RSA_PKCS1_SHA256, RsaKeyPair};
use serde_json::{Value, json};

use crate::accounts::{AccountsConfig, Key, Verifier};
use crate::store::now;
use crate::test_util::{Raw, TempDir, config, snapshot};

const ISSUER: &str = "https://auth.example.test";
pub(crate) const RESOURCE: &str = "https://kligma.example.test/";

fn key_pair() -> RsaKeyPair {
    RsaKeyPair::from_pkcs8(include_bytes!("testdata/accounts-test-key.pk8")).unwrap()
}

/// The identity provider's keys as the server would fetch them.
pub(crate) fn verifier() -> Verifier {
    verifier_for(ISSUER)
}

/// The keys of the provider at `issuer`.
pub(crate) fn verifier_for(issuer: &str) -> Verifier {
    let k = key_pair();
    let public = ring::rsa::PublicKeyComponents::<Vec<u8>>::from(k.public());
    let key = Key { n: public.n, e: public.e };
    let cfg = AccountsConfig { issuer: issuer.into(), resource: RESOURCE.into(), scope: "kligma".into() };
    Verifier::with_keys(cfg, HashMap::from([("2026-12".to_string(), key)]))
}

/// An access token as the provider signs it, with `claims` over the usual ones.
pub(crate) fn token(sub: &str, claims: Value) -> String {
    token_from(ISSUER, sub, claims)
}

/// An access token the provider at `issuer` signs.
pub(crate) fn token_from(issuer: &str, sub: &str, claims: Value) -> String {
    let header = json!({"alg": "RS256", "typ": "at+jwt", "kid": "2026-12"});
    let mut body = json!({
        "iss": issuer, "aud": RESOURCE, "sub": sub, "exp": now() + 3600, "iat": now(),
        "email": format!("{sub}@example.test"), "name": sub, "scope": "kligma",
    });
    for (k, v) in claims.as_object().unwrap() {
        body[k] = v.clone();
    }
    let signed = format!("{}.{}", URL_SAFE_NO_PAD.encode(header.to_string()), URL_SAFE_NO_PAD.encode(body.to_string()));
    let mut sig = vec![0; key_pair().public().modulus_len()];
    key_pair().sign(&RSA_PKCS1_SHA256, &SystemRandom::new(), signed.as_bytes(), &mut sig).unwrap();
    format!("{signed}.{}", URL_SAFE_NO_PAD.encode(sig))
}

pub(crate) fn open_account(addr: std::net::SocketAddr, token: &str) -> (Raw, ServerMsg) {
    let mut raw = Raw::connect(addr);
    raw.send(&ClientMsg::OpenAccount(OpenAccount {
        protocol: PROTOCOL,
        client_version: figcraft_collab::message::client_version(),
        token: token.into(),
    }));
    let first = raw.next();
    (raw, first)
}

pub(crate) fn signed_in(addr: std::net::SocketAddr, token: &str) -> Raw {
    match open_account(addr, token) {
        (raw, ServerMsg::Accounts(a)) if a.me.is_some() => raw,
        (_, other) => panic!("not signed in: {other:?}"),
    }
}

pub(crate) fn ask(raw: &mut Raw, req: Admin) -> AdminReply {
    raw.send(&ClientMsg::Admin(req));
    match raw.next() {
        // As a client does: the forms with link expiry read back as the plain ones.
        ServerMsg::Admin(r) => r.read(),
        other => panic!("answered {other:?}"),
    }
}

fn mine(raw: &mut Raw) -> Vec<String> {
    match ask(raw, Admin::Mine) {
        AdminReply::Mine(files) => files.into_iter().map(|f| f.id).collect(),
        other => panic!("answered {other:?}"),
    }
}

#[test]
fn a_signed_in_person_owns_what_they_publish_and_nobody_else_does() {
    let dir = TempDir::new("accounts-own");
    let mut server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();

    let mut ada = signed_in(addr, &token("ada", json!({})));
    let file = match ask(&mut ada, Admin::Publish { name: "Ada's file".into(), snapshot: snapshot("Ada's file") }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("publish answered {other:?}"),
    };
    assert_eq!(mine(&mut ada), vec![file.clone()]);
    // From another connection (another computer), the same person manages it without any token.
    let mut ada_elsewhere = signed_in(addr, &token("ada", json!({})));
    assert_eq!(ask(&mut ada_elsewhere, Admin::Rename { file: file.clone(), name: "Renamed".into() }), AdminReply::Done);

    let mut bob = signed_in(addr, &token("bob", json!({})));
    assert!(mine(&mut bob).is_empty(), "someone else's files aren't listed as yours");
    for req in
        [Admin::Rename { file: file.clone(), name: "Mine now".into() }, Admin::Links { file: file.clone() }, Admin::Remove { file: file.clone() }]
    {
        assert!(matches!(ask(&mut bob, req), AdminReply::Failed { .. }), "another account can't manage the file");
    }
    assert!(matches!(ask(&mut bob, Admin::Listing), AdminReply::Failed { .. }), "an account isn't the operator");

    // Ownership is kept with the file: after a restart it is still Ada's.
    drop((ada, ada_elsewhere, bob));
    server.stop();
    drop(server);
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));
    assert_eq!(mine(&mut ada), vec![file]);
}

#[test]
fn tokens_for_another_server_expired_or_forged_are_refused() {
    let dir = TempDir::new("accounts-refused");
    let server = crate::start_with(&config(dir.path()), Some(verifier())).unwrap();
    let addr = server.addr();
    let good = token("ada", json!({}));
    let forged = {
        // The same signature over different claims.
        let mut parts: Vec<String> = good.split('.').map(str::to_string).collect();
        let claims = json!({"iss": ISSUER, "aud": RESOURCE, "sub": "eve", "exp": now() + 3600, "scope": "kligma"});
        parts[1] = URL_SAFE_NO_PAD.encode(claims.to_string());
        parts.join(".")
    };
    for (what, bad) in [
        ("another server's", token("ada", json!({"aud": "https://other.example.test/"}))),
        ("another provider's", token("ada", json!({"iss": "https://evil.example.test"}))),
        ("expired", token("ada", json!({"exp": now() - 3600}))),
        ("without the scope", token("ada", json!({"scope": "other"}))),
        ("forged", forged),
        ("junk", "not.a.token".to_string()),
    ] {
        assert!(matches!(open_account(addr, &bad).1, ServerMsg::Refused { .. }), "a {what} token was taken");
    }

    // Without a token the connection only learns where to sign in, and can do nothing.
    let (mut anon, first) = open_account(addr, "");
    assert_eq!(
        *match first {
            ServerMsg::Accounts(a) => a,
            other => panic!("answered {other:?}"),
        },
        Accounts { issuer: ISSUER.into(), resource: RESOURCE.into(), me: None, password: String::new() }
    );
    assert!(matches!(ask(&mut anon, Admin::Publish { name: "x".into(), snapshot: snapshot("x") }), AdminReply::Failed { .. }));
}

#[test]
fn a_server_without_accounts_refuses_account_connections() {
    let dir = TempDir::new("accounts-none");
    let server = crate::start(&config(dir.path())).unwrap();
    assert!(matches!(open_account(server.addr(), "").1, ServerMsg::Refused { .. }));
}
