//! What the window tells of the program itself.

use serde::Serialize;

/// Lies beside the program; `app/tools/notices.py` writes it.
const NOTICES: &str = "notices.txt";

#[derive(Serialize)]
pub struct About {
    version: &'static str,
    /// Whose work is in it, and under which licences. None in a program that is only being built.
    notices: Option<String>,
}

#[tauri::command(async)]
pub fn about() -> About {
    let program = std::env::current_exe().ok();
    let notices = program.and_then(|program| std::fs::read_to_string(program.with_file_name(NOTICES)).ok());
    About { version: env!("CARGO_PKG_VERSION"), notices }
}
