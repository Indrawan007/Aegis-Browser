//! Files that are written into an address (`data:` URLs).

/// Decode the content of a `data:` URL.
pub(crate) fn decode(url: &str) -> Result<Vec<u8>, String> {
    let url = url.split_once('#').map_or(url, |(url, _)| url);
    let (header, data) = url
        .strip_prefix("data:")
        .and_then(|url| url.split_once(','))
        .ok_or("the data URL has no content")?;
    let bytes = percent_decode(data);
    let is_base64 = header
        .rsplit_once(';')
        .is_some_and(|(_, last)| last.trim().eq_ignore_ascii_case("base64"));
    if is_base64 {
        base64_decode(&bytes).ok_or_else(|| "the data URL is not valid base64".to_owned())
    } else {
        Ok(bytes)
    }
}

pub(crate) fn percent_decode(text: &str) -> Vec<u8> {
    let digit = |byte: Option<&u8>| char::from(*byte?).to_digit(16);
    let bytes = text.as_bytes();
    let mut decoded = Vec::with_capacity(bytes.len());
    let mut index = 0;
    while let Some(&byte) = bytes.get(index) {
        if byte == b'%'
            && let (Some(high), Some(low)) =
                (digit(bytes.get(index + 1)), digit(bytes.get(index + 2)))
        {
            decoded.push((high * 16 + low) as u8);
            index += 3;
        } else {
            decoded.push(byte);
            index += 1;
        }
    }
    decoded
}

/// Decode base64 with or without padding. White space is ignored.
fn base64_decode(text: &[u8]) -> Option<Vec<u8>> {
    let mut digits: Vec<u8> = text
        .iter()
        .copied()
        .filter(|byte| !byte.is_ascii_whitespace())
        .collect();
    if digits.len().is_multiple_of(4) {
        for _ in 0..2 {
            digits.pop_if(|byte| *byte == b'=');
        }
    }
    let mut decoded = Vec::with_capacity(digits.len() / 4 * 3 + 2);
    for group in digits.chunks(4) {
        let mut bits = 0_u32;
        for &digit in group {
            let value = match digit {
                b'A'..=b'Z' => digit - b'A',
                b'a'..=b'z' => digit - b'a' + 26,
                b'0'..=b'9' => digit - b'0' + 52,
                b'+' => 62,
                b'/' => 63,
                _ => return None,
            };
            bits = bits << 6 | u32::from(value);
        }
        // The first byte of `bits` is unused.
        let [_, bytes @ ..] = (bits << (6 * (4 - group.len()))).to_be_bytes();
        let count = match group.len() {
            4 => 3,
            3 => 2,
            2 => 1,
            _ => return None,
        };
        decoded.extend_from_slice(&bytes[..count]);
    }
    Some(decoded)
}

#[cfg(test)]
mod tests {
    use super::decode;

    #[test]
    fn decodes_text_and_base64() {
        assert_eq!(decode("data:,a%20b%2").unwrap(), b"a b%2");
        assert_eq!(decode("data:image/png;base64,YWJj").unwrap(), b"abc");
        assert_eq!(decode("data:;BASE64,YWI=#c").unwrap(), b"ab");
        assert_eq!(decode("data:;base64,YQ%3D%3D").unwrap(), b"a");
        assert_eq!(decode("data:;charset=utf-8;base64,YQ").unwrap(), b"a");
    }

    #[test]
    fn rejects_malformed_data() {
        for url in ["data:image/png", "data:;base64,Y", "data:;base64,Y=Jj"] {
            assert!(decode(url).is_err(), "{url}");
        }
    }
}
