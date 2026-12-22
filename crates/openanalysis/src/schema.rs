//! The embedded JSON Schemas and the schema pass.

use crate::Diagnostic;
use jsonschema::{Retrieve, Uri, Validator};
use serde_json::Value;
use std::sync::OnceLock;

const DOCUMENT: &str = include_str!("../../../schema/document.schema.json");
const TRACK: &str = include_str!("../../../schema/track.schema.json");
const LIBRARY: &str = include_str!("../../../schema/library.schema.json");
const DOCUMENT_ID: &str = "https://openanalysis.dev/schema/1.0/document.schema.json";

/// Serves the embedded document schema for `$ref`s from the track and library schemas.
struct Embedded;

impl Retrieve for Embedded {
    fn retrieve(
        &self,
        uri: &Uri<String>,
    ) -> Result<Value, Box<dyn std::error::Error + Send + Sync>> {
        if uri.as_str() == DOCUMENT_ID {
            Ok(serde_json::from_str(DOCUMENT)?)
        } else {
            Err(format!("no embedded schema for {uri}").into())
        }
    }
}

fn build(root: &str) -> Validator {
    let root: Value = serde_json::from_str(root).expect("embedded schema is valid JSON");
    jsonschema::options()
        .should_validate_formats(true)
        .with_retriever(Embedded)
        .build(&root)
        .expect("embedded schema compiles")
}

fn sidecar() -> &'static Validator {
    static V: OnceLock<Validator> = OnceLock::new();
    V.get_or_init(|| build(TRACK))
}

fn library() -> &'static Validator {
    static V: OnceLock<Validator> = OnceLock::new();
    V.get_or_init(|| build(LIBRARY))
}

/// Run the schema pass for the sidecar or library layout.
pub fn validate(value: &Value, sidecar_layout: bool) -> Vec<Diagnostic> {
    let validator = if sidecar_layout { sidecar() } else { library() };
    validator
        .iter_errors(value)
        .map(|e| Diagnostic {
            path: e.instance_path().to_string(),
            message: e.to_string(),
        })
        .collect()
}
