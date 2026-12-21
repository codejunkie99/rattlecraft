//! The question before a changed document closes.

use crate::app::AppState;

pub fn ask(st: &mut AppState) {
    st.info("This window is not finished.");
}
