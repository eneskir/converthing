//! Looks at a picture with a trained network: finds what it shows, or draws it larger.
//!
//! `eye subject <model> <width> <height>` and `eye enlarge <model> <width> <height> 2|4` take the picture as three bytes a dot. For `subject` it gives two bytes a
//! dot, the lower one first: how much of it belongs to what the picture shows. For `enlarge` it gives three bytes a dot.
//! It stands beside `onnxruntime.dll`.

mod network;
mod tiles;

use std::io::{self, Read, Write};
use std::process::ExitCode;

use network::Network;

const COLOURS: usize = 3;

fn main() -> ExitCode {
    match work() {
        Ok(()) => ExitCode::SUCCESS,
        Err(why) => {
            eprintln!("{why}");
            ExitCode::FAILURE
        }
    }
}

fn work() -> Result<(), String> {
    let words: Vec<_> = std::env::args_os().skip(1).collect();
    let [task, model, width, height, times @ ..] = words.as_slice() else {
        return Err("it is called as: eye subject|enlarge <model> <width> <height> [2|4]".into());
    };
    let number = |word: &std::ffi::OsStr| word.to_str().and_then(|word| word.parse::<usize>().ok()).filter(|&count| count > 0);
    let (Some(width), Some(height)) = (number(width), number(height)) else { return Err("this is no size".into()) };
    let length = width.checked_mul(height).and_then(|dots| dots.checked_mul(COLOURS)).ok_or("this is too large")?;
    let mut picture = Vec::new();
    picture.try_reserve_exact(length).map_err(|_| "the memory does not suffice")?;
    io::stdin().take(length as u64).read_to_end(&mut picture).map_err(|error| error.to_string())?;
    if picture.len() != length {
        return Err("the picture is shorter than its size".into());
    }
    let mut out = io::stdout().lock();
    match task.to_str() {
        Some("subject") => {
            let network = Network::open(model.as_ref())?;
            out.write_all(&subject(&network, &picture, width, height)?)
        }
        Some("enlarge") => {
            let times = times.first().and_then(|times| number(times)).filter(|times| [2, 4].contains(times));
            let times = times.ok_or("it can be made 2 or 4 times as large")?;
            let network = Network::open(model.as_ref())?;
            tiles::enlarge(&network, &picture, (width, height), times, &mut out)?;
            Ok(())
        }
        _ => return Err("this task is not known".into()),
    }
    .and_then(|()| out.flush())
    .map_err(|error| error.to_string())
}

fn subject(network: &Network, picture: &[u8], width: usize, height: usize) -> Result<Vec<u8>, String> {
    /// What the network was trained with.
    const MIDDLE: [f32; COLOURS] = [0.485, 0.456, 0.406];
    const SPREAD: [f32; COLOURS] = [0.229, 0.224, 0.225];
    let dots = width * height;
    let mut values = vec![0.0; dots * COLOURS];
    for (at, dot) in picture.chunks_exact(COLOURS).enumerate() {
        for (plane, &value) in dot.iter().enumerate() {
            values[plane * dots + at] = (f32::from(value) / 255.0 - MIDDLE[plane]) / SPREAD[plane];
        }
    }
    let seen = network.run((c"input_image", c"output_image"), &mut values, (width, height))?;
    if seen.len() != dots {
        return Err("the network gave a picture of another size".into());
    }
    let share = |value: f32| (1.0 / (1.0 + (-value).exp()) * f32::from(u16::MAX)).round() as u16;
    Ok(seen.into_iter().flat_map(|value| share(value).to_le_bytes()).collect())
}
