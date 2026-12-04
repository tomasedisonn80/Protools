//! Original 3×5 bitmap digits for exported timecode. Rows use three low bits, left to right.

const DIGITS: [[u8; 5]; 10] = [
    [7, 5, 5, 5, 7],
    [2, 6, 2, 2, 7],
    [7, 1, 7, 4, 7],
    [7, 1, 7, 1, 7],
    [5, 5, 7, 1, 1],
    [7, 4, 7, 1, 7],
    [7, 4, 7, 5, 7],
    [7, 1, 1, 1, 1],
    [7, 5, 7, 5, 7],
    [7, 5, 7, 1, 7],
];

fn glyph(byte: u8) -> [u8; 5] {
    match byte {
        b'0'..=b'9' => DIGITS[usize::from(byte - b'0')],
        b':' => [0, 2, 0, 2, 0],
        b';' => [0, 2, 0, 2, 4],
        b'-' => [0, 0, 7, 0, 0],
        _ => [0; 5],
    }
}

pub(super) fn draw(rgba: &mut [u8], (width, height): (u32, u32), timecode: &str) {
    let (width, height) = (width as usize, height as usize);
    let columns = timecode.len() * 4 + 1;
    let scale = (height / 45).max(1).min(width / columns).min(height / 7);
    if scale == 0 {
        return;
    }
    let left = (width - columns * scale) / 2;
    let top = height.saturating_sub(9 * scale);
    for dy in 0..7 * scale {
        let y = top + dy;
        for dx in 0..columns * scale {
            let at = (y * width + left + dx) * 4;
            rgba[at..at + 4].copy_from_slice(&[0, 0, 0, 255]);
        }
    }
    for (index, byte) in timecode.bytes().enumerate() {
        for (row, bits) in glyph(byte).into_iter().enumerate() {
            for column in (0..3).filter(|column| bits & (4 >> column) != 0) {
                for dy in 0..scale {
                    let y = top + (row + 1) * scale + dy;
                    let x = left + (index * 4 + column + 1) * scale;
                    for pixel in rgba[(y * width + x) * 4..(y * width + x + scale) * 4].chunks_exact_mut(4) {
                        pixel.copy_from_slice(&[255, 255, 255, 255]);
                    }
                }
            }
        }
    }
}
