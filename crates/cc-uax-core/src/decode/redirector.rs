use crate::package::Package;
use crate::reader::Reader;
use crate::structured_value::Value;
use anyhow::{Result, bail};

/// Whether an export class names `UObjectRedirector`, by short or script path.
pub fn is_object_redirector_class(class: &str) -> bool {
    matches!(
        class,
        "ObjectRedirector" | "/Script/CoreUObject.ObjectRedirector"
    )
}

pub(super) fn decode_redirector_destination(
    reader: &mut Reader,
    package: &Package,
    serial_end: u64,
) -> Result<Value> {
    let index = read_destination_index(
        reader,
        serial_end,
        package.imports.len(),
        package.exports.len(),
    )?;
    Ok(package.resolve_object_ref(index))
}

fn read_destination_index(
    reader: &mut Reader,
    serial_end: u64,
    imports: usize,
    exports: usize,
) -> Result<i32> {
    const PACKAGE_INDEX_BYTES: u64 = 4;
    if serial_end.checked_sub(reader.pos()) != Some(PACKAGE_INDEX_BYTES) {
        bail!("ObjectRedirector destination must fill its four-byte native payload");
    }
    let index = reader.read_i32_within(serial_end, "ObjectRedirector destination")?;
    let valid = match index {
        0 => true,
        index if index > 0 => usize::try_from(index).is_ok_and(|index| index <= exports),
        index => index
            .checked_neg()
            .and_then(|index| usize::try_from(index).ok())
            .is_some_and(|index| index <= imports),
    };
    if !valid {
        bail!("ObjectRedirector destination has an invalid package index {index}");
    }
    Ok(index)
}

#[cfg(test)]
mod tests {
    use super::read_destination_index;
    use crate::reader::Reader;

    #[test]
    fn destination_respects_the_export_window_and_package_index_bounds() {
        for index in [0_i32, -1, 1] {
            let bytes = [index.to_le_bytes(), [0xAA; 4]].concat();
            let mut reader = Reader::new(&bytes);
            assert_eq!(read_destination_index(&mut reader, 4, 1, 1).unwrap(), index);
            assert_eq!(reader.pos(), 4);
        }
        for index in [-2_i32, 2, i32::MIN] {
            let bytes = index.to_le_bytes();
            assert!(read_destination_index(&mut Reader::new(&bytes), 4, 1, 1).is_err());
        }
        let bytes = [0_u8; 5];
        for end in [3, 5] {
            let mut reader = Reader::new(&bytes);
            assert!(read_destination_index(&mut reader, end, 0, 0).is_err());
            assert_eq!(reader.pos(), 0);
        }
    }
}
