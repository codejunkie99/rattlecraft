//! Print layout, separations, PDF output and the print queue.

use serde_json::{Value, json};

use super::params::ParamSpec;
use super::{Area, AreaState, Chunk, SaveRequest};
use crate::rt_core::doc::Document;
use crate::session::{CommandSpec, StudioSession};

pub mod commands;
pub mod cups;
pub mod icc;
pub mod ipp;
pub mod jpeg;
pub mod layout;
pub mod marks;
pub mod output;
pub mod paper;
pub mod pdf;
pub mod preview;
pub mod queue;
pub mod raster;
pub mod separations;
pub mod setup;
pub mod shape;
pub mod stream;

use setup::{OutputOptions, PageSetup};

pub use commands::COMMANDS;

/// The page setup of the document, the output options and the print settings of the
/// application.
#[derive(Clone, Default)]
pub struct State {
    /// The page setup of the document. The project file contains it.
    pub setup: PageSetup,
    /// The page setup for new documents.
    pub default_setup: PageSetup,
    pub output: OutputOptions,
    /// The name of the printer that the user chose. `None` means the default of the system.
    pub printer: Option<String>,
    /// The jobs that the disk had at the last command. [`commands::queue`] reads them again.
    pub queue: queue::Queue,
}

impl AreaState for State {
    fn on_document_replaced(&mut self, _doc: &Document) {
        self.setup = self.default_setup.clone();
        self.output = OutputOptions::default();
    }

    /// The page setup is not a step in the undo history, as in other editors.
    fn restore_from(&mut self, _snapshot: &Self) {}

    fn save_chunks(&self) -> Vec<Chunk> {
        if self.setup == PageSetup::default() && self.output == OutputOptions::default() {
            return Vec::new();
        }
        let v = json!({"setup": self.setup.to_json(), "output": self.output.to_json()});
        vec![Chunk::new("setup", v.to_string().into_bytes())]
    }

    fn load_chunks(&mut self, chunks: &[Chunk]) -> Result<(), String> {
        for c in chunks.iter().filter(|c| c.name == "setup") {
            // A damaged page setup must not make a project unreadable. The defaults stay.
            let Ok(v) = serde_json::from_slice::<Value>(&c.data) else { continue };
            let (mut setup, mut output) = (self.setup.clone(), self.output.clone());
            let valid = |specs: &[ParamSpec], v: &Value| setup::check(specs, v).is_ok();
            if valid(&setup.specs(), &v["setup"]) && setup.merge(&v["setup"]).is_ok() {
                self.setup = setup;
            }
            if valid(&output.specs(), &v["output"]) && output.merge(&v["output"]).is_ok() {
                self.output = output;
            }
        }
        Ok(())
    }
}

pub struct Module;

impl Area for Module {
    fn name(&self) -> &'static str {
        "print"
    }

    fn commands(&self) -> &'static [CommandSpec] {
        COMMANDS
    }

    fn overrides(&self) -> &'static [&'static str] {
        &["file.print", "file.printQueue", "file.submitPrintJob"]
    }

    fn params(&self, id: &str) -> &'static [ParamSpec] {
        commands::params(id)
    }

    fn dispatch(&self, session: &mut StudioSession, id: &str, params: &Value) -> Result<Value, String> {
        commands::dispatch(session, id, params)
    }

    fn save(&self, session: &StudioSession, request: &SaveRequest) -> Option<Result<Vec<u8>, String>> {
        (request.ext == "pdf").then(|| commands::save_as_pdf(session, request))
    }
}
