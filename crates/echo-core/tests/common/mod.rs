//! What several tests of the core need.

/// A track as the recorder leaves it: a tenth of a second at 48 kHz, one channel, 16 bits.
pub fn raw_track() -> Vec<u8> {
    let sound = 4800u32 * 2;
    let mut file = Vec::new();
    file.extend(b"RIFF");
    file.extend((36 + sound).to_le_bytes());
    file.extend(b"WAVEfmt ");
    file.extend(16u32.to_le_bytes());
    // Plain numbers, one channel.
    file.extend([1, 0, 1, 0]);
    file.extend(48_000u32.to_le_bytes());
    file.extend(96_000u32.to_le_bytes());
    // Two bytes for each moment, sixteen bits for each number.
    file.extend([2, 0, 16, 0]);
    file.extend(b"data");
    file.extend(sound.to_le_bytes());
    file.extend(std::iter::repeat_n(0x20u8, sound as usize));
    file
}
