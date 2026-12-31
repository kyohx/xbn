use super::*;
use ::base64::{Engine as _, engine::general_purpose::STANDARD};

pub(super) fn dispatch(op: Operation, args: Arguments<'_>) -> Result<Word, i32> {
    match op {
        Operation::Base64Encode => {
            let input = args.bytes(0);
            let size = ::base64::encoded_len(input.len(), true).ok_or(SIZE_OVERFLOW)?;
            let mut output = buffer(size)?;
            STANDARD
                .encode_slice(&*input, &mut output)
                .map_err(|_| SIZE_OVERFLOW)?;
            Ok(text(String::from_utf8(output).map_err(|_| VALUE_ERROR)?))
        }
        Operation::Base64Decode => {
            let input = args.text(0);
            let mut output = buffer(::base64::decoded_len_estimate(input.len()))?;
            let written = STANDARD
                .decode_slice(input.as_bytes(), &mut output)
                .map_err(|_| VALUE_ERROR)?;
            output.truncate(written);
            Ok(bytes(output))
        }
        _ => Err(VALUE_ERROR),
    }
}

// Reserve before resizing so an unrepresentable result reports an XBN error.
fn buffer(size: usize) -> Result<Vec<u8>, i32> {
    let mut result = Vec::new();
    result.try_reserve_exact(size).map_err(|_| SIZE_OVERFLOW)?;
    result.resize(size, 0);
    Ok(result)
}
