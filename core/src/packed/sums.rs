//! What a gzip file says of what is in it. The library of Windows does not compare that with what comes out.

use std::io::{self, BufRead, Read};

use flate2::bufread::GzDecoder;

/// Reads a gzip file to its end, where the checksum stands. `goes_on` is asked now and then.
pub fn check_gzip(mut file: impl BufRead, mut goes_on: impl FnMut() -> bool) -> io::Result<()> {
    let mut block = vec![0; 1 << 18];
    // More than one can stand behind each other, and zeros after the last.
    while file.fill_buf()?.starts_with(b"\x1f\x8b") {
        let mut one = GzDecoder::new(&mut file);
        while one.read(&mut block)? > 0 {
            if !goes_on() {
                return Ok(());
            }
        }
    }
    Ok(())
}
