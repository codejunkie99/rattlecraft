//! Runs one command of the catalog for a client that is not the desktop application.
//!
//! The engine ignores a wrong parameter of a base command and uses the default value. This
//! module checks the parameters first, so the client sees its mistake.

use std::panic::{AssertUnwindSafe, catch_unwind};

use serde_json::{Value, json};

use super::{catalog, schema};
use crate::session::StudioSession;

/// The result of a command that succeeded.
#[derive(Clone, Debug, PartialEq)]
pub struct Outcome {
    /// The JSON result of the command.
    pub result: Value,
    /// Facts that the caller must know, for example a parameter that the command ignores.
    pub notes: Vec<String>,
}

/// The reason why a command failed.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Failure {
    pub message: String,
    /// The parameters that the command accepts.
    pub schema: Option<Value>,
    /// The engine stopped unexpectedly. This is a defect of the engine.
    pub internal: bool,
}

impl Failure {
    pub fn new(message: impl Into<String>) -> Self {
        Self {
            message: message.into(),
            ..Self::default()
        }
    }
}

impl From<String> for Failure {
    fn from(message: String) -> Self {
        Self::new(message)
    }
}

/// Checks the id and the parameters without a session. The result is the parameters to use.
pub fn check(id: &str, params: &Value) -> Result<Value, Failure> {
    if catalog::find(id).is_none() {
        let similar = catalog::similar(id);
        let hint = if similar.is_empty() {
            String::new()
        } else {
            format!(". Similar commands: {}", similar.join(", "))
        };
        return Err(Failure::new(format!("Unknown command `{id}`{hint}")));
    }
    let params = match params {
        Value::Null => json!({}),
        Value::Object(_) => params.clone(),
        _ => {
            return Err(Failure::new(
                "The parameters of a command must be a JSON object",
            ));
        }
    };
    // An area checks its parameters. Its description can be less exact than its code.
    if catalog::is_area_command(id) {
        return Ok(params);
    }
    let schema = catalog::input_schema(id);
    match schema::validate(&schema, &params) {
        Ok(()) => Ok(whole_numbers(params, &schema)),
        Err(message) => Err(Failure {
            message,
            schema: Some(schema),
            internal: false,
        }),
    }
}

/// Runs a command.
pub fn run_command(
    session: &mut StudioSession,
    id: &str,
    params: &Value,
) -> Result<Outcome, Failure> {
    let params = check(id, params)?;
    let result = guarded(session, |s| s.dispatch(id, &params))?.map_err(|message| Failure {
        message,
        schema: catalog::has_complete_schema(id).then(|| catalog::input_schema(id)),
        internal: false,
    })?;
    let mut notes = Vec::new();
    if let Some(action) = result.get("ui_action").and_then(Value::as_str) {
        notes.push(format!(
            "`{id}` only opens `{action}` in the desktop application. The document did not change."
        ));
    }
    if catalog::has_complete_schema(id) {
        let schema = catalog::input_schema(id);
        for key in params.as_object().into_iter().flatten().map(|(k, _)| k) {
            if schema["properties"].get(key).is_none() {
                notes.push(format!("`{id}` has no parameter `{key}`."));
            }
        }
    }
    Ok(Outcome { result, notes })
}

/// Runs engine code and changes a panic into an error. The program then continues with the
/// other requests of the client.
pub fn guarded<T>(
    session: &mut StudioSession,
    f: impl FnOnce(&mut StudioSession) -> T,
) -> Result<T, Failure> {
    let before = (
        session.history_labels.len(),
        session.history_labels.last().cloned(),
    );
    if let Ok(value) = catch_unwind(AssertUnwindSafe(|| f(session))) {
        return Ok(value);
    }
    // The command can stop after it added an undo step and changed a part of the document.
    let after = (
        session.history_labels.len(),
        session.history_labels.last().cloned(),
    );
    let restored =
        before != after && catch_unwind(AssertUnwindSafe(|| session.undo())).unwrap_or(false);
    let state = if restored {
        "The last undo step was restored."
    } else {
        "Check the document before you continue."
    };
    Err(Failure {
        message: format!("The engine stopped unexpectedly in this operation. {state}"),
        schema: None,
        internal: true,
    })
}

/// Changes numbers such as 4.0 to 4 where the schema has an integer. The engine reads an
/// integer only from a JSON number without a decimal point.
fn whole_numbers(mut params: Value, schema: &Value) -> Value {
    for (key, value) in params.as_object_mut().into_iter().flatten() {
        if schema["properties"][key.as_str()]["type"] == "integer"
            && value.is_f64()
            && let Some(n) = value.as_f64()
        {
            *value = json!(n as i64);
        }
    }
    params
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::rt_core::color::Rgba8;

    fn session() -> StudioSession {
        StudioSession::new_blank("test", 32, 24, Rgba8::new(200, 100, 50, 255))
    }

    #[test]
    fn a_command_gives_its_result_and_notes() {
        let mut s = session();
        let done = run_command(
            &mut s,
            "image.imageSize",
            &json!({"width": 16.0, "height": 12}),
        );
        let result = done.unwrap().result;
        for (key, wanted) in [
            ("ok", json!(true)),
            ("width", json!(16)),
            ("height", json!(12)),
        ] {
            assert_eq!(result[key], wanted, "{key}");
        }
        assert_eq!((s.doc.w, s.doc.h), (16, 12));
        let extra = run_command(&mut s, "image.imageSize", &json!({"wide": 5})).unwrap();
        assert_eq!(extra.notes, ["`image.imageSize` has no parameter `wide`."]);
        let dialog = run_command(&mut s, "edit.colorPicker", &Value::Null).unwrap();
        assert!(dialog.notes[0].contains("only opens"), "{:?}", dialog.notes);
    }

    #[test]
    fn wrong_calls_do_not_change_the_document() {
        let mut s = session();
        let labels = s.history_labels.clone();
        let fail = |s: &mut StudioSession, id: &str, p: Value| run_command(s, id, &p).unwrap_err();
        let unknown = fail(&mut s, "image.levels", json!({}));
        assert!(
            unknown.message.contains("image.adjustments.levels"),
            "{}",
            unknown.message
        );
        let kind = fail(&mut s, "filter.blur.gaussianBlur", json!({"radius": "5"}));
        assert_eq!(kind.message, "`radius` must be a number");
        assert_eq!(
            kind.schema.unwrap()["properties"]["radius"]["maximum"],
            1000.0
        );
        let range = fail(
            &mut s,
            "filter.blur.gaussianBlur",
            json!({"radius": 4_000_000_000u32}),
        );
        assert_eq!(range.message, "`radius` must be between 0 and 1000");
        assert!(
            fail(&mut s, "file.open", json!({}))
                .message
                .contains("`path`")
        );
        assert!(
            fail(&mut s, "file.new", json!([1]))
                .message
                .contains("JSON object")
        );
        assert_eq!(s.history_labels, labels);
        assert_eq!((s.doc.w, s.doc.h, s.dirty), (32, 24, false));
    }

    #[test]
    fn a_panic_gives_an_internal_error_and_restores_the_document() {
        let mut s = session();
        let failed: Result<(), Failure> = guarded(&mut s, |s| {
            s.push_history("Broken");
            s.doc.layers.clear();
            panic!("a test of the panic handling");
        });
        let failure = failed.unwrap_err();
        assert!(
            failure.internal && failure.message.contains("restored"),
            "{failure:?}"
        );
        assert_eq!(s.doc.layers.len(), 1);
        assert_eq!(guarded(&mut s, |s| s.doc.w), Ok(32));
    }
}
