//! A Fujifilm maker note, for test JPEGs that carry a film simulation.

/// A Fujifilm maker note with one entry: film simulation `mode` (tag 0x1401). 0x600 is Classic
/// Chrome.
pub fn maker_note(mode: u16) -> Vec<u8> {
    let mut note = b"FUJIFILM".to_vec();
    note.extend_from_slice(&12_u32.to_le_bytes());
    note.extend_from_slice(&1_u16.to_le_bytes());
    note.extend_from_slice(&0x1401_u16.to_le_bytes());
    note.extend_from_slice(&3_u16.to_le_bytes());
    note.extend_from_slice(&1_u32.to_le_bytes());
    note.extend_from_slice(&mode.to_le_bytes());
    note.extend_from_slice(&[0; 6]);
    note
}
