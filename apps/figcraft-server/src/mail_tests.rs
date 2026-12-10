//! Mails against a real server: an invitation and a new share mail the person, a changed access
//! doesn't, and an account that sends too many is held back.

use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use figcraft_collab::message::{Access, Account, Admin, AdminReply, Role};
use serde_json::json;

use crate::accounts_tests::{ask, signed_in, token, verifier};
use crate::mail::{Mail, MailConfig, Mailer, Notice, Outbox, PER_ACCOUNT_HOUR};
use crate::test_util::{TempDir, config, snapshot};

#[derive(Clone, Default)]
struct Kept(Arc<Mutex<Vec<Mail>>>);

impl Outbox for Kept {
    fn send(&mut self, _from: &str, mail: &Mail) -> Result<(), String> {
        self.0.lock().unwrap().push(mail.clone());
        Ok(())
    }
}

impl Kept {
    /// The mails sent, once one to `to` is among them: mails go out in the order they were queued,
    /// so every mail queued before it is there too.
    fn until(&self, to: &str) -> Vec<Mail> {
        let until = Instant::now() + Duration::from_secs(10);
        while !self.0.lock().unwrap().iter().any(|m| m.to == to) {
            assert!(Instant::now() < until, "no mail to {to}");
            std::thread::sleep(Duration::from_millis(10));
        }
        self.0.lock().unwrap().clone()
    }
}

fn mail_config() -> MailConfig {
    MailConfig {
        smtp: "smtps://mail.example.test".into(),
        user: String::new(),
        password: String::new(),
        from: "Kligma <kligma@example.test>".into(),
        app_url: "https://example.test/get".into(),
        invite_subject: crate::mail::INVITE_SUBJECT.into(),
        invite_body: crate::mail::INVITE_BODY.into(),
        share_subject: crate::mail::SHARE_SUBJECT.into(),
        share_body: crate::mail::SHARE_BODY.into(),
        password_link: String::new(),
        workspace_domains: Vec::new(),
    }
}

#[test]
fn invitations_and_new_shares_mail_the_person_once() {
    let dir = TempDir::new("mail");
    let kept = Kept::default();
    let mailer = Mailer::with_outbox(mail_config(), Box::new(kept.clone()));
    let server = crate::start_with_mail(&config(dir.path()), Some(verifier()), Some(mailer)).unwrap();
    let mut ada = signed_in(server.addr(), &token("ada", json!({})));

    let org = match ask(&mut ada, Admin::CreateOrg { name: "Diseño".into() }) {
        AdminReply::Org(d) => d.info.id,
        other => panic!("{other:?}"),
    };
    let org_id = org.clone();
    assert!(matches!(ask(&mut ada, Admin::Invite { org, email: "Bob@Example.test".into(), role: Role::Member }), AdminReply::Org(_)));
    let file = match ask(&mut ada, Admin::Publish { name: "Home".into(), snapshot: snapshot("Home") }) {
        AdminReply::Published { file, .. } => file.id,
        other => panic!("{other:?}"),
    };
    let share = |raw: &mut _, access| ask(raw, Admin::ShareWith { file: file.clone(), email: "carol@example.test".into(), access: Some(access) });
    assert!(matches!(share(&mut ada, Access::Comment), AdminReply::Sharing(_)));
    // A changed access, and a share that fails, mail nobody.
    assert!(matches!(share(&mut ada, Access::Edit), AdminReply::Sharing(_)));
    let refused = ask(&mut ada, Admin::ShareWith { file: "nope".into(), email: "dan@example.test".into(), access: Some(Access::View) });
    assert!(matches!(refused, AdminReply::Failed { .. }));

    // A last invitation: once its mail is out, so is every one before it.
    assert!(matches!(ask(&mut ada, Admin::Invite { org: org_id, email: "end@example.test".into(), role: Role::Guest }), AdminReply::Org(_)));
    let mails = kept.until("end@example.test");
    let to: Vec<&str> = mails.iter().map(|m| m.to.as_str()).collect();
    assert_eq!(to, ["bob@example.test", "carol@example.test", "end@example.test"], "one mail each, to the address in lower case");
    assert!(mails[0].subject.contains("Diseño") && mails[0].body.contains("bob@example.test"), "{:?}", mails[0]);
    assert!(mails[1].subject.contains("Home") && mails[1].body.contains("https://example.test/get"), "{:?}", mails[1]);
}

#[test]
fn an_account_sending_too_many_mails_is_held_back() {
    let kept = Kept::default();
    let mut mailer = Mailer::with_outbox(mail_config(), Box::new(kept.clone()));
    let ada = Account { id: "ada".into(), email: "ada@example.test".into(), name: "Ada".into() };
    let bob = Account { id: "bob".into(), email: "bob@example.test".into(), name: "Bob".into() };
    let notice = Notice::Share { file: "Home".into(), access: Access::View };
    let now = Instant::now();
    for i in 0..PER_ACCOUNT_HOUR + 5 {
        mailer.notify(&ada, &format!("p{i}@example.test"), &notice, now);
    }
    mailer.notify(&bob, "q@example.test", &notice, now);
    let sent = kept.until("q@example.test");
    assert_eq!(sent.iter().filter(|m| m.to.starts_with('p')).count(), PER_ACCOUNT_HOUR, "ada is held back, bob isn't");
    // An hour later ada may send again.
    mailer.notify(&ada, "later@example.test", &notice, now + Duration::from_secs(3601));
    kept.until("later@example.test");
}

#[test]
fn names_in_a_subject_stay_on_one_line() {
    let by = Account { id: "x".into(), email: "x@example.test".into(), name: "Eve\r\nBcc: all@example.test".into() };
    let mail = Notice::Invite { org: "Org\nX".into(), role: Role::Admin }.mail(&mail_config(), &by, "to@example.test");
    assert!(!mail.subject.contains(['\r', '\n']), "{:?}", mail.subject);
}

#[test]
fn the_password_never_travels_in_the_clear() {
    let with = |smtp: &str| crate::config::Config {
        mail_smtp: smtp.into(),
        mail_from: "Kligma <kligma@example.test>".into(),
        mail_user: "kligma".into(),
        mail_password: crate::config::Secret("secret".into()),
        ..Default::default()
    };
    assert!(with("smtp://smtp.example.test:587").check().is_err(), "plain SMTP to another machine");
    assert!(with("smtp://smtp.example.test:587?tls=required").check().is_ok());
    assert!(with("smtps://smtp.example.test:465").check().is_ok());
    assert!(!format!("{:?}", with("smtps://smtp.example.test:465")).contains("secret"), "the password isn't printed");
}
