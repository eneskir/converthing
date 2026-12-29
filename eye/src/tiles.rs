//! A large picture is drawn piece by piece, each with some of what is around it, so that no seams are seen.

use std::io::Write;

use crate::COLOURS;
use crate::network::Network;

/// So many times as large as before the network draws it.
const TIMES: usize = 4;
const TILE: usize = 160;
const AROUND: usize = 16;

/// `times` is 4, or 2 for half of what the network draws.
pub fn enlarge(network: &Network, picture: &[u8], (width, height): (usize, usize), times: usize, out: &mut impl Write) -> Result<(), String> {
    let step = TIMES / times;
    let (across, down) = (width.div_ceil(TILE), height.div_ceil(TILE));
    for row in 0..down {
        let top = row * TILE;
        let high = TILE.min(height - top);
        let mut band = vec![0u8; width * high * times * times * COLOURS];
        for column in 0..across {
            let left = column * TILE;
            let wide = TILE.min(width - left);
            let (tile_wide, tile_high) = (wide + 2 * AROUND, high + 2 * AROUND);
            let mut values = vec![0.0; tile_wide * tile_high * COLOURS];
            for y in 0..tile_high {
                let from_y = mirrored(top + y, height);
                for x in 0..tile_wide {
                    let from = (from_y * width + mirrored(left + x, width)) * COLOURS;
                    for plane in 0..COLOURS {
                        values[(plane * tile_high + y) * tile_wide + x] = f32::from(picture[from + plane]) / 255.0;
                    }
                }
            }
            let seen = network.run((c"data", c"output"), &mut values, (tile_wide, tile_high))?;
            let (seen_wide, seen_high) = (tile_wide * TIMES, tile_high * TIMES);
            if seen.len() != seen_wide * seen_high * COLOURS {
                return Err("the network gave a picture of another size".into());
            }
            for y in 0..high * times {
                for x in 0..wide * times {
                    let to = (y * width * times + left * times + x) * COLOURS;
                    for plane in 0..COLOURS {
                        let from = (plane * seen_high + y * step + AROUND * TIMES) * seen_wide + x * step + AROUND * TIMES;
                        let parts = (0..step * step).map(|part| seen[from + part / step * seen_wide + part % step]);
                        let value = parts.map(|part| part.clamp(0.0, 1.0)).sum::<f32>() / (step * step) as f32;
                        band[to + plane] = (value * 255.0).round() as u8;
                    }
                }
            }
            eprintln!("progress = {}%", (row * across + column + 1) * 100 / (across * down));
        }
        out.write_all(&band).map_err(|error| error.to_string())?;
    }
    Ok(())
}

/// Where this place, counted from [`AROUND`] before the edge, lies in the picture. Beyond an edge it goes back again.
fn mirrored(place: usize, length: usize) -> usize {
    let round = 2 * length;
    let place = (place + round * AROUND - AROUND) % round;
    if place < length { place } else { round - 1 - place }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn beyond_an_edge_it_goes_back() {
        let places = |length| (AROUND - 2..AROUND + length + 2).map(|place| mirrored(place, length)).collect::<Vec<_>>();
        assert_eq!(places(4), [1, 0, 0, 1, 2, 3, 3, 2]);
        assert_eq!(places(1), [0; 5]);
    }
}
