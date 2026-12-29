//! The start with Windows. Only a program that came as a package has one, which its owner can switch off in Windows too.

use serde::Serialize;
use windows::ApplicationModel::Activation::ActivationKind;
use windows::ApplicationModel::{AppInstance, StartupTask, StartupTaskState};
use windows::core::{Result, h};

/// Whether Windows starts the program when somebody signs in.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize)]
#[serde(rename_all = "camelCase")]
pub enum Startup {
    On,
    /// Its owner, or whoever looks after the computer, switched it off in Windows.
    Refused,
    Off,
}

/// The name stands in the manifest of the package.
fn task() -> Result<StartupTask> {
    StartupTask::GetAsync(h!("ConverthingWatch"))?.join()
}

fn told(state: StartupTaskState) -> Startup {
    match state {
        StartupTaskState::Enabled | StartupTaskState::EnabledByPolicy => Startup::On,
        StartupTaskState::DisabledByUser | StartupTaskState::DisabledByPolicy => Startup::Refused,
        _ => Startup::Off,
    }
}

/// None for a program without a package.
pub fn now() -> Option<Startup> {
    task().and_then(|task| task.State()).ok().map(told)
}

/// Has it start with Windows, or no longer. What was switched off in Windows stays so.
pub fn set(is_wanted: bool) {
    let Ok(task) = task() else { return };
    let _ = if is_wanted { task.RequestEnableAsync().and_then(|asked| asked.join()).map(|_| ()) } else { task.Disable() };
}

/// Whether this start is that of Windows, and nobody waits for a window.
pub fn is_by_windows() -> bool {
    AppInstance::GetActivatedEventArgs().and_then(|told| told.Kind()).is_ok_and(|kind| kind == ActivationKind::StartupTask)
}
