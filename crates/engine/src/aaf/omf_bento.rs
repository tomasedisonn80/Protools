//! Adapt the atomized Bento directory used by the interchange library to the grouped version 2
//! directory used by other OMF readers. Only the table of contents changes. OMF objects and media
//! retain their original byte offsets.

use craft_aaf::omf::bento::{LABEL_SIZE, MAGIC};

const NEW_OBJECT: u8 = 1;
const NEW_PROPERTY: u8 = 2;
const NEW_TYPE: u8 = 3;
const IMMEDIATE_EMPTY: u8 = 9;
const END_BLOCK: u8 = 24;
const PADDING: u8 = 255;
const MAX_TOC_BYTES: usize = 32 * 1024 * 1024;

pub(super) fn group(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    convert(bytes, true)
}

pub(super) fn ungroup(bytes: Vec<u8>) -> Result<Vec<u8>, String> {
    convert(bytes, false)
}

fn convert(mut bytes: Vec<u8>, grouped: bool) -> Result<Vec<u8>, String> {
    let label_at = bytes.len().checked_sub(LABEL_SIZE).ok_or("Missing OMF container label")?;
    let mut label: [u8; LABEL_SIZE] = bytes[label_at..].try_into().map_err(|_| "Invalid OMF label size")?;
    if label[..8] != MAGIC {
        return Err("Invalid OMF container label".into());
    }
    let version = u16::from_be_bytes([label[12], label[13]]);
    if version == 1 && !grouped {
        return Ok(bytes);
    }
    if version != if grouped { 1 } else { 2 } {
        return Err("Unsupported OMF container version or byte order".into());
    }
    let offset = read_label_word(&label, 16)?;
    let length = read_label_word(&label, 20)?;
    if length > MAX_TOC_BYTES || offset.checked_add(length) != Some(label_at) {
        return Err("Invalid or oversized OMF table of contents".into());
    }
    let block_size = usize::from(u16::from_be_bytes([label[10], label[11]])).max(1) * 1024;
    let toc = if grouped { group_toc(&bytes[offset..label_at], block_size)? } else { ungroup_toc(&bytes[offset..label_at], block_size)? };
    label[12..14].copy_from_slice(&(if grouped { 2_u16 } else { 1_u16 }).to_be_bytes());
    label[20..24].copy_from_slice(&(toc.len() as u32).to_be_bytes());
    bytes.truncate(offset);
    bytes.extend_from_slice(&toc);
    bytes.extend_from_slice(&label);
    Ok(bytes)
}

fn read_label_word(label: &[u8; LABEL_SIZE], index: usize) -> Result<usize, String> {
    let field = label.get(index..index + 4).and_then(|bytes| bytes.try_into().ok()).ok_or("Missing OMF label field")?;
    Ok(u32::from_be_bytes(field) as usize)
}

fn group_toc(mut input: &[u8], block_size: usize) -> Result<Vec<u8>, String> {
    let mut output = Vec::with_capacity(input.len());
    while let Some((&opcode, tail)) = input.split_first() {
        input = tail;
        let mut operation = [0; 13];
        operation[0] = opcode;
        let count = match opcode {
            NEW_OBJECT => {
                operation[1..5].copy_from_slice(take(&mut input, 4)?);
                expect_opcode(&mut input, NEW_PROPERTY)?;
                operation[5..9].copy_from_slice(take(&mut input, 4)?);
                expect_opcode(&mut input, NEW_TYPE)?;
                operation[9..13].copy_from_slice(take(&mut input, 4)?);
                13
            }
            NEW_PROPERTY => {
                operation[1..5].copy_from_slice(take(&mut input, 4)?);
                expect_opcode(&mut input, NEW_TYPE)?;
                operation[5..9].copy_from_slice(take(&mut input, 4)?);
                9
            }
            IMMEDIATE_EMPTY => {
                take(&mut input, 4)?;
                1
            }
            _ => {
                let width = operand_width(opcode)?;
                operation[1..width + 1].copy_from_slice(take(&mut input, width)?);
                width + 1
            }
        };
        let available = block_size - output.len() % block_size;
        if count > available {
            output.push(END_BLOCK);
            output.resize(output.len() + available - 1, PADDING);
        }
        output.extend_from_slice(&operation[..count]);
        if output.len() > MAX_TOC_BYTES {
            return Err("OMF table of contents exceeds its size budget".into());
        }
    }
    Ok(output)
}

fn ungroup_toc(input: &[u8], block_size: usize) -> Result<Vec<u8>, String> {
    let mut output = Vec::with_capacity(input.len());
    for block in input.chunks(block_size) {
        let mut block = block;
        while let Some((&opcode, tail)) = block.split_first() {
            block = tail;
            match opcode {
                END_BLOCK => break,
                PADDING => continue,
                NEW_OBJECT => {
                    copy_operation(&mut output, NEW_OBJECT, &mut block, 4)?;
                    copy_operation(&mut output, NEW_PROPERTY, &mut block, 4)?;
                    copy_operation(&mut output, NEW_TYPE, &mut block, 4)?;
                }
                NEW_PROPERTY => {
                    copy_operation(&mut output, NEW_PROPERTY, &mut block, 4)?;
                    copy_operation(&mut output, NEW_TYPE, &mut block, 4)?;
                }
                IMMEDIATE_EMPTY => output.extend_from_slice(&[IMMEDIATE_EMPTY, 0, 0, 0, 0]),
                _ => copy_operation(&mut output, opcode, &mut block, operand_width(opcode)?)?,
            }
            if output.len() > MAX_TOC_BYTES {
                return Err("OMF table of contents exceeds its size budget".into());
            }
        }
    }
    Ok(output)
}

fn operand_width(opcode: u8) -> Result<usize, String> {
    match opcode {
        NEW_TYPE | 4 | 10..=15 => Ok(4),
        5 | 6 => Ok(8),
        _ => Err(format!("Unsupported OMF table-of-contents operation {opcode}")),
    }
}

fn copy_operation(output: &mut Vec<u8>, opcode: u8, input: &mut &[u8], width: usize) -> Result<(), String> {
    output.push(opcode);
    output.extend_from_slice(take(input, width)?);
    Ok(())
}

fn expect_opcode(input: &mut &[u8], opcode: u8) -> Result<(), String> {
    if take(input, 1)? != [opcode] {
        return Err("Invalid OMF directory operation order".into());
    }
    Ok(())
}

fn take<'a>(input: &mut &'a [u8], width: usize) -> Result<&'a [u8], String> {
    let (value, rest) = input.split_at_checked(width).ok_or("Truncated OMF directory operation")?;
    *input = rest;
    Ok(value)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn grouped_bento_directory_preserves_heap_across_block_boundaries() {
        use craft_aaf::omf::bento::Writer;
        let mut original = Writer::new();
        for i in 0..800 {
            let id = original.new_object();
            original.set(id, "sample:format", "test:identity", format!("item {i}\0").as_bytes());
        }
        let compact = original.finish();
        let grouped = group(compact.clone()).unwrap();
        assert_eq!(&grouped[grouped.len() - 12..grouped.len() - 10], &2_u16.to_be_bytes());
        let offset = read_label_word(grouped[grouped.len() - LABEL_SIZE..].try_into().unwrap(), 16).unwrap();
        assert_eq!(grouped[offset], NEW_OBJECT);
        assert_eq!(&grouped[offset + 1..offset + 5], &1_u32.to_be_bytes());
        assert_eq!(&grouped[offset + 5..offset + 9], &2_u32.to_be_bytes());
        assert_eq!(&grouped[offset + 9..offset + 13], &19_u32.to_be_bytes());
        assert!(grouped.len() - offset > 8192 + LABEL_SIZE);
        assert_eq!(ungroup(grouped).unwrap(), compact);
    }

    #[test]
    fn grouped_bento_refuses_truncated_and_cross_block_directory_operations() {
        assert!(ungroup_toc(&[NEW_OBJECT, 0, 0, 0, 1], 1024).is_err());
        assert!(group_toc(&[NEW_OBJECT, 0, 0, 0, 1, NEW_TYPE], 1024).is_err());
        let mut truncated = vec![PADDING; 1024];
        truncated[1023] = NEW_TYPE;
        truncated.extend_from_slice(&4_u32.to_be_bytes());
        assert!(ungroup_toc(&truncated, 1024).is_err());
    }
}
