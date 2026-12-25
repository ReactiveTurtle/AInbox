//! Source-neutral model guardrails; no runtime installation or external calls.
use arch_lint::{Analyzer, LintResult, Session, declarative};
use std::{
    fs,
    path::{Path, PathBuf},
    sync::{
        Arc,
        atomic::{AtomicUsize, Ordering},
    },
};

const CONFIG: &str = include_str!("../arch-lint.toml");

// Session's default runner skips parse errors. Use the supported strict builder,
// keeping exactly the same config/preset/declarative rules, with no silent skips.
fn analyze(root: impl AsRef<Path>) -> Result<LintResult, Box<dyn std::error::Error>> {
    let session = Session::from_config_str(root, CONFIG)?;
    let declared = Arc::new(declarative::load_config_from_toml(CONFIG)?);
    let mut builder = Analyzer::builder()
        .root(session.analysis_root())
        .config(session.config().clone())
        .declarative(Arc::clone(&declared))
        .fail_on_parse_error(true);
    for rule in session
        .preset()
        .rules_with_config(session.config())?
        .into_iter()
        .chain(declarative::create_rules_shared(&declared))
    {
        builder = builder.rule_box(rule);
    }
    for rule in declarative::create_project_rules_shared(&declared) {
        builder = builder.project_rule_box(rule);
    }
    Ok(builder.build()?.analyze()?)
}

#[test]
fn source_neutral_model_does_not_depend_on_io_or_adapters() {
    let result = analyze(env!("CARGO_MANIFEST_DIR")).unwrap();
    assert!(
        result.files_checked > 40,
        "source discovery must not silently skip modules"
    );
    assert!(
        !result.has_warnings(),
        "{}",
        result.format_test_report(arch_lint::Severity::Warning)
    );
}

struct Fixture(PathBuf);
impl Fixture {
    fn new(model: &str) -> Self {
        static NEXT: AtomicUsize = AtomicUsize::new(0);
        let parent = std::env::temp_dir().join("opencode");
        fs::create_dir_all(&parent).unwrap();
        let path = parent.join(format!(
            "ainbox-architecture-{}-{}-{}",
            std::process::id(),
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .unwrap()
                .as_nanos(),
            NEXT.fetch_add(1, Ordering::Relaxed)
        ));
        fs::create_dir(&path).unwrap();
        let fixture = Self(path);
        fixture.write(
            "Cargo.toml",
            "[package]\nname='fixture'\nversion='0.1.0'\nedition='2024'\n",
        );
        fixture.write(
            "src/lib.rs",
            "pub mod inbox; pub mod service; pub mod sqlite; pub mod opencode; pub mod bootstrap;",
        );
        fixture.write("src/service.rs", "pub struct Port;");
        fixture.write("src/sqlite.rs", "pub struct SqliteInbox;");
        fixture.write("src/opencode.rs", "pub struct Client;");
        fixture.write("src/bootstrap.rs", "pub struct Composition;");
        fixture.write("src/inbox.rs", model);
        fixture
    }
    fn write(&self, relative: &str, content: &str) {
        let path = self.0.join(relative);
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        fs::write(path, content).unwrap();
    }
    fn run(&self) -> LintResult {
        analyze(&self.0).unwrap()
    }
}
impl Drop for Fixture {
    fn drop(&mut self) {
        fs::remove_dir_all(&self.0).unwrap();
    }
}

#[test]
fn model_may_use_pure_data_and_application_may_depend_on_model() {
    let f =
        Fixture::new("use serde::Serialize; #[derive(Serialize)] pub struct Item { id: String }");
    f.write(
        "src/service.rs",
        "use crate::inbox::Item; pub fn receive(_: Item) {}",
    );
    let result = f.run();
    assert_eq!(result.files_checked, 6);
    assert!(!result.has_warnings(), "{:?}", result.violations);
}

#[test]
fn imports_grouped_aliases_and_inline_io_are_rejected_without_string_false_positives() {
    for source in [
        "use rusqlite::Connection;",
        "use reqwest::{Client as Http, Response};",
        "pub fn load() { let _ = std::fs::read(\"unused\"); }",
        "pub fn load() { let _ = tokio_rusqlite::Connection::open_in_memory(); }",
    ] {
        let result = Fixture::new(source).run();
        assert!(
            result.violations.iter().any(|v| v.code == "ALD001"),
            "not caught: {source}"
        );
    }
    let result =
        Fixture::new("// use rusqlite::Connection;\npub const TEXT: &str = \"reqwest::Client\";")
            .run();
    assert!(!result.has_warnings());
}

#[test]
fn model_cannot_reach_application_storage_or_source_adapter() {
    for source in [
        "use crate::service::Port;",
        "use crate::{sqlite::SqliteInbox};",
        "pub fn f(_: crate::opencode::Client) {}",
        "use super::sqlite::SqliteInbox;",
        "use crate::bootstrap::Composition;",
        "pub fn f(_: crate::bootstrap::Composition) {}",
    ] {
        let result = Fixture::new(source).run();
        assert!(
            result.violations.iter().any(|v| v.code == "ALD003"),
            "not caught: {source}"
        );
    }
}

#[test]
fn malformed_rust_cannot_silently_pass_analysis() {
    let f = Fixture::new("pub fn broken( {");
    assert!(analyze(&f.0).is_err());
}

#[test]
fn extracted_crates_are_discovered_and_allow_only_inward_dependencies() {
    let f = Fixture::new("pub struct Item;");
    f.write("crates/ainbox-domain/src/lib.rs", "pub struct Name;");
    f.write(
        "crates/ainbox-application/src/lib.rs",
        "use ainbox_domain::Name; pub fn register(_: Name) {}",
    );
    let result = f.run();
    assert_eq!(
        result.files_checked, 8,
        "both crate source trees must be discovered"
    );
    assert!(!result.has_warnings(), "{:?}", result.violations);
}

#[test]
fn extracted_crates_cannot_import_root_adapters_or_io() {
    for package in ["ainbox-domain", "ainbox-application"] {
        for source in [
            "use ainbox::api::consumer_registration;",
            "use ainbox::sqlite::SqliteInbox;",
            "use ainbox::{service::InboxService as Legacy};",
            "use ainbox::service::ServiceError;",
            "use ainbox::secrets::SecretStore;",
            "use ainbox::infrastructure::secrets::WindowsSecrets;",
            "use ainbox::bootstrap::serve;",
            "pub fn f(_: ainbox::bootstrap::Composition) {}",
            "use axum::Router;",
            "use reqwest::{Client as Http};",
            "use rusqlite::Connection;",
            "use keyring::Entry;",
            "use utoipa::ToSchema;",
            "pub fn f() { let _ = std::fs::read(\"unused\"); }",
            "pub fn f() { let _ = tokio_rusqlite::Connection::open_in_memory(); }",
        ] {
            let f = Fixture::new("pub struct Item;");
            f.write(&format!("crates/{package}/src/lib.rs"), source);
            assert!(
                f.run().violations.iter().any(|v| v.code == "ALD001"),
                "not caught in {package}: {source}"
            );
        }
    }
    let f = Fixture::new("pub struct Item;");
    f.write(
        "crates/ainbox-domain/src/lib.rs",
        "use ainbox_application::consumers::register_consumer;",
    );
    assert!(f.run().violations.iter().any(|v| v.code == "ALD001"));
}

#[test]
fn malformed_extracted_crate_source_is_not_silently_skipped() {
    for package in ["ainbox-domain", "ainbox-application"] {
        let f = Fixture::new("pub struct Item;");
        f.write(&format!("crates/{package}/src/lib.rs"), "pub fn broken( {");
        assert!(analyze(&f.0).is_err());
    }
}

#[test]
fn bootstrap_may_compose_concrete_storage_and_io_outside_application() {
    let f = Fixture::new("pub struct Item;");
    f.write(
        "src/bootstrap.rs",
        "use crate::sqlite::SqliteInbox; use axum::Router; pub fn compose(_: SqliteInbox) { let _ = std::env::current_exe(); let _ = tokio::net::TcpListener::bind(\"127.0.0.1:0\"); }",
    );
    let result = f.run();
    assert_eq!(result.files_checked, 6);
    assert!(!result.has_warnings(), "{:?}", result.violations);
}

#[test]
fn extracted_package_manifests_have_no_backwards_or_io_dependencies() {
    // Fail closed on any new dependency table/edge, including dev/build/target ones.
    // Cargo compilation enforces the declared package edges; syntax lint is not a resolver.
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    for (package, expected) in [
        ("ainbox-domain", vec![]),
        (
            "ainbox-application",
            vec!["ainbox-domain = { path = \"../ainbox-domain\" }"],
        ),
    ] {
        let manifest =
            fs::read_to_string(root.join(format!("crates/{package}/Cargo.toml"))).unwrap();
        let mut section = "";
        let mut dependencies = Vec::new();
        for line in manifest
            .lines()
            .map(str::trim)
            .filter(|line| !line.is_empty())
        {
            if line.starts_with('[') {
                assert!(
                    matches!(line, "[package]" | "[dependencies]"),
                    "unexpected dependency section: {line}"
                );
                section = line;
            } else if section == "[dependencies]" {
                dependencies.push(line);
            }
        }
        assert_eq!(dependencies, expected, "unexpected dependency in {package}");
    }
}

#[test]
fn dispatch_coordinator_allows_ports_but_rejects_http_and_concrete_infrastructure() {
    for (source, forbidden) in [
        (
            "use super::ProducerActionTransport; pub struct Fake;",
            false,
        ),
        ("use reqwest::{Client as Http};", true),
        ("pub fn f(_: reqwest::Client) {}", true),
        (
            "use crate::infrastructure::producer_dispatch::HttpProducerActionTransport;",
            true,
        ),
        (
            "pub fn f(_: crate::infrastructure::producer_dispatch::HttpProducerActionTransport) {}",
            true,
        ),
    ] {
        let f = Fixture::new("pub struct Item;");
        f.write(
            "crates/ainbox-application/src/dispatch/coordinator.rs",
            source,
        );
        let result = f.run();
        assert_eq!(
            result.violations.iter().any(|v| v.code == "ALD001"),
            forbidden,
            "{source}: {:?}",
            result.violations
        );
    }
}
